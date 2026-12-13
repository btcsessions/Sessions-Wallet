//! Freedomia: a reloadable virtual Visa card that is topped up with bitcoin.
//!
//! Freedomia has no public API. What this reads is what its own dashboard
//! asks for once the user has signed in on Freedomia's page (seen in a real
//! session, 2026-12-03; shapes in `tests/fixtures/freedomia-*.json`):
//!
//! * `GET /api/cards` answers `{count, cards[]}`. Each card has `id`,
//!   `alias`, `cardHolder`, `cardNumber` (masked: four digits show),
//!   `lnAddress`, `status` and `subscription`.
//! * `GET /api/card/balance?cardId=<id>` answers `{"available_credit": n}`.
//!
//! Both need the sign-in cookie from Freedomia's page. These are private
//! addresses of theirs and can change without notice, so every answer is
//! read tolerantly and anything unexpected is an error with a plain message,
//! never a guess.
//!
//! What is kept of a card: its id, its last four digits, its name if it has
//! one, its Lightning address and whether it's active. Never the holder's
//! name, and never more of the number than the last four digits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where Freedomia lives. Everything is asked of this one host.
pub const SITE: &str = "https://www.freedomia.io";
/// The page the user signs in on.
pub const SIGN_IN_PATH: &str = "/signin";
/// Where Freedomia's page goes once signed in.
pub const DASHBOARD_PATH: &str = "/dashboard";
/// A card's Lightning address is its name at this host. The card list gives
/// the name alone (nine characters on a real card, 2026-12-03), and
/// Freedomia's own pages show it as `name@freedomia.io`.
pub const ADDRESS_HOST: &str = "freedomia.io";
/// The most cards read from one account.
pub const MAX_CARDS: usize = 8;

/// What can go wrong asking Freedomia.
#[derive(Debug, thiserror::Error)]
pub enum FreedomiaError {
    /// No sign-in, or Freedomia no longer accepts it.
    #[error("Sign in to Freedomia to see your balance")]
    SignedOut,
    #[error("Freedomia is getting too many requests from this device. Wait a minute and try again")]
    RateLimited,
    #[error("Couldn't reach Freedomia ({0})")]
    Offline(String),
    /// Freedomia answered with an error of its own.
    #[error("Freedomia couldn't answer just now (error {0})")]
    Server(u16),
    /// An answer this version can't make sense of.
    #[error("Freedomia sent an answer this version can't read ({0})")]
    Unreadable(String),
}

pub type Result<T, E = FreedomiaError> = std::result::Result<T, E>;

impl From<FreedomiaError> for sessions_core::Error {
    fn from(e: FreedomiaError) -> Self {
        sessions_core::Error::Invalid(e.to_string())
    }
}

impl From<reqwest::Error> for FreedomiaError {
    fn from(e: reqwest::Error) -> Self {
        let e = e.without_url();
        let why = if e.is_timeout() {
            "it took too long to answer".to_string()
        } else if e.is_connect() {
            "no connection".to_string()
        } else {
            e.to_string()
        };
        FreedomiaError::Offline(why)
    }
}

/// Same stack as the rest of Spend. Redirects are not followed: a signed-out
/// request is sent to the sign-in page, and that must read as "signed out",
/// not as a page of HTML.
pub fn client() -> Result<reqwest::Client> {
    sessions_tor::route::http(reqwest::Client::builder()
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; SessionsWallet/",
            env!("CARGO_PKG_VERSION"),
            "; +https://github.com/btcsessions/Sessions-Wallet)"
        ))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(25))
        ).build()
        .map_err(FreedomiaError::from)
}

/// Freedomia's own site (and nothing that merely ends in its name).
pub fn host_ok(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "freedomia.io" || host.ends_with(".freedomia.io")
}

/// A page of Freedomia's own, over HTTPS.
pub fn url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // No user info, no port tricks.
    !authority.is_empty() && !authority.contains('@') && host_ok(authority.split(':').next().unwrap_or(""))
}

/// One card, as kept on this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// Freedomia's id for it (not a secret; it's useless without the sign-in).
    pub id: String,
    /// The last four digits, when the list shows them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last4: Option<String>,
    /// The name the user gave it on Freedomia, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Its Lightning address: paying it tops the card up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub active: bool,
    /// What's on it, in dollars, as of the last refresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `name@host`, lower case, nothing odd in it.
