//! The coordinators' API (`/api/`, which RoboSats calls v0, beta), read from
//! RoboSats v0.8.9. Every request goes through Tor's local port to an onion
//! address; nothing here can connect any other way.
//!
//! Numbers arrive as numbers or as text depending on the field (amounts are
//! decimals written as text), so every number is read either way.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

use crate::identity::to_header;
use crate::{Error, Result};

/// Tor needs time to reach an onion address the first time.
const CONNECT: Duration = Duration::from_secs(45);
const WHOLE: Duration = Duration::from_secs(75);

fn num<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<f64, D::Error> {
    Ok(opt_num(d)?.unwrap_or(0.0))
}

fn opt_num<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

fn int<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<u64, D::Error> {
    Ok(opt_num(d)?.map(|n| n.max(0.0).round() as u64).unwrap_or(0))
}

fn text<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn flag<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(matches!(Value::deserialize(d)?, Value::Bool(true)))
}

/// One public offer in a coordinator's book.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct BookOrder {
    #[serde(deserialize_with = "int")]
    pub id: u64,
    /// 0: the maker is buying bitcoin. 1: the maker is selling.
    #[serde(rename(deserialize = "type"), deserialize_with = "int")]
    pub kind: u64,
    #[serde(deserialize_with = "int")]
    pub currency: u64,
    #[serde(deserialize_with = "opt_num")]
    pub amount: Option<f64>,
    #[serde(deserialize_with = "flag")]
    pub has_range: bool,
    #[serde(deserialize_with = "opt_num")]
    pub min_amount: Option<f64>,
    #[serde(deserialize_with = "opt_num")]
    pub max_amount: Option<f64>,
    #[serde(deserialize_with = "text")]
    pub payment_method: String,
    /// Percent over (or under) the market price.
    #[serde(deserialize_with = "num")]
    pub premium: f64,
    /// Fiat for one bitcoin at this offer.
    #[serde(deserialize_with = "num")]
    pub price: f64,
    #[serde(deserialize_with = "int")]
    pub satoshis_now: u64,
    #[serde(deserialize_with = "text")]
    pub maker_nick: String,
    #[serde(deserialize_with = "text")]
    pub maker_status: String,
    /// Percent of the trade each side locks.
    #[serde(deserialize_with = "num")]
    pub bond_size: f64,
    /// Seconds allowed to finish once taken.
    #[serde(deserialize_with = "int")]
    pub escrow_duration: u64,
    #[serde(deserialize_with = "text")]
    pub expires_at: String,
}

/// What a currency may trade at on one coordinator.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct Limit {
    #[serde(deserialize_with = "text")]
    pub code: String,
    #[serde(deserialize_with = "num")]
    pub price: f64,
    #[serde(deserialize_with = "num")]
    pub min_amount: f64,
    #[serde(deserialize_with = "num")]
    pub max_amount: f64,
}

/// A coordinator's terms.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct Info {
    /// Share of the trade, as a fraction (0.00025 is 0.025%).
    #[serde(deserialize_with = "num")]
    pub maker_fee: f64,
    #[serde(deserialize_with = "num")]
    pub taker_fee: f64,
    /// Default bond, percent.
    #[serde(deserialize_with = "num")]
    pub bond_size: f64,
    #[serde(deserialize_with = "int")]
    pub min_order_size: u64,
    #[serde(deserialize_with = "int")]
    pub max_order_size: u64,
}

/// What a coordinator says about a robot.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RobotInfo {
    #[serde(deserialize_with = "text")]
    pub nickname: String,
    #[serde(deserialize_with = "text")]
    pub public_key: String,
    #[serde(deserialize_with = "text")]
    pub encrypted_private_key: String,
    #[serde(deserialize_with = "opt_num")]
    pub active_order_id: Option<f64>,
    #[serde(deserialize_with = "opt_num")]
    pub last_order_id: Option<f64>,
    #[serde(deserialize_with = "int")]
    pub earned_rewards: u64,
}

