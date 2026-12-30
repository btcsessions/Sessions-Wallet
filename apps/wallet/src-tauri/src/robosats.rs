//! RoboSats on the Buy/Sell screen: buying and selling bitcoin with another
//! person over Lightning, with no account (the robots, their keys, the
//! coordinators' API and the chat are in `sessions_robosats`).
//!
//! Rules kept here:
//! * **Nothing connects while the tile sits on the screen.** Tor is started
//!   when the person taps Buy or Sell (`robosats_connect`), for RoboSats
//!   alone: the wallet's own route is not touched (`sessions_tor::hold`).
//!   While a trade or an offer is open, Tor stays up and the trade is looked
//!   at about once a minute so the phone can say when something changes.
//! * **Nothing is paid from here.** A bond and the sats being sold are
//!   Lightning invoices the screen hands to the wallet's pay sheet, where the
//!   person confirms each one. This file only notes when one was handed over.
//! * **Only onion addresses.** The client refuses any other.
//! * **The wallet handles the robot.** One per trade, made from the wallet's
//!   phrase by a counter, kept until the trade is settled, then dropped. Its
//!   number is kept, so it can be made again.
//! * **Easy on the coordinators.** Offers are kept for a minute, a trade is
//!   asked for at most every few seconds however often the screen asks, and
//!   a coordinator's terms for ten minutes.
//!
//! What's kept, and where: `robosats.bin`, sealed with the key that seals
//! the rest of what stays on this device. Not in the backup, not synced: a
//! trade is finished on the phone it was started on (or in RoboSats' own app
//! with the robot's code).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sessions_core::{Error, Method, RailKind, Result};
use sessions_robosats::api::{Auth, BookOrder, Client, Info, Limit, NewOrder, Order};
use sessions_robosats::chat::{self, ChatMessage};
use sessions_robosats::federation::{self, Coordinator, COORDINATORS};
use sessions_robosats::identity;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

const LOCAL_LABEL: &[u8] = b"robosats-local";
/// BIP85 (HEX) index of the secret every robot is made from ("rob").
const ROOT_INDEX: u32 = 0x72_6f_62;
const OFFERS_FOR: Duration = Duration::from_secs(60);
const TRADE_EVERY: Duration = Duration::from_secs(5);
/// Right after the person acts on a trade (a confirm, a hold handed to the
/// pay screen), its coordinator is asked this often, for this long. Then
/// back to `TRADE_EVERY`: a coordinator is somebody's small server.
const QUICK_EVERY: Duration = Duration::from_secs(2);
const QUICK_FOR: Duration = Duration::from_secs(45);
/// How long one coordinator is waited on for its offers.
const OFFERS_WAIT: Duration = Duration::from_secs(40);
const TERMS_FOR: Duration = Duration::from_secs(600);
/// How often an open trade is looked at with the screen away.
const WATCH_EVERY: Duration = Duration::from_secs(60);
/// The routing allowance RoboSats' own app starts with (parts per million).
const ROUTING_PPM: u64 = 1000;
const MAX_ROUTING_PPM: u64 = 10_000;
const MAX_HISTORY: usize = 60;

// A trade's status, as coordinators number them.
const PUBLIC: u64 = 1;
const PAUSED: u64 = 2;
const TAKER_BONDING: u64 = 3;
const CANCELLED: u64 = 4;
const EXPIRED: u64 = 5;
const WAITING_BOTH: u64 = 6;
const WAITING_ESCROW: u64 = 7;
const WAITING_INVOICE: u64 = 8;
const CHAT: u64 = 9;
const FIAT_SENT: u64 = 10;
const DISPUTE: u64 = 11;
const CANCELLED_TOGETHER: u64 = 12;
const PAYING: u64 = 13;
const DONE: u64 = 14;
const PAYOUT_FAILED: u64 = 15;
const DISPUTE_WAITING: u64 = 16;
const MAKER_LOST: u64 = 17;
const TAKER_LOST: u64 = 18;

impl Paths {
    /// This device's RoboSats robots and trades (sealed; local).
    fn robosats(&self) -> std::path::PathBuf {
        self.root.join("robosats.bin")
    }
}

static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// The RoboSats screen is open (Tor is wanted even with no trade).
static SHEET: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// What the watch needs to look at a trade with the wallet locked: where it
/// is and what stands for its robot. Not the robot's token or keys.
#[derive(Debug, Clone, PartialEq)]
struct Watched {
    key: String,
    alias: String,
    order_id: u64,
    token_b91: String,
    status: u64,
    alert: bool,
    selling: bool,
}

#[derive(Default)]
struct Heard {
    offers: HashMap<(u64, u64), (Instant, OffersView)>,
    terms: HashMap<String, (Instant, Info, HashMap<u64, Limit>)>,
    orders: HashMap<String, (Instant, Order)>,
    /// A trade the person just did something on: looked at more often for a
    /// short while, so the screen moves when the coordinator does.
    quick: HashMap<String, Instant>,
    watch: Vec<Watched>,
}

static HEARD: LazyLock<Mutex<Heard>> = LazyLock::new(|| Mutex::new(Heard::default()));

fn heard<T>(f: impl FnOnce(&mut Heard) -> T) -> T {
    match HEARD.lock() {
        Ok(mut h) => f(&mut h),
        Err(e) => f(&mut e.into_inner()),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What the screen says when a coordinator didn't answer. Plain words: the
/// HTTP library's own ("error sending request") and the wallet's general
/// "network mismatch:" mean nothing to a person in a trade (0.1.117).
const UNREACHABLE: &str = "Couldn't reach the coordinator just now. Your trade is safe.";
const NO_TOR: &str = "Couldn't connect privately just now.";

fn rs(e: sessions_robosats::Error) -> Error {
    match e {
        sessions_robosats::Error::Tor(why) => {
            tracing::info!("robosats: Tor: {why}");
            Error::Invalid(NO_TOR.into())
        }
        sessions_robosats::Error::Unreachable(why) => {
            tracing::info!("robosats: unreachable: {why}");
            Error::Invalid(UNREACHABLE.into())
        }
        other => Error::Invalid(other.to_string()),
    }
}

/// The request may or may not have arrived: the coordinator wasn't heard.
fn unheard(e: &sessions_robosats::Error) -> bool {
    matches!(e, sessions_robosats::Error::Tor(_) | sessions_robosats::Error::Unreachable(_))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Robot {
    token: String,
    public: String,
    private: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Trade {
    alias: String,
    order_id: u64,
    /// Which of this wallet's robots: it can be made again from this.
    n: u32,
    /// Gone once the trade is settled.
    robot: Option<Robot>,
    /// This wallet posted the offer (otherwise it took someone's).
    maker: bool,
    selling: bool,
    currency: u64,
    started: u64,
    status: u64,
    /// Fiat: one amount, or the range of an offer nobody has taken yet.
    amount: Option<f64>,
    low: Option<f64>,
    high: Option<f64>,
    sats: u64,
    peer: String,
    method: String,
    premium: f64,
    bond_sats: u64,
    /// When the bond's invoice was handed to the pay sheet.
    bond_at: Option<u64>,
    escrow_sats: u64,
    escrow_at: Option<u64>,
    alert: bool,
    ended: Option<u64>,
    /// Routing allowance of the payout invoice last given.
    ppm: u64,
}

impl Trade {
    fn key(&self) -> String {
        format!("{}/{}", self.alias, self.order_id)
    }

    fn open(&self) -> bool {
        self.ended.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The number the next robot gets.
    next_robot: u32,
    /// Newest first.
    trades: Vec<Trade>,
    currency: Option<String>,
}

fn load(state: &AppState, key: &sessions_spend::cards::CardKey) -> Kept {
    std::fs::read(state.paths.robosats())
        .ok()
        .and_then(|sealed| key.open(LOCAL_LABEL, &sealed).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, key: &sessions_spend::cards::CardKey, kept: &Kept) -> Result<()> {
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(kept).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.robosats(), &key.seal(LOCAL_LABEL, &plain)?)
}

async fn unlocked(state: &AppState) -> Result<()> {
    state.check_screen()?;
    if state.inner.lock().await.is_none() {
        return Err(Error::Locked);
    }
    Ok(())
}

async fn kept(state: &AppState) -> Result<Kept> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    Ok(load(state, &key))
}

async fn change<T>(state: &AppState, f: impl FnOnce(&mut Kept) -> T) -> Result<(Kept, T)> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    let mut kept = load(state, &key);
    let out = f(&mut kept);
    kept.trades.sort_by_key(|t| std::cmp::Reverse(t.started));
    // Open trades are never dropped for room.
    while kept.trades.len() > MAX_HISTORY {
        match kept.trades.iter().rposition(|t| !t.open()) {
            Some(i) => {
                kept.trades.remove(i);
            }
            None => break,
        }
    }
    save(state, &key, &kept)?;
    set_watch(&kept);
    Ok((kept, out))
}

/// Tell the watch which trades are open.
fn set_watch(kept: &Kept) {
    let list: Vec<Watched> = kept
        .trades
        .iter()
        .filter(|t| t.open())
        .filter_map(|t| {
            let robot = t.robot.as_ref()?;
            Some(Watched { key: t.key(), alias: t.alias.clone(), order_id: t.order_id, token_b91: identity::token_b91(&robot.token), status: t.status, alert: t.alert, selling: t.selling })
        })
        .collect();
    heard(|h| h.watch = list);
}

/// The secret every robot of this wallet is made from.
async fn root(state: &AppState) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let master = u.seed.master_xpriv(u.config.network)?;
    Ok(zeroize::Zeroizing::new(crate::nostr_id::bip85_hex(&master, 64, ROOT_INDEX)?))
}

// ---------------------------------------------------------------- Tor

/// Where the private connection stands, for the connecting screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorView {
    /// "off", "starting", "ready" or "failed".
    pub state: String,
    pub progress: u8,
    pub error: Option<String>,
}

fn tor_view() -> TorView {
    match sessions_tor::status() {
        Some(s) if s.available => TorView { state: s.state, progress: s.progress, error: s.error },
        _ => TorView { state: "failed".into(), progress: 0, error: Some("Tor isn't included in this build of the app.".into()) },
    }
}

/// Tor's local port, started if need be, for RoboSats alone.
fn port() -> Result<u16> {
    sessions_tor::hold().map_err(|e| Error::Invalid(format!("Couldn't connect privately: {e}")))
}

fn client() -> Result<Client> {
    Client::new(port()?).map_err(rs)
}

/// Stop Tor if RoboSats was the only thing using it and has no more use for it.
fn release_if_idle() {
    let open = heard(|h| !h.watch.is_empty());
    if !open && !SHEET.load(Ordering::SeqCst) && sessions_tor::held() {
        sessions_tor::release();
    }
}

// ---------------------------------------------------------------- views

/// One line of the tile and the "Your trades" list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TradeBrief {
    pub key: String,
    pub coordinator: String,
    pub maker: bool,
    pub selling: bool,
    pub currency: String,
    pub amount: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub sats: u64,
    pub peer: String,
    pub status: u64,
    pub started: u64,
    pub ended: Option<u64>,
    pub open: bool,
}

