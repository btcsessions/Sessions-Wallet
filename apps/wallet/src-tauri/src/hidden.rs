//! Private accounts: hardware and watch-only accounts kept out of the
//! wallet's accounts, totals, activity and backup-visible settings, opened
//! with a PIN of their own.
//!
//! Deniability is the point, so nothing may show whether any exist:
//!
//! * Every wallet has the same [`SLOTS`] × [`SLOT_BYTES`] block of bytes, on
//!   disk and in its backup. A slot is either random or a set of accounts
//!   sealed with a PIN's key (XChaCha20-Poly1305: indistinguishable).
//! * A PIN's key is Argon2id over the PIN, salted with a secret derived from
//!   the wallet's seed (so the block can't be attacked without the seed, and
//!   linked devices derive the same key). Opening tries the key on every
//!   slot. A PIN that opens nothing gives an empty set, exactly like a
//!   wallet with no private accounts: there is no "wrong PIN", no attempt
//!   counter, and every try costs the same.
//! * Each PIN has its own set. A new set goes in a slot picked from its key.
//!   Nothing can tell whether that slot already holds another PIN's set (if
//!   it could, so could anyone), so a second PIN has a 1 in [`SLOTS`] chance
//!   of replacing the first one's set. Those accounts can be added again.
//! * An open set's accounts live in memory only (no database, labels or log
//!   lines) and are gone on lock. What they learned from the chain is kept
//!   sealed under the PIN's key in the cache file ([`cache`]), so they
//!   needn't be read from nothing each time: a file every wallet has, of
//!   one fixed size, each slot random or sealed with nothing to tell which,
//!   its time brought up to now by every wallet at each unlock and sync.
//!   It is never in the backup, and losing it loses nothing. What it does
//!   not hide: two copies of the file taken at different times show that a
//!   slot changed in between.
//! * The block file is rewritten at every unlock, so its timestamp says
//!   nothing. Linked devices merge it slot by slot against the last block
//!   they both had.
//!
//! Only hardware and watch-only accounts can be private: a forgotten PIN
//! then never loses funds (the account can be added again from the device).

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde_json::Value;
use sessions_core::modules::InstalledModule;
use sessions_core::{AccountId, AccountInfo, Error, Payment, Result};
use zeroize::Zeroizing;

use crate::config::{check_name, write_atomic, AccountSpec};
use crate::state::{AppState, Opened};

/// Sets a wallet's block has room for (one per PIN).
pub const SLOTS: usize = 16;
/// Size of one slot (room for about ten accounts).
pub const SLOT_BYTES: usize = 2048;
const NONCE: usize = 24;
const TAG: usize = 16;
/// Room for a set's (compressed) accounts, after its 2-byte length.
const PLAIN: usize = SLOT_BYTES - NONCE - TAG;
/// The cache file: this many slots (one per PIN)…
pub const CACHE_SLOTS: usize = 4;
/// … of this size each (room for a few thousand transactions).
pub const CACHE_SLOT_BYTES: usize = 2 * 1024 * 1024;

/// The file every wallet has for what private accounts learned from the
/// chain (see the module's notes, and `sessions_core::slotfile`).
pub fn cache(paths: &crate::state::Paths) -> sessions_core::slotfile::SlotFile {
    sessions_core::slotfile::SlotFile::new(paths.private_cache(), CACHE_SLOTS, CACHE_SLOT_BYTES)
}

/// Seal under `key` what these accounts have learned. More than fits: the
/// largest are left out (they are read from the chain again next time).
/// Never fails the caller: this is only a cache.
async fn keep(
    file: sessions_core::slotfile::SlotFile,
    key: Zeroizing<[u8; 32]>,
    accounts: Vec<Arc<rail_onchain::OnchainAccount>>,
) {
    let mut entries = Vec::new();
    for a in &accounts {
        if let Some(bytes) = a.snapshot().await {
            entries.push((sessions_core::Rail::id(a.as_ref()).0.clone(), bytes));
        }
    }
    if entries.is_empty() {
        return;
    }
    let done = tokio::task::spawn_blocking(move || -> Result<()> {
        while !entries.is_empty() {
            if file.seal(&key, &sessions_core::slotfile::pack(&entries))? {
                return Ok(());
            }
            let largest = (0..entries.len()).max_by_key(|i| entries[*i].1.len()).unwrap_or(0);
            entries.remove(largest);
        }
        file.clear(&key)
    })
    .await;
    match done {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("cache: {e}"),
        Err(e) => tracing::warn!("cache: {e}"),
    }
}

/// What a set's accounts look like from outside, to tell when there is
/// something new to keep.
fn print_of(accounts: &[AccountInfo]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for a in accounts {
        a.id.0.hash(&mut h);
        a.balance.confirmed.hash(&mut h);
        a.balance.pending_in.hash(&mut h);
        a.balance.pending_out.hash(&mut h);
        a.scanning.hash(&mut h);
    }
    h.finish().max(1)
}

/// BIP85 child of the seed that salts the PIN's key.
const SALT_CHILD: u32 = 3;
/// PINs: this many characters at least.
pub const MIN_PIN: usize = 6;
const MAX_PIN: usize = 64;

/// What a PIN protects: its accounts, and how their screen is laid out
/// (`None`: not customised yet, the app lays them out itself).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Contents {
    pub accounts: Vec<AccountSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modules: Option<Vec<InstalledModule>>,
}

/// Sets saved by 0.1.56 are a bare list of accounts.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Saved {
    Contents(Contents),
    Accounts(Vec<AccountSpec>),
}

/// The block: [`SLOTS`] slots of [`SLOT_BYTES`] bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Block(Vec<Vec<u8>>);

