//! The always-up-to-date encrypted backup of the wallet's state (accounts,
//! hardware wallets, vaults, labels, frozen coins, layout, settings), on
//! Nostr relays. See `sessions_backup` for the format.
//!
//! * Every change to the config (and every label or freeze) calls
//!   [`Backup::touch`]; a background loop ([`run`]) uploads on the
//!   [`Scheduler`]'s timing, skipping uploads when nothing changed.
//! * At unlock the backup is checked: uploaded at once if the last one is
//!   over a day old, otherwise compared with what was last uploaded.
//! * A just-restored wallet never uploads before it has looked for its old
//!   backup (`restore_pending`), so a fresh, empty state can't replace it.
//!   The UI calls `restore_state` right after restoring; if the relays
//!   couldn't be reached the loop keeps trying.
//!
//! What's not in the backup: keys (the seed restores those), the Breez API
//! key, ecash proofs (the mint restores them from the seed, NUT-13) and
//! Spark/Lightning state (Breez restores it from the seed).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as SyncMutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sessions_backup::keys::StateKeys;
use sessions_backup::nostr::Event;
use sessions_backup::relay::Relays;
use sessions_backup::schedule::{Policy, Scheduler};
use sessions_backup::state::{self as snapshot, Snapshot};
use sessions_backup::KIND_APP_DATA;
use sessions_core::{Error, Result};

use crate::config::{write_atomic, BackupFlags, Config, SeedOrigin};
use crate::state::AppState;

/// Upload even when nothing changed if the last upload is older than this,
/// so relays that pruned it get it back.
const REFRESH_SECS: u64 = 24 * 3600;
/// While unlocked, look for changes nothing reported this often.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// A "no backup here" answer needs this many relays to say so.
pub const MIN_ANSWERS: usize = 2;
/// The UI's prefs are small; refuse anything silly.
pub const MAX_PREFS_BYTES: usize = 64 * 1024;

fn now_ms_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A device's backup flags after it takes in a backup: what this device
/// knows adds to what the backup says. One exception: when another device
/// has renewed the passkey for the current address and this one still has
/// the old passkey (or none), the backup's passkey is the one to name.
fn merge_flags(local: &BackupFlags, saved: &BackupFlags) -> BackupFlags {
    let renewed_elsewhere = saved.passkey && !saved.passkey_stale() && (!local.passkey || local.passkey_stale());
    let (credential_id, passkey_rp) = if renewed_elsewhere {
        (saved.credential_id.clone(), saved.passkey_rp.clone())
    } else {
        (
            local.credential_id.clone().or(saved.credential_id.clone()),
            local.passkey_rp.clone().or(saved.passkey_rp.clone()),
        )
    };
    BackupFlags {
        passkey: local.passkey || saved.passkey,
        phrase: local.phrase || saved.phrase,
        seed_origin: saved.seed_origin,
        credential_id,
        passkey_rp,
        last_tested_at: local.last_tested_at,
    }
}

/// `backup_status` and the `backup://status` event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    pub passkey: bool,
    pub phrase: bool,
    pub seed_origin: SeedOrigin,
    /// The passkey was made for the address used before 0.1.110 and can't
    /// restore this wallet until it is renewed.
    pub passkey_renew: bool,
    /// Unix seconds of the last backup that reached a relay.
    pub last_backup_at: Option<u64>,
    /// Why the last attempt failed (or a note, e.g. labels left out).
    pub last_error: Option<String>,
    /// Changes not backed up yet.
    pub pending: bool,
    /// Relays that took the last backup.
    pub relays: Vec<String>,
    /// Unix seconds of the last "Test my backup" that passed on this device.
    pub last_tested_at: Option<u64>,
}

/// `restore_state`, `restore_with_passkey` and the `backup://restored` event.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub found: bool,
    pub version: Option<u64>,
    /// Unix seconds when the restored backup was made.
    pub backed_up_at: Option<u64>,
    pub accounts: u32,
    pub labels: u32,
    pub error: Option<String>,
}

/// Bookkeeping in `backup.json` (not part of the backup).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    last_backup_at: Option<u64>,
    last_error: Option<String>,
    relays: Vec<String>,
    /// Version of the last snapshot uploaded or restored.
    version: u64,
    /// Content hash of the last upload.
    hash: Option<String>,
    last_created_at: u64,
    /// The seed envelope (sealed phrase under a passkey), re-published with
    /// every backup so relays keep it, and carried inside the backup.
    envelope: Option<Event>,
    /// Restored wallet that hasn't found (or ruled out) its old backup yet.
    #[serde(default)]
    restore_pending: bool,
    /// This device, among the wallet's linked devices.
    #[serde(default)]
    device_id: Option<String>,
    /// The last "use this device's setup" applied (or sent) here.
    #[serde(default)]
    replace_token: Option<String>,
    /// When this device last pulled the other devices' changes (Unix secs).
    #[serde(default)]
    last_sync_at: Option<u64>,
    /// Devices removed from the linked list here (id → when, Unix secs).
    /// Kept until every device has the removal (see `removed_devices`).
    #[serde(default)]
    removed_devices: std::collections::BTreeMap<String, u64>,
    /// This device's ecash counter range (see `ecash_slot`).
    #[serde(default)]
    ecash_slot: Option<u32>,
}

type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;

struct Inner {
    keys: Option<Arc<StateKeys>>,
    sched: Scheduler,
    saved: Saved,
    flags: BackupFlags,
    relay_urls: Vec<String>,
    /// Upload even if unchanged (Back up now, stale backup).
    force_upload: bool,
    last_check_ms: u64,
    last_emitted: Option<BackupStatus>,
    /// When the relays were last checked for other devices' changes.
    last_pull_ms: Option<u64>,
    /// A "use this device's setup" waiting to go out with the next upload.
    send_token: Option<String>,
}

pub struct Backup {
    path: PathBuf,
    inner: SyncMutex<Inner>,
    wake: tokio::sync::Notify,
    emit: OnceLock<Emit>,
    relays: Relays,
    origin: tokio::time::Instant,
    /// This device's ecash counters (keyset id → next counter), shared with
    /// the other linked devices so their scans reach this device's ecash.
    ecash_counters: SyncMutex<std::collections::BTreeMap<String, u32>>,
    /// One restore at a time (the UI and the loop may both try).
    restoring: tokio::sync::Mutex<()>,
    /// False in tests: never touch the network.
    online: bool,
}

impl Backup {
    /// Bookkeeping from `<root>/backup.json`; flags and relays from the
    /// config on disk, until unlock. `online: false` never uses the network.
    pub fn new(root: &std::path::Path, online: bool) -> Self {
        let path = root.join("backup.json");
        let saved: Saved = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let config = Config::load(&root.join("config.json")).ok().flatten();
        Backup {
            path,
            inner: SyncMutex::new(Inner {
                keys: None,
                sched: Scheduler::new(Policy::default()),
                saved,
                flags: config
                    .as_ref()
                    .map(|c| c.backup.clone())
                    .unwrap_or_else(BackupFlags::new_phrase),
                relay_urls: config
                    .map(|c| c.backup_relays)
                    .unwrap_or_else(sessions_backup::default_relays),
                force_upload: false,
                last_check_ms: 0,
                last_emitted: None,
                last_pull_ms: None,
                send_token: None,
            }),
            wake: tokio::sync::Notify::new(),
            emit: OnceLock::new(),
            relays: Relays::default(),
            origin: tokio::time::Instant::now(),
            restoring: tokio::sync::Mutex::new(()),
            ecash_counters: SyncMutex::new(Default::default()),
            online,
        }
    }

    /// Events to the UI (`backup://status`, `backup://restored`).
    pub fn set_emitter(&self, emit: Emit) {
        let _ = self.emit.set(emit);
    }

    pub fn relays(&self) -> &Relays {
        &self.relays
    }

    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn status_of(i: &Inner) -> BackupStatus {
        BackupStatus {
            passkey: i.flags.passkey,
            phrase: i.flags.phrase,
            seed_origin: i.flags.seed_origin,
            passkey_renew: i.flags.passkey_stale(),
            last_backup_at: i.saved.last_backup_at,
            last_error: i.saved.last_error.clone(),
            pending: i.sched.pending() || i.saved.restore_pending,
            relays: i.saved.relays.clone(),
            last_tested_at: i.flags.last_tested_at,
        }
    }

    pub fn status(&self) -> BackupStatus {
        Self::status_of(&self.lock())
    }

    /// Tell the UI if the status changed since last time.
    fn changed(&self) {
        let status = {
            let mut i = self.lock();
            let s = Self::status_of(&i);
            if i.last_emitted.as_ref() == Some(&s) {
                return;
            }
            i.last_emitted = Some(s.clone());
            s
        };
        if let Some(emit) = self.emit.get() {
            emit(
                "backup://status",
                serde_json::to_value(&status).unwrap_or_default(),
            );
        }
    }

    fn persist(&self, saved: &Saved) {
        match serde_json::to_vec_pretty(saved) {
            Ok(bytes) => {
                if let Err(e) = write_atomic(&self.path, &bytes) {
                    tracing::warn!("backup: couldn't save backup.json: {e}");
                }
            }
            Err(e) => tracing::warn!("backup: {e}"),
        }
    }

    fn update_saved(&self, f: impl FnOnce(&mut Saved)) {
        let saved = {
            let mut i = self.lock();
            f(&mut i.saved);
            i.saved.clone()
        };
        self.persist(&saved);
    }

    /// Something in the backed-up state changed.
    pub fn touch(&self) {
        let now = self.now_ms();
        self.lock().sched.touch(now);
        self.wake.notify_one();
        self.changed();
    }

    /// The config was saved: pick up flags and relays, and back it up.
    pub fn config_saved(&self, config: &Config) {
        {
            let mut i = self.lock();
            i.flags = config.backup.clone();
            i.relay_urls = config.backup_relays.clone();
        }
        self.touch();
    }

    /// A new wallet on this device: forget the previous one's bookkeeping.
    /// `restored`: hold uploads until its old backup is found or ruled out.
    pub fn reset(&self, restored: bool) {
        self.update_saved(|s| {
            *s = Saved {
                restore_pending: restored,
                device_id: s.device_id.clone(),
                ..Saved::default()
            }
        });
        let _ = std::fs::remove_file(self.base_path());
        let mut i = self.lock();
        i.sched = Scheduler::new(Policy::default());
        i.force_upload = false;
    }

    /// The backup flags changed in a way that isn't backed up (the last
    /// backup test): update the status without scheduling an upload.
    pub fn flags_changed(&self, config: &Config) {
        self.lock().flags = config.backup.clone();
        self.changed();
    }

    /// Version of the snapshot last uploaded (or restored) here.
    pub fn last_version(&self) -> Option<u64> {
        Some(self.lock().saved.version).filter(|v| *v > 0)
    }

    pub fn is_online(&self) -> bool {
        self.online
    }

    /// This wallet's phrase is sealed under a passkey (a phrase wallet's
    /// passkey backup, or a passkey wallet whose passkey was renewed).
    pub fn has_envelope(&self) -> bool {
        self.lock().saved.envelope.is_some()
    }

    pub fn set_envelope(&self, envelope: Event) {
        self.update_saved(|s| s.envelope = Some(envelope));
    }

    /// Stop re-publishing the passkey envelope (passkey backup removed).
    pub fn clear_envelope(&self) {
        self.update_saved(|s| s.envelope = None);
    }

    /// Unlocked: keep the state keys, and check the backup soon.
    pub fn unlocked(&self, keys: StateKeys, config: &Config) {
        let now = self.now_ms();
        {
            let mut i = self.lock();
            i.keys = Some(Arc::new(keys));
            i.flags = config.backup.clone();
            i.relay_urls = config.backup_relays.clone();
            i.last_check_ms = now;
            let stale = i
                .saved
                .last_backup_at
                .is_none_or(|t| now_secs().saturating_sub(t) > REFRESH_SECS);
            if i.saved.restore_pending {
                // Just restored: the UI looks for the old backup first
                // (`restore_state`); the loop only steps in if it doesn't.
                i.sched.touch(now);
            } else if stale {
                i.force_upload = true;
                i.sched.force(now);
            } else {
                // Uploads only if the content changed since last time.
                i.sched.touch(now);
            }
        }
        self.wake.notify_one();
        self.changed();
    }

    pub fn locked(&self) {
        self.lock().keys = None;
    }