fn brief(t: &Trade) -> TradeBrief {
    TradeBrief {
        key: t.key(),
        coordinator: federation::by_alias(&t.alias).map(|c| c.name).unwrap_or(&t.alias).to_string(),
        maker: t.maker,
        selling: t.selling,
        currency: federation::currency_code(t.currency).unwrap_or("").to_string(),
        amount: t.amount,
        low: t.low,
        high: t.high,
        sats: t.sats,
        peer: t.peer.clone(),
        status: t.status,
        started: t.started,
        ended: t.ended,
        open: t.open(),
    }
}

/// `robosats_state`: what the tile draws. Nothing here connects.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub trades: Vec<TradeBrief>,
    pub open: usize,
    pub currency: Option<String>,
    pub tor: TorView,
}

fn view_of(kept: &Kept) -> View {
    View { trades: kept.trades.iter().map(brief).collect(), open: kept.trades.iter().filter(|t| t.open()).count(), currency: kept.currency.clone(), tor: tor_view() }
}

/// A trade on screen: what the coordinator says, and what this phone knows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TradeView {
    pub brief: TradeBrief,
    pub alias: String,
    pub order: Order,
    pub bond_at: Option<u64>,
    pub escrow_at: Option<u64>,
    /// What the payout invoice will be for (buying), after the routing allowance.
    pub payout_sats: u64,
    pub routing_ppm: u64,
    pub alert: bool,
    /// The robot is gone: nothing more can be done on this trade from here.
    pub retired: bool,
    /// When the coordinator was last heard about this trade (unix seconds).
    pub checked_at: Option<u64>,
    /// The wallet is looking more often for a moment, after something the
    /// person did.
    pub quick: bool,
}

fn quick(key: &str) -> bool {
    heard(|h| h.quick.get(key).is_some_and(|at| at.elapsed() < QUICK_FOR))
}

fn hurry(key: &str) {
    heard(|h| {
        h.quick.retain(|_, at| at.elapsed() < QUICK_FOR);
        h.quick.insert(key.to_string(), Instant::now());
    });
}

fn trade_view(t: &Trade, mut order: Order) -> TradeView {
    let ppm = if t.ppm == 0 { ROUTING_PPM } else { t.ppm };
    // A coordinator names the bond's and the held sats' amounts only while
    // their invoices are on offer; afterwards those fields read 0. The
    // screen is given what this phone kept (0.1.117: it showed "0 sats").
    if order.bond_satoshis == 0 {
        order.bond_satoshis = t.bond_sats;
    }
    if order.escrow_satoshis == 0 {
        order.escrow_satoshis = t.escrow_sats;
    }
    let key = t.key();
    let checked_at = heard(|h| h.orders.get(&key).map(|(at, _)| now().saturating_sub(at.elapsed().as_secs())));
    TradeView {
        checked_at,
        quick: quick(&key),
        brief: brief(t),
        alias: t.alias.clone(),
        payout_sats: federation::payout_sats(order.invoice_amount, ppm),
        order,
        bond_at: t.bond_at,
        escrow_at: t.escrow_at,
        routing_ppm: ppm,
        alert: t.alert,
        retired: t.robot.is_none(),
    }
}

/// Settled, with nothing left for the robot to claim.
fn settled(status: u64) -> bool {
    matches!(status, CANCELLED | EXPIRED | CANCELLED_TOGETHER | DONE)
}

/// Over, though the robot may still have something to claim (a dispute's
/// winner claims with it).
fn over(status: u64) -> bool {
    settled(status) || matches!(status, MAKER_LOST | TAKER_LOST)
}

/// Take what the coordinator says into what's kept.
fn absorb(t: &mut Trade, o: &Order, at: u64) {
    t.status = o.status;
    if o.currency > 0 {
        t.currency = o.currency;
    }
    if o.is_participant || o.is_maker || o.is_taker {
        t.selling = o.is_seller || (!o.is_buyer && t.selling);
    }
    if let Some(a) = o.amount.filter(|a| *a > 0.0) {
        t.amount = Some(a);
    } else if o.has_range {
        t.low = o.min_amount;
        t.high = o.max_amount;
    }
    let sats = if o.trade_satoshis > 0 { o.trade_satoshis } else { o.satoshis_now };
    if sats > 0 {
        t.sats = sats;
    }
    let peer = if t.maker { &o.taker_nick } else { &o.maker_nick };
    if !peer.is_empty() && peer != "None" {
        t.peer = peer.clone();
    }
    if !o.payment_method.is_empty() {
        t.method = o.payment_method.clone();
    }
    if o.bond_satoshis > 0 {
        t.bond_sats = o.bond_satoshis;
    }
    if o.escrow_satoshis > 0 {
        t.escrow_sats = o.escrow_satoshis;
    }
    // An offer this wallet tried to take, and the coordinator no longer counts
    // it in: the time to hold the bond ran out, or someone else got there
    // first. Over for this wallet; the robot is kept in case a bond was held.
    let passed_over = !t.maker && o.id == t.order_id && !o.is_participant && !o.is_maker && !o.is_taker;
    if (over(o.status) || passed_over) && t.ended.is_none() {
        t.ended = Some(at);
    }
    if settled(o.status) {
        // The robot is retired. Its number stays, so it can be made again.
        t.robot = None;
    }
}

// ---------------------------------------------------------------- offers

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub alias: String,
    pub coordinator: String,
    /// Share of the trade the taker pays, as a fraction.
    pub taker_fee: f64,
    #[serde(flatten)]
    pub order: BookOrder,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OffersView {
    pub offers: Vec<Offer>,
    /// Coordinators that answered, and those that didn't.
    pub answered: Vec<String>,
    pub silent: Vec<String>,
}

