use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("wrong passcode")]
    WrongPasscode,
    #[error("too many wrong passcodes. Try again in {wait_secs} seconds")]
    TooManyAttempts { wait_secs: u64 },
    #[error("the wallet is locked")]
    Locked,
    #[error("invalid recovery phrase: {0}")]
    InvalidMnemonic(String),
    #[error("account not found: {0}")]
    AccountNotFound(String),
    #[error("this account can't {0}")]
    Unsupported(String),
    /// A plain, user-facing validation message.
    #[error("{0}")]
    Invalid(String),
    /// `needed` is the amount asked for (rails report it before fees), so
    /// when the balance does reach it, the fee is what's short.
    #[error("{}", insufficient(*.needed, *.available))]
    InsufficientFunds { needed: u64, available: u64 },
    #[error("couldn't recognise that payment request")]
    UnrecognisedRequest,
    #[error("no route between these accounts")]
    NoRoute,
    #[error("amount required")]
    AmountRequired,
    #[error("network mismatch: {0}")]
    Network(String),
    #[error("{rail} error: {message}")]
    Rail { rail: String, message: String },
    #[error("storage error: {0}")]
    Storage(String),
    #[error("crypto error: {0}")]
    Crypto(String),
}

impl Error {
    pub fn rail(rail: impl Into<String>, e: impl std::fmt::Display) -> Self {
        Error::Rail {
            rail: rail.into(),
            message: e.to_string(),
        }
    }
}

impl serde::Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

fn insufficient(needed: u64, available: u64) -> String {
    if available >= needed {
        format!("This account's {available} sats don't cover the amount and the network fee")
    } else {
        format!("not enough funds: need {needed} sats, have {available} sats")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_by_the_fee_says_so() {
        let e = Error::InsufficientFunds { needed: 44_037, available: 44_037 };
        assert_eq!(e.to_string(), "This account's 44037 sats don't cover the amount and the network fee");
        let e = Error::InsufficientFunds { needed: 60_000, available: 44_037 };
        assert_eq!(e.to_string(), "not enough funds: need 60000 sats, have 44037 sats");
    }
}
