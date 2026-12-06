//! The Spend screen's back end: "Sign in with Bitrefill", buying a gift card
//! over Lightning, and the saved cards (the logic is in `sessions_spend`).
//!
//! What's kept, and where:
//! * `spend.bin`: this device's Bitrefill sign-in and the orders still on
//!   their way. Sealed with a key from the seed. Never leaves the device:
//!   each device signs in for itself.
//! * `cards.json`: the saved cards, each sealed on its own with a key from
//!   the seed. This list travels in the wallet backup (see `backup`), so
//!   cards are restored with the wallet and shared between linked devices.
//!
//! Nothing here talks to Bitrefill unless the user is on the Spend screen
//! doing something: no background polling, and at most a request every few
//! seconds while an order is being delivered (their limit is 30 a minute).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sessions_core::{Error, Result};
use sessions_spend::bitrefill::{self, Details, Progress, Search, SearchQuery};
use sessions_spend::cards::{Card, CardBox, CardKey};
use sessions_spend::oauth::{self, Endpoints};
use sessions_spend::{mcp, now, SpendError};
use tauri::{AppHandle, State};
#[cfg(desktop)]
use tauri::{Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

/// BIP85 child of the seed that the Spend keys come from. (0 to 2 are the
/// Spending, ecash and swap wallets; 3 salts the private PIN.)
const SEED_CHILD: u32 = 4;
/// Binds `spend.bin` to its purpose (a sealed card can't be passed off as it).
const LOCAL_LABEL: &[u8] = b"spend-local";
/// An unpaid order is forgotten this long after its price lock ran out.
const UNPAID_GRACE_SECS: u64 = 10 * 60;

/// Kept in [`AppState`].
#[derive(Default)]
pub struct Spend {
    http: std::sync::OnceLock<reqwest::Client>,
    /// One change to `spend.bin` (and one token renewal) at a time: a
    /// renewal token only works once.
    gate: tokio::sync::Mutex<()>,
    /// The last few answers' outlines, for "Copy details for support".
    notes: std::sync::Mutex<VecDeque<String>>,
    /// What Bitrefill's tools take, as last asked (with when, Unix seconds).
    tools: tokio::sync::Mutex<Option<(u64, Vec<Value>)>>,
    /// The task waiting for the browser to come back (computers).
    waiting: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl Spend {
    fn http(&self) -> reqwest::Client {
        self.http
            .get_or_init(|| mcp::client().unwrap_or_default())
            .clone()
    }

    fn note(&self, line: String) {
        let mut notes = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        if notes.len() >= 12 {
            notes.pop_front();
        }
        notes.push_back(line);
    }
}

impl Paths {
    /// The saved gift cards (sealed one by one; in the backup).
    pub fn cards(&self) -> std::path::PathBuf {
        self.root.join("cards.json")
    }
    /// This device's Bitrefill sign-in and orders under way (sealed; local).
    fn spend_local(&self) -> std::path::PathBuf {
        self.root.join("spend.bin")
    }
}

struct Keys {
    cards: CardKey,
    local: CardKey,
}

/// The Spend keys of the unlocked wallet.
async fn keys(state: &AppState) -> Result<Keys> {
    state.check_screen()?;
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let secret = zeroize::Zeroizing::new(u.seed.bip85_child(SEED_CHILD)?.phrase().to_string());
    Ok(Keys {
        cards: CardKey::derive(&secret),
        local: CardKey::derive_local(&secret),
    })
}

/// The key that seals what stays on this device (`spend.bin`, and
/// Freedomia's `freedomia.bin` under its own label).
pub(crate) async fn local_key(state: &AppState) -> Result<CardKey> {
    Ok(keys(state).await?.local)
}

/// An order that's been asked for and isn't a card yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub invoice_id: String,
    pub product_id: String,
    pub name: String,
    pub value: String,
    pub currency: String,
    /// The Lightning invoice that pays for it.
    pub bolt11: String,
    pub created_at: u64,
    /// Unix seconds the price lock runs out.
    pub expires_at: u64,
    /// `waiting` (for payment), `paid`, `onHold` or `failed`.
    pub state: String,
}

/// What `spend.bin` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Local {
    /// This install's id at Bitrefill (not a secret).
    client_id: Option<String>,
    tokens: Option<oauth::Tokens>,
    /// A sign-in under way.
    login: Option<oauth::PendingLogin>,
    orders: Vec<Order>,
}

fn load_local(state: &AppState, keys: &Keys) -> Local {
    std::fs::read(state.paths.spend_local())
        .ok()
        .and_then(|sealed| keys.local.open(LOCAL_LABEL, &sealed).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

fn save_local(state: &AppState, keys: &Keys, local: &Local) -> Result<()> {
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(local).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.spend_local(), &keys.local.seal(LOCAL_LABEL, &plain)?)
}

/// `spend_state`: what the Spend screen needs to draw itself.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendView {
    pub signed_in: bool,
    pub orders: Vec<Order>,
}

fn view_of(local: &Local) -> SpendView {
    SpendView {
        signed_in: local.tokens.is_some(),
        orders: local.orders.clone(),
    }
}

pub async fn view(state: &AppState) -> Result<SpendView> {
    let keys = keys(state).await?;
    let _gate = state.spend.gate.lock().await;
    Ok(view_of(&load_local(state, &keys)))
}

/// Start a sign-in that comes back to `redirect_uri`: registers this
/// install with Bitrefill the first time, and returns the page to open.
async fn begin_sign_in(state: &AppState, endpoints: &Endpoints, redirect_uri: &str) -> Result<String> {
    let keys = keys(state).await?;
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(state, &keys);
    let client_id = match local.client_id.clone() {
        Some(id) => id,
        None => {
            let id = oauth::register(&state.spend.http(), endpoints).await?;
            local.client_id = Some(id.clone());
            // Saved at once: the registration is good whatever happens next.
            save_local(state, &keys, &local)?;
            id
        }
    };
    let (login, url) = oauth::begin(endpoints, &client_id, redirect_uri)?;
    local.login = Some(login);
    save_local(state, &keys, &local)?;
    Ok(url)
}

