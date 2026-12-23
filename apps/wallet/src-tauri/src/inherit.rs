//! Inheritance vaults in the app (since 0.1.98): the timer as the owner and
//! the heir see it, the owner's reset, the heir's claim, key checks and
//! reminders.
//!
//! The vault itself is an ordinary vault account whose descriptor carries a
//! timer (`rail_onchain::multisig::Policy::Decaying`): the owner's phone,
//! the owner's hardware wallet and the heir, any two of them at any time,
//! and the heir's key alone once a coin has sat for the timer's length.
//! Everything here is worked out from the chain as this device has read it:
//! there is no server and no shared clock.
//!
//! What lives only on this device (`inherit.json`, never in the backup):
//! when the heir's key was last checked, and the heir's own reminder switch.

use std::collections::BTreeMap;

use rail_onchain::inherit::TimerStatus;
use rail_onchain::multisig::{self, MultisigConfig};
use serde::{Deserialize, Serialize};
use sessions_core::types::SendQuote;
use sessions_core::{AccountId, Error, FeePriority, Method, Payment, Rail, Result};
use sessions_group::msg::{KeyCheck, WalletMsg};
use tauri::{AppHandle, State};

use crate::config::{AccountSpec, KeySource, VaultKey};
use crate::group::{self, GroupVault};
use crate::state::AppState;

/// Blocks in a day, near enough (Bitcoin aims for one every ten minutes).
const DAY: u32 = 144;
/// A key check is asked for this often, and at each reset.
const CHECK_EVERY_SECS: u64 = 90 * 24 * 3600;
/// A backup test counts as "just now" for this long.
const TEST_FRESH_SECS: u64 = 15 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Owner,
    Heir,
}

