//! Hodl Hodl on the Buy/Sell screen: buying bitcoin from another person,
//! with the coins held in a 2-of-3 escrow until the money has arrived (the
//! client and the escrow check are in `sessions_spend::hodlhodl`).
//!
//! What this version does: connect with the user's own API key, browse
//! offers, start a trade as the **buyer**, follow it, say "I've paid", and
//! cancel. Selling, disputes, feedback and writing in the chat are done on
//! Hodl Hodl's own site: its API has no way to do the last three, and
//! selling needs a signing key it doesn't say how to set up.
//!
//! Rules kept here:
//! * **Nothing connects without a backup.** A passkey or a confirmed
//!   recovery phrase, and the user saying they understand that the coins of
//!   a trade come to this wallet.
//! * **The escrow is checked before it is confirmed**, and again before
//!   "I've paid": a plain 2-of-3 whose address matches its script.
//! * **Where the coins go is checked.** With a signature key every trade
//!   gets an unused address of the chosen account, and the trade is refused
//!   as paid if Hodl Hodl shows any other address.
//! * **Easy on Hodl Hodl.** Offers are kept for a minute, a trade is asked
//!   for at most every few seconds however often the screen asks, and
//!   nothing is asked in the background.
//!
//! What's kept, and where:
//! * `hodlhodl.bin`: the API key, the signature key (optional), the login,
//!   the account to receive into, and for each trade started here its id and
//!   the address given. Sealed with the key that seals the rest of what
//!   stays on this device. Not in the backup, not synced.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sessions_core::{AccountId, Error, Method, RailKind, Result};
use sessions_spend::hodlhodl::{self, Contract, HodlError, Message, MyInstruction, NewContract, Offer, PayoutKind, Release, Search};
use sessions_spend::hodlsign;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

/// Binds `hodlhodl.bin` to its purpose.
const LOCAL_LABEL: &[u8] = b"hodlhodl-local";
/// The label an address gets when it is given to a trade.
const ADDRESS_LABEL: &str = "Hodl Hodl trade";
/// Offers are kept this long before Hodl Hodl is asked again.
const OFFERS_FOR: Duration = Duration::from_secs(60);
/// A trade is asked for at most this often.
const TRADE_EVERY: Duration = Duration::from_secs(8);
/// The list of trades, and a chat, at most this often.
const LIST_EVERY: Duration = Duration::from_secs(20);
/// Trades remembered on this device.
const MAX_TRADES: usize = 100;

/// One change to `hodlhodl.bin` at a time.
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What was last heard, so a busy screen doesn't mean a busy Hodl Hodl.
/// Nothing secret: offers are public, and the rest is cleared on disconnect.
#[derive(Default)]
struct Heard {
    offers: HashMap<String, (Instant, Vec<Offer>)>,
    trades: HashMap<String, (Instant, Contract)>,
    list: Option<(Instant, Vec<Contract>)>,
    chats: HashMap<String, (Instant, Vec<Message>)>,
    /// The account's escrow key was asked for and there was none: don't ask again until reconnecting.
    no_xpub: bool,
}

static HEARD: std::sync::LazyLock<std::sync::Mutex<Heard>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(Heard::default()));

fn heard<T>(f: impl FnOnce(&mut Heard) -> T) -> T {
    let mut guard = HEARD.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

impl Paths {
    /// This device's Hodl Hodl keys and trades (sealed; local).
    fn hodlhodl(&self) -> std::path::PathBuf {
        self.root.join("hodlhodl.bin")
    }
}

/// A trade started here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Started {
    id: String,
    /// The address this wallet gave for the coins, when it gave one.
    address: Option<String>,
    account: Option<String>,
    at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    api_key: String,
    signature_key: Option<String>,
    login: Option<String>,
    /// The last nonce a signed request used: the next must be later.
    last_nonce: u64,
    /// The account bought coins go to.
    account: Option<String>,
    /// The currency last looked at.
    currency: Option<String>,
    /// Newest first.
    trades: Vec<Started>,
    /// The account's escrow key (public half), as Hodl Hodl gives it: each
    /// trade's escrow must hold a child of it for the coins to be the user's
    /// to move. Needed for selling.
    xpub: Option<String>,
    /// That xpub has been seen to be the one the user's payment password
    /// opens (at a release). From then on another one is refused.
    xpub_proved: bool,
}

fn load(state: &AppState, key: &sessions_spend::cards::CardKey) -> Kept {
    std::fs::read(state.paths.hodlhodl())
        .ok()
        .and_then(|sealed| key.open(LOCAL_LABEL, &sealed).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, key: &sessions_spend::cards::CardKey, kept: &Kept) -> Result<()> {
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(kept).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.hodlhodl(), &key.seal(LOCAL_LABEL, &plain)?)
}

/// `hodlhodl_state`: what the tile, the sheets and Settings draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub connected: bool,
    pub login: Option<String>,
    /// A fresh address can be sent with each trade.
    pub has_signature_key: bool,
    pub account: Option<String>,
    pub currency: Option<String>,
    /// A passkey or a confirmed recovery phrase restores this wallet.
    pub backup_ok: bool,
    /// Where the keys are made, and Hodl Hodl's own site.
    pub keys_page: &'static str,
    pub site: &'static str,
}

fn view_of(state: &AppState, kept: &Kept) -> View {
    let backup = state.backup.status();
    View {
        connected: !kept.api_key.is_empty(),
        login: kept.login.clone(),
        has_signature_key: kept.signature_key.is_some(),
        account: kept.account.clone(),
        currency: kept.currency.clone(),
        backup_ok: backup.passkey || backup.phrase,
        keys_page: hodlhodl::KEYS_PAGE,
        site: hodlhodl::SITE,
    }
}

/// A trade, with what this wallet checked about it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TradeView {
    #[serde(flatten)]
    pub contract: Contract,
    /// `true`: the escrow is a 2-of-3 and its address is its script's.
    /// `false`: it isn't (see `escrow_note`). `None`: no escrow yet.
    pub escrow_ok: Option<bool>,
    pub escrow_note: Option<String>,
    /// `true`: the coins go to the address this wallet gave. `false`: Hodl
    /// Hodl shows another. `None`: this wallet gave none for this trade.
    pub address_ours: Option<bool>,
    /// The account that address belongs to.
    pub account: Option<String>,
    /// `true`: one of the escrow's three keys is this account's own for this
    /// trade. `false`: none is. `None`: can't tell yet (no escrow, or the
    /// account's key isn't known here). A seller only locks coins on `true`.
    pub key_ours: Option<bool>,
}

fn same_address(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    // Bech32 reads the same in either case; the older kinds don't.
    a == b || (a.to_ascii_lowercase().starts_with("bc1") && a.eq_ignore_ascii_case(b))
}

fn trade_view(kept: &Kept, contract: Contract) -> TradeView {
    let (escrow_ok, escrow_note) = match (&contract.escrow.address, &contract.escrow.witness_script) {
        (Some(address), Some(script)) => match hodlhodl::check_escrow(address, script, bitcoin::Network::Bitcoin) {
            Ok(_) => (Some(true), None),
            Err(e) => (Some(false), Some(e.to_string())),
        },
        _ => (None, None),
    };
    let key_ours = match (&contract.escrow.address, &contract.escrow.witness_script, contract.escrow.index, &kept.xpub) {
        (Some(address), Some(script), Some(index), Some(xpub)) if escrow_ok == Some(true) => Some(hodlsign::check_own_escrow(address, script, xpub, index, bitcoin::Network::Bitcoin).is_ok()),
        _ => None,
    };
    let started = kept.trades.iter().find(|t| t.id == contract.id);
    let address_ours = started.and_then(|t| t.address.as_deref()).map(|ours| contract.release_address.as_deref().is_some_and(|theirs| same_address(ours, theirs)));
    TradeView {
        escrow_ok,
        escrow_note,
        address_ours,
        account: started.and_then(|t| t.account.clone()),
        key_ours,
        contract,
    }
}

/// The wallet must be open: this isn't reachable from the lock screen.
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

/// Change what's kept, under the gate.
async fn change<T>(state: &AppState, f: impl FnOnce(&mut Kept) -> T) -> Result<(Kept, T)> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    let mut kept = load(state, &key);
    let out = f(&mut kept);
    save(state, &key, &kept)?;
    Ok((kept, out))
}

fn connected(kept: &Kept) -> Result<&str> {
    if kept.api_key.is_empty() {
        return Err(HodlError::NoKey.into());
    }
    Ok(&kept.api_key)
}