/// One trade as its coordinator describes it to one of its two robots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct Order {
    #[serde(deserialize_with = "int")]
    pub id: u64,
    #[serde(deserialize_with = "int")]
    pub status: u64,
    #[serde(rename(deserialize = "type"), deserialize_with = "int")]
    pub kind: u64,
    #[serde(deserialize_with = "int")]
    pub currency: u64,
    #[serde(deserialize_with = "opt_num")]
    pub amount: Option<f64>,
    #[serde(deserialize_with = "flag")]
    pub has_range: bool,
    #[serde(deserialize_with = "opt_num")]
    pub min_amount: Option<f64>,
    #[serde(deserialize_with = "opt_num")]
    pub max_amount: Option<f64>,
    #[serde(deserialize_with = "text")]
    pub payment_method: String,
    #[serde(deserialize_with = "num")]
    pub premium: f64,
    #[serde(deserialize_with = "opt_num")]
    pub premium_now: Option<f64>,
    #[serde(deserialize_with = "opt_num")]
    pub price_now: Option<f64>,
    #[serde(deserialize_with = "int")]
    pub satoshis_now: u64,
    #[serde(deserialize_with = "text")]
    pub expires_at: String,
    #[serde(deserialize_with = "int")]
    pub escrow_duration: u64,
    #[serde(deserialize_with = "int")]
    pub public_duration: u64,
    #[serde(deserialize_with = "num")]
    pub bond_size: f64,
    #[serde(deserialize_with = "flag")]
    pub is_maker: bool,
    #[serde(deserialize_with = "flag")]
    pub is_taker: bool,
    #[serde(deserialize_with = "flag")]
    pub is_participant: bool,
    #[serde(deserialize_with = "flag")]
    pub is_buyer: bool,
    #[serde(deserialize_with = "flag")]
    pub is_seller: bool,
    #[serde(deserialize_with = "text")]
    pub maker_nick: String,
    #[serde(deserialize_with = "text")]
    pub taker_nick: String,
    #[serde(deserialize_with = "text")]
    pub ur_nick: String,
    #[serde(deserialize_with = "text")]
    pub maker_nostr_pubkey: String,
    #[serde(deserialize_with = "text")]
    pub taker_nostr_pubkey: String,
    #[serde(deserialize_with = "text")]
    pub status_message: String,
    #[serde(deserialize_with = "flag")]
    pub maker_locked: bool,
    #[serde(deserialize_with = "flag")]
    pub taker_locked: bool,
    #[serde(deserialize_with = "flag")]
    pub escrow_locked: bool,
    #[serde(deserialize_with = "flag")]
    pub is_fiat_sent: bool,
    #[serde(deserialize_with = "flag")]
    pub is_disputed: bool,
    #[serde(deserialize_with = "flag")]
    pub pending_cancel: bool,
    #[serde(deserialize_with = "flag")]
    pub asked_for_cancel: bool,
    #[serde(deserialize_with = "flag")]
    pub statement_submitted: bool,
    #[serde(deserialize_with = "int")]
    pub trade_satoshis: u64,
    #[serde(deserialize_with = "text")]
    pub bond_invoice: String,
    #[serde(deserialize_with = "int")]
    pub bond_satoshis: u64,
    #[serde(deserialize_with = "text")]
    pub escrow_invoice: String,
    #[serde(deserialize_with = "int")]
    pub escrow_satoshis: u64,
    /// What the buyer's payout invoice is for, before the routing allowance.
    #[serde(deserialize_with = "int")]
    pub invoice_amount: u64,
    #[serde(deserialize_with = "flag")]
    pub invoice_expired: bool,
    #[serde(deserialize_with = "text")]
    pub failure_reason: String,
    #[serde(deserialize_with = "text")]
    pub expiry_message: String,
    #[serde(deserialize_with = "num")]
    pub trade_fee_percent: f64,
    #[serde(deserialize_with = "int")]
    pub bond_size_sats: u64,
    /// Sats this robot has received (the buyer, once paid out).
    #[serde(deserialize_with = "int")]
    pub num_satoshis: u64,
    /// Sats this robot has sent (the seller).
    #[serde(deserialize_with = "int")]
    pub sent_satoshis: u64,
    #[serde(deserialize_with = "text")]
    pub bad_request: String,
}

/// A page of the coordinator's copy of a trade's chat.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ChatPage {
    #[serde(deserialize_with = "flag")]
    pub peer_connected: bool,
    #[serde(deserialize_with = "text")]
    pub peer_pubkey: String,
}

/// A new offer, as `/api/make/` takes it.
#[derive(Debug, Clone, PartialEq)]
pub struct NewOrder {
    /// 0 buy, 1 sell.
    pub kind: u64,
    pub currency: u64,
    /// One amount, or a range.
    pub amount: Option<f64>,
    pub range: Option<(f64, f64)>,
    pub payment_method: String,
    /// Percent over the market price.
    pub premium: f64,
    /// Seconds it stays public.
    pub public_duration: u64,
    /// Seconds to finish once taken.
    pub escrow_duration: u64,
    /// Percent.
    pub bond_size: f64,
}