    /// Relays to write to, and to read from (the user's plus the defaults).
    pub fn urls(&self) -> (Vec<String>, Vec<String>) {
        let write = self.lock().relay_urls.clone();
        let mut read: Vec<String> = write.clone();
        for r in sessions_backup::default_relays() {
            if !read.contains(&r) {
                read.push(r);
            }
        }
        (write, read)
    }

    /// The upload: unchanged content is skipped unless forced or stale.
    async fn upload(&self, keys: &StateKeys, data: Value) {
        let now_s = now_secs();
        let hash = snapshot::content_hash(&data);
        let (skip, version, created_at, envelope) = {
            let mut i = self.lock();
            let forced = std::mem::take(&mut i.force_upload);
            let stale = i
                .saved
                .last_backup_at
                .is_none_or(|t| now_s.saturating_sub(t) > REFRESH_SECS);
            let unchanged = i.saved.hash.as_deref() == Some(hash.as_str());
            (
                unchanged && !forced && !stale,
                // Milliseconds: two devices writing in the same second still
                // get different versions (and newer always wins).
                (i.saved.version + 1).max(now_ms_epoch()),
                (i.saved.last_created_at + 1).max(now_s),
                i.saved.envelope.clone(),
            )
        };
        if skip {
            let now = self.now_ms();
            self.lock().sched.succeeded(now, false);
            self.changed();
            return;
        }
        let (urls, _) = self.urls();
        let sent = data.clone();
        let result = self.publish(keys, version, created_at, data, &urls).await;
        // Keep the envelope alive on the relays; its fate doesn't decide anything.
        if let Some(env) = envelope {
            let _ = self.relays.publish(&urls, &[env]).await;
        }
        let now = self.now_ms();
        match result {
            Ok((accepted, note)) => {
                self.update_saved(|s| {
                    s.last_backup_at = Some(now_secs());
                    s.last_error = note;
                    s.relays = accepted;
                    s.version = version;
                    s.hash = Some(hash);
                    s.last_created_at = created_at;
                });
                self.set_base(&sent);
                self.lock().sched.succeeded(now, true);
            }
            Err(e) => {
                tracing::warn!("backup: {e}");
                self.update_saved(|s| s.last_error = Some(e));
                self.lock().sched.failed(now);
            }
        }
        self.changed();
    }

    /// Seal, publish; returns the relays that took it and a note (labels
    /// left out), or why none did.
    async fn publish(
        &self,
        keys: &StateKeys,
        version: u64,
        created_at: u64,
        mut data: Value,
        urls: &[String],
    ) -> std::result::Result<(Vec<String>, Option<String>), String> {
        let mut snap = Snapshot {
            version,
            created_at,
            data: data.take(),
        };
        let mut note = None;
        let events = match snapshot::encode(keys, &snap, created_at).map_err(|e| e.to_string())? {
            Ok(events) => events,
            Err(too_large) => {
                tracing::warn!(
                    "backup: {} bytes with labels, leaving labels out",
                    too_large.0
                );
                if let Some(o) = snap.data.as_object_mut() {
                    o.insert("labels".into(), Value::Object(Default::default()));
                    o.insert("labelsOmitted".into(), Value::Bool(true));
                }
                note = Some("Too many labels for the online backup: they weren't included".into());
                snapshot::encode(keys, &snap, created_at)
                    .map_err(|e| e.to_string())?
                    .map_err(|_| "The wallet's settings are too large to back up".to_string())?
            }
        };
        let results = self.relays.publish(urls, &events).await;
        let accepted: Vec<String> = results
            .iter()
            .filter(|(_, r)| r.is_ok())
            .map(|(u, _)| u.clone())
            .collect();
        if accepted.is_empty() {
            let why = results
                .iter()
                .find_map(|(_, r)| r.as_ref().err().map(|e| e.to_string()))
                .unwrap_or_else(|| "no relays configured".into());
            return Err(format!("Couldn't reach the backup servers ({why})"));
        }
        Ok((accepted, note))
    }
}

/// The state to back up, from the unlocked wallet and the label files.
pub async fn gather(state: &AppState) -> Result<Value> {
    let config = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.clone()
    };
    let mut cfg = serde_json::to_value(&config).map_err(|e| Error::Storage(e.to_string()))?;
    if let Some(o) = cfg.as_object_mut() {
        // Personal API key: not part of the backup.
        o.remove("breezApiKey");
        // Which node is in use is each device's own choice: the backup
        // names one for all (see `Config::shared_node`), and the saved
        // list travels among `layouts` (see `NODES`).
        o.insert(
            "electrumUrl".into(),
            serde_json::to_value(config.node_for_backup()).unwrap_or(Value::Null),
        );
        o.remove("sharedNode");
        o.remove("nodes");
        // The point of sale travels among `layouts` too (see `POS`).
        o.remove("pos");
        // ... and Bitcoin Well's payees and sell address (see `WELL`).
        o.remove("well");
        // ... and so does the silent payments setting (see `SILENT`).
        o.remove("silent");
        // ... and Liquid (see `LIQUID`).
        o.remove("liquid");
        // When this device last tested the backup: local, and testing must
        // not count as a change to back up.
        if let Some(b) = o.get_mut("backup").and_then(Value::as_object_mut) {
            b.remove("lastTestedAt");
        }
    }
    let mut labels = serde_json::Map::new();
    for a in &config.accounts {
        let path = state.paths.labels(a.id());
        match std::fs::read(&path) {
            Ok(bytes) => {
                if let Ok(v @ Value::Array(_)) = serde_json::from_slice::<Value>(&bytes) {
                    labels.insert(a.id().0.clone(), v);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::Storage(format!("labels: {e}"))),
        }
    }
    let envelope = state.backup.lock().saved.envelope.clone();
    let mut data = serde_json::json!({
        "format": 1,
        "config": cfg,
        "labels": labels,
        "envelope": envelope,
    });
    add_sync_fields(state, &config, &mut data);
    // The private-accounts block every wallet carries (see `hidden`).
    if let (Some(o), Ok(block)) = (
        data.as_object_mut(),
        crate::hidden::Block::load(&state.paths.hidden()),
    ) {
        o.insert(BLOCK.into(), block.to_json());
    }
    Ok(data)
}

/// The snapshot field that holds the private-accounts block.
const BLOCK: &str = "block";

fn block_of(data: Option<&Value>) -> Option<crate::hidden::Block> {
    data.and_then(|d| d.get(BLOCK))
        .and_then(crate::hidden::Block::from_json)
}

/// One pass of the loop: restore first if a restored wallet hasn't yet,
/// else upload if due.
async fn tick(state: &AppState) {
    let b = &state.backup;
    let (pending_restore, keys) = {
        let i = b.lock();
        (i.saved.restore_pending, i.keys.clone())
    };
    let Some(keys) = keys else { return };
    if !pending_restore && b.pull_due() {
        if let Err(e) = pull(state, &keys, false).await {
            tracing::debug!("sync: {e}");
        }
    }
    let now = b.now_ms();
    {
        let mut i = b.lock();
        if now.saturating_sub(i.last_check_ms) >= CHECK_EVERY.as_millis() as u64 {
            i.last_check_ms = now;
            i.sched.touch(now);
        }
        if !i.sched.start(now) {
            return;
        }
    }
    if pending_restore {
        let (r, applied) = restore(state).await;
        let now = b.now_ms();
        let mut i = b.lock();
        if i.saved.restore_pending {
            // Still couldn't reach the relays: back off and try again.
            i.sched.failed(now);
        } else {
            i.sched.cancel();
            i.sched.touch(now);
        }
        drop(i);
        if applied {
            if let Some(emit) = b.emit.get() {
                emit(
                    "backup://restored",
                    serde_json::to_value(&r).unwrap_or_default(),
                );
            }
        }
        b.changed();
        return;
    }
    // Take in the other devices' changes first, so this upload can't undo them.
    let _ = pull(state, &keys, false).await;
    match gather(state).await {
        Ok(data) => b.upload(&keys, data).await,
        Err(e) => {
            tracing::debug!("backup: not now: {e}");
            b.lock().sched.cancel();
        }
    }
}

/// The background loop (running app only).
pub async fn run(state: &AppState) {
    let b = &state.backup;
    loop {
        tick(state).await;
        let wait = {
            let i = b.lock();
            let now = b.now_ms();
            let pull = b.pull_every(&i);
            match (i.keys.is_some(), i.sched.next_due()) {
                (true, Some(due)) => Duration::from_millis(due.saturating_sub(now)).min(pull),
                (true, None) => CHECK_EVERY.min(pull),
                // Locked: wait for unlock to wake us.
                (false, _) => Duration::from_secs(3600),
            }
        };
        tokio::select! {
            _ = b.wake.notified() => {}
            _ = tokio::time::sleep(wait.max(Duration::from_millis(200))) => {}
        }
    }
}

/// Back up now, whatever the timers say, and wait for the result.
pub async fn backup_now(state: &AppState) -> Result<BackupStatus> {
    let b = &state.backup;
    if !b.online {
        return Err(Error::Unsupported("back up while offline".into()));
    }
    let keys = b.lock().keys.clone().ok_or(Error::Locked)?;
    if b.lock().saved.restore_pending {
        let (r, _) = restore(state).await;
        if b.lock().saved.restore_pending {
            return Err(Error::Invalid(r.error.unwrap_or_else(|| {
                "Couldn't reach the backup servers. Try again".into()
            })));
        }
    }
    let now = b.now_ms();
    let go = {
        let mut i = b.lock();
        let go = i.sched.start_now(now);
        if go {
            i.force_upload = true;
        }
        go
    };
    if go {
        match gather(state).await {
            Ok(data) => b.upload(&keys, data).await,
            Err(e) => {
                b.lock().sched.cancel();
                return Err(e);
            }
        }
    }
    Ok(b.status())
}

/// Flush a pending backup as the wallet locks (keys go with the lock).
pub async fn flush_on_lock(state: &AppState) {
    let b = state.backup.clone();
    if !b.online {
        return;
    }
    let (keys, go) = {
        let mut i = b.lock();
        let keys = i.keys.clone();
        let go = keys.is_some()
            && !i.saved.restore_pending
            && i.sched.pending()
            && i.sched.start_now(b.now_ms());
        (keys, go)
    };
    let (Some(keys), true) = (keys, go) else {
        return;
    };
    match gather(state).await {
        Ok(data) => {
            tokio::spawn(async move { b.upload(&keys, data).await });
        }
        Err(_) => b.lock().sched.cancel(),
    }
}

/// Find this seed's state backup on the relays and apply it. Never fails:
/// what happened is in the result.
pub async fn restore_state(state: &AppState) -> RestoreResult {
    restore(state).await.0
}

/// Accounts and labels in a snapshot.
pub(crate) fn counts(snap: &Snapshot) -> (u32, u32) {
    let accounts = snap.data["config"]["accounts"]
        .as_array()
        .map_or(0, |a| a.len() as u32);
    let labels = snap.data["labels"].as_object().map_or(0, |m| {
        m.values()
            .filter_map(Value::as_array)
            .map(|a| a.len() as u32)
            .sum()
    });
    (accounts, labels)
}