pub async fn view(state: &AppState) -> Result<View> {
    Ok(view_of(state, &kept(state).await?))
}

/// What the connect form sends.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Connect {
    pub api_key: String,
    pub signature_key: String,
    /// "If I lose my backup, I lose the coins of a trade."
    pub understood: bool,
}

/// Connect: check the keys' shape, ask Hodl Hodl whose key it is, keep them.
pub async fn connect(state: &AppState, base: &str, form: &Connect) -> Result<View> {
    let backup = state.backup.status();
    if !(backup.passkey || backup.phrase) {
        return Err(Error::Invalid("Back up this wallet first (Settings, then Backup & devices). Coins you buy arrive here, so the wallet must be recoverable".into()));
    }
    if !form.understood {
        return Err(Error::Invalid("Tick the box first: coins you buy arrive in this wallet, and only your backup can restore it".into()));
    }
    let api_key = form.api_key.trim().to_string();
    let signature_key = Some(form.signature_key.trim().to_string()).filter(|k| !k.is_empty());
    if !hodlhodl::key_ok(&api_key) {
        return Err(Error::Invalid("That doesn't look like a Hodl Hodl API key. Copy it from the API access tab of your Hodl Hodl account".into()));
    }
    if signature_key.as_deref().is_some_and(|k| !hodlhodl::key_ok(k) || k == api_key) {
        return Err(Error::Invalid("That doesn't look like a Hodl Hodl signature key. It is a second key on the same page, not the API key again".into()));
    }
    let http = hodlhodl::client()?;
    let me = hodlhodl::me(&http, base, &api_key).await?;
    let (kept, _) = change(state, |k| {
        // Another account's trades are not this one's.
        if k.login.as_deref() != Some(me.login.as_str()) {
            k.trades.clear();
        }
        if k.login.as_deref() != Some(me.login.as_str()) || k.xpub != me.xpub {
            k.xpub_proved = false;
        }
        k.api_key = api_key;
        k.signature_key = signature_key;
        k.login = Some(me.login);
        k.xpub = me.xpub;
    })
    .await?;
    heard(|h| {
        h.trades.clear();
        h.list = None;
        h.chats.clear();
        h.no_xpub = false;
    });
    Ok(view_of(state, &kept))
}

/// Forget Hodl Hodl on this device. The account itself isn't touched.
pub async fn disconnect(state: &AppState) -> Result<View> {
    let _key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    match std::fs::remove_file(state.paths.hodlhodl()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::Storage(e.to_string())),
    }
    heard(|h| *h = Heard::default());
    Ok(view_of(state, &Kept::default()))
}

/// An on-chain account of this wallet's that coins can be sent to.
async fn receiving_account(state: &AppState, id: &str) -> Result<AccountId> {
    let wallet = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.wallet.clone();
    let found = wallet.accounts().await?.into_iter().find(|a| a.id.0 == id && a.rail == RailKind::Onchain && a.receives.contains(&Method::BitcoinAddress));
    found.map(|a| a.id).ok_or_else(|| Error::Invalid("Pick an on-chain account to receive into".into()))
}

/// Which account bought coins go to, and the currency last looked at.
pub async fn set_prefs(state: &AppState, account: Option<String>, currency: Option<String>) -> Result<View> {
    let account = match account.filter(|a| !a.is_empty()) {
        Some(id) => Some(receiving_account(state, &id).await?.0),
        None => None,
    };
    if currency.as_deref().is_some_and(|c| !hodlhodl::currency_ok(c)) {
        return Err(Error::Invalid("Pick a currency".into()));
    }
    let (kept, _) = change(state, |k| {
        if account.is_some() {
            k.account = account;
        }
        if currency.is_some() {
            k.currency = currency;
        }
    })
    .await?;
    Ok(view_of(state, &kept))
}

/// How the last list of offers was asked for and how many came back, for the support details.
static LAST_OFFERS: std::sync::Mutex<Option<(bool, usize)>> = std::sync::Mutex::new(None);

/// Offers to sell bitcoin for a currency. Needs no key; once connected the
/// key is sent, so the list is the one Hodl Hodl gives that user. Kept a minute.
pub async fn offers(base: &str, key: Option<&str>, search: &Search) -> Result<Vec<Offer>> {
    let key = key.filter(|k| !k.is_empty());
    let cents = search.amount.filter(|a| a.is_finite() && *a > 0.0).map(|a| (a * 100.0).round() as u64);
    let slot = format!("{}:{}:{}:{}", if key.is_some() { "key" } else { "" }, search.side(), search.currency, cents.map_or(String::new(), |c| c.to_string()));
    if let Some(list) = heard(|h| h.offers.get(&slot).filter(|(at, _)| at.elapsed() < OFFERS_FOR).map(|(_, list)| list.clone())) {
        return Ok(list);
    }
    let http = hodlhodl::client()?;
    let (list, with_key) = match hodlhodl::offers(&http, base, key, search).await {
        Ok(list) => (list, key.is_some()),
        // A key Hodl Hodl no longer takes mustn't hide the public list.
        Err(HodlError::BadKey) if key.is_some() => (hodlhodl::offers(&http, base, None, search).await?, false),
        Err(e) => return Err(e.into()),
    };
    *LAST_OFFERS.lock().unwrap_or_else(|e| e.into_inner()) = Some((with_key, list.len()));
    heard(|h| {
        h.offers.retain(|_, (at, _)| at.elapsed() < OFFERS_FOR);
        h.offers.insert(slot, (Instant::now(), list.clone()));
    });
    Ok(list)
}

/// A plain address out of what an account hands back (which can be a
/// `bitcoin:` request when the account offers payjoin).
fn plain_address(request: &str) -> Option<String> {
    let request = request.trim();
    let rest = match request.get(..8) {
        Some(head) if head.eq_ignore_ascii_case("bitcoin:") => &request[8..],
        _ => request,
    };
    let address = rest.split('?').next().unwrap_or("").trim();
    let parsed: bitcoin::Address<bitcoin::address::NetworkUnchecked> = address.parse().ok()?;
    parsed.require_network(bitcoin::Network::Bitcoin).ok().map(|a| a.to_string())
}

/// Start a trade: buy `value_cents` of the offer's currency, paid the way
/// `instruction_id` says.
pub async fn start(state: &AppState, base: &str, offer_id: &str, instruction_id: &str, value_cents: u64) -> Result<TradeView> {
    let before = kept(state).await?;
    let api_key = connected(&before)?.to_string();
    let http = hodlhodl::client()?;
    // The offer as it is now: its version has to match.
    let offer = hodlhodl::one_offer(&http, base, Some(&api_key), offer_id).await?;
    let instruction = offer.instructions.iter().find(|i| i.id == instruction_id).ok_or_else(|| Error::Invalid("The seller no longer takes that kind of payment. Pick another".into()))?;
    let value = value_cents as f64 / 100.0;
    if value_cents == 0 || value < offer.min || (offer.max > 0.0 && value > offer.max) {
        return Err(Error::Invalid(format!("This offer is for {:.2} to {:.2} {}", offer.min, offer.max, offer.currency)));
    }

    // With a signature key: an unused address of the chosen account.
    let (release, address, account) = match (&before.signature_key, &before.account) {
        (Some(signature_key), Some(account)) => {
            let into = receiving_account(state, account).await?;
            let wallet = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.wallet.clone();
            let target = wallet.receive(&into, Method::BitcoinAddress, None, Some(ADDRESS_LABEL.to_string())).await?;
            state.backup.touch();
            let address = plain_address(&target.request).ok_or_else(|| Error::Invalid("That account didn't give an address".into()))?;
            // Later than any nonce used before, and written down before it is used.
            let now = crate::backup::now_secs();
            let (_, nonce) = change(state, |k| {
                k.last_nonce = now.max(k.last_nonce + 1);
                k.last_nonce
            })
            .await?;
            let release = Release {
                address: address.clone(),
                signature_key: signature_key.clone(),
                nonce: nonce.to_string(),
            };
            (Some(release), Some(address), Some(into.0))
        }
        (Some(_), None) => return Err(Error::Invalid("Pick the account to receive into first".into())),
        (None, _) => (None, None, None),
    };

    let request_key: String = {
        use rand::RngCore;
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    };
    let new = NewContract {
        offer_id: offer.id.clone(),
        offer_version: offer.version.clone(),
        instruction_id: instruction.id.clone(),
        instruction_version: instruction.version.clone(),
        value_cents,
        request_key,
        release,
    };
    let contract = match hodlhodl::create(&http, base, &api_key, &new).await {
        Ok(c) => c,
        // The request may have arrived all the same.
        Err(HodlError::Offline(why)) => {
            heard(|h| h.list = None);
            return Err(Error::Invalid(format!("Couldn't tell whether the trade started ({why}). Look under Trades before trying again")));
        }
        Err(e) => return Err(e.into()),
    };
    let id = contract.id.clone();
    let (after, _) = change(state, |k| {
        k.trades.retain(|t| t.id != id);
        k.trades.insert(
            0,
            Started {
                id: id.clone(),
                address,
                account,
                at: crate::backup::now_secs(),
            },
        );
        k.trades.truncate(MAX_TRADES);
        k.currency = Some(offer.currency.clone());
    })
    .await?;
    heard(|h| {
        h.list = None;
        h.trades.insert(id, (Instant::now(), contract.clone()));
    });
    Ok(trade_view(&after, contract))
}