/// What stands for a robot in a request. `keys` are sent the first time a
/// coordinator meets the robot, and whenever its keys are asked for.
#[derive(Debug, Clone)]
pub struct Auth<'a> {
    pub token_b91: &'a str,
    pub keys: Option<(&'a str, &'a str, &'a str)>,
}

impl Auth<'_> {
    pub fn header(&self) -> String {
        match self.keys {
            None => format!("Token {}", self.token_b91),
            Some((public, private, nostr)) => format!("Token {} | Public {} | Private {} | Nostr {}", self.token_b91, to_header(public), to_header(private), nostr),
        }
    }
}

/// A coordinator said no: its own words, cut to a sensible length.
fn refusal(v: &Value) -> Option<(u64, String)> {
    let o = v.as_object()?;
    for key in ["bad_request", "bad_invoice", "bad_address", "bad_statement", "bad_summary", "detail", "not_found"] {
        if let Some(msg) = o.get(key).and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
            let code = o.get("error_code").and_then(|c| c.as_u64()).unwrap_or(0);
            let msg: String = msg.chars().take(300).collect();
            return Some((code, msg));
        }
    }
    None
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
}

impl Client {
    /// A client that can only reach the world through Tor's local port.
    pub fn new(socks_port: u16) -> Result<Self> {
        let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{socks_port}")).map_err(|e| Error::Tor(e.to_string()))?;
        let http = reqwest::Client::builder()
            .proxy(proxy)
            .connect_timeout(CONNECT)
            .timeout(WHOLE)
            .user_agent("Mozilla/5.0")
            .build()
            .map_err(|e| Error::Tor(e.to_string()))?;
        Ok(Client { http })
    }

