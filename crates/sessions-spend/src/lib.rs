//! Spending: buying gift cards through Bitrefill and keeping them.
//!
//! * [`toon`] reads the text format Bitrefill's server answers in.
//! * [`mcp`] is the transport: one tool call per HTTPS request.
//! * [`oauth`] is "Sign in with Bitrefill" (authorisation code with PKCE).
//! * [`bitrefill`] turns the server's answers into products, orders and cards.
//! * [`btcmap`] is BTC Map: the list of places that take bitcoin, kept and
//!   searched on the device.
//! * [`freedomia`] reads a Freedomia account's cards and balances, the way
//!   its own dashboard does, once the user has signed in on Freedomia's page.
//! * [`bitcoinwell`] checks what the user types in from their Bitcoin Well
//!   account (the Buy/Sell screen). It asks nothing of Bitcoin Well.
//! * [`hodlhodl`] is Hodl Hodl's API for buying from another person (the
//!   Buy/Sell screen): offers, a contract as the buyer, and the escrow check.
//! * [`cards`] is the saved cards: sealed one by one, so they can sit on disk
//!   and travel in the wallet backup without being readable there.
//!
//! Everything here is checked against Bitrefill's live server where that's
//! possible without buying anything (registering, the catalogue, a product);
//! what a purchase returns is read tolerantly and noted in [`bitrefill`].

pub mod barcode;
pub mod bitcoinwell;
pub mod bitrefill;
pub mod btcmap;
pub mod cards;
pub mod freedomia;
pub mod hodlhodl;
pub mod hodlsign;
pub mod mcp;
pub mod oauth;
pub mod toon;

/// What can go wrong talking to Bitrefill.
#[derive(Debug, thiserror::Error)]
pub enum SpendError {
    /// No sign-in, or it ran out and couldn't be renewed.
    #[error("Sign in to Bitrefill to continue")]
    SignedOut,
    /// The access token was refused: renew it and try once more.
    #[error("Bitrefill didn't accept the sign-in")]
    Unauthorized,
    #[error("Bitrefill is getting too many requests from this device. Wait a minute and try again")]
    RateLimited,
    /// Couldn't reach the server at all.
    #[error("Couldn't reach Bitrefill ({0})")]
    Offline(String),
    /// The server answered with an error of its own (`code` is theirs).
    #[error("Bitrefill: {message}")]
    Server { code: String, message: String },
    /// An answer we couldn't make sense of.
    #[error("Bitrefill sent an answer this version can't read ({0})")]
    Unreadable(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = SpendError> = std::result::Result<T, E>;

impl From<SpendError> for sessions_core::Error {
    fn from(e: SpendError) -> Self {
        sessions_core::Error::Invalid(e.to_string())
    }
}

impl From<reqwest::Error> for SpendError {
    fn from(e: reqwest::Error) -> Self {
        // The URL can carry a one-time code: leave it out of the message.
        let e = e.without_url();
        let why = if e.is_timeout() {
            "it took too long to answer".to_string()
        } else if e.is_connect() {
            "no connection".to_string()
        } else {
            e.to_string()
        };
        SpendError::Offline(why)
    }
}

/// Unix seconds.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