/// A trade as it stands. When its escrow has appeared and passes this
/// wallet's check, Hodl Hodl is told so (once): that is what lets the
/// seller deposit.
pub async fn trade(state: &AppState, base: &str, id: &str) -> Result<TradeView> {
    let mut kept = kept(state).await?;
    let api_key = connected(&kept)?.to_string();
    let api_key = api_key.as_str();
    if let Some(contract) = heard(|h| h.trades.get(id).filter(|(at, _)| at.elapsed() < TRADE_EVERY).map(|(_, c)| c.clone())) {
        return Ok(trade_view(&kept, contract));
    }
    let http = hodlhodl::client()?;
    let mut contract = hodlhodl::get(&http, base, api_key, id).await?;
    // Only a seller's trade needs the account's escrow key looked up.
    if contract.role == "seller" && kept.xpub.is_none() {
        kept = with_xpub(state, base).await?;
    }
    let checked = trade_view(&kept, contract.clone());
    // A buyer confirms an escrow that checks out and pays to the address this
    // wallet gave; a seller, one that checks out and holds their own key.
    let to_confirm = contract.status == "pending"
        && !contract.escrow.you_confirmed
        && checked.escrow_ok == Some(true)
        && match contract.role.as_str() {
            "buyer" => checked.address_ours != Some(false),
            "seller" => checked.key_ours == Some(true),
            _ => false,
        };
    if to_confirm {
        contract = hodlhodl::confirm(&http, base, api_key, id).await?;
    }
    heard(|h| {
        h.trades.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        h.trades.insert(id.to_string(), (Instant::now(), contract.clone()));
    });
    Ok(trade_view(&kept, contract))
}

/// This account's trades, as Hodl Hodl lists them.
pub async fn trades(state: &AppState, base: &str) -> Result<Vec<TradeView>> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    if let Some(list) = heard(|h| h.list.as_ref().filter(|(at, _)| at.elapsed() < LIST_EVERY).map(|(_, l)| l.clone())) {
        return Ok(list.into_iter().map(|c| trade_view(&kept, c)).collect());
    }
    let (list, skipped) = hodlhodl::mine(&hodlhodl::client()?, base, api_key).await?;
    if skipped > 0 {
        tracing::warn!("hodl hodl: {skipped} trades in the list didn't read");
    }
    heard(|h| h.list = Some((Instant::now(), list.clone())));
    Ok(list.into_iter().map(|c| trade_view(&kept, c)).collect())
}

// ── selling ─────────────────────────────────────────────────────────────────

/// What's kept, with the account's escrow key looked up if it isn't known
/// yet (an install connected before 0.1.91 never asked for it). One request,
/// once.
async fn with_xpub(state: &AppState, base: &str) -> Result<Kept> {
    let before = kept(state).await?;
    if before.xpub.is_some() || before.api_key.is_empty() || heard(|h| h.no_xpub) {
        return Ok(before);
    }
    let Ok(me) = hodlhodl::me(&hodlhodl::client()?, base, &before.api_key).await else {
        return Ok(before);
    };
    if me.xpub.is_none() {
        heard(|h| h.no_xpub = true);
        return Ok(before);
    }
    let (after, _) = change(state, |k| k.xpub = me.xpub).await?;
    Ok(after)
}

/// The user's own saved payment details on Hodl Hodl: what a buyer is shown
/// to pay them by. Asked for when a buyer's offer is opened.
pub async fn my_instructions(state: &AppState, base: &str) -> Result<Vec<MyInstruction>> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    Ok(hodlhodl::my_instructions(&hodlhodl::client()?, base, api_key).await?)
}

/// Start a trade as the seller: sell `value_cents` of the offer's currency
/// to the buyer who made `offer_id`, to be paid by the user's own saved
/// payment details `instruction_id`.
pub async fn sell_start(state: &AppState, base: &str, offer_id: &str, instruction_id: &str, value_cents: u64) -> Result<TradeView> {
    let before = with_xpub(state, base).await?;
    let api_key = connected(&before)?.to_string();
    if before.xpub.is_none() {
        return Err(Error::Invalid("Your Hodl Hodl account has no payment password yet. Create one on Hodl Hodl (Profile, then Trading Settings) before selling".into()));
    }
    let http = hodlhodl::client()?;
    let offer = hodlhodl::one_offer(&http, base, Some(&api_key), offer_id).await?;
    if offer.side != "buy" {
        return Err(Error::Invalid("That offer is someone selling bitcoin. Open it from Buy".into()));
    }
    let value = value_cents as f64 / 100.0;
    if value_cents == 0 || value < offer.min || (offer.max > 0.0 && value > offer.max) {
        return Err(Error::Invalid(format!("This offer is for {:.2} to {:.2} {}", offer.min, offer.max, offer.currency)));
    }
    let mine = hodlhodl::my_instructions(&http, base, &api_key).await?;
    let instruction = mine.iter().find(|i| i.id == instruction_id).ok_or_else(|| Error::Invalid("Those payment details aren't in your Hodl Hodl account any more. Pick again".into()))?;
    if !offer.methods.iter().any(|m| m.id == instruction.method_id) {
        return Err(Error::Invalid("This buyer doesn't pay that way. Pick payment details of a kind they take".into()));
    }
    let request_key: String = {
        use rand::RngCore;
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    };
    let new = NewContract {
        offer_id: offer.id.clone(),
        offer_version: offer.version.clone(),
        instruction_id: instruction.id.clone(),
        instruction_version: instruction.version.clone(),
        value_cents,
        request_key,
        release: None,
    };
    let contract = match hodlhodl::create(&http, base, &api_key, &new).await {
        Ok(c) => c,
        Err(HodlError::Offline(why)) => {
            heard(|h| h.list = None);
            return Err(Error::Invalid(format!("Couldn't tell whether the trade started ({why}). Look under Trades before trying again")));
        }
        Err(e) => return Err(e.into()),
    };
    let id = contract.id.clone();
    let (after, _) = change(state, |k| {
        k.trades.retain(|t| t.id != id);
        k.trades.insert(0, Started { id: id.clone(), address: None, account: None, at: crate::backup::now_secs() });
        k.trades.truncate(MAX_TRADES);
        k.currency = Some(offer.currency.clone());
    })
    .await?;
    heard(|h| {
        h.list = None;
        h.trades.insert(id, (Instant::now(), contract.clone()));
    });
    Ok(trade_view(&after, contract))
}

/// What a seller sends to lock the coins: where, and how much is still due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lock {
    /// The escrow's address.
    pub address: String,
    pub sats: u64,
    /// `bitcoin:<address>?amount=<btc>`, for the pay sheet.
    pub request: String,
}

/// Whether a seller may lock coins in this trade's escrow now, and with
/// what. Decided on a fresh answer: Hodl Hodl must be waiting for the
/// deposit, the escrow must be a plain 2-of-3 at its address, and one of
/// its keys must be this account's own (so the coins can come back out with
/// the user's signature).
fn lock_of(view: &TradeView) -> Result<Lock> {
    let c = &view.contract;
    if c.role != "seller" {
        return Err(Error::Invalid("You're the buyer in this trade: there's nothing for you to lock".into()));
    }
    if c.status != "depositing" {
        return Err(Error::Invalid(match c.status.as_str() {
            "pending" => "Not yet: the escrow isn't confirmed by both sides. Don't send coins until it says to".into(),
            _ => "This trade isn't waiting for your coins any more. Don't send any".to_string(),
        }));
    }
    if view.escrow_ok != Some(true) {
        return Err(Error::Invalid(view.escrow_note.clone().unwrap_or_else(|| "This trade's escrow couldn't be checked. Don't send coins to it".into())));
    }
    match view.key_ours {
        Some(true) => {}
        Some(false) => return Err(Error::Invalid("This wallet can't find your key among this escrow's three. Don't send coins to it from here. Finish this trade on Hodl Hodl's site, or cancel it".into())),
        None => return Err(Error::Invalid("This wallet couldn't check that one of the escrow's keys is yours. Don't send coins to it from here".into())),
    }
    let address = c.escrow.address.clone().ok_or_else(|| Error::Invalid("This trade has no escrow address yet".into()))?;
    let sats = c.volume_sat.saturating_sub(c.escrow.deposited_sat);
    if sats == 0 {
        return Err(Error::Invalid("The coins are already on their way to the escrow. Wait for them to confirm".into()));
    }
    let btc = format!("{}.{:08}", sats / 100_000_000, sats % 100_000_000);
    Ok(Lock { request: format!("bitcoin:{address}?amount={btc}"), address, sats })
}

