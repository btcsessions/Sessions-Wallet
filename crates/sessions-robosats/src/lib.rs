//! RoboSats: buying and selling bitcoin with another person over Lightning,
//! with no account. Each side locks a bond (a Lightning payment that is held,
//! not taken), and a coordinator, one of several independent ones, holds the
//! seller's sats until the seller says the money arrived.
//!
//! This crate is the parts that need no wallet: a robot's identity and keys
//! (`identity`), the coordinators and what they take (`federation`), their
//! API (`api`) and the trade chat (`chat`). The app's `robosats.rs` keeps the
//! trades and moves nothing itself: every payment is one the person taps.

pub mod api;
pub mod chat;
pub mod federation;
pub mod identity;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// Tor isn't there to carry the request.
    #[error("Couldn't connect privately: {0}")]
    Tor(String),
    /// Tor is up but the coordinator didn't answer.
    #[error("The coordinator couldn't be reached: {0}")]
    Unreachable(String),
    /// The coordinator said no, in its own words.
    #[error("{message}")]
    Refused { code: u64, message: String },
    #[error("The coordinator's answer wasn't understood: {0}")]
    Unreadable(String),
    #[error("This trade's robot key couldn't be used: {0}")]
    Key(String),
}

pub type Result<T> = std::result::Result<T, Error>;
