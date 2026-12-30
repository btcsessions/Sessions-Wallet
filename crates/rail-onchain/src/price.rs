//! The bitcoin price, asked for rarely and from two places.
//!
//! Before 0.1.119 every refresh of the home screen sent one request per
//! currency to mempool.space, with nothing remembered. That is a stream of
//! requests to one server (which answered a home connection by no longer
//! answering it), and a server that doesn't answer held the home screen up.
//!
//! Now:
//! * one request brings every currency (both sources answer with all of
//!   them), and the answer is kept for [`KEEP`];
//! * callers that arrive while a request is out wait for it and share it;
//! * there are two sources. The one in use is asked; when it fails the other
//!   is asked and becomes the one in use, until it fails in turn;
//! * when both fail nothing is asked again for [`QUIET_AFTER_FAILURE`], and
//!   the last answer goes on being used until it is [`TOO_OLD`] (a weak
//!   signal used to blank the price every minute or so).
//!
//! A wallet pointed at its owner's own server asks only that server: someone
//! who set one up didn't ask for their address to be shown to anyone else.

use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

/// How long an answer is used before asking again.
pub const KEEP: Duration = Duration::from_secs(60);
/// After every source failed: how long before any is asked again.
pub const QUIET_AFTER_FAILURE: Duration = Duration::from_secs(30);
/// When no fresh answer can be had, the last one is still used up to this
/// age (the till holds a sale's price for as long).
pub const TOO_OLD: Duration = Duration::from_secs(10 * 60);

/// Coinbase's public exchange rates: every currency in one answer, no key.
pub const COINBASE_RATES: &str = "https://api.coinbase.com/v2/exchange-rates?currency=BTC";

/// Prices of one bitcoin, by currency code (upper case).
pub type Prices = HashMap<String, f64>;

/// Where a price can be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The mempool server (mempool.space, or the wallet owner's own).
    Mempool,
    Coinbase,
}

impl Source {
    fn other(self) -> Source {
        match self {
            Source::Mempool => Source::Coinbase,
            Source::Coinbase => Source::Mempool,
        }
    }
}

/// What is remembered between requests.
#[derive(Debug)]
pub struct Book {
    /// The source in use: asked first, until it fails.
    pub using: Source,
    kept: Option<(Instant, Prices)>,
    failed: Option<Instant>,
}

impl Default for Book {
    fn default() -> Self {
        Book { using: Source::Mempool, kept: None, failed: None }
    }
}

impl Book {
    /// The prices, from what is kept when that is fresh enough, otherwise
    /// asked for through `ask`. `both`: the second source may be used.
    pub async fn prices<F, Fut>(&mut self, now: Instant, both: bool, mut ask: F) -> Option<Prices>
    where
        F: FnMut(Source) -> Fut,
        Fut: Future<Output = Option<Prices>>,
    {
        if let Some((at, p)) = &self.kept {
            if now.duration_since(*at) < KEEP {
                return Some(p.clone());
            }
        }
        // The last answer, while it isn't too old to go on using.
        let last = |kept: &Option<(Instant, Prices)>| kept.as_ref().filter(|(at, _)| now.duration_since(*at) < TOO_OLD).map(|(_, p)| p.clone());
        if self.failed.is_some_and(|at| now.duration_since(at) < QUIET_AFTER_FAILURE) {
            return last(&self.kept);
        }
        // Without a second source there is nothing to switch to.
        if !both {
            self.using = Source::Mempool;
        }
        let first = self.using;
        let order = if both { vec![first, first.other()] } else { vec![first] };
        for source in order {
            if let Some(p) = ask(source).await.filter(|p| !p.is_empty()) {
                self.using = source;
                self.kept = Some((now, p.clone()));
                self.failed = None;
                return Some(p);
            }
        }
        self.failed = Some(now);
        last(&self.kept)
    }
}

