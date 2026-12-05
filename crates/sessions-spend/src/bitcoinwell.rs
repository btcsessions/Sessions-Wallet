//! Bitcoin Well: buying and selling bitcoin in Canada by Interac e-Transfer.
//!
//! Bitcoin Well has no public API, and nothing here asks anything of it.
//! What the wallet keeps is what the user copies out of their own Bitcoin
//! Well account, once:
//!
//! * their **welltag**. Selling is paying the Lightning address
//!   `<welltag>@sell.btcw.app`: Bitcoin Well sells whatever arrives there
//!   and sends the dollars by e-Transfer (their help pages, 2026-12-04;
//!   Canadian accounts only).
//! * their **e-Transfer details** for buying: who to send to, the security
//!   question and answer, and the message. Bitcoin Well shows these on its
//!   buy page; they differ per account, so none is written into the wallet.
//! * optionally a **link to their bank's sign-in page**, for the "Open
//!   banking app" button.
//!
//! Every field is checked for shape only. Whether a welltag exists is found
//! out by paying it: the pay sheet asks the address itself.

use serde::{Deserialize, Serialize};

/// Bitcoin Well's own site, where the user copies their details from.
pub const SITE: &str = "https://bitcoinwell.com";
/// The host of every sell address.
pub const SELL_HOST: &str = "sell.btcw.app";
/// The longest a line of the e-Transfer details may be.
const MAX_LINE: usize = 200;

/// What can be wrong with what was typed.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BitcoinWellError {
    #[error("Enter your welltag: the name before @sell.btcw.app in your Bitcoin Well sell address")]
    NoWelltag,
    #[error("A welltag is letters, numbers, dots, dashes and underscores, with no spaces")]
    BadWelltag,
    #[error("That isn't a Bitcoin Well sell address. It ends in @sell.btcw.app")]
    OtherHost,
    #[error("\"Send to\" is an email address, like the one on Bitcoin Well's buy page")]
    BadEmail,
    #[error("The bank link must start with https://")]
    BadLink,
    #[error("{0} is too long")]
    TooLong(&'static str),
}

pub type Result<T, E = BitcoinWellError> = std::result::Result<T, E>;

impl From<BitcoinWellError> for sessions_core::Error {
    fn from(e: BitcoinWellError) -> Self {
        sessions_core::Error::Invalid(e.to_string())
    }
}

/// What's kept on this device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Details {
    /// Lower case, without the host. Empty: not set up.
    pub welltag: String,
    /// The e-Transfer recipient (an email address).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The user's bank's sign-in page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank_link: Option<String>,
}

impl Details {
    pub fn is_set_up(&self) -> bool {
        !self.welltag.is_empty()
    }

    /// The Lightning address that sells whatever is paid to it.
    pub fn sell_address(&self) -> Option<String> {
        self.is_set_up().then(|| format!("{}@{SELL_HOST}", self.welltag))
    }

    /// There is enough here to send an e-Transfer with.
    pub fn can_buy(&self) -> bool {
        self.send_to.is_some()
    }
}

/// What the form sends. Everything as typed.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Edit {
    pub welltag: String,
    pub send_to: String,
    pub question: String,
    pub answer: String,
    pub message: String,
    pub bank_link: String,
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

/// One line of the e-Transfer details: trimmed, or nothing when left empty.
fn line(typed: &str, what: &'static str) -> Result<Option<String>> {
    let typed: String = typed.trim().chars().filter(|c| !c.is_control()).collect();
    if typed.chars().count() > MAX_LINE {
        return Err(BitcoinWellError::TooLong(what));
    }
    Ok((!typed.is_empty()).then_some(typed))
}

fn email(typed: &str) -> Result<Option<String>> {
    let Some(typed) = line(typed, "\"Send to\"")? else {
        return Ok(None);
    };
    let ok = match typed.split_once('@') {
        Some((name, host)) => !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.') && !host.contains('@') && !typed.chars().any(char::is_whitespace),
        None => false,
    };
    if !ok {
        return Err(BitcoinWellError::BadEmail);
    }
    Ok(Some(typed))
}

/// A page to open in the browser: HTTPS, nothing odd in it.
pub fn link_ok(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    link.len() <= 600 && !link.chars().any(|c| c.is_whitespace() || c.is_control()) && !authority.is_empty() && !authority.contains('@') && authority.contains('.')
}

fn link(typed: &str) -> Result<Option<String>> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    // A bank's address typed without the https:// in front.
    let whole = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
    if !link_ok(&whole) {
        return Err(BitcoinWellError::BadLink);
    }
    Ok(Some(whole))
}