    async fn call(&self, method: reqwest::Method, base: &str, path: &str, auth: Option<&Auth<'_>>, body: Option<Value>) -> Result<Value> {
        if !crate::federation::is_onion_base(base) {
            return Err(Error::Tor("RoboSats is only reached at onion addresses".into()));
        }
        let mut req = self.http.request(method, format!("{base}{path}")).header("Content-Type", "application/json");
        if let Some(a) = auth {
            req = req.header("Authorization", a.header());
        }
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let response = req.send().await.map_err(|e| if e.is_timeout() { Error::Unreachable("no answer in time".into()) } else { Error::Unreachable(e.without_url().to_string()) })?;
        let status = response.status();
        let text = response.text().await.map_err(|e| Error::Unreachable(e.without_url().to_string()))?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            // Some refusals come with a 200.
            if let Some((code, message)) = refusal(&value).filter(|_| value.get("id").is_none() && value.get("nickname").is_none()) {
                return Err(Error::Refused { code, message });
            }
            return Ok(value);
        }
        match refusal(&value) {
            Some((code, message)) => Err(Error::Refused { code, message }),
            None => Err(Error::Unreachable(format!("the coordinator answered {}", status.as_u16()))),
        }
    }

    fn read<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
        serde_json::from_value(v).map_err(|e| Error::Unreadable(e.to_string()))
    }

    pub async fn info(&self, base: &str) -> Result<Info> {
        Self::read(self.call(reqwest::Method::GET, base, "/api/info/", None, None).await?)
    }

    /// Currency number → its limits.
    pub async fn limits(&self, base: &str) -> Result<HashMap<u64, Limit>> {
        let raw: HashMap<String, Limit> = Self::read(self.call(reqwest::Method::GET, base, "/api/limits/", None, None).await?)?;
        Ok(raw.into_iter().filter_map(|(k, v)| Some((k.parse().ok()?, v))).collect())
    }

    /// Public offers. `currency` 0 is all; `kind` 0 buy offers, 1 sell offers, 2 both.
    pub async fn book(&self, base: &str, currency: u64, kind: u64) -> Result<Vec<BookOrder>> {
        match self.call(reqwest::Method::GET, base, &format!("/api/book/?currency={currency}&type={kind}"), None, None).await {
            Ok(v) => Self::read(v),
            // An empty book is a 404 with a friendly line.
            Err(Error::Refused { message, .. }) if message.starts_with("No orders found") => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// Meet (or meet again) a robot. With `auth.keys` set, a coordinator
    /// that has never seen it creates it.
    pub async fn robot(&self, base: &str, auth: &Auth<'_>) -> Result<RobotInfo> {
        Self::read(self.call(reqwest::Method::GET, base, "/api/robot/", Some(auth), None).await?)
    }

    pub async fn order(&self, base: &str, id: u64, auth: &Auth<'_>) -> Result<Order> {
        Self::read(self.call(reqwest::Method::GET, base, &format!("/api/order/?order_id={id}"), Some(auth), None).await?)
    }

    /// One action on a trade. `signature` is `action:id:alias`, clear-signed.
    pub async fn act(&self, base: &str, id: u64, auth: &Auth<'_>, action: &str, signature: &str, mut extra: Value) -> Result<Value> {
        let o = extra.as_object_mut().ok_or_else(|| Error::Unreadable("action body".into()))?;
        o.insert("action".into(), json!(action));
        o.insert("signature".into(), json!(signature));
        self.call(reqwest::Method::POST, base, &format!("/api/order/?order_id={id}"), Some(auth), Some(extra)).await
    }

    /// Post a new offer. `signature` is `make:alias:unix-time`, clear-signed.
    pub async fn make(&self, base: &str, auth: &Auth<'_>, new: &NewOrder, signature: &str) -> Result<u64> {
        let body = json!({
            "type": new.kind,
            "currency": new.currency,
            "amount": if new.range.is_some() { None } else { new.amount },
            "has_range": new.range.is_some(),
            "min_amount": new.range.map(|r| r.0),
            "max_amount": new.range.map(|r| r.1),
            "payment_method": new.payment_method,
            "is_explicit": false,
            "premium": new.premium,
            "satoshis": Value::Null,
            "public_duration": new.public_duration,
            "escrow_duration": new.escrow_duration,
            "bond_size": new.bond_size,
            "signature": signature,
        });
        let v = self.call(reqwest::Method::POST, base, "/api/make/", Some(auth), Some(body)).await?;
        v.get("id").and_then(|i| i.as_u64()).ok_or_else(|| Error::Unreadable("the new offer has no number".into()))
    }

    /// Who the other robot is in the chat, and whether they are there.
    pub async fn chat(&self, base: &str, id: u64, auth: &Auth<'_>) -> Result<ChatPage> {
        Self::read(self.call(reqwest::Method::GET, base, &format!("/api/chat/?order_id={id}&offset=0"), Some(auth), None).await?)
    }

    /// The coordinator's own copy of a chat message (PGP, for a dispute).
    pub async fn chat_post(&self, base: &str, id: u64, auth: &Auth<'_>, pgp_message: &str) -> Result<()> {
        let body = json!({ "PGP_message": to_header(pgp_message), "order_id": id });
        self.call(reqwest::Method::POST, base, "/api/chat/", Some(auth), Some(body)).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_whether_written_as_numbers_or_text() {
        let o: BookOrder = serde_json::from_value(json!({
            "id": 91, "type": 0, "currency": 6, "amount": null, "has_range": true, "min_amount": "100.00000000", "max_amount": "400.00000000",
            "payment_method": "Interac e-Transfer", "premium": "2.10", "price": 141500, "satoshis_now": 70671, "maker_nick": "QuietHeron482",
            "bond_size": "3.00", "escrow_duration": 10800, "expires_at": "2026-12-26T08:00:00Z", "something_new": [1, 2]
        }))
        .unwrap();
        assert_eq!((o.id, o.kind, o.currency, o.amount, o.min_amount, o.max_amount), (91, 0, 6, None, Some(100.0), Some(400.0)));
        assert_eq!((o.premium, o.price, o.bond_size, o.escrow_duration), (2.1, 141500.0, 3.0, 10800));
        // For the screen: camelCase.
        let shown = serde_json::to_value(&o).unwrap();
        assert_eq!(shown["makerNick"], "QuietHeron482");
        assert_eq!(shown["kind"], 0);
    }

    #[test]
    fn a_refusal_is_the_coordinators_own_words() {
        assert_eq!(refusal(&json!({"error_code": 1048, "bad_request": "The PGP signed cleartext message is not valid."})), Some((1048, "The PGP signed cleartext message is not valid.".into())));
        assert_eq!(refusal(&json!({"bad_invoice": "The invoice provided is not for 141,000 Sats"})).unwrap().0, 0);
        assert_eq!(refusal(&json!({"id": 3, "status": 1})), None);
    }

    #[test]
    fn the_first_request_carries_the_keys_on_one_line() {
        let a = Auth { token_b91: "abc", keys: Some(("-----BEGIN\n\nxx\n-----END", "-----PRIV\n\nyy\n-----END", "ff00")) };
        assert_eq!(a.header(), "Token abc | Public -----BEGIN\\\\xx\\-----END | Private -----PRIV\\\\yy\\-----END | Nostr ff00");
        assert_eq!(Auth { token_b91: "abc", keys: None }.header(), "Token abc");
    }

    #[tokio::test]
    async fn nothing_is_asked_of_an_address_that_isnt_an_onion() {
        let c = Client::new(9).unwrap();
        assert!(matches!(c.info("https://example.com").await, Err(Error::Tor(_))));
    }
}