pub async fn lock(state: &AppState, base: &str, id: &str) -> Result<Lock> {
    let kept = with_xpub(state, base).await?;
    let api_key = connected(&kept)?;
    let contract = hodlhodl::get(&hodlhodl::client()?, base, api_key, id).await?;
    heard(|h| {
        h.trades.insert(id.to_string(), (Instant::now(), contract.clone()));
    });
    lock_of(&trade_view(&kept, contract))
}

/// Which payout this user is to sign in this trade now, if any (as the
/// documentation says who signs what, and when).
fn payout_due(c: &Contract) -> Option<PayoutKind> {
    match (c.role.as_str(), c.status.as_str(), c.dispute_status.as_deref()) {
        ("seller", "paid", _) => Some(PayoutKind::Release),
        ("buyer", "resolved", Some("resolved_in_favor_of_buyer")) => Some(PayoutKind::Release),
        ("seller", "canceled", _) if c.escrow.deposited_sat > c.escrow.released_sat => Some(PayoutKind::Refund),
        ("seller", "resolved", Some("resolved_in_favor_of_seller")) => Some(PayoutKind::Refund),
        _ => None,
    }
}

/// A payout, as shown before the payment password is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayoutView {
    pub kind: PayoutKind,
    /// The output that is the point of it: to the buyer (release) or back to the seller (refund).
    pub address: String,
    pub sats: u64,
    /// What else it pays (Hodl Hodl's fee), and the miners.
    pub other_sat: u64,
    pub fee_sat: u64,
    pub total_sat: u64,
}

/// Check a prepared payout against the trade it is for.
fn checked_payout(c: &Contract, kind: PayoutKind, tx: &hodlhodl::PayoutTx) -> Result<PayoutView> {
    let (Some(address), Some(script)) = (&c.escrow.address, &c.escrow.witness_script) else {
        return Err(Error::Invalid("This trade has no escrow to pay out of".into()));
    };
    let payout = hodlsign::check_payout(&tx.hex, &tx.in_amounts, address, script, bitcoin::Network::Bitcoin)?;
    let off = |why: &str| Error::Invalid(format!("This payout isn't what it should be ({why}). Nothing was signed. Finish this trade on Hodl Hodl, or ask their support"));
    if c.escrow.deposited_sat > 0 && payout.total_in_sat != c.escrow.deposited_sat {
        return Err(off("it doesn't spend what was locked"));
    }
    let main = match kind {
        PayoutKind::Release => tx.to_buyer_sat,
        PayoutKind::Refund => tx.to_seller_sat,
    }
    .filter(|s| *s > 0)
    .ok_or_else(|| off("it doesn't say what goes to whom"))?;
    let to = payout.outputs.iter().find(|o| o.sats == main).ok_or_else(|| off("no output is the amount Hodl Hodl says"))?;
    let other = payout.outputs.iter().map(|o| o.sats).sum::<u64>() - main;
    // What isn't the payout itself is Hodl Hodl's fee: never more than a small share.
    if other > payout.total_in_sat / 25 {
        return Err(off("too much of it goes somewhere else"));
    }
    // A release pays the buyer the trade's coins, less fees: most of the escrow.
    if kind == PayoutKind::Release && main < c.volume_sat / 10 * 9 {
        return Err(off("the buyer would get too little"));
    }
    Ok(PayoutView { kind, address: to.address.clone(), sats: main, other_sat: other, fee_sat: payout.fee_sat, total_sat: payout.total_in_sat })
}

/// The payout waiting for this user's signature, checked, to show before
/// asking for the payment password.
pub async fn payout(state: &AppState, base: &str, id: &str) -> Result<PayoutView> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    let http = hodlhodl::client()?;
    let contract = hodlhodl::get(&http, base, api_key, id).await?;
    let kind = payout_due(&contract).ok_or_else(|| Error::Invalid("This trade isn't waiting for your signature".into()))?;
    let tx = hodlhodl::payout_tx(&http, base, api_key, id, kind).await?;
    checked_payout(&contract, kind, &tx)
}

/// Sign the waiting payout with the escrow key the payment password opens,
/// and hand it to Hodl Hodl to broadcast. The password and the seed live
/// for this call only: neither is kept, logged or sent anywhere. (Hodl Hodl
/// only ever gets the signed transaction.)
///
/// `expect`: what the screen showed (the address and amount). If the payout
/// fetched now differs, nothing is signed.
pub async fn sign_payout(state: &AppState, base: &str, id: &str, payment_password: zeroize::Zeroizing<String>, expect: (&str, u64)) -> Result<TradeView> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?.to_string();
    let http = hodlhodl::client()?;
    let contract = hodlhodl::get(&http, base, &api_key, id).await?;
    let kind = payout_due(&contract).ok_or_else(|| Error::Invalid("This trade isn't waiting for your signature any more".into()))?;
    let (Some(address), Some(script), Some(index)) = (contract.escrow.address.clone(), contract.escrow.witness_script.clone(), contract.escrow.index) else {
        return Err(Error::Invalid("This trade's escrow isn't readable. Finish it on Hodl Hodl".into()));
    };
    let tx = hodlhodl::payout_tx(&http, base, &api_key, id, kind).await?;
    let view = checked_payout(&contract, kind, &tx)?;
    if view.address != expect.0 || view.sats != expect.1 {
        return Err(Error::Invalid("The payout changed since it was shown. Nothing was signed. Look at it again".into()));
    }
    // The seed, sealed, comes fresh from the account each time: it isn't kept here.
    let me = hodlhodl::me(&http, base, &api_key).await?;
    let sealed = me.encrypted_seed.ok_or_else(|| Error::Invalid("Your Hodl Hodl account has no payment password. This trade is signed another way: finish it on Hodl Hodl".into()))?;
    let network = bitcoin::Network::Bitcoin;
    let signed = {
        let seed = hodlsign::decrypt_seed(&sealed, &payment_password)?;
        drop(payment_password);
        let xpub = hodlsign::xpub_of(&seed, network)?;
        // The key the password opens must be the account's, and the one seen before.
        if me.xpub.as_deref().is_some_and(|theirs| theirs != xpub) || (kept.xpub_proved && kept.xpub.as_deref() != Some(xpub.as_str())) {
            return Err(Error::Invalid("Your Hodl Hodl escrow key isn't the one this wallet knew. Nothing was signed. Finish this trade on Hodl Hodl and reconnect here".into()));
        }
        let key = hodlsign::contract_key(&seed, index, network)?;
        let signed = hodlsign::sign_payout(&tx.hex, &tx.in_amounts, &address, &script, &key, network)?;
        // From now on this is the only escrow key this wallet takes for the account.
        change(state, |k| {
            k.xpub = Some(xpub);
            k.xpub_proved = true;
        })
        .await?;
        signed
    };
    let after = match hodlhodl::post_payout(&http, base, &api_key, id, kind, &signed).await {
        Ok(c) => c,
        Err(HodlError::Offline(why)) => {
            heard(|h| {
                h.list = None;
                h.trades.remove(id);
            });
            return Err(Error::Invalid(format!("Couldn't tell whether Hodl Hodl got it ({why}). Look at the trade again before doing anything else")));
        }
        Err(e) => return Err(e.into()),
    };
    heard(|h| {
        h.list = None;
        h.trades.insert(id.to_string(), (Instant::now(), after.clone()));
    });
    let kept = self::kept(state).await?;
    Ok(trade_view(&kept, after))
}