async fn terms(client: &Client, c: &Coordinator) -> Result<(Info, HashMap<u64, Limit>)> {
    if let Some((info, limits)) = heard(|h| h.terms.get(c.alias).filter(|(at, ..)| at.elapsed() < TERMS_FOR).map(|(_, i, l)| (i.clone(), l.clone()))) {
        return Ok((info, limits));
    }
    let base = c.base();
    let info = client.info(&base).await.map_err(rs)?;
    let limits = client.limits(&base).await.map_err(rs)?;
    heard(|h| h.terms.insert(c.alias.to_string(), (Instant::now(), info.clone(), limits.clone())));
    Ok((info, limits))
}

/// Offers from every coordinator at once. `selling`: the person wants to
/// sell, so they see people buying (and the other way round).
pub async fn offers(state: &AppState, currency: &str, selling: bool) -> Result<OffersView> {
    unlocked(state).await?;
    let id = federation::currency_id(currency).ok_or_else(|| Error::Invalid(format!("RoboSats doesn't list {currency}")))?;
    let kind = if selling { 0 } else { 1 };
    if let Some(v) = heard(|h| h.offers.get(&(id, kind)).filter(|(at, _)| at.elapsed() < OFFERS_FOR).map(|(_, v)| v.clone())) {
        return Ok(v);
    }
    let client = client()?;
    let asks = COORDINATORS.iter().map(|c| {
        let client = client.clone();
        async move {
            // The book and the terms together, and not waited on for long: one
            // slow coordinator mustn't hold up the others' offers.
            let base = c.base();
            let both = async { tokio::join!(client.book(&base, id, kind), terms(&client, c)) };
            let (book, terms) = tokio::time::timeout(OFFERS_WAIT, both).await.map_err(|_| Error::Invalid("no answer in time".into()))?;
            // A coordinator's fee is on its info page; without it the offers still show.
            let fee = terms.map(|(i, _)| i.taker_fee).unwrap_or(0.0);
            Ok::<_, Error>((c, book.map_err(rs)?, fee))
        }
    });
    let mut view = OffersView::default();
    for (c, result) in COORDINATORS.iter().zip(futures_util::future::join_all(asks).await) {
        match result {
            Ok((_, book, fee)) => {
                view.answered.push(c.name.to_string());
                view.offers.extend(book.into_iter().filter(|o| o.kind == kind && o.currency == id).map(|order| Offer { alias: c.alias.to_string(), coordinator: c.name.to_string(), taker_fee: fee, order }));
            }
            Err(e) => {
                tracing::info!("robosats: {} didn't answer: {e}", c.alias);
                view.silent.push(c.name.to_string());
            }
        }
    }
    if view.answered.is_empty() {
        return Err(Error::Invalid("Couldn't connect privately: no RoboSats coordinator answered over Tor.".into()));
    }
    // Best price for the person first: highest when selling, lowest when buying.
    view.offers.sort_by(|a, b| if selling { b.order.premium.total_cmp(&a.order.premium) } else { a.order.premium.total_cmp(&b.order.premium) });
    heard(|h| h.offers.insert((id, kind), (Instant::now(), view.clone())));
    let _ = change(state, |k| k.currency = Some(currency.to_uppercase())).await;
    Ok(view)
}

// ---------------------------------------------------------------- robots

/// A new robot, known to its coordinator, with the keys the coordinator holds for it.
async fn new_robot(state: &AppState, client: &Client, c: &Coordinator) -> Result<(u32, Robot)> {
    let root = root(state).await?;
    let ((), n) = {
        let (_, n) = change(state, |k| {
            let n = k.next_robot;
            k.next_robot += 1;
            n
        })
        .await?;
        ((), n)
    };
    let token = identity::token(&root, n);
    let made = {
        let token = token.clone();
        tauri::async_runtime::spawn_blocking(move || identity::generate_keys(&token, now())).await.map_err(|e| Error::Invalid(e.to_string()))?.map_err(rs)?
    };
    let nostr = identity::nostr_key(&token).map_err(rs)?.public_hex();
    let b91 = identity::token_b91(&token);
    let info = client.robot(&c.base(), &Auth { token_b91: &b91, keys: Some((&made.public, &made.private, &nostr)) }).await.map_err(rs)?;
    // A coordinator that has met this robot before (the wallet was restored)
    // keeps its first keys: those are the ones that sign.
    let (public, private) = if info.public_key.is_empty() || info.encrypted_private_key.is_empty() {
        (made.public, made.private)
    } else {
        (identity::from_header(&info.public_key), identity::from_header(&info.encrypted_private_key))
    };
    if info.active_order_id.is_some_and(|id| id > 0.0) {
        return Err(Error::Invalid("This robot is already in a trade. Try again: the next one is new.".into()));
    }
    Ok((n, Robot { token: token.to_string(), public, private }))
}

fn coordinator(alias: &str) -> Result<&'static Coordinator> {
    federation::by_alias(alias).ok_or_else(|| Error::Invalid("That coordinator isn't one this wallet knows".into()))
}

fn sign(robot: &Robot, text: &str) -> Result<String> {
    identity::clearsign(text, &robot.private, &robot.token).map_err(rs)
}

async fn find(state: &AppState, key: &str) -> Result<Trade> {
    kept(state).await?.trades.into_iter().find(|t| t.key() == key).ok_or_else(|| Error::Invalid("That trade isn't on this phone".into()))
}

fn live(t: &Trade) -> Result<&Robot> {
    t.robot.as_ref().ok_or_else(|| Error::Invalid("This trade is finished and its robot is retired".into()))
}

/// A finished trade as this phone remembers it, for when the coordinator is
/// no longer asked (its robot is gone).
fn remembered(t: &Trade) -> Order {
    Order {
        id: t.order_id,
        status: t.status,
        currency: t.currency,
        amount: t.amount,
        min_amount: t.low,
        max_amount: t.high,
        has_range: t.amount.is_none(),
        payment_method: t.method.clone(),
        premium: t.premium,
        is_maker: t.maker,
        is_taker: !t.maker,
        is_participant: true,
        is_seller: t.selling,
        is_buyer: !t.selling,
        maker_nick: if t.maker { String::new() } else { t.peer.clone() },
        taker_nick: if t.maker { t.peer.clone() } else { String::new() },
        trade_satoshis: t.sats,
        bond_satoshis: t.bond_sats,
        escrow_satoshis: t.escrow_sats,
        ..Order::default()
    }
}

/// RoboSats' own number for "This order has been cancelled" (`api/views.py`,
/// `OrderView.get`): what a coordinator answers, in place of the order, once
/// an order was cancelled by one side or by both.
const ORDER_CANCELLED: u64 = 1043;

/// Is this refusal the coordinator saying the order was cancelled? Then the
/// status to keep: cancelled together if the trade had got as far as the
/// chat (the only place both sides can agree to), cancelled otherwise.
///
/// Only that one refusal ends a trade. "Not found" and "not yours" are left
/// as errors: wrong once, they would drop a trade that still holds sats.
fn called_off(e: &sessions_robosats::Error, t: &Trade) -> Option<u64> {
    let sessions_robosats::Error::Refused { code, message } = e else { return None };
    let says_so = *code == ORDER_CANCELLED || (*code == 0 && message.to_lowercase().contains("order has been cancelled"));
    says_so.then_some(if matches!(t.status, CHAT | FIAT_SENT) { CANCELLED_TOGETHER } else { CANCELLED })
}

/// Ask the coordinator about a trade and keep what it says.
async fn refresh(state: &AppState, t: &Trade, force: bool) -> Result<TradeView> {
    let key = t.key();
    let Some(robot) = t.robot.as_ref() else {
        // Retired: show what was last known.
        let order = heard(|h| h.orders.get(&key).map(|(_, o)| o.clone())).unwrap_or_else(|| remembered(t));
        return Ok(trade_view(t, order));
    };
    if !force {
        let every = if quick(&key) { QUICK_EVERY } else { TRADE_EVERY };
        if let Some(o) = heard(|h| h.orders.get(&key).filter(|(at, _)| at.elapsed() < every).map(|(_, o)| o.clone())) {
            return Ok(trade_view(t, o));
        }
    }
    let c = coordinator(&t.alias)?;
    let b91 = identity::token_b91(&robot.token);
    let order = match client()?.order(&c.base(), t.order_id, &Auth { token_b91: &b91, keys: None }).await {
        Ok(order) => order,
        // A cancelled order is no longer shown: the coordinator refuses the
        // question instead. That refusal is the answer, and the trade is over.
        Err(e) => match called_off(&e, t) {
            Some(status) => {
                tracing::info!("robosats: {key} was cancelled, as the coordinator's refusal says");
                Order { status, ..remembered(t) }
            }
            None => return Err(rs(e)),
        },
    };
    heard(|h| h.orders.insert(key.clone(), (Instant::now(), order.clone())));
    let (kept, _) = change(state, |k| {
        if let Some(mine) = k.trades.iter_mut().find(|x| x.key() == key) {
            absorb(mine, &order, now());
        }
    })
    .await?;
    let t = kept.trades.iter().find(|x| x.key() == key).cloned().unwrap_or_else(|| t.clone());
    release_if_idle();
    Ok(trade_view(&t, order))
}

