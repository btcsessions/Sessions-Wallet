//! Hodl Hodl: buying bitcoin from another person, with the coins held in a
//! 2-of-3 escrow until the money has arrived.
//!
//! This is a client for Hodl Hodl's own API (`hodlhodl.com/api/docs`, read
//! 2026-12-06). What it does, and what it leaves alone:
//!
//! * **Offers** are public: listing and reading one need no key.
//! * **Everything else** needs the user's API key (made on Hodl Hodl's site,
//!   sent as a bearer token; it expires after a year).
//! * A contract is made **as the buyer**, on a sell offer. The buyer signs
//!   nothing on the usual path: the seller releases the coins.
//! * The **signature key** is only used to send a `release_address` with a
//!   new contract (`hmac` over `<api key>:<nonce>`), so each trade can pay
//!   out to a fresh address of this wallet's. Without it Hodl Hodl uses the
//!   one address saved in the account.
//! * Before the escrow is confirmed its address is checked against its
//!   script here ([`check_escrow`]): the script must be a plain 2-of-3 and
//!   the address must be that script's. Which of the three keys is whose is
//!   **not** checked: Hodl Hodl doesn't document how the keys are derived.
//! * Not here: selling (signing a release), disputes, feedback and sending
//!   chat messages. The API has no way to do the last three.
//!
//! The answers' shapes are the documentation's own examples
//! (`tests/fixtures/hodlhodl-*.json`) and one recorded public offers answer.
//! Amounts arrive as decimal text; sats are worked out without floats.

use bitcoin::hashes::{sha256, Hash, HashEngine, Hmac, HmacEngine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Where the API lives.
pub const API: &str = "https://hodlhodl.com/api/v1";
/// Hodl Hodl's own site: chat, disputes and feedback happen there.
pub const SITE: &str = "https://hodlhodl.com";
/// Where an API key (and the signature key) is made.
pub const KEYS_PAGE: &str = "https://accounts.hodlhodl.com/accounts/edit";
/// The most an answer may weigh.
const MAX_BODY: usize = 2 * 1024 * 1024;

/// What can go wrong.
#[derive(Debug, thiserror::Error)]
pub enum HodlError {
    #[error("Connect your Hodl Hodl account first")]
    NoKey,
    /// Hodl Hodl turned the key down (wrong, removed, or past its year).
    #[error("Hodl Hodl didn't accept your API key. Keys expire after a year: make a new one on Hodl Hodl and connect again")]
    BadKey,
    #[error("Hodl Hodl is getting too many requests from this device. Wait a minute and try again")]
    RateLimited,
    #[error("Couldn't reach Hodl Hodl ({0})")]
    Offline(String),
    #[error("Hodl Hodl isn't available just now. Try again in a few minutes")]
    Unavailable,
    #[error("Hodl Hodl no longer has that")]
    NotFound,
    #[error("Hodl Hodl couldn't answer just now (error {0})")]
    Server(u16),
    /// Hodl Hodl said no, in its own words.
    #[error("{0}")]
    Refused(String),
    #[error("Hodl Hodl sent an answer this version can't read ({0})")]
    Unreadable(String),
    /// The escrow didn't pass this wallet's own check.
    #[error("{0}")]
    Escrow(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = HodlError> = std::result::Result<T, E>;

impl From<HodlError> for sessions_core::Error {
    fn from(e: HodlError) -> Self {
        sessions_core::Error::Invalid(e.to_string())
    }
}

impl From<reqwest::Error> for HodlError {
    fn from(e: reqwest::Error) -> Self {
        let e = e.without_url();
        let why = if e.is_timeout() {
            "it took too long to answer".to_string()
        } else if e.is_connect() {
            "no connection".to_string()
        } else {
            e.to_string()
        };
        HodlError::Offline(why)
    }
}

/// Same stack as the rest of Spend. Redirects are not followed: a bearer
/// token must never be carried to another address.
pub fn client() -> Result<reqwest::Client> {
    sessions_tor::route::http(reqwest::Client::builder()
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; SessionsWallet/",
            env!("CARGO_PKG_VERSION"),
            "; +https://github.com/btcsessions/Sessions-Wallet)"
        ))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(30))
        ).build()
        .map_err(HodlError::from)
}

/// A page of Hodl Hodl's own, over HTTPS (and nothing that merely ends in its name).
pub fn url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.to_ascii_lowercase();
    !host.is_empty()
        && !host.contains('@')
        && !host.contains(':')
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && (host == "hodlhodl.com" || host.ends_with(".hodlhodl.com"))
}

/// An API key or signature key as pasted: one run of ordinary characters.
pub fn key_ok(key: &str) -> bool {
    (16..=256).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '=' | '+' | '/'))
}

/// An id from Hodl Hodl, safe to put in a path.
fn id_ok(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ── reading values ──────────────────────────────────────────────────────────

fn text(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

fn whole(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Bitcoin written as a decimal ("0.00531400") to sats, exactly.
pub fn btc_to_sats(amount: &str) -> Option<u64> {
    let amount = amount.trim();
    let (int, frac) = amount.split_once('.').unwrap_or((amount, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !int.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) || frac.len() > 8 {
        return None;
    }
    let int: u64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let frac: u64 = format!("{frac:0<8}").parse().ok()?;
    int.checked_mul(100_000_000)?.checked_add(frac)
}

fn sats(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::String(s) => btc_to_sats(s),
        Value::Number(n) => btc_to_sats(&n.to_string()),
        _ => None,
    }
}

// ── what the screens show ───────────────────────────────────────────────────

/// The other person in a trade, as Hodl Hodl describes them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Trader {
    pub login: String,
    /// "online", "recently_online" or "offline".
    pub online: String,
    /// A share of 1 (0.99 is 99%); `None` before their first rating.
    pub rating: Option<f64>,
    pub trades: u64,
    pub verified: bool,
    pub strong_hodler: bool,
    pub average_payment_minutes: Option<u64>,
    pub average_release_minutes: Option<u64>,
    pub days_since_last_trade: Option<u64>,
    /// How many traders have blocked them.
    pub blocked_by: u64,
    pub country: Option<String>,
    /// Their page on Hodl Hodl (only kept when it is Hodl Hodl's own).
    pub url: Option<String>,
}

fn trader(v: &Value) -> Trader {
    Trader {
        login: text(v, "login").unwrap_or_default(),
        online: text(v, "online_status").unwrap_or_else(|| "offline".into()),
        rating: num(v, "rating").filter(|r| (0.0..=1.0).contains(r)),
        trades: whole(v, "trades_count").unwrap_or(0),
        verified: flag(v, "verified"),
        strong_hodler: flag(v, "strong_hodler"),
        average_payment_minutes: whole(v, "average_payment_time_minutes"),
        average_release_minutes: whole(v, "average_release_time_minutes"),
        days_since_last_trade: whole(v, "days_since_last_trade"),
        blocked_by: whole(v, "blocked_by").unwrap_or(0),
        country: text(v, "country").filter(|c| c != "Global"),
        url: text(v, "url").filter(|u| url_ok(u)),
    }
}

/// One way a seller takes payment. The instruction's text only comes with a contract.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Instruction {
    pub id: String,
    pub version: String,
    pub method_id: String,
    /// "Interac e-transfer".
    pub method: String,
    /// "Online payment system", "Bank wire"…
    pub kind: String,
}

/// A kind of payment a buyer will pay by (a buyer's offer lists these; the
/// seller answers with one of their own saved payment details of that kind).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Method {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// One of the user's own saved payment details ("payment method
/// instructions"): what a buyer is shown to pay them by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MyInstruction {
    pub id: String,
    pub version: String,
    pub method_id: String,
    /// The user's own name for it ("My e-Transfer").
    pub name: String,
    /// What the buyer will be shown.
    pub details: String,
}

