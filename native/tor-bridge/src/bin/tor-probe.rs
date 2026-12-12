//! Proves the bridge against the real Tor network: start it, then fetch
//! pages through its SOCKS5 port, from ordinary hosts and from onion
//! services. Used by CI; exits non-zero unless Tor connected and at least
//! one ordinary host and one onion service answered.
//!
//!     tor-probe [host:port ...]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const CLEARNET: &[&str] = &["example.com:80", "check.torproject.org:80"];
const ONION: &[&str] = &[
    "duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion:80",
    "2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion:80",
];

/// A plain blocking SOCKS5 client, as a library pointed at the port would be.
fn fetch(port: u16, target: &str, group: &str) -> Result<usize, String> {
    let (host, tport) = target.rsplit_once(':').ok_or("target needs host:port")?;
    let tport: u16 = tport.parse().map_err(|_| "bad port")?;
    let e = |e: std::io::Error| e.to_string();
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_secs(150))).map_err(e)?;
    s.write_all(&[5, 1, 2]).map_err(e)?;
    let mut m = [0u8; 2];
    s.read_exact(&mut m).map_err(e)?;
    let mut auth = vec![1, group.len() as u8];
    auth.extend_from_slice(group.as_bytes());
    auth.extend_from_slice(&[1, b'x']);
    s.write_all(&auth).map_err(e)?;
    s.read_exact(&mut m).map_err(e)?;
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&tport.to_be_bytes());
    s.write_all(&req).map_err(e)?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).map_err(e)?;
    if rep[1] != 0 {
        return Err(format!("SOCKS reply {}", rep[1]));
    }
    s.write_all(format!("GET / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: tor-probe\r\n\r\n").as_bytes()).map_err(e)?;
    let mut body = Vec::new();
    s.read_to_end(&mut body).map_err(e)?;
    if !body.starts_with(b"HTTP/") {
        return Err(format!("{} bytes, not an HTTP answer", body.len()));
    }
    Ok(body.len())
}

fn main() {
    let dir = std::env::temp_dir().join(format!("tor-probe-{}", std::process::id()));
    let t0 = Instant::now();
    let port = tor_bridge::start(&dir).expect("start");
    println!("SOCKS5 on 127.0.0.1:{port}");

    let mut last = 255u8;
    let ready = loop {
        let s = tor_bridge::status();
        if s.progress != last {
            println!("  {:>3}%  {:?}  {}", s.progress, s.state, s.error.clone().unwrap_or_default());
            last = s.progress;
        }
        if s.state == tor_bridge::State::Ready {
            break true;
        }
        if t0.elapsed() > Duration::from_secs(240) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    if !ready {
        eprintln!("Tor did not connect within 240 s: {:?}", tor_bridge::status());
        std::process::exit(2);
    }
    println!("connected to Tor in {:.1?}", t0.elapsed());

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (clear, onion): (Vec<&str>, Vec<&str>) = if args.is_empty() {
        (CLEARNET.to_vec(), ONION.to_vec())
    } else {
        args.iter().map(String::as_str).partition(|a| !a.contains(".onion"))
    };
    let mut ok = (0, 0);
    for (list, slot, group) in [(&clear, 0, "clear"), (&onion, 1, "onion")] {
        for target in list.iter() {
            let t = Instant::now();
            match fetch(port, target, group) {
                Ok(n) => {
                    println!("OK    {target}: {n} bytes in {:.1?}", t.elapsed());
                    if slot == 0 { ok.0 += 1 } else { ok.1 += 1 }
                }
                Err(e) => println!("FAIL  {target}: {e} after {:.1?}", t.elapsed()),
            }
        }
    }
    tor_bridge::stop();
    assert_eq!(tor_bridge::status().state, tor_bridge::State::Off);
    let _ = std::fs::remove_dir_all(&dir);
    let need_onion = !onion.is_empty();
    if ok.0 == 0 || (need_onion && ok.1 == 0) {
        eprintln!("not enough answered: {} ordinary, {} onion", ok.0, ok.1);
        std::process::exit(1);
    }
    println!("Tor works: {} ordinary and {} onion targets answered", ok.0, ok.1);
}