/// Which of the vault's people this device is: the heir when this phone's
/// own key is the vault's last one, the owner otherwise.
pub(crate) fn role_of(keys: &[VaultKey]) -> Role {
    match keys.last().map(|k| &k.source) {
        Some(KeySource::Phone { .. }) => Role::Heir,
        _ => Role::Owner,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Local {
    /// Unix seconds of the heir's last key check that passed.
    #[serde(default)]
    last_checked: Option<u64>,
    /// Heir: tell me a while before the vault unlocks. Off unless turned on.
    #[serde(default)]
    heads_up: bool,
    /// Heir: the owner is no longer in the vault's group (they left it).
    #[serde(default)]
    owner_left: bool,
    /// Owner: the heir is no longer in the vault's group (they left it).
    #[serde(default)]
    heir_left: bool,
    /// Owner: the vault's hardware wallet has been shown the vault from this
    /// phone (registered on it, or it has signed for it).
    #[serde(default)]
    device_shown: bool,
}

fn path(state: &AppState) -> std::path::PathBuf {
    state.paths.root.join("inherit.json")
}

fn load(state: &AppState) -> BTreeMap<String, Local> {
    std::fs::read(path(state))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, all: &BTreeMap<String, Local>) -> Result<()> {
    let bytes = serde_json::to_vec(all).map_err(|e| Error::Storage(e.to_string()))?;
    std::fs::write(path(state), bytes).map_err(|e| Error::Storage(e.to_string()))
}

fn update(state: &AppState, account: &str, f: impl FnOnce(&mut Local)) -> Result<()> {
    let mut all = load(state);
    f(all.entry(account.to_string()).or_default());
    save(state, &all)
}

/// When the owner is reminded to reset, as blocks left on the first coin:
/// 90, 30 and 7 days, each shortened to fit a short timer (a half, a
/// quarter and a tenth of it at most).
pub(crate) fn owner_reminders(blocks: u16) -> [u32; 3] {
    let t = u32::from(blocks);
    [(90 * DAY).min(t / 2), (30 * DAY).min(t / 4), (7 * DAY).min(t / 10)]
}

/// The heir's optional heads-up: 30 days, or a quarter of a short timer.
pub(crate) fn heir_heads_up(blocks: u16) -> u32 {
    (30 * DAY).min(u32::from(blocks) / 4)
}

/// A reset moves the coins that are past the first reminder: the ones the
/// owner has been reminded about, and any that soon would be.
pub(crate) fn reset_within(blocks: u16) -> u32 {
    owner_reminders(blocks)[0]
}

/// "about 3 months", "about 5 days", "about 2 hours": blocks as time.
pub(crate) fn about(blocks: u32) -> String {
    let minutes = u64::from(blocks) * 10;
    let day = 24 * 60;
    let (n, unit) = match minutes {
        0 => return "any moment".into(),
        m if m < 120 => (m, "minute"),
        m if m < 2 * day => (m / 60, "hour"),
        m if m < 60 * day => (m / day, "day"),
        // A month as a twelfth of a year.
        m => ((m as f64 / (day as f64 * 365.0 / 12.0)).round() as u64, "month"),
    };
    format!("about {n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// An inheritance vault as its screen shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InheritView {
    pub account: String,
    pub role: Role,
    /// The timer's length in blocks, and whether it is one of the short
    /// lengths meant for testing.
    pub blocks: u16,
    pub testing: bool,
    pub timer: TimerStatus,
    /// Estimated Unix time of the first unlock (ten minutes a block).
    pub unlocks_about: Option<u64>,
    pub owner_name: String,
    pub heir_name: String,
    /// The group this vault is run with, when it is on this device.
    pub group_id: Option<String>,
    /// When the heir's key was last checked, as far as this device knows.
    pub last_checked: Option<u64>,
    /// Heir: a key check is due (three months on, or the owner has reset).
    pub check_due: bool,
    /// Owner: coins a reset would move now, and what they hold.
    pub reset_coins: usize,
    pub reset_sat: u64,
    /// Owner: blocks left at which this device reminds, largest first.
    pub reminders: [u32; 3],
    /// Heir: the optional heads-up, and whether it is on.
    pub heads_up_blocks: u32,
    pub heads_up: bool,
}

struct Found {
    config: MultisigConfig,
    keys: Vec<VaultKey>,
    blocks: u16,
    account: std::sync::Arc<rail_onchain::OnchainAccount>,
    network: sessions_core::Network,
    /// The account's name and its receive descriptor as stored.
    name: String,
    external: String,
}

async fn find(state: &AppState, account: &AccountId) -> Result<Found> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let spec = crate::vault::find(&u.config, account)?;
    let (config, keys) = crate::vault::vault_keys(spec, u.config.network, &crate::vault::our_fingerprint(u)?)?;
    let blocks = config
        .policy
        .timer_blocks()
        .ok_or_else(|| Error::Invalid("That isn't an inheritance vault".into()))?;
    let account = u
        .onchain
        .get(account)
        .cloned()
        .ok_or_else(|| Error::Invalid("That vault isn't open on this device".into()))?;
    let external = match spec {
        AccountSpec::Multisig { descriptors, .. } => descriptors.external.clone(),
        _ => String::new(),
    };
    Ok(Found { config, keys, blocks, account, network: u.config.network, name: spec.name().to_string(), external })
}

fn name_of(key: Option<&VaultKey>, fallback: &str) -> String {
    key.and_then(|k| k.holder.as_ref())
        .and_then(|h| h.name.as_deref())
        // A heir who joined before 0.1.103 has the owner saved under his
        // phone key's label ("Ben's phone").
        .map(|n| group::person_of(n).to_string())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| fallback.into())
}

fn view_of(state: &AppState, id: &AccountId, f: &Found, timer: TimerStatus, reset_asked: Option<u64>, now: u64) -> InheritView {
    let local = load(state).get(&id.0).cloned().unwrap_or_default();
    let role = role_of(&f.keys);
    let within = reset_within(f.blocks);
    let due: Vec<_> = timer
        .coins
        .iter()
        .filter(|c| c.unlocks_at.is_some_and(|h| h.saturating_sub(timer.tip.saturating_add(1)) <= within))
        .collect();
    let stale = local
        .last_checked
        .is_none_or(|at| now.saturating_sub(at) > CHECK_EVERY_SECS || reset_asked.is_some_and(|r| r > at));
    InheritView {
        account: id.0.clone(),
        role,
        blocks: f.blocks,
        testing: group::TEST_TIMERS.contains(&f.blocks),
        unlocks_about: timer.blocks_left.map(|b| now + u64::from(b) * 600),
        owner_name: name_of(f.keys.first(), "The owner"),
        heir_name: name_of(f.keys.last(), "Your heir"),
        group_id: group::vault_for_account(state, &id.0).map(|v| v.group_id),
        last_checked: local.last_checked,
        check_due: role == Role::Heir && stale,
        reset_coins: due.len(),
        reset_sat: due.iter().map(|c| c.sats).sum(),
        reminders: owner_reminders(f.blocks),
        heads_up_blocks: heir_heads_up(f.blocks),
        heads_up: local.heads_up,
        timer,
    }
}

async fn timer(f: &Found) -> Result<TimerStatus> {
    f.account
        .timer_status()
        .await
        .ok_or_else(|| Error::Invalid("That isn't an inheritance vault".into()))
}

/// The vault's timer and what there is to do about it.
#[tauri::command]
pub async fn inherit_view(state: State<'_, AppState>, account: AccountId) -> Result<InheritView> {
    state.check_screen()?;
    let f = find(&state, &account).await?;
    let t = timer(&f).await?;
    let asked = RESET_ASKED.lock().unwrap_or_else(|e| e.into_inner()).get(&account.0).copied();
    Ok(view_of(&state, &account, &f, t, asked, crate::group_join::now()))
}

/// Every inheritance vault here and our part in it, for the home screen:
/// an heir's vault isn't their money until it unlocks.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InheritRole {
    pub account: String,
    pub role: Role,
    pub unlocked_sat: u64,
    pub owner_name: String,
    pub heir_name: String,
    pub total_sat: u64,
    /// The timer's length, what is left on the first coin, and its unlock block.
    pub blocks: u16,
    pub blocks_left: Option<u32>,
    pub earliest_unlock: Option<u32>,
    /// Owner: how pressing a reset is. 0: plenty of time; 1: inside the
    /// first reminder; 2: inside the last one, or already unlocked.
    pub level: u8,
    /// Owner: the hardware wallet that hasn't been shown this vault yet.
    pub needs_device: Option<String>,
    /// A reminder that has come due and hasn't been shown: the app shows it
    /// itself when it is opened, then calls `inherit_seen`.
    pub notice: Option<DueNotice>,
    /// Heir: the owner has left the vault's group.
    pub owner_left: bool,
    /// Owner: the heir has left the vault's group, so their app no longer
    /// has the vault. Nothing on the chain changes.
    pub heir_left: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DueNotice {
    pub key: String,
    pub title: String,
    pub body: String,
}

/// Owner: how pressing a reset is (see [`InheritRole::level`]).
pub(crate) fn level(left: Option<u32>, reminders: &[u32; 3]) -> u8 {
    match left {
        None => 0,
        Some(l) if l == 0 || l <= reminders[2] => 2,
        Some(l) if l <= reminders[0] => 1,
        Some(_) => 0,
    }
}

/// The other person is no longer in the group. An empty list is no answer
/// (the group couldn't be read), so it never counts as having left.
fn has_left(members: &[String], other: &str) -> bool {
    !members.is_empty() && !members.iter().any(|m| m == other)
}

/// The hardware wallets that must be shown an inheritance vault before they
/// can check or sign its payments.
pub(crate) fn learns_the_vault(device: &str) -> bool {
    let d = device.to_lowercase().replace(' ', "");
    ["ledger", "bitbox", "jade", "sessionssigner"].iter().any(|k| d.contains(k))
}

/// Owner: the vault's hardware wallet, when it hasn't been shown the vault
/// from this phone yet. A Ledger can't sign until this phone has registered
/// the vault on it, and that is on record. For the others we go by our own
/// note, made when the device registers the vault or signs for it.
fn needs_device(state: &AppState, f: &Found, shown: bool) -> Option<String> {
    let device = f.keys.iter().find_map(|k| match &k.source {
        KeySource::Device { device } => Some(device.clone()),
        _ => None,
    })?;
    if !learns_the_vault(&device) {
        return None;
    }
    let known = if device.to_lowercase().contains("ledger") { crate::ledger::vault_registered(state, &f.external) } else { shown };
    (!known).then_some(device)
}

#[tauri::command]
pub async fn inherit_roles(state: State<'_, AppState>) -> Result<Vec<InheritRole>> {
    state.check_screen()?;
    let ids = vault_ids(&state).await?;
    let mut out = Vec::new();
    for id in ids {
        let Ok(f) = find(&state, &id).await else { continue };
        let Ok(t) = timer(&f).await else { continue };
        let role = role_of(&f.keys);
        let local = load(&state).get(&id.0).cloned().unwrap_or_default();
        let v = view_of(&state, &id, &f, t, None, crate::group_join::now());
        let notice = due_notice(role, &v, &f.name)
            .filter(|(key, _, _)| !group::noticed(&state, key))
            .map(|(key, title, body)| DueNotice { key, title, body });
        out.push(InheritRole {
            account: id.0.clone(),
            role,
            unlocked_sat: v.timer.unlocked_sat,
            total_sat: v.timer.total_sat,
            blocks: f.blocks,
            blocks_left: v.timer.blocks_left,
            earliest_unlock: v.timer.earliest_unlock,
            level: if role == Role::Owner { level(v.timer.blocks_left, &v.reminders) } else { 0 },
            needs_device: if role == Role::Owner { needs_device(&state, &f, local.device_shown) } else { None },
            notice,
            owner_left: role == Role::Heir && local.owner_left,
            heir_left: role == Role::Owner && local.heir_left,
            owner_name: v.owner_name,
            heir_name: v.heir_name,
        });
    }
    Ok(out)
}

/// The app has shown this reminder (or this question) itself. True the first
/// time, so the same thing isn't shown twice, here or as a notification.
#[tauri::command]
pub async fn inherit_seen(state: State<'_, AppState>, key: String) -> Result<bool> {
    state.check_screen()?;
    if !key.starts_with("inh:") || key.len() > 200 {
        return Err(Error::Invalid("That isn't a vault reminder".into()));
    }
    Ok(group::first_notice(&state, &key))
}

/// The accounts that are inheritance vaults (told by their descriptor).
async fn vault_ids(state: &AppState) -> Result<Vec<AccountId>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.config
        .accounts
        .iter()
        .filter_map(|a| match a {
            AccountSpec::Multisig { id, descriptors, .. } if rail_onchain::inherit::timer_of(&descriptors.external).is_some() => Some(id.clone()),
            _ => None,
        })
        .collect())
}

