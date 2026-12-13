//! Which way the wallet's connections go: directly, or through Tor.
//!
//! One setting for the whole program, decided when the wallet is unlocked
//! (see [`crate::apply`]). Everything that opens a connection asks here.
//! When Tor is wanted but couldn't be started the answer is [`Route::Blocked`]
//! and connections fail: nothing quietly goes out directly instead.

use std::sync::RwLock;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Tor is off: connect as usual.
    Direct,
    /// Through Tor's SOCKS5 port on this device.
    Tor { port: u16 },
    /// Tor is on but isn't running (the reason, in plain words). Connections
    /// must fail, not go direct.
    Blocked(String),
}

static ROUTE: RwLock<Route> = RwLock::new(Route::Direct);

/// A port nothing listens on: where connections are sent while blocked, so
/// they fail at once.
const NOWHERE: &str = "socks5h://127.0.0.1:1";

/// Tor is slower to open a connection (several hops; an onion service takes
/// a few round trips more), so clients wait longer for one.
pub const TOR_CONNECT_TIMEOUT: Duration = Duration::from_secs(40);

pub fn current() -> Route {
    ROUTE.read().map(|r| r.clone()).unwrap_or_else(|e| e.into_inner().clone())
}

pub fn set(route: Route) {
    match ROUTE.write() {
        Ok(mut r) => *r = route,
        Err(e) => *e.into_inner() = route,
    }
}

/// Is Tor meant to be carrying the wallet's connections right now?
pub fn tor_wanted() -> bool {
    current() != Route::Direct
}

/// The SOCKS5 proxy to use, if any. `socks5h`: the far host's name (or onion
/// address) is resolved by Tor, never looked up on this device.
pub fn socks_url() -> Option<String> {
    match current() {
        Route::Direct => None,
        Route::Tor { port } => Some(format!("socks5h://127.0.0.1:{port}")),
        Route::Blocked(_) => Some(NOWHERE.to_string()),
    }
}

/// `(host, port)` of the SOCKS5 proxy, for libraries that take it in parts.
/// `Err` while blocked, with the reason.
pub fn socks_addr() -> Result<Option<(String, u16)>, String> {
    match current() {
        Route::Direct => Ok(None),
        Route::Tor { port } => Ok(Some(("127.0.0.1".to_string(), port))),
        Route::Blocked(why) => Err(format!("Tor is on but isn't running: {why}")),
    }
}

/// Make an HTTP client follow the route. Call it last on the builder.
///
/// The route is looked up for every request, so a client that is kept for a
/// long time still follows a change.
pub fn http(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let builder = builder.proxy(reqwest::Proxy::custom(|_| socks_url()));
    if tor_wanted() {
        builder.connect_timeout(TOR_CONNECT_TIMEOUT)
    } else {
        builder
    }
}

/// A plain HTTP client that follows the route.
pub fn client() -> reqwest::Client {
    http(reqwest::Client::builder()).build().unwrap_or_default()
}

/// What the Tor Project's own check says about a request from this wallet.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorCheck {
    /// The request arrived through Tor.
    pub is_tor: bool,
    /// The address it arrived from: a Tor exit when `is_tor`, otherwise yours.
    pub ip: String,
}

/// Where the check is asked.
pub const CHECK_URL: &str = "https://check.torproject.org/api/ip";

/// Ask the Tor Project whether a request sent the way the wallet's
/// connections go arrives through Tor. A real round trip, so it proves the
/// route works, not just that the setting is on.
pub async fn check() -> Result<TorCheck, String> {
    check_at(CHECK_URL).await
}

