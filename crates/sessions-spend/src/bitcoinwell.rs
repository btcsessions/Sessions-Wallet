//! Bitcoin Well: buying and selling bitcoin in Canada by Interac e-Transfer.
//!
//! Bitcoin Well has no public API, and nothing here asks anything of it.
//! What the wallet keeps, on this device only:
//!
//! * the user's **welltag**, for selling. Selling is paying the Lightning
//!   address `<welltag>@sell.btcw.app`: Bitcoin Well sells whatever arrives
//!   there and sends the dollars by e-Transfer (their help pages,
//!   2026-12-04; Canadian accounts only).
//! * for buying, **which Lightning address the user says they gave Bitcoin
//!   Well** for e-Transfer buys (so the wallet can tell when its own
//!   address has changed since), and **which app on the phone is their
//!   bank's**, for the "Open banking app" button.
//!
//! Until 0.1.90 the user also pasted in their e-Transfer details (recipient,
//! security question, answer, message) and a link to their bank. Those are
//! gone: the details are read on Bitcoin Well's own buy page each time.
//! [`had_pasted_details`] finds a file from then so it can be rewritten
//! without them.
//!
//! Every field is checked for shape only. Whether a welltag exists is found
//! out by paying it: the pay sheet asks the address itself.

use serde::{Deserialize, Serialize};

/// Bitcoin Well's buy page: the e-Transfer instructions are shown there.
pub const BUY_PAGE: &str = "https://app.bitcoinwell.com/v2/buy";
/// Bitcoin Well's "Wallets" page: where the address buys are sent to is set.
pub const WALLETS_PAGE: &str = "https://app.bitcoinwell.com/account-settings/wallet-management";
/// The host of every sell address.
pub const SELL_HOST: &str = "sell.btcw.app";

/// What can be wrong with what was typed.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BitcoinWellError {
    #[error("Enter your welltag: the name before @sell.btcw.app in your Bitcoin Well sell address")]
    NoWelltag,
    #[error("A welltag is letters, numbers, dots, dashes and underscores, with no spaces")]
    BadWelltag,
    #[error("That isn't a Bitcoin Well sell address. It ends in @sell.btcw.app")]
    OtherHost,
    #[error("That isn't a Lightning address")]
    BadAddress,
    #[error("That app can't be used")]
    BadApp,
}

pub type Result<T, E = BitcoinWellError> = std::result::Result<T, E>;

impl From<BitcoinWellError> for sessions_core::Error {
    fn from(e: BitcoinWellError) -> Self {
        sessions_core::Error::Invalid(e.to_string())
    }
}

/// The app the user banks with, picked from the apps on their phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankApp {
    /// Its Android package name, `ca.example.bank`.
    pub package: String,
    /// Its name as the phone shows it.
    pub label: String,
}

/// What's kept on this device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Details {
    /// Lower case, without the host. Empty: selling isn't set up.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub welltag: String,
    /// The Lightning address the user says Bitcoin Well sends e-Transfer
    /// buys to. Their word: the wallet can't see Bitcoin Well's side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buys_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank_app: Option<BankApp>,
}

impl Details {
    /// Selling is set up.
    pub fn is_set_up(&self) -> bool {
        !self.welltag.is_empty()
    }

    /// Nothing is kept: no file is needed.
    pub fn is_empty(&self) -> bool {
        *self == Details::default()
    }

    /// The Lightning address that sells whatever is paid to it.
    pub fn sell_address(&self) -> Option<String> {
        self.is_set_up().then(|| format!("{}@{SELL_HOST}", self.welltag))
    }
}

/// What a file from 0.1.90 or earlier could hold that isn't kept any more.
const PASTED: [&str; 5] = ["sendTo", "question", "answer", "message", "bankLink"];

/// The saved file (as JSON) still has pasted e-Transfer details or a bank
/// link from before 0.1.91 in it: it's to be written again without them.
pub fn had_pasted_details(saved: &serde_json::Value) -> bool {
    PASTED.iter().any(|k| saved.get(k).is_some())
}

/// A Lightning address as the wallet gives it: `name@host.tld`, lower case.
pub fn lightning_address(typed: &str) -> Result<String> {
    let a = typed.trim().to_ascii_lowercase();
    let ok = match a.split_once('@') {
        Some((name, host)) => {
            !name.is_empty()
                && a.len() <= 200
                && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_' | '+'))
                && host.contains('.')
                && !host.starts_with('.')
                && !host.ends_with('.')
                && host.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-'))
        }
        None => false,
    };
    if ok {
        Ok(a)
    } else {
        Err(BitcoinWellError::BadAddress)
    }
}

