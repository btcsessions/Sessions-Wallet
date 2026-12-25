//! Group vaults: a multisig vault set up and run by several people over an
//! encrypted Marmot group (see `sessions_group` for the protocol and
//! `tauri-plugin-marmot` for the transport).
//!
//! Setup:
//! 1. The creator makes the group and a join code (QR, link or text).
//! 2. People ask to join with the code; the creator approves each one.
//! 3. The creator assigns the vault's slots to members and proposes it.
//! 4. Each member adds their key (this phone, a hardware wallet, a file).
//! 5. The creator finalizes; every member checks address #0 on their own
//!    device and confirms. The vault is added to each member's wallet.
//!
//! What each member's app believes comes from replaying the group's
//! messages through `sessions_group::setup::reduce`, never from one member's
//! say-so.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sessions_core::{AccountInfo, Error, Result};
use sessions_group::join::Joiner;
use sessions_group::msg::{self, Confirm, Finalize, Hello, KeySubmission, Slot, VaultProposal, WalletMsg};
use sessions_group::setup::{self, SetupState};
use tauri::{AppHandle, Manager, State, Wry};
use tauri_plugin_marmot::Marmot;

use crate::config::{AccountSpec, Coordination, KeyHolder, KeySource};
use crate::group_join::{self, CodeView};
use crate::state::AppState;

/// A group vault this wallet takes part in.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupVault {
    pub group_id: String,
    pub name: String,
    pub threshold: u8,
    pub total: u8,
    /// We made it (we approve joiners, propose and finalize).
    pub creator: bool,
    /// The vault proposal's id, once sent (or seen).
    #[serde(default)]
    pub proposal: Option<String>,
    /// The wallet account, once the vault is confirmed here.
    #[serde(default)]
    pub account: Option<String>,
    /// Names joiners gave in their requests (creator side).
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    pub created: u64,
    /// The finished vault's descriptor hash: its id in spend messages.
    #[serde(default)]
    pub hash: Option<String>,
    /// The hardware wallet our own key is on, when it isn't this phone's.
    #[serde(default)]
    pub my_device: Option<String>,
    /// An inheritance vault's timer in blocks (since 0.1.98). The creator
    /// is its owner (two keys: this phone and a hardware wallet), the one
    /// other member its heir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<u16>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    vaults: Vec<GroupVault>,
    /// Our own name, as given when creating or joining.
    #[serde(default)]
    my_name: String,
    /// Groups deleted here: not picked up again from the runtime.
    #[serde(default)]
    removed: Vec<String>,
    /// When each group's chat was last read here (Unix seconds).
    #[serde(default)]
    read: BTreeMap<String, u64>,
    /// Things already announced with a notification (newest last).
    #[serde(default)]
    notified: Vec<String>,
}

fn path(state: &AppState) -> std::path::PathBuf {
    state.paths.root.join("group-vaults.json")
}

pub(crate) fn vault_for_account(state: &AppState, account: &str) -> Option<GroupVault> {
    load(state).vaults.into_iter().find(|v| v.account.as_deref() == Some(account))
}

pub(crate) fn vault_for_group(state: &AppState, group: &str) -> Option<GroupVault> {
    load(state).vaults.into_iter().find(|v| v.group_id == group)
}

pub(crate) fn chat_read_at(state: &AppState, group: &str) -> u64 {
    load(state).read.get(group).copied().unwrap_or(0)
}

pub(crate) fn set_chat_read(state: &AppState, group: &str, at: u64) -> Result<()> {
    let mut s = load(state);
    if s.read.get(group).copied().unwrap_or(0) >= at {
        return Ok(());
    }
    s.read.insert(group.to_string(), at);
    save(state, &s)
}

/// Whether `key` has been announced already (without marking it).
pub(crate) fn noticed(state: &AppState, key: &str) -> bool {
    load(state).notified.iter().any(|k| k == key)
}

/// True the first time `key` is seen: the caller then announces it.
pub(crate) fn first_notice(state: &AppState, key: &str) -> bool {
    let mut s = load(state);
    if s.notified.iter().any(|k| k == key) {
        return false;
    }
    s.notified.push(key.to_string());
    let extra = s.notified.len().saturating_sub(300);
    s.notified.drain(..extra);
    save(state, &s).is_ok()
}

fn load(state: &AppState) -> Store {
    std::fs::read(path(state))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, s: &Store) -> Result<()> {
    let p = path(state);
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(s).map_err(|e| Error::Storage(e.to_string()))?)
        .map_err(|e| Error::Storage(e.to_string()))?;
    std::fs::rename(&tmp, &p).map_err(|e| Error::Storage(e.to_string()))
}

/// Take anything key-shaped out of a message before it is shown or copied:
/// an `nsec1…` or 64 hex characters (a secret key looks like a public one).
fn scrub(e: &str) -> String {
    let mut out = String::with_capacity(e.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let key = (word.len() > 20 && word.to_ascii_lowercase().starts_with("nsec1"))
            || (word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit()));
        out.push_str(if key { "[hidden]" } else { word.as_str() });
        word.clear();
    };
    for c in e.chars() {
        if c.is_ascii_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// The group runtime's own wording, or a plain line when it gave none: a
/// blank error reaches the screen as nothing at all.
fn reason(e: &str) -> String {
    let e = scrub(e.trim());
    if e.is_empty() {
        "no reason given".into()
    } else {
        e
    }
}

pub(crate) fn net(e: String) -> Error {
    let e = scrub(e.trim());
    Error::Invalid(if e.is_empty() {
        "Group messaging failed without giving a reason".into()
    } else {
        e
    })
}

/// The last thing that went wrong with group vaults (when, doing what, why),
/// for "Copy details for support". Kept in memory only.
static LAST_FAILURE: std::sync::Mutex<Option<(u64, String, String)>> = std::sync::Mutex::new(None);
/// The first one since the app was opened: later failures are often only
/// its consequences (0.1.101).
static FIRST_FAILURE: std::sync::Mutex<Option<(u64, String, String)>> = std::sync::Mutex::new(None);
/// How group messaging said it was signed in when it last started: whether
/// the account's worker is running, whether it is marked signed out, and
/// anything it said about signing back in.
static SIGN_IN: std::sync::Mutex<Option<SignIn>> = std::sync::Mutex::new(None);
/// Worker running, marked signed out, and any note about signing back in.
type SignIn = (Option<bool>, Option<bool>, Option<String>);

/// Remember a failure for the support details, and hand the result back.
pub(crate) fn noted<T>(doing: &str, r: Result<T>) -> Result<T> {
    if let Err(e) = &r {
        // A locked wallet isn't a fault.
        if !matches!(e, Error::Locked) {
            let what = (group_join::now(), doing.to_string(), reason(&e.to_string()));
            FIRST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| what.clone());
            *LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(what);
        }
    }
    r
}

pub(crate) fn marmot(app: &AppHandle) -> tauri::State<'_, Marmot<Wry>> {
    app.state::<Marmot<Wry>>()
}

/// How group messaging was first started in this run of the app: `None`
/// inside is direct, a port is through Tor on that port. The messaging
/// library reads its route once, when it first starts, and keeps it until
/// the app closes.
/// How often group messaging was shut down while the app stayed open (the
/// wallet locking does it), and when last. For the support details.
static STOPS: std::sync::Mutex<(u32, u64)> = std::sync::Mutex::new((0, 0));

/// Group messaging was just shut down (it starts again when next needed).
pub(crate) fn messaging_stopped() {
    let mut s = STOPS.lock().unwrap_or_else(|e| e.into_inner());
    *s = (s.0 + 1, group_join::now());
}

static GROUP_ROUTE: std::sync::Mutex<Option<Option<u16>>> = std::sync::Mutex::new(None);

const TOR_RESTART: &str =
    "Group vaults pick up a Tor change when the app restarts. Close Sessions Wallet completely and open it again.";

/// What the wallet's route asks of group messaging: `Ok(None)` direct,
/// `Ok(Some(port))` through Tor. An error when Tor is on but isn't running.
fn wanted_route() -> Result<Option<u16>> {
    match sessions_tor::route::current() {
        sessions_tor::route::Route::Direct => Ok(None),
        sessions_tor::route::Route::Tor { port } => Ok(Some(port)),
        sessions_tor::route::Route::Blocked(why) => Err(Error::Invalid(format!(
            "Tor is on but isn't running, so group vaults are paused ({why})"
        ))),
    }
}

/// Group messaging started one way and Tor now says another.
fn route_differs(started: Option<Option<u16>>, wanted: Option<u16>) -> bool {
    started.is_some_and(|had| had != wanted)
}

/// Point group messaging the way the wallet's route says, before it starts.
/// Its relays then go through Tor's port (by name, so the relay's address is
/// looked up by Tor, not on this device). Once started it can't change
/// route, so a later Tor change is refused until the app restarts: never a
/// direct connection while Tor is on.
fn follow_tor() -> Result<()> {
    let wanted = wanted_route()?;
    let mut started = GROUP_ROUTE.lock().unwrap_or_else(|e| e.into_inner());
    if route_differs(*started, wanted) {
        return Err(Error::Invalid(TOR_RESTART.into()));
    }
    if started.is_none() {
        if let Some(port) = wanted {
            // Read by the messaging library (MDK's process proxy policy) the
            // first time it connects. With a name and password it hands the
            // relay's name to the proxy and never looks it up itself.
            std::env::set_var("WN_SOCKS5_PROXY", format!("127.0.0.1:{port}"));
            std::env::set_var("WN_SOCKS5_USERNAME", "sessions-groups");
            std::env::set_var("WN_SOCKS5_PASSWORD", "sessions-groups");
        }
        *started = Some(wanted);
    }
    Ok(())
}

/// Tor was switched on or off: if group messaging is running the old way,
/// stop it now. It stays stopped until the app restarts.
pub(crate) async fn tor_changed(app: &AppHandle) {
    let stale = match wanted_route() {
        Ok(wanted) => route_differs(*GROUP_ROUTE.lock().unwrap_or_else(|e| e.into_inner()), wanted),
        // Tor on but not running: nothing of ours may connect.
        Err(_) => GROUP_ROUTE.lock().unwrap_or_else(|e| e.into_inner()).is_some(),
    };
    if stale {
        let m = marmot(app);
        if m.available() {
            let _ = m.stop().await;
            messaging_stopped();
        }
    }
}