fn address_ok(a: &str) -> bool {
    let Some((name, host)) = a.split_once('@') else {
        return false;
    };
    a.len() <= 80
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-+".contains(c))
        && host.contains('.')
        && host.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The cards in the answer to `/api/cards` (balances not yet known).
pub fn read_cards(answer: &Value) -> Result<Vec<Card>> {
    let list = answer
        .get("cards")
        .and_then(Value::as_array)
        .or_else(|| answer.as_array())
        .ok_or_else(|| FreedomiaError::Unreadable("no list of cards".into()))?;
    let mut cards: Vec<Card> = Vec::new();
    for item in list.iter().take(MAX_CARDS * 4) {
        let Some(id) = text(item, "id").filter(|id| id_ok(id)) else {
            continue;
        };
        if cards.iter().any(|c| c.id == id) {
            continue;
        }
        // Only ever the last four digits, whatever the list holds.
        let digits: String = text(item, "cardNumber").unwrap_or_default().chars().filter(char::is_ascii_digit).collect();
        let last4 = (digits.len() >= 4).then(|| digits[digits.len() - 4..].to_string());
        let alias = text(item, "alias").map(|a| a.chars().filter(|c| !c.is_control()).take(40).collect::<String>());
        let address = text(item, "lnAddress")
            .map(|a| a.to_ascii_lowercase())
            // The name alone: complete it. A whole address is taken as it is.
            .map(|a| if a.contains('@') { a } else { format!("{a}@{ADDRESS_HOST}") })
            .filter(|a| address_ok(a));
        let active = text(item, "status").map(|s| s.eq_ignore_ascii_case("active")).unwrap_or(true);
        cards.push(Card { id, last4, alias, address, active, balance: None });
        if cards.len() == MAX_CARDS {
            break;
        }
    }
    if cards.is_empty() && !list.is_empty() {
        return Err(FreedomiaError::Unreadable("cards without ids".into()));
    }
    Ok(cards)
}

/// The dollars in the answer to `/api/card/balance`.
pub fn read_balance(answer: &Value) -> Result<f64> {
    let v = answer.get("available_credit").or_else(|| answer.get("availableCredit")).or_else(|| answer.get("balance"));
    let n = match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    n.filter(|n| n.is_finite() && n.abs() < 1.0e9).ok_or_else(|| FreedomiaError::Unreadable("no balance".into()))
}

/// A `Cookie` header from name and value pairs: nothing that could break out
/// of the header, and nothing absurdly long.
pub fn cookie_header<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<String> {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() && c != ';' && c != ',');
    let header = pairs
        .into_iter()
        .filter(|(n, v)| ok(n) && !n.contains('=') && (v.is_empty() || ok(v)))
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    (!header.is_empty() && header.len() <= 8192).then_some(header)
}

/// The same from a ready-made header (`a=1; b=2`), as Android hands it over.
pub fn cookie_from_header(header: &str) -> Option<String> {
    cookie_header(header.split(';').filter_map(|p| p.trim().split_once('=')))
}

/// The names in a cookie header, for the support details (never the values).
pub fn cookie_names(header: &str) -> Vec<String> {
    header.split(';').filter_map(|p| p.trim().split_once('=')).map(|(n, _)| n.to_string()).collect()
}