/// Owner: the reset, ready for its second signature. Coins past the first
/// reminder move to a fresh address of this same vault (`all`: every
/// confirmed coin), which starts their timer again.
#[tauri::command]
pub async fn inherit_reset(state: State<'_, AppState>, account: AccountId, all: bool, fee: FeePriority) -> Result<SendQuote> {
    state.check_screen()?;
    let f = find(&state, &account).await?;
    if role_of(&f.keys) != Role::Owner {
        return Err(Error::Invalid("Only the vault's owner resets its timer".into()));
    }
    let within = if all { None } else { Some(reset_within(f.blocks)) };
    f.account.prepare_reset(within, fee).await
}

/// Where the heir's claim goes: an account of this wallet, or an address.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimTo {
    #[serde(default)]
    pub account: Option<AccountId>,
    #[serde(default)]
    pub address: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimQuote {
    pub quote: SendQuote,
    pub address: String,
}

/// Heir: everything that has unlocked, to an account here or an address,
/// signed by this phone's key alone. Refused while nothing has unlocked
/// (the wallet checks each coin's age itself, see `rail_onchain::inherit`).
#[tauri::command]
pub async fn inherit_claim_prepare(state: State<'_, AppState>, account: AccountId, to: ClaimTo, fee: FeePriority) -> Result<ClaimQuote> {
    state.check_screen()?;
    let f = find(&state, &account).await?;
    if role_of(&f.keys) != Role::Heir {
        return Err(Error::Invalid("Only the heir's key can move funds this way".into()));
    }
    let address = match (to.account, to.address) {
        (Some(into), _) => {
            if into == account {
                return Err(Error::Invalid("Pick an account other than the vault itself".into()));
            }
            let wallet = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.wallet.clone();
            let target = wallet.receive(&into, Method::BitcoinAddress, None, Some("From the inheritance vault".into())).await?;
            match sessions_core::parse::parse(&target.request)? {
                sessions_core::PaymentRequest::BitcoinAddress { address, .. } => address,
                _ => return Err(Error::Invalid("That account can't receive on-chain".into())),
            }
        }
        (None, Some(a)) if !a.trim().is_empty() => match sessions_core::parse::parse(a.trim())? {
            sessions_core::PaymentRequest::BitcoinAddress { address, .. } => address,
            _ => return Err(Error::Invalid("That isn't a bitcoin address".into())),
        },
        _ => return Err(Error::Invalid("Choose where the funds should go".into())),
    };
    let quote = f.account.prepare_claim(&address, fee).await?;
    Ok(ClaimQuote { quote, address })
}

