//! Plain sockets through Tor.
//!
//! Where the wallet opens a socket of its own (Electrum servers, websockets)
//! it does the SOCKS5 handshake itself: connect to Tor's port on this
//! device, name the far host, and from then on the socket is that host's.
//! The name goes to Tor as written (an onion address, or a host name Tor
//! resolves), never to this device's DNS.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::route::Route;

/// How a server is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Direct,
    /// Through Tor's SOCKS5 port on this device.
    Tor(u16),
}

/// Reaching a server through Tor takes longer than directly.
pub const TOR_CONNECT: Duration = crate::route::TOR_CONNECT_TIMEOUT;
/// Each answer comes back over several hops.
pub const TOR_REPLY: Duration = Duration::from_secs(25);

/// A private, loopback, link-local or CGNAT (Tailscale) address.
pub fn is_local_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// On your own network: a `.local`/`.lan`/`.home` name, a bare name,
/// localhost, or a private, loopback, link-local or CGNAT (Tailscale) address.
pub fn is_local_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return is_local_ip(ip);
    }
    h == "localhost"
        || !h.contains('.')
        || [".local", ".lan", ".home", ".internal", ".home.arpa", ".localdomain"]
            .iter()
            .any(|s| h.ends_with(s))
}

pub fn is_onion(host: &str) -> bool {
    host.trim_end_matches('.').to_ascii_lowercase().ends_with(".onion")
}

/// How `host` is reached under `route`.
///
/// * A server on your own network (umbrel.local, 192.168.x.x, a Tailscale
///   address) is always reached directly: Tor can't see your network, and
///   nothing leaves it.
/// * An onion address needs Tor.
/// * With Tor on, everything else goes through it, or not at all.
pub fn decide(route: &Route, host: &str) -> std::io::Result<Via> {
    let onion = is_onion(host);
    if !onion && is_local_host(host) {
        return Ok(Via::Direct);
    }
    match route {
        Route::Direct if onion => Err(std::io::Error::other(
            "this is an onion address: turn on Tor in Settings, Privacy, to use it",
        )),
        Route::Direct => Ok(Via::Direct),
        Route::Tor { port } => Ok(Via::Tor(*port)),
        Route::Blocked(why) => Err(std::io::Error::other(format!("Tor is on but isn't running: {why}"))),
    }
}

/// [`decide`] for the wallet's current route.
pub fn via(host: &str) -> std::io::Result<Via> {
    decide(&crate::route::current(), host)
}

const VER: u8 = 5;
const NO_AUTH: u8 = 0;
const USER_PASS: u8 = 2;

fn refused(code: u8) -> std::io::Error {
    let why = match code {
        1 => "Tor couldn't make the connection",
        2 => "not allowed",
        3 => "network unreachable",
        4 => "Tor couldn't reach the server",
        5 => "the server refused the connection",
        6 => "it took too long",
        _ => "the connection failed",
    };
    std::io::Error::other(format!("through Tor: {why}"))
}

fn bad(what: &str) -> std::io::Error {
    std::io::Error::other(format!("Tor's port answered unexpectedly ({what})"))
}

/// The CONNECT request for `host:port`, by name.
fn request(host: &str, port: u16) -> std::io::Result<Vec<u8>> {
    let name = host.trim_end_matches('.').as_bytes();
    if name.is_empty() || name.len() > 255 {
        return Err(std::io::Error::other("the server's name is too long"));
    }
    let mut req = vec![VER, 1, 0, 3, name.len() as u8];
    req.extend_from_slice(name);
    req.extend_from_slice(&port.to_be_bytes());
    Ok(req)
}

/// Username and password offered to Tor. Tor gives connections with
/// different ones separate paths through the network, so two servers can't
/// be linked by the exit they share.
fn credentials(host: &str) -> Vec<u8> {
    let user = host.trim_end_matches('.').as_bytes();
    let user = &user[..user.len().min(255)];
    let pass = b"sessions";
    let mut m = vec![1, user.len() as u8];
    m.extend_from_slice(user);
    m.push(pass.len() as u8);
    m.extend_from_slice(pass);
    m
}