/// An offer: someone selling bitcoin (`side` "sell": this user can buy) or
/// someone buying it (`side` "buy": this user can sell to them).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Offer {
    pub id: String,
    /// "sell" or "buy": what the offer's maker does.
    pub side: String,
    pub version: String,
    pub currency: String,
    /// The currency's price for one bitcoin.
    pub price: f64,
    /// Over (or under) the market, in percent, when the offer follows an exchange.
    pub premium_percent: Option<f64>,
    pub rate_source: Option<String>,
    /// Least and most of the currency one trade can be for.
    pub min: f64,
    pub max: f64,
    /// A lower cap on a first trade with this seller.
    pub first_trade_limit: Option<f64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub payment_window_minutes: u64,
    pub confirmations: u64,
    pub working_now: bool,
    pub experienced_only: bool,
    pub country: Option<String>,
    /// What Hodl Hodl takes from this user, as a share (0.005 is 0.5%); only on a single offer read with a key.
    pub fee_rate: Option<f64>,
    /// A seller's ways to be paid (sell offers).
    pub instructions: Vec<Instruction>,
    /// The kinds of payment a buyer pays by (buy offers).
    pub methods: Vec<Method>,
    pub trader: Trader,
}

fn offer(v: &Value) -> Option<Offer> {
    // Only on-chain bitcoin: nothing else can be bought or sold here.
    let side = text(v, "side").filter(|s| s == "sell" || s == "buy")?;
    if text(v, "asset_layer").is_some_and(|l| l != "BTC") || text(v, "asset_code").is_some_and(|a| a != "BTC") {
        return None;
    }
    let id = text(v, "id").filter(|i| id_ok(i))?;
    let price = num(v, "price").filter(|p| *p > 0.0)?;
    let premium = match (text(v, "exchange_price_unit").as_deref(), num(v, "exchange_price_deviation")) {
        (Some("%"), Some(d)) => Some(if text(v, "exchange_price_sign").as_deref() == Some("-") { -d } else { d }),
        _ => None,
    };
    let instructions = v
        .get("payment_method_instructions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|i| {
                    Some(Instruction {
                        id: text(i, "id")?,
                        version: text(i, "version")?,
                        method_id: text(i, "payment_method_id").unwrap_or_default(),
                        method: text(i, "payment_method_name")?,
                        kind: text(i, "payment_method_type").unwrap_or_default(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let methods = v
        .get("payment_methods")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    Some(Method {
                        id: text(m, "id")?,
                        name: text(m, "name")?,
                        kind: text(m, "type").unwrap_or_default(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let fee = v.get("fee").cloned().unwrap_or(Value::Null);
    Some(Offer {
        side,
        methods,
        version: text(v, "version")?,
        currency: text(v, "currency_code")?,
        price,
        premium_percent: premium,
        rate_source: text(v, "exchange_rate_provider"),
        min: num(v, "min_amount").unwrap_or(0.0),
        max: num(v, "max_amount").unwrap_or(0.0),
        first_trade_limit: num(v, "first_trade_limit").filter(|l| *l > 0.0),
        title: text(v, "title"),
        description: text(v, "description"),
        payment_window_minutes: whole(v, "payment_window_minutes").unwrap_or(0),
        confirmations: whole(v, "confirmations").unwrap_or(0),
        working_now: v.get("working_now").and_then(Value::as_bool).unwrap_or(true),
        experienced_only: flag(v, "for_experienced_users"),
        country: text(v, "country").filter(|c| c != "Global"),
        fee_rate: num(&fee, "your_fee_rate"),
        instructions,
        trader: trader(v.get("trader").unwrap_or(&Value::Null)),
        id,
    })
}

/// The escrow of a contract.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Escrow {
    /// Not there until both sides' keys are in.
    pub address: Option<String>,
    pub witness_script: Option<String>,
    /// Which of the account's keys this escrow uses (`m/index`).
    pub index: Option<u32>,
    pub you_confirmed: bool,
    pub counterparty_confirmed: bool,
    pub confirmations: u64,
    pub deposited_sat: u64,
    pub released_sat: u64,
    pub deposit_txid: Option<String>,
    pub release_txid: Option<String>,
}

/// A trade.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contract {
    pub id: String,
    /// "buyer" or "seller".
    pub role: String,
    /// pending, depositing, in_progress, paid, completed, canceled, disputed, resolved.
    pub status: String,
    pub canceled_status: Option<String>,
    pub dispute_status: Option<String>,
    /// "device", "server_seed", or nothing.
    pub signer_mode: Option<String>,
    /// A payout is waiting for this user's signature ("release" or "refund").
    pub pending_release: Option<String>,
    pub can_be_canceled: bool,
    /// The money, as Hodl Hodl writes it ("500.00").
    pub value: String,
    pub currency: String,
    pub price: Option<f64>,
    pub volume_sat: u64,
    /// What reaches the buyer after Hodl Hodl's and the network's fees.
    pub to_buyer_sat: Option<u64>,
    pub exchange_fee_sat: Option<u64>,
    pub network_fee_sat: Option<u64>,
    /// Where the coins go when released. Only the buyer is told.
    pub release_address: Option<String>,
    pub confirmations_needed: u64,
    pub payment_window_minutes: u64,
    pub payment_seconds_left: Option<u64>,
    pub deposit_seconds_left: Option<u64>,
    pub payment_method: Option<String>,
    /// The seller's own words on how to pay.
    pub payment_details: Option<String>,
    pub created_at: Option<String>,
    pub counterparty: Trader,
    pub escrow: Escrow,
}

fn contract(v: &Value) -> Result<Contract> {
    let unreadable = |what: &str| HodlError::Unreadable(format!("a contract without {what}"));
    let id = text(v, "id").filter(|i| id_ok(i)).ok_or_else(|| unreadable("an id"))?;
    let status = text(v, "status").ok_or_else(|| unreadable("a status"))?;
    let role = text(v, "your_role").ok_or_else(|| unreadable("a role"))?;
    let e = v.get("escrow").cloned().unwrap_or(Value::Null);
    let breakdown = v.get("volume_breakdown").cloned().unwrap_or(Value::Null);
    let instruction = v.get("payment_method_instruction").cloned().unwrap_or(Value::Null);
    Ok(Contract {
        id,
        role,
        status,
        canceled_status: text(v, "canceled_status"),
        dispute_status: text(v, "dispute_status"),
        signer_mode: text(v, "signer_mode"),
        pending_release: text(v, "pending_release"),
        can_be_canceled: flag(v, "can_be_canceled"),
        value: text(v, "value").ok_or_else(|| unreadable("a value"))?,
        currency: text(v, "currency_code").ok_or_else(|| unreadable("a currency"))?,
        price: num(v, "price"),
        volume_sat: sats(v, "volume").ok_or_else(|| unreadable("a volume"))?,
        to_buyer_sat: sats(&breakdown, "goes_to_buyer"),
        exchange_fee_sat: sats(&breakdown, "exchange_fee"),
        network_fee_sat: sats(&breakdown, "transaction_fee"),
        release_address: text(v, "release_address"),
        confirmations_needed: whole(v, "confirmations").unwrap_or(0),
        payment_window_minutes: whole(v, "payment_window_minutes").unwrap_or(0),
        payment_seconds_left: whole(v, "payment_window_time_left_seconds"),
        deposit_seconds_left: whole(v, "depositing_window_time_left_seconds"),
        payment_method: text(&instruction, "payment_method_name"),
        payment_details: text(&instruction, "details"),
        created_at: text(v, "created_at"),
        counterparty: trader(v.get("counterparty").unwrap_or(&Value::Null)),
        escrow: Escrow {
            address: text(&e, "address"),
            witness_script: text(&e, "witness_script"),
            index: whole(&e, "index").and_then(|i| u32::try_from(i).ok()),
            you_confirmed: flag(&e, "you_confirmed"),
            counterparty_confirmed: flag(&e, "counterparty_confirmed"),
            confirmations: whole(&e, "confirmations").unwrap_or(0),
            deposited_sat: sats(&e, "amount_deposited").unwrap_or(0),
            released_sat: sats(&e, "amount_released").unwrap_or(0),
            deposit_txid: text(&e, "deposit_transaction_id"),
            release_txid: text(&e, "release_transaction_id"),
        },
    })
}

impl Contract {
    /// Over, one way or another: nothing more will happen to it.
    pub fn finished(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "canceled" | "resolved")
    }
}

/// A line of a trade's chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    pub text: String,
    pub author: String,
    pub from_admin: bool,
    pub sent_at: String,
}

/// The account the key belongs to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Me {
    pub login: String,
    pub trades: u64,
    pub rating: Option<f64>,
    /// The account's escrow key, public half: each contract's key is a child of it.
    pub xpub: Option<String>,
    /// The escrow seed, sealed with the payment password. Never leaves the
    /// native side: it isn't written out with the rest.
    #[serde(skip)]
    pub encrypted_seed: Option<String>,
}

// ── asking ──────────────────────────────────────────────────────────────────

/// Hodl Hodl's own words for a refusal, made readable.
fn refusal(body: &Value) -> Option<String> {
    let errors = body.get("validation_errors")?.as_object()?;
    let mut lines = Vec::new();
    for (field, messages) in errors {
        let messages: Vec<&str> = match messages {
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            Value::String(s) => vec![s.as_str()],
            _ => vec![],
        };
        for m in messages {
            let m = m.trim();
            if m.is_empty() {
                continue;
            }
            // "id" and "base" say nothing to a person; other fields name what is wrong.
            let line = if matches!(field.as_str(), "id" | "base") {
                m.to_string()
            } else {
                format!("{} {m}", field.replace('_', " "))
            };
            let mut c = line.chars();
            let line = match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => continue,
            };
            lines.push(line.chars().take(200).collect::<String>());
        }
    }
    (!lines.is_empty()).then(|| format!("Hodl Hodl says: {}", lines.join(". ")))
}

/// The outline of the last answer to each kind of request, for "Copy details
/// for support": names and kinds only, never a value. This is how an answer
/// that doesn't read can be put right without anyone pasting their trades.
static SHAPES: std::sync::Mutex<std::collections::BTreeMap<&'static str, String>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// What [`SHAPES`] holds, as lines.
pub fn shapes() -> Vec<String> {
    SHAPES.lock().map(|m| m.iter().map(|(what, shape)| format!("{what}: {shape}")).collect()).unwrap_or_default()
}

async fn send(what: &'static str, request: reqwest::RequestBuilder) -> Result<Value> {
    let response = request.header(reqwest::header::ACCEPT, "application/json").send().await?;
    let status = response.status().as_u16();
    if status == 401 || status == 403 {
        return Err(HodlError::BadKey);
    }
    if status == 429 {
        return Err(HodlError::RateLimited);
    }
    if status == 503 {
        return Err(HodlError::Unavailable);
    }
    if (300..400).contains(&status) {
        return Err(HodlError::Server(status));
    }
    let bytes = response.bytes().await?;
    if bytes.len() > MAX_BODY {
        return Err(HodlError::Unreadable("too long".into()));
    }
    let body: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) if status == 404 => return Err(HodlError::NotFound),
        Err(_) if status >= 400 => return Err(HodlError::Server(status)),
        Err(_) => return Err(HodlError::Unreadable("not JSON".into())),
    };
    if let Ok(mut shapes) = SHAPES.lock() {
        let shape: String = outline(&body).chars().take(3000).collect();
        shapes.insert(what, format!("{status} {shape}"));
    }
    if body.get("status").and_then(Value::as_str) == Some("success") && (200..300).contains(&status) {
        return Ok(body);
    }
    if let Some(said) = refusal(&body) {
        return Err(HodlError::Refused(said));
    }
    match body.get("error_code").and_then(Value::as_str) {
        Some("not_found") => Err(HodlError::NotFound),
        Some("rate_limit_exceeded") => Err(HodlError::RateLimited),
        Some("not_available") => Err(HodlError::Unavailable),
        Some(code) => Err(HodlError::Refused(format!("Hodl Hodl says: {}", code.replace('_', " ")))),
        None if status == 404 => Err(HodlError::NotFound),
        None if status >= 400 => Err(HodlError::Server(status)),
        None => Err(HodlError::Unreadable("no status".into())),
    }
}

