//! A small SOCKS5 server (RFC 1928, with RFC 1929 username/password) that
//! hands every `CONNECT` to a [`Dialer`]. In the wallet the dialer is Tor;
//! in the tests it is a plain TCP connection.
//!
//! Only what the wallet's libraries use is served: `CONNECT` to a hostname,
//! an IPv4 or an IPv6 address. `BIND` and `UDP ASSOCIATE` are refused.

use std::future::Future;
use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::{Client, Isolation};

/// The username/password a client presented, if any.
pub(crate) type Auth = Option<(Vec<u8>, Vec<u8>)>;

/// Opens the far side of a connection.
pub(crate) trait Dialer: Clone + Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;
    fn dial(&self, host: String, port: u16, auth: Auth) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// Dials through Tor. The hostname goes to Tor as written (never resolved
/// here), so onion addresses work and no DNS query leaves the device.
#[derive(Clone)]
pub(crate) struct TorDialer {
    pub client: Client,
    pub isolation: Isolation,
}

impl Dialer for TorDialer {
    type Stream = arti_client::DataStream;

    async fn dial(&self, host: String, port: u16, auth: Auth) -> io::Result<Self::Stream> {
        let mut prefs = arti_client::StreamPrefs::new();
        prefs.set_isolation(self.isolation.token(auth));
        self.client
            .connect_with_prefs((host.as_str(), port), &prefs)
            .await
            .map_err(io::Error::other)
    }
}

/// The handshake must finish within this, so a stuck client can't hold a task.
const HANDSHAKE: Duration = Duration::from_secs(15);
/// Longest wait for Tor to open a connection (first use includes connecting
/// to the Tor network; onion services take several round trips).
const DIAL: Duration = Duration::from_secs(120);

const VER: u8 = 5;
const NO_AUTH: u8 = 0x00;
const USER_PASS: u8 = 0x02;
const NO_ACCEPTABLE: u8 = 0xff;
const CMD_CONNECT: u8 = 1;
const REP_OK: u8 = 0;
const REP_FAILURE: u8 = 1;
const REP_HOST_UNREACHABLE: u8 = 4;
const REP_CMD_NOT_SUPPORTED: u8 = 7;
const REP_ATYP_NOT_SUPPORTED: u8 = 8;

/// Accept connections until the task is aborted.
pub(crate) async fn serve<D: Dialer>(listener: TcpListener, dialer: D) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let dialer = dialer.clone();
                tokio::spawn(async move {
                    // A failed connection is the client's to report.
                    let _ = connection(stream, dialer).await;
                });
            }
            // Out of file descriptors or similar: back off, don't spin.
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

async fn connection<D: Dialer>(mut client: TcpStream, dialer: D) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    let (host, port, auth) = match tokio::time::timeout(HANDSHAKE, handshake(&mut client)).await {
        Ok(Ok(target)) => target,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "SOCKS handshake timed out")),
    };
    let mut far = match tokio::time::timeout(DIAL, dialer.dial(host, port, auth)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            reply(&mut client, REP_HOST_UNREACHABLE).await?;
            return Err(e);
        }
        Err(_) => {
            reply(&mut client, REP_HOST_UNREACHABLE).await?;
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Tor took too long to connect"));
        }
    };
    reply(&mut client, REP_OK).await?;
    tokio::io::copy_bidirectional(&mut client, &mut far).await?;
    Ok(())
}