/// The browser came back to `callback`: finish signing in.
async fn finish_sign_in(state: &AppState, endpoints: &Endpoints, callback: &str) -> Result<SpendView> {
    let keys = keys(state).await?;
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(state, &keys);
    let login = local.login.clone().ok_or_else(|| {
        Error::Invalid("No sign-in is waiting. Start again from the wallet.".into())
    })?;
    let client_id = local.client_id.clone().ok_or(SpendError::SignedOut)?;
    let code = oauth::code_from_callback(endpoints, &login, callback);
    // One try per sign-in, whether it worked or not.
    local.login = None;
    let tokens = match code {
        Ok(code) => oauth::exchange(&state.spend.http(), endpoints, &client_id, &login, &code).await,
        Err(e) => Err(e),
    };
    match tokens {
        Ok(tokens) => {
            local.tokens = Some(tokens);
            save_local(state, &keys, &local)?;
            state.spend.note("sign-in: ok".into());
            Ok(view_of(&local))
        }
        Err(e) => {
            save_local(state, &keys, &local)?;
            state.spend.note(format!("sign-in: {e}"));
            Err(e.into())
        }
    }
}

/// An access token that works now, renewing it if it has run out (or
/// `force`: the server just refused it).
async fn token(state: &AppState, keys: &Keys, endpoints: &Endpoints, force: bool) -> Result<String, SpendError> {
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(state, keys);
    let tokens = local.tokens.clone().ok_or(SpendError::SignedOut)?;
    if tokens.fresh(now()) && !force {
        return Ok(tokens.access);
    }
    let (Some(client_id), Some(refresh)) = (local.client_id.clone(), tokens.refresh.clone()) else {
        local.tokens = None;
        let _ = save_local(state, keys, &local);
        return Err(SpendError::SignedOut);
    };
    match oauth::renew(&state.spend.http(), endpoints, &client_id, &refresh).await {
        Ok(renewed) => {
            let access = renewed.access.clone();
            local.tokens = Some(renewed);
            // The old renewal token is spent: the new one must be on disk
            // before anything else happens.
            save_local(state, keys, &local).map_err(|e| SpendError::Invalid(e.to_string()))?;
            Ok(access)
        }
        Err(SpendError::SignedOut) => {
            local.tokens = None;
            let _ = save_local(state, keys, &local);
            state.spend.note("renewal: sign-in ran out".into());
            Err(SpendError::SignedOut)
        }
        // Offline or busy: the sign-in is still good, try again later.
        Err(e) => Err(e),
    }
}

/// Call one of Bitrefill's tools as the signed-in user.
async fn call(state: &AppState, keys: &Keys, tool: &str, arguments: Value) -> Result<mcp::Answer> {
    let endpoints = Endpoints::default();
    let http = state.spend.http();
    let access = token(state, keys, &endpoints, false).await?;
    let mut answer = mcp::call(&http, mcp::ENDPOINT, &access, tool, arguments.clone()).await;
    // A refused token means the request wasn't carried out: renewing and
    // asking once more can't repeat anything.
    if matches!(answer, Err(SpendError::Unauthorized)) {
        let access = token(state, keys, &endpoints, true).await?;
        answer = mcp::call(&http, mcp::ENDPOINT, &access, tool, arguments).await;
    }
    match &answer {
        Ok(a) => state.spend.note(format!("{tool}: {}", mcp::shape(&a.value))),
        Err(e) => state.spend.note(format!("{tool}: failed: {e}")),
    }
    Ok(answer?)
}

fn product_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 120 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

async fn product(state: &AppState, keys: &Keys, id: &str) -> Result<Details> {
    if !product_id_ok(id) {
        return Err(Error::Invalid("That product isn't recognised".into()));
    }
    // Prices in bitcoin, so the screen can say what a card costs in sats.
    let answer = call(state, keys, "get-product-details", json!({ "product_id": id, "currency": "BTC" })).await?;
    Ok(bitrefill::read_details(&answer)?)
}

/// Ask Bitrefill for an invoice for one card. The order is remembered
/// before the invoice is handed back, so a payment can't outrun it.
async fn buy(state: &AppState, product_id: &str, value: &str) -> Result<Order> {
    let keys = keys(state).await?;
    let value = value.trim();
    // The same card asked for again within two minutes (a double tap, or
    // coming back to pay): the invoice already made, not a second one.
    {
        let _gate = state.spend.gate.lock().await;
        let local = load_local(state, &keys);
        if let Some(open) = local.orders.iter().find(|o| {
            o.product_id == product_id && o.value == value && o.state == "waiting" && now() < o.created_at + 120 && now() < o.expires_at
        }) {
            return Ok(open.clone());
        }
    }
    let details = product(state, &keys, product_id).await?;
    if let Some(why) = &details.blocked {
        return Err(Error::Invalid(why.clone()));
    }
    bitrefill::check_amount(&details, value)?;
    let answer = call(state, &keys, "buy-products", bitrefill::buy_arguments(product_id, value)).await?;
    let purchase = bitrefill::read_purchase(&answer)?;
    let order = Order {
        invoice_id: purchase.invoice_id,
        product_id: details.id,
        name: details.name,
        value: value.to_string(),
        currency: details.currency,
        bolt11: purchase.bolt11,
        created_at: now(),
        expires_at: now() + purchase.expires_in_min * 60,
        state: "waiting".into(),
    };
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(state, &keys);
    local.orders.retain(|o| o.invoice_id != order.invoice_id);
    local.orders.push(order.clone());
    save_local(state, &keys, &local)?;
    Ok(order)
}

/// `bitrefill_check`: where an order has got to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    /// The order, while it's still under way (`None`: done or dropped).
    pub order: Option<Order>,
    /// Cards it turned into, now saved.
    pub cards: Vec<Card>,
    pub progress: Progress,
}

fn save_cards(state: &AppState, cards: &CardBox) -> Result<()> {
    cards.save(&state.paths.cards())?;
    // Into the backup, and on to linked devices.
    state.backup.touch();
    Ok(())
}

/// What an order's answer means for the order and the saved cards.
fn settle(state: &AppState, keys: &Keys, local: &mut Local, invoice_id: &str, invoice: bitrefill::Invoice) -> Result<Checked> {
    let pos = local.orders.iter().position(|o| o.invoice_id == invoice_id);
    let mut cards = Vec::new();
    match invoice.progress {
        Progress::Delivered => {
            let mut saved = CardBox::load(&state.paths.cards())?;
            let ids: Vec<String> = invoice.cards.iter().map(|c| c.id.clone()).collect();
            if saved.add_new(&keys.cards, invoice.cards)? > 0 {
                save_cards(state, &saved)?;
            }
            cards = ids.iter().filter_map(|id| saved.get(&keys.cards, id)).collect();
            if let Some(pos) = pos {
                local.orders.remove(pos);
            }
        }
        Progress::Waiting => {
            if let Some(pos) = pos.filter(|p| now() > local.orders[*p].expires_at + UNPAID_GRACE_SECS) {
                local.orders.remove(pos);
            }
        }
        Progress::Paid | Progress::OnHold | Progress::Failed => {
            if let Some(o) = pos.and_then(|p| local.orders.get_mut(p)) {
                o.state = match invoice.progress {
                    Progress::Paid => "paid",
                    Progress::OnHold => "onHold",
                    _ => "failed",
                }
                .into();
            }
        }
    }
    Ok(Checked {
        order: local.orders.iter().find(|o| o.invoice_id == invoice_id).cloned(),
        cards,
        progress: invoice.progress,
    })
}