fn authed(request: reqwest::RequestBuilder, key: &str) -> Result<reqwest::RequestBuilder> {
    if key.is_empty() {
        return Err(HodlError::NoKey);
    }
    if !key_ok(key) {
        return Err(HodlError::BadKey);
    }
    Ok(request.bearer_auth(key))
}

/// What to look for.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Search {
    /// "CAD".
    pub currency: String,
    /// Only offers that take this much of the currency.
    pub amount: Option<f64>,
    /// "sell" (people selling: the default) or "buy" (people buying).
    pub side: Option<String>,
}

impl Search {
    /// The side asked for: "buy" only when it says so.
    pub fn side(&self) -> &'static str {
        if self.side.as_deref() == Some("buy") {
            "buy"
        } else {
            "sell"
        }
    }
}

/// A currency code as Hodl Hodl writes them.
pub fn currency_ok(code: &str) -> bool {
    (3..=5).contains(&code.len()) && code.chars().all(|c| c.is_ascii_uppercase())
}

/// Offers for a currency, best for this user first: people selling,
/// cheapest first; or people buying, the one paying most first. One request. It
/// needs no key, but with one Hodl Hodl answers as it would for that user
/// (its website shows a signed-in user offers the keyless list leaves out).
pub async fn offers(http: &reqwest::Client, base: &str, key: Option<&str>, search: &Search) -> Result<Vec<Offer>> {
    if !currency_ok(&search.currency) {
        return Err(HodlError::Invalid("Pick a currency".into()));
    }
    let side = search.side();
    let mut query = vec![
        ("filters[side]", side.to_string()),
        ("filters[asset_code]", "BTC".to_string()),
        ("filters[currency_code]", search.currency.clone()),
        ("filters[include_global]", "true".to_string()),
        ("sort[by]", "price".to_string()),
        ("sort[direction]", if side == "buy" { "desc" } else { "asc" }.to_string()),
        ("pagination[limit]", "100".to_string()),
    ];
    if let Some(amount) = search.amount.filter(|a| a.is_finite() && *a > 0.0) {
        query.push(("filters[amount]", format!("{amount:.2}")));
    }
    let mut request = http.get(format!("{base}/offers")).query(&query);
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        request = authed(request, key)?;
    }
    let body = send("offers", request).await?;
    let list = body.get("offers").and_then(Value::as_array).ok_or_else(|| HodlError::Unreadable("no offers list".into()))?;
    Ok(list.iter().filter_map(offer).filter(|o| o.side == side).collect())
}

/// One offer, as it is now (its version is needed to start a trade). With a
/// key the answer also says what Hodl Hodl's fee is for this user.
pub async fn one_offer(http: &reqwest::Client, base: &str, key: Option<&str>, id: &str) -> Result<Offer> {
    if !id_ok(id) {
        return Err(HodlError::NotFound);
    }
    let mut request = http.get(format!("{base}/offers/{id}"));
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        request = authed(request, key)?;
    }
    let body = send("offer", request).await?;
    body.get("offer").and_then(offer).ok_or(HodlError::Unreadable("not an offer for on-chain bitcoin".into()))
}

/// Whose key this is. Also the check that a pasted key works.
pub async fn me(http: &reqwest::Client, base: &str, key: &str) -> Result<Me> {
    let body = send("me", authed(http.get(format!("{base}/users/me")), key)?).await?;
    let user = body.get("user").ok_or_else(|| HodlError::Unreadable("no user".into()))?;
    Ok(Me {
        login: text(user, "login").ok_or_else(|| HodlError::Unreadable("no login".into()))?,
        trades: whole(user, "trades_count").unwrap_or(0),
        rating: num(user, "rating"),
        xpub: text(user, "xpub").filter(|x| x.len() <= 200),
        encrypted_seed: text(user, "encrypted_seed").filter(|x| x.len() <= 2000),
    })
}