impl Block {
    fn random() -> Self {
        let mut rng = rand::thread_rng();
        Block(
            (0..SLOTS)
                .map(|_| {
                    let mut s = vec![0u8; SLOT_BYTES];
                    rng.fill_bytes(&mut s);
                    s
                })
                .collect(),
        )
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        (bytes.len() == SLOTS * SLOT_BYTES)
            .then(|| Block(bytes.chunks(SLOT_BYTES).map(<[u8]>::to_vec).collect()))
    }

    /// Read the wallet's block, making one if it has none, and write it
    /// back either way (so the file's timestamp is always the last unlock).
    pub fn load(path: &Path) -> Result<Self> {
        let block = std::fs::read(path)
            .ok()
            .and_then(|b| Block::from_bytes(&b))
            .unwrap_or_else(Block::random);
        block.save(path)?;
        Ok(block)
    }

    fn read(path: &Path) -> Result<Self> {
        std::fs::read(path)
            .ok()
            .and_then(|b| Block::from_bytes(&b))
            .map_or_else(|| Block::load(path), Ok)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.concat()
    }

    fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, &self.to_bytes())
    }

    /// For the backup: a list of hex strings.
    pub fn to_json(&self) -> Value {
        Value::Array(self.0.iter().map(|s| Value::String(hex(s))).collect())
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        let slots: Vec<Vec<u8>> = v
            .as_array()?
            .iter()
            .map(|s| s.as_str().and_then(unhex).filter(|b| b.len() == SLOT_BYTES))
            .collect::<Option<_>>()?;
        (slots.len() == SLOTS).then_some(Block(slots))
    }

    /// Merge another device's block into this one: slot by slot, a slot
    /// that changed on only one side since `base` wins; changed on both,
    /// ours stays. Without a base, theirs wins (a newly linked or restored
    /// device has nothing of its own).
    pub fn merge(base: Option<&Block>, local: &Block, remote: &Block) -> Block {
        Block(
            (0..SLOTS)
                .map(|i| {
                    let (l, r) = (&local.0[i], &remote.0[i]);
                    match base.map(|b| &b.0[i]) {
                        Some(b) if r == b => l.clone(),
                        Some(b) if l == b => r.clone(),
                        Some(_) => l.clone(),
                        None => r.clone(),
                    }
                })
                .collect(),
        )
    }

    /// The set `key` opens, and its slot.
    fn open(&self, key: &Key) -> Option<(usize, Contents)> {
        let cipher = XChaCha20Poly1305::new_from_slice(&key.key[..]).ok()?;
        self.0.iter().enumerate().find_map(|(i, slot)| {
            let plain = cipher
                .decrypt(XNonce::from_slice(&slot[..NONCE]), &slot[NONCE..])
                .ok()?;
            let len = u16::from_be_bytes([plain[0], plain[1]]) as usize;
            let mut json = Vec::new();
            flate2::read::DeflateDecoder::new(plain.get(2..2 + len)?)
                .take(1 << 20)
                .read_to_end(&mut json)
                .ok()?;
            Some((
                i,
                match serde_json::from_slice(&json).ok()? {
                    Saved::Contents(c) => c,
                    Saved::Accounts(accounts) => Contents { accounts, modules: None },
                },
            ))
        })
    }

    /// Seal `specs` into slot `i` with `key`.
    fn seal(&mut self, i: usize, key: &Key, contents: &Contents) -> Result<()> {
        let json = serde_json::to_vec(contents).map_err(|e| Error::Storage(e.to_string()))?;
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(&json).map_err(|e| Error::Storage(e.to_string()))?;
        let packed = enc.finish().map_err(|e| Error::Storage(e.to_string()))?;
        if packed.len() + 2 > PLAIN {
            return Err(Error::Invalid(
                "That's as much as fits under one PIN. Remove a private account or a module first".into(),
            ));
        }
        let mut plain = Zeroizing::new(vec![0u8; PLAIN]);
        plain[..2].copy_from_slice(&(packed.len() as u16).to_be_bytes());
        plain[2..2 + packed.len()].copy_from_slice(&packed);
        let mut nonce = [0u8; NONCE];
        rand::thread_rng().fill_bytes(&mut nonce);
        let cipher = XChaCha20Poly1305::new_from_slice(&key.key[..])
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let sealed = cipher
            .encrypt(XNonce::from_slice(&nonce), plain.as_ref())
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let mut slot = nonce.to_vec();
        slot.extend(sealed);
        debug_assert_eq!(slot.len(), SLOT_BYTES);
        self.0[i] = slot;
        Ok(())
    }

    /// Fill slot `i` with random bytes again (its set is gone).
    fn clear(&mut self, i: usize) {
        rand::thread_rng().fill_bytes(&mut self.0[i]);
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A PIN's key, and the slot a new set under it goes in.
pub struct Key {
    key: Zeroizing<[u8; 32]>,
    home: usize,
}

impl Key {
    /// Argon2id (64 MiB, 3 passes: about half a second on a phone) over the
    /// PIN, salted from the seed.
    fn derive(pin: &str, salt: &[u8]) -> Result<Key> {
        let params = argon2::Params::new(64 * 1024, 3, 1, Some(40))
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let mut out = Zeroizing::new([0u8; 40]);
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(pin.as_bytes(), salt, &mut out[..])
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&out[..32]);
        let mut n = [0u8; 8];
        n.copy_from_slice(&out[32..]);
        Ok(Key {
            key,
            home: (u64::from_le_bytes(n) % SLOTS as u64) as usize,
        })
    }
}