// ---------------------------------------------------------------- starting

/// Take someone's offer. `amount`: how much of a range, in its currency.
pub async fn take(state: &AppState, app: &AppHandle, alias: &str, order_id: u64, amount: Option<f64>, selling: bool, alert: bool) -> Result<TradeView> {
    unlocked(state).await?;
    let c = coordinator(alias)?;
    let client = client()?;
    let (n, robot) = new_robot(state, &client, c).await?;
    let b91 = identity::token_b91(&robot.token);
    let auth = Auth { token_b91: &b91, keys: None };
    let signature = sign(&robot, &format!("take:{order_id}:{alias}"))?;
    let extra = match amount {
        Some(a) => serde_json::json!({ "amount": a }),
        None => serde_json::json!({}),
    };
    client.act(&c.base(), order_id, &auth, "take", &signature, extra).await.map_err(rs)?;
    // Kept the moment the coordinator has it, before anything else can go
    // wrong: a trade this phone started must never be one it has forgotten.
    let t = Trade { alias: alias.to_string(), order_id, n, robot: Some(robot), maker: false, selling, started: now(), amount, alert, ppm: ROUTING_PPM, status: PUBLIC, ..Trade::default() };
    let kept_trade = t.clone();
    change(state, move |k| k.trades.insert(0, kept_trade)).await?;
    heard(|h| h.offers.clear());
    start_watch(app);
    refresh(state, &t, true).await
}

/// A new offer, as the screen describes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferForm {
    pub selling: bool,
    pub currency: String,
    /// One amount (`low == high`) or a range.
    pub low: f64,
    pub high: f64,
    pub method: String,
    /// Percent over the market price.
    pub premium: f64,
    /// Hours it stays up.
    pub hours: u64,
    pub alert: bool,
}

fn checked(form: &OfferForm) -> Result<(u64, NewOrder)> {
    let currency = federation::currency_id(&form.currency).ok_or_else(|| Error::Invalid(format!("RoboSats doesn't list {}", form.currency)))?;
    if !(form.low > 0.0 && form.high >= form.low && form.high.is_finite()) {
        return Err(Error::Invalid("Set the amount first".into()));
    }
    let method = form.method.trim();
    if method.is_empty() || method.chars().count() > 70 {
        return Err(Error::Invalid("Say how you want to be paid (up to 70 letters)".into()));
    }
    if !(1..=24).contains(&form.hours) {
        return Err(Error::Invalid("An offer stays up for 1 to 24 hours".into()));
    }
    if !(-15.0..=15.0).contains(&form.premium) {
        return Err(Error::Invalid("Keep the price within 15% of the market".into()));
    }
    let one = (form.high - form.low).abs() < f64::EPSILON;
    let new = NewOrder {
        kind: if form.selling { 1 } else { 0 },
        currency,
        amount: one.then_some(form.low),
        range: (!one).then_some((form.low, form.high)),
        payment_method: method.to_string(),
        premium: (form.premium * 100.0).round() / 100.0,
        public_duration: form.hours * 3600,
        escrow_duration: 3 * 3600,
        bond_size: 3.0,
    };
    Ok((currency, new))
}

/// What posting an offer would mean, before anything is posted.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferQuote {
    pub alias: String,
    pub coordinator: String,
    /// Fiat for one bitcoin, as that coordinator has it.
    pub price: f64,
    pub min: f64,
    pub max: f64,
    pub bond_percent: f64,
    /// The bond covers the largest amount.
    pub bond_sats: u64,
    pub sats_low: u64,
    pub sats_high: u64,
    pub escrow_hours: u64,
}

/// The longest-standing coordinator that takes this offer.
async fn pick(client: &Client, currency: u64, low: f64, high: f64) -> Result<(&'static Coordinator, Info, Limit)> {
    let mut reached = false;
    for c in COORDINATORS.iter() {
        let Ok((info, limits)) = terms(client, c).await else { continue };
        reached = true;
        if federation::takes(limits.get(&currency), &info, low, high) {
            return Ok((c, info, limits.get(&currency).cloned().unwrap_or_default()));
        }
    }
    if !reached {
        return Err(Error::Invalid("Couldn't connect privately: no RoboSats coordinator answered over Tor.".into()));
    }
    Err(Error::Invalid("No coordinator takes an offer of that size in that currency. Try a smaller amount.".into()))
}

pub async fn quote(state: &AppState, form: &OfferForm) -> Result<OfferQuote> {
    unlocked(state).await?;
    let (currency, new) = checked(form)?;
    let (c, _info, limit) = pick(&client()?, currency, form.low, form.high).await?;
    // Selling above the market means fewer sats for the same money.
    let price = limit.price * (1.0 + new.premium / 100.0);
    let sats = |fiat: f64| if price > 0.0 { (fiat / price * 100_000_000.0) as u64 } else { 0 };
    Ok(OfferQuote {
        alias: c.alias.to_string(),
        coordinator: c.name.to_string(),
        price: limit.price,
        min: limit.min_amount,
        max: limit.max_amount,
        bond_percent: new.bond_size,
        bond_sats: (sats(form.high) as f64 * new.bond_size / 100.0) as u64,
        sats_low: sats(form.low),
        sats_high: sats(form.high),
        escrow_hours: new.escrow_duration / 3600,
    })
}

/// Post an offer on the longest-standing coordinator that takes it. It is
/// public once its bond is held.
pub async fn make(state: &AppState, app: &AppHandle, form: &OfferForm) -> Result<TradeView> {
    unlocked(state).await?;
    let (currency, new) = checked(form)?;
    let client = client()?;
    let (c, ..) = pick(&client, currency, form.low, form.high).await?;
    let (n, robot) = new_robot(state, &client, c).await?;
    let b91 = identity::token_b91(&robot.token);
    let auth = Auth { token_b91: &b91, keys: None };
    let signature = sign(&robot, &format!("make:{}:{}", c.alias, now()))?;
    let order_id = client.make(&c.base(), &auth, &new, &signature).await.map_err(rs)?;
    let t = Trade {
        alias: c.alias.to_string(),
        order_id,
        n,
        robot: Some(robot),
        maker: true,
        selling: form.selling,
        currency,
        started: now(),
        amount: new.amount,
        low: new.range.map(|r| r.0),
        high: new.range.map(|r| r.1),
        method: new.payment_method.clone(),
        premium: new.premium,
        alert: form.alert,
        ppm: ROUTING_PPM,
        ..Trade::default()
    };
    // Kept the moment the coordinator has it (see `take`).
    let kept_trade = t.clone();
    change(state, move |k| k.trades.insert(0, kept_trade)).await?;
    start_watch(app);
    refresh(state, &t, true).await
}

// ---------------------------------------------------------------- during

/// What the person may do to a trade from here.
const ACTIONS: [&str; 5] = ["cancel", "pause", "confirm", "undo_confirm", "dispute"];