/// The details to keep, from what the form holds. The welltag is needed;
/// the rest can be filled in later.
pub fn details(edit: &Edit) -> Result<Details> {
    Ok(Details {
        welltag: welltag(&edit.welltag)?,
        send_to: email(&edit.send_to)?,
        question: line(&edit.question, "The security question")?,
        answer: line(&edit.answer, "The answer")?,
        message: line(&edit.message, "The message")?,
        bank_link: link(&edit.bank_link)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(welltag: &str) -> Edit {
        Edit { welltag: welltag.into(), ..Edit::default() }
    }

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
        let d = details(&edit("Satoshi123@sell.btcw.app")).unwrap();
        assert!(d.is_set_up());
        assert_eq!(d.sell_address().as_deref(), Some("satoshi123@sell.btcw.app"));
        assert!(!d.can_buy());
        assert_eq!(Details::default().sell_address(), None);
        assert!(!Details::default().is_set_up());
    }

    #[test]
    fn the_etransfer_details_are_kept_as_typed_and_trimmed() {
        let d = details(&Edit {
            welltag: "satoshi123".into(),
            send_to: "  buy@example.ca ".into(),
            question: " What is your Welltag? ".into(),
            answer: "Blue Heron 42".into(),
            message: "satoshi123\n".into(),
            bank_link: "".into(),
        })
        .unwrap();
        assert_eq!(d.send_to.as_deref(), Some("buy@example.ca"));
        assert_eq!(d.question.as_deref(), Some("What is your Welltag?"));
        // Capitals and spaces inside an answer matter to the bank.
        assert_eq!(d.answer.as_deref(), Some("Blue Heron 42"));
        assert_eq!(d.message.as_deref(), Some("satoshi123"));
        assert_eq!(d.bank_link, None);
        assert!(d.can_buy());
    }

    #[test]
    fn empty_lines_are_nothing_and_long_ones_are_refused() {
        let d = details(&Edit { welltag: "a".into(), send_to: "  ".into(), question: "\t".into(), ..Edit::default() }).unwrap();
        assert_eq!((d.send_to, d.question, d.answer, d.message), (None, None, None, None));
        let long = "x".repeat(201);
        assert_eq!(details(&Edit { welltag: "a".into(), answer: long.clone(), ..Edit::default() }), Err(BitcoinWellError::TooLong("The answer")));
        assert_eq!(details(&Edit { welltag: "a".into(), message: long, ..Edit::default() }), Err(BitcoinWellError::TooLong("The message")));
        // The welltag is the one thing that's needed.
        assert_eq!(details(&Edit { send_to: "buy@example.ca".into(), ..Edit::default() }), Err(BitcoinWellError::NoWelltag));
    }

    #[test]
    fn send_to_is_an_email_address() {
        for bad in ["buy", "buy@", "@example.ca", "buy@example", "buy @example.ca", "buy@example.ca.", "a@b@example.ca"] {
            assert_eq!(details(&Edit { welltag: "a".into(), send_to: bad.into(), ..Edit::default() }), Err(BitcoinWellError::BadEmail), "{bad}");
        }
    }

    #[test]
    fn the_bank_link_is_https_and_can_be_typed_without_it() {
        let with = |l: &str| details(&Edit { welltag: "a".into(), bank_link: l.into(), ..Edit::default() });
        assert_eq!(with("https://bank.example.ca/login").unwrap().bank_link.as_deref(), Some("https://bank.example.ca/login"));
        assert_eq!(with(" bank.example.ca ").unwrap().bank_link.as_deref(), Some("https://bank.example.ca"));
        for bad in ["http://bank.example.ca", "javascript://alert(1)", "https://", "https://user@bank.example.ca", "https://bank example.ca", "bank", "intent://bank.example.ca"] {
            assert_eq!(with(bad), Err(BitcoinWellError::BadLink), "{bad}");
        }
        assert!(!link_ok(&format!("https://bank.example.ca/{}", "a".repeat(600))));
    }

    #[test]
    fn what_is_kept_reads_back_and_older_files_still_open() {
        let d = details(&Edit { welltag: "satoshi123".into(), send_to: "buy@example.ca".into(), answer: "x".into(), ..Edit::default() }).unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, r#"{"welltag":"satoshi123","sendTo":"buy@example.ca","answer":"x"}"#);
        assert_eq!(serde_json::from_str::<Details>(&json).unwrap(), d);
        // A field a later version adds, or one missing, doesn't stop it opening.
        let d: Details = serde_json::from_str(r#"{"welltag":"a","later":1}"#).unwrap();
        assert_eq!(d.welltag, "a");
        assert_eq!(serde_json::from_str::<Details>("{}").unwrap(), Details::default());
    }
}