/// Group vaults are waiting for the app to restart after a Tor change.
#[tauri::command]
pub fn group_tor_restart() -> bool {
    match wanted_route() {
        Ok(wanted) => route_differs(*GROUP_ROUTE.lock().unwrap_or_else(|e| e.into_inner()), wanted),
        Err(_) => false,
    }
}

/// Start the group runtime as this wallet (idempotent). Returns our key.
pub(crate) async fn ready(app: &AppHandle, state: &AppState) -> Result<String> {
    let m = marmot(app);
    if !m.available() {
        return Err(Error::Invalid(tauri_plugin_marmot::UNAVAILABLE.into()));
    }
    follow_tor()?;
    let key = group_join::wallet_key(state).await?;
    let root = state.paths.root.join("groups");
    std::fs::create_dir_all(&root).map_err(|e| Error::Storage(e.to_string()))?;
    let pubkey = key.public_hex();
    let status = m
        .start(
            &root.to_string_lossy(),
            &group_join::relays(),
            &key.secret_hex(),
            &pubkey,
        )
        .await
        .map_err(|e| {
            Error::Invalid(format!(
                "Couldn't start group messaging on this device ({})",
                reason(&e)
            ))
        })?;
    if status.account != pubkey {
        return Err(Error::Invalid("Group messaging is signed in as another key".into()));
    }
    if status.worker.is_some() || status.note.is_some() {
        *SIGN_IN.lock().unwrap_or_else(|e| e.into_inner()) = Some((status.worker, status.signed_out, status.note.as_deref().map(reason)));
    }
    Ok(pubkey)
}

/// Lines for "Copy details for support" on the group vault screens: counts
/// and the last failure, never a key, a code or a name.
#[tauri::command]
pub async fn group_diagnostics(app: AppHandle, state: State<'_, AppState>) -> Result<String> {
    let s = load(&state);
    let js = group_join::load(&state);
    let mut out = format!(
        "Sessions Wallet {} ({})\nGroup messaging: {}\nGroup vaults here: {} ({} made here)\nJoin codes open: {}\nJoin requests sent: {}\n",
        app.package_info().version,
        crate::backup::DEVICE_KIND,
        if marmot(&app).available() { "in this build" } else { "not in this build" },
        s.vaults.len(),
        s.vaults.iter().filter(|v| v.creator).count(),
        js.codes.len(),
        js.requested.len(),
    );
    match LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some((at, doing, why)) => out.push_str(&format!(
            "Last failure: {doing}, {} s ago: {why}\n",
            group_join::now().saturating_sub(*at)
        )),
        None => out.push_str("Last failure: none since the app was opened\n"),
    }
    let now = group_join::now();
    let first = FIRST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    out.push_str(&support_extra(first.as_ref(), SIGN_IN.lock().unwrap_or_else(|e| e.into_inner()).as_ref(), now));
    // 0.1.106: "receiving yes" above only says the worker was started. These say
    // whether anything is really arriving. All read from this device; nothing is sent.
    out.push_str(&relay_line(marmot(&app).relay_health().await.as_ref().map_err(|e| reason(e))));
    // 0.1.107: two phones each reported themselves connected and in step while
    // neither could read the other's keys. These say whose messages a phone
    // holds, which version of the group's key it is on, and whether a group
    // change it made is still owed to a relay. Compare the two phones' lines.
    out.push_str(&stops_line(*STOPS.lock().unwrap_or_else(|e| e.into_inner()), now));
    let me = group_join::wallet_key(&state).await.ok().map(|k| k.public_hex());
    for (i, v) in s.vaults.iter().enumerate() {
        let recovery = marmot(&app).recovery(&v.group_id).await;
        let held = wallet_msgs(&app, &v.group_id).await.map(|l| (l.len(), l.iter().map(|m| m.created_at).max()));
        out.push_str(&vault_line(i + 1, recovery.as_ref().map_err(|e| reason(e)), held.as_ref().map(|x| *x).map_err(|e| reason(&e.to_string())), now));
        if let Ok(msgs) = wallet_msgs(&app, &v.group_id).await {
            out.push_str(&plans_line(i + 1, setup::plan_count(&msgs), v.proposal.is_some()));
        }
        let all = marmot(&app).messages(&v.group_id, &[], 2000).await;
        let all = all.as_ref().map(|l| l.iter().map(|m| (m.sender.as_str(), m.kind, m.created_at)).collect::<Vec<_>>());
        out.push_str(&whose_line(i + 1, all.as_ref().map(|l| l.as_slice()).map_err(|e| reason(e)), me.as_deref(), now));
        let st = marmot(&app).group_state(&v.group_id).await;
        let members = marmot(&app).members(&v.group_id).await.ok().map(|m| m.members.len());
        out.push_str(&state_line(i + 1, st.as_ref().map_err(|e| reason(e)), members, now));
    }
    Ok(out)
}

/// The lines added to the support details in 0.1.101: the first failure of
/// this run, and how messaging said it was signed in.
fn support_extra(first: Option<&(u64, String, String)>, sign_in: Option<&SignIn>, now: u64) -> String {
    let mut out = String::new();
    if let Some((at, doing, why)) = first {
        out.push_str(&format!("First failure: {doing}, {} s ago: {why}\n", now.saturating_sub(*at)));
    }
    let say = |b: Option<bool>| match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "not said",
    };
    match sign_in {
        Some((worker, signed_out, note)) => {
            out.push_str(&format!("Messaging account: receiving {}, signed out {}\n", say(*worker), say(*signed_out)));
            if let Some(note) = note {
                out.push_str(&format!("Sign-in note: {note}\n"));
            }
        }
        None => out.push_str("Messaging account: not started, or not reported on this device\n"),
    }
    out
}

/// The relays' line of the support details.
fn relay_line(h: std::result::Result<&tauri_plugin_marmot::RelayHealth, String>) -> String {
    match h {
        Ok(h) => format!(
            "Relays: {} of {} connected, {} connecting, {} disconnected ({} of {} connection tries worked). Listening for new messages: {}\n",
            h.connected,
            h.total,
            h.connecting,
            h.disconnected,
            h.successes,
            h.attempts,
            if h.forwarder_running { "yes" } else { "NO" },
        ),
        Err(why) => format!("Relays: not reported ({why})\n"),
    }
}

/// One vault's line of the support details. Vaults are numbered, never named.
fn vault_line(n: usize, r: std::result::Result<&tauri_plugin_marmot::Recovery, String>, held: std::result::Result<(usize, Option<u64>), String>, now: u64) -> String {
    let mut out = format!("Vault {n}: ");
    match held {
        Ok((count, newest)) => {
            out.push_str(&format!("{count} vault messages on this device"));
            match newest {
                Some(at) if at <= now => out.push_str(&format!(", newest {} ago", ago(now - at))),
                Some(_) => out.push_str(", newest dated in the future"),
                None => {}
            }
        }
        Err(why) => out.push_str(&format!("messages not read ({why})")),
    }
    match r {
        Ok(r) => {
            let mut said = Vec::new();
            if r.automatic_recovery_failed {
                said.push("OUT OF STEP with the group and it could not repair itself".to_string());
            }
            if r.history_may_be_incomplete {
                said.push("some messages may be missing".to_string());
            }
            if r.rejoin_invitations > 0 {
                said.push(format!("{} invitation(s) to rejoin waiting", r.rejoin_invitations));
            }
            if r.pending_reinvites > 0 || r.failed_reinvites > 0 {
                said.push(format!("re-invitations to others: {} waiting, {} failed", r.pending_reinvites, r.failed_reinvites));
            }
            if said.is_empty() {
                out.push_str(". In step with the group, as far as this device can tell");
            } else {
                out.push_str(&format!(". {}", said.join("; ")));
            }
        }
        Err(why) => out.push_str(&format!(". In step: not reported ({why})")),
    }
    out.push('\n');
    out
}

/// How often messaging was shut down and started again while the app stayed open.
fn stops_line((count, last): (u32, u64), now: u64) -> String {
    match count {
        0 => "Messaging shut down and started again: not since the app was opened\n".into(),
        n => format!("Messaging shut down and started again: {n} time(s) since the app was opened, last {} ago\n", ago(now.saturating_sub(last))),
    }
}

/// How many proposals a vault's group holds. More than one is the fault of 2026-12-23.
fn plans_line(n: usize, plans: usize, saved: bool) -> String {
    let mine = if saved { "this device has one saved" } else { "none saved on this device" };
    match plans {
        1 => format!("Vault {n} plans: 1, {mine}\n"),
        p if p > 1 => format!("Vault {n} plans: {p}, MORE THAN ONE (each phone follows the one the proposer's keys went to), {mine}\n"),
        _ => format!("Vault {n} plans: none yet, {mine}\n"),
    }
}

/// A short name for a kind of group message.
fn kind_name(kind: u16) -> String {
    match kind {
        msg::KIND_VAULT_PROPOSAL | msg::KIND_INHERIT_PROPOSAL => "plan".into(),
        msg::KIND_KEY => "key".into(),
        msg::KIND_FINALIZE => "finish".into(),
        msg::KIND_CONFIRM => "confirm".into(),
        msg::KIND_HELLO => "hello".into(),
        msg::KIND_KEY_CHECK => "key check".into(),
        msg::KIND_SPEND | msg::KIND_SIGNATURE | msg::KIND_CANCEL | msg::KIND_BROADCAST | msg::KIND_DECLINE => "spend".into(),
        9 => "chat".into(),
        k => format!("kind {k}"),
    }
}