/// Heir: send the claim that was just shown.
#[tauri::command]
pub async fn inherit_claim_send(state: State<'_, AppState>, account: AccountId, quote: SendQuote) -> Result<Payment> {
    state.check_screen()?;
    let f = find(&state, &account).await?;
    if role_of(&f.keys) != Role::Heir || quote.account != account || quote.needs_signature.is_some() {
        return Err(Error::Invalid("That isn't a claim from this vault".into()));
    }
    let paid = f.account.send(quote, None).await?;
    state.backup.touch();
    Ok(paid)
}

/// Heir: the backup test on this phone has just passed, so say so. The
/// phone's key in the vault comes from the same recovery phrase the test
/// found in the backup. The owner's app shows the date; it is this app's
/// word, not a proof.
#[tauri::command]
pub async fn inherit_report_check(app: AppHandle, state: State<'_, AppState>, account: AccountId) -> Result<InheritView> {
    state.check_screen()?;
    let f = find(&state, &account).await?;
    if role_of(&f.keys) != Role::Heir {
        return Err(Error::Invalid("The key check is the heir's".into()));
    }
    let now = crate::group_join::now();
    let tested = state.backup.status().last_tested_at;
    if tested.is_none_or(|at| now.saturating_sub(at) > TEST_FRESH_SECS) {
        return Err(Error::Invalid("Test your backup first: the key check is that test passing".into()));
    }
    update(&state, &account.0, |l| l.last_checked = Some(now))?;
    // Telling the owner needs the group; the check itself stands without it.
    if let Some(v) = group::vault_for_account(&state, &account.0) {
        let hash = vault_hash(&v, &f.config)?;
        let _ = group::noted(
            "telling the owner the key was checked",
            group::send(&app, &v.group_id, &WalletMsg::KeyCheck(KeyCheck { vault: hash, method: "passkey".into() })).await,
        );
    }
    let t = timer(&f).await?;
    Ok(view_of(&state, &account, &f, t, None, now))
}

/// Heir: the optional heads-up before the vault unlocks.
#[tauri::command]
pub async fn inherit_set_heads_up(state: State<'_, AppState>, account: AccountId, on: bool) -> Result<()> {
    state.check_screen()?;
    find(&state, &account).await?;
    update(&state, &account.0, |l| l.heads_up = on)
}

/// Owner: the vault's hardware wallet has now been shown the vault (it
/// registered it, showed its address, or signed for it). Anything that isn't
/// an inheritance vault is left alone, so the screens can call this freely.
#[tauri::command]
pub async fn inherit_device_shown(state: State<'_, AppState>, account: AccountId) -> Result<()> {
    state.check_screen()?;
    if find(&state, &account).await.is_err() {
        return Ok(());
    }
    if load(&state).get(&account.0).is_some_and(|l| l.device_shown) {
        return Ok(());
    }
    update(&state, &account.0, |l| l.device_shown = true)
}

fn vault_hash(v: &GroupVault, config: &MultisigConfig) -> Result<String> {
    match &v.hash {
        Some(h) => Ok(h.clone()),
        None => Ok(sessions_group::setup::descriptor_hash(&config.descriptor_with_checksum()?)),
    }
}

/// When the owner last asked for a reset, per vault account, as read from
/// the group's messages by the pump (kept in memory: it only brings a key
/// check forward).
static RESET_ASKED: std::sync::Mutex<BTreeMap<String, u64>> = std::sync::Mutex::new(BTreeMap::new());

/// A payment that goes nowhere but back into the vault is a reset.
fn is_reset(config: &MultisigConfig, psbt: &str, network: sessions_core::Network) -> bool {
    use std::str::FromStr;
    bitcoin::Psbt::from_str(psbt.trim())
        .ok()
        .and_then(|p| multisig::destinations(config, &p, network).ok())
        .is_some_and(|d| d.is_empty())
}