/// The `hmac` of a signed request: HMAC-SHA256 of `<api key>:<nonce>` under
/// the signature key, as lower-case hex.
pub fn sign(api_key: &str, signature_key: &str, nonce: &str) -> String {
    let mut engine = HmacEngine::<sha256::Hash>::new(signature_key.as_bytes());
    engine.input(format!("{api_key}:{nonce}").as_bytes());
    let mac = Hmac::<sha256::Hash>::from_engine(engine);
    mac.to_byte_array().iter().map(|b| format!("{b:02x}")).collect()
}

/// A new trade: as the buyer of a sell offer (`instruction_id` is one of the
/// offer's), or as the seller to a buy offer (`instruction_id` is one of the
/// user's own saved payment details, and there is no `release`).
#[derive(Debug, Clone, PartialEq)]
pub struct NewContract {
    pub offer_id: String,
    pub offer_version: String,
    pub instruction_id: String,
    pub instruction_version: String,
    /// The money, in hundredths (50000 is 500.00).
    pub value_cents: u64,
    /// Makes a retry safe: Hodl Hodl answers a repeat with the same contract.
    pub request_key: String,
    /// Where the coins should go, with what signs for it. `None`: the
    /// address saved in the Hodl Hodl account.
    pub release: Option<Release>,
}

/// A release address, and what proves the account's owner chose it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub address: String,
    pub signature_key: String,
    /// Unix seconds as text; must be later than the last one used.
    pub nonce: String,
}

fn new_contract_body(api_key: &str, new: &NewContract) -> Value {
    // The documentation's example gives the instruction's id and the value as numbers.
    let instruction_id = new.instruction_id.parse::<u64>().map(Value::from).unwrap_or_else(|_| Value::from(new.instruction_id.clone()));
    let value = if new.value_cents.is_multiple_of(100) {
        Value::from(new.value_cents / 100)
    } else {
        Value::from(new.value_cents as f64 / 100.0)
    };
    let mut contract = json!({
        "offer_id": new.offer_id,
        "offer_version": new.offer_version,
        "payment_method_instruction_id": instruction_id,
        "payment_method_instruction_version": new.instruction_version,
        "value": value,
        "create_request_key": new.request_key,
    });
    let mut body = json!({});
    if let Some(release) = &new.release {
        contract["release_address"] = Value::from(release.address.clone());
        body["nonce"] = Value::from(release.nonce.clone());
        body["hmac"] = Value::from(sign(api_key, &release.signature_key, &release.nonce));
    }
    body["contract"] = contract;
    body
}

/// Start a trade. One request.
pub async fn create(http: &reqwest::Client, base: &str, key: &str, new: &NewContract) -> Result<Contract> {
    if !id_ok(&new.offer_id) || new.value_cents == 0 {
        return Err(HodlError::Invalid("Pick an offer and an amount".into()));
    }
    let request = authed(http.post(format!("{base}/contracts")), key)?.json(&new_contract_body(key, new));
    let body = send("new contract", request).await?;
    contract(body.get("contract").ok_or_else(|| HodlError::Unreadable("no contract".into()))?)
}

async fn one(http: &reqwest::Client, base: &str, key: &str, id: &str, action: Option<&str>) -> Result<Contract> {
    if !id_ok(id) {
        return Err(HodlError::NotFound);
    }
    let what = if action.is_some() { "contract action" } else { "contract" };
    let request = match action {
        None => http.get(format!("{base}/contracts/{id}")),
        // The documentation sends these with an empty body.
        Some(action) => http.post(format!("{base}/contracts/{id}/{action}")).header(reqwest::header::CONTENT_TYPE, "application/json").body(""),
    };
    let body = send(what, authed(request, key)?).await?;
    contract(body.get("contract").ok_or_else(|| HodlError::Unreadable("no contract".into()))?)
}

/// A trade as it stands.
pub async fn get(http: &reqwest::Client, base: &str, key: &str, id: &str) -> Result<Contract> {
    one(http, base, key, id, None).await
}

/// Tell Hodl Hodl the escrow is right. Only after [`check_escrow`] passed.
pub async fn confirm(http: &reqwest::Client, base: &str, key: &str, id: &str) -> Result<Contract> {
    one(http, base, key, id, Some("confirm")).await
}

/// Tell the seller the money has been sent (buyer, while `in_progress`).
pub async fn mark_paid(http: &reqwest::Client, base: &str, key: &str, id: &str) -> Result<Contract> {
    one(http, base, key, id, Some("mark_as_paid")).await
}

pub async fn cancel(http: &reqwest::Client, base: &str, key: &str, id: &str) -> Result<Contract> {
    one(http, base, key, id, Some("cancel")).await
}

/// This user's trades, newest first as Hodl Hodl lists them. Ones that don't
/// read are left out (and counted) so one odd trade can't hide the rest.
pub async fn mine(http: &reqwest::Client, base: &str, key: &str) -> Result<(Vec<Contract>, usize)> {
    let body = send("contracts", authed(http.get(format!("{base}/contracts/my")), key)?.query(&[("pagination[limit]", "50")])).await?;
    let list = body.get("contracts").and_then(Value::as_array).ok_or_else(|| HodlError::Unreadable("no contracts list".into()))?;
    let read: Vec<Contract> = list.iter().filter_map(|c| contract(c).ok()).collect();
    let skipped = list.len() - read.len();
    Ok((read, skipped))
}

/// A trade's chat, oldest first. Reading only: the API has no way to send.
pub async fn chat(http: &reqwest::Client, base: &str, key: &str, id: &str) -> Result<Vec<Message>> {
    if !id_ok(id) {
        return Err(HodlError::NotFound);
    }
    let body = send("chat", authed(http.get(format!("{base}/contracts/{id}/chat_messages")), key)?).await?;
    let list = body.get("chat_messages").and_then(Value::as_array).ok_or_else(|| HodlError::Unreadable("no chat".into()))?;
    let mut messages: Vec<Message> = list
        .iter()
        .filter_map(|m| {
            Some(Message {
                text: text(m, "text")?.chars().take(4000).collect(),
                author: text(m, "author").unwrap_or_default(),
                from_admin: flag(m, "from_admin"),
                sent_at: text(m, "sent_at").unwrap_or_default(),
            })
        })
        .collect();
    messages.sort_by(|a, b| a.sent_at.cmp(&b.sent_at));
    Ok(messages)
}

/// The user's own saved payment details: what they can offer a buyer to pay by.
pub async fn my_instructions(http: &reqwest::Client, base: &str, key: &str) -> Result<Vec<MyInstruction>> {
    let body = send("payment details", authed(http.get(format!("{base}/payment_method_instructions")), key)?).await?;
    let list = body.get("payment_method_instructions").and_then(Value::as_array).ok_or_else(|| HodlError::Unreadable("no payment details list".into()))?;
    Ok(list
        .iter()
        .filter_map(|i| {
            Some(MyInstruction {
                id: text(i, "id")?,
                version: text(i, "version")?,
                method_id: text(i, "payment_method_id")?,
                name: text(i, "name").unwrap_or_default().chars().take(120).collect(),
                details: text(i, "details").unwrap_or_default().chars().take(2000).collect(),
            })
        })
        .collect())
}

/// Which payout out of the escrow: to the buyer, or back to the seller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PayoutKind {
    Release,
    Refund,
}

impl PayoutKind {
    fn path(self) -> &'static str {
        match self {
            PayoutKind::Release => "release_transaction",
            PayoutKind::Refund => "refund_transaction",
        }
    }
}

/// A payout as Hodl Hodl prepared it: its signature in, the user's not yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayoutTx {
    pub hex: String,
    /// What each input holds, in sats, in order.
    pub in_amounts: Vec<u64>,
    pub to_buyer_sat: Option<u64>,
    pub to_seller_sat: Option<u64>,
}