/// mempool's `/v1/prices`: `{"time":…,"USD":48019,"CAD":69233,…}`.
pub fn read_mempool(body: &str) -> Option<Prices> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let out: Prices = json
        .as_object()?
        .iter()
        .filter(|(k, _)| is_currency(k))
        .filter_map(|(k, v)| Some((k.clone(), v.as_f64().filter(|p| p.is_finite() && *p > 0.0)?)))
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Coinbase's exchange rates: `{"data":{"currency":"BTC","rates":{"USD":"79614.49",…}}}`.
/// The rates are text, and other coins are in the list beside money.
pub fn read_coinbase(body: &str) -> Option<Prices> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let data = json.get("data")?;
    if data.get("currency")?.as_str()? != "BTC" {
        return None;
    }
    let out: Prices = data
        .get("rates")?
        .as_object()?
        .iter()
        .filter(|(k, _)| is_currency(k))
        .filter_map(|(k, v)| {
            let p = match v {
                serde_json::Value::String(s) => s.parse::<f64>().ok()?,
                other => other.as_f64()?,
            };
            (p.is_finite() && p > 0.0).then(|| (k.clone(), p))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Three capital letters, as currency codes are.
fn is_currency(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase())
}

static BOOK: std::sync::OnceLock<tokio::sync::Mutex<Book>> = std::sync::OnceLock::new();

async fn get(url: String, wait: Duration) -> Option<String> {
    let host = url.split('/').nth(2).unwrap_or_default().to_string();
    let started = Instant::now();
    let res = sessions_tor::route::client()
        .get(url)
        .header("User-Agent", "SessionsWallet")
        .timeout(wait)
        .send()
        .await
        .and_then(|r| r.error_for_status());
    let body = match res {
        Ok(r) => r.text().await,
        Err(e) => Err(e),
    };
    // Said in the log, so a price that goes missing can be explained.
    match body {
        Ok(b) => Some(b),
        Err(e) => {
            tracing::info!("price: {host} didn't answer after {} ms: {}", started.elapsed().as_millis(), e.without_url());
            None
        }
    }
}

/// Every price the wallet can have right now. `esplora`: the wallet owner's
/// own server, when one is set (then only it is asked).
///
/// The lock is held across the request on purpose: everyone who asks
/// meanwhile gets the same answer instead of sending their own request.
pub async fn prices(esplora: Option<&str>) -> Option<Prices> {
    let own = esplora.is_some();
    let base = esplora.unwrap_or("https://mempool.space/api").trim_end_matches('/').to_string();
    // While Tor is on, mempool.space is asked at its onion address (it
    // refuses Tor's exits), and everything gets longer to answer.
    let mempool = format!("{}/v1/prices", crate::tor_url(&base).trim_end_matches('/'));
    let wait = Duration::from_secs(if sessions_tor::route::tor_wanted() { 25 } else { 8 });
    let mut book = BOOK.get_or_init(Default::default).lock().await;
    let before = book.using;
    let got = book
        .prices(Instant::now(), !own, |source| {
            let mempool = mempool.clone();
            async move {
                match source {
                    Source::Mempool => read_mempool(&get(mempool, wait).await?),
                    Source::Coinbase => read_coinbase(&get(COINBASE_RATES.to_string(), wait).await?),
                }
            }
        })
        .await;
    if book.using != before {
        tracing::info!("price: now asking {:?} ({:?} didn't answer)", book.using, before);
    }
    got
}

/// One currency's price (see [`prices`]).
pub async fn price(esplora: Option<&str>, currency: &str) -> Option<f64> {
    prices(esplora).await?.get(&currency.to_uppercase()).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn p(usd: f64) -> Prices {
        HashMap::from([("USD".to_string(), usd), ("CAD".to_string(), usd * 1.4)])
    }

    /// Ask through a list of which sources answer, noting each one asked.
    async fn ask(book: &mut Book, now: Instant, both: bool, up: &[Source], asked: &RefCell<Vec<Source>>) -> Option<Prices> {
        book.prices(now, both, |s| {
            asked.borrow_mut().push(s);
            let ok = up.contains(&s);
            async move { ok.then(|| p(if s == Source::Mempool { 100.0 } else { 101.0 })) }
        })
        .await
    }

    #[tokio::test]
    async fn one_request_serves_every_caller_for_a_minute() {
        let mut book = Book::default();
        let asked = RefCell::new(Vec::new());
        let t = Instant::now();
        let both = [Source::Mempool, Source::Coinbase];
        for secs in [0, 1, 30, 59] {
            let got = ask(&mut book, t + Duration::from_secs(secs), true, &both, &asked).await.unwrap();
            assert_eq!(got["USD"], 100.0);
            assert_eq!(got["CAD"], 140.0);
        }
        assert_eq!(*asked.borrow(), vec![Source::Mempool], "asked once in the first minute");
        ask(&mut book, t + Duration::from_secs(61), true, &both, &asked).await.unwrap();
        assert_eq!(asked.borrow().len(), 2, "and again after it");
    }

    #[tokio::test]
    async fn a_failing_source_hands_over_and_the_other_stays_in_use() {
        let mut book = Book::default();
        let asked = RefCell::new(Vec::new());
        let t = Instant::now();
        // mempool is down: Coinbase answers, in the same call.
        let got = ask(&mut book, t, true, &[Source::Coinbase], &asked).await.unwrap();
        assert_eq!(got["USD"], 101.0);
        assert_eq!(book.using, Source::Coinbase);
        assert_eq!(*asked.borrow(), vec![Source::Mempool, Source::Coinbase]);
        // mempool is back, but Coinbase is working: it stays in use, and
        // mempool isn't asked at all.
        asked.borrow_mut().clear();
        let both = [Source::Mempool, Source::Coinbase];
        ask(&mut book, t + Duration::from_secs(120), true, &both, &asked).await.unwrap();
        assert_eq!(*asked.borrow(), vec![Source::Coinbase]);
        assert_eq!(book.using, Source::Coinbase);
        // Coinbase fails: back to mempool, which then stays.
        asked.borrow_mut().clear();
        let got = ask(&mut book, t + Duration::from_secs(240), true, &[Source::Mempool], &asked).await.unwrap();
        assert_eq!(got["USD"], 100.0);
        assert_eq!(*asked.borrow(), vec![Source::Coinbase, Source::Mempool]);
        assert_eq!(book.using, Source::Mempool);
    }

    #[tokio::test]
    async fn when_nothing_answers_nothing_is_asked_again_for_a_while() {
        let mut book = Book::default();
        let asked = RefCell::new(Vec::new());
        let t = Instant::now();
        assert!(ask(&mut book, t, true, &[], &asked).await.is_none());
        assert_eq!(asked.borrow().len(), 2);
        // A burst of callers right after: no requests.
        for secs in [1, 5, 29] {
            assert!(ask(&mut book, t + Duration::from_secs(secs), true, &[], &asked).await.is_none());
        }
        assert_eq!(asked.borrow().len(), 2);
        // Later it is tried again, and an answer ends the quiet.
        let got = ask(&mut book, t + Duration::from_secs(31), true, &[Source::Mempool], &asked).await;
        assert!(got.is_some());
        assert_eq!(asked.borrow().len(), 3);
    }

    #[tokio::test]
    async fn the_last_answer_is_used_while_none_can_be_had_but_not_for_ever() {
        let mut book = Book::default();
        let asked = RefCell::new(Vec::new());
        let t = Instant::now();
        ask(&mut book, t, true, &[Source::Mempool], &asked).await.unwrap();
        // Past its minute and everything is down: the last answer stays,
        // both when the sources were just asked and during the quiet after.
        for secs in [90, 100, 119, 400, 599] {
            let got = ask(&mut book, t + Duration::from_secs(secs), true, &[], &asked).await;
            assert_eq!(got.unwrap()["USD"], 100.0, "at {secs} s");
        }
        // The sources were still tried in between (every 30 s at most).
        let tries = asked.borrow().len();
        assert!(tries > 3 && tries <= 1 + 2 * 5, "{tries} requests");
        // Ten minutes old: no price, rather than a wrong one.
        assert!(ask(&mut book, t + Duration::from_secs(601), true, &[], &asked).await.is_none());
        // A fresh answer replaces it as soon as one comes.
        let got = ask(&mut book, t + Duration::from_secs(640), true, &[Source::Coinbase], &asked).await.unwrap();
        assert_eq!(got["USD"], 101.0);
    }

    #[tokio::test]
    async fn a_wallet_on_its_own_server_asks_only_that_server() {
        let mut book = Book::default();
        let asked = RefCell::new(Vec::new());
        let t = Instant::now();
        assert!(ask(&mut book, t, false, &[Source::Coinbase], &asked).await.is_none());
        assert_eq!(*asked.borrow(), vec![Source::Mempool]);
        // Even if Coinbase had been in use before the server was set.
        let mut book = Book { using: Source::Coinbase, ..Default::default() };
        asked.borrow_mut().clear();
        ask(&mut book, t, false, &[Source::Mempool, Source::Coinbase], &asked).await.unwrap();
        assert_eq!(*asked.borrow(), vec![Source::Mempool]);
    }

    #[test]
    fn mempools_answer_is_read() {
        // As answered on 2026-12-29.
        let body = r#"{"time":1798578309,"USD":48019,"EUR":45197,"GBP":37732,"CAD":69233,"CHF":41724,"AUD":73941,"JPY":7817521}"#;
        let got = read_mempool(body).unwrap();
        assert_eq!(got["CAD"], 69233.0);
        assert_eq!(got["JPY"], 7817521.0);
        assert_eq!(got.len(), 7, "the time is not a price");
        // A currency it has no price for is written 0 or -1.
        let got = read_mempool(r#"{"time":1,"USD":48019,"EUR":0,"GBP":-1}"#).unwrap();
        assert_eq!(got.len(), 1);
        assert!(read_mempool("<html>blocked</html>").is_none());
        assert!(read_mempool(r#"{"time":1}"#).is_none());
        assert!(read_mempool(r#"{"error":"Too Many Requests"}"#).is_none());
    }

    #[test]
    fn coinbases_answer_is_read() {
        let body = r#"{"data":{"currency":"BTC","rates":{"USD":"79614.49","CAD":"111550.515755333330679517","JPY":"12548007.923104","ETH":"24.1","USDC":"79614.49","1INCH":"300000","XAU":"0"}}}"#;
        let got = read_coinbase(body).unwrap();
        assert_eq!(got["USD"], 79614.49);
        assert!((got["CAD"] - 111550.5157).abs() < 0.001);
        assert_eq!(got["JPY"], 12548007.923104);
        assert!(!got.contains_key("USDC") && !got.contains_key("1INCH") && !got.contains_key("XAU"));
        // The rates of something other than bitcoin are refused.
        assert!(read_coinbase(r#"{"data":{"currency":"USD","rates":{"CAD":"1.4"}}}"#).is_none());
        assert!(read_coinbase(r#"{"errors":[{"id":"rate_limit_exceeded"}]}"#).is_none());
        assert!(read_coinbase("").is_none());
    }

    /// Needs the internet: both sources answer, are read, and agree.
    /// `cargo test -p rail-onchain --lib price::tests::live -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn live_both_sources_answer_and_agree() {
        let wait = Duration::from_secs(15);
        let m = read_mempool(&get("https://mempool.space/api/v1/prices".into(), wait).await.expect("mempool.space answers")).expect("its answer is read");
        let c = read_coinbase(&get(COINBASE_RATES.into(), wait).await.expect("Coinbase answers")).expect("its answer is read");
        for code in ["USD", "CAD", "EUR", "GBP", "AUD", "CHF", "JPY"] {
            let (a, b) = (m[code], c[code]);
            assert!((a - b).abs() / a < 0.02, "{code}: mempool {a}, Coinbase {b}");
        }
    }
}