pub async fn act(state: &AppState, key: &str, action: &str) -> Result<TradeView> {
    unlocked(state).await?;
    if !ACTIONS.contains(&action) {
        return Err(Error::Invalid("That isn't something a trade can do".into()));
    }
    let t = find(state, key).await?;
    let robot = live(&t)?;
    let c = coordinator(&t.alias)?;
    let b91 = identity::token_b91(&robot.token);
    let signature = sign(robot, &format!("{action}:{}:{}", t.order_id, t.alias))?;
    // Cancelling names the status the person was looking at, so a trade that
    // moved on meanwhile isn't cancelled by a stale screen.
    let extra = if action == "cancel" { serde_json::json!({ "cancel_status": t.status }) } else { serde_json::json!({}) };
    hurry(key);
    match client()?.act(&c.base(), t.order_id, &Auth { token_b91: &b91, keys: None }, action, &signature, extra).await {
        Ok(_) => refresh(state, &t, true).await,
        // No answer: it may have arrived all the same (a coordinator can
        // take longer over a confirm than Tor waits). The action is never
        // sent again by itself: look at the trade, and say which it was.
        Err(e) if unheard(&e) => {
            tracing::info!("robosats: no answer to {action}: {e}");
            match refresh(state, &t, true).await {
                Ok(v) if acted(action, t.status, &v.order) => Ok(v),
                Ok(_) => Err(Error::Invalid("That didn't reach the coordinator. Nothing has changed: try again.".into())),
                Err(_) => Err(Error::Invalid("Couldn't reach the coordinator just now. Your trade is safe. Give it a moment, then look again before trying once more.".into())),
            }
        }
        Err(e) => Err(rs(e)),
    }
}

/// After an action nobody answered: does the trade show that it happened?
fn acted(action: &str, was: u64, now: &Order) -> bool {
    match action {
        "pause" => now.status != was,
        "cancel" => now.status != was || now.pending_cancel,
        "dispute" => matches!(now.status, DISPUTE | DISPUTE_WAITING),
        "undo_confirm" => now.status == CHAT,
        // Buying, "I've sent it" moves the trade to FIAT_SENT; selling,
        // "I got it" moves it on from there.
        "confirm" => now.status != was && now.status >= FIAT_SENT,
        _ => false,
    }
}

/// A dispute statement, as the coordinator will read it.
pub async fn statement(state: &AppState, key: &str, text: &str) -> Result<TradeView> {
    unlocked(state).await?;
    let text = text.trim();
    if text.chars().count() < 100 || text.chars().count() > 5000 {
        return Err(Error::Invalid("Write at least 100 letters (and at most 5,000): what happened, and what proof you have".into()));
    }
    let t = find(state, key).await?;
    let robot = live(&t)?;
    let c = coordinator(&t.alias)?;
    let b91 = identity::token_b91(&robot.token);
    let signature = sign(robot, &format!("submit_statement:{}:{}", t.order_id, t.alias))?;
    client()?.act(&c.base(), t.order_id, &Auth { token_b91: &b91, keys: None }, "submit_statement", &signature, serde_json::json!({ "statement": text })).await.map_err(rs)?;
    refresh(state, &t, true).await
}

/// Spending: where a payout lands and what bonds are held from.
async fn spending(state: &AppState) -> Result<sessions_core::AccountId> {
    let wallet = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.wallet.clone();
    wallet
        .accounts()
        .await?
        .into_iter()
        .find(|a| a.rail == RailKind::Spark && a.receives.contains(&Method::Bolt11))
        .map(|a| a.id)
        .ok_or_else(|| Error::Invalid("RoboSats pays into Spending, and this wallet has no Spending account".into()))
}

/// Buying: make a Spending invoice for exactly what the coordinator will pay
/// and hand it over, signed by the robot. `bigger`: the last one couldn't be
/// routed, so allow the coordinator more for routing (the person gets
/// slightly less).
pub async fn payout(state: &AppState, key: &str, bigger: bool) -> Result<TradeView> {
    hurry(key);
    unlocked(state).await?;
    let t = find(state, key).await?;
    let robot = live(&t)?;
    let c = coordinator(&t.alias)?;
    let b91 = identity::token_b91(&robot.token);
    let auth = Auth { token_b91: &b91, keys: None };
    let client = client()?;
    let order = client.order(&c.base(), t.order_id, &auth).await.map_err(rs)?;
    if !order.is_buyer || !matches!(order.status, WAITING_BOTH | WAITING_INVOICE | PAYOUT_FAILED) || order.invoice_amount == 0 {
        return Err(Error::Invalid("This trade isn't waiting for where to send your sats".into()));
    }
    let last = if t.ppm == 0 { ROUTING_PPM } else { t.ppm };
    let ppm = if bigger { (last * 3).min(MAX_ROUTING_PPM) } else { last };
    let sats = federation::payout_sats(order.invoice_amount, ppm);
    let into = spending(state).await?;
    let wallet = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.wallet.clone();
    let target = wallet.receive(&into, Method::Bolt11, Some(sats), Some("RoboSats".to_string())).await?;
    let invoice = target.request.trim().trim_start_matches("lightning:").to_string();
    let signed_invoice = sign(robot, &invoice)?;
    let signature = sign(robot, &format!("update_invoice:{}:{}", t.order_id, t.alias))?;
    client
        .act(&c.base(), t.order_id, &auth, "update_invoice", &signature, serde_json::json!({ "invoice": signed_invoice, "routing_budget_ppm": ppm }))
        .await
        .map_err(rs)?;
    let key = key.to_string();
    change(state, |k| {
        if let Some(mine) = k.trades.iter_mut().find(|x| x.key() == key) {
            mine.ppm = ppm;
        }
    })
    .await?;
    refresh(state, &find(state, &key).await?, true).await
}

/// The bond's or the escrow's invoice was handed to the pay sheet. Nothing
/// is paid here; the time is kept so the history can call it what it is.
pub async fn handed(state: &AppState, key: &str, escrow: bool) -> Result<()> {
    unlocked(state).await?;
    let key = key.to_string();
    change(state, |k| {
        if let Some(t) = k.trades.iter_mut().find(|x| x.key() == key) {
            if escrow {
                t.escrow_at = Some(now());
            } else {
                t.bond_at = Some(now());
            }
        }
    })
    .await?;
    // The hold shows with the coordinator a moment after it is paid.
    hurry(&key);
    Ok(())
}

/// A payment from Spending that RoboSats only holds: its amount and the
/// time it could have been made in. The history uses these to say "Held"
/// and "Returned" where a wallet would otherwise say "Pending" and "Failed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hold {
    pub sats: u64,
    pub from: u64,
    pub until: u64,
    /// "bond" or "escrow".
    pub kind: String,
    pub open: bool,
}