/// What the lock screen shows in place of a vault reminder.
const PUBLIC_TITLE: &str = "A vault needs you";

/// Post a reminder, and count it as given only once it has really been
/// shown. Until 0.1.99 it was marked first, so one that came due while the
/// app was on screen (Android posts nothing then) was used up unseen. The
/// app shows a due reminder itself when it is open (`InheritRole::notice`).
fn notify(state: &AppState, key: &str, title: &str, body: &str) {
    if group::noticed(state, key) {
        return;
    }
    // The phone showed the scheduled copy while the wallet was closed.
    let shown = tauri_plugin_alerts::was_shown(key)
        || (state.alerts.settings().notify && tauri_plugin_alerts::post(&tauri_plugin_alerts::Notice { key, title, body, public_title: PUBLIC_TITLE }));
    if shown {
        group::first_notice(state, key);
    }
}

/// Reminders still ahead, as (key, title, body, blocks from now), for the
/// phone to show by itself at about the right time even if the wallet is
/// closed or locked then. Keys match [`due_notice`], so one that the phone
/// has shown isn't posted again by the wallet.
fn upcoming(role: Role, v: &InheritView, name: &str) -> Vec<(String, String, String, u32)> {
    let (Some(unlock), Some(left)) = (v.timer.earliest_unlock, v.timer.blocks_left) else { return Vec::new() };
    if left == 0 {
        return Vec::new();
    }
    let key = |what: &str| format!("inh:{}:{unlock}:{what}", v.account);
    let mut out = Vec::new();
    match role {
        Role::Owner => {
            for (i, at) in v.reminders.iter().enumerate() {
                if *at > 0 && left > *at {
                    out.push((
                        key(&i.to_string()),
                        format!("{name}: reset the timer"),
                        format!("{} can claim in {}. Reset the timer to start the count again.", v.heir_name, about(*at)),
                        left - *at,
                    ));
                }
            }
            out.push((
                key("now"),
                format!("{name}: reset the timer"),
                format!("{} may now be able to move what has unlocked. Reset the timer to start the count again.", v.heir_name),
                left,
            ));
        }
        Role::Heir => {
            if v.heads_up && left > v.heads_up_blocks {
                out.push((
                    key("soon"),
                    format!("{name} opens for you in {}", about(v.heads_up_blocks)),
                    format!("{} may just need a nudge to reset the timer.", v.owner_name),
                    left - v.heads_up_blocks,
                ));
            }
            out.push((
                key("open"),
                format!("{name} should be unlocked about now"),
                "Open the wallet to check, then secure the funds.".into(),
                left,
            ));
        }
    }
    out
}

/// When each vault's group was last asked who is in it.
static OWNER_LOOKED: std::sync::Mutex<BTreeMap<String, u64>> = std::sync::Mutex::new(BTreeMap::new());

/// True at most once every `secs` for each key (and the first time).
fn due_every(last: &std::sync::Mutex<BTreeMap<String, u64>>, key: &str, now: u64, secs: u64) -> bool {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if last.get(key).is_some_and(|at| now.saturating_sub(*at) < secs) {
        return false;
    }
    last.insert(key.to_string(), now);
    true
}

/// What the phone was last asked to show for each vault, so it is only asked
/// again when the timer has moved (a new block, a reset, a setting).
static SCHEDULED: std::sync::Mutex<BTreeMap<String, String>> = std::sync::Mutex::new(BTreeMap::new());

/// Hand the reminders still ahead to the phone (ten minutes a block, so the
/// times are "about"; each new block sets them again from the chain).
fn schedule(state: &AppState, role: Role, v: &InheritView, name: &str, now: u64) {
    let list: Vec<_> = if state.alerts.settings().notify {
        upcoming(role, v, name).into_iter().filter(|(key, ..)| !group::noticed(state, key)).collect()
    } else {
        Vec::new()
    };
    let sig = format!("{:?}|{}", v.timer.blocks_left, list.iter().map(|(k, ..)| k.as_str()).collect::<Vec<_>>().join(","));
    {
        let mut last = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        if last.get(&v.account) == Some(&sig) {
            return;
        }
        last.insert(v.account.clone(), sig);
    }
    forget_scheduled(&v.account);
    for (key, title, body, blocks) in &list {
        tauri_plugin_alerts::schedule(
            &tauri_plugin_alerts::Notice { key, title, body, public_title: PUBLIC_TITLE },
            now + u64::from(*blocks) * 600,
        );
    }
}

/// The vault is gone from this device (or was reset): its waiting reminders go.
pub(crate) fn forget_scheduled(account: &str) {
    tauri_plugin_alerts::cancel_scheduled(&format!("inh:{account}:"));
}