/// An app picked from the phone's list: a real-looking package name and a
/// name to show (control characters dropped, kept short).
pub fn bank_app(package: &str, label: &str) -> Result<BankApp> {
    let package = package.trim();
    let ok = (3..=255).contains(&package.len())
        && package.contains('.')
        && !package.starts_with('.')
        && !package.ends_with('.')
        && package.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    if !ok {
        return Err(BitcoinWellError::BadApp);
    }
    let label: String = label.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    Ok(BankApp {
        package: package.to_string(),
        label: if label.is_empty() { package.to_string() } else { label },
    })
}

/// A welltag from what was typed: the tag alone, or the whole sell address
/// (with or without a `lightning:` in front, as a copied address can have).
pub fn welltag(typed: &str) -> Result<String> {
    let typed = typed.trim();
    let typed = match typed.get(..10) {
        Some(head) if head.eq_ignore_ascii_case("lightning:") => &typed[10..],
        _ => typed,
    };
    let (name, host) = match typed.split_once('@') {
        Some((name, host)) => (name, Some(host)),
        None => (typed, None),
    };
    if let Some(host) = host {
        if !host.eq_ignore_ascii_case(SELL_HOST) {
            return Err(BitcoinWellError::OtherHost);
        }
    }
    if name.is_empty() {
        return Err(BitcoinWellError::NoWelltag);
    }
    let name = name.to_ascii_lowercase();
    let ok = name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
    if !ok {
        return Err(BitcoinWellError::BadWelltag);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_welltag_alone_or_the_whole_sell_address() {
        assert_eq!(welltag("satoshi123").unwrap(), "satoshi123");
        assert_eq!(welltag("  Satoshi123 ").unwrap(), "satoshi123");
        assert_eq!(welltag("satoshi123@sell.btcw.app").unwrap(), "satoshi123");
        assert_eq!(welltag("Satoshi123@SELL.btcw.app").unwrap(), "satoshi123");
        assert_eq!(welltag("lightning:satoshi123@sell.btcw.app").unwrap(), "satoshi123");
        assert_eq!(welltag("LIGHTNING:sat.o-shi_1@sell.btcw.app").unwrap(), "sat.o-shi_1");
    }

    #[test]
    fn a_welltag_that_cannot_be_one() {
        assert_eq!(welltag(""), Err(BitcoinWellError::NoWelltag));
        assert_eq!(welltag("   "), Err(BitcoinWellError::NoWelltag));
        assert_eq!(welltag("@sell.btcw.app"), Err(BitcoinWellError::NoWelltag));
        assert_eq!(welltag("two words"), Err(BitcoinWellError::BadWelltag));
        assert_eq!(welltag("sat/oshi"), Err(BitcoinWellError::BadWelltag));
        assert_eq!(welltag("satöshi"), Err(BitcoinWellError::BadWelltag));
        assert_eq!(welltag(&"a".repeat(65)), Err(BitcoinWellError::BadWelltag));
        // Someone else's Lightning address is not a sell address.
        assert_eq!(welltag("satoshi@breez.tips"), Err(BitcoinWellError::OtherHost));
        assert_eq!(welltag("satoshi@sell.btcw.app.evil.example"), Err(BitcoinWellError::OtherHost));
        assert_eq!(welltag("satoshi@evil@sell.btcw.app"), Err(BitcoinWellError::OtherHost));
    }

    #[test]
    fn the_sell_address_is_the_welltag_at_bitcoin_wells_host() {
        let d = Details { welltag: welltag("Satoshi123@sell.btcw.app").unwrap(), ..Details::default() };
        assert!(d.is_set_up());
        assert_eq!(d.sell_address().as_deref(), Some("satoshi123@sell.btcw.app"));
        assert_eq!(Details::default().sell_address(), None);
        assert!(!Details::default().is_set_up());
        assert!(Details::default().is_empty() && !d.is_empty());
    }

    #[test]
    fn the_pages_opened_are_bitcoin_wells_own() {
        assert_eq!(BUY_PAGE, "https://app.bitcoinwell.com/v2/buy");
        assert_eq!(WALLETS_PAGE, "https://app.bitcoinwell.com/account-settings/wallet-management");
    }

    #[test]
    fn a_lightning_address_is_a_name_at_a_host() {
        assert_eq!(lightning_address(" Sessions@Breez.tips ").unwrap(), "sessions@breez.tips");
        assert_eq!(lightning_address("a.b-c_d+1@pay.example.com").unwrap(), "a.b-c_d+1@pay.example.com");
        for bad in ["", "sessions", "@breez.tips", "sessions@", "sessions@breez", "sessions@.tips", "sessions@breez.", "two words@breez.tips", "a@b@breez.tips", "sessions@breez.tips/x", "lightning:sessions@breez.tips"] {
            assert_eq!(lightning_address(bad), Err(BitcoinWellError::BadAddress), "{bad:?}");
        }
        assert!(lightning_address(&format!("{}@breez.tips", "a".repeat(200))).is_err());
    }

    #[test]
    fn a_bank_app_is_a_package_and_a_name() {
        let a = bank_app("ca.example.bank", "  Prairie Bank\n").unwrap();
        assert_eq!((a.package.as_str(), a.label.as_str()), ("ca.example.bank", "Prairie Bank"));
        // No name: the package stands in.
        assert_eq!(bank_app("ca.example.bank", " ").unwrap().label, "ca.example.bank");
        assert_eq!(bank_app("ca.example.bank", &"x".repeat(300)).unwrap().label.chars().count(), 80);
        for bad in ["", "bank", ".ca.bank", "ca.bank.", "ca.example.bank;rm", "ca/example", "https://bank.example.ca", "ca.example bank", "intent:#Intent;end"] {
            assert_eq!(bank_app(bad, "Bank"), Err(BitcoinWellError::BadApp), "{bad:?}");
        }
    }

    #[test]
    fn what_is_kept_reads_back_and_older_files_still_open() {
        let d = Details {
            welltag: "satoshi123".into(),
            buys_to: Some("sessions@breez.tips".into()),
            bank_app: Some(bank_app("ca.example.bank", "Prairie Bank").unwrap()),
        };
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, r#"{"welltag":"satoshi123","buysTo":"sessions@breez.tips","bankApp":{"package":"ca.example.bank","label":"Prairie Bank"}}"#);
        assert_eq!(serde_json::from_str::<Details>(&json).unwrap(), d);
        // Buying alone (no welltag) is kept too.
        let buy_only = Details { buys_to: Some("sessions@breez.tips".into()), ..Details::default() };
        assert_eq!(serde_json::to_string(&buy_only).unwrap(), r#"{"buysTo":"sessions@breez.tips"}"#);
        // A field a later version adds, or one missing, doesn't stop it opening.
        let d: Details = serde_json::from_str(r#"{"welltag":"a","later":1}"#).unwrap();
        assert_eq!(d.welltag, "a");
        assert_eq!(serde_json::from_str::<Details>("{}").unwrap(), Details::default());
    }

    /// A file from 0.1.90: the welltag is kept, the pasted e-Transfer
    /// details and the bank link are not read, and it's known to need
    /// writing again.
    #[test]
    fn a_file_from_before_drops_the_pasted_details() {
        let old = r#"{"welltag":"satoshi123","sendTo":"buy@example.ca","question":"What is your Welltag?","answer":"Blue Heron 42","message":"satoshi123","bankLink":"https://bank.example.ca/login"}"#;
        let value: serde_json::Value = serde_json::from_str(old).unwrap();
        assert!(had_pasted_details(&value));
        let d: Details = serde_json::from_value(value).unwrap();
        assert_eq!(d, Details { welltag: "satoshi123".into(), ..Details::default() });
        let again = serde_json::to_string(&d).unwrap();
        assert_eq!(again, r#"{"welltag":"satoshi123"}"#);
        for gone in ["Blue Heron", "example.ca", "question", "bankLink"] {
            assert!(!again.contains(gone));
        }
        // One with only a bank link, or only an answer, counts too; a new one doesn't.
        assert!(had_pasted_details(&serde_json::json!({ "welltag": "a", "bankLink": "https://x.ca" })));
        assert!(had_pasted_details(&serde_json::json!({ "welltag": "a", "answer": "x" })));
        assert!(!had_pasted_details(&serde_json::from_str(&again).unwrap()));
        assert!(!had_pasted_details(&serde_json::json!({ "buysTo": "a@b.c", "bankApp": { "package": "a.b", "label": "B" } })));
    }
}