/// How many bytes of the reply follow its first four, from the address type.
fn reply_rest(head: &[u8; 4]) -> std::io::Result<Option<usize>> {
    if head[0] != VER {
        return Err(bad("not SOCKS5"));
    }
    if head[1] != 0 {
        return Err(refused(head[1]));
    }
    Ok(match head[3] {
        1 => Some(4 + 2),
        4 => Some(16 + 2),
        // A name: its length byte comes first.
        3 => None,
        _ => return Err(bad("address type")),
    })
}

/// Connect to `host:port` through the SOCKS5 port on this device, within `timeout`.
pub fn connect(socks_port: u16, host: &str, port: u16, timeout: Duration) -> std::io::Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    let left = || deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], socks_port)), left())
        .map_err(|e| std::io::Error::new(e.kind(), format!("couldn't reach Tor on this device: {e}")))?;
    s.set_read_timeout(Some(left()))?;
    s.set_write_timeout(Some(left()))?;
    s.write_all(&[VER, 2, USER_PASS, NO_AUTH])?;
    let mut choice = [0u8; 2];
    s.read_exact(&mut choice)?;
    match choice {
        [VER, USER_PASS] => {
            s.write_all(&credentials(host))?;
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok)?;
            if ok[1] != 0 {
                return Err(bad("sign-in refused"));
            }
        }
        [VER, NO_AUTH] => {}
        _ => return Err(bad("no method")),
    }
    s.write_all(&request(host, port)?)?;
    s.set_read_timeout(Some(left()))?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head)?;
    let rest = match reply_rest(&head)? {
        Some(n) => n,
        None => {
            let mut len = [0u8; 1];
            s.read_exact(&mut len)?;
            len[0] as usize + 2
        }
    };
    let mut skip = vec![0u8; rest];
    s.read_exact(&mut skip)?;
    s.set_read_timeout(None)?;
    s.set_write_timeout(None)?;
    Ok(s)
}

/// [`connect`] for async sockets (the live-update connection).
pub async fn connect_async(socks_port: u16, host: &str, port: u16) -> std::io::Result<tokio::net::TcpStream> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", socks_port))
        .await
        .map_err(|e| std::io::Error::new(e.kind(), format!("couldn't reach Tor on this device: {e}")))?;
    s.write_all(&[VER, 2, USER_PASS, NO_AUTH]).await?;
    let mut choice = [0u8; 2];
    s.read_exact(&mut choice).await?;
    match choice {
        [VER, USER_PASS] => {
            s.write_all(&credentials(host)).await?;
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok).await?;
            if ok[1] != 0 {
                return Err(bad("sign-in refused"));
            }
        }
        [VER, NO_AUTH] => {}
        _ => return Err(bad("no method")),
    }
    s.write_all(&request(host, port)?).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    let rest = match reply_rest(&head)? {
        Some(n) => n,
        None => {
            let mut len = [0u8; 1];
            s.read_exact(&mut len).await?;
            len[0] as usize + 2
        }
    };
    let mut skip = vec![0u8; rest];
    s.read_exact(&mut skip).await?;
    Ok(s)
}