/// "I've paid." Asked fresh first: the coins must be in a checked escrow,
/// and headed for the address this wallet gave.
pub async fn paid(state: &AppState, base: &str, id: &str) -> Result<TradeView> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    let http = hodlhodl::client()?;
    let now = trade_view(&kept, hodlhodl::get(&http, base, api_key, id).await?);
    if now.contract.role != "buyer" {
        return Err(Error::Invalid("You're the seller in this trade. Finish it on Hodl Hodl".into()));
    }
    if now.contract.status != "in_progress" {
        return Err(Error::Invalid("This trade isn't waiting for your payment any more".into()));
    }
    if now.escrow_ok != Some(true) {
        return Err(Error::Invalid(now.escrow_note.clone().unwrap_or_else(|| "This trade's escrow couldn't be checked. Don't pay".into())));
    }
    if now.address_ours == Some(false) {
        return Err(Error::Invalid("Hodl Hodl shows a different address for the coins than the one this wallet gave. Don't pay. Cancel the trade and check your Hodl Hodl account".into()));
    }
    if now.contract.escrow.deposited_sat < now.contract.volume_sat {
        return Err(Error::Invalid("The seller hasn't locked all the coins yet. Don't pay until they have".into()));
    }
    let contract = hodlhodl::mark_paid(&http, base, api_key, id).await?;
    heard(|h| {
        h.list = None;
        h.trades.insert(id.to_string(), (Instant::now(), contract.clone()));
    });
    Ok(trade_view(&kept, contract))
}

pub async fn cancel(state: &AppState, base: &str, id: &str) -> Result<TradeView> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    let contract = hodlhodl::cancel(&hodlhodl::client()?, base, api_key, id).await?;
    heard(|h| {
        h.list = None;
        h.trades.insert(id.to_string(), (Instant::now(), contract.clone()));
    });
    Ok(trade_view(&kept, contract))
}

/// A trade's chat. Reading only.
pub async fn chat(state: &AppState, base: &str, id: &str) -> Result<Vec<Message>> {
    let kept = kept(state).await?;
    let api_key = connected(&kept)?;
    if let Some(lines) = heard(|h| h.chats.get(id).filter(|(at, _)| at.elapsed() < LIST_EVERY).map(|(_, l)| l.clone())) {
        return Ok(lines);
    }
    let lines = hodlhodl::chat(&hodlhodl::client()?, base, api_key, id).await?;
    heard(|h| {
        h.chats.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        h.chats.insert(id.to_string(), (Instant::now(), lines.clone()));
    });
    Ok(lines)
}

/// Lines for "Copy details for support": never a key, an address or a trade's id.
pub async fn notes(state: &AppState) -> Vec<String> {
    let Ok(kept) = kept(state).await else { return vec![] };
    let mut lines = vec![format!(
        "Hodl Hodl: {}, signature key {}, receive account {}, {} trades started here ({} with an address given)",
        if kept.api_key.is_empty() { "not connected" } else { "connected" },
        if kept.signature_key.is_some() { "yes" } else { "no" },
        if kept.account.is_some() { "picked" } else { "not picked" },
        kept.trades.len(),
        kept.trades.iter().filter(|t| t.address.is_some()).count(),
    )];
    if let Some((with_key, count)) = *LAST_OFFERS.lock().unwrap_or_else(|e| e.into_inner()) {
        lines.push(format!("Hodl Hodl offers last asked {}: {count} back", if with_key { "with the key" } else { "without a key" }));
    }
    // Selling rests on finding the account's own key in an escrow. Said here
    // for every trade heard lately, so it can be seen to work before coins move.
    let (found, missing, unknown) = heard(|h| {
        h.list.iter().flat_map(|(_, l)| l.iter()).chain(h.trades.values().map(|(_, c)| c)).fold((0, 0, 0), |(f, m, u), c| match trade_view(&kept, c.clone()).key_ours {
            Some(true) => (f + 1, m, u),
            Some(false) => (f, m + 1, u),
            None => (f, m, u + 1),
        })
    });
    lines.push(format!(
        "Hodl Hodl escrow key: {}, {}; own key in escrows heard lately: found {found}, not found {missing}, can't tell {unknown}",
        if kept.xpub.is_some() { "known" } else { "not known" },
        if kept.xpub_proved { "proved with the payment password" } else { "not proved yet" },
    ));
    lines.extend(hodlhodl::shapes().into_iter().map(|s| format!("Hodl Hodl answer, {s}")));
    lines
}

#[tauri::command]
pub async fn hodlhodl_state(state: State<'_, AppState>) -> Result<View> {
    view(&state).await
}

#[tauri::command]
pub async fn hodlhodl_connect(state: State<'_, AppState>, form: Connect) -> Result<View> {
    unlocked(&state).await?;
    connect(&state, hodlhodl::API, &form).await
}

#[tauri::command]
pub async fn hodlhodl_disconnect(state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    disconnect(&state).await
}

#[tauri::command]
pub async fn hodlhodl_set_prefs(state: State<'_, AppState>, account: Option<String>, currency: Option<String>) -> Result<View> {
    unlocked(&state).await?;
    set_prefs(&state, account, currency).await
}

#[tauri::command]
pub async fn hodlhodl_offers(state: State<'_, AppState>, search: Search) -> Result<Vec<Offer>> {
    unlocked(&state).await?;
    let key = kept(&state).await.map(|k| k.api_key).unwrap_or_default();
    offers(hodlhodl::API, Some(&key), &search).await
}

#[tauri::command]
pub async fn hodlhodl_offer(state: State<'_, AppState>, id: String) -> Result<Offer> {
    unlocked(&state).await?;
    let kept = kept(&state).await?;
    let key = Some(kept.api_key.as_str()).filter(|k| !k.is_empty());
    Ok(hodlhodl::one_offer(&hodlhodl::client()?, hodlhodl::API, key, &id).await?)
}

#[tauri::command]
pub async fn hodlhodl_start(state: State<'_, AppState>, offer_id: String, instruction_id: String, value_cents: u64) -> Result<TradeView> {
    unlocked(&state).await?;
    start(&state, hodlhodl::API, &offer_id, &instruction_id, value_cents).await
}

#[tauri::command]
pub async fn hodlhodl_trade(state: State<'_, AppState>, id: String) -> Result<TradeView> {
    unlocked(&state).await?;
    trade(&state, hodlhodl::API, &id).await
}

#[tauri::command]
pub async fn hodlhodl_trades(state: State<'_, AppState>) -> Result<Vec<TradeView>> {
    unlocked(&state).await?;
    trades(&state, hodlhodl::API).await
}

#[tauri::command]
pub async fn hodlhodl_paid(state: State<'_, AppState>, id: String) -> Result<TradeView> {
    unlocked(&state).await?;
    paid(&state, hodlhodl::API, &id).await
}

#[tauri::command]
pub async fn hodlhodl_cancel(state: State<'_, AppState>, id: String) -> Result<TradeView> {
    unlocked(&state).await?;
    cancel(&state, hodlhodl::API, &id).await
}

#[tauri::command]
pub async fn hodlhodl_chat(state: State<'_, AppState>, id: String) -> Result<Vec<Message>> {
    unlocked(&state).await?;
    chat(&state, hodlhodl::API, &id).await
}

#[tauri::command]
pub async fn hodlhodl_my_instructions(state: State<'_, AppState>) -> Result<Vec<MyInstruction>> {
    unlocked(&state).await?;
    my_instructions(&state, hodlhodl::API).await
}

#[tauri::command]
pub async fn hodlhodl_sell_start(state: State<'_, AppState>, offer_id: String, instruction_id: String, value_cents: u64) -> Result<TradeView> {
    unlocked(&state).await?;
    sell_start(&state, hodlhodl::API, &offer_id, &instruction_id, value_cents).await
}

#[tauri::command]
pub async fn hodlhodl_lock(state: State<'_, AppState>, id: String) -> Result<Lock> {
    unlocked(&state).await?;
    lock(&state, hodlhodl::API, &id).await
}

#[tauri::command]
pub async fn hodlhodl_payout(state: State<'_, AppState>, id: String) -> Result<PayoutView> {
    unlocked(&state).await?;
    payout(&state, hodlhodl::API, &id).await
}

/// Sign the payout shown (`address`, `sats`) with the payment password.
#[tauri::command]
pub async fn hodlhodl_sign_payout(state: State<'_, AppState>, id: String, payment_password: String, address: String, sats: u64) -> Result<TradeView> {
    let payment_password = zeroize::Zeroizing::new(payment_password);
    unlocked(&state).await?;
    sign_payout(&state, hodlhodl::API, &id, payment_password, (&address, sats)).await
}

