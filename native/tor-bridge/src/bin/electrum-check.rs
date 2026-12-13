//! Which public Electrum servers can be reached through Tor? Starts the
//! bridge, then for each server opens one connection through Tor, asks its
//! version and the chain tip, and prints what happened. One light
//! connection per server. Run by hand from CI when the list needs checking.
//!
//!     electrum-check [ssl://host:port | tcp://host:port ...]
//!
//! Certificates are not checked here: this asks "does it answer through
//! Tor", not "is it who it says".

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The wallet's built-in servers, then the onion servers in Electrum's own
/// list (spesmilo/electrum, electrum/chains/mainnet/servers.json, 2026-12-12).
const SERVERS: &[&str] = &[
    "ssl://electrum.blockstream.info:50002",
    "ssl://fulcrum.bullbitcoin.com:50002",
    "ssl://electrum2.bluewallet.io:443",
    "ssl://electrum.acinq.co:50002",
    "ssl://electrum.emzy.de:50002",
    "ssl://bitcoin.lu.ke:50002",
    "ssl://electrum.bitaroo.net:50002",
    "ssl://fulcrum.sethforprivacy.com:50002",
    "tcp://explorerzydxu5ecjrkwceayqybizmpjjznk5izmitf2modhcusuqlid.onion:110",
    "tcp://22mgr2fndslabzvx4sj7ialugn2jv3cfqjb3dnj67a6vnrkp7g4l37ad.onion:50001",
    "tcp://bejqtnc64qttdempkczylydg7l3ordwugbdar7yqbndck53ukx7wnwad.onion:50001",
    "tcp://egyh5mutxwcvwhlvjubf6wytwoq5xxvfb2522ocx77puc6ihmffrh6id.onion:50001",
    "tcp://kittycp2gatrqhlwpmbczk5rblw62enrpo2rzwtkfrrr27hq435d4vid.onion:50001",
    "ssl://nuzzg3pku3xbctgamzq3pf7ztakkiidnmmier64arqwh3ajdddovatad.onion:50002",
    "tcp://qly7g5n5t3f3h23xvbp44vs6vpmayurno4basuu5rcvrupli7y2jmgid.onion:50001",
    "tcp://rzspa374ob3hlyjptkdgz6a62wim2mpanuw6m3shlwn2cxg2smy3p7yd.onion:50003",
    "tcp://ty6cgwaf2pbc244gijtmpfvte3wwfp32wgz57eltjkgtsel2q7jufjyd.onion:50001",
    "tcp://udfpzbte2hommnvag5f3qlouqkhvp3xybhlus2yvfeqdwlhjroe4bbyd.onion:60001",
    "tcp://v7gtzf7nua6hdmb2wtqaqioqmesdb4xrlly4zwr7bvayxv2bpg665pqd.onion:50001",
    "tcp://v7o2hkemnt677k3jxcbosmjjxw3p5khjyu7jwv7orfy6rwtkizbshwqd.onion:57001",
    "tcp://venmrle3xuwkgkd42wg7f735l6cghst3sdfa3w3ryib2rochfhld6lid.onion:50001",
    "tcp://wsw6tua3xl24gsmi264zaep6seppjyrkyucpsmuxnjzyt3f3j6swshad.onion:50001",
];

const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn socks(port: u16, host: &str, tport: u16) -> Result<TcpStream, String> {
    let e = |e: std::io::Error| e.to_string();
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(e)?;
    s.set_read_timeout(Some(WAIT)).map_err(e)?;
    s.set_write_timeout(Some(WAIT)).map_err(e)?;
    s.write_all(&[5, 1, 2]).map_err(e)?;
    let mut m = [0u8; 2];
    s.read_exact(&mut m).map_err(e)?;
    // A path of its own per server, as the wallet does.
    let user = &host.as_bytes()[..host.len().min(255)];
    let mut auth = vec![1, user.len() as u8];
    auth.extend_from_slice(user);
    auth.extend_from_slice(&[1, b'x']);
    s.write_all(&auth).map_err(e)?;
    s.read_exact(&mut m).map_err(e)?;
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&tport.to_be_bytes());
    s.write_all(&req).map_err(e)?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).map_err(|e| format!("no answer from Tor: {e}"))?;
    if rep[1] != 0 {
        return Err(format!("Tor couldn't connect (SOCKS reply {})", rep[1]));
    }
    Ok(s)
}