/// An open set of private accounts.
pub struct Session {
    key: Key,
    /// The slot the set is in (`None`: nothing saved under this PIN yet).
    slot: Option<usize>,
    pub specs: Vec<AccountSpec>,
    /// The modules on their screen, once customised.
    modules: Option<Vec<InstalledModule>>,
    /// How the accounts looked when the cache was last written (see
    /// [`print_of`]; 0: not yet).
    kept: u64,
}

impl Session {
    pub fn has(&self, id: &AccountId) -> bool {
        self.specs.iter().any(|s| s.id() == id)
    }
}

/// What the app shows about private accounts.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateView {
    /// A PIN has been entered (whether or not it opened anything).
    pub open: bool,
    pub accounts: Vec<AccountInfo>,
    /// The modules on their screen (`None`: not customised yet).
    pub modules: Option<Vec<InstalledModule>>,
}

fn check_pin(pin: &str) -> Result<()> {
    let n = pin.chars().count();
    if n < MIN_PIN {
        return Err(Error::Invalid(format!("Use at least {MIN_PIN} digits")));
    }
    if n > MAX_PIN {
        return Err(Error::Invalid("That PIN is too long".into()));
    }
    Ok(())
}

fn can_be_private(spec: &AccountSpec) -> bool {
    matches!(spec, AccountSpec::Hardware { .. } | AccountSpec::WatchOnly { .. })
}

/// An id for a private account: random, so the wallet's own id counter
/// (which is in its settings) never shows that one was made.
pub fn private_id(prefix: &str) -> AccountId {
    let mut b = [0u8; 5];
    rand::thread_rng().fill_bytes(&mut b);
    AccountId(format!("{prefix}-p{}", hex(&b)))
}

impl AppState {
    async fn pin_key(&self, pin: &str) -> Result<Key> {
        check_pin(pin)?;
        let salt = {
            let guard = self.inner.lock().await;
            let u = guard.as_ref().ok_or(Error::Locked)?;
            Zeroizing::new(u.seed.bip85_child(SALT_CHILD)?.phrase().to_string())
        };
        let pin = Zeroizing::new(pin.to_string());
        tokio::task::spawn_blocking(move || Key::derive(&pin, salt.as_bytes()))
            .await
            .map_err(|e| Error::Crypto(e.to_string()))?
    }

    /// Enter a PIN: open the private accounts it protects (none, if it
    /// protects none). Any set already open is closed first.
    pub async fn private_open(&self, pin: &str) -> Result<()> {
        self.check_screen()?;
        let key = self.pin_key(pin).await?;
        self.private_close().await;
        // What this PIN's accounts had learned when they were last open.
        let kept: std::collections::HashMap<String, Vec<u8>> = {
            let (file, k) = (cache(&self.paths), key.key.clone());
            tokio::task::spawn_blocking(move || file.open(&k).map(|(_, bytes)| sessions_core::slotfile::unpack(&bytes)))
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .collect()
        };
        let block = Block::read(&self.paths.hidden())?;
        let (slot, specs, modules) = match block.open(&key) {
            Some((i, c)) => (Some(i), c.accounts, c.modules),
            None => (None, Vec::new(), None),
        };
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let master = u.seed.master_xpriv(u.config.network)?;
        let mut session = Session { key, slot, specs: Vec::new(), modules, kept: 0 };
        for spec in specs.into_iter().filter(can_be_private) {
            // One that can't open right now (offline) is kept, not dropped.
            let snapshot = kept.get(&spec.id().0).map(Vec::as_slice);
            if let Ok(Opened::Onchain(a)) = self.open_private(&spec, &u.seed, &master, &u.config, snapshot).await {
                u.onchain.insert(spec.id().clone(), a.clone());
                u.wallet.add_account(a).await;
            }
            session.specs.push(spec);
        }
        crate::scrub::set_quiet(session.specs.iter().map(|s| s.id().0.clone()).collect());
        u.hidden = Some(session);
        u.refresh_monitor();
        Ok(())
    }

    /// Close the open set: its accounts leave the running wallet.
    pub async fn private_close(&self) {
        let mut guard = self.inner.lock().await;
        let Some(u) = guard.as_mut() else { return };
        let Some(session) = u.hidden.take() else { return };
        // What they learned is kept (sealed) for the next time.
        let open: Vec<_> = session.specs.iter().filter_map(|s| u.onchain.get(s.id()).cloned()).collect();
        if !open.is_empty() {
            keep(cache(&self.paths), session.key.key.clone(), open).await;
        }
        for spec in &session.specs {
            u.wallet.remove_account(spec.id()).await;
            u.onchain.remove(spec.id());
        }
        u.refresh_monitor();
        crate::scrub::set_quiet(Vec::new());
    }

    /// Tests: the slot a new set under `pin` goes in.
    #[cfg(test)]
    pub async fn private_home(&self, pin: &str) -> usize {
        self.pin_key(pin).await.unwrap().home
    }

    /// Whether `pin` is the one that's open (asked for again before the
    /// first account goes under a new PIN, to catch a mistyped one).
    pub async fn private_confirm(&self, pin: &str) -> Result<bool> {
        let key = self.pin_key(pin).await?;
        let guard = self.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        Ok(u.hidden.as_ref().is_some_and(|s| s.key.key == key.key))
    }