/// Open one of Hodl Hodl's own pages in the browser: where the keys are
/// made, the site (chat, disputes, feedback), or a trader's page.
#[tauri::command]
pub async fn hodlhodl_open(app: AppHandle, state: State<'_, AppState>, url: String) -> Result<()> {
    unlocked(&state).await?;
    if !hodlhodl::url_ok(&url) || url.len() > 300 {
        return Err(Error::Invalid("That isn't one of Hodl Hodl's pages".into()));
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| Error::Invalid(format!("Couldn't open the browser ({e})")))
}

#[cfg(test)]
mod tests {
    /// What's heard from Hodl Hodl is shared in the process and cleared on
    /// connecting, so these tests take turns.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const KEY: &str = "apikey0123456789abcdef";
    const SIG: &str = "sigkey0123456789abcdef";
    const ME: &str = include_str!("../../../../crates/sessions-spend/tests/fixtures/hodlhodl-me.json");
    const CREATED: &str = include_str!("../../../../crates/sessions-spend/tests/fixtures/hodlhodl-contract-created.json");

    async fn wallet(dir: &std::path::Path) -> AppState {
        let state = AppState::new(dir.to_path_buf(), None);
        let seed = sessions_core::keystore::Seed::from_phrase(PHRASE).unwrap();
        if state.paths.vault().exists() {
            state.unlock_with(seed).await.unwrap();
        } else {
            state.create(seed, "123456").await.unwrap();
        }
        state
    }