/// Whose messages this device holds for a vault, by kind: `(sender, kind, when)`.
/// A phone that holds only its own has stopped hearing the others.
fn whose_line(n: usize, all: std::result::Result<&[(&str, u16, u64)], String>, me: Option<&str>, now: u64) -> String {
    let all = match all {
        Ok(all) => all,
        Err(why) => return format!("Vault {n} messages by sender: not read ({why})\n"),
    };
    let Some(me) = me else {
        return format!("Vault {n} messages by sender: {} in all (this device's own key not known while locked)\n", all.len());
    };
    let side = |mine: bool| {
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut newest = None;
        for (sender, kind, at) in all.iter().filter(|(s, _, _)| (*s == me) == mine) {
            let _ = sender;
            *kinds.entry(kind_name(*kind)).or_default() += 1;
            newest = newest.max(Some(*at));
        }
        if kinds.is_empty() {
            return "NONE".to_string();
        }
        let list = kinds.iter().map(|(k, c)| format!("{c} {k}")).collect::<Vec<_>>().join(", ");
        match newest {
            Some(at) if at <= now => format!("{list} (newest {} ago)", ago(now - at)),
            _ => list,
        }
    };
    let senders = all.iter().map(|(s, _, _)| *s).filter(|s| *s != me).collect::<BTreeSet<_>>().len();
    format!("Vault {n} messages by sender: this device: {}. Others ({senders} sender(s)): {}\n", side(true), side(false))
}

/// Where the group stands on this device: its key version, who is in it, and
/// whether a change this device made is still owed to a relay.
fn state_line(n: usize, st: std::result::Result<&tauri_plugin_marmot::GroupState, String>, members: Option<usize>, now: u64) -> String {
    let st = match st {
        Ok(st) => st,
        Err(why) => return format!("Vault {n} group: not reported ({why})\n"),
    };
    let mut out = format!("Vault {n} group: key version {}, {} member(s)", st.epoch, st.member_count);
    if let Some(m) = members {
        if m as u32 != st.member_count {
            out.push_str(&format!(" ({m} listed)"));
        }
    }
    out.push_str(&format!(", {} group relay(s)", st.group_relays));
    if st.pending_confirmation {
        out.push_str(", INVITE NOT ACCEPTED YET");
    }
    if st.unrecoverable {
        out.push_str(", FROZEN: this copy of the group can't be repaired");
    }
    if st.change_owed {
        out.push_str(&format!(
            ". A GROUP CHANGE BY THIS DEVICE IS NOT ON EVERY RELAY: owed to {} of {}, first accepted {} ago",
            st.owed_relays,
            st.owed_of,
            ago(now.saturating_sub(st.owed_since))
        ));
    } else {
        out.push_str(". No group change waiting on a relay");
    }
    out.push('\n');
    out
}

fn ago(secs: u64) -> String {
    match secs {
        0..=119 => format!("{secs} s"),
        120..=7199 => format!("{} min", secs / 60),
        7200..=172_799 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

pub(crate) async fn send(app: &AppHandle, group: &str, m: &WalletMsg) -> Result<()> {
    marmot(app)
        .send(group, m.kind(), &m.content())
        .await
        .map_err(net)
}

pub(crate) async fn wallet_msgs(app: &AppHandle, group: &str) -> Result<Vec<msg::Msg>> {
    let list = marmot(app)
        .messages(group, &msg::WALLET_KINDS, 2000)
        .await
        .map_err(net)?;
    Ok(list
        .into_iter()
        .map(|m| msg::Msg {
            id: m.id,
            sender: m.sender,
            kind: m.kind,
            content: m.content,
            created_at: m.created_at,
        })
        .collect())
}

fn network(state: &AppState, u: &crate::state::Unlocked) -> sessions_core::Network {
    let _ = state;
    u.config.network
}

fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 40 {
        return Err(Error::Invalid("Add your name (up to 40 characters)".into()));
    }
    Ok(n.to_string())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewGroup {
    pub name: String,
    pub threshold: u8,
    pub total: u8,
    /// Our name, shown to the others.
    pub my_name: String,
    /// An inheritance vault: the timer in blocks. `threshold` and `total`
    /// are then 2 and 3 whatever was sent.
    #[serde(default)]
    pub timer: Option<u16>,
}

/// The timers offered: 3, 6, 12 and 15 months (15 is the longest Bitcoin
/// allows this way), and three short ones for testing.
pub(crate) const TIMERS: [u16; 4] = [13_140, 26_280, 52_560, 65_535];
pub(crate) const TEST_TIMERS: [u16; 3] = [6, 144, 1_008];

/// Make a group vault: the group, and a join code for the others.
#[tauri::command]
pub async fn group_create(app: AppHandle, state: State<'_, AppState>, req: NewGroup) -> Result<GroupView> {
    state.check_screen()?;
    let name = crate::config::check_name(&req.name)?;
    let my_name = check_name(&req.my_name)?;
    let (threshold, total) = match req.timer {
        Some(blocks) => {
            if !TIMERS.contains(&blocks) && !TEST_TIMERS.contains(&blocks) {
                return Err(Error::Invalid("Pick one of the timer lengths offered".into()));
            }
            (2, 3)
        }
        None => (req.threshold, req.total),
    };
    if !(2..=15).contains(&total) || threshold == 0 || threshold > total {
        return Err(Error::Invalid("Pick 1 to N signatures from 2 to 15 keys".into()));
    }
    let me = ready(&app, &state).await?;
    let group_id = marmot(&app).create_group(&name).await.map_err(net)?;
    let mut s = load(&state);
    s.my_name = my_name.clone();
    s.vaults.push(GroupVault {
        group_id: group_id.clone(),
        name: name.clone(),
        threshold,
        total,
        creator: true,
        proposal: None,
        account: None,
        names: BTreeMap::from([(me, my_name.clone())]),
        created: group_join::now(),
        hash: None,
        my_device: None,
        timer: req.timer,
    });
    save(&state, &s)?;
    send(&app, &group_id, &WalletMsg::Hello(Hello { name: my_name })).await?;
    group_join::open_code(&state, &group_id, &name, req.timer).await?;
    view(&app, &state, &group_id).await
}

/// The person behind a key's label. An inheritance vault labels the owner's
/// two keys "Ben's phone" and "Ben's hardware wallet"; the person is "Ben".
pub(crate) fn person_of(label: &str) -> &str {
    let label = label.trim();
    ["'s phone", "'s hardware wallet", "\u{2019}s phone", "\u{2019}s hardware wallet"]
        .iter()
        .find_map(|tail| label.strip_suffix(tail))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(label)
}

/// Names for members who have none yet, from the vault's key slots.
fn fill_names<'a>(names: &mut BTreeMap<String, String>, slots: impl Iterator<Item = (&'a str, &'a str)>) {
    for (holder, label) in slots {
        let label = person_of(label);
        if !label.is_empty() && label != "Someone" && !names.contains_key(holder) {
            names.insert(holder.to_string(), label.chars().take(40).collect());
        }
    }
}

/// Members, names, the join code and the setup state of a group vault.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    pub vault: GroupVault,
    pub me: String,
    pub members: Vec<MemberView>,
    /// Creator, while people can still join.
    pub code: Option<CodeView>,
    pub setup: Option<SetupState>,
    /// The slots that are ours to fill.
    pub my_slots: Vec<usize>,
    pub short_code: Option<String>,
    /// Still being set up, and everyone else has left the group (or the
    /// organizer deleted it): it can never be finished from here.
    pub abandoned: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberView {
    pub pubkey: String,
    pub npub: String,
    pub name: String,
    pub admin: bool,
}

/// How long a vault being set up must have had no member but this device
/// before it is called abandoned. A member list read in the moment after
/// joining can be short; a list that stays that way is the answer.
const ALONE_GRACE_SECS: u64 = 20;

/// When each vault being set up was first seen with nobody else in it.
static ALONE_SINCE: std::sync::Mutex<BTreeMap<String, u64>> = std::sync::Mutex::new(BTreeMap::new());

/// Whether anyone else should be in this group by now. The organizer of a
/// vault that is still inviting is alone by design; once the plan has gone
/// out, or on a phone that joined someone else's vault, others must be there.
fn others_expected(vault: &GroupVault, planned: bool) -> bool {
    !vault.creator || planned || vault.proposal.is_some()
}

/// The group has members, and every one of them is this device. An empty
/// list is no answer (the group couldn't be read), so it never counts.
fn only_me(members: &[String], me: &str) -> bool {
    !members.is_empty() && members.iter().all(|m| m == me)
}

/// A vault being set up has been left by everyone else, and has stayed that
/// way for `ALONE_GRACE_SECS`. Forgets the moment as soon as someone is back.
fn left_alone(group: &str, expected: bool, members: &[String], me: &str, now: u64) -> bool {
    alone_for(&ALONE_SINCE, group, expected && only_me(members, me), now)
}

fn alone_for(since: &std::sync::Mutex<BTreeMap<String, u64>>, group: &str, alone: bool, now: u64) -> bool {
    let mut since = since.lock().unwrap_or_else(|e| e.into_inner());
    if !alone {
        since.remove(group);
        return false;
    }
    let first = *since.entry(group.to_string()).or_insert(now);
    now.saturating_sub(first) >= ALONE_GRACE_SECS
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) async fn view(app: &AppHandle, state: &AppState, group: &str) -> Result<GroupView> {
    let me = ready(app, state).await?;
    let s = load(state);
    let vault = s
        .vaults
        .iter()
        .find(|v| v.group_id == group)
        .cloned()
        .ok_or_else(|| Error::Invalid("That group vault isn't on this phone".into()))?;
    let members = marmot(app).members(group).await.map_err(net)?;
    let msgs = wallet_msgs(app, group).await?;
    // Names: what each member says about themselves, else what they said
    // when asking to join.
    let mut names = vault.names.clone();
    for m in &msgs {
        if let Ok(WalletMsg::Hello(h)) = WalletMsg::parse(m.kind, &m.content) {
            if !h.name.trim().is_empty() {
                names.insert(m.sender.clone(), h.name.chars().take(40).collect());
            }
        }
    }
    let network = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        network(state, u)
    };
    // One proposal per group is the rule, but two have been seen (see
    // `plan_to_follow`): every phone must then follow the same one.
    let saved = vault.proposal.clone().or_else(|| PROPOSED.lock().unwrap_or_else(|e| e.into_inner()).get(group).cloned());
    let proposal_id = setup::plan_to_follow(&msgs, saved.as_deref());
    let setup = proposal_id
        .as_deref()
        .and_then(|id| setup::reduce(&msgs, id, network));
    // Someone who joined later never saw the earlier members say their
    // names (a group's older messages can't be read by new members). The
    // proposal, sent once everyone was in, names every key's holder.
    if let Some(s) = &setup {
        fill_names(&mut names, s.slots.iter().map(|x| (x.holder.as_str(), x.label.as_str())));
    }
    let my_slots = setup
        .as_ref()
        .map(|s| {
            s.slots
                .iter()
                .enumerate()
                .filter(|(_, x)| x.holder == me)
                .map(|(i, _)| i)
                .collect()
        })
        .unwrap_or_default();
    let code = if vault.creator && setup.is_none() {
        let js = group_join::load(state);
        match js.codes.iter().find(|c| c.draft == group) {
            Some(c) => sessions_group::join::JoinCode::parse(&c.code).ok().map(|code| CodeView {
                code: code.display(),
                link: code.link(),
                expires: c.expires,
            }),
            None => None,
        }
    } else {
        None
    };
    let short_code = setup.as_ref().and_then(|s| s.short_code());
    let abandoned = vault.account.is_none() && left_alone(group, others_expected(&vault, setup.is_some()), &members.members, &me, now_secs());
    Ok(GroupView {
        abandoned,
        members: members
            .members
            .iter()
            .map(|p| MemberView {
                npub: crate::nostr_id::npub(p).unwrap_or_default(),
                name: names.get(p).cloned().unwrap_or_else(|| "Someone".into()),
                admin: members.admins.contains(p),
                pubkey: p.clone(),
            })
            .collect(),
        me,
        vault,
        code,
        setup,
        my_slots,
        short_code,
    })
}