async fn check_at(url: &str) -> Result<TorCheck, String> {
    #[derive(serde::Deserialize)]
    struct Answer {
        #[serde(rename = "IsTor")]
        is_tor: bool,
        #[serde(rename = "IP")]
        ip: String,
    }
    let client = http(reqwest::Client::builder().timeout(Duration::from_secs(60))).build().map_err(|e| e.to_string())?;
    let response = client.get(url).send().await.map_err(|e| match current() {
        Route::Blocked(why) => format!("Tor is on but isn't running: {why}"),
        _ if e.is_timeout() => "No answer in time".to_string(),
        _ => format!("Couldn't reach the check: {e}"),
    })?;
    let body = response.text().await.map_err(|e| e.to_string())?;
    let a: Answer = serde_json::from_str(&body).map_err(|_| "The check gave an answer the wallet couldn't read".to_string())?;
    Ok(TorCheck { is_tor: a.is_tor, ip: a.ip })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    /// The route is one setting for the process, so tests that change it take turns.
    pub(crate) static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A tiny web server: answers every request with "hello".
    async fn web() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello").await;
                });
            }
        });
        port
    }

    /// A tiny SOCKS5 server that sends every connection to `to` and records
    /// the host names it was asked for.
    async fn socks(to: u16) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut h = [0u8; 2];
                    s.read_exact(&mut h).await.ok()?;
                    let mut methods = vec![0u8; h[1] as usize];
                    s.read_exact(&mut methods).await.ok()?;
                    s.write_all(&[5, 0]).await.ok()?;
                    let mut r = [0u8; 4];
                    s.read_exact(&mut r).await.ok()?;
                    let host = match r[3] {
                        3 => {
                            let mut n = [0u8; 1];
                            s.read_exact(&mut n).await.ok()?;
                            let mut name = vec![0u8; n[0] as usize];
                            s.read_exact(&mut name).await.ok()?;
                            String::from_utf8(name).ok()?
                        }
                        1 => {
                            let mut a = [0u8; 4];
                            s.read_exact(&mut a).await.ok()?;
                            std::net::Ipv4Addr::from(a).to_string()
                        }
                        _ => return None,
                    };
                    let mut p = [0u8; 2];
                    s.read_exact(&mut p).await.ok()?;
                    log.lock().unwrap().push(host);
                    let mut far = TcpStream::connect(("127.0.0.1", to)).await.ok()?;
                    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.ok()?;
                    tokio::io::copy_bidirectional(&mut s, &mut far).await.ok()?;
                    Some(())
                });
            }
        });
        (port, seen)
    }

    #[tokio::test]
    async fn http_follows_the_route_and_never_resolves_names_itself() {
        let _turn = TURN.lock().await;
        let web = web().await;
        let (proxy, seen) = socks(web).await;
        // Built while direct, and kept: it must still follow later changes.
        set(Route::Direct);
        let kept = client();

        let direct = kept.get(format!("http://127.0.0.1:{web}/")).send().await.unwrap().text().await.unwrap();
        assert_eq!(direct, "hello");
        assert!(seen.lock().unwrap().is_empty(), "direct means not through the proxy");

        // Through the proxy: a name only the proxy could know how to reach.
        set(Route::Tor { port: proxy });
        let body = kept.get("http://somewhere.onion/").send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "hello");
        assert_eq!(*seen.lock().unwrap(), vec!["somewhere.onion".to_string()]);

        // Blocked: fails, and nothing reaches the server directly.
        set(Route::Blocked("no library".into()));
        assert!(kept.get(format!("http://127.0.0.1:{web}/")).send().await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(socks_addr().unwrap_err().contains("no library"));

        set(Route::Direct);
        assert_eq!(socks_addr(), Ok(None));
    }

    #[tokio::test]
    async fn the_check_reads_the_answer_and_explains_failures() {
        let _turn = TURN.lock().await;
        // A stand-in for the check page.
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"IsTor":true,"IP":"185.220.101.1"}"#;
                    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                });
            }
        });
        let (proxy, seen) = socks(port).await;
        set(Route::Tor { port: proxy });
        let got = check_at("http://check.example/api/ip").await.unwrap();
        assert_eq!(got, TorCheck { is_tor: true, ip: "185.220.101.1".into() });
        assert_eq!(*seen.lock().unwrap(), vec!["check.example".to_string()], "asked through the proxy");
        set(Route::Blocked("no library".into()));
        assert!(check_at("http://check.example/api/ip").await.unwrap_err().contains("isn't running"));
        set(Route::Direct);
    }
}