fn holds_of(kept: &Kept, at: u64) -> Vec<Hold> {
    let mut out = Vec::new();
    for t in &kept.trades {
        let until = t.ended.unwrap_or(at) + 3600;
        for (sats, when, kind) in [(t.bond_sats, t.bond_at, "bond"), (t.escrow_sats, t.escrow_at, "escrow")] {
            if let Some(from) = when.filter(|_| sats > 0) {
                out.push(Hold { sats, from: from.saturating_sub(120), until, kind: kind.to_string(), open: t.open() });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- chat

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatView {
    pub messages: Vec<ChatMessage>,
    pub peer: String,
    pub peer_here: bool,
}

fn robots_of(order: &Order) -> Result<(String, String)> {
    if order.maker_nostr_pubkey.len() != 64 || order.taker_nostr_pubkey.len() != 64 {
        return Err(Error::Invalid("The chat opens once both bonds are held".into()));
    }
    Ok((order.maker_nostr_pubkey.to_lowercase(), order.taker_nostr_pubkey.to_lowercase()))
}

async fn chat_parts(state: &AppState, key: &str) -> Result<(Trade, Robot, &'static Coordinator, Order)> {
    unlocked(state).await?;
    let t = find(state, key).await?;
    let robot = live(&t)?.clone();
    let c = coordinator(&t.alias)?;
    let order = refresh(state, &t, false).await?.order;
    Ok((t, robot, c, order))
}

pub async fn chat(state: &AppState, key: &str) -> Result<ChatView> {
    let (t, robot, c, order) = chat_parts(state, key).await?;
    let (maker, taker) = robots_of(&order)?;
    let me = identity::nostr_key(&robot.token).map_err(rs)?;
    let wraps = chat::fetch(port()?, c.onion, &me).await.map_err(rs)?;
    let messages = chat::conversation_of(&me, &wraps, &chat::order_tag(&t.alias, t.order_id), &[&maker, &taker]);
    // Whether the other side is there is on the coordinator's own chat page;
    // the chat works without it.
    let b91 = identity::token_b91(&robot.token);
    let page = client()?.chat(&c.base(), t.order_id, &Auth { token_b91: &b91, keys: None }).await.unwrap_or_default();
    Ok(ChatView { messages, peer: t.peer.clone(), peer_here: page.peer_connected })
}

pub async fn chat_send(state: &AppState, key: &str, text: &str) -> Result<ChatView> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > chat::MAX_TEXT {
        return Err(Error::Invalid("Write a message (up to 2,000 letters)".into()));
    }
    let (t, robot, c, order) = chat_parts(state, key).await?;
    if !matches!(order.status, CHAT | FIAT_SENT | DISPUTE) {
        return Err(Error::Invalid("The chat is open while the trade is under way".into()));
    }
    let (maker, taker) = robots_of(&order)?;
    let me = identity::nostr_key(&robot.token).map_err(rs)?;
    let mine = me.public_hex();
    let peer = if maker == mine { taker } else { maker };
    let at = now();
    let message = chat::message(&me, &peer, &chat::relay_url(c.onion), &chat::order_tag(&t.alias, t.order_id), text, at);
    let wraps = [chat::wrap(&me, &peer, &message, at).map_err(rs)?, chat::wrap(&me, &mine, &message, at).map_err(rs)?];
    chat::publish(port()?, c.onion, &wraps).await.map_err(rs)?;
    // RoboSats' app also leaves a PGP copy with the coordinator, which is
    // what a dispute is judged from. Best effort: the message is already sent.
    let b91 = identity::token_b91(&robot.token);
    let auth = Auth { token_b91: &b91, keys: None };
    let client = client()?;
    if let Ok(page) = client.chat(&c.base(), t.order_id, &auth).await {
        if !page.peer_pubkey.is_empty() {
            let peer_key = identity::from_header(&page.peer_pubkey);
            match identity::encrypt_chat(text, &robot.public, &peer_key, &robot.private, &robot.token) {
                Ok(sealed) => {
                    if let Err(e) = client.chat_post(&c.base(), t.order_id, &auth, &sealed).await {
                        tracing::info!("robosats: the coordinator's copy of a chat message wasn't taken: {e}");
                    }
                }
                Err(e) => tracing::info!("robosats: couldn't seal the coordinator's copy of a chat message: {e}"),
            }
        }
    }
    chat(state, key).await
}

// ---------------------------------------------------------------- watch

/// What a change means to the person, if it is worth a notification.
fn notice(was: u64, w: &Watched, o: &Order) -> Option<(&'static str, String)> {
    let amount = o.amount.filter(|a| *a > 0.0).map(|a| format!("{a:.2} {}", federation::currency_code(o.currency).unwrap_or(""))).unwrap_or_default();
    match o.status {
        s if s == was => None,
        WAITING_BOTH | WAITING_ESCROW | WAITING_INVOICE if matches!(was, PUBLIC | PAUSED | TAKER_BONDING) && o.is_maker => Some((
            "Your offer was taken",
            if o.is_seller { format!("Someone wants {amount}. Open to hold the sats.") } else { format!("Someone is selling you {amount}. Open to say where your sats go.") },
        )),
        TAKER_BONDING if matches!(was, PUBLIC | PAUSED) && o.is_maker => Some(("Someone is taking your offer", "They are locking their bond. Open the wallet to be ready.".to_string())),
        CHAT if was < CHAT => Some(("Your RoboSats trade is under way", if w.selling { "Open the chat to say where the money goes.".to_string() } else { "Open the chat to see where to send the money.".to_string() })),
        FIAT_SENT if w.selling => Some(("The buyer says the money is sent", format!("Check your bank for {amount} before you confirm."))),
        PAYING | DONE if !w.selling && was < PAYING => Some(("The seller confirmed your payment", "Your sats are on their way to Spending.".to_string())),
        DONE if w.selling => Some(("RoboSats trade finished", "Your bond is back in Spending.".to_string())),
        PAYOUT_FAILED => Some(("Your sats couldn't be delivered", "Open the wallet to give RoboSats a new invoice.".to_string())),
        DISPUTE | DISPUTE_WAITING if was < DISPUTE => Some(("A RoboSats trade is in dispute", "Open the wallet to give your side.".to_string())),
        EXPIRED if was == PUBLIC || was == PAUSED => Some(("Your offer came down", "Nobody took it. Your bond is back in Spending.".to_string())),
        EXPIRED | CANCELLED | CANCELLED_TOGETHER => Some(("A RoboSats trade ended", "Open the wallet to see what happened.".to_string())),
        _ => None,
    }
}

/// Look at every open trade once. Returns how many are still open.
async fn watch_once(app: &AppHandle) -> usize {
    let list = heard(|h| h.watch.clone());
    if list.is_empty() {
        return 0;
    }
    let Ok(client) = client() else { return list.len() };
    for w in &list {
        let Some(c) = federation::by_alias(&w.alias) else { continue };
        let Ok(order) = client.order(&c.base(), w.order_id, &Auth { token_b91: &w.token_b91, keys: None }).await else { continue };
        heard(|h| h.orders.insert(w.key.clone(), (Instant::now(), order.clone())));
        if order.status == w.status {
            continue;
        }
        if let Some((title, body)) = notice(w.status, w, &order).filter(|_| w.alert) {
            tauri_plugin_alerts::post(&tauri_plugin_alerts::Notice { key: &format!("robosats-{}", w.key), title, body: &body, public_title: "RoboSats" });
        }
        heard(|h| {
            if let Some(mine) = h.watch.iter_mut().find(|x| x.key == w.key) {
                mine.status = order.status;
            }
            if over(order.status) {
                h.watch.retain(|x| x.key != w.key);
            }
        });
        // Kept on disk too, when the wallet is unlocked; if not, the next look from the screen does it.
        let state = app.state::<AppState>();
        let key = w.key.clone();
        let _ = change(&state, |k| {
            if let Some(mine) = k.trades.iter_mut().find(|x| x.key() == key) {
                absorb(mine, &order, now());
            }
        })
        .await;
        let _ = app.emit("robosats://changed", &w.key);
    }
    heard(|h| h.watch.len())
}

/// A trade is open and the person asked to be told about it: the phone's
/// background watch has to be running for that to reach them.
pub(crate) fn wants_watch() -> bool {
    heard(|h| h.watch.iter().any(|w| w.alert))
}

/// Keep an eye on open trades until there are none. One watch at a time.
/// Call with the app on screen: Android won't start the background watch
/// from behind.
fn start_watch(app: &AppHandle) {
    if wants_watch() {
        tauri_plugin_alerts::start_watch();
    }
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(WATCH_EVERY).await;
            if watch_once(&app).await == 0 {
                break;
            }
        }
        WATCHING.store(false, Ordering::SeqCst);
        release_if_idle();
        // Back to what the person's own alert settings say.
        let state = app.state::<AppState>();
        let unlocked = state.inner.lock().await.is_some();
        state.alerts.apply(state.alerts.settings(), unlocked);
    });
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub async fn robosats_state(state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    Ok(view_of(&kept(&state).await?))
}

/// After unlocking: if a trade or an offer is open, connect and watch it.
/// With none open this connects nothing.
#[tauri::command]
pub async fn robosats_resume(app: AppHandle, state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    let kept = kept(&state).await?;
    set_watch(&kept);
    if kept.trades.iter().any(|t| t.open()) {
        let _ = port();
        start_watch(&app);
    }
    Ok(view_of(&kept))
}

/// Buy or Sell was tapped: start Tor for RoboSats.
#[tauri::command]
pub async fn robosats_connect(state: State<'_, AppState>) -> Result<TorView> {
    unlocked(&state).await?;
    SHEET.store(true, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(|| {
        port()?;
        Ok(tor_view())
    })
    .await
    .map_err(|e| Error::Invalid(e.to_string()))?
}

#[tauri::command]
pub async fn robosats_tor(state: State<'_, AppState>) -> Result<TorView> {
    unlocked(&state).await?;
    tauri::async_runtime::spawn_blocking(tor_view).await.map_err(|e| Error::Invalid(e.to_string()))
}

/// The RoboSats screen closed. Tor stays up only if a trade is open.
#[tauri::command]
pub async fn robosats_leave(state: State<'_, AppState>) -> Result<()> {
    state.check_screen()?;
    SHEET.store(false, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(release_if_idle).await.map_err(|e| Error::Invalid(e.to_string()))
}

#[tauri::command]
pub async fn robosats_offers(state: State<'_, AppState>, currency: String, selling: bool) -> Result<OffersView> {
    offers(&state, &currency, selling).await
}

#[tauri::command]
pub async fn robosats_take(app: AppHandle, state: State<'_, AppState>, alias: String, order_id: u64, amount: Option<f64>, selling: bool, alert: bool) -> Result<TradeView> {
    take(&state, &app, &alias, order_id, amount, selling, alert).await
}

#[tauri::command]
pub async fn robosats_quote(state: State<'_, AppState>, form: OfferForm) -> Result<OfferQuote> {
    quote(&state, &form).await
}

#[tauri::command]
pub async fn robosats_make(app: AppHandle, state: State<'_, AppState>, form: OfferForm) -> Result<TradeView> {
    make(&state, &app, &form).await
}

#[tauri::command]
pub async fn robosats_trade(app: AppHandle, state: State<'_, AppState>, key: String) -> Result<TradeView> {
    unlocked(&state).await?;
    let t = find(&state, &key).await?;
    if t.open() {
        start_watch(&app);
    }
    refresh(&state, &t, false).await
}

#[tauri::command]
pub async fn robosats_act(state: State<'_, AppState>, key: String, action: String) -> Result<TradeView> {
    act(&state, &key, &action).await
}

#[tauri::command]
pub async fn robosats_statement(state: State<'_, AppState>, key: String, text: String) -> Result<TradeView> {
    statement(&state, &key, &text).await
}

#[tauri::command]
pub async fn robosats_payout(state: State<'_, AppState>, key: String, bigger: bool) -> Result<TradeView> {
    payout(&state, &key, bigger).await
}

#[tauri::command]
pub async fn robosats_handed(state: State<'_, AppState>, key: String, escrow: bool) -> Result<()> {
    handed(&state, &key, escrow).await
}

#[tauri::command]
pub async fn robosats_holds(state: State<'_, AppState>) -> Result<Vec<Hold>> {
    unlocked(&state).await?;
    Ok(holds_of(&kept(&state).await?, now()))
}

#[tauri::command]
pub async fn robosats_chat(state: State<'_, AppState>, key: String) -> Result<ChatView> {
    chat(&state, &key).await
}

#[tauri::command]
pub async fn robosats_chat_send(state: State<'_, AppState>, key: String, text: String) -> Result<ChatView> {
    chat_send(&state, &key, &text).await
}

#[tauri::command]
pub async fn robosats_alert(state: State<'_, AppState>, key: String, on: bool) -> Result<()> {
    unlocked(&state).await?;
    change(&state, |k| {
        if let Some(t) = k.trades.iter_mut().find(|x| x.key() == key) {
            t.alert = on;
        }
    })
    .await
    .map(|_| ())
}

/// The robot's code, to finish a trade in RoboSats' own app if this phone
/// can't. Whoever has it controls the trade, so it is only shown on a tap.
#[tauri::command]
pub async fn robosats_robot_code(state: State<'_, AppState>, key: String) -> Result<String> {
    unlocked(&state).await?;
    let t = find(&state, &key).await?;
    if let Some(r) = &t.robot {
        return Ok(r.token.clone());
    }
    // Retired: made again from its number (for a late claim in RoboSats' app).
    Ok(identity::token(&root(&state).await?, t.n).to_string())
}

/// Take a finished trade off the list.
#[tauri::command]
pub async fn robosats_forget(state: State<'_, AppState>, key: String) -> Result<View> {
    unlocked(&state).await?;
    let (kept, _) = change(&state, |k| k.trades.retain(|t| t.open() || t.key() != key)).await?;
    Ok(view_of(&kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coordinators_cancelled_refusal_ends_the_trade() {
        use sessions_robosats::Error as E;
        let refused = |code, message: &str| E::Refused { code, message: message.into() };
        // An offer taken down: RoboSats answers 1043 in place of the order.
        let t = trade();
        assert_eq!(called_off(&refused(1043, "This order has been cancelled"), &t), Some(CANCELLED));
        // A coordinator that sends the words without the number.
        assert_eq!(called_off(&refused(0, "This order has been cancelled"), &t), Some(CANCELLED));
        // From the chat on, a cancel is one both sides agreed to.
        let chatting = Trade { status: CHAT, ..trade() };
        assert_eq!(called_off(&refused(1043, "This order has been cancelled"), &chatting), Some(CANCELLED_TOGETHER));
        // Nothing else ends a trade: not found, not yours, a bad signature, no answer.
        for e in [refused(1042, "Order not found"), refused(1044, "You are not a participant"), refused(1048, "The PGP signed cleartext message is not valid."), refused(0, "Something else"), E::Unreachable("no answer in time".into())] {
            assert_eq!(called_off(&e, &t), None, "{e}");
        }
    }

    /// The phone file of 0.1.117 after an offer was taken down: still "public",
    /// still open, robot kept. One look at the coordinator must clear it.
    #[test]
    fn a_trade_stuck_as_open_is_cleared_by_the_refusal() {
        let mut stuck = trade();
        stuck.bond_sats = 4269;
        stuck.bond_at = Some(1000);
        assert!(stuck.open() && stuck.robot.is_some());
        let status = called_off(&sessions_robosats::Error::Refused { code: 1043, message: "This order has been cancelled".into() }, &stuck).unwrap();
        let order = Order { status, ..remembered(&stuck) };
        absorb(&mut stuck, &order, 2000);
        assert_eq!((stuck.status, stuck.ended, stuck.open()), (CANCELLED, Some(2000), false));
        // Retired, its number kept so the code can be made again; the bond's
        // amount kept so Spending's history still reads "Returned".
        assert!(stuck.robot.is_none());
        assert_eq!((stuck.n, stuck.bond_sats), (3, 4269));
        // And the screen is shown a cancelled order that is this phone's own offer.
        assert!(order.is_maker && order.is_participant && order.status == CANCELLED);
    }

    fn trade() -> Trade {
        Trade { alias: "temple".into(), order_id: 41, n: 3, robot: Some(Robot { token: "t".into(), public: "p".into(), private: "s".into() }), maker: true, selling: true, currency: 6, started: 1000, status: PUBLIC, ..Trade::default() }
    }

    #[test]
    fn a_settled_trade_ends_and_its_robot_is_dropped_but_its_number_stays() {
        let mut t = trade();
        absorb(&mut t, &Order { id: 41, status: CHAT, is_maker: true, is_seller: true, amount: Some(200.0), trade_satoshis: 142_300, taker_nick: "QuietHeron482".into(), bond_satoshis: 4269, escrow_satoshis: 142_570, ..Order::default() }, 2000);
        assert!(t.open() && t.robot.is_some());
        assert_eq!((t.amount, t.sats, t.peer.as_str(), t.bond_sats, t.escrow_sats), (Some(200.0), 142_300, "QuietHeron482", 4269, 142_570));
        absorb(&mut t, &Order { id: 41, status: DONE, is_maker: true, is_seller: true, ..Order::default() }, 3000);
        assert_eq!((t.open(), t.ended, t.robot.is_none(), t.n), (false, Some(3000), true, 3));
        // What it was is still known for the history.
        assert_eq!((t.amount, t.sats), (Some(200.0), 142_300));
    }

    #[test]
    fn a_lost_or_won_dispute_ends_the_trade_but_keeps_the_robot_to_claim_with() {
        for status in [MAKER_LOST, TAKER_LOST] {
            let mut t = trade();
            absorb(&mut t, &Order { id: 41, status, ..Order::default() }, 5000);
            assert_eq!((t.open(), t.robot.is_some()), (false, true));
        }
        // A failed payout is not the end: the buyer gives a new invoice.
        let mut t = trade();
        absorb(&mut t, &Order { id: 41, status: PAYOUT_FAILED, ..Order::default() }, 5000);
        assert!(t.open() && t.robot.is_some());
    }

    #[test]
    fn a_take_that_someone_else_won_is_over_and_a_real_trade_never_is() {
        let mut t = Trade { maker: false, ..trade() };
        // Still the taker while locking the bond: the offer stays public for everyone.
        absorb(&mut t, &Order { id: 41, status: PUBLIC, is_taker: true, is_participant: true, ..Order::default() }, 10);
        assert!(t.open());
        // The coordinator no longer counts this wallet in.
        absorb(&mut t, &Order { id: 41, status: WAITING_BOTH, ..Order::default() }, 20);
        assert_eq!((t.open(), t.ended, t.robot.is_some()), (false, Some(20), true));
        // The maker of an offer is never passed over, and an answer about another trade changes nothing.
        let mut mine = trade();
        absorb(&mut mine, &Order { id: 41, status: PUBLIC, is_maker: true, is_participant: true, ..Order::default() }, 10);
        assert!(mine.open());
        let mut other = Trade { maker: false, ..trade() };
        absorb(&mut other, &Order { id: 0, status: PUBLIC, ..Order::default() }, 10);
        assert!(other.open());
    }

    /// 0.1.117, from Ben's first real sale: the bond read "0 sats" on every
    /// step after it was paid, because a coordinator names the amount only
    /// while the invoice is on offer.
    #[test]
    fn the_screen_is_given_the_amounts_this_phone_kept() {
        let mut t = trade();
        absorb(&mut t, &Order { id: 41, status: WAITING_BOTH, is_maker: true, is_seller: true, bond_satoshis: 4269, escrow_satoshis: 142_570, ..Order::default() }, 2000);
        // Later answers carry neither amount.
        let later = Order { id: 41, status: CHAT, is_maker: true, is_seller: true, ..Order::default() };
        absorb(&mut t, &later, 2100);
        let v = trade_view(&t, later.clone());
        assert_eq!((v.order.bond_satoshis, v.order.escrow_satoshis), (4269, 142_570));
        // What the coordinator does say wins.
        let v = trade_view(&t, Order { bond_satoshis: 5000, ..later });
        assert_eq!(v.order.bond_satoshis, 5000);
        // Nothing heard about this trade yet in this run: no "checked" time.
        assert_eq!((v.checked_at, v.quick), (None, false));
    }

    #[test]
    fn a_trade_just_acted_on_is_looked_at_more_often_for_a_while() {
        let key = "test-quick/1";
        assert!(!quick(key));
        hurry(key);
        assert!(quick(key));
        assert!(!quick("test-quick/2"));
        assert!(QUICK_EVERY < TRADE_EVERY && QUICK_EVERY >= Duration::from_secs(2));
    }

    /// An action nobody answered is never sent again by the wallet: it looks
    /// at the trade and says whether it happened.
    #[test]
    fn an_unanswered_action_is_judged_by_what_the_trade_then_shows() {
        let at = |status| Order { status, ..Order::default() };
        // Selling, "I got it" at FIAT_SENT: went through only if the trade moved on.
        assert!(acted("confirm", FIAT_SENT, &at(PAYING)));
        assert!(acted("confirm", FIAT_SENT, &at(DONE)));
        assert!(!acted("confirm", FIAT_SENT, &at(FIAT_SENT)));
        // Buying, "I've sent it" at CHAT.
        assert!(acted("confirm", CHAT, &at(FIAT_SENT)));
        assert!(!acted("confirm", CHAT, &at(CHAT)));
        assert!(acted("undo_confirm", FIAT_SENT, &at(CHAT)));
        assert!(!acted("undo_confirm", FIAT_SENT, &at(FIAT_SENT)));
        assert!(acted("dispute", FIAT_SENT, &at(DISPUTE)));
        assert!(!acted("dispute", FIAT_SENT, &at(FIAT_SENT)));
        assert!(acted("cancel", CHAT, &Order { status: CHAT, pending_cancel: true, ..Order::default() }));
        assert!(acted("cancel", PUBLIC, &at(CANCELLED)));
        assert!(!acted("cancel", CHAT, &at(CHAT)));
        assert!(acted("pause", PUBLIC, &at(PAUSED)));
        assert!(!acted("rate", DONE, &at(DONE)));
        // And the words a person sees never carry the library's or the wallet's general prefix.
        for e in [sessions_robosats::Error::Unreachable("error sending request".into()), sessions_robosats::Error::Tor("no port".into())] {
            assert!(unheard(&e));
            let said = rs(e).to_string();
            assert!(!said.contains("network mismatch") && !said.contains("error sending request"), "{said}");
        }
        assert!(!unheard(&sessions_robosats::Error::Refused { code: 1029, message: "no".into() }));
    }

    #[test]
    fn a_finished_trade_is_shown_from_what_this_phone_remembers() {
        let mut t = trade();
        t.peer = "QuietHeron482".into();
        t.amount = Some(200.0);
        t.sats = 142_300;
        t.bond_sats = 4269;
        t.status = DONE;
        let o = remembered(&t);
        assert_eq!((o.status, o.amount, o.trade_satoshis, o.bond_satoshis, o.taker_nick.as_str(), o.is_seller, o.is_maker), (DONE, Some(200.0), 142_300, 4269, "QuietHeron482", true, true));
    }

    #[test]
    fn held_payments_are_known_by_amount_and_time() {
        let mut t = trade();
        t.bond_sats = 4269;
        t.escrow_sats = 142_570;
        t.bond_at = Some(1500);
        let kept = Kept { trades: vec![t.clone()], ..Kept::default() };
        // The escrow was never handed over: only the bond is a hold.
        assert_eq!(holds_of(&kept, 9000), vec![Hold { sats: 4269, from: 1380, until: 9000 + 3600, kind: "bond".into(), open: true }]);
        t.escrow_at = Some(2500);
        t.ended = Some(4000);
        let holds = holds_of(&Kept { trades: vec![t], ..Kept::default() }, 9000);
        assert_eq!(holds.len(), 2);
        assert!(holds.iter().all(|h| h.until == 7600 && !h.open));
    }

    #[test]
    fn an_offer_is_checked_before_any_coordinator_hears_of_it() {
        let form = OfferForm { selling: true, currency: "cad".into(), low: 100.0, high: 400.0, method: "Interac e-Transfer".into(), premium: 2.0, hours: 12, alert: true };
        let (currency, new) = checked(&form).unwrap();
        assert_eq!((currency, new.kind, new.amount, new.range, new.public_duration, new.bond_size), (6, 1, None, Some((100.0, 400.0)), 43_200, 3.0));
        let one = checked(&OfferForm { low: 250.0, high: 250.0, selling: false, ..form.clone() }).unwrap().1;
        assert_eq!((one.kind, one.amount, one.range), (0, Some(250.0), None));
        for bad in [
            OfferForm { currency: "XYZ".into(), ..form.clone() },
            OfferForm { low: 0.0, ..form.clone() },
            OfferForm { low: 500.0, ..form.clone() },
            OfferForm { method: " ".into(), ..form.clone() },
            OfferForm { hours: 0, ..form.clone() },
            OfferForm { hours: 25, ..form.clone() },
            OfferForm { premium: 40.0, ..form.clone() },
        ] {
            assert!(checked(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_phone_speaks_up_when_an_offer_is_taken_and_stays_quiet_otherwise() {
        let w = Watched { key: "temple/41".into(), alias: "temple".into(), order_id: 41, token_b91: "x".into(), status: PUBLIC, alert: true, selling: true };
        let taken = Order { status: WAITING_BOTH, is_maker: true, is_seller: true, amount: Some(200.0), currency: 6, ..Order::default() };
        let (title, body) = notice(PUBLIC, &w, &taken).unwrap();
        assert_eq!(title, "Your offer was taken");
        assert_eq!(body, "Someone wants 200.00 CAD. Open to hold the sats.");
        // No change, no notification.
        assert_eq!(notice(PUBLIC, &w, &Order { status: PUBLIC, ..Order::default() }), None);
        // Nobody took it.
        assert_eq!(notice(PUBLIC, &w, &Order { status: EXPIRED, ..Order::default() }).unwrap().0, "Your offer came down");
        // Selling: the buyer says they paid.
        assert_eq!(notice(CHAT, &w, &Order { status: FIAT_SENT, amount: Some(200.0), currency: 6, ..Order::default() }).unwrap().0, "The buyer says the money is sent");
        // Buying: that one is the buyer's own tap, so nothing.
        let buying = Watched { selling: false, ..w.clone() };
        assert_eq!(notice(CHAT, &buying, &Order { status: FIAT_SENT, ..Order::default() }), None);
        assert_eq!(notice(FIAT_SENT, &buying, &Order { status: DONE, ..Order::default() }).unwrap().0, "The seller confirmed your payment");
    }

    #[test]
    fn only_open_trades_with_a_robot_are_watched_and_never_by_their_token() {
        let mut done = trade();
        done.order_id = 40;
        done.ended = Some(5);
        done.robot = None;
        let kept = Kept { trades: vec![trade(), done], ..Kept::default() };
        set_watch(&kept);
        let list = heard(|h| h.watch.clone());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, "temple/41");
        assert_eq!(list[0].token_b91, identity::token_b91("t"));
        assert_ne!(list[0].token_b91, "t");
        heard(|h| h.watch.clear());
    }
}