/// [`restore_state`], and whether this call applied the backup.
async fn restore(state: &AppState) -> (RestoreResult, bool) {
    let b = &state.backup;
    if !b.online {
        return (
            RestoreResult {
                error: Some("offline".into()),
                ..Default::default()
            },
            false,
        );
    }
    let _one = b.restoring.lock().await;
    let keys = {
        let guard = state.inner.lock().await;
        let Some(u) = guard.as_ref() else {
            return (
                RestoreResult {
                    error: Some(Error::Locked.to_string()),
                    ..Default::default()
                },
                false,
            );
        };
        match u
            .seed
            .master_xpriv(u.config.network)
            .and_then(|m| StateKeys::from_master(&m))
        {
            Ok(k) => k,
            Err(e) => {
                return (
                    RestoreResult {
                        error: Some(e.to_string()),
                        ..Default::default()
                    },
                    false,
                )
            }
        }
    };
    let (_, urls) = b.urls();
    let answers = b
        .relays
        .fetch(&urls, &keys.nostr.public_hex(), KIND_APP_DATA)
        .await;
    let reached = answers.iter().filter(|(_, r)| r.is_ok()).count();
    let events: Vec<Event> = answers
        .into_iter()
        .filter_map(|(_, r)| r.ok())
        .flatten()
        .collect();
    let Some(snap) = snapshot::decode(&keys, &events) else {
        if reached >= MIN_ANSWERS.min(urls.len()) {
            // Nothing there: a wallet that was never backed up.
            b.update_saved(|s| s.restore_pending = false);
            b.changed();
            return (RestoreResult::default(), false);
        }
        return (
            RestoreResult {
                error: Some("Couldn't reach the backup servers".into()),
                ..Default::default()
            },
            false,
        );
    };
    let found = |error: Option<String>| {
        let (accounts, labels) = counts(&snap);
        RestoreResult {
            found: true,
            version: Some(snap.version),
            backed_up_at: Some(snap.created_at),
            accounts,
            labels,
            error,
        }
    };
    let local_version = b.lock().saved.version;
    if snap.version <= local_version && !b.lock().saved.restore_pending {
        // Already applied (e.g. the backup loop got there first), or this
        // device is newer.
        return (found(None), false);
    }
    match apply(state, &snap).await {
        Ok((accounts, labels)) => (
            RestoreResult {
                accounts,
                labels,
                ..found(None)
            },
            true,
        ),
        Err(e) => {
            // Uploads stay held: replacing a backup this version can't read
            // would lose it.
            let msg = format!("Couldn't restore the backup: {e}");
            b.update_saved(|s| s.last_error = Some(msg.clone()));
            b.changed();
            (found(Some(msg)), false)
        }
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Replace this wallet's config and labels with the snapshot's, keeping
/// what's local (Breez key), then reopen the accounts. Returns (accounts, labels).
pub(crate) async fn apply(state: &AppState, snap: &Snapshot) -> Result<(u32, u32)> {
    let mut restored: Config = serde_json::from_value(
        snap.data
            .get("config")
            .cloned()
            .ok_or_else(|| Error::Storage("backup has no settings".into()))?,
    )
    .map_err(|e| Error::Storage(format!("backup settings: {e}")))?;

    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    if restored.network != u.config.network {
        return Err(Error::Network(
            "the backup is for a different bitcoin network".into(),
        ));
    }
    // Local only.
    restored.breez_api_key = u.config.breez_api_key.clone();
    // The node. The backup names one; this device keeps the one it's on,
    // unless it's a restored wallet reading its backup for the first time,
    // which starts where the backup says (as every restore did before
    // 0.1.78).
    let first_restore = state.backup.lock().saved.restore_pending;
    restored.shared_node = Some(crate::config::SharedNode {
        url: restored.electrum_url.clone(),
    });
    if !first_restore {
        restored.electrum_url = u.config.electrum_url.clone();
    }
    // The saved nodes; a snapshot from a version without them leaves ours.
    restored.nodes = snap
        .data
        .pointer(&format!("/layouts/{NODES}/saved"))
        .and_then(|l| serde_json::from_value(l.clone()).ok())
        .unwrap_or_else(|| u.config.nodes.clone());
    restored.tidy_nodes();
    // The point of sale; likewise a snapshot without it leaves ours.
    restored.pos = snap
        .data
        .pointer(&format!("/layouts/{POS}"))
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_else(|| u.config.pos.clone());
    // Bitcoin Well's payees and sell address; likewise. An address that
    // arrives here is not trusted by arriving: this device pays it only
    // after confirming it for itself (`bitcoinwell::standing`).
    restored.well = snap
        .data
        .pointer(&format!("/layouts/{WELL}"))
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_else(|| u.config.well.clone());
    // Silent payments; likewise. (The accounts are reopened below, which
    // is where a changed setting takes effect.)
    restored.silent = snap
        .data
        .pointer(&format!("/layouts/{SILENT}"))
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_else(|| u.config.silent.clone());
    // What this device knows adds to what the backup says.
    let (local, saved) = (&u.config.backup, &restored.backup);
    restored.backup = merge_flags(local, saved);
    if restored.backup_relays.is_empty() {
        restored.backup_relays = sessions_backup::default_relays();
    }
    // Each kind of device (phone, computer) keeps its own home screen.
    if let Some(layout) = snap
        .data
        .pointer(&format!("/layouts/{DEVICE_KIND}"))
        .and_then(|l| serde_json::from_value(l.clone()).ok())
    {
        restored.layout = layout;
    }
    // Liquid; a snapshot without it leaves ours. After the layout, because
    // an old home screen's "swap through" tile hands over to the switch.
    let liquid = snap
        .data
        .pointer(&format!("/layouts/{LIQUID}"))
        .and_then(|p| serde_json::from_value(p.clone()).ok());
    crate::liquid::from_backup(&mut restored, liquid, &u.config.liquid);

    let ids: BTreeSet<String> = restored.accounts.iter().map(|a| a.id().0.clone()).collect();
    let mut labels = 0u32;
    if let Some(map) = snap.data.get("labels").and_then(Value::as_object) {
        for (id, records) in map {
            if !safe_id(id) || !ids.contains(id) {
                continue;
            }
            let Some(list) = records.as_array() else {
                continue;
            };
            labels += list.len() as u32;
            let bytes =
                serde_json::to_vec_pretty(records).map_err(|e| Error::Storage(e.to_string()))?;
            write_atomic(&state.paths.labels(&id.as_str().into()), &bytes)?;
        }
    }
    let accounts = restored.accounts.len() as u32;
    restored.save(&state.paths.config())?;
    // A snapshot from a version without the block leaves ours alone.
    if let Some(block) = block_of(Some(&snap.data)) {
        write_atomic(&state.paths.hidden(), &block.to_bytes())?;
    }
    // Likewise the saved gift cards.
    if let Some(cards) = snap.data.pointer(&format!("/layouts/{SPEND}/cards")) {
        crate::spend::cards_from_backup(&state.paths, cards)?;
    }

    let envelope = snap
        .data
        .get("envelope")
        .and_then(|e| serde_json::from_value::<Event>(e.clone()).ok())
        .filter(Event::verify);
    state.backup.set_base(&snap.data);
    state.backup.update_saved(|s| {
        s.version = snap.version;
        s.last_sync_at = Some(now_secs());
        s.last_created_at = s.last_created_at.max(snap.created_at);
        s.last_backup_at = Some(snap.created_at);
        s.hash = None;
        s.restore_pending = false;
        if envelope.is_some() {
            s.envelope = envelope;
        }
    });

    // Reopen every account from the restored config.
    let seed = guard.take().map(|u| u.seed).ok_or(Error::Locked)?;
    drop(guard);
    state.unlock_with(seed).await?;
    Ok((accounts, labels))
}


// --- sync between linked devices ---------------------------------------------
//
// Every device on the same seed reads and writes the same backup, so the
// backup is also how linked devices stay in step. Before each upload, and
// every [`PULL_LINKED`] while more than one device is linked, a device
// fetches the newest snapshot; if another device wrote it, the two are
// merged item by item against the last snapshot this device saw (the
// "base", see `sessions_backup::merge`) and the result applied here, then
// uploaded if this device added anything.
//
// "Use this device's setup" stamps the upload with a new `replaceToken`;
// other devices replace their setup with it once instead of merging.
// Each kind of device keeps its own home-screen layout (`layouts`).

/// "phone" or "desktop": which home-screen layout this device uses.
pub const DEVICE_KIND: &str = if cfg!(any(target_os = "android", target_os = "ios")) {
    "phone"
} else {
    "desktop"
};
/// Where the saved gift cards sit among `layouts` (not a kind of device).
const SPEND: &str = "spend";
/// Where the saved, named nodes sit among `layouts` (not a kind of device).
const NODES: &str = "nodes";
/// Where the point of sale's settings sit among `layouts` (not a kind of device).
const POS: &str = "pos";
/// Where Bitcoin Well's bill payees and sell address sit among `layouts`
/// (not a kind of device).
const WELL: &str = "well";
/// Where the silent payments setting sits among `layouts` (not a kind of device).
const SILENT: &str = "silent";
/// Where the Liquid account and the "Liquid swaps" switches sit among
/// `layouts` (not a kind of device).
const LIQUID: &str = "liquid";
/// How often to look for the other devices' changes, once linked.
const PULL_LINKED: Duration = Duration::from_secs(2 * 60);
/// … and when this is the only device (picks up a new link).
const PULL_ALONE: Duration = Duration::from_secs(15 * 60);
/// Devices not seen for this long drop off the list.
const DEVICE_STALE_SECS: u64 = 90 * 24 * 3600;

impl Backup {
    fn base_path(&self) -> PathBuf {
        self.path.with_file_name("sync-base.json")
    }

    /// The last snapshot this device uploaded or took in.
    fn base(&self) -> Option<Value> {
        std::fs::read(self.base_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
    }

    fn set_base(&self, data: &Value) {
        if let Ok(bytes) = serde_json::to_vec(data) {
            let _ = write_atomic(&self.base_path(), &bytes);
        }
    }

    fn device_id(&self) -> String {
        if let Some(id) = self.lock().saved.device_id.clone() {
            return id;
        }
        let id = random_hex(8);
        self.update_saved(|s| s.device_id = Some(id.clone()));
        id
    }

    fn linked(&self) -> bool {
        self.base()
            .and_then(|b| b.get("devices").and_then(Value::as_object).map(|d| d.len()))
            .is_some_and(|n| n > 1)
    }

    fn pull_every(&self, i: &Inner) -> Duration {
        if i.keys.is_none() || i.saved.restore_pending {
            return Duration::from_secs(3600);
        }
        if self.linked() {
            PULL_LINKED
        } else {
            PULL_ALONE
        }
    }

    fn pull_due(&self) -> bool {
        let now = self.now_ms();
        let i = self.lock();
        let every = self.pull_every(&i).as_millis() as u64;
        i.last_pull_ms.is_none_or(|t| now.saturating_sub(t) >= every)
    }
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Layouts per kind of device, the linked-device list, and the replace
/// token, added to what [`gather`] collects.
fn add_sync_fields(state: &AppState, config: &Config, data: &mut Value) {
    let b = &state.backup;
    let base = b.base();
    let from_base = |k: &str| {
        base.as_ref()
            .and_then(|v| v.get(k))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let mut layouts = from_base("layouts");
    layouts.insert(
        DEVICE_KIND.into(),
        serde_json::to_value(&config.layout).unwrap_or(Value::Null),
    );
    // Saved gift cards (sealed records, see `spend`). They ride in this map
    // because every version copies it along untouched: a field of their own
    // would be dropped by an older linked device, which would then upload a
    // backup without it, and the two would trade uploads forever.
    if let Some(cards) = crate::spend::cards_for_backup(&state.paths) {
        layouts.insert(SPEND.into(), serde_json::json!({ "cards": cards }));
    }
    // The saved nodes, for the same reason. A device that has none of its
    // own to say passes along what the others saved.
    if !config.nodes.is_empty() || layouts.contains_key(NODES) {
        layouts.insert(NODES.into(), serde_json::json!({ "saved": config.nodes }));
    }
    // The point of sale, for the same reason: once it has been set up
    // anywhere, its settings always travel (turned off, they say so).
    if config.pos != crate::pos::PosSettings::default() || layouts.contains_key(POS) {
        layouts.insert(POS.into(), serde_json::to_value(&config.pos).unwrap_or(Value::Null));
    }
    // Bitcoin Well's payees and sell address, for the same reason: once one
    // has been saved anywhere, they always travel (all removed, it says so).
    if config.well != sessions_spend::bitcoinwell::Shared::default() || layouts.contains_key(WELL) {
        layouts.insert(WELL.into(), serde_json::to_value(&config.well).unwrap_or(Value::Null));
    }
    // Silent payments, for the same reason: once switched on anywhere, the
    // setting always travels (switched off, it says so), with the height
    // each account started at.
    if config.silent != crate::silent::SilentSettings::default() || layouts.contains_key(SILENT) {
        layouts.insert(SILENT.into(), serde_json::to_value(&config.silent).unwrap_or(Value::Null));
    }
    // Liquid, for the same reason: once the account has been added or a
    // switch turned on anywhere, it always travels (removed, it says so).
    if config.liquid != crate::liquid::LiquidSettings::default() || layouts.contains_key(LIQUID) {
        layouts.insert(LIQUID.into(), serde_json::to_value(&config.liquid).unwrap_or(Value::Null));
    }
    let mut devices = from_base("devices");
    let today = now_secs() / 86_400 * 86_400;
    let me = b.device_id();
    devices.insert(
        me.clone(),
        serde_json::json!({
            "name": crate::link::device_name(),
            "kind": DEVICE_KIND,
            "seenAt": today,
            // For the other devices' "What uses Tor" list: how this
            // device's own Tor stood when it last synced.
            "tor": tor_word(&sessions_tor::route::current()),
        }),
    );
    devices.retain(|_, d| d["seenAt"].as_u64().is_some_and(|t| today.saturating_sub(t) < DEVICE_STALE_SECS));
    let removed = removed_devices(b, base.as_ref());
    devices.retain(|id, _| !removed.contains_key(id));
    let token = b.lock().send_token.clone().or_else(|| {
        base.as_ref()
            .and_then(|v| v.get("replaceToken"))
            .and_then(Value::as_str)
            .map(String::from)
    });
    if let Some(o) = data.as_object_mut() {
        o.insert("layouts".into(), Value::Object(layouts));
        o.insert("devices".into(), Value::Object(devices));
        o.insert(
            "removedDevices".into(),
            serde_json::to_value(&removed).unwrap_or_default(),
        );
        o.insert(
            "ecashCounters".into(),
            serde_json::to_value(b.peer_ecash_counters()).unwrap_or_default(),
        );
        o.insert(
            "ecashSlots".into(),
            serde_json::to_value(ecash_slots(b, base.as_ref())).unwrap_or_default(),
        );
        if let Some(t) = token {
            o.insert("replaceToken".into(), Value::String(t));
        }
    }
}

/// Take in another device's changes, if there are any. `take_theirs`:
/// replace this device's setup with theirs instead of merging. Returns
/// whether anything here changed.
async fn pull(state: &AppState, keys: &StateKeys, take_theirs: bool) -> Result<bool> {
    let b = &state.backup;
    if !b.online {
        return Ok(false);
    }
    b.lock().last_pull_ms = Some(b.now_ms());
    let _one = b.restoring.lock().await;
    let (urls, _) = b.urls();
    let answers = b
        .relays
        .fetch(&urls, &keys.nostr.public_hex(), KIND_APP_DATA)
        .await;
    if answers.iter().all(|(_, r)| r.is_err()) {
        return Err(Error::Invalid("Couldn't reach the backup servers".into()));
    }
    let events: Vec<Event> = answers
        .into_iter()
        .filter_map(|(_, r)| r.ok())
        .flatten()
        .collect();
    let Some(remote) = snapshot::decode(keys, &events) else {
        return Ok(false);
    };
    let (local_version, applied) = {
        let i = b.lock();
        (i.saved.version, i.saved.replace_token.clone())
    };
    if remote.version <= local_version && !take_theirs {
        b.update_saved(|s| s.last_sync_at = Some(now_secs()));
        return Ok(false);
    }
    let local = gather(state).await?;
    let token = remote
        .data
        .get("replaceToken")
        .and_then(Value::as_str)
        .map(String::from);
    let replace = take_theirs || (token.is_some() && token != applied);
    let mut merged = if replace {
        remote.data.clone()
    } else {
        sessions_backup::merge::merge(b.base().as_ref(), &local, &remote.data)
    };
    if let Some(o) = merged.as_object_mut() {
        // The private-accounts block merges slot by slot; a snapshot from a
        // version without it never removes ours.
        let ours = block_of(Some(&local));
        let block = match (ours, block_of(Some(&remote.data))) {
            (Some(l), Some(r)) if replace => Some(r).or(Some(l)),
            (Some(l), Some(r)) => Some(crate::hidden::Block::merge(
                block_of(b.base().as_ref()).as_ref(),
                &l,
                &r,
            )),
            (l, r) => l.or(r),
        };
        match block {
            Some(block) => o.insert(BLOCK.into(), block.to_json()),
            None => o.remove(BLOCK),
        };
        // This device's own home screen stays as it is.
        if let Some(mine) = local.pointer(&format!("/layouts/{DEVICE_KIND}")) {
            if let Some(l) = o.get_mut("layouts").and_then(Value::as_object_mut) {
                l.insert(DEVICE_KIND.into(), mine.clone());
            }
        }
        // A backup that had to leave labels out doesn't delete ours.
        if o.remove("labelsOmitted").is_some() {
            if let Some(l) = local.get("labels") {
                o.insert("labels".into(), l.clone());
            }
        }
    }
    let changed = merged != local;
    if changed {
        apply(
            state,
            &Snapshot {
                version: remote.version,
                created_at: remote.created_at,
                data: merged.clone(),
            },
        )
        .await?;
    }
    // What's on the relays now is the common ground.
    b.set_base(&remote.data);
    let now_local = gather(state).await?;
    let in_step = now_local == remote.data;
    b.update_saved(|s| {
        s.version = s.version.max(remote.version);
        s.last_sync_at = Some(now_secs());
        if replace {
            s.replace_token = token.clone();
        }
        // Nothing of ours to add: don't upload the same thing back.
        if in_step {
            s.hash = Some(snapshot::content_hash(&now_local));
        }
    });
    if !in_step {
        b.touch();
    }
    if changed {
        if let Some(emit) = b.emit.get() {
            emit("backup://restored", serde_json::json!({ "found": true, "accounts": 0, "labels": 0 }));
        }
    }
    b.changed();
    Ok(changed)
}

/// Version of the newest snapshot on the relays.
async fn newest_version(state: &AppState, keys: &StateKeys) -> Option<u64> {
    let b = &state.backup;
    let (urls, _) = b.urls();
    let events: Vec<Event> = b
        .relays
        .fetch(&urls, &keys.nostr.public_hex(), KIND_APP_DATA)
        .await
        .into_iter()
        .filter_map(|(_, r)| r.ok())
        .flatten()
        .collect();
    snapshot::decode(keys, &events).map(|s| s.version)
}

/// How a device's Tor stands, as it says in its own device record.
fn tor_word(route: &sessions_tor::route::Route) -> &'static str {
    match route {
        sessions_tor::route::Route::Direct => "off",
        sessions_tor::route::Route::Tor { .. } => "on",
        sessions_tor::route::Route::Blocked(_) => "failed",
    }
}

/// A device linked to this wallet.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub seen_at: Option<u64>,
    pub this_device: bool,
    /// `on`, `off` or `failed`: its Tor when it last synced. `None` for a
    /// device on a version that doesn't say (before 0.1.90).
    pub tor: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub devices: Vec<LinkedDevice>,
    pub last_sync_at: Option<u64>,
}

/// Ecash counters every linked device has published (keyset id → highest).
fn published_ecash_counters(base: Option<&Value>) -> std::collections::BTreeMap<String, u32> {
    base.and_then(|v| v.get("ecashCounters"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

impl Backup {
    /// How far the linked devices' ecash counters have got (for scans).
    pub fn peer_ecash_counters(&self) -> std::collections::BTreeMap<String, u32> {
        let mut m = published_ecash_counters(self.base().as_ref());
        for (k, v) in self.ecash_counters.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let e = m.entry(k.clone()).or_default();
            *e = (*e).max(*v);
        }
        m
    }

    /// Note this device's ecash counters. Uploads soon if one moved past
    /// what the other devices last saw: that's how they learn which ecash
    /// to fetch (they don't scan the mint for it).
    pub fn note_ecash_counters(&self, counters: std::collections::BTreeMap<String, u32>) {
        let published = published_ecash_counters(self.base().as_ref());
        let far_ahead = counters
            .iter()
            .any(|(k, v)| *v > published.get(k).copied().unwrap_or(0));
        {
            let mut mine = self.ecash_counters.lock().unwrap_or_else(|e| e.into_inner());
            for (k, v) in counters {
                let e = mine.entry(k).or_default();
                *e = (*e).max(v);
            }
        }
        if far_ahead {
            self.touch();
        }
    }
}

/// Ecash counter ranges the linked devices have taken (device id → slot):
/// the current devices' from the last snapshot, and this device's own.
fn ecash_slots(b: &Backup, base: Option<&Value>) -> std::collections::BTreeMap<String, u32> {
    let current = current_devices(b, base);
    let mut slots: std::collections::BTreeMap<String, u32> = base
        .and_then(|v| v.get("ecashSlots"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    slots.retain(|id, _| current.contains(id));
    let me = b.device_id();
    match b.lock().saved.ecash_slot {
        Some(s) => slots.insert(me, s),
        None => slots.remove(&me),
    };
    slots
}

/// Linked devices still in use (seen lately, not removed), and this one.
fn current_devices(b: &Backup, base: Option<&Value>) -> BTreeSet<String> {
    let removed = removed_devices(b, base);
    let today = now_secs() / 86_400 * 86_400;
    let mut ids: BTreeSet<String> = base
        .and_then(|v| v.get("devices").and_then(Value::as_object))
        .map(|d| {
            d.iter()
                .filter(|(id, d)| {
                    !removed.contains_key(*id)
                        && d["seenAt"].as_u64().is_some_and(|t| today.saturating_sub(t) < DEVICE_STALE_SECS)
                })
                .map(|(id, _)| id.clone())
                .collect()
        })
        .unwrap_or_default();
    ids.insert(b.device_id());
    ids
}

impl Backup {
    /// This device's ecash counter range ("slot"): linked devices share the
    /// recovery phrase, so each takes its own range of ecash counters and
    /// they never use the same outputs. The lowest slot no other device in
    /// use has; kept once taken, unless another device took the same one
    /// first (the lower device id keeps it), then the next free one up
    /// (counters only go up). 0 until this device has seen the linked
    /// devices' list (its first backup or pull), so it never picks blind:
    /// 0 is the shared range older versions use.
    pub fn ecash_slot(&self) -> u32 {
        let Some(base) = self.base() else { return 0 };
        let me = self.device_id();
        let current = current_devices(self, Some(&base));
        let theirs: std::collections::BTreeMap<String, u32> = base
            .get("ecashSlots")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        // Slot → the lowest other device id holding it.
        let mut taken: std::collections::BTreeMap<u32, String> = Default::default();
        for (id, slot) in theirs {
            if id != me && current.contains(&id) {
                let holder = taken.entry(slot).or_insert_with(|| id.clone());
                if id < *holder {
                    *holder = id;
                }
            }
        }
        let mine = self.lock().saved.ecash_slot;
        let keep = mine.filter(|m| *m >= 1 && taken.get(m).is_none_or(|holder| me < *holder));
        // Devices that update together pick together: leave the first free
        // slots to the ones without a slot yet that sort before this one,
        // which every device works out the same way.
        let ahead = if mine.is_none() {
            let holders: BTreeSet<&String> = taken.values().collect();
            current
                .iter()
                .filter(|id| **id < me && !holders.contains(id))
                .count()
        } else {
            0
        };
        let slot = keep.unwrap_or_else(|| {
            let floor = mine.unwrap_or(0);
            (floor + 1..=rail_ecash::MAX_SLOT)
                .filter(|s| !taken.contains_key(s))
                .nth(ahead)
                .unwrap_or(floor.max(1))
        });
        if mine != Some(slot) {
            tracing::info!(slot, "ecash: this device's counter range");
            self.update_saved(|s| s.ecash_slot = Some(slot));
            self.touch();
        }
        slot
    }
}

/// Devices removed from the linked list, here or on another device (id →
/// when). Never this device: one still in use that was removed by mistake
/// puts itself back. Removals are forgotten after the stale-device window,
/// by when every device has them.
fn removed_devices(b: &Backup, base: Option<&Value>) -> std::collections::BTreeMap<String, u64> {
    let me = b.device_id();
    let now = now_secs();
    let mut removed: std::collections::BTreeMap<String, u64> = base
        .and_then(|v| v.get("removedDevices"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    for (id, at) in &b.lock().saved.removed_devices {
        removed.insert(id.clone(), *at);
    }
    removed.remove(&me);
    removed.retain(|_, at| now.saturating_sub(*at) < DEVICE_STALE_SECS);
    removed
}

/// Take a device off the linked list (one that's gone: reset, replaced or
/// reinstalled). It only tidies the list: any device with the recovery
/// phrase can still use the wallet, and one still in use reappears.
pub fn remove_device(state: &AppState, id: &str) -> Result<()> {
    let b = &state.backup;
    if id == b.device_id() {
        return Err(Error::Invalid("That's this device".into()));
    }
    b.update_saved(|s| {
        s.removed_devices.insert(id.to_string(), now_secs());
    });
    b.touch();
    Ok(())
}

pub fn sync_status(state: &AppState) -> SyncStatus {
    let b = &state.backup;
    let me = b.device_id();
    let base = b.base();
    let removed = removed_devices(b, base.as_ref());
    let mut devices: Vec<LinkedDevice> = base
        .and_then(|v| v.get("devices").and_then(Value::as_object).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|(id, _)| !removed.contains_key(id))
        .map(|(id, d)| LinkedDevice {
            this_device: id == me,
            name: d["name"].as_str().unwrap_or("Device").to_string(),
            kind: d["kind"].as_str().unwrap_or("").to_string(),
            seen_at: d["seenAt"].as_u64(),
            // This device: as it is now. The others: as they last said.
            tor: if id == me {
                Some(tor_word(&sessions_tor::route::current()).to_string())
            } else {
                d["tor"].as_str().filter(|t| matches!(*t, "on" | "off" | "failed")).map(String::from)
            },
            id,
        })
        .collect();
    if !devices.iter().any(|d| d.this_device) {
        devices.push(LinkedDevice {
            id: me,
            name: crate::link::device_name().into(),
            kind: DEVICE_KIND.into(),
            seen_at: Some(now_secs()),
            this_device: true,
            tor: Some(tor_word(&sessions_tor::route::current()).to_string()),
        });
    }
    devices.sort_by_key(|d| (!d.this_device, d.name.clone()));
    SyncStatus {
        devices,
        last_sync_at: b.lock().saved.last_sync_at,
    }
}

/// Which way a resync goes.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncDirection {
    /// Merge both ways (the normal sync, now).
    Both,
    /// This device's setup replaces the others'.
    SendMine,
    /// The newest setup from another device replaces this one's.
    TakeTheirs,
}

/// Sync now: on opening the app, or "Resync" in Settings.
pub async fn sync_now(state: &AppState, direction: SyncDirection) -> Result<SyncStatus> {
    let b = &state.backup;
    if !b.online {
        return Err(Error::Unsupported("sync while offline".into()));
    }
    let keys = b.lock().keys.clone().ok_or(Error::Locked)?;
    if b.lock().saved.restore_pending {
        let _ = restore(state).await;
    }
    match direction {
        SyncDirection::Both => {
            pull(state, &keys, false).await?;
            if b.lock().sched.pending() {
                backup_now(state).await?;
            }
        }
        SyncDirection::TakeTheirs => {
            pull(state, &keys, true).await?;
        }
        SyncDirection::SendMine => {
            // Go out above whatever is there now, without taking it in.
            if let Some(v) = newest_version(state, &keys).await {
                b.update_saved(|s| s.version = s.version.max(v));
            }
            let token = random_hex(8);
            {
                let mut i = b.lock();
                i.send_token = Some(token.clone());
            }
            b.update_saved(|s| s.replace_token = Some(token));
            let r = backup_now(state).await;
            b.lock().send_token = None;
            r?;
        }
    }
    Ok(sync_status(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.1.110: which passkey a device names after taking in a backup.
    #[test]
    fn passkey_flags_merge_across_devices() {
        let rp = || Some(crate::passkey::PASSKEY_RP_ID.to_string());
        let flags = |passkey: bool, cred: Option<&str>, rp: Option<String>| BackupFlags {
            passkey,
            phrase: false,
            seed_origin: SeedOrigin::Passkey,
            credential_id: cred.map(str::to_string),
            passkey_rp: rp,
            last_tested_at: None,
        };
        // A wallet from before 0.1.110 has no address recorded: stale.
        let old: BackupFlags = serde_json::from_str(
            r#"{"passkey":true,"phrase":false,"seedOrigin":"passkey","credentialId":"old"}"#,
        )
        .unwrap();
        assert!(old.passkey_stale());
        assert!(!flags(false, None, None).passkey_stale(), "no passkey, nothing to renew");
        assert!(!flags(true, Some("new"), rp()).passkey_stale());
        // ... and writes its config back without the new field.
        assert!(!serde_json::to_string(&old).unwrap().contains("passkeyRp"));

        // Not renewed anywhere: still stale, own passkey kept.
        let m = merge_flags(&old, &old);
        assert!(m.passkey_stale());
        assert_eq!(m.credential_id.as_deref(), Some("old"));
        // Renewed on another device: this one names the new passkey.
        let m = merge_flags(&old, &flags(true, Some("new"), rp()));
        assert!(!m.passkey_stale());
        assert_eq!(m.credential_id.as_deref(), Some("new"));
        // A linked device that never had a passkey follows the backup.
        let m = merge_flags(&flags(false, None, None), &flags(true, Some("new"), rp()));
        assert!(m.passkey && !m.passkey_stale());
        assert_eq!(m.credential_id.as_deref(), Some("new"));
        // Renewed here; a backup written by an older version (or a device
        // not yet renewed) doesn't undo it.
        let m = merge_flags(&flags(true, Some("new"), rp()), &old);
        assert!(!m.passkey_stale());
        assert_eq!(m.credential_id.as_deref(), Some("new"));
        // Both on the new address: this device keeps its own.
        let m = merge_flags(&flags(true, Some("mine"), rp()), &flags(true, Some("theirs"), rp()));
        assert_eq!(m.credential_id.as_deref(), Some("mine"));
    }
    use crate::config::AccountSpec;
    use rail_onchain::descriptors;
    use sessions_core::keystore::Seed;
    use sessions_core::{LabelKind, Network};

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
    const TXID: &str = "4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b";

    fn keys() -> StateKeys {
        let seed = Seed::from_phrase(ABANDON).unwrap();
        StateKeys::from_master(&seed.master_xpriv(Network::Bitcoin).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn state_round_trips_to_a_restored_wallet() {
        // The old phone: accounts, a rename, a watch-only, a label, layout,
        // prefs, a custom server and a Breez key.
        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        let savings = a
            .add_account(AccountSpec::Savings {
                id: "savings".into(),
                name: "On-Chain".into(),
                account_index: 0,
                payjoin_receive: false,
            })
            .await
            .unwrap();
        a.rename_account(&savings, "Rainy day").await.unwrap();
        a.add_account(AccountSpec::WatchOnly {
            id: "watch-1".into(),
            name: "Dad's".into(),
            descriptors: descriptors::import(
                &format!("[73c5da0a/84h/0h/0h]{XPUB}"),
                Network::Bitcoin,
            )
            .unwrap(),
        })
        .await
        .unwrap();
        {
            let mut g = a.inner.lock().await;
            let u = g.as_mut().unwrap();
            u.wallet
                .set_label(&savings, LabelKind::Tx, TXID, Some("rent".into()))
                .await
                .unwrap();
            u.config.layout.advanced = true;
            u.config.prefs =
                serde_json::json!({ "theme": "sessions", "currencies": ["CAD", "EUR"] });
            u.config.electrum_url = Some("ssl://electrum.example:50002".into());
            u.config.breez_api_key = Some("my-secret-breez-key".into());
            u.config.backup.last_tested_at = Some(1_700_000_123);
            a.save_config(&u.config).unwrap();
        }
        assert!(a.backup.status().pending);

        let data = gather(&a).await.unwrap();
        let text = data.to_string();
        assert!(!text.contains("my-secret-breez-key"));
        // Local bookkeeping, and testing isn't a change to back up.
        assert!(!text.contains("lastTestedAt"));
        assert!(!text.contains("abandon") && !text.contains("xprv"));
        assert!(text.contains("rent") && text.contains("Rainy day"));

        // Through the real encoding, as it would go via the relays.
        let snap = Snapshot {
            version: 42,
            created_at: 1_700_000_000,
            data,
        };
        let events = snapshot::encode(&keys(), &snap, 1_700_000_000)
            .unwrap()
            .unwrap();
        let back = snapshot::decode(&keys(), &events).unwrap();
        assert_eq!(counts(&back), (3, 1));

        // The new phone: restored from the phrase, holding uploads.
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(
            Seed::from_phrase(ABANDON).unwrap(),
            "654321",
            BackupFlags {
                passkey: false,
                phrase: true,
                seed_origin: SeedOrigin::Phrase,
                credential_id: None,
                passkey_rp: None,
                last_tested_at: None,
            },
            true,
        )
        .await
        .unwrap();
        assert!(b.backup.lock().saved.restore_pending);
        {
            let mut g = b.inner.lock().await;
            g.as_mut().unwrap().config.breez_api_key = Some("phone-b-key".into());
        }

        let (accounts, labels) = apply(&b, &back).await.unwrap();
        assert_eq!((accounts, labels), (3, 1));
        assert!(!b.backup.lock().saved.restore_pending);
        assert_eq!(b.backup.lock().saved.version, 42);

        let g = b.inner.lock().await;
        let u = g.as_ref().unwrap();
        let info = u
            .wallet
            .account(&savings)
            .await
            .unwrap()
            .info()
            .await
            .unwrap();
        assert_eq!(info.name, "Rainy day");
        assert!(u.wallet.account(&"watch-1".into()).await.is_ok());
        assert!(u.config.layout.advanced);
        assert_eq!(u.config.prefs["currencies"][1], "EUR");
        assert_eq!(
            u.config.electrum_url.as_deref(),
            Some("ssl://electrum.example:50002")
        );
        // Local key kept, the old phone's never travels.
        assert_eq!(u.config.breez_api_key.as_deref(), Some("phone-b-key"));
        assert!(u.config.backup.phrase);
        // The label is back on the reopened account.
        let restored = std::fs::read_to_string(b.paths.labels(&savings)).unwrap();
        assert!(restored.contains("rent") && restored.contains(TXID));
    }

    /// From 0.1.78 each device uses the node it picked, while the nodes
    /// saved under a name are shared. A restored wallet starts on the node
    /// the backup names (as before). Nothing about a device's own choice
    /// goes into the backup, or two devices on different nodes would trade
    /// uploads forever.
    #[tokio::test]
    async fn each_device_keeps_its_node_and_saved_nodes_travel() {
        const HOME: &str = "tcp://umbrelhome.local:50001";
        const AWAY: &str = "tcp://100.118.162.66:50001";
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let node = |s: &AppState| {
            let s = s.inner.try_lock().unwrap();
            let c = &s.as_ref().unwrap().config;
            (c.electrum_url.clone(), c.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>())
        };

        // The phone saves its Umbrel under a name and uses it.
        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        {
            let mut g = a.inner.lock().await;
            let u = g.as_mut().unwrap();
            u.config.save_node(HOME, "Home Umbrel");
            assert!(u.config.use_node(Some(HOME.into())));
            a.save_config(&u.config).unwrap();
        }
        let from_a = gather(&a).await.unwrap();
        assert_eq!(from_a["config"]["electrumUrl"], HOME);
        assert!(from_a["config"].get("nodes").is_none() && from_a["config"].get("sharedNode").is_none());
        assert_eq!(from_a["layouts"]["nodes"]["saved"], serde_json::json!([{ "id": HOME, "name": "Home Umbrel" }]));

        // A restored wallet starts where the backup says, with the list.
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true)
            .await
            .unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        assert_eq!(node(&b), (Some(HOME.to_string()), vec!["Home Umbrel".to_string()]));

        // The computer saves a second node and goes back to the public servers.
        {
            let mut g = b.inner.lock().await;
            let u = g.as_mut().unwrap();
            u.config.save_node(AWAY, "Umbrel away from home");
            assert!(u.config.use_node(None));
            b.save_config(&u.config).unwrap();
        }
        let from_b = gather(&b).await.unwrap();
        assert_eq!(from_b["config"]["electrumUrl"], Value::Null);
        assert_eq!(from_b["layouts"]["nodes"]["saved"].as_array().unwrap().len(), 2);

        // The phone hears of it: the new node is in its list, and it stays
        // on its own. What it would upload names the same node as the
        // computer's upload, so neither has anything to send back.
        a.backup.set_base(&from_a);
        let merged = sessions_backup::merge::merge(Some(&from_a), &gather(&a).await.unwrap(), &from_b);
        apply(&a, &snap_of(merged, 2)).await.unwrap();
        assert_eq!(
            node(&a),
            (Some(HOME.to_string()), vec!["Home Umbrel".to_string(), "Umbrel away from home".to_string()])
        );
        let again = gather(&a).await.unwrap();
        assert_eq!(again["config"]["electrumUrl"], from_b["config"]["electrumUrl"]);
        assert_eq!(again["layouts"]["nodes"], from_b["layouts"]["nodes"]);

        // A linked device on an older version passes the list along
        // untouched (it copies `layouts` whole); a snapshot without the
        // list at all leaves this device's list alone.
        let mut old = from_b.clone();
        old["layouts"].as_object_mut().unwrap().remove("nodes");
        apply(&a, &snap_of(old, 3)).await.unwrap();
        assert_eq!(node(&a).1.len(), 2);
        assert_eq!(node(&a).0.as_deref(), Some(HOME));
    }

    /// The silent payments setting travels among `layouts`, with the height
    /// each account started at, and never through `config`. A restored
    /// wallet (or a linked device) switches the same account on, on the
    /// same server, scanning from the same height. A snapshot from a
    /// version without it leaves ours.
    #[tokio::test]
    async fn silent_payments_setting_travels_between_linked_devices() {
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let setting_of = |s: &AppState| s.inner.try_lock().unwrap().as_ref().unwrap().config.silent.clone();
        async fn status_of(s: &AppState, id: &sessions_core::AccountId) -> rail_onchain::silent_watch::Status {
            let account = s.inner.lock().await.as_ref().unwrap().onchain.get(id).cloned().unwrap();
            account.silent_status().await.unwrap()
        }
        // A server address nothing answers at: nothing leaves this machine.
        const OWN: &str = "tcp://127.0.0.1:9";

        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let id = a
            .add_account(AccountSpec::Savings { id: "savings".into(), name: "On-Chain".into(), account_index: 0, payjoin_receive: false })
            .await
            .unwrap();
        // Never switched on: nothing extra in the backup, nothing on disk.
        let fresh = gather(&a).await.unwrap();
        assert!(fresh["layouts"].get("silent").is_none() && fresh["config"].get("silent").is_none());
        assert!(!status_of(&a, &id).await.on);
        let on_disk = |dir: &std::path::Path| {
            fn walk(d: &std::path::Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() { walk(&p, out) } else { out.push(p.to_string_lossy().into_owned()) }
                }
            }
            let mut out = Vec::new();
            walk(dir, &mut out);
            out.into_iter().filter(|f| f.ends_with(".silent.json")).count()
        };
        assert_eq!(on_disk(dir_a.path()), 0);

        // Only an on-chain account kept on this device can have it.
        assert!(crate::silent::set(&a, true, "spending".into(), None).await.is_err());
        assert!(crate::silent::set(&a, true, id.clone(), Some("ftp://nope".into())).await.is_err());
        assert_eq!(setting_of(&a), crate::silent::SilentSettings::default());

        crate::silent::set(&a, true, id.clone(), Some(OWN.into())).await.unwrap();
        // (The height it starts at is learned on the first connection; here, given.)
        {
            let account = a.inner.lock().await.as_ref().unwrap().onchain.get(&id).cloned().unwrap();
            account.silent_set(true, None, Some(927_400)).await.unwrap();
        }
        let view = crate::silent::view(&a).await.unwrap();
        assert!(view.on && view.account == Some(id.clone()) && view.own_server.as_deref() == Some(OWN));
        assert!(view.status.as_ref().unwrap().address.starts_with("sp1q"));
        assert_eq!(on_disk(dir_a.path()), 1);
        let from_a = gather(&a).await.unwrap();
        assert!(from_a["config"].get("silent").is_none());
        assert_eq!(from_a["layouts"]["silent"], serde_json::json!({ "on": true, "account": id, "server": OWN, "starts": { id.0.clone(): 927_400 } }));

        // The computer restores it: same account, same server, same height,
        // same address (the same phrase).
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true)
            .await
            .unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        assert_eq!(setting_of(&b), setting_of(&a));
        let (sa, sb) = (status_of(&a, &id).await, status_of(&b, &id).await);
        assert!(sb.on);
        assert_eq!((sb.start_height, &sb.server, &sb.address), (927_400, &sa.server, &sa.address));
        assert!(sb.server.contains("127.0.0.1:9"));

        // An older version's snapshot has no `layouts.silent`: ours stays.
        let mut old = from_a.clone();
        old["layouts"].as_object_mut().unwrap().remove("silent");
        apply(&b, &snap_of(old, 2)).await.unwrap();
        assert!(setting_of(&b).on && status_of(&b, &id).await.on);

        // Switched off on the phone: the computer stops too. What it knows stays.
        crate::silent::set(&a, false, id.clone(), Some(OWN.into())).await.unwrap();
        let off = gather(&a).await.unwrap();
        assert_eq!(off["layouts"]["silent"]["on"], false);
        assert_eq!(off["layouts"]["silent"]["starts"][&id.0], 927_400);
        apply(&b, &snap_of(off, 3)).await.unwrap();
        let sb = status_of(&b, &id).await;
        assert!(!sb.on && sb.phase == "off");
        assert_eq!(sb.start_height, 927_400);
    }

    /// The Liquid account and the "Liquid swaps" switches travel among
    /// `layouts`, never through `config`: a version that doesn't know them
    /// reads the backup exactly as before and passes them along.
    #[tokio::test]
    async fn liquid_travels_between_linked_devices_and_stays_out_of_the_account_list() {
        use sessions_core::RailKind;
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let liquid_of = |s: &AppState| s.inner.try_lock().unwrap().as_ref().unwrap().config.liquid.clone();
        let tiles_of = |s: &AppState| -> Vec<String> {
            s.inner.try_lock().unwrap().as_ref().unwrap().config.layout.modules.iter().map(|m| m.id.clone()).collect()
        };
        async fn accounts(s: &AppState) -> Vec<sessions_core::AccountInfo> {
            let w = s.inner.lock().await.as_ref().unwrap().wallet.clone();
            w.accounts().await.unwrap()
        }

        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        // Never used: nothing extra in the backup, and no Liquid account.
        let fresh = gather(&a).await.unwrap();
        assert!(fresh["layouts"].get("liquid").is_none() && fresh["config"].get("liquid").is_none());
        assert!(accounts(&a).await.iter().all(|x| x.rail != RailKind::Liquid));

        // Added on the phone.
        let id = a.liquid_add("").await.unwrap();
        assert_eq!(id.0, "liquid");
        assert!(a.liquid_add("Again").await.is_err());
        let info = accounts(&a).await.into_iter().find(|x| x.id == id).unwrap();
        assert_eq!((info.rail, info.name.as_str(), info.balance.total()), (RailKind::Liquid, "Liquid", 0));
        assert!(tiles_of(&a).contains(&"liquid:liquid".to_string()));
        let from_a = gather(&a).await.unwrap();
        assert_eq!(from_a["layouts"]["liquid"], serde_json::json!({ "account": "Liquid" }));
        // Nothing of it where an older version looks for accounts.
        assert!(from_a["config"].get("liquid").is_none());
        let kinds: Vec<&str> = from_a["config"]["accounts"].as_array().unwrap().iter().map(|x| x["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["spending"]);
        // What 0.1.94 reads from this backup is a config it knows in full.
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase")]
        #[allow(dead_code)]
        enum OldKinds { Savings {}, Spending {}, Multisig {}, Hardware {}, WatchOnly {}, Ecash {} }
        serde_json::from_value::<Vec<OldKinds>>(from_a["config"]["accounts"].clone()).unwrap();

        // The second phone restores it: the same account, from the same phrase.
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true)
            .await
            .unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        assert_eq!(liquid_of(&b), liquid_of(&a));
        assert!(accounts(&b).await.iter().any(|x| x.rail == RailKind::Liquid));
        assert!(tiles_of(&b).contains(&"liquid:liquid".to_string()));
        let address = |s: &AppState| s.inner.try_lock().unwrap().as_ref().unwrap().liquid.as_ref().unwrap().first_address().unwrap();
        assert_eq!(address(&a), address(&b));
        // It survives a lock and unlock.
        b.lock().await;
        b.unlock_with(Seed::from_phrase(ABANDON).unwrap()).await.unwrap();
        assert!(accounts(&b).await.iter().any(|x| x.rail == RailKind::Liquid));

        // An older version's snapshot has no `layouts.liquid`: ours stays.
        let mut old = from_a.clone();
        old["layouts"].as_object_mut().unwrap().remove("liquid");
        apply(&b, &snap_of(old, 2)).await.unwrap();
        assert_eq!(liquid_of(&b).account.as_deref(), Some("Liquid"));
        assert!(accounts(&b).await.iter().any(|x| x.rail == RailKind::Liquid));

        // Renamed on one, the other follows.
        a.rename_account(&id, "L-BTC").await.unwrap();
        apply(&b, &snap_of(gather(&a).await.unwrap(), 3)).await.unwrap();
        assert_eq!(accounts(&b).await.into_iter().find(|x| x.id == id).unwrap().name, "L-BTC");

        // Removed on one (it's empty), gone on the other, tile and all.
        a.backup.set_base(&from_a);
        a.liquid_remove().await.unwrap();
        let gone = gather(&a).await.unwrap();
        assert_eq!(gone["layouts"]["liquid"], serde_json::json!({}));
        apply(&b, &snap_of(gone, 4)).await.unwrap();
        assert!(accounts(&b).await.iter().all(|x| x.rail != RailKind::Liquid));
        assert!(!tiles_of(&b).contains(&"liquid:liquid".to_string()));
    }

    /// Installing over 0.1.94 with the old "swap through" Liquid tile on the
    /// home screen: the tile goes and Spending's "Liquid swaps" switch comes
    /// on, here and on a linked device whose layout still arrives with it.
    #[tokio::test]
    async fn the_old_liquid_tile_hands_over_to_the_switch() {
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let liquid_of = |s: &AppState| s.inner.try_lock().unwrap().as_ref().unwrap().config.liquid.clone();
        let tiles_of = |s: &AppState| -> Vec<String> {
            s.inner.try_lock().unwrap().as_ref().unwrap().config.layout.modules.iter().map(|m| m.id.clone()).collect()
        };
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        // A wallet without the tile: nothing changes, the switch stays off.
        assert!(liquid_of(&a).swaps.is_empty());
        let before = tiles_of(&a);

        // 0.1.94 left this on disk: the old tile between the others.
        a.lock().await;
        let path = dir.path().join("config.json");
        let mut on_disk: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        on_disk.as_object_mut().unwrap().remove("liquid");
        on_disk["layout"]["modules"].as_array_mut().unwrap().insert(1, serde_json::json!({ "id": "liquid", "size": "small", "config": null }));
        std::fs::write(&path, serde_json::to_vec(&on_disk).unwrap()).unwrap();
        a.unlock_with(Seed::from_phrase(ABANDON).unwrap()).await.unwrap();
        assert_eq!(tiles_of(&a), before);
        assert_eq!(liquid_of(&a).swaps, vec![sessions_core::AccountId::from("spending")]);
        // The running wallet has the switch on too.
        let w = a.inner.lock().await.as_ref().unwrap().wallet.clone();
        assert_eq!(w.liquid_swaps().await, vec![sessions_core::AccountId::from("spending")]);

        // A linked phone still on 0.1.94 uploads its layout with the tile:
        // taken in here, the tile is dropped again and the switch stays on.
        let mut theirs = gather(&a).await.unwrap();
        theirs["layouts"][DEVICE_KIND]["modules"].as_array_mut().unwrap().push(serde_json::json!({ "id": "liquid", "size": "small", "config": null }));
        apply(&a, &snap_of(theirs, 1)).await.unwrap();
        assert_eq!(tiles_of(&a), before);
        assert_eq!(liquid_of(&a).swaps, vec![sessions_core::AccountId::from("spending")]);
    }

    /// "Connect to spend" reaches a linked device: the same account, now
    /// the device's, opening there even when its descriptor was rewritten
    /// with the device's key origin; a rename made there meanwhile is kept.
    #[tokio::test]
    async fn a_watched_account_turned_hardware_reaches_a_linked_device() {
        use rail_onchain::descriptors;
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let device = Seed::from_phrase("legal winner thank year wave sausage worth useful legal winner thank yellow")
            .unwrap()
            .master_xpriv(sessions_core::Network::Bitcoin)
            .unwrap();
        let full = descriptors::hot_single_sig(&device, sessions_core::Network::Bitcoin, 0).unwrap();
        let strip = |d: &str| {
            let (a, rest) = d.split_once('[').unwrap();
            format!("{a}{}", rest.split_once(']').unwrap().1)
        };
        let bare = rail_onchain::DescriptorPair { external: strip(&full.external), internal: strip(&full.internal) };

        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let id = a
            .add_account(AccountSpec::WatchOnly { id: "watch-1".into(), name: "Cold storage".into(), descriptors: bare })
            .await
            .unwrap();
        let from_a = gather(&a).await.unwrap();

        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true).await.unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        async fn custody(s: &AppState, id: &sessions_core::AccountId) -> (String, sessions_core::Custody) {
            let w = s.inner.lock().await.as_ref().unwrap().wallet.clone();
            let i = w.account(id).await.unwrap().info().await.unwrap();
            (i.name, i.custody)
        }
        assert!(matches!(custody(&b, &id).await.1, sessions_core::Custody::WatchOnly));
        // B has a file for it under the old wording, and renames it.
        b.rename_account(&id, "Deep cold").await.unwrap();
        b.backup.set_base(&from_a);
        let from_b = gather(&b).await.unwrap();

        // A connects the device.
        a.connect_hardware(&id, &descriptors::multipath(&full), "Trezor Safe 7").await.unwrap();
        a.backup.set_base(&from_a);
        let merged = sessions_backup::merge::merge(Some(&from_a), &gather(&a).await.unwrap(), &from_b);
        for s in [&a, &b] {
            apply(s, &snap_of(merged.clone(), 2)).await.unwrap();
            let (name, c) = custody(s, &id).await;
            assert_eq!(name, "Deep cold");
            assert!(matches!(&c, sessions_core::Custody::Hardware { device, .. } if device == "Trezor Safe 7"), "{c:?}");
            let g = s.inner.lock().await;
            let u = g.as_ref().unwrap();
            assert!(!u.unavailable.iter().any(|(i, _)| i == &id), "{:?}", u.unavailable);
            assert!(matches!(u.config.accounts.iter().find(|x| x.id() == &id), Some(AccountSpec::Hardware { descriptors: d, .. }) if d == &full));
        }
    }

    /// Bitcoin Well's payees and sell address travel among `layouts`, payee
    /// by payee, and never through `config`. What a device has *confirmed*
    /// never travels: an address that arrives is not payable there until
    /// that device confirms it, and one that changes under a device stops
    /// its payments.
    #[tokio::test]
    async fn bitcoin_well_payees_travel_but_each_device_confirms_for_itself() {
        use crate::bitcoinwell as well;
        use sessions_spend::bitcoinwell::Standing;
        const POWER: &str = "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy";
        const CARD: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        const PHONE: &str = "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2";
        const THIEF: &str = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };

        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let fresh = gather(&a).await.unwrap();
        assert!(fresh["layouts"].get("well").is_none() && fresh["config"].get("well").is_none());

        let v = well::add_payee(&a, "Power", "Prairie Power", POWER).await.unwrap();
        let power = v.payees[0].id.clone();
        well::replace_address(&a, "sell", CARD).await.unwrap();
        let from_a = gather(&a).await.unwrap();
        assert!(from_a["config"].get("well").is_none());
        assert_eq!(from_a["layouts"]["well"]["payees"][&power]["address"], POWER);
        assert_eq!(from_a["layouts"]["well"]["sell"]["address"], CARD);
        // Nothing of what this phone confirmed is in the backup.
        assert!(!from_a.to_string().contains("confirmed"));
        assert_eq!(well::pay_target(&a, &power).await.unwrap(), POWER);

        // A linked computer takes it in: the payee is there, but not payable
        // until it is confirmed on that computer.
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true).await.unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        let on_b = well::view(&b).await.unwrap();
        assert_eq!((on_b.payees.len(), on_b.payees[0].standing, on_b.sell.as_ref().unwrap().standing), (1, Standing::New, Standing::New));
        assert!(well::pay_target(&b, &power).await.is_err());
        assert!(well::pay_target(&b, "sell").await.is_err());
        well::accept_address(&b, &power, POWER).await.unwrap();
        assert_eq!(well::pay_target(&b, &power).await.unwrap(), POWER);

        // Each adds a payee while apart: both survive the merge.
        well::add_payee(&b, "Phone", "", PHONE).await.unwrap();
        b.backup.set_base(&from_a);
        let from_b = gather(&b).await.unwrap();
        well::edit_payee(&a, &power, "Power bill", "Prairie Power").await.unwrap();
        a.backup.set_base(&from_a);
        let merged = sessions_backup::merge::merge(Some(&from_a), &gather(&a).await.unwrap(), &from_b);
        apply(&a, &snap_of(merged.clone(), 2)).await.unwrap();
        let on_a = well::view(&a).await.unwrap();
        assert_eq!(on_a.payees.iter().map(|p| (p.name.as_str(), p.standing)).collect::<Vec<_>>(), vec![("Power bill", Standing::Confirmed), ("Phone", Standing::New)]);

        // Something swaps the power bill's address in a snapshot (a bad
        // merge, a tampered backup, a bug, or a real edit elsewhere): the
        // phone takes the snapshot, and refuses to pay.
        let mut swapped = merged.clone();
        swapped["layouts"]["well"]["payees"][&power]["address"] = THIEF.into();
        apply(&a, &snap_of(swapped, 3)).await.unwrap();
        let on_a = well::view(&a).await.unwrap();
        let p = on_a.payees.iter().find(|p| p.id == power).unwrap();
        assert_eq!((p.standing, p.address.as_str(), p.confirmed.as_ref().unwrap().address.as_str()), (Standing::Changed, THIEF, POWER));
        assert!(well::pay_target(&a, &power).await.unwrap_err().to_string().contains("changed"));
        // "Keep the old address" puts the confirmed one back for every device.
        well::keep_confirmed(&a, &power).await.unwrap();
        assert_eq!(well::pay_target(&a, &power).await.unwrap(), POWER);
        assert_eq!(gather(&a).await.unwrap()["layouts"]["well"]["payees"][&power]["address"], POWER);

        // Removed everywhere: the map says so, rather than going missing.
        for p in well::view(&a).await.unwrap().payees {
            well::remove_payee(&a, &p.id).await.unwrap();
        }
        well::forget_sell(&a).await.unwrap();
        let emptied = gather(&a).await.unwrap();
        assert_eq!(emptied["layouts"]["well"], serde_json::json!({}));

        // An older version's snapshot has no `layouts.well`: ours stays.
        well::add_payee(&a, "Power", "", POWER).await.unwrap();
        let mut old = gather(&a).await.unwrap();
        old["layouts"].as_object_mut().unwrap().remove("well");
        apply(&a, &snap_of(old, 4)).await.unwrap();
        assert_eq!(well::view(&a).await.unwrap().payees.len(), 1);
    }

    /// The point of sale's settings travel among `layouts`, item by item,
    /// and never through `config`; a snapshot from a version without them
    /// (or a linked device on one, which copies `layouts` whole) leaves them.
    #[tokio::test]
    async fn point_of_sale_travels_between_linked_devices() {
        use crate::pos::{PosItem, PosRail, PosSettings};
        let snap_of = |data: Value, version| Snapshot { version, created_at: 1_700_000_000 + version, data };
        let pos_of = |s: &AppState| s.inner.try_lock().unwrap().as_ref().unwrap().config.pos.clone();
        let item = |id: &str, name: &str, price| PosItem { id: id.into(), name: name.into(), price, color: None };

        let dir_a = tempfile::tempdir().unwrap();
        let a = AppState::new(dir_a.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        // Nothing set up: nothing extra in the backup.
        let fresh = gather(&a).await.unwrap();
        assert!(fresh["layouts"].get("pos").is_none() && fresh["config"].get("pos").is_none());

        let till = PosSettings {
            enabled: true,
            currency: "CAD".into(),
            items: vec![item("coffee", "Coffee", 450)],
            lightning: PosRail { on: true, account: Some("spending".into()) },
            onchain: PosRail { on: false, account: None },
        };
        crate::pos::save(&a, till.clone()).await.unwrap();
        let from_a = gather(&a).await.unwrap();
        assert!(from_a["config"].get("pos").is_none());
        assert_eq!(from_a["layouts"]["pos"]["items"][0]["name"], "Coffee");

        // The computer restores it, then adds an item.
        let dir_b = tempfile::tempdir().unwrap();
        let b = AppState::new(dir_b.path().to_path_buf(), None);
        b.create_with(Seed::from_phrase(ABANDON).unwrap(), "654321", BackupFlags::legacy(), true)
            .await
            .unwrap();
        apply(&b, &snap_of(from_a.clone(), 1)).await.unwrap();
        assert_eq!(pos_of(&b), till);
        let mut more = till.clone();
        more.items.push(item("loaf", "Sourdough loaf", 900));
        crate::pos::save(&b, more).await.unwrap();
        b.backup.set_base(&from_a);
        let from_b = gather(&b).await.unwrap();

        // Meanwhile the phone changed the coffee's price: both survive.
        let mut cheaper = till.clone();
        cheaper.items[0].price = 400;
        crate::pos::save(&a, cheaper).await.unwrap();
        a.backup.set_base(&from_a);
        let merged = sessions_backup::merge::merge(Some(&from_a), &gather(&a).await.unwrap(), &from_b);
        apply(&a, &snap_of(merged, 2)).await.unwrap();
        let now = pos_of(&a);
        assert_eq!(now.items.iter().map(|i| (i.id.as_str(), i.price)).collect::<Vec<_>>(), vec![("coffee", 400), ("loaf", 900)]);
        assert!(now.enabled && now.currency == "CAD");

        // An older version's snapshot has no `layouts.pos`: ours stays.
        let mut old = from_b.clone();
        old["layouts"].as_object_mut().unwrap().remove("pos");
        apply(&a, &snap_of(old, 3)).await.unwrap();
        assert_eq!(pos_of(&a), now);

        // Item colours (0.1.91). The phone colours the coffee; the loaf has
        // none, and is written exactly as a version before colours wrote it.
        let base = gather(&a).await.unwrap();
        let mut coloured = now.clone();
        coloured.items[0].color = Some("green".into());
        crate::pos::save(&a, coloured.clone()).await.unwrap();
        a.backup.set_base(&base);
        let from_a = gather(&a).await.unwrap();
        assert_eq!(from_a["layouts"]["pos"]["items"][0]["color"], "green");
        assert!(from_a["layouts"]["pos"]["items"][1].get("color").is_none());
        // A linked device on an older version that doesn't touch the items
        // copies `layouts.pos` along whole: the colour comes back.
        apply(&b, &snap_of(from_a.clone(), 4)).await.unwrap();
        assert_eq!(pos_of(&b), coloured);
        // One on an older version that does edit items writes them back
        // without colours (it doesn't know the field): the colour is lost,
        // nothing else is, and the till still reads.
        let mut by_old = from_a.clone();
        for i in by_old["layouts"]["pos"]["items"].as_array_mut().unwrap() {
            i.as_object_mut().unwrap().remove("color");
        }
        by_old["layouts"]["pos"]["items"][1]["price"] = 950.into();
        apply(&a, &snap_of(by_old, 5)).await.unwrap();
        let after = pos_of(&a);
        assert_eq!(after.items.iter().map(|i| (i.id.as_str(), i.price, i.color.as_deref())).collect::<Vec<_>>(), vec![("coffee", 400, None), ("loaf", 950, None)]);
    }

    /// Each linked device says how its Tor stood when it last synced. One on
    /// an older version says nothing, and nonsense counts as nothing.
    #[tokio::test]
    async fn linked_devices_say_how_their_tor_stands() {
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let me = a.backup.device_id();
        let today = now_secs() / 86_400 * 86_400;
        a.backup.set_base(&serde_json::json!({
            "devices": {
                me.clone(): { "name": "Mac", "kind": "desktop", "seenAt": today },
                "phone": { "name": "Phone", "kind": "mobile", "seenAt": today, "tor": "on" },
                "spare": { "name": "Spare", "kind": "mobile", "seenAt": today, "tor": "failed" },
                "tablet": { "name": "Tablet", "kind": "mobile", "seenAt": today },
                "odd": { "name": "Odd", "kind": "mobile", "seenAt": today, "tor": "maybe" },
            },
        }));
        let tor = |id: &str| sync_status(&a).devices.into_iter().find(|d| d.id == id).unwrap().tor;
        assert_eq!(tor("phone").as_deref(), Some("on"));
        assert_eq!(tor("spare").as_deref(), Some("failed"));
        assert_eq!(tor("tablet"), None);
        assert_eq!(tor("odd"), None);
        // This device goes by its own route now, whatever its record says.
        assert!(tor(&me).is_some());
    }

    /// A gone device comes off the list here, and the removal travels with
    /// the backup so the other devices drop it too. This device can't be
    /// removed, and a removal naming this device is ignored.
    #[tokio::test]
    async fn removed_devices_leave_the_list_everywhere() {
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let me = a.backup.device_id();
        let today = now_secs() / 86_400 * 86_400;
        a.backup.set_base(&serde_json::json!({
            "devices": {
                me.clone(): { "name": "Mac", "kind": "desktop", "seenAt": today },
                "old-phone": { "name": "Phone", "kind": "mobile", "seenAt": today },
            },
            "removedDevices": { me.clone(): now_secs() },
        }));
        assert_eq!(sync_status(&a).devices.len(), 2);
        assert!(remove_device(&a, &me).is_err());
        remove_device(&a, "old-phone").unwrap();
        let st = sync_status(&a);
        assert_eq!(st.devices.len(), 1);
        assert!(st.devices[0].this_device);

        let config = a.inner.lock().await.as_ref().unwrap().config.clone();
        let mut data = serde_json::json!({});
        add_sync_fields(&a, &config, &mut data);
        let devices = data["devices"].as_object().unwrap();
        assert!(devices.contains_key(&me) && !devices.contains_key("old-phone"));
        let removed = data["removedDevices"].as_object().unwrap();
        assert!(removed.contains_key("old-phone") && !removed.contains_key(&me));
    }

    /// Ecash counters travel with the backup: the highest each device has
    /// reached, merged with what the other devices published.
    #[tokio::test]
    async fn ecash_counters_are_shared_as_the_highest_seen() {
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        a.backup.set_base(&serde_json::json!({ "ecashCounters": { "k1": 3000, "k2": 5 } }));
        a.backup.note_ecash_counters([("k1".to_string(), 40), ("k2".to_string(), 90)].into());
        let peers = a.backup.peer_ecash_counters();
        assert_eq!((peers["k1"], peers["k2"]), (3000, 90));
        let config = a.inner.lock().await.as_ref().unwrap().config.clone();
        let mut data = serde_json::json!({});
        add_sync_fields(&a, &config, &mut data);
        assert_eq!(data["ecashCounters"], serde_json::json!({ "k1": 3000, "k2": 90 }));
    }

    /// Each linked device takes its own ecash counter range: none before it
    /// has seen the device list, then the lowest free one, kept; on a clash
    /// the lower device id keeps it and the other moves up.
    #[tokio::test]
    async fn linked_devices_take_their_own_ecash_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let b = &a.backup;
        assert_eq!(b.ecash_slot(), 0, "not before the device list");
        let me = b.device_id();
        let today = now_secs() / 86_400 * 86_400;
        let seen = serde_json::json!({ "seenAt": today });
        // Another device holds slot 1.
        let other = if me.as_str() > "0" { "0".to_string() } else { "z".to_string() };
        b.set_base(&serde_json::json!({
            "devices": { other.clone(): seen, me.clone(): seen },
            "ecashSlots": { other.clone(): 1 },
        }));
        assert_eq!(b.ecash_slot(), 2);
        assert_eq!(b.ecash_slot(), 2, "kept");
        let config = a.inner.lock().await.as_ref().unwrap().config.clone();
        let mut data = serde_json::json!({});
        add_sync_fields(&a, &config, &mut data);
        assert_eq!(data["ecashSlots"][&me], 2);
        assert_eq!(data["ecashSlots"][&other], 1);

        // Both on 2 (they picked at once): the lower id keeps it.
        b.set_base(&serde_json::json!({
            "devices": { other.clone(): seen, me.clone(): seen },
            "ecashSlots": { other.clone(): 2, me.clone(): 2 },
        }));
        let expect = if me < other { 2 } else { 3 };
        assert_eq!(b.ecash_slot(), expect);
        // A device that's gone frees its slot for others, never moving this
        // one down.
        b.set_base(&serde_json::json!({ "devices": { me.clone(): seen }, "ecashSlots": {} }));
        assert_eq!(b.ecash_slot(), expect);

        // Two devices updating at once, neither with a slot yet: they pick
        // different ones without having to see each other's pick.
        for (other, expect) in [("0", 2), ("z", 1)] {
            let dir = tempfile::tempdir().unwrap();
            let a = AppState::new(dir.path().to_path_buf(), None);
            a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
            let me = a.backup.device_id();
            a.backup.set_base(&serde_json::json!({ "devices": { other: seen, me: seen } }));
            assert_eq!(a.backup.ecash_slot(), expect, "other device {other}");
        }
    }

    #[test]
    fn ids_are_checked_before_becoming_paths() {
        assert!(safe_id("hw-3") && safe_id("savings") && safe_id("vault_1"));
        assert!(!safe_id("../config") && !safe_id("a/b") && !safe_id("") && !safe_id("x.y"));
    }

    /// Two devices on one seed, syncing through a relay. Needs a local relay:
    /// `python3 scripts/marmot-test/relay.py 7781`, then
    /// `SYNC_RELAY=ws://127.0.0.1:7781 cargo test -p sessions-wallet-app two_devices -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn two_devices_stay_in_sync() {
        let relay = std::env::var("SYNC_RELAY").expect("SYNC_RELAY");
        let seed = Seed::generate(12).unwrap();
        let phrase = seed.phrase().to_string();
        let device = |dir: &std::path::Path| {
            let mut s = AppState::new(dir.to_path_buf(), None);
            s.backup = Arc::new(Backup::new(dir, true));
            s
        };
        async fn use_relay(s: &AppState, relay: &str) {
            let mut g = s.inner.lock().await;
            let u = g.as_mut().unwrap();
            u.config.backup_relays = vec![relay.to_string()];
            s.save_config(&u.config).unwrap();
        }
        async fn names(s: &AppState) -> Vec<String> {
            let g = s.inner.lock().await;
            let mut v: Vec<String> = g.as_ref().unwrap().config.accounts.iter().map(|a| a.name().to_string()).collect();
            v.sort();
            v
        }

        // The phone: a wallet with savings, backed up.
        let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let a = device(da.path());
        a.create(Seed::from_phrase(&phrase).unwrap(), "123456").await.unwrap();
        use_relay(&a, &relay).await;
        let savings = a
            .add_account(AccountSpec::Savings { id: "savings".into(), name: "On-Chain".into(), account_index: 0, payjoin_receive: false })
            .await
            .unwrap();
        backup_now(&a).await.unwrap();

        // The computer links (same seed) and picks the setup up.
        let b = device(db.path());
        b.create_with(Seed::from_phrase(&phrase).unwrap(), "654321", BackupFlags::new_phrase(), true).await.unwrap();
        // Read where the phone writes (a linked device starts with the defaults).
        b.backup.lock().relay_urls = vec![relay.clone()];
        let r = restore_state(&b).await;
        assert!(r.found, "{r:?}");
        assert_eq!(names(&b).await, ["On-Chain", "Spending"]);
        assert_eq!(b.inner.lock().await.as_ref().unwrap().config.backup_relays, vec![relay.clone()]);

        // Both change something different.
        a.rename_account(&savings, "Rainy day").await.unwrap();
        b.add_account(AccountSpec::WatchOnly {
            id: "watch-b".into(),
            name: "Dad's".into(),
            descriptors: descriptors::import(&format!("[73c5da0a/84h/0h/0h]{XPUB}"), Network::Bitcoin).unwrap(),
        })
        .await
        .unwrap();
        sync_now(&a, SyncDirection::Both).await.unwrap();
        sync_now(&b, SyncDirection::Both).await.unwrap();
        sync_now(&a, SyncDirection::Both).await.unwrap();
        assert_eq!(names(&a).await, ["Dad's", "Rainy day", "Spending"]);
        assert_eq!(names(&b).await, ["Dad's", "Rainy day", "Spending"]);
        assert_eq!(sync_status(&a).devices.len(), 2);

        // Private accounts travel in the block, under their PINs. The phone
        // adds one; the computer sees it with the same PIN, and not without.
        let watch = |name: &str, account: u32| AccountSpec::WatchOnly {
            id: crate::hidden::private_id("watch"),
            name: name.into(),
            descriptors: descriptors::import(&format!("[73c5da0a/84h/0h/{account}h]{XPUB}"), Network::Bitcoin).unwrap(),
        };
        async fn private_names(s: &AppState, pin: &str) -> Vec<String> {
            s.private_open(pin).await.unwrap();
            let mut v: Vec<String> = s.private_view().await.unwrap().accounts.into_iter().map(|a| a.name).collect();
            s.private_close().await;
            v.sort();
            v
        }
        a.private_open("111111").await.unwrap();
        a.private_add(watch("Deep cold", 5)).await.unwrap();
        a.private_close().await;
        sync_now(&a, SyncDirection::Both).await.unwrap();
        sync_now(&b, SyncDirection::Both).await.unwrap();
        assert_eq!(private_names(&b, "111111").await, ["Deep cold"]);
        assert!(private_names(&b, "999999").await.is_empty());
        assert_eq!(names(&b).await, ["Dad's", "Rainy day", "Spending"]);
        // Both add at once, under different PINs: both sets survive on both.
        // (Two PINs can land on the same slot; pick a second that doesn't.)
        let first = a.private_home("111111").await;
        let mut other = String::new();
        for pin in ["222222", "333333", "444444", "555555"] {
            if a.private_home(pin).await != first {
                other = pin.to_string();
                break;
            }
        }
        let other = other.as_str();
        a.private_open("111111").await.unwrap();
        a.private_add(watch("Deeper", 6)).await.unwrap();
        a.private_close().await;
        b.private_open(other).await.unwrap();
        b.private_add(watch("Other set", 7)).await.unwrap();
        b.private_close().await;
        sync_now(&a, SyncDirection::Both).await.unwrap();
        sync_now(&b, SyncDirection::Both).await.unwrap();
        sync_now(&a, SyncDirection::Both).await.unwrap();
        for d in [&a, &b] {
            assert_eq!(private_names(d, "111111").await, ["Deep cold", "Deeper"]);
            assert_eq!(private_names(d, other).await, ["Other set"]);
        }

        // Each keeps its own home screen.
        {
            let mut g = b.inner.lock().await;
            let u = g.as_mut().unwrap();
            u.config.layout.advanced = !u.config.layout.advanced;
            b.save_config(&u.config).unwrap();
        }
        let a_adv = a.inner.lock().await.as_ref().unwrap().config.layout.advanced;
        sync_now(&b, SyncDirection::Both).await.unwrap();
        sync_now(&a, SyncDirection::Both).await.unwrap();
        assert_eq!(a.inner.lock().await.as_ref().unwrap().config.layout.advanced, a_adv);

        // "Use this device's setup everywhere" from the computer, after the
        // phone made a change of its own: the phone ends up matching.
        a.rename_account(&savings, "Phone's name").await.unwrap();
        b.rename_account(&savings, "Computer's name").await.unwrap();
        sync_now(&b, SyncDirection::SendMine).await.unwrap();
        sync_now(&a, SyncDirection::Both).await.unwrap();
        assert_eq!(names(&a).await, ["Computer's name", "Dad's", "Spending"]);

        // And the reverse.
        a.rename_account(&savings, "Phone wins").await.unwrap();
        backup_now(&a).await.unwrap();
        b.rename_account(&savings, "Not this").await.unwrap();
        sync_now(&b, SyncDirection::TakeTheirs).await.unwrap();
        assert_eq!(names(&b).await, ["Dad's", "Phone wins", "Spending"]);
        // Private accounts came through all of that.
        for d in [&a, &b] {
            assert_eq!(private_names(d, "111111").await, ["Deep cold", "Deeper"]);
        }

        // A wallet restored from the phrase gets them back with the PIN.
        let dc = tempfile::tempdir().unwrap();
        let c = device(dc.path());
        c.create_with(Seed::from_phrase(&phrase).unwrap(), "000000", BackupFlags::new_phrase(), true).await.unwrap();
        c.backup.lock().relay_urls = vec![relay.clone()];
        assert!(restore_state(&c).await.found);
        assert_eq!(private_names(&c, "111111").await, ["Deep cold", "Deeper"]);
        assert_eq!(private_names(&c, other).await, ["Other set"]);
    }

}
