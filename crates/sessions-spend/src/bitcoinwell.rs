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

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Bitcoin Well's buy page: the e-Transfer instructions are shown there.
pub const BUY_PAGE: &str = "https://app.bitcoinwell.com/v2/buy";
/// Bitcoin Well's "Wallets" page: where the address buys are sent to is set.
pub const WALLETS_PAGE: &str = "https://app.bitcoinwell.com/account-settings/wallet-management";
/// The host of every sell address.
/// The signed-in app's front page: the sell and bill pages are reached from
/// it (their own addresses haven't been seen, so none is guessed).
pub const HOME_PAGE: &str = "https://app.bitcoinwell.com/";
/// What Bitcoin Well charges.
pub const RATES_PAGE: &str = "https://bitcoinwell.com/rates";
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
    #[error("That isn't a bitcoin address. Copy it again from Bitcoin Well")]
    NoBitcoinAddress,
    #[error("Give it a name")]
    NoName,
    #[error("Keep names to 40 letters")]
    LongName,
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
    /// The bitcoin address the user said Bitcoin Well sends buys to, and the
    /// account it belongs to (0.1.114: buying is on-chain).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buys_address: Option<BuysAddress>,
    /// The address this device last confirmed for each payee (by its id) and
    /// for selling (under [`SELL`]). Never synced: every device confirms an
    /// address for itself before paying it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub confirmed: BTreeMap<String, Confirmed>,
    /// What this device has sent to payees, newest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<BillPayment>,
}

/// The key the sell address is confirmed under in [`Details::confirmed`].
pub const SELL: &str = "sell";
/// Payments kept per device.
pub const MAX_HISTORY: usize = 400;
pub const MAX_PAYEES: usize = 40;
pub const MAX_NAME: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuysAddress {
    pub address: String,
    pub account: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmed {
    pub address: String,
    /// Unix seconds.
    pub at: u64,
}

/// One payment this device sent to a payee.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BillPayment {
    pub payee: String,
    /// The address it went to (a payee's address can be replaced later).
    pub address: String,
    pub at: u64,
    pub sats: u64,
    /// What that was in money at the wallet's own price when sent, in
    /// hundredths (cents).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fiat_cents: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub currency: String,
    /// The account it was paid from, and its name then.
    pub account: String,
    pub account_name: String,
    /// The wallet's own id for the payment, when it was known at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment: Option<String>,
    /// What it was in every currency the wallet had a price for when it was
    /// sent, in hundredths, by currency code (0.1.117). `fiat_cents` and
    /// `currency` above stay filled for older versions.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fiat: BTreeMap<String, u64>,
    /// The same for a currency that wasn't recorded then: worked out later
    /// from the price at that time, looked up once and kept. Shown as
    /// "about", never as the recorded figure.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fiat_about: BTreeMap<String, u64>,
}

/// A currency code as kept: up to four capital letters.
pub fn currency_code(typed: &str) -> String {
    typed.chars().filter(|c| c.is_ascii_alphabetic()).take(4).collect::<String>().to_uppercase()
}

impl BillPayment {
    /// Currency codes cleaned, and never more than a handful of them.
    pub fn tidy(&mut self) {
        self.currency = currency_code(&self.currency);
        for map in [&mut self.fiat, &mut self.fiat_about] {
            *map = std::mem::take(map).into_iter().map(|(c, v)| (currency_code(&c), v)).filter(|(c, _)| c.len() >= 3).take(MAX_CURRENCIES).collect();
        }
    }

    /// Keep a looked-up figure for a currency that wasn't recorded. Never
    /// over a recorded one.
    pub fn note_about(&mut self, currency: &str, cents: u64) -> bool {
        let c = currency_code(currency);
        if c.len() < 3 || self.fiat.contains_key(&c) || (self.currency == c && self.fiat_cents.is_some()) || self.fiat_about.len() >= MAX_CURRENCIES {
            return false;
        }
        self.fiat_about.insert(c, cents) != Some(cents)
    }
}

/// How many currencies one payment keeps a figure in.
pub const MAX_CURRENCIES: usize = 12;

/// A bill payee: Bitcoin Well gives each one its own bitcoin address, and
/// whatever is sent to it pays that bill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Payee {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub biller: String,
    pub address: String,
    /// When it was added (unix seconds): the list is in this order.
    pub added_at: u64,
    /// When the address was last set, on whichever device.
    pub changed_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SellAddress {
    pub address: String,
    pub changed_at: u64,
}