#[tauri::command]
pub async fn group_view(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<GroupView> {
    state.check_screen()?;
    view(&app, &state, &group_id).await
}

/// Creator: a new join code (the old one expired, or was shared too widely).
#[tauri::command]
pub async fn group_code(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<GroupView> {
    state.check_screen()?;
    let s = load(&state);
    let v = s
        .vaults
        .iter()
        .find(|v| v.group_id == group_id && v.creator)
        .ok_or_else(|| Error::Invalid("Only the vault's creator can invite".into()))?;
    group_join::close_code(&state, &group_id)?;
    group_join::open_code(&state, &group_id, &v.name, v.timer).await?;
    view(&app, &state, &group_id).await
}

/// Creator: people asking to join with the code.
#[tauri::command]
pub async fn group_requests(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<Vec<Joiner>> {
    state.check_screen()?;
    ready(&app, &state).await?;
    let members = marmot(&app).members(&group_id).await.map_err(net)?;
    group_join::requests(&state, &group_id, &members.members).await
}

/// Creator: let someone in.
#[tauri::command]
pub async fn group_approve(
    app: AppHandle,
    state: State<'_, AppState>,
    group_id: String,
    joiner: Joiner,
) -> Result<GroupView> {
    state.check_screen()?;
    ready(&app, &state).await?;
    let mut s = load(&state);
    let v = s
        .vaults
        .iter_mut()
        .find(|v| v.group_id == group_id && v.creator)
        .ok_or_else(|| Error::Invalid("Only the vault's creator can approve".into()))?;
    if v.proposal.is_some() {
        return Err(Error::Invalid("The vault is already set up; make a new one to add people".into()));
    }
    // One key each: no more people than keys. (An inheritance vault is
    // two people: its owner holds two of the three keys.)
    let total = if v.timer.is_some() { 2 } else { v.total as usize };
    v.names.insert(joiner.pubkey.clone(), joiner.name.clone());
    save(&state, &s)?;
    let here = marmot(&app).members(&group_id).await.map_err(net)?;
    if here.members.len() >= total && !here.members.contains(&joiner.pubkey) {
        return Err(Error::Invalid(format!("This vault has all {total} of its people")));
    }
    marmot(&app)
        .invite(&group_id, std::slice::from_ref(&joiner.pubkey))
        .await
        .map_err(net)?;
    // The last person in: the keys are set up straight away.
    let _ = noted("setting up the keys", advance(&app, &state, &group_id).await);
    view(&app, &state, &group_id).await
}

#[tauri::command]
pub async fn group_ignore(state: State<'_, AppState>, group_id: String, pubkey: String) -> Result<()> {
    state.check_screen()?;
    group_join::ignore(&state, &group_id, &pubkey)
}

/// A group vault invite waiting for a yes or no.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteView {
    pub group_id: String,
    pub name: String,
    pub from_npub: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupList {
    pub vaults: Vec<GroupVault>,
    pub invites: Vec<InviteView>,
    /// Group ids whose account is no longer on this device.
    pub gone: Vec<String>,
}

/// Our group vaults. Invites we asked for (with a code) are accepted here;
/// invites from people we share a vault with are listed; others are declined.
#[tauri::command]
pub async fn group_list(app: AppHandle, state: State<'_, AppState>) -> Result<GroupList> {
    state.check_screen()?;
    list(&app, &state).await
}

/// Group vaults whose wallet account is gone from this device (removed
/// here, or on a linked device): leftovers the person can clear.
async fn gone(state: &AppState, vaults: &[GroupVault]) -> Vec<String> {
    let guard = state.inner.lock().await;
    let Some(u) = guard.as_ref() else { return Vec::new() };
    vaults
        .iter()
        .filter(|v| v.account.as_ref().is_some_and(|a| !u.config.accounts.iter().any(|x| x.id().0 == *a)))
        .map(|v| v.group_id.clone())
        .collect()
}

pub(crate) async fn list(app: &AppHandle, state: &AppState) -> Result<GroupList> {
    if !marmot(app).available() {
        let vaults = load(state).vaults;
        return Ok(GroupList { gone: gone(state, &vaults).await, vaults, invites: Vec::new() });
    }
    ready(app, state).await?;
    let rows = marmot(app).groups().await.map_err(net)?;
    let mut s = load(state);
    let mut js = group_join::load(state);
    let cosigners: Vec<String> = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        u.config
            .accounts
            .iter()
            .filter_map(|a| match a {
                AccountSpec::Multisig { keys, .. } => Some(keys),
                _ => None,
            })
            .flatten()
            .filter_map(|k| k.holder.as_ref())
            .filter_map(|h| crate::nostr_id::parse_pubkey(&h.npub).ok())
            .collect()
    };
    let mut invites = Vec::new();
    let mut changed = false;
    for r in rows {
        if s.removed.contains(&r.group_id) {
            continue;
        }
        if r.pending {
            let from = r.welcomer.clone().unwrap_or_default();
            if let Some(i) = js.requested.iter().position(|q| q.host == from) {
                // We asked to join this one.
                marmot(app).accept(&r.group_id).await.map_err(net)?;
                let asked = js.requested.remove(i);
                let (name, timer) = (asked.name, asked.timer);
                group_join::store(state, &js)?;
                if !s.vaults.iter().any(|v| v.group_id == r.group_id) {
                    s.vaults.push(GroupVault {
                        group_id: r.group_id.clone(),
                        name: if r.name.is_empty() { name } else { r.name.clone() },
                        threshold: 0,
                        total: 0,
                        creator: false,
                        proposal: None,
                        account: None,
                        names: BTreeMap::new(),
                        created: group_join::now(),
                        hash: None,
                        my_device: None,
                        timer,
                    });
                    changed = true;
                }
                if !s.my_name.is_empty() {
                    let _ = send(app, &r.group_id, &WalletMsg::Hello(Hello { name: s.my_name.clone() })).await;
                }
            } else if cosigners.contains(&from) {
                invites.push(InviteView {
                    group_id: r.group_id.clone(),
                    name: r.name.clone(),
                    from_npub: crate::nostr_id::npub(&from).ok(),
                });
            } else {
                let _ = marmot(app).decline(&r.group_id).await;
            }
        } else if !s.vaults.iter().any(|v| v.group_id == r.group_id) {
            // A group we're in but didn't record (accepted elsewhere): track it.
            s.vaults.push(GroupVault {
                group_id: r.group_id.clone(),
                name: r.name.clone(),
                threshold: 0,
                total: 0,
                creator: false,
                proposal: None,
                account: None,
                names: BTreeMap::new(),
                created: group_join::now(),
                hash: None,
                my_device: None,
                timer: None,
            });
            changed = true;
        }
    }
    if changed {
        save(state, &s)?;
    }
    Ok(GroupList { gone: gone(state, &s.vaults).await, vaults: s.vaults, invites })
}

#[tauri::command]
pub async fn group_respond(app: AppHandle, state: State<'_, AppState>, group_id: String, accept: bool) -> Result<()> {
    state.check_screen()?;
    ready(&app, &state).await?;
    if accept {
        marmot(&app).accept(&group_id).await.map_err(net)?;
        let s = load(&state);
        if !s.my_name.is_empty() {
            send(&app, &group_id, &WalletMsg::Hello(Hello { name: s.my_name })).await?;
        }
    } else {
        marmot(&app).decline(&group_id).await.map_err(net)?;
    }
    Ok(())
}

/// Take a group off this device: stop its join code, leave the group and
/// drop its row. Leaving is best effort (we may already be out of it, or
/// offline): the row goes either way, so nothing is left stranded.
/// `kick`: the creator of an unfinished vault takes everyone else out first.
pub(crate) async fn forget(app: &AppHandle, state: &AppState, group_id: &str, kick: bool) -> Result<()> {
    let _ = group_join::close_code(state, group_id);
    if marmot(app).available() {
        match ready(app, state).await {
            Ok(me) => {
                if kick {
                    if let Ok(m) = marmot(app).members(group_id).await {
                        let others: Vec<String> = m.members.into_iter().filter(|x| *x != me).collect();
                        if !others.is_empty() {
                            let _ = marmot(app).remove(group_id, &others).await;
                        }
                    }
                }
                let _ = noted("leaving the group", marmot(app).leave(group_id).await.map_err(net));
            }
            Err(e) => {
                let _ = noted::<()>("leaving the group", Err(e));
            }
        }
    }
    let mut s = load(state);
    s.vaults.retain(|v| v.group_id != group_id);
    s.read.remove(group_id);
    if !s.removed.iter().any(|g| g == group_id) {
        s.removed.push(group_id.to_string());
    }
    save(state, &s)
}

/// Abandon a group vault that isn't set up yet (everyone is taken out when
/// we made it), or clear one whose account is no longer on this device.
/// A finished vault that's still here is left from its own options.
#[tauri::command]
pub async fn group_delete(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<()> {
    state.check_screen()?;
    let v = vault_for_group(&state, &group_id);
    let finished = v.as_ref().is_some_and(|v| v.account.is_some());
    if finished && !gone(&state, v.as_slice()).await.contains(&group_id) {
        return Err(Error::Invalid(
            "This vault is set up: it's a wallet account now. Leave it from the vault's options.".into(),
        ));
    }
    let kick = !finished && v.as_ref().is_some_and(|v| v.creator);
    forget(&app, &state, &group_id, kick).await
}

/// A vault's account was removed here: its group goes with it.
pub(crate) async fn account_removed(app: &AppHandle, state: &AppState, account: &str) {
    if let Some(v) = vault_for_account(state, account) {
        let _ = noted("clearing the group", forget(app, state, &v.group_id, false).await);
    }
}

/// Leave a finished group vault: it comes off this device (the account and
/// the group), funds or not. The key stays part of the vault on-chain, so
/// the screen makes the person confirm their backup first.
#[tauri::command]
pub async fn group_leave(app: AppHandle, state: State<'_, AppState>, account: String) -> Result<()> {
    state.check_screen()?;
    let v = vault_for_account(&state, &account)
        .ok_or_else(|| Error::Invalid("That isn't a group vault on this phone".into()))?;
    let id = sessions_core::AccountId(account.clone());
    {
        let wallet = {
            let guard = state.inner.lock().await;
            guard.as_ref().ok_or(Error::Locked)?.wallet.clone()
        };
        wallet.remove_account(&id).await;
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.config.accounts.retain(|a| a.id() != &id);
        if u.onchain.remove(&id).is_some() {
            u.refresh_monitor();
        }
        u.config.layout.modules.retain(|m| !m.id.ends_with(&format!(":{}", id.0)));
        state.save_config(&u.config)?;
    }
    state.backup.touch();
    crate::inherit::forget_scheduled(&account);
    forget(&app, &state, &v.group_id, false).await
}

pub(crate) fn remember_name(state: &AppState, name: &str) -> Result<()> {
    let mut s = load(state);
    s.my_name = check_name(name)?;
    save(state, &s)
}

/// Remember our name for the vaults we join (sent to the group on joining).
#[tauri::command]
pub async fn group_set_name(state: State<'_, AppState>, name: String) -> Result<()> {
    let mut s = load(&state);
    s.my_name = check_name(&name)?;
    save(&state, &s)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSlot {
    pub holder: String,
    pub label: String,
}

/// Creator: who fills which slot. Closes the join code. (Kept for vaults
/// where one person holds several keys; the usual path is [`advance`],
/// which gives everyone one key as soon as all are in.)
#[tauri::command]
pub async fn group_propose(
    app: AppHandle,
    state: State<'_, AppState>,
    group_id: String,
    slots: Vec<NewSlot>,
) -> Result<GroupView> {
    state.check_screen()?;
    ready(&app, &state).await?;
    {
        let _one = SETUP_STEP.lock().await;
        propose(&app, &state, &group_id, slots).await?;
    }
    view(&app, &state, &group_id).await
}

async fn propose(app: &AppHandle, state: &AppState, group_id: &str, slots: Vec<NewSlot>) -> Result<()> {
    let network = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.network
    };
    let mut s = load(state);
    let v = s
        .vaults
        .iter_mut()
        .find(|v| v.group_id == group_id && v.creator)
        .ok_or_else(|| Error::Invalid("Only the vault's creator can set it up".into()))?;
    if v.proposal.is_some() || PROPOSED.lock().unwrap_or_else(|e| e.into_inner()).contains_key(group_id) {
        return Err(Error::Invalid("This vault is already set up".into()));
    }
    let members = marmot(app).members(group_id).await.map_err(net)?;
    if slots.len() != v.total as usize {
        return Err(Error::Invalid(format!("Assign all {} keys", v.total)));
    }
    let timer = v.timer;
    if let Some(s) = slots.iter().find(|s| !members.members.contains(&s.holder)) {
        return Err(Error::Invalid(format!("\"{}\" isn't in the group", s.label)));
    }
    let p = VaultProposal {
        id: msg::new_id(),
        name: v.name.clone(),
        threshold: v.threshold,
        slots: slots
            .iter()
            .enumerate()
            .map(|(i, s)| Slot {
                holder: s.holder.clone(),
                label: {
                    let l: String = s.label.trim().chars().take(32).collect();
                    if l.is_empty() { format!("Key {}", i + 1) } else { l }
                },
            })
            .collect(),
        network: setup::network_name(network).into(),
        timer,
    };
    setup::check_proposal(&p).map_err(Error::Invalid)?;
    v.proposal = Some(p.id.clone());
    PROPOSED.lock().unwrap_or_else(|e| e.into_inner()).insert(group_id.to_string(), p.id.clone());
    save(state, &s)?;
    send(app, group_id, &WalletMsg::Proposal(p)).await?;
    group_join::close_code(state, group_id)
}

/// Proposals this app has sent since it was opened, by group. The saved
/// vault record says the same, but it is one file rewritten whole by several
/// tasks, and a proposal forgotten there must never be sent a second time.
static PROPOSED: std::sync::Mutex<BTreeMap<String, String>> = std::sync::Mutex::new(BTreeMap::new());
/// One set-up step at a time. Until 0.1.108 the background round and a
/// screen's own call could both find "no proposal yet" and each send one,
/// with different ids; the two phones then followed different proposals and
/// the vault never finished. (The 3-second round of 0.1.104 made it likely.)
static SETUP_STEP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A setup message of ours, when it last went out and when it first did, by proposal.
type SentList = std::sync::Mutex<Vec<(String, u64, u64)>>;
/// Finalizes we've sent, so a slow echo doesn't make us send another.
static FINALIZED: SentList = std::sync::Mutex::new(Vec::new());
/// The same for this phone's own key in an inheritance vault.
static PHONE_KEYS: SentList = std::sync::Mutex::new(Vec::new());
/// A message of ours that still hasn't shown in the group after this long is
/// sent again: relays lose things, and until 0.1.99 a lost key left the
/// setup waiting until the app was restarted.
/// For its first minute a message is tried again quickly, so a set-up someone
/// is watching doesn't sit on one lost message; after that slowly, so a set-up
/// left unfinished for hours doesn't keep sending to the relays.
const RESEND_SECS: u64 = 10;
const RESEND_QUICK_FOR_SECS: u64 = 60;
const RESEND_SLOW_SECS: u64 = 45;

/// Whether to send now: it hasn't gone out yet, or it went out long enough
/// ago that it would have shown by now. Notes the time when it says yes.
/// (Callers only ask while the group still lacks the message.)
fn should_send(list: &SentList, id: &str, now: u64) -> bool {
    let mut sent = list.lock().unwrap_or_else(|e| e.into_inner());
    let first = match sent.iter().find(|(p, ..)| p == id) {
        Some((_, at, first)) => {
            let wait = if now.saturating_sub(*first) < RESEND_QUICK_FOR_SECS { RESEND_SECS } else { RESEND_SLOW_SECS };
            if now.saturating_sub(*at) < wait {
                return false;
            }
            *first
        }
        None => now,
    };
    sent.retain(|(p, ..)| p != id);
    sent.push((id.to_string(), now, first));
    true
}

/// It didn't go out after all: the next round tries again.
fn not_sent(list: &SentList, id: &str) {
    list.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, ..)| p != id);
}

/// Move a vault's setup along without anyone tapping:
/// * everyone is in → the creator's app gives each person one key slot;
/// * every key is in → any key holder's app locks the vault in;
/// * locked in → each key holder's app adds the vault and says so.
///
/// Returns whether it did something.
pub(crate) async fn advance(app: &AppHandle, state: &AppState, group_id: &str) -> Result<bool> {
    let _one = SETUP_STEP.lock().await;
    let mut v = view(app, state, group_id).await?;
    if v.vault.account.is_some() {
        return Ok(false);
    }
    // The proposal says what kind of vault this is, whatever we were told
    // when we asked to join.
    if let Some(s) = &v.setup {
        if s.proposal.timer != v.vault.timer {
            let mut st = load(state);
            if let Some(x) = st.vaults.iter_mut().find(|x| x.group_id == group_id) {
                x.timer = s.proposal.timer;
                save(state, &st)?;
            }
            v.vault.timer = s.proposal.timer;
        }
    }
    match &v.setup {
        None => {
            // An inheritance vault is two people: the owner holds two of
            // its three keys.
            let people_needed = if v.vault.timer.is_some() { 2 } else { v.vault.total as usize };
            if !v.vault.creator || v.vault.proposal.is_some() || v.members.len() != people_needed {
                return Ok(false);
            }
            // Us first, then the others in the order they joined.
            let mut people: Vec<&MemberView> = v.members.iter().collect();
            people.sort_by_key(|m| m.pubkey != v.me);
            let slots = match (v.vault.timer, people.as_slice()) {
                (Some(_), [me, heir]) => vec![
                    NewSlot { holder: me.pubkey.clone(), label: format!("{}'s phone", me.name).chars().take(32).collect() },
                    NewSlot { holder: me.pubkey.clone(), label: format!("{}'s hardware wallet", me.name).chars().take(32).collect() },
                    NewSlot { holder: heir.pubkey.clone(), label: heir.name.clone() },
                ],
                _ => people
                    .into_iter()
                    .map(|m| NewSlot { holder: m.pubkey.clone(), label: m.name.clone() })
                    .collect(),
            };
            propose(app, state, group_id, slots).await?;
            Ok(true)
        }
        Some(s) if !s.finalized => {
            // An inheritance vault: this phone's key goes in by itself (the
            // owner's first slot, the heir's only one). The owner's second
            // key is the hardware wallet's, added by hand.
            if let Some(slot) = inherit_phone_slot(s, &v.my_slots) {
                if !should_send(&PHONE_KEYS, &s.proposal.id, group_join::now()) {
                    return Ok(false);
                }
                let r = async {
                    let key = crate::vault::phone_key(state).await?;
                    send(
                        app,
                        group_id,
                        &WalletMsg::Key(KeySubmission {
                            proposal: s.proposal.id.clone(),
                            slot,
                            key,
                            device: Some("This phone".into()),
                        }),
                    )
                    .await
                }
                .await;
                if r.is_err() {
                    not_sent(&PHONE_KEYS, &s.proposal.id);
                }
                return r.map(|_| true);
            }
            let holds = !v.my_slots.is_empty() || s.proposer == v.me;
            let (Some(descriptor), Some(hash)) = (s.descriptor.clone(), s.hash.clone()) else {
                return Ok(false);
            };
            if !holds || !s.all_keys_in() {
                return Ok(false);
            }
            if !should_send(&FINALIZED, &s.proposal.id, group_join::now()) {
                return Ok(false);
            }
            let r = send(
                app,
                group_id,
                &WalletMsg::Finalize(Finalize { proposal: s.proposal.id.clone(), descriptor, hash }),
            )
            .await;
            if r.is_err() {
                not_sent(&FINALIZED, &s.proposal.id);
            }
            r.map(|_| true)
        }
        Some(_) => {
            if v.my_slots.is_empty() {
                return Ok(false);
            }
            confirm(app, state, group_id).await?;
            Ok(true)
        }
    }
}

/// In an inheritance vault being set up: the slot this phone's own key
/// goes in, when it isn't in yet. The owner's first slot (the second is the
/// hardware wallet's), or the heir's one slot.
fn inherit_phone_slot(s: &SetupState, mine: &[usize]) -> Option<usize> {
    s.proposal.timer?;
    let slot = match mine {
        [0, 1] => 0,
        [2] => 2,
        _ => return None,
    };
    s.slots.get(slot)?.key.is_none().then_some(slot)
}

/// An inheritance vault being set up, and this phone's own key still isn't
/// in: send it now rather than waiting for the next round, and say why if it
/// can't go. The way out when the automatic send keeps failing.
#[tauri::command]
pub async fn group_send_phone_key(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<GroupView> {
    state.check_screen()?;
    let current = view(&app, &state, &group_id).await?;
    let Some(setup) = current.setup.as_ref().filter(|s| !s.finalized) else {
        return Ok(current);
    };
    if inherit_phone_slot(setup, &current.my_slots).is_none() {
        return Ok(current);
    }
    not_sent(&PHONE_KEYS, &setup.proposal.id);
    advance(&app, &state, &group_id).await?;
    view(&app, &state, &group_id).await
}

/// Fill one of our slots with a key (from the key picker).
#[tauri::command]
pub async fn group_submit_key(
    app: AppHandle,
    state: State<'_, AppState>,
    group_id: String,
    slot: usize,
    key: String,
    device: Option<String>,
    // "phone", "device" (a hardware wallet of ours) or "external".
    source: Option<String>,
) -> Result<GroupView> {
    state.check_screen()?;
    let current = view(&app, &state, &group_id).await?;
    let setup = current
        .setup
        .as_ref()
        .ok_or_else(|| Error::Invalid("The creator hasn't set up the keys yet".into()))?;
    if !current.my_slots.contains(&slot) {
        return Err(Error::Invalid("That key slot isn't yours".into()));
    }
    if setup.finalized {
        return Err(Error::Invalid("The vault is already finalized".into()));
    }
    // An inheritance vault: the phones' own keys go in by themselves. The
    // only key added by hand is the owner's hardware wallet's, in its slot.
    if setup.proposal.timer.is_some() && (slot != 1 || source.as_deref() != Some("device")) {
        return Err(Error::Invalid("Add your hardware wallet as the second key. This phone's key is added by itself".into()));
    }
    let network = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.network
    };
    let c = rail_onchain::multisig::Cosigner::parse(&key, network)?;
    if setup
        .slots
        .iter()
        .enumerate()
        .any(|(i, s)| i != slot && s.fingerprint.as_deref() == Some(c.fingerprint.as_str()))
    {
        return Err(Error::Invalid("That key is already in this vault. Each key needs its own device or seed".into()));
    }
    send(
        &app,
        &group_id,
        &WalletMsg::Key(KeySubmission {
            proposal: setup.proposal.id.clone(),
            slot,
            key: c.key_expression(),
            device: device.clone(),
        }),
    )
    .await?;
    {
        let mut st = load(&state);
        if let Some(v) = st.vaults.iter_mut().find(|v| v.group_id == group_id) {
            v.my_device = device.filter(|_| source.as_deref() == Some("device"));
            save(&state, &st)?;
        }
    }
    // The last key in: lock the vault in and add it here.
    for _ in 0..2 {
        if !noted("finishing the vault", advance(&app, &state, &group_id).await).unwrap_or(false) {
            break;
        }
    }
    view(&app, &state, &group_id).await
}

/// Lock in the vault once every key is in (anyone with a key; it normally
/// happens by itself, see [`advance`]).
#[tauri::command]
pub async fn group_finalize(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<GroupView> {
    state.check_screen()?;
    let current = view(&app, &state, &group_id).await?;
    if current.my_slots.is_empty() && !current.vault.creator {
        return Err(Error::Invalid("Only someone with a key in the vault can finalize".into()));
    }
    let setup = current
        .setup
        .as_ref()
        .ok_or_else(|| Error::Invalid("Set up the keys first".into()))?;
    if setup.finalized {
        return Ok(current);
    }
    let (Some(descriptor), Some(hash)) = (setup.descriptor.clone(), setup.hash.clone()) else {
        return Err(Error::Invalid("Not every key is in yet".into()));
    };
    send(
        &app,
        &group_id,
        &WalletMsg::Finalize(Finalize {
            proposal: setup.proposal.id.clone(),
            descriptor,
            hash,
        }),
    )
    .await?;
    view(&app, &state, &group_id).await
}

/// Add the finished vault to this wallet and tell the group (the app does
/// this by itself once the vault is locked in; see [`advance`]).
#[tauri::command]
pub async fn group_confirm(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<AccountInfo> {
    state.check_screen()?;
    confirm(&app, &state, &group_id).await
}

async fn confirm(app: &AppHandle, state: &AppState, group_id: &str) -> Result<AccountInfo> {
    let current = view(app, state, group_id).await?;
    let setup = current
        .setup
        .clone()
        .filter(|s| s.finalized)
        .ok_or_else(|| Error::Invalid("The vault isn't finalized yet".into()))?;
    let names: BTreeMap<String, String> = current
        .members
        .iter()
        .map(|m| (m.pubkey.clone(), m.name.clone()))
        .collect();

    let mut s = load(state);
    let mine_device = s.vaults.iter().find(|v| v.group_id == group_id).and_then(|v| v.my_device.clone());
    let existing = s
        .vaults
        .iter()
        .find(|v| v.group_id == group_id)
        .and_then(|v| v.account.clone());
    let id = match existing {
        Some(id) => sessions_core::AccountId(id),
        None => {
            let spec = {
                let mut guard = state.inner.lock().await;
                let u = guard.as_mut().ok_or(Error::Locked)?;
                let mut spec = crate::vault::build(
                    u,
                    crate::vault::NewVault {
                        name: setup.proposal.name.clone(),
                        timer: setup.proposal.timer,
                        threshold: setup.proposal.threshold,
                        keys: setup
                            .slots
                            .iter()
                            .map(|x| crate::vault::NewKey {
                                key: x.key.clone().unwrap_or_default(),
                                label: x.label.clone(),
                                // Our own key on a hardware wallet signs through
                                // that device; the phone's own is recognised
                                // by `vault::build`.
                                source: match (&mine_device, x.holder == current.me) {
                                    (Some(d), true) => KeySource::Device { device: d.clone() },
                                    _ => KeySource::External,
                                },
                            })
                            .collect(),
                    },
                )?;
                if let AccountSpec::Multisig { keys, coordination, .. } = &mut spec {
                    *coordination = Coordination::Group { group_id: group_id.to_string() };
                    for (k, slot) in keys.iter_mut().zip(&setup.slots) {
                        k.holder = Some(KeyHolder {
                            npub: crate::nostr_id::npub(&slot.holder)?,
                            name: names.get(&slot.holder).cloned(),
                        });
                    }
                }
                spec
            };
            let id = state.add_account(spec).await?;
            // A finished vault goes into the backup straight away.
            state.backup.touch();
            if let Some(v) = s.vaults.iter_mut().find(|v| v.group_id == group_id) {
                v.account = Some(id.to_string());
                v.proposal = Some(setup.proposal.id.clone());
                v.threshold = setup.proposal.threshold;
                v.total = setup.slots.len() as u8;
                v.hash = setup.hash.clone();
                v.timer = setup.proposal.timer;
            }
            save(state, &s)?;
            id
        }
    };
    send(
        app,
        group_id,
        &WalletMsg::Confirm(Confirm {
            proposal: setup.proposal.id.clone(),
            hash: setup.hash.clone().unwrap_or_default(),
            address: setup.first_address.clone().unwrap_or_default(),
        }),
    )
    .await?;
    let wallet = state
        .inner
        .lock()
        .await
        .as_ref()
        .ok_or(Error::Locked)?
        .wallet
        .clone();
    wallet.account(&id).await?.info().await
}

/// Account ids of the vaults run as group vaults (for their icon).
#[tauri::command]
pub async fn group_accounts(state: State<'_, AppState>) -> Result<Vec<String>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.config
        .accounts
        .iter()
        .filter_map(|a| match a {
            AccountSpec::Multisig {
                id,
                coordination: Coordination::Group { .. },
                ..
            } => Some(id.to_string()),
            _ => None,
        })
        .collect())
}

// ---- The background pump --------------------------------------------------

/// A vault still being set up, for its card on the home screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupTile {
    pub group_id: String,
    pub name: String,
    pub creator: bool,
    /// "inviting" (people still joining), "keys" (keys being added),
    /// "abandoned" (everyone else has left: it can't be finished).
    pub stage: String,
    pub people: u8,
    pub keys_in: u8,
    pub total: u8,
    /// Our key isn't in yet (or, for the creator, someone is asking to join).
    pub needs_me: bool,
}

/// What a finished group vault is waiting on, for its badges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultBadge {
    pub account: String,
    pub group_id: String,
    /// Payments waiting for our signature.
    pub needs_me: u32,
    /// Chat messages not read here yet.
    pub unread: u32,
    /// Payments the group has sent (the screen reloads when it grows).
    pub sent: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub setups: Vec<SetupTile>,
    pub vaults: Vec<VaultBadge>,
}