    /// The open set's accounts.
    pub async fn private_view(&self) -> Result<PrivateView> {
        self.check_screen()?;
        let (wallet, ids, modules) = {
            let guard = self.inner.lock().await;
            let u = guard.as_ref().ok_or(Error::Locked)?;
            let Some(s) = &u.hidden else {
                return Ok(PrivateView { open: false, accounts: Vec::new(), modules: None });
            };
            (
                u.wallet.clone(),
                s.specs.iter().map(|s| s.id().clone()).collect::<Vec<_>>(),
                s.modules.clone(),
            )
        };
        let mut accounts = Vec::new();
        for id in ids {
            if let Ok(a) = wallet.account(&id).await {
                if let Ok(info) = a.info().await {
                    accounts.push(info);
                }
            }
        }
        // Once an account has been read, and whenever one changes, what
        // they have learned is kept: the app may be closed without a lock.
        if accounts.iter().any(|a| !a.scanning) {
            let print = print_of(&accounts);
            let job = {
                let mut guard = self.inner.lock().await;
                match guard.as_mut() {
                    Some(u) => match u.hidden.as_mut() {
                        Some(s) if s.kept != print => {
                            s.kept = print;
                            let open: Vec<_> = s.specs.iter().filter_map(|x| u.onchain.get(x.id()).cloned()).collect();
                            Some((s.key.key.clone(), open))
                        }
                        _ => None,
                    },
                    None => None,
                }
            };
            if let Some((key, open)) = job {
                keep(cache(&self.paths), key, open).await;
            }
        }
        Ok(PrivateView { open: true, accounts, modules })
    }

    /// Ids of the open set's accounts (to keep them out of everything else).
    pub async fn private_ids(&self) -> Vec<AccountId> {
        let guard = self.inner.lock().await;
        guard
            .as_ref()
            .and_then(|u| u.hidden.as_ref())
            .map(|s| s.specs.iter().map(|s| s.id().clone()).collect())
            .unwrap_or_default()
    }

    /// The open set's payments, newest first.
    pub async fn private_activity(&self, limit: usize) -> Result<Vec<Payment>> {
        self.check_screen()?;
        let ids = self.private_ids().await;
        let wallet = {
            let guard = self.inner.lock().await;
            guard.as_ref().ok_or(Error::Locked)?.wallet.clone()
        };
        let mut out = Vec::new();
        for id in ids {
            if let Ok(a) = wallet.account(&id).await {
                out.extend(a.payments(limit).await.unwrap_or_default());
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out.truncate(limit);
        Ok(out)
    }

    /// Save the open set to the block (on disk, and on to the backup).
    pub(crate) fn private_save(&self, session: &mut Session) -> Result<()> {
        let path = self.paths.hidden();
        let mut block = Block::read(&path)?;
        // The set may have moved (another device's change merged in).
        let slot = block.open(&session.key).map(|(i, _)| i).or(session.slot);
        // With no accounts left there's nothing to lay out either.
        if session.specs.is_empty() {
            session.modules = None;
            // The last account under this PIN is gone: so is what was kept of them.
            if let Err(e) = cache(&self.paths).clear(&session.key.key) {
                tracing::warn!("cache: {e}");
            }
        }
        match (slot, session.specs.is_empty()) {
            (Some(i), true) => {
                block.clear(i);
                session.slot = None;
            }
            (None, true) => {}
            (slot, false) => {
                let i = slot.unwrap_or(session.key.home);
                block.seal(
                    i,
                    &session.key,
                    &Contents { accounts: session.specs.clone(), modules: session.modules.clone() },
                )?;
                session.slot = Some(i);
            }
        }
        block.save(&path)?;
        self.backup.touch();
        Ok(())
    }

    /// Add a hardware or watch-only account to the open set.
    pub async fn private_add(&self, spec: AccountSpec) -> Result<AccountId> {
        if !can_be_private(&spec) {
            return Err(Error::Invalid(
                "Only hardware and watch-only accounts can be private".into(),
            ));
        }
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let master = u.seed.master_xpriv(u.config.network)?;
        let Some(session) = u.hidden.as_mut() else {
            return Err(Error::Invalid("Enter your private PIN first".into()));
        };
        let descriptors = |s: &AccountSpec| match s {
            AccountSpec::Hardware { descriptors, .. } | AccountSpec::WatchOnly { descriptors, .. } => {
                Some(descriptors.clone())
            }
            _ => None,
        };
        let new = descriptors(&spec);
        if session.specs.iter().any(|s| {
            matches!((descriptors(s), &new), (Some(a), Some(b)) if rail_onchain::descriptors::same_account(&a, b))
        }) {
            return Err(Error::Invalid("That account is already added".into()));
        }
        let Opened::Onchain(account) = self.open_private(&spec, &u.seed, &master, &u.config, None).await? else {
            return Err(Error::Invalid("Only on-chain accounts can be private".into()));
        };
        let id = spec.id().clone();
        session.specs.push(spec);
        if let Err(e) = self.private_save(session) {
            session.specs.pop();
            return Err(e);
        }
        crate::scrub::set_quiet(session.specs.iter().map(|s| s.id().0.clone()).collect());
        u.onchain.insert(id.clone(), account.clone());
        u.wallet.add_account(account).await;
        u.refresh_monitor();
        Ok(id)
    }

    /// Take an account out of the open set. Returns its settings.
    pub async fn private_remove(&self, id: &AccountId) -> Result<AccountSpec> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let session = u.hidden.as_mut().ok_or(Error::Locked)?;
        let at = session
            .specs
            .iter()
            .position(|s| s.id() == id)
            .ok_or_else(|| Error::Invalid("No such private account".into()))?;
        let spec = session.specs.remove(at);
        let modules = session.modules.clone();
        if let Some(m) = session.modules.as_mut() {
            m.retain(|m| !m.id.ends_with(&format!(":{}", id.0)));
        }
        if let Err(e) = self.private_save(session) {
            session.specs.insert(at, spec);
            session.modules = modules;
            return Err(e);
        }
        u.wallet.remove_account(id).await;
        u.onchain.remove(id);
        u.refresh_monitor();
        Ok(spec)
    }

    /// Save how the open set's screen is laid out.
    pub async fn private_save_modules(&self, modules: Vec<InstalledModule>) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let session = u.hidden.as_mut().ok_or(Error::Locked)?;
        // Nothing to keep a layout for (and nothing saved) without accounts.
        if session.specs.is_empty() {
            return Ok(());
        }
        let old = session.modules.replace(modules);
        if let Err(e) = self.private_save(session) {
            session.modules = old;
            return Err(e);
        }
        Ok(())
    }