fn ask<S: Read + Write>(s: S) -> Result<String, String> {
    let mut r = BufReader::new(s);
    let mut call = |id: u32, method: &str, params: &str| -> Result<serde_json::Value, String> {
        let line = format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"{method}\",\"params\":{params}}}\n");
        r.get_mut().write_all(line.as_bytes()).map_err(|e| format!("write: {e}"))?;
        loop {
            let mut answer = String::new();
            if r.read_line(&mut answer).map_err(|e| format!("read: {e}"))? == 0 {
                return Err("closed the connection".into());
            }
            let v: serde_json::Value = serde_json::from_str(&answer).map_err(|e| format!("not JSON: {e}"))?;
            if v.get("id").and_then(|i| i.as_u64()) == Some(id as u64) {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    return Err(format!("refused: {err}"));
                }
                return Ok(v["result"].clone());
            }
        }
    };
    let version = call(1, "server.version", "[\"sessions-check\",\"1.4\"]")?;
    let tip = call(2, "blockchain.headers.subscribe", "[]")?;
    Ok(format!("{} at height {}", version[0].as_str().unwrap_or("?"), tip["height"]))
}

fn check(port: u16, url: &str, tls: &Arc<rustls::ClientConfig>) -> Result<String, String> {
    let (ssl, rest) = match url.split_once("://") {
        Some(("ssl", r)) => (true, r),
        Some(("tcp", r)) => (false, r),
        _ => return Err("needs ssl:// or tcp://".into()),
    };
    let (host, tport) = rest.rsplit_once(':').ok_or("needs host:port")?;
    let tport: u16 = tport.parse().map_err(|_| "bad port")?;
    let tcp = socks(port, host, tport)?;
    if !ssl {
        return ask(tcp);
    }
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(tls.clone(), name).map_err(|e| e.to_string())?;
    ask(rustls::StreamOwned::new(conn, tcp)).map_err(|e| format!("TLS: {e}"))
}

/// A web page through Tor: its status line, how much came back, and how long each step took.
fn web(port: u16, url: &str, tls: &Arc<rustls::ClientConfig>) -> Result<String, String> {
    let (secure, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) => (false, r),
        _ => return Err("needs http:// or https://".into()),
    };
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    let t = Instant::now();
    let mut tcp = socks(port, host, if secure { 443 } else { 80 })?;
    let connected = t.elapsed();
    let request = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: SessionsWallet\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    let mut body = Vec::new();
    if secure {
        let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
        let conn = rustls::ClientConnection::new(tls.clone(), name).map_err(|e| e.to_string())?;
        let mut s = rustls::StreamOwned::new(conn, tcp);
        s.write_all(request.as_bytes()).map_err(|e| format!("TLS: {e}"))?;
        let _ = s.read_to_end(&mut body);
    } else {
        tcp.write_all(request.as_bytes()).map_err(|e| e.to_string())?;
        let _ = tcp.read_to_end(&mut body);
    }
    let text = String::from_utf8_lossy(&body);
    let status = text.lines().next().unwrap_or("no answer").to_string();
    let tail: String = text.split("\r\n\r\n").nth(1).unwrap_or("").chars().take(120).collect();
    Ok(format!("{status} | {} bytes | connect {connected:.1?}, total {:.1?} | {tail}", body.len(), t.elapsed()))
}

fn main() {
    let dir = std::env::temp_dir().join(format!("electrum-check-{}", std::process::id()));
    let t0 = Instant::now();
    let port = tor_bridge::start(&dir).expect("start");
    loop {
        let s = tor_bridge::status();
        if s.state == tor_bridge::State::Ready {
            break;
        }
        if t0.elapsed() > Duration::from_secs(240) {
            eprintln!("Tor did not connect within 240 s: {s:?}");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("connected to Tor in {:.1?}", t0.elapsed());

    // The same provider the bridge installs (see lib.rs).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
            .with_no_client_auth(),
    );
    let args: Vec<String> = std::env::args().skip(1).collect();
    let list: Vec<&str> = if args.is_empty() { SERVERS.to_vec() } else { args.iter().map(String::as_str).collect() };
    let mut ok = 0;
    for url in list.iter().filter(|u| u.starts_with("http")) {
        // Three times, to see how the timing varies.
        for _ in 0..3 {
            match web(port, url, &tls) {
                Ok(what) => println!("WEB   {url}  {what}"),
                Err(e) => println!("WEB   {url}  FAILED: {e}"),
            }
        }
    }
    let list: Vec<&str> = list.into_iter().filter(|u| !u.starts_with("http")).collect();
    for url in &list {
        // Twice at most: a first circuit to an onion service sometimes fails.
        let t = Instant::now();
        let mut result = check(port, url, &tls);
        if result.is_err() {
            result = check(port, url, &tls);
        }
        match result {
            Ok(what) => {
                ok += 1;
                println!("OK    {url}  {what}  ({:.1?})", t.elapsed());
            }
            Err(e) => println!("FAIL  {url}  {e}  ({:.1?})", t.elapsed()),
        }
    }
    tor_bridge::stop();
    let _ = std::fs::remove_dir_all(&dir);
    println!("{ok} of {} answered through Tor", list.len());
}