async fn check(state: &AppState, invoice_id: &str) -> Result<Checked> {
    let keys = keys(state).await?;
    let answer = call(state, &keys, "get-invoice-by-id", json!({ "invoice_id": invoice_id })).await?;
    let invoice = bitrefill::read_invoice(&answer.value, now())?;
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(state, &keys);
    let checked = settle(state, &keys, &mut local, invoice_id, invoice)?;
    save_local(state, &keys, &local)?;
    Ok(checked)
}

/// What this sign-in's tools take, asked for at most once an hour. An
/// empty list when it can't be had: callers then use what was known when
/// this version was written.
async fn tools(state: &AppState, keys: &Keys) -> Vec<Value> {
    let mut cached = state.spend.tools.lock().await;
    if let Some((at, list)) = cached.as_ref() {
        if now() < at + 3600 {
            return list.clone();
        }
    }
    let endpoints = Endpoints::default();
    let Ok(access) = token(state, keys, &endpoints, false).await else {
        return Vec::new();
    };
    match mcp::list_tools(&state.spend.http(), mcp::ENDPOINT, &access).await {
        Ok(list) => {
            let names: Vec<&str> = list.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).collect();
            state.spend.note(format!("tools: {}", names.join(", ")));
            *cached = Some((now(), list.clone()));
            list
        }
        Err(e) => {
            state.spend.note(format!("tools: failed: {e}"));
            Vec::new()
        }
    }
}

/// What bringing in a purchase, or a look at the account, did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    /// Cards the purchase held.
    pub found: usize,
    /// How many of them were added to this wallet.
    pub added: usize,
    /// Cards here that were archived or restored to match Bitrefill.
    pub changed: usize,
}

/// One past purchase in the account, and whether its cards are here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PastOrderRow {
    #[serde(flatten)]
    pub order: bitrefill::PastOrder,
    pub here: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PastOrdersPage {
    pub orders: Vec<PastOrderRow>,
    /// Hand back to get the next (older) page; `None` on the last.
    pub next: Option<String>,
}

/// Between requests when several are made in a row: well inside
/// Bitrefill's 30 a minute.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(500);
/// The most cards one look at the account checks for being archived there.
const SYNC_LOOKUPS: usize = 8;

/// A page of the account's past purchases (one request). The list says
/// what was bought and when, not the cards: those are brought in one
/// purchase at a time, by [`import_order`].
async fn past_orders(state: &AppState, cursor: Option<String>) -> Result<PastOrdersPage> {
    let keys = keys(state).await?;
    let cursor = cursor.filter(|c| c.len() <= 400);
    let tools = tools(state, &keys).await;
    let arguments = bitrefill::list_arguments(mcp::tool_properties(&tools, "list-invoices"), cursor.as_deref());
    let answer = call(state, &keys, "list-invoices", arguments).await?;
    let page = bitrefill::read_past_orders(&answer.value);
    let held: Vec<String> = CardBox::load(&state.paths.cards())?
        .cards(&keys.cards)
        .into_iter()
        .filter_map(|c| c.invoice_id)
        .collect();
    Ok(PastOrdersPage {
        orders: page.orders.into_iter().map(|order| PastOrderRow { here: held.contains(&order.invoice_id), order }).collect(),
        // The same cursor again would go round in a circle.
        next: page.next.filter(|n| Some(n) != cursor.as_ref()),
    })
}

/// Bring in the cards of one past purchase (one request). A card deleted
/// here before comes back: this time it was asked for.
async fn import_order(state: &AppState, invoice_id: &str) -> Result<Imported> {
    if !bitrefill::invoice_id_ok(invoice_id) {
        return Err(Error::Invalid("That order isn't recognised".into()));
    }
    let keys = keys(state).await?;
    let answer = call(state, &keys, "get-invoice-by-id", json!({ "invoice_id": invoice_id })).await?;
    let found = bitrefill::read_invoice_cards(&answer.value, now());
    let total = found.len();
    let mut saved = CardBox::load(&state.paths.cards())?;
    let mut added = 0;
    for f in found {
        if saved.bring_in(&keys.cards, f.card)? {
            added += 1;
        }
    }
    if added > 0 {
        save_cards(state, &saved)?;
    }
    Ok(Imported { found: total, added, changed: 0 })
}

/// Bring "archived" into step with Bitrefill: send what was archived or
/// restored here and not yet told, then ask about the newest few active
/// cards, in case they were archived on Bitrefill's site. A handful of
/// requests at most; the screen calls this no more than every half hour.
async fn sync(state: &AppState) -> Result<Imported> {
    let keys = keys(state).await?;
    if load_local(state, &keys).tokens.is_none() {
        return Ok(Imported { found: 0, added: 0, changed: 0 });
    }
    let tools = tools(state, &keys).await;
    let cards = CardBox::load(&state.paths.cards())?.cards(&keys.cards);
    for card in cards.iter().filter(|c| c.archive_unsent).take(10) {
        if !send_archive(state, &keys, &tools, card).await? {
            break;
        }
        tokio::time::sleep(PAUSE).await;
    }
    let mut invoices: Vec<String> = Vec::new();
    for card in cards.iter().filter(|c| c.source == "bitrefill" && !c.archived && !c.archive_unsent) {
        if let Some(id) = card.invoice_id.as_ref().filter(|id| bitrefill::invoice_id_ok(id) && !invoices.contains(*id)) {
            invoices.push(id.clone());
        }
    }
    let mut seen = Vec::new();
    for id in invoices.iter().take(SYNC_LOOKUPS) {
        match call(state, &keys, "get-invoice-by-id", json!({ "invoice_id": id })).await {
            Ok(answer) => seen.extend(bitrefill::read_invoice_cards(&answer.value, now())),
            Err(_) => break,
        }
        tokio::time::sleep(PAUSE).await;
    }
    let mut changed = 0;
    // Read again now the waiting is over, so nothing saved meanwhile is lost.
    let mut saved = CardBox::load(&state.paths.cards())?;
    for f in seen {
        // Only when Bitrefill actually says, one way or the other.
        if let Some(archived) = f.archived {
            if saved.archived_elsewhere(&keys.cards, &f.card.id, archived)? {
                changed += 1;
            }
        }
    }
    if changed > 0 {
        save_cards(state, &saved)?;
    }
    Ok(Imported { found: 0, added: 0, changed })
}