/// What to say, if anything, about a vault's timer right now. Each notice
/// has a key that names the unlock block, so a reset (a new unlock block)
/// arms them all again.
fn due_notice(role: Role, v: &InheritView, name: &str) -> Option<(String, String, String)> {
    let unlock = v.timer.earliest_unlock?;
    let left = v.timer.blocks_left?;
    match role {
        Role::Owner => {
            if left == 0 {
                return Some((
                    format!("inh:{}:{unlock}:now", v.account),
                    format!("{name}: reset the timer"),
                    format!("{} can now move what has unlocked. Reset the timer to start the count again.", v.heir_name),
                ));
            }
            // The nearest reminder that has been reached.
            let i = v.reminders.iter().rposition(|at| left <= *at)?;
            let body = format!("{} can claim in {}. Reset the timer to start the count again.", v.heir_name, about(left));
            Some((format!("inh:{}:{unlock}:{i}", v.account), format!("{name}: reset the timer"), body))
        }
        Role::Heir if v.timer.unlocked_sat > 0 => Some((
            format!("inh:{}:{unlock}:open", v.account),
            format!("{name} has unlocked"),
            "Your key alone can now move it. Open the vault to secure the funds.".into(),
        )),
        Role::Heir if v.heads_up && left <= v.heads_up_blocks => Some((
            format!("inh:{}:{unlock}:soon", v.account),
            format!("{name} opens for you in {}", about(left)),
            format!("{} may just need a nudge to reset the timer.", v.owner_name),
        )),
        Role::Heir => None,
    }
}