    /// Rename an account of the open set.
    pub async fn private_rename(&self, id: &AccountId, name: &str) -> Result<()> {
        let name = check_name(name)?;
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let session = u.hidden.as_mut().ok_or(Error::Locked)?;
        let spec = session
            .specs
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| Error::Invalid("No such private account".into()))?;
        let old = std::mem::replace(spec.name_mut(), name.clone());
        if let Err(e) = self.private_save(session) {
            if let Some(s) = session.specs.iter_mut().find(|s| s.id() == id) {
                *s.name_mut() = old;
            }
            return Err(e);
        }
        if let Ok(live) = u.wallet.account(id).await {
            live.set_name(&name)?;
        }
        Ok(())
    }

    /// Make one of the wallet's hardware or watch-only accounts private: it
    /// moves into the open set and leaves the wallet's settings, home
    /// screen and files. Its labels don't come along.
    pub async fn make_private(&self, id: &AccountId) -> Result<AccountId> {
        let mut spec = {
            let guard = self.inner.lock().await;
            let u = guard.as_ref().ok_or(Error::Locked)?;
            if u.hidden.is_none() {
                return Err(Error::Invalid("Enter your private PIN first".into()));
            }
            u.config
                .accounts
                .iter()
                .find(|a| a.id() == id)
                .cloned()
                .ok_or_else(|| Error::Invalid("No such account".into()))?
        };
        let new_id = match &mut spec {
            AccountSpec::Hardware { id, .. } => {
                *id = private_id("hw");
                id.clone()
            }
            AccountSpec::WatchOnly { id, .. } => {
                *id = private_id("watch");
                id.clone()
            }
            _ => {
                return Err(Error::Invalid(
                    "Only hardware and watch-only accounts can be private".into(),
                ))
            }
        };
        // Out of the public wallet first (the same descriptors can't be
        // open twice), then into the set; put back if that fails.
        let old = self.forget_account(id).await?;
        if let Err(e) = self.private_add(spec).await {
            let _ = self.add_account(old).await;
            return Err(e);
        }
        Ok(new_id)
    }

    /// Make a private account an ordinary one again.
    pub async fn make_public(&self, id: &AccountId) -> Result<AccountId> {
        let mut spec = self.private_remove(id).await?;
        let back = spec.clone();
        {
            let mut guard = self.inner.lock().await;
            let u = guard.as_mut().ok_or(Error::Locked)?;
            match &mut spec {
                AccountSpec::Hardware { id, .. } => *id = u.config.fresh_id("hw"),
                AccountSpec::WatchOnly { id, .. } => *id = u.config.fresh_id("watch"),
                _ => {}
            }
        }
        match self.add_account(spec).await {
            Ok(id) => Ok(id),
            Err(e) => {
                let _ = self.private_add(back).await;
                Err(e)
            }
        }
    }

    /// Remove an account from the wallet's settings, home screen and disk
    /// (not its funds: those are wherever its keys are). Returns its spec.
    async fn forget_account(&self, id: &AccountId) -> Result<AccountSpec> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let at = u
            .config
            .accounts
            .iter()
            .position(|a| a.id() == id)
            .ok_or_else(|| Error::Invalid("No such account".into()))?;
        let spec = u.config.accounts.remove(at);
        u.wallet.remove_account(id).await;
        if u.onchain.remove(id).is_some() {
            u.refresh_monitor();
        }
        u.config
            .layout
            .modules
            .retain(|m| !m.id.ends_with(&format!(":{}", id.0)));
        self.save_config(&u.config)?;
        for path in self.paths.onchain_files(id) {
            let _ = std::fs::remove_file(path);
        }
        Ok(spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, name: &str) -> AccountSpec {
        let x = "[73c5da0a/84'/0'/0']xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
        AccountSpec::WatchOnly {
            id: AccountId(id.into()),
            name: name.into(),
            descriptors: rail_onchain::DescriptorPair {
                external: format!("wpkh({x}/0/*)"),
                internal: format!("wpkh({x}/1/*)"),
            },
        }
    }

    fn set(accounts: Vec<AccountSpec>) -> Contents {
        Contents { accounts, modules: None }
    }

    fn key(pin: &str) -> Key {
        // Cheap parameters: the real ones take half a second a go.
        let mut k = Zeroizing::new([0u8; 32]);
        for (i, b) in pin.bytes().enumerate() {
            k[i % 32] ^= b.wrapping_add(i as u8);
        }
        Key { home: k[0] as usize % SLOTS, key: k }
    }

    #[test]
    fn a_pin_opens_only_its_own_set() {
        let mut block = Block::random();
        let (a, b) = (key("111111"), key("222222"));
        assert!(block.open(&a).is_none());
        block.seal(a.home, &a, &set(vec![spec("w-1", "Cold")])).unwrap();
        let other = (a.home + 1) % SLOTS;
        block.seal(other, &b, &set(vec![spec("w-2", "Deep"), spec("w-3", "Deeper")])).unwrap();
        let (i, c) = block.open(&a).unwrap();
        assert_eq!((i, c.accounts.len(), c.accounts[0].name()), (a.home, 1, "Cold"));
        assert_eq!(block.open(&b).unwrap().1.accounts.len(), 2);
        assert!(block.open(&key("333333")).is_none());
        // Cleared: gone, and the other set untouched.
        block.clear(a.home);
        assert!(block.open(&a).is_none());
        assert!(block.open(&b).is_some());
    }

    #[test]
    fn the_block_is_always_the_same_size_and_round_trips() {
        let mut block = Block::random();
        let k = key("123456");
        // Ten different accounts fit under one PIN.
        let many: Vec<_> = (0..10)
            .map(|i| {
                let mut r = [0u8; 78];
                rand::thread_rng().fill_bytes(&mut r);
                let x = format!("[73c5da0a/84'/0'/{i}']xpub{}", hex(&r));
                AccountSpec::Hardware {
                    id: private_id("hw"),
                    name: format!("Hardware wallet {i}"),
                    device: "Trezor".into(),
                    fingerprint: "73c5da0a".into(),
                    descriptors: rail_onchain::DescriptorPair {
                        external: format!("wpkh({x}/0/*)"),
                        internal: format!("wpkh({x}/1/*)"),
                    },
                }
            })
            .collect();
        // … with a customised screen: a card each and the usual modules.
        let m = |id: String| InstalledModule { id, size: "small".into(), config: Value::Null };
        let mut modules: Vec<_> = many.iter().map(|a| m(format!("hardware:{}", a.id()))).collect();
        modules.extend(["balance", "activity", "pay-receive", "price", "fees"].map(|t| m(t.into())));
        block.seal(3, &k, &Contents { accounts: many, modules: Some(modules) }).unwrap();
        let back = block.open(&k).unwrap().1;
        assert_eq!((back.accounts.len(), back.modules.unwrap().len()), (10, 15));
        // A set saved by 0.1.56 (a bare list) still opens.
        let old = serde_json::to_vec(&vec![spec("w-9", "Old")]).unwrap();
        assert!(matches!(serde_json::from_slice::<Saved>(&old).unwrap(), Saved::Accounts(a) if a.len() == 1));
        assert!(block.0.iter().all(|s| s.len() == SLOT_BYTES));
        let json = block.to_json();
        assert!(Block::from_json(&json).unwrap() == block);
        assert!(Block::from_json(&serde_json::json!(["00"])).is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("block.bin");
        block.save(&path).unwrap();
        assert!(Block::load(&path).unwrap() == block);
        assert_eq!(std::fs::metadata(&path).unwrap().len() as usize, SLOTS * SLOT_BYTES);
    }

    /// How many 2-of-3 multisig wallets fit under one PIN.
    #[test]
    fn several_multisig_wallets_fit_under_one_pin() {
        let mut block = Block::random();
        let k = key("123456");
        let xpub = || {
            let mut r = [0u8; 78];
            rand::thread_rng().fill_bytes(&mut r);
            format!("xpub{}", bdk_base58(&r))
        };
        let wallets: Vec<_> = (0..4)
            .map(|i| {
                let keys: Vec<String> = (0..3).map(|j| format!("[0f05694{j}/48'/0'/0'/2']{}", xpub())).collect();
                let d = |b: u8| format!("wsh(sortedmulti(2,{}))", keys.iter().map(|k| format!("{k}/{b}/*")).collect::<Vec<_>>().join(","));
                AccountSpec::WatchOnly {
                    id: private_id("watch"),
                    name: format!("Family vault {i}"),
                    descriptors: rail_onchain::DescriptorPair { external: d(0), internal: d(1) },
                }
            })
            .collect();
        block.seal(0, &k, &set(wallets)).unwrap();
        assert_eq!(block.open(&k).unwrap().1.accounts.len(), 4);
    }

    /// Random base58, as incompressible as a real extended key.
    fn bdk_base58(bytes: &[u8]) -> String {
        const A: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        bytes.iter().chain(bytes.iter().rev()).take(107).map(|b| A[*b as usize % 58] as char).collect()
    }

    #[test]
    fn too_many_accounts_are_refused_not_truncated() {
        let mut block = Block::random();
        let k = key("123456");
        let before = block.clone();
        // Random ids don't compress: these can't fit.
        let many: Vec<_> = (0..200)
            .map(|i| {
                let mut r = [0u8; 20];
                rand::thread_rng().fill_bytes(&mut r);
                spec(&format!("w-{}", hex(&r)), &format!("Account {i}"))
            })
            .collect();
        assert!(block.seal(0, &k, &set(many)).is_err());
        assert!(block == before);
    }

    #[test]
    fn devices_merge_slot_by_slot() {
        let base = Block::random();
        let (a, b) = (key("111111"), key("222222"));
        let (mut phone, mut desk) = (base.clone(), base.clone());
        phone.seal(1, &a, &set(vec![spec("w-1", "Phone's")])).unwrap();
        desk.seal(5, &b, &set(vec![spec("w-2", "Desk's")])).unwrap();
        let merged = Block::merge(Some(&base), &phone, &desk);
        assert!(merged.open(&a).is_some() && merged.open(&b).is_some());
        // The other way round gives the same.
        assert!(Block::merge(Some(&base), &desk, &phone) == merged);
        // An old copy from the relays doesn't undo a local change.
        assert!(Block::merge(Some(&base), &phone, &base) == phone);
        // A new device takes what's there.
        assert!(Block::merge(None, &Block::random(), &phone) == phone);
    }

    /// Every file under `root` that contains `needle`.
    fn files_with(root: &Path, needle: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.to_string_lossy().contains(needle)
                    || std::fs::read(&p)
                        .map(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
                        .unwrap_or(false)
                {
                    found.push(p.display().to_string());
                }
            }
        }
        found
    }

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

    async fn public_names(s: &AppState) -> Vec<String> {
        let g = s.inner.lock().await;
        g.as_ref().unwrap().config.accounts.iter().map(|a| a.name().to_string()).collect()
    }

    /// "Connect to spend" on a private account: it becomes the device's, in
    /// the sealed set only, and comes back that way with the PIN.
    #[tokio::test]
    async fn a_private_watched_account_becomes_a_hardware_account() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(dir.path().to_path_buf(), None);
        s.create(sessions_core::keystore::Seed::from_phrase(PHRASE).unwrap(), "123456").await.unwrap();
        s.private_open("111111").await.unwrap();
        let export = format!("[73c5da0a/84h/0h/0h]{XPUB}");
        let d = rail_onchain::descriptors::import(&export, sessions_core::Network::Bitcoin).unwrap();
        let id = s
            .private_add(AccountSpec::WatchOnly { id: private_id("watch"), name: "Deep cold".into(), descriptors: d })
            .await
            .unwrap();
        s.private_save_modules(vec![InstalledModule { id: format!("watch:{id}"), size: "small".into(), config: Value::Null }]).await.unwrap();
        // A device with another wallet: nothing changes.
        let other = "[00000001/84h/0h/0h]xpub6BosfCnifzxcFwrSzQiqu2DBVTshkCXacvNsWGYJVVhhawA7d4R5WSWGFNbi8Aw6ZRc1brxMyWMzG3DSSSSoekkudhUd9yLb6qx39T9nMdj";
        assert!(s.connect_hardware(&id, other, "Jade").await.is_err());
        assert!(matches!(s.private_view().await.unwrap().accounts[0].custody, sessions_core::Custody::WatchOnly));
        s.connect_hardware(&id, &export, "Jade").await.unwrap();
        let v = s.private_view().await.unwrap();
        assert_eq!((v.accounts.len(), v.accounts[0].id.clone(), v.accounts[0].name.as_str()), (1, id.clone(), "Deep cold"));
        assert!(matches!(&v.accounts[0].custody, sessions_core::Custody::Hardware { device, fingerprint } if device == "Jade" && fingerprint == "73c5da0a"));
        // Nothing of it outside the block; the wallet's own accounts untouched.
        assert_eq!(public_names(&s).await, ["Spending"]);
        for needle in ["Deep cold", XPUB, id.0.as_str()] {
            assert_eq!(files_with(dir.path(), needle), Vec::<String>::new(), "{needle}");
        }
        // Closed and opened again: still the device's, its screen kept.
        s.private_close().await;
        s.private_open("111111").await.unwrap();
        let v = s.private_view().await.unwrap();
        assert!(matches!(v.accounts[0].custody, sessions_core::Custody::Hardware { .. }));
        assert_eq!(v.modules.unwrap()[0].id, format!("watch:{id}"));
    }

    /// The whole life of a private account: nothing about it in the
    /// wallet's settings, backup contents or files; a wrong PIN looks like
    /// no private accounts; it survives a lock; and it can be made an
    /// ordinary account again and back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn private_accounts_leave_no_trace_and_come_back_with_the_pin() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(dir.path().to_path_buf(), None);
        s.create(sessions_core::keystore::Seed::from_phrase(PHRASE).unwrap(), "123456").await.unwrap();
        let size = |p: &Path| std::fs::metadata(p).unwrap().len() as usize;
        assert_eq!(size(&s.paths.hidden()), SLOTS * SLOT_BYTES, "every wallet has the block");
        let cache_file = cache(&s.paths);
        assert_eq!(size(cache_file.path()), CACHE_SLOTS * CACHE_SLOT_BYTES, "and the cache file");
        let untouched = std::fs::read(cache_file.path()).unwrap();

        // Nothing set up: any PIN opens an empty set.
        assert!(!s.private_view().await.unwrap().open);
        s.private_open("111111").await.unwrap();
        let v = s.private_view().await.unwrap();
        assert!(v.open && v.accounts.is_empty());
        assert!(s.private_open("123").await.is_err(), "too short");

        // Add a watch-only account under 111111.
        s.private_open("111111").await.unwrap();
        assert!(s.private_confirm("111111").await.unwrap());
        assert!(!s.private_confirm("111112").await.unwrap());
        let d = rail_onchain::descriptors::import(&format!("[73c5da0a/84h/0h/0h]{XPUB}"), sessions_core::Network::Bitcoin).unwrap();
        let id = s
            .private_add(AccountSpec::WatchOnly { id: private_id("watch"), name: "Deep cold".into(), descriptors: d.clone() })
            .await
            .unwrap();
        let v = s.private_view().await.unwrap();
        assert_eq!(v.accounts.len(), 1);
        assert_eq!(v.accounts[0].name, "Deep cold");
        assert_eq!(s.private_ids().await, vec![id.clone()]);

        // Not in the settings, not in what's backed up (but the block is),
        // not in any file, under any name.
        assert_eq!(public_names(&s).await, ["Spending"]);
        let snap = crate::backup::gather(&s).await.unwrap();
        let text = serde_json::to_string(&snap).unwrap();
        assert!(!text.contains("Deep cold") && !text.contains(XPUB) && !text.contains(&id.0));
        assert!(Block::from_json(&snap["block"]).is_some());
        for needle in ["Deep cold", XPUB, id.0.as_str()] {
            assert_eq!(files_with(dir.path(), needle), Vec::<String>::new(), "{needle}");
        }
        // A multisig wallet can be watched privately too (2-of-3 here).
        let m = sessions_core::keystore::Seed::from_phrase(PHRASE).unwrap().master_xpriv(sessions_core::Network::Bitcoin).unwrap();
        let keys: Vec<String> = (0..3)
            .map(|i| format!("{}/<0;1>/*", rail_onchain::descriptors::key_expression(&m, &format!("m/48'/0'/{i}'/2'")).unwrap()))
            .collect();
        let multi = rail_onchain::descriptors::import(&format!("wsh(sortedmulti(2,{}))", keys.join(",")), sessions_core::Network::Bitcoin).unwrap();
        let vault = s
            .private_add(AccountSpec::WatchOnly { id: private_id("watch"), name: "Family vault".into(), descriptors: multi })
            .await
            .unwrap();
        let v = s.private_view().await.unwrap();
        assert_eq!(v.accounts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Deep cold", "Family vault"]);
        assert!(matches!(v.accounts[1].custody, sessions_core::Custody::WatchOnly));
        assert_eq!(files_with(dir.path(), "Family vault"), Vec::<String>::new());
        s.private_remove(&vault).await.unwrap();

        // Hot accounts can't be private.
        assert!(s
            .private_add(AccountSpec::Savings { id: "savings".into(), name: "x".into(), account_index: 0, payjoin_receive: false })
            .await
            .is_err());
        // The same account twice is refused.
        assert!(s
            .private_add(AccountSpec::WatchOnly { id: private_id("watch"), name: "Again".into(), descriptors: d.clone() })
            .await
            .is_err());

        // Closed: gone from the running wallet. A wrong PIN: an empty set,
        // just like a wallet without any.
        assert_eq!(std::fs::read(cache_file.path()).unwrap(), untouched, "nothing is kept before there is something to keep");
        s.private_close().await;
        // What the account knew is kept, sealed: the file is the same size,
        // one slot of it changed, and nothing in it can be read.
        let kept = std::fs::read(cache_file.path()).unwrap();
        assert_eq!(kept.len(), CACHE_SLOTS * CACHE_SLOT_BYTES);
        let changed = kept.chunks(CACHE_SLOT_BYTES).zip(untouched.chunks(CACHE_SLOT_BYTES)).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 1);
        for needle in ["Deep cold", XPUB, id.0.as_str()] {
            assert_eq!(files_with(dir.path(), needle), Vec::<String>::new(), "{needle}");
        }
        assert!(!s.private_view().await.unwrap().open);
        assert!(s.inner.lock().await.as_ref().unwrap().wallet.account(&id).await.is_err());
        s.private_open("999999").await.unwrap();
        let v = s.private_view().await.unwrap();
        assert!(v.open && v.accounts.is_empty());

        // A PIN that opens nothing keeps nothing.
        s.private_close().await;
        assert_eq!(std::fs::read(cache_file.path()).unwrap(), kept, "a wrong PIN writes nothing");

        // Lock, unlock, right PIN: it's back.
        s.lock().await;
        let seed = s.open_vault("123456").await.unwrap();
        s.unlock_with(seed).await.unwrap();
        assert!(!s.private_view().await.unwrap().open, "a lock closes them");
        s.private_open("111111").await.unwrap();
        let v = s.private_view().await.unwrap();
        assert_eq!(v.accounts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Deep cold"]);
        let id = v.accounts[0].id.clone();
        s.private_rename(&id, "Deeper cold").await.unwrap();
        // Its screen's layout is kept with it (and nowhere else).
        assert!(v.modules.is_none());
        let m = |id: String| InstalledModule { id, size: "small".into(), config: Value::Null };
        s.private_save_modules(vec![m("balance".into()), m(format!("watch:{id}"))]).await.unwrap();
        s.private_open("111111").await.unwrap();
        assert_eq!(s.private_view().await.unwrap().modules.unwrap().len(), 2);
        assert_eq!(files_with(dir.path(), &format!("watch:{id}")), Vec::<String>::new());

        // A second PIN keeps a set of its own.
        s.private_open("222222").await.unwrap();
        assert!(s.private_view().await.unwrap().accounts.is_empty());

        // Public again, from its settings…
        s.private_open("111111").await.unwrap();
        let public = s.make_public(&id).await.unwrap();
        assert_eq!(public_names(&s).await, ["Spending", "Deeper cold"]);
        assert!(s.private_view().await.unwrap().accounts.is_empty());
        assert!(!files_with(dir.path(), "Deeper cold").is_empty());
        // … and private once more: out of the settings and off the disk.
        let again = s.make_private(&public).await.unwrap();
        assert_eq!(public_names(&s).await, ["Spending"]);
        assert_eq!(s.private_ids().await, vec![again]);
        for needle in ["Deeper cold", XPUB, public.0.as_str()] {
            assert_eq!(files_with(dir.path(), needle), Vec::<String>::new(), "{needle}");
        }
        // Removing the last one empties the set.
        let last = s.private_ids().await[0].clone();
        s.private_remove(&last).await.unwrap();
        s.private_open("111111").await.unwrap();
        assert!(s.private_view().await.unwrap().accounts.is_empty());
    }

    #[test]
    fn real_keys_differ_by_pin_and_by_wallet() {
        let a = Key::derive("123456", b"salt one").unwrap();
        let b = Key::derive("123457", b"salt one").unwrap();
        let c = Key::derive("123456", b"salt two").unwrap();
        assert!(a.key != b.key && a.key != c.key);
        assert_eq!(Key::derive("123456", b"salt one").unwrap().key, a.key);
    }
}