/// Tell Bitrefill a card was archived or restored here. `false`: it
/// couldn't be told (now, or at all) and the change waits.
async fn send_archive(state: &AppState, keys: &Keys, tools: &[Value], card: &Card) -> Result<bool> {
    let Some(order_id) = card.order_id.as_deref().filter(|id| bitrefill::order_id_ok(id)) else {
        return Ok(false);
    };
    // Only if this sign-in has the tool, taking what we'd send.
    if !mcp::tool_properties(tools, "update-order").is_some_and(|p| p.contains_key("order_id") && p.contains_key("is_archived")) {
        return Ok(false);
    }
    if call(state, keys, "update-order", bitrefill::archive_arguments(order_id, card.archived)).await.is_err() {
        return Ok(false);
    }
    let mut saved = CardBox::load(&state.paths.cards())?;
    // Unless it was changed again while Bitrefill was being told.
    if saved.get(&keys.cards, &card.id).is_some_and(|c| c.archived == card.archived) {
        saved.archive_sent(&keys.cards, &card.id)?;
        save_cards(state, &saved)?;
    }
    Ok(true)
}

/// Archive or restore a card, and tell Bitrefill when it's one of theirs.
/// Says where the change reached: `bitrefill`, `later` (theirs, not told
/// yet) or `here` (a card typed in by hand).
async fn archive(state: &AppState, id: &str, archived: bool) -> Result<&'static str> {
    let keys = keys(state).await?;
    let mut saved = CardBox::load(&state.paths.cards())?;
    saved.set_archived(&keys.cards, id, archived)?;
    save_cards(state, &saved)?;
    let Some(card) = saved.get(&keys.cards, id).filter(|c| c.archive_unsent) else {
        return Ok("here");
    };
    if load_local(state, &keys).tokens.is_none() {
        return Ok("later");
    }
    let tools = tools(state, &keys).await;
    Ok(if send_archive(state, &keys, &tools, &card).await? { "bitrefill" } else { "later" })
}

/// What the card form sends.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CardEdit {
    /// `None`: a new card typed in by hand.
    pub id: Option<String>,
    pub name: String,
    pub value: Option<String>,
    pub currency: Option<String>,
    pub code: Option<String>,
    pub pin: Option<String>,
    pub link: Option<String>,
}

fn link_ok(link: &str) -> bool {
    link.len() <= 600 && link.starts_with("https://") && !link.chars().any(char::is_whitespace)
}

fn save_card(saved: &mut CardBox, key: &CardKey, edit: CardEdit) -> Result<Card> {
    if let Some(link) = edit.link.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        if !link_ok(link) {
            return Err(Error::Invalid("Links must start with https://".into()));
        }
    }
    let mut card = match &edit.id {
        Some(id) => saved.get(key, id).ok_or_else(|| Error::Invalid("That card is gone".into()))?,
        None => Card {
            id: Card::manual_id(),
            source: "manual".into(),
            added_at: now(),
            ..Card::default()
        },
    };
    card.name = edit.name;
    card.value = edit.value;
    card.currency = edit.currency.map(|c| c.trim().to_uppercase());
    card.code = edit.code;
    card.pin = edit.pin;
    card.link = edit.link;
    if card.code.as_deref().is_none_or(|c| c.trim().is_empty())
        && card.pin.as_deref().is_none_or(|p| p.trim().is_empty())
        && card.link.as_deref().is_none_or(|l| l.trim().is_empty())
    {
        return Err(Error::Invalid("Add the card's code or its link".into()));
    }
    let id = card.id.clone();
    saved.put(key, card)?;
    saved.get(key, &id).ok_or_else(|| Error::Invalid("That card couldn't be saved".into()))
}

// --- the wallet backup -------------------------------------------------------

/// The saved cards as they go into the backup: the sealed records, as they
/// are on disk. `None` for a wallet that has never had a card, so nothing
/// about its backup changes.
pub fn cards_for_backup(paths: &Paths) -> Option<Value> {
    if !paths.cards().exists() {
        return None;
    }
    CardBox::load(&paths.cards()).ok().map(|b| b.to_json())
}

/// Take the cards from a backup (a restore, or a linked device's changes).
pub fn cards_from_backup(paths: &Paths, list: &Value) -> Result<()> {
    if !list.is_array() {
        return Ok(());
    }
    let cards = CardBox::from_json(list);
    if CardBox::load(&paths.cards()).ok().as_ref() != Some(&cards) || !paths.cards().exists() {
        cards.save(&paths.cards())?;
    }
    Ok(())
}

// --- commands ----------------------------------------------------------------

#[tauri::command]
pub async fn spend_state(state: State<'_, AppState>) -> Result<SpendView> {
    view(&state).await
}

/// Open Bitrefill's sign-in page in the browser. On a computer the browser
/// comes back to a port on this machine and `spend://signed-in` follows; on
/// a phone it comes back through the app's link (`bitrefill_finish_sign_in`).
#[tauri::command]
pub async fn bitrefill_sign_in(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let endpoints = Endpoints::default();
    #[cfg(desktop)]
    let url = {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| Error::Invalid(format!("Couldn't start the sign-in ({e})")))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::Invalid(format!("Couldn't start the sign-in ({e})")))?
            .port();
        let url = begin_sign_in(&state, &endpoints, &format!("http://127.0.0.1:{port}/callback")).await?;
        let handle = app.clone();
        let task = tauri::async_runtime::spawn(async move {
            let state = handle.state::<AppState>();
            let result = match oauth::wait_for_browser(listener).await {
                Ok(target) => finish_sign_in(&state, &Endpoints::default(), &target).await.map(|_| ()),
                Err(e) => Err(e.into()),
            };
            let _ = handle.emit(
                "spend://signed-in",
                json!({ "ok": result.is_ok(), "error": result.err().map(|e| e.to_string()) }),
            );
        });
        // A sign-in started earlier is over: only the newest one counts.
        if let Some(old) = state.spend.waiting.lock().unwrap_or_else(|e| e.into_inner()).replace(task) {
            old.abort();
        }
        url
    };
    #[cfg(mobile)]
    let url = begin_sign_in(&state, &endpoints, oauth::APP_LINK).await?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| Error::Invalid(format!("Couldn't open the browser ({e})")))
}