/// Whether this wallet has anything to do with group vaults. When it
/// doesn't, group messaging is never started (no relay connections).
pub(crate) fn in_use(state: &AppState) -> bool {
    !load(state).vaults.is_empty() || !group_join::load(state).requested.is_empty()
}

/// One round: take up invites we asked for, move setups along, and work out
/// the cards and badges. Reads what group messaging already holds on the
/// device; it sends nothing to a relay unless a setup step is due.
pub(crate) async fn pump(app: &AppHandle, state: &AppState) -> Result<Summary> {
    if !marmot(app).available() || !in_use(state) {
        return Ok(Summary::default());
    }
    let listed = list(app, state).await?;
    let mut out = Summary::default();
    for v in &listed.vaults {
        if listed.gone.contains(&v.group_id) {
            continue;
        }
        if let Some(account) = &v.account {
            let (needs_me, unread, sent) = crate::group_spend::badges(app, state, v, account).await.unwrap_or((0, 0, 0));
            out.vaults.push(VaultBadge { account: account.clone(), group_id: v.group_id.clone(), needs_me, unread, sent });
            continue;
        }
        // Everyone else has left this vault (or its organizer deleted it):
        // it can't be finished, so nothing is tried or sent for it, and it
        // doesn't keep the round fast. The screen says so and offers Remove.
        if let Ok(seen) = view(app, state, &v.group_id).await {
            if seen.abandoned {
                out.setups.push(SetupTile {
                    group_id: v.group_id.clone(),
                    name: seen.vault.name.clone(),
                    creator: seen.vault.creator,
                    stage: "abandoned".into(),
                    people: seen.members.len() as u8,
                    keys_in: seen.setup.as_ref().map(|s| s.slots.iter().filter(|x| x.key.is_some()).count() as u8).unwrap_or(0),
                    total: seen.vault.total.max(seen.setup.as_ref().map(|s| s.slots.len() as u8).unwrap_or(0)),
                    needs_me: false,
                });
                continue;
            }
        }
        // A setup has up to three moves to make in a row (this phone's key,
        // locking the vault in, adding it here). One a round made the
        // finish take most of a minute; do what is ready now.
        for _ in 0..3 {
            if !matches!(noted("moving the setup along", advance(app, state, &v.group_id).await), Ok(true)) {
                break;
            }
        }
        let Ok(now) = view(app, state, &v.group_id).await else { continue };
        if let Some(account) = &now.vault.account {
            out.vaults.push(VaultBadge { account: account.clone(), group_id: v.group_id.clone(), needs_me: 0, unread: 0, sent: 0 });
            continue;
        }
        let (stage, keys_in, needs_me) = match &now.setup {
            None => ("inviting", 0, false),
            Some(s) => (
                "keys",
                s.slots.iter().filter(|x| x.key.is_some()).count() as u8,
                match s.proposal.timer {
                    // An inheritance vault: the phones' keys add themselves;
                    // only the owner's hardware key is added by hand.
                    Some(_) => now.my_slots.contains(&1) && s.slots[1].key.is_none(),
                    None => now.my_slots.iter().any(|i| s.slots[*i].key.is_none()),
                },
            ),
        };
        if needs_me && first_notice(state, &format!("key:{}", v.group_id)) && state.alerts.settings().notify {
            let title = format!("{}: add your key", now.vault.name);
            tauri_plugin_alerts::post(&tauri_plugin_alerts::Notice {
                key: &format!("key:{}", v.group_id),
                title: &title,
                body: "Everyone is in. Open the vault to add your key.",
                public_title: "A vault needs you",
            });
        }
        out.setups.push(SetupTile {
            group_id: v.group_id.clone(),
            name: now.vault.name.clone(),
            creator: now.vault.creator,
            stage: stage.into(),
            people: now.members.len() as u8,
            keys_in,
            total: match (&now.setup, now.vault.timer) {
                // Still inviting an inheritance vault's heir: two people.
                (None, Some(_)) => 2,
                _ => now.vault.total.max(now.setup.as_ref().map(|s| s.slots.len() as u8).unwrap_or(0)),
            },
            needs_me,
        });
    }
    Ok(out)
}