/// What linked devices share: the payees and the sell address. It rides in
/// the backup's `layouts` map (see `backup::WELL`). The addresses in it are
/// only ever *proposals* to a device: each one pays an address only after
/// confirming it for itself (see [`standing`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shared {
    /// By id. A map, not a list, so two devices that each add a payee
    /// while apart both keep theirs when their backups merge.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub payees: BTreeMap<String, Payee>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sell: Option<SellAddress>,
}

/// Where a saved address stands on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Standing {
    /// The one this device confirmed: it can be paid.
    Confirmed,
    /// It arrived from a linked device and hasn't been confirmed here yet.
    New,
    /// It is not the one this device confirmed. Paying stops.
    Changed,
}

/// The tripwire: an address is paid only if it is exactly the one this
/// device last confirmed.
pub fn standing(address: &str, confirmed: Option<&Confirmed>) -> Standing {
    match confirmed {
        None => Standing::New,
        Some(c) if c.address == address => Standing::Confirmed,
        Some(_) => Standing::Changed,
    }
}

/// A bitcoin address as typed, pasted or scanned (a `bitcoin:` link is
/// fine), checked for `network` and written the one standard way.
pub fn bitcoin_address(typed: &str, network: bitcoin::Network) -> Result<String> {
    let t = typed.trim();
    let t = match t.get(..8) {
        Some(head) if head.eq_ignore_ascii_case("bitcoin:") => &t[8..],
        _ => t,
    };
    let t = t.split('?').next().unwrap_or("").trim();
    if t.is_empty() {
        return Err(BitcoinWellError::NoBitcoinAddress);
    }
    // bech32 addresses may be written in capitals (QR codes do).
    let lower = t.to_ascii_lowercase();
    let t = if lower.starts_with("bc1") || lower.starts_with("tb1") || lower.starts_with("bcrt1") { lower.as_str() } else { t };
    t.parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>()
        .ok()
        .and_then(|a| a.require_network(network).ok())
        .map(|a| a.to_string())
        .ok_or(BitcoinWellError::NoBitcoinAddress)
}

/// A payee's name or biller: tidy, and not too long.
pub fn name(typed: &str, required: bool) -> Result<String> {
    let n: String = typed.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).collect();
    if n.chars().count() > MAX_NAME {
        return Err(BitcoinWellError::LongName);
    }
    if required && n.is_empty() {
        return Err(BitcoinWellError::NoName);
    }
    Ok(n)
}

/// Is this Bitcoin Well's Lightning sell address (`…@sell.btcw.app`)?
/// Lightning is switched off there (December 2026): what is sent to one may
/// not be retrievable, so the wallet refuses to pay it.
pub fn is_lightning_sell(typed: &str) -> bool {
    let t = typed.trim();
    let t = match t.get(..10) {
        Some(head) if head.eq_ignore_ascii_case("lightning:") => &t[10..],
        _ => t,
    };
    t.rsplit_once('@').is_some_and(|(_, host)| host.trim().eq_ignore_ascii_case(SELL_HOST))
}