#[tauri::command]
pub async fn bitrefill_finish_sign_in(state: State<'_, AppState>, url: String) -> Result<SpendView> {
    finish_sign_in(&state, &Endpoints::default(), &url).await
}

/// Sign out here and at Bitrefill. Saved cards stay.
#[tauri::command]
pub async fn bitrefill_sign_out(state: State<'_, AppState>) -> Result<SpendView> {
    let keys = keys(&state).await?;
    // The next sign-in may be another account, with other tools.
    *state.spend.tools.lock().await = None;
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(&state, &keys);
    if let (Some(client), Some(tokens)) = (local.client_id.clone(), local.tokens.take()) {
        oauth::revoke(&state.spend.http(), &Endpoints::default(), &client, &tokens).await;
    }
    local.login = None;
    save_local(&state, &keys, &local)?;
    Ok(view_of(&local))
}

#[tauri::command]
pub async fn bitrefill_search(state: State<'_, AppState>, query: SearchQuery) -> Result<Search> {
    let keys = keys(&state).await?;
    let answer = call(&state, &keys, "search-products", query.arguments()?).await?;
    Ok(bitrefill::read_search(&answer))
}

#[tauri::command]
pub async fn bitrefill_product(state: State<'_, AppState>, id: String) -> Result<Details> {
    let keys = keys(&state).await?;
    product(&state, &keys, &id).await
}

#[tauri::command]
pub async fn bitrefill_buy(state: State<'_, AppState>, product_id: String, value: String) -> Result<Order> {
    buy(&state, &product_id, &value).await
}

#[tauri::command]
pub async fn bitrefill_check(state: State<'_, AppState>, invoice_id: String) -> Result<Checked> {
    check(&state, &invoice_id).await
}

/// Stop tracking an order (one that failed, or that the user gave up on).
#[tauri::command]
pub async fn bitrefill_dismiss(state: State<'_, AppState>, invoice_id: String) -> Result<SpendView> {
    let keys = keys(&state).await?;
    let _gate = state.spend.gate.lock().await;
    let mut local = load_local(&state, &keys);
    local.orders.retain(|o| o.invoice_id != invoice_id);
    save_local(&state, &keys, &local)?;
    Ok(view_of(&local))
}

#[tauri::command]
pub async fn bitrefill_orders(state: State<'_, AppState>, cursor: Option<String>) -> Result<PastOrdersPage> {
    past_orders(&state, cursor).await
}

#[tauri::command]
pub async fn bitrefill_import_order(state: State<'_, AppState>, invoice_id: String) -> Result<Imported> {
    import_order(&state, &invoice_id).await
}

#[tauri::command]
pub async fn bitrefill_sync(state: State<'_, AppState>) -> Result<Imported> {
    sync(&state).await
}

#[tauri::command]
pub async fn cards(state: State<'_, AppState>) -> Result<Vec<Card>> {
    let keys = keys(&state).await?;
    Ok(CardBox::load(&state.paths.cards())?.cards(&keys.cards))
}

#[tauri::command]
pub async fn card_save(state: State<'_, AppState>, card: CardEdit) -> Result<Card> {
    let keys = keys(&state).await?;
    let mut saved = CardBox::load(&state.paths.cards())?;
    let card = save_card(&mut saved, &keys.cards, card)?;
    save_cards(&state, &saved)?;
    Ok(card)
}

#[tauri::command]
pub async fn card_archive(state: State<'_, AppState>, id: String, archived: bool) -> Result<&'static str> {
    archive(&state, &id, archived).await
}

#[tauri::command]
pub async fn card_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    let keys = keys(&state).await?;
    let mut saved = CardBox::load(&state.paths.cards())?;
    saved.delete(&keys.cards, &id)?;
    save_cards(&state, &saved)
}

/// Find the barcode in a picture the user picked. The picture comes as
/// brightness values (base64, one byte a pixel) and is only looked at here.
#[tauri::command]
pub async fn card_read_barcode(width: u32, height: u32, luma: String) -> Result<Option<sessions_spend::cards::Barcode>> {
    tokio::task::spawn_blocking(move || sessions_spend::barcode::read_base64(&luma, width as usize, height as usize))
        .await
        .map_err(|_| Error::Invalid("That picture couldn't be read".into()))
}

/// Keep the barcode read from a picture of the shop's page with a card,
/// or forget it (no kind and text).
#[tauri::command]
pub async fn card_set_barcode(state: State<'_, AppState>, id: String, kind: Option<String>, text: Option<String>) -> Result<()> {
    let barcode = match (kind, text) {
        (Some(kind), Some(text)) => Some(sessions_spend::cards::Barcode::checked(&kind, &text)?),
        _ => None,
    };
    let keys = keys(&state).await?;
    let mut saved = CardBox::load(&state.paths.cards())?;
    saved.set_barcode(&keys.cards, &id, barcode)?;
    save_cards(&state, &saved)
}

/// Open a saved card's own link in the browser: its main one, or one kept
/// among its details (`detail` is that detail's name). Only a link saved
/// on a card can be opened this way.
#[tauri::command]
pub async fn card_open_link(app: AppHandle, state: State<'_, AppState>, id: String, detail: Option<String>) -> Result<()> {
    let keys = keys(&state).await?;
    let link = CardBox::load(&state.paths.cards())?
        .get(&keys.cards, &id)
        .and_then(|c| match &detail {
            Some(name) => c.extra.get(name).cloned(),
            None => c.link,
        })
        .filter(|l| link_ok(l))
        .ok_or_else(|| Error::Invalid("This card has no link to open".into()))?;
    app.opener()
        .open_url(link, None::<&str>)
        .map_err(|e| Error::Invalid(format!("Couldn't open the browser ({e})")))
}