/// The payout waiting for the user's signature. One request.
pub async fn payout_tx(http: &reqwest::Client, base: &str, key: &str, id: &str, kind: PayoutKind) -> Result<PayoutTx> {
    if !id_ok(id) {
        return Err(HodlError::NotFound);
    }
    let body = send("payout", authed(http.get(format!("{base}/contracts/{id}/{}", kind.path())), key)?).await?;
    let t = body.get("transaction").ok_or_else(|| HodlError::Unreadable("no transaction".into()))?;
    if text(t, "contract_id").as_deref() != Some(id) {
        return Err(HodlError::Unreadable("a transaction for another trade".into()));
    }
    let hex = text(t, "hex").ok_or_else(|| HodlError::Unreadable("no transaction to sign (this may not be an on-chain trade)".into()))?;
    let in_amounts = t
        .get("in_amounts")
        .and_then(Value::as_array)
        .and_then(|list| list.iter().map(Value::as_u64).collect::<Option<Vec<u64>>>())
        .ok_or_else(|| HodlError::Unreadable("no escrow amounts".into()))?;
    Ok(PayoutTx {
        hex,
        in_amounts,
        to_buyer_sat: sats(t, "goes_to_buyer"),
        to_seller_sat: sats(t, "goes_to_seller"),
    })
}

/// Hand back a payout with the user's signature added. Hodl Hodl checks it
/// is the one it prepared and broadcasts it. One request, never repeated
/// by itself.
pub async fn post_payout(http: &reqwest::Client, base: &str, key: &str, id: &str, kind: PayoutKind, hex: &str) -> Result<Contract> {
    if !id_ok(id) {
        return Err(HodlError::NotFound);
    }
    let request = authed(http.post(format!("{base}/contracts/{id}/{}", kind.path())), key)?.json(&json!({ "hex": hex }));
    let body = send("signed payout", request).await?;
    contract(body.get("contract").ok_or_else(|| HodlError::Unreadable("no contract".into()))?)
}

// ── the escrow ──────────────────────────────────────────────────────────────

/// Check an escrow before confirming it: the script must be a plain 2-of-3
/// multisig of compressed keys, and the address must be that script's (as
/// P2WSH, or P2WSH wrapped in P2SH) on `network`. Returns the three keys.
///
/// This proves coins sent to the address can only move with two of those
/// three keys. It does not prove whose keys they are.
pub fn check_escrow(address: &str, witness_script: &str, network: bitcoin::Network) -> Result<Vec<String>> {
    use bitcoin::blockdata::opcodes::all::{OP_CHECKMULTISIG, OP_PUSHNUM_2, OP_PUSHNUM_3};
    use bitcoin::blockdata::script::Instruction as Op;
    let odd = |why: &str| HodlError::Escrow(format!("This trade's escrow isn't the usual 2-of-3 ({why}). Don't pay. Finish or cancel this trade on Hodl Hodl"));

    if witness_script.len() > 1024 || !witness_script.len().is_multiple_of(2) || !witness_script.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(odd("its script isn't readable"));
    }
    let bytes: Vec<u8> = (0..witness_script.len()).step_by(2).filter_map(|i| u8::from_str_radix(&witness_script[i..i + 2], 16).ok()).collect();
    let script = bitcoin::ScriptBuf::from_bytes(bytes);
    let ops: Vec<Op> = script.instructions().collect::<std::result::Result<_, _>>().map_err(|_| odd("its script isn't readable"))?;
    let keys = match ops.as_slice() {
        [Op::Op(two), Op::PushBytes(a), Op::PushBytes(b), Op::PushBytes(c), Op::Op(three), Op::Op(check)] if *two == OP_PUSHNUM_2 && *three == OP_PUSHNUM_3 && *check == OP_CHECKMULTISIG => {
            vec![a.as_bytes(), b.as_bytes(), c.as_bytes()]
        }
        _ => return Err(odd("its script has another shape")),
    };
    let mut hex = Vec::new();
    for key in keys {
        let parsed = bitcoin::PublicKey::from_slice(key).map_err(|_| odd("a key in it isn't a key"))?;
        if !parsed.compressed {
            return Err(odd("a key in it is in the old long form"));
        }
        hex.push(parsed.to_string());
    }
    if hex[0] == hex[1] || hex[1] == hex[2] || hex[0] == hex[2] {
        return Err(odd("the same key is in it twice"));
    }
    let given: bitcoin::Address<bitcoin::address::NetworkUnchecked> = address.trim().parse().map_err(|_| odd("its address isn't an address"))?;
    let given = given.require_network(network).map_err(|_| odd("its address is for another network"))?;
    let native = bitcoin::Address::p2wsh(&script, network);
    let wrapped = bitcoin::Address::p2shwsh(&script, network);
    if given != native && given != wrapped {
        return Err(HodlError::Escrow("This trade's escrow address doesn't match its script. Don't pay. Cancel this trade and tell Hodl Hodl".into()));
    }
    Ok(hex)
}