/// The cards and badges right now (also what `group://changed` carries).
#[tauri::command]
pub async fn group_summary(app: AppHandle, state: State<'_, AppState>) -> Result<Summary> {
    state.check_screen()?;
    pump(&app, &state).await
}

/// Seconds between rounds of the group vault loop, and while a vault is
/// still being set up on this phone.
const ROUND_SECS: u64 = 12;
const FAST_ROUND_SECS: u64 = 3;

/// Runs for the life of the app: while the wallet is open and has a group
/// vault, pump every few seconds and tell the screen when something changed.
pub async fn run(app: AppHandle) {
    use tauri::Emitter;
    let mut last: Option<Summary> = None;
    // While a vault is being set up here, look four times as often: each
    // phone waits on the other's last message, and two slow rounds in a row
    // made a finished vault take most of a minute to show. A round only
    // reads what the messaging library has already stored on this phone;
    // what it sends is paced by `should_send`, not by the round.
    let mut setting_up = false;
    let mut waited: u64 = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(if setting_up { FAST_ROUND_SECS } else { ROUND_SECS })).await;
        let state = app.state::<AppState>();
        if state.inner.lock().await.is_none() {
            last = None;
            setting_up = false;
            continue;
        }
        // Inheritance vaults: key checks, and reminders that have come due.
        // These keep their own pace, about every twelve seconds.
        waited += if setting_up { FAST_ROUND_SECS } else { ROUND_SECS };
        if waited >= ROUND_SECS {
            waited = 0;
            crate::inherit::tick(&app, &state).await;
        }
        match pump(&app, &state).await {
            Ok(now) => {
                // A vault nobody else is in any more has nothing to wait for.
                setting_up = now.setups.iter().any(|s| s.stage != "abandoned");
                if last.as_ref() != Some(&now) {
                    let _ = app.emit("group://changed", &now);
                    last = Some(now);
                }
            }
            Err(Error::Locked) => {}
            Err(e) => {
                let _ = noted::<()>("checking the group vaults", Err(e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_message_that_never_shows_is_sent_again() {
        let list: SentList = std::sync::Mutex::new(Vec::new());
        // The first time: send. Straight after: wait for it to show.
        assert!(should_send(&list, "p1", 1_000));
        assert!(!should_send(&list, "p1", 1_005));
        assert!(!should_send(&list, "p1", 1_000 + RESEND_SECS - 1));
        // Still not in the group after the wait: send again, and wait again.
        assert!(should_send(&list, "p1", 1_000 + RESEND_SECS));
        assert!(!should_send(&list, "p1", 1_000 + RESEND_SECS + 5));
        // A send that failed is tried again on the next round.
        not_sent(&list, "p1");
        assert!(should_send(&list, "p1", 1_000 + RESEND_SECS + 6));
        // Other vaults are their own.
        assert!(should_send(&list, "p2", 1_000));
        assert_eq!(list.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_vault_everyone_else_left_is_called_abandoned_only_once_it_stays_that_way() {
        let since = std::sync::Mutex::new(BTreeMap::new());
        let me = "me".to_string();
        let both = vec![me.clone(), "them".to_string()];
        let mine = vec![me.clone()];
        // An unread group (no members at all) is no answer.
        assert!(!only_me(&[], &me));
        assert!(!only_me(&both, &me));
        assert!(only_me(&mine, &me));
        // Alone, but only just: not yet.
        assert!(!alone_for(&since, "g", true, 1_000));
        assert!(!alone_for(&since, "g", true, 1_000 + ALONE_GRACE_SECS - 1));
        assert!(alone_for(&since, "g", true, 1_000 + ALONE_GRACE_SECS));
        // Someone is back: forgotten, and the wait starts over next time.
        assert!(!alone_for(&since, "g", false, 1_100));
        assert!(!alone_for(&since, "g", true, 1_101));
        assert!(alone_for(&since, "g", true, 1_101 + ALONE_GRACE_SECS));
        // Other vaults are their own.
        assert!(!alone_for(&since, "h", true, 2_000));
    }

    fn test_vault() -> GroupVault {
        GroupVault { group_id: "g".into(), name: "Family vault".into(), threshold: 2, total: 3, creator: false, proposal: None, account: None, names: BTreeMap::new(), created: 0, hash: None, my_device: None, timer: Some(144) }
    }

    #[test]
    fn an_organizer_still_inviting_is_alone_by_design() {
        let vault = |creator: bool, proposal: Option<&str>| GroupVault { creator, proposal: proposal.map(str::to_string), ..test_vault() };
        assert!(!others_expected(&vault(true, None), false));
        assert!(others_expected(&vault(true, Some("p")), false));
        assert!(others_expected(&vault(true, None), true));
        assert!(others_expected(&vault(false, None), false));
    }

    #[test]
    fn re_sends_are_quick_for_a_minute_then_slow() {
        let list: SentList = std::sync::Mutex::new(Vec::new());
        let mut at = 5_000;
        assert!(should_send(&list, "p1", at));
        // Every ten seconds while the set-up is fresh.
        while at + RESEND_SECS < 5_000 + RESEND_QUICK_FOR_SECS {
            assert!(!should_send(&list, "p1", at + RESEND_SECS - 1));
            at += RESEND_SECS;
            assert!(should_send(&list, "p1", at));
        }
        // Past the first minute: the long wait, however long it stays unfinished.
        assert!(!should_send(&list, "p1", at + RESEND_SECS));
        assert!(!should_send(&list, "p1", at + RESEND_SLOW_SECS - 1));
        at += RESEND_SLOW_SECS;
        assert!(should_send(&list, "p1", at));
        assert!(!should_send(&list, "p1", at + RESEND_SECS));
        assert!(should_send(&list, "p1", at + RESEND_SLOW_SECS));
    }

    #[test]
    fn late_joiners_get_names_from_the_key_slots() {
        let mut names = BTreeMap::from([("b".to_string(), "Spare".to_string())]);
        fill_names(&mut names, [("a", "Main"), ("b", "Other"), ("c", "Someone"), ("d", " ")].into_iter());
        assert_eq!(names.get("a").map(String::as_str), Some("Main"));
        // What a member said about themselves wins.
        assert_eq!(names.get("b").map(String::as_str), Some("Spare"));
        assert!(!names.contains_key("c") && !names.contains_key("d"));
    }

    #[test]
    fn an_inheritance_vaults_phone_key_goes_in_by_itself() {
        use sessions_group::setup::SlotState;
        let slot = |holder: &str, key: Option<&str>| SlotState { holder: holder.into(), label: String::new(), key: key.map(String::from), fingerprint: None, device: None, confirmed: false };
        let setup = |timer: Option<u16>, keys: [Option<&str>; 3]| SetupState {
            proposal: VaultProposal { id: "p".into(), name: "Family".into(), threshold: 2, slots: Vec::new(), network: "bitcoin".into(), timer },
            proposer: "a".into(),
            slots: vec![slot("a", keys[0]), slot("a", keys[1]), slot("b", keys[2])],
            descriptor: None,
            hash: None,
            first_address: None,
            finalized: false,
            ready: false,
            problems: Vec::new(),
        };
        let none = [None, None, None];
        // The owner's phone fills the first slot, never the hardware wallet's.
        assert_eq!(inherit_phone_slot(&setup(Some(52_560), none), &[0, 1]), Some(0));
        assert_eq!(inherit_phone_slot(&setup(Some(52_560), [Some("k"), None, None]), &[0, 1]), None);
        // The heir's phone fills the last.
        assert_eq!(inherit_phone_slot(&setup(Some(52_560), none), &[2]), Some(2));
        assert_eq!(inherit_phone_slot(&setup(Some(52_560), [None, None, Some("k")]), &[2]), None);
        // Nothing of the kind in an ordinary vault, or for someone with no slot.
        assert_eq!(inherit_phone_slot(&setup(None, none), &[0]), None);
        assert_eq!(inherit_phone_slot(&setup(None, none), &[2]), None);
        assert_eq!(inherit_phone_slot(&setup(Some(52_560), none), &[]), None);
    }

    #[test]
    fn a_tor_change_after_starting_needs_a_restart() {
        // Not started yet: whatever Tor says is fine.
        assert!(!route_differs(None, None));
        assert!(!route_differs(None, Some(9150)));
        // Started and unchanged.
        assert!(!route_differs(Some(None), None));
        assert!(!route_differs(Some(Some(9150)), Some(9150)));
        // Started direct, Tor now on; started on Tor, now off or on another port.
        assert!(route_differs(Some(None), Some(9150)));
        assert!(route_differs(Some(Some(9150)), None));
        assert!(route_differs(Some(Some(9150)), Some(9151)));
    }

    #[test]
    fn a_blank_failure_still_says_something() {
        assert_eq!(net(String::new()).to_string(), "Group messaging failed without giving a reason");
        assert_eq!(net("  \n".into()).to_string(), "Group messaging failed without giving a reason");
        assert_eq!(net("relay closed".into()).to_string(), "relay closed");
        assert_eq!(reason(""), "no reason given");
        assert_eq!(reason(" signing in: timed out "), "signing in: timed out");
    }

    #[test]
    fn keys_are_taken_out_of_messages() {
        let hex = "a".repeat(64);
        let nsec = format!("nsec1{}", "q".repeat(58));
        let said = scrub(&format!("signing in: bad key {nsec} for {hex}, relay wss://nos.lol"));
        assert_eq!(said, "signing in: bad key [hidden] for [hidden], relay wss://nos.lol");
        // Ordinary words and short hex stay.
        assert_eq!(scrub("error 0xdeadbeef in nsecurity"), "error 0xdeadbeef in nsecurity");
    }

    #[test]
    fn support_details_say_whether_messages_arrive() {
        use tauri_plugin_marmot::{Recovery, RelayHealth};
        let h = RelayHealth { total: 4, connected: 0, connecting: 1, disconnected: 3, attempts: 9, successes: 2, forwarder_running: false };
        assert_eq!(relay_line(Ok(&h)), "Relays: 0 of 4 connected, 1 connecting, 3 disconnected (2 of 9 connection tries worked). Listening for new messages: NO\n");
        assert_eq!(relay_line(Err("no answer".into())), "Relays: not reported (no answer)\n");
        let fine = Recovery::default();
        assert_eq!(vault_line(1, Ok(&fine), Ok((7, Some(1_000))), 1_090), "Vault 1: 7 vault messages on this device, newest 90 s ago. In step with the group, as far as this device can tell\n");
        let stuck = Recovery { automatic_recovery_failed: true, history_may_be_incomplete: true, rejoin_invitations: 1, ..Default::default() };
        let said = vault_line(2, Ok(&stuck), Ok((3, Some(1_000))), 1_000 + 3 * 3600);
        assert_eq!(said, "Vault 2: 3 vault messages on this device, newest 3 h ago. OUT OF STEP with the group and it could not repair itself; some messages may be missing; 1 invitation(s) to rejoin waiting\n");
        assert_eq!(vault_line(1, Err("x".into()), Ok((0, None)), 5), "Vault 1: 0 vault messages on this device. In step: not reported (x)\n");
    }

    #[test]
    fn support_details_say_whose_messages_and_which_key_version() {
        use tauri_plugin_marmot::GroupState;
        assert_eq!(plans_line(1, 1, true), "Vault 1 plans: 1, this device has one saved\n");
        assert_eq!(plans_line(2, 2, false), "Vault 2 plans: 2, MORE THAN ONE (each phone follows the one the proposer's keys went to), none saved on this device\n");
        assert_eq!(plans_line(1, 0, false), "Vault 1 plans: none yet, none saved on this device\n");
        assert_eq!(stops_line((0, 0), 500), "Messaging shut down and started again: not since the app was opened\n");
        assert_eq!(stops_line((2, 400), 500), "Messaging shut down and started again: 2 time(s) since the app was opened, last 100 s ago\n");
        // The owner's phone on 2026-12-23: its own plan and two keys, nothing of the heir's.
        let own = [("me", msg::KIND_INHERIT_PROPOSAL, 900), ("me", msg::KIND_KEY, 950), ("me", msg::KIND_KEY, 990), ("me", msg::KIND_HELLO, 800)];
        assert_eq!(
            whose_line(1, Ok(&own), Some("me"), 1_000),
            "Vault 1 messages by sender: this device: 1 hello, 2 key, 1 plan (newest 10 s ago). Others (0 sender(s)): NONE\n"
        );
        let both = [("me", msg::KIND_KEY, 950), ("them", msg::KIND_INHERIT_PROPOSAL, 900), ("them", 9, 700), ("them", 4700, 700)];
        assert_eq!(
            whose_line(2, Ok(&both), Some("me"), 1_000),
            "Vault 2 messages by sender: this device: 1 key (newest 50 s ago). Others (1 sender(s)): 1 chat, 1 kind 4700, 1 plan (newest 100 s ago)\n"
        );
        assert_eq!(whose_line(1, Ok(&both), None, 1_000), "Vault 1 messages by sender: 4 in all (this device's own key not known while locked)\n");
        assert_eq!(whose_line(1, Err("x".into()), Some("me"), 1_000), "Vault 1 messages by sender: not read (x)\n");
        let fine = GroupState { epoch: 3, member_count: 2, group_relays: 3, ..Default::default() };
        assert_eq!(state_line(1, Ok(&fine), Some(2), 1_000), "Vault 1 group: key version 3, 2 member(s), 3 group relay(s). No group change waiting on a relay\n");
        let owed = GroupState { epoch: 4, member_count: 2, group_relays: 3, pending_confirmation: true, unrecoverable: true, change_owed: true, owed_relays: 2, owed_of: 3, owed_since: 700 };
        assert_eq!(
            state_line(1, Ok(&owed), Some(1), 1_000),
            "Vault 1 group: key version 4, 2 member(s) (1 listed), 3 group relay(s), INVITE NOT ACCEPTED YET, FROZEN: this copy of the group can't be repaired. A GROUP CHANGE BY THIS DEVICE IS NOT ON EVERY RELAY: owed to 2 of 3, first accepted 5 min ago\n"
        );
        assert_eq!(state_line(1, Err("x".into()), None, 0), "Vault 1 group: not reported (x)\n");
    }

    #[test]
    fn support_details_say_how_messaging_signed_in() {
        let first = (100, "asking to join".to_string(), "signing in: timed out".to_string());
        let said = support_extra(Some(&first), Some(&(Some(false), Some(false), Some("not signed out".into()))), 160);
        assert_eq!(said, "First failure: asking to join, 60 s ago: signing in: timed out\nMessaging account: receiving no, signed out no\nSign-in note: not signed out\n");
        assert_eq!(support_extra(None, Some(&(Some(true), None, None)), 0), "Messaging account: receiving yes, signed out not said\n");
        assert_eq!(support_extra(None, None, 0), "Messaging account: not started, or not reported on this device\n");
    }

    #[test]
    fn failures_are_kept_for_support_but_not_a_locked_wallet() {
        *LAST_FAILURE.lock().unwrap() = None;
        let _ = noted::<()>("asking to join", Err(Error::Locked));
        assert!(LAST_FAILURE.lock().unwrap().is_none());
        let _ = noted::<()>("asking to join", Err(Error::Invalid(String::new())));
        let kept = LAST_FAILURE.lock().unwrap().clone().unwrap();
        assert_eq!((kept.1.as_str(), kept.2.as_str()), ("asking to join", "no reason given"));
        assert!(noted("asking to join", Ok(7)).is_ok());
    }
}