/// What the last few requests to Bitrefill looked like, with every value
/// left out: for working out a problem without sharing a code.
#[tauri::command]
pub async fn spend_diagnostics(app: AppHandle, state: State<'_, AppState>) -> Result<String> {
    let view = view(&state).await?;
    let saved = CardBox::load(&state.paths.cards()).map(|b| b.records.len()).unwrap_or(0);
    let mut out = format!(
        "Sessions Wallet {} ({})\nBitrefill: {}\nOrders under way: {}\nSaved card records: {saved}\n",
        app.package_info().version,
        crate::backup::DEVICE_KIND,
        if view.signed_in { "signed in" } else { "signed out" },
        view.orders.iter().map(|o| o.state.as_str()).collect::<Vec<_>>().join(", "),
    );
    // Each saved card's outline: what kind of thing it holds, never what.
    if let Ok(keys) = keys(&state).await {
        for (n, c) in CardBox::load(&state.paths.cards()).map(|b| b.cards(&keys.cards)).unwrap_or_default().iter().take(12).enumerate() {
            let order = c.order_id.as_deref().map(|id| format!("{} long, {}", id.len(), if bitrefill::order_id_ok(id) { "theirs" } else { "not an order id" }));
            out.push_str(&format!(
                "card {}: {}, code {}, pin {}, link {}, barcode {}, order id {}, archived {}{}, also: {}\n",
                n + 1,
                c.source,
                if c.code.is_some() { "yes" } else { "no" },
                if c.pin.is_some() { "yes" } else { "no" },
                if c.link.is_some() { "yes" } else { "no" },
                c.barcode.as_ref().map(|b| format!("{}, {} long", b.kind, b.text.chars().count())).unwrap_or_else(|| "none".into()),
                order.unwrap_or_else(|| "none".into()),
                if c.archived { "yes" } else { "no" },
                if c.archive_unsent { " (not sent)" } else { "" },
                c.extra.keys().cloned().collect::<Vec<_>>().join(", "),
            ));
        }
    }
    // What the account's tools take (names and limits; nothing personal).
    if view.signed_in {
        if let Ok(keys) = keys(&state).await {
            let tools = tools(&state, &keys).await;
            for name in ["list-invoices", "get-invoice-by-id", "update-order"] {
                let takes = mcp::tool_properties(&tools, name)
                    .map(|p| {
                        let brief: serde_json::Map<String, Value> = p
                            .iter()
                            .map(|(k, v)| {
                                let mut keep = serde_json::Map::new();
                                for f in ["type", "minimum", "maximum", "default", "enum", "format", "pattern"] {
                                    if let Some(x) = v.get(f) {
                                        keep.insert(f.into(), x.clone());
                                    }
                                }
                                (k.clone(), Value::Object(keep))
                            })
                            .collect();
                        Value::Object(brief).to_string()
                    })
                    .unwrap_or_else(|| "not offered".into());
                out.push_str(&format!("{name} takes: {takes}\n"));
            }
        }
    }
    {
        let notes = state.spend.notes.lock().unwrap_or_else(|e| e.into_inner());
        if notes.is_empty() {
            out.push_str("No requests yet this session.\n");
        }
        for line in notes.iter() {
            out.push_str(line);
            out.push('\n');
        }
    }
    // Freedomia: signed in or not, how many cards, and the last answers in
    // outline (names and kinds of things; no balances, addresses or cookies).
    if let Ok(f) = crate::freedomia::view(&state).await {
        out.push_str(&format!(
            "Freedomia: {}, {} cards, {} with a Lightning address, balances {}\n",
            if f.signed_in { "signed in" } else { "signed out" },
            f.cards.len(),
            f.cards.iter().filter(|c| c.address.is_some()).count(),
            if f.updated_at > 0 { "read" } else { "not read" },
        ));
    }
    for line in state.freedomia.notes() {
        out.push_str("Freedomia ");
        out.push_str(&line);
        out.push('\n');
    }
    for line in crate::hodlhodl::notes(&state).await {
        out.push_str(&line);
        out.push('\n');
    }
    // Bitcoin Well: what has been filled in, never what it says.
    if let Ok(w) = crate::bitcoinwell::view(&state).await {
        let filled = [&w.send_to, &w.question, &w.answer, &w.message].iter().filter(|x| x.is_some()).count();
        out.push_str(&format!(
            "Bitcoin Well: {}, e-Transfer details {filled} of 4, bank link {}\n",
            if w.set_up { "welltag saved" } else { "not set up" },
            if w.bank_link.is_some() { "yes" } else { "no" },
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::keystore::Seed;

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const LEGAL: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

    async fn wallet(phrase: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        state.create(Seed::from_phrase(phrase).unwrap(), "123456").await.unwrap();
        (dir, state)
    }

    fn typed(name: &str, code: &str) -> CardEdit {
        CardEdit { name: name.into(), value: Some("25".into()), currency: Some("cad".into()), code: Some(code.into()), ..Default::default() }
    }

    fn order(invoice: &str, state: &str, expires_at: u64) -> Order {
        Order {
            invoice_id: invoice.into(),
            product_id: "amazon_ca-canada".into(),
            name: "Amazon.ca Canada".into(),
            value: "50".into(),
            currency: "CAD".into(),
            bolt11: "lnbc1…".into(),
            created_at: now(),
            expires_at,
            state: state.into(),
        }
    }

    #[tokio::test]
    async fn the_sign_in_is_sealed_on_this_device() {
        let (_dir, s) = wallet(ABANDON).await;
        let k = keys(&s).await.unwrap();
        assert!(!view(&s).await.unwrap().signed_in);

        let mut local = load_local(&s, &k);
        local.client_id = Some("client-1".into());
        local.tokens = Some(oauth::Tokens { access: "ACCESS-SECRET".into(), refresh: Some("REFRESH-SECRET".into()), access_until: now() + 3600, issued_at: now() });
        local.orders.push(order("inv-1", "waiting", now() + 900));
        save_local(&s, &k, &local).unwrap();

        let on_disk = String::from_utf8_lossy(&std::fs::read(s.paths.spend_local()).unwrap()).to_string();
        for secret in ["ACCESS-SECRET", "REFRESH-SECRET", "client-1", "inv-1", "lnbc"] {
            assert!(!on_disk.contains(secret), "{secret} is readable in spend.bin");
        }
        let v = view(&s).await.unwrap();
        assert!(v.signed_in);
        assert_eq!(v.orders.len(), 1);
        // A fresh token is used as it is: no request is made.
        assert_eq!(token(&s, &k, &Endpoints::default(), false).await.unwrap(), "ACCESS-SECRET");

        // Locked: nothing is readable or doable.
        s.lock().await;
        assert!(view(&s).await.is_err());
        assert!(keys(&s).await.is_err());

        // Another wallet on the same files reads nothing (and isn't signed in).
        let (_d2, other) = wallet(LEGAL).await;
        std::fs::copy(s.paths.spend_local(), other.paths.spend_local()).unwrap();
        assert!(!view(&other).await.unwrap().signed_in);
    }

    #[tokio::test]
    async fn archiving_while_signed_out_waits_to_tell_bitrefill() {
        let (_dir, s) = wallet(ABANDON).await;
        let k = keys(&s).await.unwrap();
        let mut saved = CardBox::default();
        let typed_in = save_card(&mut saved, &k.cards, typed("Corner Coffee", "ABCD-1234")).unwrap();
        let bought = Card {
            id: Card::bitrefill_id("65a1b2c3d4e5f60718293a4b"),
            source: "bitrefill".into(),
            order_id: Some("65a1b2c3d4e5f60718293a4b".into()),
            name: "Grocer".into(),
            code: Some("X".into()),
            added_at: 1,
            ..Card::default()
        };
        saved.put(&k.cards, bought.clone()).unwrap();
        save_cards(&s, &saved).unwrap();
        // No sign-in: nothing is sent anywhere, and the change is remembered as unsent.
        assert_eq!(archive(&s, &typed_in.id, true).await.unwrap(), "here");
        assert_eq!(archive(&s, &bought.id, true).await.unwrap(), "later");
        let back = CardBox::load(&s.paths.cards()).unwrap();
        let card = back.get(&k.cards, &bought.id).unwrap();
        assert!(card.archived && card.archive_unsent);
        assert!(back.get(&k.cards, &typed_in.id).unwrap().archived);
        // Without the tool on offer, nothing is sent either.
        assert!(!send_archive(&s, &k, &[], &card).await.unwrap());
        assert!(archive(&s, "bf-missing", true).await.is_err());
    }

    #[tokio::test]
    async fn typing_in_archiving_and_deleting_a_card() {
        let (_dir, s) = wallet(ABANDON).await;
        let k = keys(&s).await.unwrap();
        let mut saved = CardBox::default();
        let c = save_card(&mut saved, &k.cards, typed(" Corner Coffee ", "ABCD-1234")).unwrap();
        assert_eq!((c.name.as_str(), c.source.as_str(), c.currency.as_deref()), ("Corner Coffee", "manual", Some("CAD")));
        // Editing keeps what the form doesn't know about.
        let edited = save_card(&mut saved, &k.cards, CardEdit { id: Some(c.id.clone()), pin: Some("99".into()), ..typed("Corner Coffee", "ABCD-1234") }).unwrap();
        assert_eq!((edited.id.as_str(), edited.pin.as_deref(), edited.added_at), (c.id.as_str(), Some("99"), c.added_at));
        assert_eq!(saved.records.len(), 1);

        // A card needs something to redeem, and links must be https.
        assert!(save_card(&mut saved, &k.cards, CardEdit { name: "Empty".into(), ..Default::default() }).is_err());
        for bad in ["http://shop.example/card", "javascript:alert(1)", "https://shop.example/a b", "file:///etc/passwd"] {
            let e = CardEdit { name: "Shop".into(), link: Some(bad.into()), ..Default::default() };
            assert!(save_card(&mut saved, &k.cards, e).is_err(), "{bad}");
        }
        let linked = save_card(&mut saved, &k.cards, CardEdit { name: "Shop".into(), link: Some("https://shop.example/card/abc".into()), ..Default::default() }).unwrap();
        assert_eq!(linked.link.as_deref(), Some("https://shop.example/card/abc"));
        assert!(save_card(&mut saved, &k.cards, CardEdit { id: Some("m-missing".into()), ..typed("x", "y") }).is_err());

        save_cards(&s, &saved).unwrap();
        let back = CardBox::load(&s.paths.cards()).unwrap();
        assert_eq!(back.cards(&k.cards).len(), 2);
        let on_disk = std::fs::read_to_string(s.paths.cards()).unwrap();
        assert!(!on_disk.contains("ABCD-1234") && !on_disk.contains("Corner") && !on_disk.contains("shop.example"));
    }

    #[tokio::test]
    async fn a_delivered_order_becomes_a_card_once() {
        let (_dir, s) = wallet(ABANDON).await;
        let k = keys(&s).await.unwrap();
        let mut local = Local { orders: vec![order("inv-1", "waiting", now() + 900)], ..Default::default() };
        let invoice = |status: &str, delivery: &str, delivered: bool| {
            let orders = if delivered {
                json!([{ "id": "ord-1", "status": "delivered", "product": { "name": "Amazon.ca Canada", "currency": "CAD" }, "package_value": "50",
                    "redemption_info": { "code": "AQ8Z-KXYWPM-77HB" } }])
            } else {
                json!([])
            };
            bitrefill::read_invoice(&json!({ "invoice_id": "inv-1", "invoice_status": status, "orders_delivery_status": delivery, "orders": orders }), now()).unwrap()
        };

        // Not paid yet: still waiting. Paid: says so. Delivered: a card, and the order is done.
        let c = settle(&s, &k, &mut local, "inv-1", invoice("unpaid", "not_delivered", false)).unwrap();
        assert_eq!((c.progress, c.order.as_ref().map(|o| o.state.as_str())), (Progress::Waiting, Some("waiting")));
        let c = settle(&s, &k, &mut local, "inv-1", invoice("payment_confirmed", "not_delivered", false)).unwrap();
        assert_eq!(c.order.as_ref().map(|o| o.state.as_str()), Some("paid"));
        assert!(!s.paths.cards().exists());
        let c = settle(&s, &k, &mut local, "inv-1", invoice("complete", "all_delivered", true)).unwrap();
        assert_eq!((c.progress, c.order.is_none(), c.cards.len()), (Progress::Delivered, true, 1));
        assert_eq!(c.cards[0].code.as_deref(), Some("AQ8Z-KXYWPM-77HB"));
        assert!(local.orders.is_empty());
        // Asked again (two devices, or a second look): the same card, not another.
        let c = settle(&s, &k, &mut local, "inv-1", invoice("complete", "all_delivered", true)).unwrap();
        assert_eq!(c.cards.len(), 1);
        assert_eq!(CardBox::load(&s.paths.cards()).unwrap().records.len(), 1);

        // A deleted card isn't brought back by the same order.
        let mut saved = CardBox::load(&s.paths.cards()).unwrap();
        saved.delete(&k.cards, "bf-ord-1").unwrap();
        save_cards(&s, &saved).unwrap();
        let c = settle(&s, &k, &mut local, "inv-1", invoice("complete", "all_delivered", true)).unwrap();
        assert!(c.cards.is_empty());
        assert!(CardBox::load(&s.paths.cards()).unwrap().cards(&k.cards).is_empty());
    }

    #[tokio::test]
    async fn unpaid_orders_lapse_and_failed_ones_stay_until_dismissed() {
        let (_dir, s) = wallet(ABANDON).await;
        let k = keys(&s).await.unwrap();
        let unpaid = || bitrefill::read_invoice(&json!({ "invoice_id": "i", "invoice_status": "unpaid", "orders": [] }), now()).unwrap();
        let mut local = Local { orders: vec![order("fresh", "waiting", now() + 60), order("lapsed", "waiting", now() - UNPAID_GRACE_SECS - 5)], ..Default::default() };
        assert!(settle(&s, &k, &mut local, "fresh", unpaid()).unwrap().order.is_some());
        assert!(settle(&s, &k, &mut local, "lapsed", unpaid()).unwrap().order.is_none());
        assert_eq!(local.orders.len(), 1);

        let failed = bitrefill::read_invoice(&json!({ "invoice_id": "i", "invoice_status": "denied", "orders": [] }), now()).unwrap();
        let c = settle(&s, &k, &mut local, "fresh", failed).unwrap();
        assert_eq!((c.progress, c.order.map(|o| o.state)), (Progress::Failed, Some("failed".to_string())));
        let held = bitrefill::read_invoice(&json!({ "invoice_id": "i", "invoice_status": "blocked", "orders": [] }), now()).unwrap();
        assert_eq!(settle(&s, &k, &mut local, "fresh", held).unwrap().order.map(|o| o.state), Some("onHold".to_string()));
        // An order this device never made (checked from a card's details, say): nothing to track.
        let c = settle(&s, &k, &mut local, "unknown", unpaid()).unwrap();
        assert!(c.order.is_none());
        assert_eq!(local.orders.len(), 1);
    }

    #[tokio::test]
    async fn cards_travel_in_the_backup_and_restore_on_another_device() {
        let (_dir, a) = wallet(ABANDON).await;
        // A wallet that has never had a card: its backup is as it always was.
        let before = crate::backup::gather(&a).await.unwrap();
        assert!(before.pointer("/layouts/spend").is_none());
        assert!(cards_for_backup(&a.paths).is_none());

        let k = keys(&a).await.unwrap();
        let mut saved = CardBox::default();
        save_card(&mut saved, &k.cards, typed("Corner Coffee", "ABCD-1234")).unwrap();
        save_cards(&a, &saved).unwrap();
        assert!(a.backup.status().pending);

        let data = crate::backup::gather(&a).await.unwrap();
        let list = data.pointer("/layouts/spend/cards").unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        // Sealed even inside the (encrypted) backup, so the copy each device
        // keeps of the last backup doesn't hold codes in the clear either.
        assert!(!data.to_string().contains("ABCD-1234") && !data.to_string().contains("Corner"));
        // Nothing changed: the backup's content is the same next time.
        assert_eq!(crate::backup::gather(&a).await.unwrap(), data);

        // The same phrase on another device: restoring brings the card back.
        let (_dir_b, b) = wallet(ABANDON).await;
        let snap = sessions_backup::state::Snapshot { version: 7, created_at: 1_800_000_000, data: data.clone() };
        crate::backup::apply(&b, &snap).await.unwrap();
        let kb = keys(&b).await.unwrap();
        let restored = CardBox::load(&b.paths.cards()).unwrap().cards(&kb.cards);
        assert_eq!(restored.len(), 1);
        assert_eq!((restored[0].name.as_str(), restored[0].code.as_deref()), ("Corner Coffee", Some("ABCD-1234")));
        assert_eq!(crate::backup::gather(&b).await.unwrap().pointer("/layouts/spend/cards"), Some(list));

        // A backup from a version without cards leaves this device's alone.
        let snap = sessions_backup::state::Snapshot { version: 8, created_at: 1_800_000_100, data: before };
        crate::backup::apply(&b, &snap).await.unwrap();
        assert_eq!(CardBox::load(&b.paths.cards()).unwrap().cards(&kb.cards).len(), 1);
    }

    #[tokio::test]
    async fn linked_devices_merge_cards_one_by_one() {
        let (_dir, a) = wallet(ABANDON).await;
        let k = keys(&a).await.unwrap();
        let record = |name: &str, code: &str| {
            let mut one = CardBox::default();
            let card = save_card(&mut one, &k.cards, typed(name, code)).unwrap();
            (card.id, one.to_json())
        };
        let (shared_id, shared) = record("Shared", "S-1");
        let (_, phone_only) = record("Phone", "P-1");
        let (_, desktop_only) = record("Desktop", "D-1");
        let list = |parts: &[&Value]| Value::Array(parts.iter().flat_map(|p| p.as_array().unwrap().clone()).collect());
        let wrap = |cards: Value| json!({ "layouts": { "spend": { "cards": cards } } });

        // Both started from one shared card; each added one; the phone deleted the shared one.
        let base = wrap(list(&[&shared]));
        let phone = wrap(list(&[&phone_only]));
        let desktop = wrap(list(&[&shared, &desktop_only]));
        let merged = sessions_backup::merge::merge(Some(&base), &phone, &desktop);
        cards_from_backup(&a.paths, merged.pointer("/layouts/spend/cards").unwrap()).unwrap();
        let cards = CardBox::load(&a.paths.cards()).unwrap();
        let mut names: Vec<String> = cards.cards(&k.cards).into_iter().map(|c| c.name).collect();
        names.sort();
        assert_eq!(names, ["Desktop", "Phone"]);
        assert!(!cards.has(&shared_id));
    }

    #[test]
    fn product_ids_and_links_are_checked() {
        for ok in ["amazon_ca-canada", "esso-and-mobil-canada", "esim-france", "a.b_c-1"] {
            assert!(product_id_ok(ok), "{ok}");
        }
        for bad in ["", "a b", "a/b", "../x", "x?y=1", &"x".repeat(121)] {
            assert!(!product_id_ok(bad), "{bad}");
        }
        assert!(link_ok("https://www.bitrefill.com/order/abc#token"));
        assert!(!link_ok("http://www.bitrefill.com/"));
        assert!(!link_ok(&format!("https://x/{}", "a".repeat(600))));
    }
}