pub const LIGHTNING_SELL_OFF: &str = "Bitcoin Well has Lightning selling switched off for now, and sats sent to this address may not come back. Sell from the Bitcoin Well tile instead: it uses your on-chain sell address.";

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
    fn a_bill_payment_keeps_its_figure_in_each_currency_and_reads_older_files() {
        // A line written by 0.1.114 to 0.1.116: one figure, one currency.
        let old: BillPayment = serde_json::from_str(r#"{"payee":"p1","address":"bc1q","at":1,"sats":38420,"fiatCents":3480,"currency":"USD","account":"spending","accountName":"Spending"}"#).unwrap();
        assert!(old.fiat.is_empty() && old.fiat_about.is_empty());
        // Written back, it is as an older version expects: no new keys.
        let back = serde_json::to_value(&old).unwrap();
        assert!(back.get("fiat").is_none() && back.get("fiatAbout").is_none());
        assert_eq!(back["fiatCents"], 3480);

        let mut p = old.clone();
        // A looked-up figure is kept once, for a currency that wasn't recorded.
        assert!(p.note_about("cad", 4760));
        assert!(!p.note_about("CAD", 4760));
        assert_eq!(p.fiat_about.get("CAD"), Some(&4760));
        // Never over the recorded one, in either form.
        assert!(!p.note_about("USD", 1));
        p.fiat.insert("EUR".into(), 3000);
        assert!(!p.note_about("EUR", 1));
        assert!(!p.note_about("x", 1));
        // Codes are cleaned on the way in.
        let mut n = BillPayment { currency: "c$a d".into(), fiat: [("usd".to_string(), 1), ("<b>".to_string(), 2), ("CAD".to_string(), 3)].into(), ..BillPayment::default() };
        n.tidy();
        assert_eq!(n.currency, "CAD");
        assert_eq!(n.fiat.keys().cloned().collect::<Vec<_>>(), ["CAD", "USD"]);
        let round: BillPayment = serde_json::from_value(serde_json::to_value(&n).unwrap()).unwrap();
        assert_eq!(round, n);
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
            ..Details::default()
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

    #[test]
    fn an_address_is_paid_only_if_it_is_the_one_this_device_confirmed() {
        let a = "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy";
        let b = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        assert_eq!(standing(a, None), Standing::New);
        assert_eq!(standing(a, Some(&Confirmed { address: a.into(), at: 1 })), Standing::Confirmed);
        assert_eq!(standing(b, Some(&Confirmed { address: a.into(), at: 1 })), Standing::Changed);
        // Not even a different spelling of the same address passes: it must be exact.
        assert_eq!(standing(&b.to_uppercase(), Some(&Confirmed { address: b.into(), at: 1 })), Standing::Changed);
    }

    #[test]
    fn a_bitcoin_address_is_checked_and_written_one_way() {
        use bitcoin::Network::Bitcoin;
        let a = "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy";
        assert_eq!(bitcoin_address(&format!("  {a}\n"), Bitcoin).unwrap(), a);
        assert_eq!(bitcoin_address(&format!("bitcoin:{a}?amount=0.01"), Bitcoin).unwrap(), a);
        assert_eq!(bitcoin_address("BC1QAR0SRRR7XFKVY5L643LYDNW9RE59GTZZWF5MDQ", Bitcoin).unwrap(), "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq");
        for bad in ["", "hello", "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLz", "satoshi@sell.btcw.app", "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx", "lnbc1u1pexample"] {
            assert_eq!(bitcoin_address(bad, Bitcoin), Err(BitcoinWellError::NoBitcoinAddress), "{bad}");
        }
    }

    #[test]
    fn the_lightning_sell_address_is_recognised_however_it_is_written() {
        for yes in ["satoshi@sell.btcw.app", " Satoshi@SELL.btcw.app ", "lightning:satoshi@sell.btcw.app"] {
            assert!(is_lightning_sell(yes), "{yes}");
        }
        for no in ["satoshi@btcw.app", "satoshi@sell.btcw.app.evil.com", "sell.btcw.app", "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy", "ben@breez.tips"] {
            assert!(!is_lightning_sell(no), "{no}");
        }
    }

    #[test]
    fn names_are_tidied_and_kept_short() {
        assert_eq!(name("  Power \t bill ", true).unwrap(), "Power bill");
        assert_eq!(name("", false).unwrap(), "");
        assert_eq!(name(" ", true), Err(BitcoinWellError::NoName));
        assert_eq!(name(&"x".repeat(41), true), Err(BitcoinWellError::LongName));
    }

    #[test]
    fn a_file_from_before_bills_still_reads_and_an_older_app_reads_a_new_one() {
        let old: Details = serde_json::from_str(r#"{"welltag":"satoshi","buysTo":"ben@breez.tips"}"#).unwrap();
        assert_eq!((old.welltag.as_str(), old.buys_to.as_deref(), old.confirmed.len(), old.history.len()), ("satoshi", Some("ben@breez.tips"), 0, 0));
        // What an old version writes back keeps its own fields and nothing else: the same text as before.
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"welltag":"satoshi","buysTo":"ben@breez.tips"}"#);
        // A shared list from a newer version with fields this one doesn't know still reads.
        let s: Shared = serde_json::from_str(r#"{"payees":{"a1":{"name":"Power","address":"3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy","changedAt":5,"somethingNew":true}},"later":1}"#).unwrap();
        assert_eq!((s.payees.len(), s.payees["a1"].name.as_str(), s.sell.is_none()), (1, "Power", true));
    }
}