/// An async TCP connection to `host:port` the way the wallet's route says:
/// directly, or through Tor. Fails when Tor is wanted and isn't running.
pub async fn tcp(host: &str, port: u16) -> std::io::Result<tokio::net::TcpStream> {
    match via(host)? {
        Via::Direct => tokio::net::TcpStream::connect((host, port)).await,
        Via::Tor(socks_port) => connect_async(socks_port, host, port).await,
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// `tokio_tungstenite::connect_async_tls_with_config`, following the
/// wallet's route: a relay or mint on the internet is reached through Tor
/// when Tor is on (TLS still runs end to end, inside the Tor connection).
pub async fn connect_ws<R>(
    request: R,
    config: Option<tokio_tungstenite::tungstenite::protocol::WebSocketConfig>,
    disable_nagle: bool,
    connector: Option<tokio_tungstenite::Connector>,
) -> Result<(Ws, tokio_tungstenite::tungstenite::handshake::client::Response), tokio_tungstenite::tungstenite::Error>
where
    R: tokio_tungstenite::tungstenite::client::IntoClientRequest + Unpin,
{
    use tokio_tungstenite::tungstenite::{error::UrlError, Error};
    let request = request.into_client_request()?;
    let host = request.uri().host().ok_or(Error::Url(UrlError::NoHostName))?.to_string();
    let secure = matches!(request.uri().scheme_str(), Some("wss") | Some("https"));
    let port = request.uri().port_u16().unwrap_or(if secure { 443 } else { 80 });
    match via(&host).map_err(Error::Io)? {
        Via::Direct => tokio_tungstenite::connect_async_tls_with_config(request, config, disable_nagle, connector).await,
        Via::Tor(socks_port) => {
            let tcp = connect_async(socks_port, &host, port).await.map_err(Error::Io)?;
            if disable_nagle {
                let _ = tcp.set_nodelay(true);
            }
            tokio_tungstenite::client_async_tls_with_config(request, tcp, config, connector).await
        }
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub type Seen = Arc<Mutex<Vec<(String, u16, Option<String>)>>>;

    /// A SOCKS5 server on a thread: records (host, port, username) and
    /// connects every request to `to`. `auth`: insist on a username.
    /// `fail`: answer with this error code instead.
    pub fn proxy(to: u16, auth: bool, fail: Option<u8>) -> (u16, Seen) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen: Seen = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let log = log.clone();
                std::thread::spawn(move || -> Option<()> {
                    let mut h = [0u8; 2];
                    s.read_exact(&mut h).ok()?;
                    let mut methods = vec![0u8; h[1] as usize];
                    s.read_exact(&mut methods).ok()?;
                    let mut user = None;
                    if auth && methods.contains(&USER_PASS) {
                        s.write_all(&[VER, USER_PASS]).ok()?;
                        let mut a = [0u8; 2];
                        s.read_exact(&mut a).ok()?;
                        let mut u = vec![0u8; a[1] as usize];
                        s.read_exact(&mut u).ok()?;
                        let mut pl = [0u8; 1];
                        s.read_exact(&mut pl).ok()?;
                        let mut p = vec![0u8; pl[0] as usize];
                        s.read_exact(&mut p).ok()?;
                        user = Some(String::from_utf8(u).ok()?);
                        s.write_all(&[1, 0]).ok()?;
                    } else {
                        s.write_all(&[VER, NO_AUTH]).ok()?;
                    }
                    let mut r = [0u8; 5];
                    s.read_exact(&mut r).ok()?;
                    let mut name = vec![0u8; r[4] as usize];
                    s.read_exact(&mut name).ok()?;
                    let mut p = [0u8; 2];
                    s.read_exact(&mut p).ok()?;
                    log.lock().unwrap().push((String::from_utf8(name).ok()?, u16::from_be_bytes(p), user));
                    if let Some(code) = fail {
                        s.write_all(&[VER, code, 0, 1, 0, 0, 0, 0, 0, 0]).ok()?;
                        return None;
                    }
                    let mut far = TcpStream::connect(("127.0.0.1", to)).ok()?;
                    // A name in the reply, to exercise that form.
                    s.write_all(&[VER, 0, 0, 3, 2, b'o', b'k', 0, 0]).ok()?;
                    let (mut s2, mut far2) = (s.try_clone().ok()?, far.try_clone().ok()?);
                    std::thread::spawn(move || std::io::copy(&mut far2, &mut s2));
                    std::io::copy(&mut s, &mut far).ok()?;
                    Some(())
                });
            }
        });
        (port, seen)
    }

    /// Echoes one line back, upper-cased.
    #[cfg(test)]
    fn shout() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = s.read(&mut buf) {
                        let _ = s.write_all(buf[..n].to_ascii_uppercase().as_slice());
                    }
                });
            }
        });
        port
    }

    #[cfg(test)]
    #[test]
    fn which_way_each_kind_of_server_goes() {
        let tor = Route::Tor { port: 9 };
        let blocked = Route::Blocked("no library".into());
        // Your own network: always direct.
        for host in ["umbrel.local", "192.168.1.20", "100.90.1.2", "localhost", "mynode"] {
            for route in [&Route::Direct, &tor, &blocked] {
                assert_eq!(decide(route, host).unwrap(), Via::Direct, "{host} under {route:?}");
            }
        }
        // The internet: direct only while Tor is off; never direct while it is on.
        assert_eq!(decide(&Route::Direct, "electrum.example.com").unwrap(), Via::Direct);
        assert_eq!(decide(&tor, "electrum.example.com").unwrap(), Via::Tor(9));
        assert!(decide(&blocked, "electrum.example.com").unwrap_err().to_string().contains("no library"));
        // Onion: only through Tor.
        assert_eq!(decide(&tor, "abcdefghijklmnop.onion").unwrap(), Via::Tor(9));
        assert!(decide(&Route::Direct, "abcdefghijklmnop.ONION").unwrap_err().to_string().contains("turn on Tor"));
        assert!(decide(&blocked, "abcdefghijklmnop.onion").is_err());
    }

    #[cfg(test)]
    #[test]
    fn a_connection_through_the_proxy_names_the_server_and_carries_data() {
        let far = shout();
        for auth in [true, false] {
            let (port, seen) = proxy(far, auth, None);
            let mut s = connect(port, "abcdefghijklmnop.onion", 50001, Duration::from_secs(5)).unwrap();
            s.write_all(b"hello\n").unwrap();
            let mut back = [0u8; 6];
            s.read_exact(&mut back).unwrap();
            assert_eq!(&back, b"HELLO\n");
            let want_user = auth.then(|| "abcdefghijklmnop.onion".to_string());
            assert_eq!(*seen.lock().unwrap(), vec![("abcdefghijklmnop.onion".to_string(), 50001, want_user)]);
        }
    }

    #[cfg(test)]
    #[test]
    fn a_refusal_is_an_error_in_plain_words() {
        let (port, _) = proxy(1, true, Some(4));
        let e = connect(port, "electrum.example.com", 50002, Duration::from_secs(5)).unwrap_err();
        assert!(e.to_string().contains("couldn't reach the server"), "{e}");
        // Nothing listening where Tor should be.
        let e = connect(1, "electrum.example.com", 50002, Duration::from_secs(2)).unwrap_err();
        assert!(e.to_string().contains("couldn't reach Tor"), "{e}");
    }

    #[cfg(test)]
    #[tokio::test]
    async fn the_async_connection_does_the_same() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let far = shout();
        let (port, seen) = proxy(far, true, None);
        let mut s = connect_async(port, "electrum.example.com", 50002).await.unwrap();
        s.write_all(b"ping\n").await.unwrap();
        let mut back = [0u8; 5];
        s.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"PING\n");
        assert_eq!(seen.lock().unwrap()[0], ("electrum.example.com".to_string(), 50002, Some("electrum.example.com".to_string())));
        let (port, _) = proxy(1, false, Some(5));
        assert!(connect_async(port, "electrum.example.com", 50002).await.unwrap_err().to_string().contains("refused"));
    }

    #[cfg(test)]
    #[tokio::test]
    async fn a_websocket_goes_through_the_proxy_when_tor_is_on() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let _turn = crate::route::tests::TURN.lock().await;
        // A websocket server that answers each message with it reversed.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(s).await.ok()?;
                    while let Some(Ok(Message::Text(t))) = ws.next().await {
                        ws.send(Message::Text(t.chars().rev().collect::<String>().into())).await.ok()?;
                    }
                    Some(())
                });
            }
        });
        let (socks_port, seen) = proxy(ws_port, true, None);

        // Tor on: a relay named by a host only the proxy can place.
        crate::route::set(Route::Tor { port: socks_port });
        let (mut ws, _) = connect_ws("ws://relay.example.com:7777/", None, true, None).await.unwrap();
        ws.send(Message::Text("abc".into())).await.unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap(), Message::Text("cba".into()));
        assert_eq!(seen.lock().unwrap()[0], ("relay.example.com".to_string(), 7777, Some("relay.example.com".to_string())));

        // Tor wanted but not running: it fails, it doesn't go direct.
        crate::route::set(Route::Blocked("no library".into()));
        assert!(connect_ws("ws://relay.example.com:7777/", None, true, None).await.is_err());

        // Tor off: straight to the server (here, by its local address).
        crate::route::set(Route::Direct);
        let (mut ws, _) = connect_ws(format!("ws://127.0.0.1:{ws_port}/"), None, true, None).await.unwrap();
        ws.send(Message::Text("xy".into())).await.unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap(), Message::Text("yx".into()));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }
}