/// One round, from the group pump: note the heir's key checks and the
/// owner's resets from the group's messages, and post any reminder that
/// has come due. Reads only what is already on the device.
pub(crate) async fn tick(app: &AppHandle, state: &AppState) {
    let Ok(ids) = vault_ids(state).await else { return };
    let now = crate::group_join::now();
    for id in ids {
        let Ok(f) = find(state, &id).await else { continue };
        let Ok(t) = timer(&f).await else { continue };
        let role = role_of(&f.keys);
        let mut asked = None;
        if let Some(v) = group::vault_for_account(state, &id.0) {
            if let (Ok(msgs), Ok(hash)) = (group::wallet_msgs(app, &v.group_id).await, vault_hash(&v, &f.config)) {
                let heir = f.keys.last().and_then(|k| k.holder.as_ref()).and_then(|h| crate::nostr_id::parse_pubkey(&h.npub).ok());
                let mut checked = None;
                for m in &msgs {
                    match WalletMsg::parse(m.kind, &m.content) {
                        // Only the heir's own word counts, and only for this vault.
                        Ok(WalletMsg::KeyCheck(k)) if k.vault == hash && Some(&m.sender) == heir.as_ref() => {
                            checked = checked.max(Some(m.created_at.min(now)));
                        }
                        Ok(WalletMsg::Spend(s)) if s.vault == hash && is_reset(&f.config, &s.psbt, f.network) => {
                            asked = asked.max(Some(m.created_at.min(now)));
                        }
                        _ => {}
                    }
                }
                let known = load(state).get(&id.0).and_then(|l| l.last_checked);
                if checked > known {
                    let _ = update(state, &id.0, |l| l.last_checked = checked);
                }
            }
        }
        // The heir's backup was tested when they joined (the gate before
        // accepting): that is the vault's first key check.
        if role == Role::Heir && load(state).get(&id.0).and_then(|l| l.last_checked).is_none() {
            let tested = state.backup.status().last_tested_at.filter(|at| now.saturating_sub(*at) < 24 * 3600);
            if let (Some(at), Some(v)) = (tested, group::vault_for_account(state, &id.0)) {
                if let Ok(hash) = vault_hash(&v, &f.config) {
                    if group::send(app, &v.group_id, &WalletMsg::KeyCheck(KeyCheck { vault: hash, method: "passkey".into() })).await.is_ok() {
                        let _ = update(state, &id.0, |l| l.last_checked = Some(at));
                    }
                }
            }
        }
        if let Some(at) = asked {
            RESET_ASKED.lock().unwrap_or_else(|e| e.into_inner()).insert(id.0.clone(), at);
        }
        // Has the other person left the group? The heir looks for the
        // owner (the first key's holder), the owner for the heir (the
        // last key's). Only a clear answer counts: a list we couldn't read
        // changes nothing.
        if due_every(&OWNER_LOOKED, &id.0, now, 300) {
            if let Some(v) = group::vault_for_account(state, &id.0) {
                let theirs = if role == Role::Heir { f.keys.first() } else { f.keys.last() };
                let other = theirs.and_then(|k| k.holder.as_ref()).and_then(|h| crate::nostr_id::parse_pubkey(&h.npub).ok());
                if let (Some(other), Ok(m)) = (other, group::marmot(app).members(&v.group_id).await) {
                    let left = has_left(&m.members, &other);
                    let was = load(state).get(&id.0).is_some_and(|l| if role == Role::Heir { l.owner_left } else { l.heir_left });
                    if was != left {
                        let _ = update(state, &id.0, |l| if role == Role::Heir { l.owner_left = left } else { l.heir_left = left });
                    }
                    if left && role == Role::Owner {
                        // Said once by the phone itself; the wallet's own
                        // pop-up has a key of its own (`…:heirleft`).
                        let heir = name_of(f.keys.last(), "Your heir");
                        notify(state, &format!("inh:{}:heirleft:notice", id.0), &format!("{}: your heir has left this vault", f.name), &format!("{heir} removed it from their app. Open the wallet to see what that means."));
                    }
                }
            }
        }
        let v = view_of(state, &id, &f, t, asked, now);
        let name = f.name.clone();
        if let Some((key, title, body)) = due_notice(role, &v, &name) {
            notify(state, &key, &title, &body);
        }
        schedule(state, role, &v, &name, now);
        if v.check_due {
            // Once per reason: the three-month mark, or this reset.
            let why = asked.filter(|a| v.last_checked.is_none_or(|c| *a > c)).unwrap_or(now / CHECK_EVERY_SECS);
            notify(state, &format!("inh:{}:check:{why}", id.0), &format!("{name}: time for a quick key check"), "It takes a few seconds and nothing moves.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rail_onchain::inherit::TimedCoin;

    #[test]
    fn reminders_fit_the_timer() {
        // A year: 90, 30 and 7 days.
        assert_eq!(owner_reminders(52_560), [12_960, 4_320, 1_008]);
        assert_eq!(heir_heads_up(52_560), 4_320);
        // Three months: half, a quarter, a week.
        assert_eq!(owner_reminders(13_140), [6_570, 3_285, 1_008]);
        // The test timers: an hour, a day, a week.
        assert_eq!(owner_reminders(6), [3, 1, 0]);
        assert_eq!(owner_reminders(144), [72, 36, 14]);
        assert_eq!(owner_reminders(1_008), [504, 252, 100]);
        assert_eq!(heir_heads_up(6), 1);
        for b in group::TIMERS.iter().chain(&group::TEST_TIMERS) {
            let r = owner_reminders(*b);
            assert!(r[0] >= r[1] && r[1] >= r[2] && r[0] < u32::from(*b));
        }
    }

    #[test]
    fn blocks_read_as_time() {
        assert_eq!(about(0), "any moment");
        assert_eq!(about(1), "about 10 minutes");
        assert_eq!(about(6), "about 60 minutes");
        assert_eq!(about(12), "about 2 hours");
        assert_eq!(about(144), "about 24 hours");
        assert_eq!(about(1_008), "about 7 days");
        assert_eq!(about(4_320), "about 30 days");
        assert_eq!(about(12_960), "about 3 months");
        assert_eq!(about(52_560), "about 12 months");
        assert_eq!(about(65_535), "about 15 months");
    }

    fn view(role: Role, left: Option<u32>, unlocked: u64, heads_up: bool) -> InheritView {
        let tip = 1_000;
        let unlock = left.map(|l| tip + 1 + l);
        InheritView {
            account: "vault-1".into(),
            role,
            blocks: 52_560,
            testing: false,
            timer: TimerStatus {
                blocks: 52_560,
                tip,
                coins: vec![TimedCoin { outpoint: "a:0".into(), sats: 5, confirmed_at: Some(1), unlocks_at: unlock }],
                earliest_unlock: unlock,
                blocks_left: left,
                unlocked_sat: unlocked,
                total_sat: 5,
            },
            unlocks_about: None,
            owner_name: "Ben".into(),
            heir_name: "Sam".into(),
            group_id: None,
            last_checked: None,
            check_due: false,
            reset_coins: 0,
            reset_sat: 0,
            reminders: owner_reminders(52_560),
            heads_up_blocks: heir_heads_up(52_560),
            heads_up,
        }
    }

    #[test]
    fn the_owner_is_reminded_at_each_mark_and_again_after_a_reset() {
        // Plenty of time, or nothing in the vault: silence.
        assert!(due_notice(Role::Owner, &view(Role::Owner, Some(20_000), 0, false), "Family").is_none());
        assert!(due_notice(Role::Owner, &view(Role::Owner, None, 0, false), "Family").is_none());
        // Each mark has its own notice.
        let at = |left| due_notice(Role::Owner, &view(Role::Owner, Some(left), 0, false), "Family").unwrap();
        let (k90, title, body) = at(12_960);
        assert_eq!(title, "Family: reset the timer");
        assert!(body.contains("Sam can claim in about 3 months"), "{body}");
        let (k30, _, _) = at(4_000);
        let (k7, _, body) = at(500);
        assert!(body.contains("about 3 days"), "{body}");
        assert!(k90 != k30 && k30 != k7);
        // Unlocked and still not reset: said plainly.
        let (_, _, body) = at(0);
        assert!(body.starts_with("Sam can now move"), "{body}");
        // The key names the unlock block: after a reset every mark is new.
        assert!(k90.ends_with(":0") && k30.ends_with(":1") && k7.ends_with(":2"));
        assert!(k7.contains(&format!(":{}:", 1_000 + 1 + 500)));
    }

    #[test]
    fn the_heir_hears_at_unlock_and_earlier_only_if_asked() {
        let heir = |left, unlocked, on| due_notice(Role::Heir, &view(Role::Heir, Some(left), unlocked, on), "Family");
        assert!(heir(4_000, 0, false).is_none());
        let (_, title, body) = heir(4_000, 0, true).unwrap();
        assert!(title.starts_with("Family opens for you in about 27 days"), "{title}");
        assert!(body.contains("Ben"));
        assert!(heir(9_000, 0, true).is_none());
        let (key, title, _) = heir(0, 5, false).unwrap();
        assert_eq!(title, "Family has unlocked");
        assert!(key.ends_with(":open"));
    }

    #[test]
    fn the_phone_is_handed_the_reminders_still_ahead() {
        // The owner, a year's timer, 20,000 blocks left: all three marks and the unlock.
        let v = view(Role::Owner, Some(20_000), 0, false);
        let list = upcoming(Role::Owner, &v, "Family");
        let ahead: Vec<_> = list.iter().map(|(k, _, _, b)| (k.rsplit(':').next().unwrap().to_string(), *b)).collect();
        assert_eq!(ahead, [("0".to_string(), 20_000 - 12_960), ("1".into(), 20_000 - 4_320), ("2".into(), 20_000 - 1_008), ("now".into(), 20_000)]);
        assert!(list[0].2.contains("Sam can claim in about 3 months"), "{}", list[0].2);
        // Each key is the one the wallet's own check uses for that mark, so
        // one the phone has shown isn't posted a second time.
        let (due_key, _, _) = due_notice(Role::Owner, &view(Role::Owner, Some(12_960), 0, false), "Family").unwrap();
        assert_eq!(due_key.rsplit(':').next(), Some("0"));
        let (now_key, _, _) = due_notice(Role::Owner, &view(Role::Owner, Some(0), 5, false), "Family").unwrap();
        assert!(now_key.ends_with(":now"));
        // Past a mark: only what is still ahead.
        let list = upcoming(Role::Owner, &view(Role::Owner, Some(3_000), 0, false), "Family");
        assert_eq!(list.len(), 2);
        // Unlocked, or nothing in the vault: nothing to schedule.
        assert!(upcoming(Role::Owner, &view(Role::Owner, Some(0), 5, false), "Family").is_empty());
        assert!(upcoming(Role::Owner, &view(Role::Owner, None, 0, false), "Family").is_empty());
        // The heir: the unlock always, the heads-up only if switched on.
        let heir = |on| upcoming(Role::Heir, &view(Role::Heir, Some(9_000), 0, on), "Family");
        assert_eq!(heir(false).len(), 1);
        assert!(heir(false)[0].0.ends_with(":open") && heir(false)[0].3 == 9_000);
        assert!(heir(false)[0].1.contains("about now"));
        assert_eq!(heir(true).len(), 2);
        assert_eq!(heir(true)[0].3, 9_000 - 4_320);
    }

    #[test]
    fn the_card_gets_more_pressing_as_the_timer_runs_down() {
        let r = owner_reminders(52_560);
        assert_eq!(level(None, &r), 0);
        assert_eq!(level(Some(20_000), &r), 0);
        assert_eq!(level(Some(12_960), &r), 1);
        assert_eq!(level(Some(1_009), &r), 1);
        assert_eq!(level(Some(1_008), &r), 2);
        assert_eq!(level(Some(0), &r), 2);
        // The one-day test timer: 12 hours, then about 2 hours.
        let r = owner_reminders(144);
        assert_eq!((level(Some(73), &r), level(Some(72), &r), level(Some(14), &r)), (0, 1, 2));
    }

    #[test]
    fn leaving_needs_a_clear_answer() {
        let list = |m: &[&str]| m.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(has_left(&list(&["me"]), "them"));
        assert!(!has_left(&list(&["me", "them"]), "them"));
        // A list that couldn't be read says nothing.
        assert!(!has_left(&[], "them"));
    }

    #[test]
    fn people_are_named_not_their_keys() {
        let k = |name: &str| VaultKey {
            fingerprint: "00000000".into(),
            path: "m/48'/0'/0'/2'".into(),
            xpub: String::new(),
            label: String::new(),
            source: KeySource::External,
            holder: Some(crate::config::KeyHolder { npub: String::new(), name: Some(name.into()) }),
        };
        assert_eq!(name_of(Some(&k("Ben's phone")), "The owner"), "Ben");
        assert_eq!(name_of(Some(&k("Ben's hardware wallet")), "The owner"), "Ben");
        assert_eq!(name_of(Some(&k("Ben")), "The owner"), "Ben");
        assert_eq!(name_of(Some(&k("  ")), "The owner"), "The owner");
        assert_eq!(name_of(None, "Your heir"), "Your heir");
        // Only the whole ending counts, and a label that is nothing else stays.
        assert_eq!(group::person_of("'s phone"), "'s phone");
        assert_eq!(group::person_of("Smartphone"), "Smartphone");
    }

    #[test]
    fn every_hardware_wallet_that_learns_the_vault_is_prompted_for() {
        for d in ["Ledger", "Ledger Nano Gen5", "BitBox02", "Jade", "Jade Plus", "Sessions Signer"] {
            assert!(learns_the_vault(d), "{d}");
        }
        for d in ["Trezor Safe 7", "SeedSigner", "Passport Prime", "Hardware wallet"] {
            assert!(!learns_the_vault(d), "{d}");
        }
    }

    #[test]
    fn the_last_key_on_this_phone_makes_us_the_heir() {
        let k = |source| VaultKey { fingerprint: "00000000".into(), path: "m/48'/0'/0'/2'".into(), xpub: String::new(), label: String::new(), source, holder: None };
        let device = || KeySource::Device { device: "Ledger".into() };
        assert_eq!(role_of(&[k(KeySource::Phone { account: 0 }), k(device()), k(KeySource::External)]), Role::Owner);
        assert_eq!(role_of(&[k(KeySource::External), k(KeySource::External), k(KeySource::Phone { account: 0 })]), Role::Heir);
        // A restored owner with no key recognised here is still not the heir.
        assert_eq!(role_of(&[k(KeySource::External), k(device()), k(KeySource::External)]), Role::Owner);
    }
}