    /// A stand-in for Hodl Hodl that answers every request the same way.
    async fn server(status: u16, body: &'static str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                seen.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = stream
                    .write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            }
        });
        (base, asked)
    }

    fn form(understood: bool) -> Connect {
        Connect {
            api_key: format!("  {KEY} "),
            signature_key: SIG.into(),
            understood,
        }
    }

    #[test]
    fn an_address_out_of_what_an_account_hands_back() {
        let a = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
        assert_eq!(plain_address(a).as_deref(), Some(a));
        assert_eq!(plain_address(&format!("bitcoin:{a}?pj=https://x.example/y")).as_deref(), Some(a));
        assert_eq!(plain_address(&format!("BITCOIN:{}", a.to_uppercase())).as_deref(), Some(a));
        assert_eq!(plain_address("lnbc1..."), None);
        // Testnet is not this wallet's network.
        assert_eq!(plain_address("tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"), None);
        assert!(same_address(a, &a.to_uppercase()));
        assert!(same_address(" 3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy", "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy"));
        assert!(!same_address("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy", "3j98t1wpez73cnmqviecrnyiwrnqrhwnly"));
    }

    #[test]
    fn a_trade_is_checked_against_what_this_wallet_gave() {
        let contract: Contract = {
            let v: serde_json::Value = serde_json::from_str(CREATED).unwrap();
            // Read the way the client reads it, through a stand-in answer.
            serde_json::from_value(serde_json::json!({
                "id": v["contract"]["id"], "role": "buyer", "status": "pending", "value": "50.00", "currency": "USD", "volumeSat": 1000,
                "releaseAddress": "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu",
                "escrow": { "address": v["contract"]["escrow"]["address"], "witnessScript": v["contract"]["escrow"]["witness_script"] }
            }))
            .unwrap()
        };
        let mut kept = Kept::default();
        // Not started here: nothing to compare with.
        let v = trade_view(&kept, contract.clone());
        assert_eq!(v.address_ours, None);
        // The documentation's escrow is on testnet: on this wallet's network it must not pass.
        assert_eq!(v.escrow_ok, Some(false));
        assert!(v.escrow_note.is_some());

        kept.trades.push(Started { id: contract.id.clone(), address: Some("BC1QCR8TE4KR609GCAWUTMRZA0J4XV80JY8Z306FYU".into()), account: Some("savings".into()), at: 1 });
        let v = trade_view(&kept, contract.clone());
        assert_eq!(v.address_ours, Some(true));
        assert_eq!(v.account.as_deref(), Some("savings"));

        kept.trades[0].address = Some("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".into());
        assert_eq!(trade_view(&kept, contract.clone()).address_ours, Some(false));
        // Hodl Hodl showing none at all is not a match either.
        let mut none = contract;
        none.release_address = None;
        assert_eq!(trade_view(&kept, none).address_ours, Some(false));
    }

    #[tokio::test]
    async fn connecting_needs_a_backup_a_tick_and_a_key_that_works() {
        let _one_at_a_time = ONE_AT_A_TIME.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let (base, asked) = server(200, ME).await;

        // A new wallet from a typed phrase hasn't confirmed a backup yet.
        if !view(&state).await.unwrap().backup_ok {
            let refused = connect(&state, &base, &form(true)).await.unwrap_err().to_string();
            assert!(refused.contains("Back up this wallet first"), "{refused}");
            assert!(asked.lock().unwrap().is_empty());
            let mut guard = state.inner.lock().await;
            let u = guard.as_mut().unwrap();
            u.config.backup.phrase = true;
            state.save_config(&u.config).unwrap();
        }
        assert!(view(&state).await.unwrap().backup_ok);

        let refused = connect(&state, &base, &form(false)).await.unwrap_err().to_string();
        assert!(refused.contains("Tick the box"), "{refused}");
        let refused = connect(&state, &base, &Connect { api_key: "short".into(), ..form(true) }).await.unwrap_err().to_string();
        assert!(refused.contains("API key"), "{refused}");
        let refused = connect(&state, &base, &Connect { signature_key: KEY.into(), ..form(true) }).await.unwrap_err().to_string();
        assert!(refused.contains("signature key"), "{refused}");
        // Nothing was asked of Hodl Hodl for any of those.
        assert!(asked.lock().unwrap().is_empty());

        let connected = connect(&state, &base, &form(true)).await.unwrap();
        assert!(connected.connected && connected.has_signature_key);
        assert_eq!(connected.login.as_deref(), Some("test_user"));
        let request = asked.lock().unwrap()[0].to_ascii_lowercase();
        assert!(request.starts_with("get /api/v1/users/me "), "{request}");
        assert!(request.contains(&format!("authorization: bearer {KEY}")), "{request}");
        assert!(!request.contains(SIG), "{request}");

        // On disk it's sealed: neither key in the clear.
        let raw = std::fs::read(state.paths.hodlhodl()).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains(KEY) && !text.contains(SIG) && !text.contains("test_user"));

        // After a restart it's still connected.
        drop(state);
        let state = wallet(dir.path()).await;
        assert_eq!(view(&state).await.unwrap(), connected);

        // Support lines say what's set, never a key.
        let lines = notes(&state).await.join("\n");
        assert!(lines.contains("Hodl Hodl: connected, signature key yes"), "{lines}");
        assert!(!lines.contains(KEY) && !lines.contains(SIG), "{lines}");

        // A key Hodl Hodl turns down changes nothing.
        let (bad, _) = server(401, r#"{"status":"error","error_code":"unauthorized"}"#).await;
        let refused = connect(&state, &bad, &Connect { api_key: "anotherkey0123456789".into(), ..form(true) }).await.unwrap_err().to_string();
        assert!(refused.contains("didn't accept your API key"), "{refused}");
        assert_eq!(view(&state).await.unwrap(), connected);

        let gone = disconnect(&state).await.unwrap();
        assert!(!gone.connected && !gone.has_signature_key);
        assert!(!state.paths.hodlhodl().exists());
        assert!(disconnect(&state).await.is_ok());
        // Not connected: nothing to ask with.
        let refused = trades(&state, &base).await.unwrap_err().to_string();
        assert!(refused.contains("Connect your Hodl Hodl account first"), "{refused}");
    }

    /// A stand-in that answers by method and path.
    async fn routed(reply: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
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
                let (method, path) = (words.next().unwrap_or("").to_string(), words.next().unwrap_or("").to_string());
                seen.lock().unwrap().push(format!("{method} {path}"));
                let (status, body) = reply(&method, &path);
                let _ = stream
                    .write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            }
        });
        (base, asked)
    }

    /// The documentation's new contract, moved to this wallet's network: the
    /// same script, with the address that script has on mainnet.
    fn mainnet_contract(id: &str, status: &str, confirmed: bool, deposited: &str, address: Option<&str>) -> String {
        let mut v: serde_json::Value = serde_json::from_str(CREATED).unwrap();
        let script = v["contract"]["escrow"]["witness_script"].as_str().unwrap().to_string();
        let bytes: Vec<u8> = (0..script.len()).step_by(2).map(|i| u8::from_str_radix(&script[i..i + 2], 16).unwrap()).collect();
        let right = bitcoin::Address::p2shwsh(&bitcoin::ScriptBuf::from_bytes(bytes), bitcoin::Network::Bitcoin).to_string();
        let c = &mut v["contract"];
        c["id"] = id.into();
        c["status"] = status.into();
        c["volume"] = "0.00500000".into();
        c["release_address"] = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".into();
        c["escrow"]["address"] = address.unwrap_or(&right).into();
        c["escrow"]["you_confirmed"] = confirmed.into();
        c["escrow"]["amount_deposited"] = deposited.into();
        v.to_string()
    }

    async fn connected_wallet(dir: &std::path::Path, started: &[(&str, &str)]) -> AppState {
        let state = wallet(dir).await;
        change(&state, |k| {
            k.api_key = KEY.into();
            k.login = Some("test_user".into());
            k.trades = started.iter().map(|(id, address)| Started { id: id.to_string(), address: Some(address.to_string()), account: None, at: 1 }).collect();
        })
        .await
        .unwrap();
        state
    }

    #[tokio::test]
    async fn an_escrow_is_confirmed_only_when_it_passes() {
        let _one_at_a_time = ONE_AT_A_TIME.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let ours = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
        let state = connected_wallet(dir.path(), &[("goodescrow1", ours), ("wrongaddr1", "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq")]).await;
        let (base, asked) = routed(|method, path| match (method, path) {
            ("GET", "/api/v1/contracts/goodescrow1") => (200, mainnet_contract("goodescrow1", "pending", false, "0", None)),
            ("POST", "/api/v1/contracts/goodescrow1/confirm") => (200, mainnet_contract("goodescrow1", "pending", true, "0", None)),
            // An address that isn't the script's.
            ("GET", "/api/v1/contracts/badescrow1") => (200, mainnet_contract("badescrow1", "pending", false, "0", Some("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy"))),
            // A good escrow, but the coins would go somewhere this wallet didn't say.
            ("GET", "/api/v1/contracts/wrongaddr1") => (200, mainnet_contract("wrongaddr1", "pending", false, "0", None)),
            _ => (404, r#"{"status":"error","error_code":"not_found"}"#.into()),
        })
        .await;

        let good = trade(&state, &base, "goodescrow1").await.unwrap();
        assert_eq!(good.escrow_ok, Some(true));
        assert_eq!(good.address_ours, Some(true));
        assert!(good.contract.escrow.you_confirmed);
        // Asked again straight away: answered from what was just heard.
        trade(&state, &base, "goodescrow1").await.unwrap();

        let bad = trade(&state, &base, "badescrow1").await.unwrap();
        assert_eq!(bad.escrow_ok, Some(false));
        assert!(bad.escrow_note.as_deref().unwrap().contains("doesn't match its script"), "{:?}", bad.escrow_note);
        assert!(!bad.contract.escrow.you_confirmed);

        let wrong = trade(&state, &base, "wrongaddr1").await.unwrap();
        assert_eq!((wrong.escrow_ok, wrong.address_ours), (Some(true), Some(false)));
        assert!(!wrong.contract.escrow.you_confirmed);

        let asked = asked.lock().unwrap();
        assert_eq!(*asked, vec!["GET /api/v1/contracts/goodescrow1", "POST /api/v1/contracts/goodescrow1/confirm", "GET /api/v1/contracts/badescrow1", "GET /api/v1/contracts/wrongaddr1"]);
    }

    #[tokio::test]
    async fn ive_paid_is_only_said_when_the_coins_are_safely_locked() {
        let _one_at_a_time = ONE_AT_A_TIME.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let ours = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
        let state = connected_wallet(dir.path(), &[("lockedok1", ours), ("elsewhere1", "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq")]).await;
        let (base, asked) = routed(|method, path| match (method, path) {
            ("GET", "/api/v1/contracts/lockedok1") => (200, mainnet_contract("lockedok1", "in_progress", true, "0.00500000", None)),
            ("POST", "/api/v1/contracts/lockedok1/mark_as_paid") => (200, mainnet_contract("lockedok1", "paid", true, "0.00500000", None)),
            ("GET", "/api/v1/contracts/notlocked1") => (200, mainnet_contract("notlocked1", "in_progress", true, "0.00499999", None)),
            ("GET", "/api/v1/contracts/tooearly1") => (200, mainnet_contract("tooearly1", "depositing", true, "0.00500000", None)),
            ("GET", "/api/v1/contracts/badscript1") => (200, mainnet_contract("badscript1", "in_progress", true, "0.00500000", Some("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy"))),
            ("GET", "/api/v1/contracts/elsewhere1") => (200, mainnet_contract("elsewhere1", "in_progress", true, "0.00500000", None)),
            _ => (404, r#"{"status":"error","error_code":"not_found"}"#.into()),
        })
        .await;

        assert_eq!(paid(&state, &base, "lockedok1").await.unwrap().contract.status, "paid");
        for (id, why) in [("notlocked1", "hasn't locked all the coins"), ("tooearly1", "isn't waiting for your payment"), ("badscript1", "doesn't match its script"), ("elsewhere1", "different address")] {
            let refused = paid(&state, &base, id).await.unwrap_err().to_string();
            assert!(refused.contains(why), "{id}: {refused}");
        }
        // Only the good one was ever told "paid".
        let posts: Vec<String> = asked.lock().unwrap().iter().filter(|r| r.starts_with("POST")).cloned().collect();
        assert_eq!(posts, vec!["POST /api/v1/contracts/lockedok1/mark_as_paid"]);
    }

    #[tokio::test]
    async fn a_connected_wallet_asks_for_offers_with_its_key() {
        let _one_at_a_time = ONE_AT_A_TIME.lock().await;
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let log = seen.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                log.lock().unwrap().push(head.contains("authorization: bearer "));
                let body = r#"{"status":"success","offers":[]}"#;
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            }
        });
        // Currencies no other test uses: what's heard is shared in the process.
        offers(&base, Some("abcdefghijklmnopqrstuvwxyz0123456789"), &Search { currency: "SEK".into(), amount: None, side: None }).await.unwrap();
        offers(&base, Some(""), &Search { currency: "SEK".into(), amount: None, side: None }).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![true, false]);
    }

    #[tokio::test]
    async fn offers_are_kept_a_minute_so_a_busy_screen_asks_once() {
        let _one_at_a_time = ONE_AT_A_TIME.lock().await;
        let (base, asked) = server(200, include_str!("../../../../crates/sessions-spend/tests/fixtures/hodlhodl-offers.json")).await;
        // A currency no other test uses: what's heard is shared in the process.
        let search = Search { currency: "NOK".into(), amount: Some(250.0), side: None };
        assert_eq!(offers(&base, None, &search).await.unwrap().len(), 3);
        assert_eq!(offers(&base, None, &search).await.unwrap().len(), 3);
        assert_eq!(asked.lock().unwrap().len(), 1);
        // Another amount is another question.
        offers(&base, None, &Search { currency: "NOK".into(), amount: None, side: None }).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    // ── selling ──

    /// A seller's trade waiting for the deposit, with an escrow whose second
    /// key is the documentation's example account's for index 66.
    fn selling() -> (Kept, Contract) {
        use bitcoin::secp256k1::{Secp256k1, SecretKey};
        const XPUB: &str = "xpub661MyMwAqRbcFRUMeZHWy6W9D7MkVbboYehf3RrDPdGFxqfHD3uWBJfMFrrMjTNEddTgYSFktearKrCnoAZV949SSNpakwMGPDeu98DZFiU";
        let secp = Secp256k1::new();
        let other = |b: u8| bitcoin::PublicKey::new(SecretKey::from_slice(&[b; 32]).unwrap().public_key(&secp));
        let mine: bitcoin::PublicKey = hodlsign::contract_pubkey(XPUB, 66).unwrap().parse().unwrap();
        let script = bitcoin::script::Builder::new()
            .push_opcode(bitcoin::opcodes::all::OP_PUSHNUM_2)
            .push_key(&other(7))
            .push_key(&mine)
            .push_key(&other(9))
            .push_opcode(bitcoin::opcodes::all::OP_PUSHNUM_3)
            .push_opcode(bitcoin::opcodes::all::OP_CHECKMULTISIG)
            .into_script();
        let mut contract: Contract = serde_json::from_value(serde_json::json!({
            "id": "sellcontract0001", "role": "seller", "status": "depositing", "value": "300.00", "currency": "CAD", "volumeSat": 318_900,
        }))
        .unwrap();
        contract.escrow.address = Some(bitcoin::Address::p2shwsh(&script, bitcoin::Network::Bitcoin).to_string());
        contract.escrow.witness_script = Some(script.to_hex_string());
        contract.escrow.index = Some(66);
        let kept = Kept { api_key: KEY.into(), xpub: Some(XPUB.into()), ..Kept::default() };
        (kept, contract)
    }

    /// A seller is only ever told to send coins to an escrow that is a plain
    /// 2-of-3, holds their own key, and that Hodl Hodl is waiting on.
    #[test]
    fn coins_are_locked_only_in_an_escrow_that_holds_the_sellers_key() {
        let (kept, contract) = selling();
        let view = trade_view(&kept, contract.clone());
        assert_eq!((view.escrow_ok, view.key_ours), (Some(true), Some(true)));
        let lock = lock_of(&view).unwrap();
        assert_eq!(lock.sats, 318_900);
        assert_eq!(lock.request, format!("bitcoin:{}?amount=0.00318900", contract.escrow.address.clone().unwrap()));

        // Part already in: only the rest is asked for; all in: nothing more.
        let mut part = contract.clone();
        part.escrow.deposited_sat = 300_000;
        assert_eq!(lock_of(&trade_view(&kept, part)).unwrap().sats, 18_900);
        let mut all = contract.clone();
        all.escrow.deposited_sat = 318_900;
        assert!(lock_of(&trade_view(&kept, all)).is_err());

        // Another index: the key in the escrow isn't this account's. No coins.
        let mut wrong = contract.clone();
        wrong.escrow.index = Some(67);
        let view = trade_view(&kept, wrong);
        assert_eq!(view.key_ours, Some(false));
        assert!(lock_of(&view).unwrap_err().to_string().contains("can't find your key"));
        // The account's key isn't known here, or the escrow has no index: can't tell, so no coins.
        let unknown = trade_view(&Kept { xpub: None, ..kept.clone() }, contract.clone());
        assert_eq!(unknown.key_ours, None);
        assert!(lock_of(&unknown).is_err());
        let mut no_index = contract.clone();
        no_index.escrow.index = None;
        assert!(lock_of(&trade_view(&kept, no_index)).is_err());
        // An address that isn't the script's.
        let mut moved = contract.clone();
        moved.escrow.address = Some("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy".into());
        let view = trade_view(&kept, moved);
        assert_eq!(view.escrow_ok, Some(false));
        assert!(lock_of(&view).is_err());
        // Not the time for it, or not the seller.
        for status in ["pending", "in_progress", "paid", "completed", "canceled", "disputed"] {
            let mut c = contract.clone();
            c.status = status.into();
            assert!(lock_of(&trade_view(&kept, c)).is_err(), "{status}");
        }
        let mut buyer = contract.clone();
        buyer.role = "buyer".into();
        assert!(lock_of(&trade_view(&kept, buyer)).is_err());
    }

    #[test]
    fn who_signs_which_payout_and_when() {
        let (_, mut c) = selling();
        let due = |c: &Contract| payout_due(c);
        assert_eq!(due(&c), None, "depositing: nothing to sign");
        c.status = "in_progress".into();
        assert_eq!(due(&c), None, "the buyer hasn't said they paid");
        c.status = "paid".into();
        assert_eq!(due(&c), Some(PayoutKind::Release));
        c.status = "canceled".into();
        assert_eq!(due(&c), None, "canceled with nothing locked");
        c.escrow.deposited_sat = 318_900;
        assert_eq!(due(&c), Some(PayoutKind::Refund));
        c.escrow.released_sat = 318_900;
        assert_eq!(due(&c), None, "already paid back");
        c.status = "resolved".into();
        c.dispute_status = Some("resolved_in_favor_of_seller".into());
        assert_eq!(due(&c), Some(PayoutKind::Refund));
        c.dispute_status = Some("resolved_in_favor_of_buyer".into());
        assert_eq!(due(&c), None);
        c.role = "buyer".into();
        assert_eq!(due(&c), Some(PayoutKind::Release));
        c.status = "paid".into();
        assert_eq!(due(&c), None, "a buyer never signs an ordinary release");
    }

    /// The documentation's release, against a trade made to match it: shown
    /// as the buyer's amount and address; refused when it doesn't fit the trade.
    #[test]
    fn a_payout_is_checked_against_its_trade() {
        const HEX: &str = "01000000000101931f8e609e3e5a15d6c4965f5cbbb29c32a6f2e9e49e5f0194fc41cf8fdd441c0000000023220020cd95d131bdda6c0a2b061f304f369d5fdbedb222251e9e65194c02b6cddb695fffffffff021a5b9041000000001976a914f78cccb98956d9412ec023e18329d98e134c3fa888ac584d0000000000001600149c8653aa0f661dec64a4cd2dc7f7a817a69cfa270400473044022068b0fa4ecd1760821d2b10686d60b42d53424d4d548f8aa1131b97f357c1b9750220720b333d173d59c28ceea65aab4db87674dfbfe9d09b23dfc2dd8412068264d701460000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000069522103e27f9040e7fc6fde805fb85dee6f1702c78e68893d3c1122139806c9e78cdc9c2102b87111f1d810619104a3e39804de7e78f78e0b803c0f3f4ac53ced0db612c69b2102146c3eccb0e066935cdaa763700e24c038f552f365eff35516a2aac48759c25653ae00000000";
        const SCRIPT: &str = "522103e27f9040e7fc6fde805fb85dee6f1702c78e68893d3c1122139806c9e78cdc9c2102b87111f1d810619104a3e39804de7e78f78e0b803c0f3f4ac53ced0db612c69b2102146c3eccb0e066935cdaa763700e24c038f552f365eff35516a2aac48759c25653ae";
        let script = bitcoin::ScriptBuf::from_hex(SCRIPT).unwrap();
        let (_, mut c) = selling();
        c.status = "paid".into();
        c.volume_sat = 1_100_000_000;
        c.escrow.deposited_sat = 1_100_000_000;
        c.escrow.address = Some(bitcoin::Address::p2shwsh(&script, bitcoin::Network::Bitcoin).to_string());
        c.escrow.witness_script = Some(SCRIPT.into());
        let tx = hodlhodl::PayoutTx { hex: HEX.into(), in_amounts: vec![1_100_000_000], to_buyer_sat: Some(1_099_979_546), to_seller_sat: Some(0) };
        let view = checked_payout(&c, PayoutKind::Release, &tx).unwrap();
        assert_eq!((view.sats, view.other_sat, view.total_sat), (1_099_979_546, 19_800, 1_100_000_000));
        assert_eq!(view.fee_sat, 654);
        assert!(view.address.starts_with('1'));

        // It doesn't spend what this trade locked.
        let mut other = c.clone();
        other.escrow.deposited_sat = 1_000_000_000;
        assert!(checked_payout(&other, PayoutKind::Release, &tx).is_err());
        // Hodl Hodl names an amount no output has.
        assert!(checked_payout(&c, PayoutKind::Release, &hodlhodl::PayoutTx { to_buyer_sat: Some(1_099_979_545), ..tx.clone() }).is_err());
        // As a refund it names nothing for the seller.
        assert!(checked_payout(&c, PayoutKind::Refund, &tx).is_err());
        // The "buyer's" share is the small output: most of it would go elsewhere.
        assert!(checked_payout(&c, PayoutKind::Release, &hodlhodl::PayoutTx { to_buyer_sat: Some(19_800), ..tx.clone() }).is_err());
        // Another trade's escrow.
        let (_, mine) = selling();
        let mut mismatched = c.clone();
        mismatched.escrow.address = mine.escrow.address;
        mismatched.escrow.witness_script = mine.escrow.witness_script;
        assert!(checked_payout(&mismatched, PayoutKind::Release, &tx).is_err());
    }

    /// An install connected before 0.1.91 kept no escrow key: its file reads
    /// as before, and nothing about buying changes.
    #[test]
    fn what_was_kept_before_selling_still_reads() {
        let old = r#"{"api_key":"apikey0123456789abcdef","signature_key":"sigkey0123456789abcdef","login":"ben","last_nonce":5,"account":"onchain","currency":"CAD","trades":[{"id":"abc","address":"bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu","account":"onchain","at":1}]}"#;
        let kept: Kept = serde_json::from_str(old).unwrap();
        assert_eq!((kept.xpub.clone(), kept.xpub_proved), (None, false));
        assert_eq!(kept.trades.len(), 1);
        let (_, mut c) = selling();
        c.role = "buyer".into();
        assert_eq!(trade_view(&kept, c).key_ours, None);
    }
}