/// What an answer is made of: names and kinds of things, never the things.
pub fn outline(v: &Value) -> String {
    fn go(v: &Value, depth: usize, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(_) => out.push_str("bool"),
            Value::Number(_) => out.push_str("number"),
            Value::String(s) => out.push_str(&format!("text({})", s.chars().count())),
            Value::Array(a) => {
                out.push_str(&format!("[{}", a.len()));
                if let (Some(first), true) = (a.first(), depth < 4) {
                    out.push_str(" of ");
                    go(first, depth + 1, out);
                }
                out.push(']');
            }
            Value::Object(o) => {
                out.push('{');
                for (i, (k, x)) in o.iter().take(24).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&k.chars().take(32).collect::<String>());
                    if depth < 4 {
                        out.push_str(": ");
                        go(x, depth + 1, out);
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

async fn get(http: &reqwest::Client, base: &str, path: &str, cookie: &str) -> Result<Value> {
    let response = http
        .get(format!("{base}{path}"))
        .header(reqwest::header::COOKIE, cookie)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await?;
    let status = response.status();
    if status.is_redirection() || status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(FreedomiaError::SignedOut);
    }
    if status.as_u16() == 429 {
        return Err(FreedomiaError::RateLimited);
    }
    if !status.is_success() {
        return Err(FreedomiaError::Server(status.as_u16()));
    }
    let kind = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = response.bytes().await?;
    if body.len() > 512 * 1024 {
        return Err(FreedomiaError::Unreadable("too long".into()));
    }
    serde_json::from_slice(&body).map_err(|_| {
        // A page instead of an answer: the sign-in page, most likely.
        if kind.contains("html") {
            FreedomiaError::SignedOut
        } else {
            FreedomiaError::Unreadable("not JSON".into())
        }
    })
}

/// The account's cards, as its dashboard lists them. One request.
pub async fn cards(http: &reqwest::Client, base: &str, cookie: &str) -> Result<(Vec<Card>, String)> {
    let answer = get(http, base, "/api/cards", cookie).await?;
    let shape = outline(&answer);
    Ok((read_cards(&answer)?, shape))
}

/// One card's balance in dollars. One request.
pub async fn balance(http: &reqwest::Client, base: &str, cookie: &str, card_id: &str) -> Result<f64> {
    if !id_ok(card_id) {
        return Err(FreedomiaError::Unreadable("card id".into()));
    }
    read_balance(&get(http, base, &format!("/api/card/balance?cardId={card_id}"), cookie).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const CARDS: &str = include_str!("../tests/fixtures/freedomia-cards.json");

    #[test]
    fn reads_the_card_list_and_keeps_only_what_is_needed() {
        let cards = read_cards(&serde_json::from_str(CARDS).unwrap()).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].id, "cmexamplecard0000000000001");
        assert_eq!(cards[0].last4.as_deref(), Some("4417"));
        assert_eq!(cards[0].alias, None);
        // The list gives the name alone; the address is the name at freedomia.io.
        assert_eq!(cards[0].address.as_deref(), Some("satoshi99@freedomia.io"));
        assert!(cards[0].active);
        // A whole address is taken as it is (lower case).
        assert_eq!(cards[1].address.as_deref(), Some("travel@freedomia.io"));
        assert_eq!(cards[1].alias.as_deref(), Some("Travel"));
        assert!(!cards[1].active);
        // The holder's name and the rest of the number go nowhere.
        let kept = serde_json::to_string(&cards).unwrap();
        assert!(!kept.contains("HOLDER") && !kept.contains("4111") && !kept.contains("cardHolder"), "{kept}");
    }

    #[test]
    fn a_full_card_number_is_cut_to_its_last_four_digits() {
        let v = serde_json::json!({ "cards": [{ "id": "abc", "cardNumber": "4111 1111 1111 9032", "status": "ACTIVE" }] });
        let cards = read_cards(&v).unwrap();
        assert_eq!(cards[0].last4.as_deref(), Some("9032"));
        assert!(!serde_json::to_string(&cards).unwrap().contains("4111"));
    }

    #[test]
    fn odd_answers_are_refused_not_guessed_at() {
        assert!(read_cards(&serde_json::json!({ "error": "nope" })).is_err());
        assert!(read_cards(&serde_json::json!({ "cards": [{ "alias": "x" }] })).is_err());
        assert_eq!(read_cards(&serde_json::json!({ "cards": [], "count": 0 })).unwrap(), vec![]);
        // An id that could change the address asked for is dropped.
        assert!(read_cards(&serde_json::json!({ "cards": [{ "id": "a&b=c" }] })).is_err());
        // An address that isn't one is dropped, the card kept.
        for odd in ["javascript:alert(1)", "two words", "a/b", "name@", "@freedomia.io", "x@y@z.io"] {
            let c = read_cards(&serde_json::json!({ "cards": [{ "id": "a1", "lnAddress": odd }] })).unwrap();
            assert_eq!(c[0].address, None, "{odd}");
        }

        assert_eq!(read_balance(&serde_json::json!({ "available_credit": 364.367706 })).unwrap(), 364.367706);
        assert_eq!(read_balance(&serde_json::json!({ "available_credit": "32.58" })).unwrap(), 32.58);
        assert!(read_balance(&serde_json::json!({ "available_credit": null })).is_err());
        assert!(read_balance(&serde_json::json!({})).is_err());
    }

    #[test]
    fn only_freedomias_own_pages_pass() {
        assert!(url_ok("https://www.freedomia.io/signin"));
        assert!(url_ok("https://freedomia.io"));
        assert!(url_ok("https://swap.freedomia.io/x?y=1"));
        assert!(!url_ok("http://www.freedomia.io/signin"));
        assert!(!url_ok("https://freedomia.io.evil.com/"));
        assert!(!url_ok("https://evilfreedomia.io/"));
        assert!(!url_ok("https://www.freedomia.io@evil.com/"));
        assert!(!url_ok("javascript:alert(1)"));
        assert!(host_ok("WWW.Freedomia.io"));
    }

    #[test]
    fn cookie_headers_are_kept_clean() {
        assert_eq!(cookie_header([("a", "1"), ("b", "two")]).as_deref(), Some("a=1; b=two"));
        assert_eq!(cookie_from_header(" a=1;b=x=y ; bad name=3").as_deref(), Some("a=1; b=x=y"));
        // Nothing that could start another header.
        assert_eq!(cookie_header([("a", "1\r\nHost: evil")]), None);
        assert_eq!(cookie_header(Vec::<(&str, &str)>::new()), None);
        assert_eq!(cookie_names("a=1; session=abc"), vec!["a", "session"]);
    }

    #[test]
    fn outlines_show_shapes_and_no_values() {
        let shape = outline(&serde_json::from_str(CARDS).unwrap());
        assert!(shape.contains("cards: [2 of {") && shape.contains("lnAddress: text(9)"), "{shape}");
        assert!(!shape.contains("satoshi") && !shape.contains("4417"), "{shape}");
    }

    /// A stand-in for Freedomia: answers each request by its path, and keeps
    /// what was asked.
    async fn server(reply: fn(&str) -> (u16, &'static str, String)) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(request);
                let (status, kind, body) = reply(&path);
                let _ = stream
                    .write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\nlocation: /signin\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            }
        });
        (base, asked)
    }

    #[tokio::test]
    async fn asks_for_the_cards_then_each_balance_with_the_cookie() {
        let (base, asked) = server(|path| match path {
            "/api/cards" => (200, "application/json", CARDS.to_string()),
            "/api/card/balance?cardId=cmexamplecard0000000000001" => (200, "application/json", r#"{"available_credit":364.367706}"#.into()),
            _ => (404, "application/json", "{}".into()),
        })
        .await;
        let http = client().unwrap();
        let (cards, shape) = cards(&http, &base, "session=abc").await.unwrap();
        assert_eq!(cards.len(), 2);
        assert!(shape.starts_with('{'));
        assert_eq!(balance(&http, &base, "session=abc", &cards[0].id).await.unwrap(), 364.367706);
        assert!(matches!(balance(&http, &base, "session=abc", &cards[1].id).await, Err(FreedomiaError::Server(404))));
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 3);
        let first = asked[0].to_ascii_lowercase();
        assert!(first.starts_with("get /api/cards "), "{first}");
        assert!(first.contains("cookie: session=abc"), "{first}");
        assert!(first.contains("sessionswallet/"), "{first}");
    }

    #[tokio::test]
    async fn a_sign_in_that_ran_out_reads_as_signed_out() {
        for reply in [
            (|_: &str| (401, "application/json", r#"{"error":"Unauthorized"}"#.to_string())) as fn(&str) -> (u16, &'static str, String),
            |_: &str| (307, "text/html", String::new()),
            |_: &str| (200, "text/html; charset=utf-8", "<!doctype html><title>Sign in</title>".to_string()),
        ] {
            let (base, _) = server(reply).await;
            let got = cards(&client().unwrap(), &base, "session=old").await;
            assert!(matches!(got, Err(FreedomiaError::SignedOut)), "{got:?}");
        }
        let (base, _) = server(|_| (429, "application/json", "{}".into())).await;
        assert!(matches!(cards(&client().unwrap(), &base, "s=1").await, Err(FreedomiaError::RateLimited)));
        let (base, _) = server(|_| (200, "application/json", "not json".into())).await;
        assert!(matches!(cards(&client().unwrap(), &base, "s=1").await, Err(FreedomiaError::Unreadable(_))));
    }
}