/// The outline of an answer for support: names and kinds, never values.
pub fn outline(v: &Value) -> String {
    fn go(v: &Value, depth: usize, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(_) => out.push_str("bool"),
            Value::Number(_) => out.push_str("number"),
            Value::String(s) => out.push_str(&format!("text({})", s.chars().count())),
            Value::Array(list) => {
                out.push_str(&format!("[{} of ", list.len()));
                match list.first() {
                    Some(first) if depth < 4 => go(first, depth + 1, out),
                    Some(_) => out.push('…'),
                    None => out.push_str("nothing"),
                }
                out.push(']');
            }
            Value::Object(map) => {
                out.push('{');
                for (i, (k, val)) in map.iter().take(60).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&k.chars().take(40).collect::<String>());
                    out.push_str(": ");
                    if depth < 4 {
                        go(val, depth + 1, out);
                    } else {
                        out.push('…');
                    }
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    go(v, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const OFFERS: &str = include_str!("../tests/fixtures/hodlhodl-offers.json");
    const OFFER: &str = include_str!("../tests/fixtures/hodlhodl-offer.json");
    const CREATED: &str = include_str!("../tests/fixtures/hodlhodl-contract-created.json");
    const PENDING: &str = include_str!("../tests/fixtures/hodlhodl-contract-pending.json");
    const PAID: &str = include_str!("../tests/fixtures/hodlhodl-contract-paid.json");
    const CANCELED: &str = include_str!("../tests/fixtures/hodlhodl-contract-canceled.json");
    const MINE: &str = include_str!("../tests/fixtures/hodlhodl-contracts.json");
    const CHAT: &str = include_str!("../tests/fixtures/hodlhodl-chat.json");
    const ME: &str = include_str!("../tests/fixtures/hodlhodl-me.json");
    const KEY: &str = "apikey0123456789abcdef";

    fn value(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn bitcoin_amounts_become_sats_exactly() {
        assert_eq!(btc_to_sats("0.00531400"), Some(531_400));
        assert_eq!(btc_to_sats("10.99990100"), Some(1_099_990_100));
        assert_eq!(btc_to_sats("11.00000000"), Some(1_100_000_000));
        assert_eq!(btc_to_sats("1"), Some(100_000_000));
        assert_eq!(btc_to_sats("0.1"), Some(10_000_000));
        assert_eq!(btc_to_sats(".5"), Some(50_000_000));
        assert_eq!(btc_to_sats("0.00000001"), Some(1));
        // The float this would be is 0.29999999999999999.
        assert_eq!(btc_to_sats("0.3"), Some(30_000_000));
        for odd in ["", ".", "-1", "1e-8", "0.000000001", "1,5", "abc", "1.2.3"] {
            assert_eq!(btc_to_sats(odd), None, "{odd}");
        }
        assert_eq!(btc_to_sats("999999999999999"), None);
    }

    #[test]
    fn a_recorded_offers_answer_reads() {
        let body = value(OFFERS);
        let list: Vec<Offer> = body["offers"].as_array().unwrap().iter().filter_map(offer).collect();
        assert_eq!(list.len(), 3);
        let first = &list[0];
        assert_eq!(first.currency, "CAD");
        assert_eq!(first.price, 62714.25);
        assert_eq!(first.premium_percent, Some(1.3));
        assert_eq!(first.rate_source.as_deref(), Some("Coinbase"));
        assert_eq!((first.min, first.max), (200.0, 3500.0));
        assert_eq!(first.payment_window_minutes, 90);
        assert_eq!(first.confirmations, 1);
        assert!(first.working_now);
        // "Global" is not a country.
        assert_eq!(first.country, None);
        assert_eq!(first.instructions.len(), 3);
        assert_eq!(first.instructions[0].method, "Paysend");
        assert!(!first.instructions[0].id.is_empty() && !first.instructions[0].version.is_empty());
        assert_eq!(first.trader.login, "trader1");
        assert_eq!(first.trader.rating, Some(0.99));
        assert_eq!(first.trader.trades, 741);
        assert_eq!(first.trader.online, "recently_online");
        assert_eq!(first.trader.average_payment_minutes, Some(2));
        assert_eq!(first.trader.blocked_by, 42);
        assert_eq!(first.trader.url.as_deref(), Some("https://hodlhodl.com/users/trader1"));
        // A list answer doesn't say what this user's fee is.
        assert_eq!(first.fee_rate, None);

        let single = offer(&value(OFFER)["offer"]).unwrap();
        assert_eq!(single.id, first.id);
        assert_eq!(single.version, first.version);
    }

    #[test]
    fn only_bitcoin_on_chain_is_an_offer_here() {
        // A buyer's offer reads too (since 0.1.91: selling), with the kinds of payment it takes.
        let mut o = value(OFFER)["offer"].clone();
        o["side"] = "buy".into();
        o["payment_methods"] = serde_json::json!([{ "id": "125", "type": "Online payment system", "name": "Interac e-transfer" }]);
        let buy = offer(&o).unwrap();
        assert_eq!(buy.side, "buy");
        assert_eq!(buy.methods, vec![Method { id: "125".into(), name: "Interac e-transfer".into(), kind: "Online payment system".into() }]);
        assert_eq!(offer(&value(OFFER)["offer"]).unwrap().side, "sell");
        let mut o = value(OFFER)["offer"].clone();
        o["side"] = "swap".into();
        assert!(offer(&o).is_none());
        let mut o = value(OFFER)["offer"].clone();
        o["asset_code"] = "USDT".into();
        assert!(offer(&o).is_none());
        let mut o = value(OFFER)["offer"].clone();
        o["asset_layer"] = "ARK".into();
        assert!(offer(&o).is_none());
        let mut o = value(OFFER)["offer"].clone();
        o["price"] = "0".into();
        assert!(offer(&o).is_none());
        let mut o = value(OFFER)["offer"].clone();
        o["id"] = "../users/me".into();
        assert!(offer(&o).is_none());
        // Under the market, and a fixed price with nothing to compare to.
        let mut o = value(OFFER)["offer"].clone();
        o["exchange_price_sign"] = "-".into();
        assert_eq!(offer(&o).unwrap().premium_percent, Some(-1.3));
        o["exchange_price_unit"] = "currency".into();
        assert_eq!(offer(&o).unwrap().premium_percent, None);
        // A trader's page anywhere but Hodl Hodl is dropped.
        o["trader"]["url"] = "https://hodlhodl.com.evil.example/users/x".into();
        assert_eq!(offer(&o).unwrap().trader.url, None);
    }

    #[test]
    fn the_documentations_contracts_read() {
        let c = contract(&value(CREATED)["contract"]).unwrap();
        assert_eq!(c.role, "buyer");
        assert_eq!(c.status, "pending");
        assert_eq!(c.signer_mode.as_deref(), Some("server_seed"));
        assert!(!c.finished());
        assert!(c.release_address.is_some());
        assert_eq!(c.payment_method.as_deref(), Some("Some Bank"));
        assert_eq!(c.payment_details.as_deref(), Some("Wire transfer to account #123123"));
        assert!(c.escrow.address.is_some() && c.escrow.witness_script.is_some());
        assert!(!c.escrow.you_confirmed);
        assert_eq!(c.escrow.deposited_sat, 0);

        let c = contract(&value(PENDING)["contract"]).unwrap();
        assert_eq!(c.role, "seller");
        assert_eq!(c.value, "7980.72");
        assert_eq!(c.currency, "USD");
        assert_eq!(c.volume_sat, 1_099_990_100);
        assert_eq!(c.to_buyer_sat, Some(1_099_979_189));
        assert_eq!(c.exchange_fee_sat, Some(9_900));
        assert_eq!(c.network_fee_sat, Some(1_011));
        assert_eq!(c.confirmations_needed, 2);
        assert_eq!(c.payment_window_minutes, 60);
        assert_eq!(c.payment_seconds_left, None);
        // No script yet: nothing to check or confirm.
        assert_eq!(c.escrow.witness_script, None);
        // The example's own address for the trader's page isn't Hodl Hodl's.
        assert_eq!(c.counterparty.url, None);

        let c = contract(&value(PAID)["contract"]).unwrap();
        assert_eq!(c.status, "paid");
        assert!(c.escrow.you_confirmed && c.escrow.counterparty_confirmed);
        assert_eq!(c.escrow.deposited_sat, 1_100_000_000);
        assert_eq!(c.escrow.confirmations, 1);

        let c = contract(&value(CANCELED)["contract"]).unwrap();
        assert_eq!(c.status, "canceled");
        assert_eq!(c.canceled_status.as_deref(), Some("canceled_by_buyer"));
        assert!(c.finished());

        assert!(contract(&json!({ "id": "abc" })).is_err());
        assert!(contract(&json!({ "id": "a/b", "status": "pending", "your_role": "buyer", "value": "1", "currency_code": "CAD", "volume": "0.1" })).is_err());
    }

    #[test]
    fn the_documentations_escrows_pass_and_anything_else_does_not() {
        // The examples are on testnet.
        let net = bitcoin::Network::Testnet;
        for fixture in [CREATED, PAID] {
            let c = contract(&value(fixture)["contract"]).unwrap();
            let keys = check_escrow(c.escrow.address.as_deref().unwrap(), c.escrow.witness_script.as_deref().unwrap(), net).unwrap();
            assert_eq!(keys.len(), 3);
            assert!(keys.iter().all(|k| k.len() == 66));
        }
        let c = contract(&value(CREATED)["contract"]).unwrap();
        let (address, script) = (c.escrow.address.clone().unwrap(), c.escrow.witness_script.clone().unwrap());
        // The same script as native segwit passes too.
        let bytes: Vec<u8> = (0..script.len()).step_by(2).map(|i| u8::from_str_radix(&script[i..i + 2], 16).unwrap()).collect();
        let native = bitcoin::Address::p2wsh(&bitcoin::ScriptBuf::from_bytes(bytes), net).to_string();
        assert!(check_escrow(&native, &script, net).is_ok());

        let refused = |address: &str, script: &str, network| matches!(check_escrow(address, script, network), Err(HodlError::Escrow(_)));
        // Another contract's address.
        let other = contract(&value(PAID)["contract"]).unwrap().escrow.address.unwrap();
        assert!(refused(&other, &script, net));
        // The right address, on the wrong network.
        assert!(refused(&address, &script, bitcoin::Network::Bitcoin));
        // 1-of-3, 2-of-2 and 3-of-3.
        assert!(refused(&address, &script.replacen("52", "51", 1), net));
        let two_keys = format!("52{}52ae", &script[2..2 + 68 * 2]);
        assert!(refused(&address, &two_keys, net));
        let mut three = script.clone();
        three.replace_range(0..2, "53");
        assert!(refused(&address, &three, net));
        // The same key twice.
        let key = &script[2..2 + 68];
        assert!(refused(&address, &format!("52{key}{key}{}53ae", &script[2 + 136..2 + 204]), net));
        // Not hex, cut short, something after the end.
        assert!(refused(&address, "zz", net));
        assert!(refused(&address, &script[..script.len() - 2], net));
        assert!(refused(&address, &format!("{script}51"), net));
        assert!(refused("not an address", &script, net));
    }

    #[test]
    fn a_signed_request_is_hmac_sha256_of_key_and_nonce() {
        // RFC 4231 test case 2, to pin the function itself.
        let mut engine = HmacEngine::<sha256::Hash>::new(b"Jefe");
        engine.input(b"what do ya want for nothing?");
        let mac: String = Hmac::<sha256::Hash>::from_engine(engine).to_byte_array().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(mac, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // The message is "<api key>:<nonce>" and the secret is the signature key.
        assert_eq!(sign("what do ya want for nothing", "Jefe", "?").len(), 64);
        let mut engine = HmacEngine::<sha256::Hash>::new(b"sigkey");
        engine.input(b"apikey:1700000000");
        let expected: String = Hmac::<sha256::Hash>::from_engine(engine).to_byte_array().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sign("apikey", "sigkey", "1700000000"), expected);
        assert_ne!(sign("apikey", "sigkey", "1700000001"), expected);
    }

    #[test]
    fn a_new_contracts_body_is_the_documentations() {
        let mut new = NewContract {
            offer_id: "offerid000000001".into(),
            offer_version: "kb5r".into(),
            instruction_id: "39181".into(),
            instruction_version: "1jvhkw".into(),
            value_cents: 50_000,
            request_key: "0123456789abcdef0123456789abcdef".into(),
            release: None,
        };
        let body = new_contract_body(KEY, &new);
        assert_eq!(
            body,
            json!({ "contract": { "offer_id": "offerid000000001", "offer_version": "kb5r", "payment_method_instruction_id": 39181, "payment_method_instruction_version": "1jvhkw", "value": 500, "create_request_key": "0123456789abcdef0123456789abcdef" } })
        );
        // No address: nothing signed. "All three or none."
        assert!(body.get("nonce").is_none() && body.get("hmac").is_none());

        new.value_cents = 12_345;
        new.release = Some(Release { address: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".into(), signature_key: "sigkey0123456789".into(), nonce: "1700000000".into() });
        let body = new_contract_body(KEY, &new);
        assert_eq!(body["contract"]["value"], json!(123.45));
        assert_eq!(body["contract"]["release_address"], "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
        assert_eq!(body["nonce"], "1700000000");
        assert_eq!(body["hmac"], sign(KEY, "sigkey0123456789", "1700000000"));
        // The signature key itself goes nowhere.
        assert!(!body.to_string().contains("sigkey0123456789"));
    }

    #[test]
    fn refusals_are_said_in_hodl_hodls_words() {
        let body = json!({ "status": "error", "error": "validation", "validation_errors": { "value": ["is too low", "must be a number"], "id": ["Contract can't be canceled now"], "create_request_key": ["has already been used with a different payload"] } });
        let said = refusal(&body).unwrap();
        assert!(said.starts_with("Hodl Hodl says: "), "{said}");
        assert!(said.contains("Value is too low") && said.contains("Contract can't be canceled now") && said.contains("Create request key has already been used"), "{said}");
        assert_eq!(refusal(&json!({ "status": "error", "error_code": "not_found" })), None);
        assert_eq!(refusal(&json!({ "validation_errors": {} })), None);
    }

    #[test]
    fn keys_pages_and_currencies_are_checked_for_shape() {
        assert!(key_ok(KEY));
        assert!(!key_ok("short"));
        assert!(!key_ok("has a space in it 0123456789"));
        assert!(!key_ok("line\nbreak0123456789abcdef"));
        assert!(url_ok("https://hodlhodl.com/users/x"));
        assert!(url_ok(KEYS_PAGE) && url_ok(SITE));
        for bad in ["http://hodlhodl.com", "https://hodlhodl.com.evil.example", "https://evilhodlhodl.com", "https://x@hodlhodl.com", "https://hodlhodl.com:8443/x", "javascript:alert(1)", "https://hodlhodl.com/a b"] {
            assert!(!url_ok(bad), "{bad}");
        }
        assert!(currency_ok("CAD") && currency_ok("USDT"));
        assert!(!currency_ok("cad") && !currency_ok("C$") && !currency_ok(""));
    }

    #[test]
    fn outlines_show_shapes_and_no_values() {
        let shape = outline(&value(CREATED));
        assert!(shape.contains("witness_script: text(") && shape.contains("release_address: text("), "{shape}");
        assert!(!shape.contains("5221") && !shape.contains("Wire transfer"), "{shape}");
    }

    /// A stand-in for Hodl Hodl: answers each request by its method and path,
    /// and keeps what was asked.
    async fn server(reply: fn(&str, &str) -> (u16, String)) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut words = request.split_whitespace();
                let method = words.next().unwrap_or("").to_string();
                let path = words.next().unwrap_or("").to_string();
                seen.lock().unwrap().push(request);
                let (status, body) = reply(&method, &path);
                let _ = stream
                    .write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nlocation: https://elsewhere.example/\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            }
        });
        (base, asked)
    }

    #[tokio::test]
    async fn offers_are_asked_for_without_a_key() {
        let (base, asked) = server(|method, path| match (method, path.split('?').next().unwrap_or("")) {
            ("GET", "/api/v1/offers") => (200, OFFERS.to_string()),
            ("GET", "/api/v1/offers/offerid000000001") => (200, OFFER.to_string()),
            _ => (404, r#"{"status":"error","error_code":"not_found"}"#.into()),
        })
        .await;
        let http = client().unwrap();
        let list = offers(&http, &base, None, &Search { currency: "CAD".into(), amount: Some(500.0), side: None }).await.unwrap();
        assert_eq!(list.len(), 3);
        let single = one_offer(&http, &base, None, &list[0].id).await.unwrap();
        assert_eq!(single.version, "kb5r");
        assert!(matches!(one_offer(&http, &base, None, "nosuchoffer").await, Err(HodlError::NotFound)));
        assert!(matches!(offers(&http, &base, None, &Search { currency: "cad".into(), amount: None, side: None }).await, Err(HodlError::Invalid(_))));
        let asked = asked.lock().unwrap();
        let first = asked[0].to_ascii_lowercase();
        assert!(first.starts_with("get /api/v1/offers?"), "{first}");
        for part in ["filters%5bside%5d=sell", "filters%5bcurrency_code%5d=cad", "filters%5bamount%5d=500.00", "sort%5bby%5d=price"] {
            assert!(first.contains(part), "{part} in {first}");
        }
        assert!(!first.contains("authorization"), "{first}");
        assert!(first.contains("sessionswallet/"), "{first}");
    }

    #[tokio::test]
    async fn a_trade_from_start_to_paid_with_the_key() {
        let (base, asked) = server(|method, path| match (method, path.split('?').next().unwrap_or("")) {
            ("GET", "/api/v1/users/me") => (200, ME.to_string()),
            ("POST", "/api/v1/contracts") => (200, CREATED.to_string()),
            ("GET", "/api/v1/contracts/abc123") => (200, CREATED.to_string()),
            ("POST", "/api/v1/contracts/abc123/confirm") => (200, CREATED.to_string()),
            ("POST", "/api/v1/contracts/abc123/mark_as_paid") => (200, PAID.to_string()),
            ("POST", "/api/v1/contracts/abc123/cancel") => (200, CANCELED.to_string()),
            ("GET", "/api/v1/contracts/abc123/chat_messages") => (200, CHAT.to_string()),
            ("GET", "/api/v1/contracts/my") => (200, MINE.to_string()),
            _ => (404, r#"{"status":"error","error_code":"not_found"}"#.into()),
        })
        .await;
        let http = client().unwrap();
        assert_eq!(me(&http, &base, KEY).await.unwrap().login, "test_user");
        let new = NewContract {
            offer_id: "offerid000000001".into(),
            offer_version: "kb5r".into(),
            instruction_id: "39181".into(),
            instruction_version: "1jvhkw".into(),
            value_cents: 50_000,
            request_key: "0123456789abcdef".into(),
            release: Some(Release { address: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".into(), signature_key: "sigkey0123456789".into(), nonce: "1700000000".into() }),
        };
        assert_eq!(create(&http, &base, KEY, &new).await.unwrap().status, "pending");
        assert_eq!(get(&http, &base, KEY, "abc123").await.unwrap().role, "buyer");
        assert_eq!(confirm(&http, &base, KEY, "abc123").await.unwrap().status, "pending");
        assert_eq!(mark_paid(&http, &base, KEY, "abc123").await.unwrap().status, "paid");
        assert_eq!(cancel(&http, &base, KEY, "abc123").await.unwrap().status, "canceled");
        let lines = chat(&http, &base, KEY, "abc123").await.unwrap();
        assert_eq!(lines.len(), 2);
        // Oldest first, whatever order they came in.
        assert_eq!(lines[0].text, "Hi!");
        let (list, skipped) = mine(&http, &base, KEY).await.unwrap();
        assert_eq!((list.len(), skipped), (3, 0));
        // An id that would change the path goes nowhere.
        assert!(matches!(get(&http, &base, KEY, "abc/../x").await, Err(HodlError::NotFound)));
        assert!(matches!(get(&http, &base, "", "abc123").await, Err(HodlError::NoKey)));

        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 8);
        for request in asked.iter() {
            assert!(request.to_ascii_lowercase().contains(&format!("authorization: bearer {KEY}")), "{request}");
        }
        let created = &asked[1];
        assert!(created.starts_with("POST /api/v1/contracts "), "{created}");
        assert!(created.contains(r#""release_address":"bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu""#), "{created}");
        assert!(created.contains(r#""nonce":"1700000000""#) && created.contains(r#""hmac":""#), "{created}");
        assert!(!created.contains("sigkey0123456789"), "{created}");
    }

    #[tokio::test]
    async fn the_last_answers_shapes_are_kept_without_values() {
        let (base, _) = server(|_, _| (200, CREATED.to_string())).await;
        get(&client().unwrap(), &base, KEY, "abc123").await.unwrap();
        let lines = shapes();
        let line = lines.iter().find(|l| l.starts_with("contract: ")).unwrap();
        assert!(line.contains("200 {") && line.contains("witness_script: text("), "{line}");
        assert!(!line.contains("5221") && !line.contains("Wire transfer") && !line.contains(KEY), "{line}");
    }

    #[tokio::test]
    async fn errors_read_as_what_they_are() {
        let (base, _) = server(|_, _| (401, r#"{"status":"error","error_code":"unauthorized"}"#.into())).await;
        assert!(matches!(me(&client().unwrap(), &base, KEY).await, Err(HodlError::BadKey)));
        let (base, _) = server(|_, _| (429, r#"{"status":"error","error_code":"rate_limit_exceeded","message":"rate limit is 2 per 60s"}"#.into())).await;
        assert!(matches!(get(&client().unwrap(), &base, KEY, "a").await, Err(HodlError::RateLimited)));
        let (base, _) = server(|_, _| (503, r#"{"status":"error","error_code":"not_available"}"#.into())).await;
        assert!(matches!(get(&client().unwrap(), &base, KEY, "a").await, Err(HodlError::Unavailable)));
        let (base, _) = server(|_, _| (422, r#"{"status":"error","error":"validation","validation_errors":{"value":["is too low"]}}"#.into())).await;
        match get(&client().unwrap(), &base, KEY, "a").await {
            Err(HodlError::Refused(said)) => assert_eq!(said, "Hodl Hodl says: Value is too low"),
            other => panic!("{other:?}"),
        }
        // Sent somewhere else: not followed, so the key stays put.
        let (base, asked) = server(|_, _| (302, String::new())).await;
        assert!(matches!(get(&client().unwrap(), &base, KEY, "a").await, Err(HodlError::Server(302))));
        assert_eq!(asked.lock().unwrap().len(), 1);
        let (base, _) = server(|_, _| (200, "<html>".into())).await;
        assert!(matches!(get(&client().unwrap(), &base, KEY, "a").await, Err(HodlError::Unreadable(_))));
        let (base, _) = server(|_, _| (500, "oops".into())).await;
        assert!(matches!(get(&client().unwrap(), &base, KEY, "a").await, Err(HodlError::Server(500))));
    }

    /// Selling: people buying are asked for dearest first, the user's own
    /// payment details read, and a payout is fetched and handed back as the
    /// documentation shows.
    #[tokio::test]
    async fn the_selling_calls_are_the_documentations() {
        let (base, asked) = server(|method, path| match (method, path.split('?').next().unwrap_or("")) {
            ("GET", "/api/v1/offers") => (200, r#"{"status":"success","offers":[]}"#.into()),
            ("GET", "/api/v1/payment_method_instructions") => (200, r#"{"status":"success","payment_method_instructions":[{"id":"213","version":"8tf9y0","payment_method_id":"253","name":"Bank account #1","details":"Pay to account No. 12345","created_at":"2026-11-06T16:25:30Z","updated_at":"2026-11-06T16:25:30Z"},{"id":"214","version":"8upiao","payment_method_id":"253","name":"Bank account #2","details":"Pay to account No. 67890"}]}"#.into()),
            ("GET", "/api/v1/contracts/kCtFgQJ3agE2B6Sg/release_transaction") => (200, r#"{"status":"success","transaction":{"contract_id":"kCtFgQJ3agE2B6Sg","hex":"0100","in_amounts":[1100000000],"goes_to_seller":"0.00000000","goes_to_buyer":"10.99979546"}}"#.into()),
            ("GET", "/api/v1/contracts/other00000000000/refund_transaction") => (200, r#"{"status":"success","transaction":{"contract_id":"kCtFgQJ3agE2B6Sg","hex":"0100","in_amounts":[1]}}"#.into()),
            ("POST", "/api/v1/contracts/kCtFgQJ3agE2B6Sg/release_transaction") => (200, PAID.to_string()),
            _ => (404, r#"{"status":"error","error_code":"not_found"}"#.into()),
        })
        .await;
        let http = client().unwrap();
        offers(&http, &base, None, &Search { currency: "CAD".into(), amount: None, side: Some("buy".into()) }).await.unwrap();
        let mine = my_instructions(&http, &base, KEY).await.unwrap();
        assert_eq!(mine.len(), 2);
        assert_eq!((mine[0].id.as_str(), mine[0].version.as_str(), mine[0].method_id.as_str(), mine[0].name.as_str()), ("213", "8tf9y0", "253", "Bank account #1"));
        let payout = payout_tx(&http, &base, KEY, "kCtFgQJ3agE2B6Sg", PayoutKind::Release).await.unwrap();
        assert_eq!(payout, PayoutTx { hex: "0100".into(), in_amounts: vec![1_100_000_000], to_buyer_sat: Some(1_099_979_546), to_seller_sat: Some(0) });
        // A transaction that says it's for another trade isn't taken.
        assert!(matches!(payout_tx(&http, &base, KEY, "other00000000000", PayoutKind::Refund).await, Err(HodlError::Unreadable(_))));
        post_payout(&http, &base, KEY, "kCtFgQJ3agE2B6Sg", PayoutKind::Release, "0100aa").await.unwrap();
        let asked = asked.lock().unwrap();
        let first = asked[0].to_ascii_lowercase();
        assert!(first.contains("filters%5bside%5d=buy") || first.contains("filters[side]=buy"), "{first}");
        assert!(first.contains("direction%5d=desc") || first.contains("direction]=desc"), "{first}");
        // The signed transaction is sent as the documentation shows it.
        assert!(asked.last().unwrap().contains(r#"{"hex":"0100aa"}"#));
    }
}