async fn reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    // Bound address 0.0.0.0:0: clients don't use it for CONNECT.
    client.write_all(&[VER, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    client.flush().await
}

fn bad(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Read the greeting, optional username/password, and the request.
async fn handshake(client: &mut TcpStream) -> io::Result<(String, u16, Auth)> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    if head[0] != VER {
        return Err(bad("not SOCKS5"));
    }
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await?;

    let auth = if methods.contains(&USER_PASS) {
        client.write_all(&[VER, USER_PASS]).await?;
        let mut v = [0u8; 2];
        client.read_exact(&mut v).await?;
        if v[0] != 1 {
            return Err(bad("bad username/password version"));
        }
        let mut user = vec![0u8; v[1] as usize];
        client.read_exact(&mut user).await?;
        let mut plen = [0u8; 1];
        client.read_exact(&mut plen).await?;
        let mut pass = vec![0u8; plen[0] as usize];
        client.read_exact(&mut pass).await?;
        // Any pair is accepted: it only names an isolation group.
        client.write_all(&[1, 0]).await?;
        Some((user, pass))
    } else if methods.contains(&NO_AUTH) {
        client.write_all(&[VER, NO_AUTH]).await?;
        None
    } else {
        client.write_all(&[VER, NO_ACCEPTABLE]).await?;
        return Err(bad("no SOCKS method we accept"));
    };

    let mut req = [0u8; 4];
    client.read_exact(&mut req).await?;
    if req[0] != VER {
        return Err(bad("not SOCKS5"));
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            client.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name).await?;
            match String::from_utf8(name) {
                Ok(n) if !n.is_empty() => n,
                _ => {
                    reply(client, REP_FAILURE).await?;
                    return Err(bad("bad hostname"));
                }
            }
        }
        4 => {
            let mut a = [0u8; 16];
            client.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => {
            reply(client, REP_ATYP_NOT_SUPPORTED).await?;
            return Err(bad("unknown address type"));
        }
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await?;
    // Refused only once the whole request has been read: closing with part
    // of it unread makes Windows reset the connection, and the client can
    // lose this reply.
    if req[1] != CMD_CONNECT {
        reply(client, REP_CMD_NOT_SUPPORTED).await?;
        return Err(bad("only CONNECT is supported"));
    }
    Ok((host, u16::from_be_bytes(port), auth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Dials directly, and records what it was asked for.
    #[derive(Clone, Default)]
    struct Direct {
        seen: Arc<Mutex<Vec<(String, u16, Auth)>>>,
        refuse: bool,
    }

    impl Dialer for Direct {
        type Stream = TcpStream;
        async fn dial(&self, host: String, port: u16, auth: Auth) -> io::Result<TcpStream> {
            self.seen.lock().unwrap().push((host.clone(), port, auth));
            if self.refuse {
                return Err(io::Error::other("refused"));
            }
            // The tests name the echo server "echo.test": never resolved.
            let real = if host == "echo.test" { "127.0.0.1".to_string() } else { host };
            TcpStream::connect((real.as_str(), port)).await
        }
    }

    async fn echo() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        port
    }

    async fn proxy(d: Direct) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(serve(l, d));
        port
    }

    fn connect_request(host: &str, port: u16) -> Vec<u8> {
        let mut r = vec![5, 1, 0, 3, host.len() as u8];
        r.extend_from_slice(host.as_bytes());
        r.extend_from_slice(&port.to_be_bytes());
        r
    }

    #[tokio::test]
    async fn a_hostname_is_passed_on_unresolved_and_bytes_flow_both_ways() {
        let d = Direct::default();
        let (echo, proxy) = (echo().await, proxy(d.clone()).await);
        let mut c = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
        c.write_all(&[5, 1, 0]).await.unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).await.unwrap();
        assert_eq!(m, [5, 0]);
        c.write_all(&connect_request("echo.test", echo)).await.unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], REP_OK);
        c.write_all(b"hello tor").await.unwrap();
        let mut back = [0u8; 9];
        c.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"hello tor");
        assert_eq!(d.seen.lock().unwrap()[0], ("echo.test".to_string(), echo, None));
    }

    #[tokio::test]
    async fn username_and_password_reach_the_dialer() {
        let d = Direct::default();
        let (echo, proxy) = (echo().await, proxy(d.clone()).await);
        let mut c = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
        c.write_all(&[5, 2, 0, 2]).await.unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).await.unwrap();
        assert_eq!(m, [5, 2]);
        c.write_all(&[1, 5, b'm', b'i', b'n', b't', b's', 1, b'x']).await.unwrap();
        c.read_exact(&mut m).await.unwrap();
        assert_eq!(m, [1, 0]);
        c.write_all(&connect_request("echo.test", echo)).await.unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], REP_OK);
        assert_eq!(d.seen.lock().unwrap()[0].2, Some((b"mints".to_vec(), b"x".to_vec())));
    }

    #[tokio::test]
    async fn a_failed_dial_is_reported_to_the_client() {
        let d = Direct { refuse: true, ..Default::default() };
        let proxy = proxy(d).await;
        let mut c = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
        c.write_all(&[5, 1, 0]).await.unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).await.unwrap();
        c.write_all(&connect_request("nowhere.onion", 80)).await.unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], REP_HOST_UNREACHABLE);
    }

    #[tokio::test]
    async fn bind_and_udp_are_refused() {
        let proxy = proxy(Direct::default()).await;
        let mut c = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
        c.write_all(&[5, 1, 0]).await.unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).await.unwrap();
        c.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], REP_CMD_NOT_SUPPORTED);
    }
}
