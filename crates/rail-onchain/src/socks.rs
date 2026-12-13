//! Electrum servers through Tor: the wallet speaks Electrum over its own
//! sockets, so it does the SOCKS5 handshake itself (see `sessions_tor::socks`).

pub(crate) use sessions_tor::socks::{connect, connect_async, is_onion, via, Via, TOR_CONNECT, TOR_REPLY};
