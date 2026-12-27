//! Non-secret wallet configuration, stored as `config.json` next to the vault.
//! It holds public descriptors and preferences only: never keys.

use std::path::{Path, PathBuf};

use rail_onchain::{descriptors, DescriptorPair};
use serde::{Deserialize, Serialize};
use sessions_core::modules::Layout;
use sessions_core::{AccountId, Error, Network, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountSpec {
    /// BIP84 single-sig from the app seed.
    Savings {
        id: AccountId,
        name: String,
        account_index: u32,
        /// Offer payjoin when receiving (BIP77). Off by default.
        #[serde(default)]
        payjoin_receive: bool,
    },
    /// Spark / Lightning, seeded from a BIP85 child.
    Spending { id: AccountId, name: String },
    /// A multisig vault. `name` is the vault's label; each key has its own.
    Multisig {
        id: AccountId,
        name: String,
        threshold: u8,
        total: u8,
        descriptors: DescriptorPair,
        /// BIP48 account index of this phone's key, when one of the keys is
        /// the phone's own (older vaults always had one).
        local_account: Option<u32>,
        /// The keys, with labels and where each lives. Empty on vaults made
        /// before keys were labelled (read from the descriptor then).
        #[serde(default)]
        keys: Vec<VaultKey>,
        /// Who coordinates spending. Just this wallet today; group wallets
        /// (members on other phones, a shared chat) come later.
        #[serde(default)]
        coordination: Coordination,
    },
    Hardware {
        id: AccountId,
        name: String,
        device: String,
        fingerprint: String,
        descriptors: DescriptorPair,
    },
    WatchOnly {
        id: AccountId,
        name: String,
        descriptors: DescriptorPair,
    },
    Ecash {
        id: AccountId,
        name: String,
        mint_url: String,
    },
}

/// One key of a multisig vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultKey {
    /// Master fingerprint, 8 lowercase hex.
    pub fingerprint: String,
    /// `m/48'/0'/0'/2'` style.
    pub path: String,
    pub xpub: String,
    /// What the user calls it ("Kitchen BitBox", "Mum's Jade").
    pub label: String,
    pub source: KeySource,
    /// A group member who holds it (group wallets, later). `None`: you.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<KeyHolder>,
}

/// Where a vault key lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum KeySource {
    /// This phone's own key, from its recovery phrase (BIP48 `account`).
    Phone { account: u32 },
    /// A hardware wallet (`device` is its name, e.g. "BitBox02").
    Device { device: String },
    /// Someone else's or somewhere else: added from a file, QR or text.
    External,
}

/// A group member holding a key (group wallets, later): their Nostr key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyHolder {
    pub npub: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// How a vault's spending is coordinated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Coordination {
    /// Every key is yours: proposals stay on this phone.
    #[default]
    Solo,
    /// Shared with other people (later: a WhiteNoise / Marmot group on
    /// Nostr carries proposals, signatures and chat between members).
    Group {
        /// The group's id on the messaging layer.
        group_id: String,
    },
}

impl AccountSpec {
    pub fn id(&self) -> &AccountId {
        match self {
            AccountSpec::Savings { id, .. }
            | AccountSpec::Spending { id, .. }
            | AccountSpec::Multisig { id, .. }
            | AccountSpec::Hardware { id, .. }
            | AccountSpec::WatchOnly { id, .. }
            | AccountSpec::Ecash { id, .. } => id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            AccountSpec::Savings { name, .. }
            | AccountSpec::Spending { name, .. }
            | AccountSpec::Multisig { name, .. }
            | AccountSpec::Hardware { name, .. }
            | AccountSpec::WatchOnly { name, .. }
            | AccountSpec::Ecash { name, .. } => name,
        }
    }

    pub fn name_mut(&mut self) -> &mut String {
        match self {
            AccountSpec::Savings { name, .. }
            | AccountSpec::Spending { name, .. }
            | AccountSpec::Multisig { name, .. }
            | AccountSpec::Hardware { name, .. }
            | AccountSpec::WatchOnly { name, .. }
            | AccountSpec::Ecash { name, .. } => name,
        }
    }

    /// The on-chain wallet this account shares keys with: `"hot"` for every
    /// account from the app seed, `"hw:<fingerprint>"` per hardware wallet.
    pub fn group(&self) -> Option<String> {
        match self {
            AccountSpec::Savings { .. } => Some("hot".into()),
            AccountSpec::Hardware {
                fingerprint,
                descriptors: d,
                ..
            } => {
                let fp = if fingerprint.is_empty() {
                    descriptors::fingerprints(&d.external)
                        .ok()?
                        .into_iter()
                        .next()?
                } else {
                    fingerprint.clone()
                };
                Some(format!("hw:{}", fp.to_lowercase()))
            }
            _ => None,
        }
    }

    /// BIP44-style account number within its wallet.
    pub fn account_index(&self) -> Option<u32> {
        match self {
            AccountSpec::Savings { account_index, .. } => Some(*account_index),
            AccountSpec::Hardware { descriptors: d, .. } => descriptors::account_index(&d.external),
            _ => None,
        }
    }
}

/// Is this ecash account in use? Ecash can be switched off as a whole
/// (`prefs.privacy.ecashOff`) or one mint paused (`prefs.privacy.pausedMints`,
/// account ids). Both travel between linked devices with the other
/// preferences. They sit under `privacy` because versions before 0.1.68 keep
/// that object whole when they save their own settings, where a new
/// top-level key would be dropped.
pub fn ecash_in_use(prefs: &serde_json::Value, id: &AccountId) -> bool {
    let p = prefs.get("privacy");
    if p.and_then(|p| p.get("ecashOff")).and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    !p.and_then(|p| p.get("pausedMints"))
        .and_then(|v| v.as_array())
        .is_some_and(|l| l.iter().any(|v| v.as_str() == Some(id.0.as_str())))
}

/// One ecash wallet: the ecash accounts (one per mint) it's made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcashGroup {
    /// The wallet's id: the id of one of its accounts (the one it began as),
    /// so its home card, activity and settings keep pointing at it.
    pub id: AccountId,
    /// Its accounts in order: the main mint, then the fallbacks.
    pub mints: Vec<AccountId>,
}

/// How the ecash accounts are grouped into wallets
/// (`prefs.privacy.wallets`: `[{ id, mints: [account ids] }]`, synced like
/// the other ecash switches). An account no entry mentions is a wallet of
/// its own, which is what every ecash account was before 0.1.71. Whatever
/// the preferences say, the answer is always sound: every ecash account in
/// exactly one wallet, and a wallet's id one of its own accounts.
pub fn ecash_groups(prefs: &serde_json::Value, accounts: &[AccountSpec]) -> Vec<EcashGroup> {
    let all: Vec<&AccountId> = accounts
        .iter()
        .filter(|a| matches!(a, AccountSpec::Ecash { .. }))
        .map(|a| a.id())
        .collect();
    let mut taken: Vec<AccountId> = Vec::new();
    let mut groups: Vec<EcashGroup> = Vec::new();
    let listed = prefs
        .get("privacy")
        .and_then(|p| p.get("wallets"))
        .and_then(|w| w.as_array())
        .cloned()
        .unwrap_or_default();
    for entry in &listed {
        let mut mints: Vec<AccountId> = Vec::new();
        for m in entry.get("mints").and_then(|m| m.as_array()).into_iter().flatten() {
            let Some(m) = m.as_str() else { continue };
            let Some(id) = all.iter().find(|a| a.0 == m) else { continue };
            if !taken.contains(id) && !mints.contains(id) {
                mints.push((*id).clone());
            }
        }
        let Some(first) = mints.first().cloned() else { continue };
        let id = entry
            .get("id")
            .and_then(|i| i.as_str())
            .and_then(|i| mints.iter().find(|m| m.0 == i).cloned())
            .unwrap_or(first);
        taken.extend(mints.iter().cloned());
        groups.push(EcashGroup { id, mints });
    }
    for id in &all {
        if !taken.contains(id) {
            groups.push(EcashGroup {
                id: (*id).clone(),
                mints: vec![(*id).clone()],
            });
        }
    }
    // In the order the wallets' own accounts were added.
    groups.sort_by_key(|g| all.iter().position(|a| **a == g.id));
    groups
}

/// Save a grouping. Only wallets of more than one mint are written: one mint
/// alone is a wallet of its own without being listed.
pub fn set_ecash_groups(prefs: &mut serde_json::Value, groups: &[EcashGroup]) {
    if !prefs.is_object() {
        *prefs = serde_json::json!({});
    }
    let privacy = prefs
        .as_object_mut()
        .expect("just made an object")
        .entry("privacy")
        .or_insert_with(|| serde_json::json!({ "hub": null }));
    if !privacy.is_object() {
        *privacy = serde_json::json!({ "hub": null });
    }
    let wallets: Vec<serde_json::Value> = groups
        .iter()
        .filter(|g| g.mints.len() > 1)
        .map(|g| serde_json::json!({ "id": g.id.0, "mints": g.mints.iter().map(|m| m.0.clone()).collect::<Vec<_>>() }))
        .collect();
    let privacy = privacy.as_object_mut().expect("just made an object");
    if wallets.is_empty() {
        privacy.remove("wallets");
    } else {
        privacy.insert("wallets".into(), serde_json::Value::Array(wallets));
    }
}

/// A mint's address in one spelling, to tell whether two are the same mint.
pub fn mint_key(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
            let path = if path.is_empty() { String::new() } else { format!("/{path}") };
            format!("{}://{}{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase(), path)
        }
        None => url.to_ascii_lowercase(),
    }
}

/// Trimmed account name, 1 to 32 characters.
pub fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if !(1..=32).contains(&name.chars().count()) {
        return Err(Error::Invalid("Use a name of 1 to 32 characters".into()));
    }
    Ok(name.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub version: u32,
    pub network: Network,
    /// Your own Esplora (Umbrel, Start9, mempool) for privacy.
    pub esplora_url: Option<String>,
    /// Your own Electrum server (`ssl://host:50002`, `tcp://host:50001`).
    /// Wins over `esplora_url`. With neither, mainnet uses the public
    /// Electrum servers (see `rail_onchain::ChainServer::choose`).
    #[serde(default)]
    pub electrum_url: Option<String>,
    /// Breez SDK key; falls back to the one baked in at build time.
    pub breez_api_key: Option<String>,
    pub accounts: Vec<AccountSpec>,
    pub layout: Layout,
    /// Next free BIP48 account index for new multisig vaults.
    pub next_multisig_account: u32,
    /// Monotonic counter for account ids.
    pub next_id: u32,
    /// How the wallet's seed is backed up (passkey, written-down phrase).
    #[serde(default = "BackupFlags::legacy")]
    pub backup: BackupFlags,
    /// Nostr relays that hold the encrypted backup.
    #[serde(default = "sessions_backup::default_relays")]
    pub backup_relays: Vec<String>,
    /// The UI's own preferences (theme, currencies, units…), opaque here.
    /// Kept in the config so they're in the backup.
    #[serde(default)]
    pub prefs: serde_json::Value,
    /// Nostr Wallet Connect: apps allowed to use Spending (see `nwc`).
    #[serde(default)]
    pub nwc: Vec<crate::nwc::NwcEntry>,
    /// The wallet's Nostr identity for group vaults (see `nostr_id`).
    #[serde(default)]
    pub nostr: crate::nostr_id::NostrSettings,
    /// Nodes saved under a name, to pick from (Settings › Connection).
    /// Shared by linked devices, but not through the backup's `config`
    /// (see `backup::NODES`). Which one is in use is `electrum_url`, and
    /// that is each device's own choice.
    #[serde(default)]
    pub nodes: Vec<SavedNode>,
    /// Local: what the backup says about the node (its `electrumUrl`),
    /// which is where a restored wallet starts and what linked devices on
    /// older versions follow. `None`: the same as `electrum_url` (nothing
    /// has differed yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_node: Option<SharedNode>,
    /// Point of sale (see `pos`). Shared by linked devices through the
    /// backup's `layouts`, not its `config` (see `backup::POS`).
    #[serde(default)]
    pub pos: crate::pos::PosSettings,
    /// Bitcoin Well's bill payees and sell address (see `bitcoinwell`).
    /// Shared by linked devices through the backup's `layouts`, not its
    /// `config` (see `backup::WELL`).
    #[serde(default)]
    pub well: sessions_spend::bitcoinwell::Shared,
    /// Silent payments receiving (see `silent`). Off unless switched on.
    /// Shared by linked devices through the backup's `layouts`, not its
    /// `config` (see `backup::SILENT`).
    #[serde(default)]
    pub silent: crate::silent::SilentSettings,
    /// The Liquid account and the "Liquid swaps" switches (see `liquid`).
    /// Shared by linked devices through the backup's `layouts`, not its
    /// `config` (see `backup::LIQUID`).
    #[serde(default)]
    pub liquid: crate::liquid::LiquidSettings,
}

/// A node saved under a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedNode {
    /// Its address in full (`tcp://umbrel.local:50001`). Named `id` so
    /// linked devices merge the list entry by entry.
    #[serde(rename = "id")]
    pub url: String,
    pub name: String,
}

/// See [`Config::shared_node`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedNode {
    pub url: Option<String>,
}

/// A name for a node nobody has named: its host (`umbrel.local`).
pub fn node_host(url: &str) -> String {
    match rail_onchain::electrum::ServerUrl::parse(url) {
        Ok(s) => s.host,
        Err(_) => url.to_string(),
    }
}

/// Where the wallet's seed came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeedOrigin {
    /// A random recovery phrase (new or restored).
    Phrase,
    /// Derived from a passkey's PRF output.
    Passkey,
}

/// How the seed is backed up. The wallet *state* is backed up to relays in
/// every case; these say who can bring the seed back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFlags {
    /// A passkey restores the seed: a passkey wallet, or a phrase sealed in
    /// an envelope only the passkey opens.
    pub passkey: bool,
    /// The user has the phrase written down (confirmed), or restored from it.
    pub phrase: bool,
    pub seed_origin: SeedOrigin,
    /// The passkey's credential id (base64url), when one was made here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    /// The address the passkey was made for (`passkey::PASSKEY_RP_ID` at the
    /// time). Absent: made before 0.1.110, for `btcsessions.github.io`,
    /// which the app no longer signs in to; such a passkey needs renewing
    /// (see `BackupFlags::passkey_stale`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passkey_rp: Option<String>,
    /// Unix seconds of the last "Test my backup" that passed on this device.
    /// Local: left out of the online backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tested_at: Option<u64>,
}

impl BackupFlags {
    /// Wallets made before passkeys: the phrase was shown at setup.
    pub fn legacy() -> Self {
        BackupFlags {
            passkey: false,
            phrase: true,
            seed_origin: SeedOrigin::Phrase,
            credential_id: None,
            passkey_rp: None,
            last_tested_at: None,
        }
    }

    /// A passkey backs this wallet up, but it was made for an address the
    /// app no longer signs in to: it can't restore or be tested until a new
    /// one is made (`passkey::renew_passkey_backup`).
    pub fn passkey_stale(&self) -> bool {
        self.passkey && self.passkey_rp.as_deref() != Some(crate::passkey::PASSKEY_RP_ID)
    }

    /// A new phrase wallet: backed up once the user confirms the phrase.
    pub fn new_phrase() -> Self {
        BackupFlags {
            phrase: false,
            ..BackupFlags::legacy()
        }
    }
}

impl Config {
    /// Where on-chain accounts get chain data (see `ChainServer::choose`).
    pub fn chain_server(&self) -> Result<rail_onchain::ChainServer> {
        rail_onchain::ChainServer::choose(
            self.network,
            self.electrum_url.as_deref(),
            self.esplora_url.as_deref(),
        )
    }

    pub fn new(network: Network) -> Self {
        Config {
            version: 1,
            network,
            esplora_url: None,
            electrum_url: None,
            breez_api_key: None,
            // Spending only. On-chain is for hardware wallets and vaults; a hot
            // on-chain wallet is something the user turns on themselves.
            accounts: vec![AccountSpec::Spending {
                id: "spending".into(),
                name: "Spending".into(),
            }],
            layout: Layout::default(),
            next_multisig_account: 0,
            next_id: 1,
            backup: BackupFlags::new_phrase(),
            backup_relays: sessions_backup::default_relays(),
            prefs: serde_json::Value::Null,
            nwc: Vec::new(),
            nostr: Default::default(),
            nodes: Vec::new(),
            shared_node: None,
            pos: Default::default(),
            well: Default::default(),
            silent: Default::default(),
            liquid: Default::default(),
        }
    }

    /// A new account id. The random tail keeps ids unique when two linked
    /// devices add accounts at the same time.
    pub fn fresh_id(&mut self, prefix: &str) -> AccountId {
        let tail: u16 = rand::random();
        let id = AccountId(format!("{prefix}-{}-{tail:04x}", self.next_id));
        self.next_id += 1;
        id
    }

    /// Refuse an account that's already in the wallet.
    pub fn check_new(&self, spec: &AccountSpec) -> Result<()> {
        let dup = || Err(Error::Invalid("That account is already added".into()));
        if self.accounts.iter().any(|a| a.id() == spec.id()) {
            return dup();
        }
        let watched = |a: &AccountSpec| match a {
            AccountSpec::Hardware { descriptors, .. }
            | AccountSpec::WatchOnly { descriptors, .. } => Some(descriptors.clone()),
            _ => None,
        };
        match spec {
            AccountSpec::Savings { account_index, .. } => {
                if *account_index >= 0x8000_0000 {
                    return Err(Error::Invalid("That account number is too large".into()));
                }
                if self.accounts.iter().any(|a| {
                    matches!(a, AccountSpec::Savings { account_index: i, .. } if i == account_index)
                }) {
                    return dup();
                }
            }
            AccountSpec::Multisig {
                descriptors: new, ..
            } => {
                let read = |d: &DescriptorPair| {
                    rail_onchain::multisig::MultisigConfig::from_descriptor(
                        &d.external,
                        self.network,
                    )
                    .ok()
                };
                let new_cfg = read(new);
                if self.accounts.iter().any(|a| match a {
                    AccountSpec::Multisig { descriptors: d, .. } => {
                        descriptors::same_account(d, new)
                            || matches!((read(d), &new_cfg), (Some(x), Some(y)) if x.same_wallet(y))
                    }
                    _ => false,
                }) {
                    return Err(Error::Invalid("That vault is already in the wallet".into()));
                }
            }
            AccountSpec::Hardware { .. } | AccountSpec::WatchOnly { .. } => {
                let new = watched(spec).expect("watched kind");
                if self
                    .accounts
                    .iter()
                    .filter_map(watched)
                    .any(|d| descriptors::same_account(&d, &new))
                {
                    return dup();
                }
            }
            // Every ecash account derives its ecash from the same phrase, so
            // two on one mint would hand out the same ecash twice.
            AccountSpec::Ecash { mint_url, .. }
                if self.accounts.iter().any(|a| {
                    matches!(a, AccountSpec::Ecash { mint_url: m, .. } if mint_key(m) == mint_key(mint_url))
                }) =>
            {
                return Err(Error::Invalid("That mint is already in your wallet".into()));
            }
            _ => {}
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Option<Config>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Config>(&bytes)
                .map(|c| Some(c.migrated()))
                .map_err(|e| Error::Storage(format!("config.json: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Storage(e.to_string())),
        }
    }

    /// Bring older configs up to date. Saved on the next write.
    fn migrated(mut self) -> Self {
        for a in &mut self.accounts {
            // The hot on-chain account was called "Savings" before 0.1.7.
            if let AccountSpec::Savings { name, .. } = a {
                if name == "Savings" {
                    *name = "On-Chain".into();
                }
            }
        }
        self.tidy_nodes();
        // The old "swap through" Liquid tile hands over to the switch.
        crate::liquid::migrate(&mut self);
        self
    }

    /// The node the backup should name (see [`Config::shared_node`]).
    pub fn node_for_backup(&self) -> Option<String> {
        match &self.shared_node {
            Some(shared) => shared.url.clone(),
            None => self.electrum_url.clone(),
        }
    }

    /// Keep the saved nodes in order: one entry per address, every one
    /// named, and the node in use always among them (so a node set before
    /// 0.1.78 shows up in the list, under its host's name).
    pub fn tidy_nodes(&mut self) {
        let mut seen = std::collections::BTreeSet::new();
        self.nodes.retain(|n| !n.url.trim().is_empty() && seen.insert(n.url.clone()));
        for n in &mut self.nodes {
            if n.name.trim().is_empty() {
                n.name = node_host(&n.url);
            }
        }
        if let Some(url) = &self.electrum_url {
            if !seen.contains(url) {
                self.nodes.push(SavedNode {
                    name: node_host(url),
                    url: url.clone(),
                });
            }
        }
    }

    /// Save `url` under `name` (replacing the name it had).
    pub fn save_node(&mut self, url: &str, name: &str) {
        match self.nodes.iter_mut().find(|n| n.url == url) {
            Some(n) => n.name = name.to_string(),
            None => self.nodes.push(SavedNode {
                url: url.to_string(),
                name: name.to_string(),
            }),
        }
    }

    /// Use `url` on this device (`None`: the public servers). It also
    /// becomes what the backup names. Returns whether the server changed.
    pub fn use_node(&mut self, url: Option<String>) -> bool {
        let changed = self.electrum_url != url;
        self.shared_node = Some(SharedNode { url: url.clone() });
        self.electrum_url = url;
        self.tidy_nodes();
        changed
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(
            path,
            &serde_json::to_vec_pretty(self).map_err(|e| Error::Storage(e.to_string()))?,
        )
    }
}

/// Write to a temp file and rename, so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::Storage(e.to_string()))?;
    }
    let tmp: PathBuf = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| Error::Storage(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| Error::Storage(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

    fn pair(origin: &str) -> DescriptorPair {
        descriptors::import(&format!("[{origin}]{XPUB}"), Network::Bitcoin).unwrap()
    }

    fn hardware(id: &str, fingerprint: &str, origin: &str) -> AccountSpec {
        AccountSpec::Hardware {
            id: id.into(),
            name: "Trezor".into(),
            device: "Trezor".into(),
            fingerprint: fingerprint.into(),
            descriptors: pair(origin),
        }
    }

    fn savings(id: &str, account_index: u32) -> AccountSpec {
        AccountSpec::Savings {
            id: id.into(),
            name: "On-Chain".into(),
            account_index,
            payjoin_receive: false,
        }
    }

    /// A wallet from before 0.1.78 with a node set: the node is still the
    /// one in use, it's in the saved list under its host's name, and the
    /// backup names it as before. Nothing for the user to do.
    #[test]
    fn a_node_set_before_saved_nodes_carries_over() {
        let mut old = serde_json::to_value(Config::new(Network::Bitcoin)).unwrap();
        let o = old.as_object_mut().unwrap();
        o.remove("nodes");
        o.remove("sharedNode");
        o.insert("electrumUrl".into(), "tcp://umbrelhome.local:50001".into());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let mut c = Config::load(&path).unwrap().unwrap();
        assert_eq!(c.electrum_url.as_deref(), Some("tcp://umbrelhome.local:50001"));
        assert_eq!(
            c.nodes,
            vec![SavedNode { url: "tcp://umbrelhome.local:50001".into(), name: "umbrelhome.local".into() }]
        );
        assert_eq!(c.node_for_backup().as_deref(), Some("tcp://umbrelhome.local:50001"));
        // Loading again doesn't add it twice, and a rename sticks.
        c.save_node("tcp://umbrelhome.local:50001", "Home Umbrel");
        c.save(&path).unwrap();
        let mut c = Config::load(&path).unwrap().unwrap();
        assert_eq!(c.nodes.len(), 1);
        assert_eq!(c.nodes[0].name, "Home Umbrel");
        // Picking the public servers here changes what the backup names,
        // and keeps the saved node for later.
        assert!(c.use_node(None));
        assert_eq!((c.electrum_url.clone(), c.node_for_backup(), c.nodes.len()), (None, None, 1));
        assert!(!c.use_node(None));
        // No node set: nothing invented.
        let fresh = Config::new(Network::Bitcoin);
        assert!(fresh.nodes.is_empty() && fresh.node_for_backup().is_none());
    }

    #[test]
    fn group_and_index_per_kind() {
        let s = savings("savings", 4);
        assert_eq!(
            (s.group(), s.account_index()),
            (Some("hot".into()), Some(4))
        );

        let h = hardware("hw-1", "73C5DA0A", "73c5da0a/84h/0h/3h");
        assert_eq!(
            (h.group(), h.account_index()),
            (Some("hw:73c5da0a".into()), Some(3))
        );
        // Fingerprint missing from the spec: read it from the descriptor.
        let h = hardware("hw-2", "", "73c5da0a/84'/0'/0'");
        assert_eq!(
            (h.group(), h.account_index()),
            (Some("hw:73c5da0a".into()), Some(0))
        );

        let w = AccountSpec::WatchOnly {
            id: "watch-1".into(),
            name: "Watch".into(),
            descriptors: pair("73c5da0a/84h/0h/0h"),
        };
        let m = AccountSpec::Multisig {
            id: "vault-1".into(),
            name: "Vault".into(),
            threshold: 2,
            total: 3,
            descriptors: pair("73c5da0a/84h/0h/0h"),
            local_account: Some(0),
            keys: vec![],
            coordination: Coordination::Solo,
        };
        let sp = AccountSpec::Spending {
            id: "spending".into(),
            name: "Spending".into(),
        };
        let e = AccountSpec::Ecash {
            id: "ecash-1".into(),
            name: "Ecash".into(),
            mint_url: "https://mint.example".into(),
        };
        for a in [w, m, sp, e] {
            assert_eq!((a.group(), a.account_index()), (None, None));
        }
    }

    #[test]
    fn duplicates_are_refused() {
        let mut c = Config::new(Network::Bitcoin);
        c.accounts.push(savings("savings", 0));
        c.accounts
            .push(hardware("hw-1", "73c5da0a", "73c5da0a/84h/0h/3h"));

        let msg = |r: Result<()>| r.unwrap_err().to_string();
        assert!(msg(c.check_new(&savings("savings-9", 0))).contains("already added"));
        assert!(c.check_new(&savings("savings-9", 1)).is_ok());
        assert!(c.check_new(&savings("savings-9", 0x8000_0000)).is_err());
        // Same account written with ' instead of h.
        assert!(
            msg(c.check_new(&hardware("hw-2", "73c5da0a", "73c5da0a/84'/0'/3'")))
                .contains("That account is already added")
        );
        // Another account of the same device is fine.
        assert!(c
            .check_new(&hardware("hw-2", "73c5da0a", "73c5da0a/84h/0h/4h"))
            .is_ok());
        // ...but not as watch-only either.
        let w = AccountSpec::WatchOnly {
            id: "watch-1".into(),
            name: "Watch".into(),
            descriptors: pair("73c5da0a/84h/0h/3h"),
        };
        assert!(c.check_new(&w).is_err());
    }

    #[test]
    fn older_configs_get_backup_defaults() {
        let mut v = serde_json::to_value(Config::new(Network::Bitcoin)).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("backup");
        o.remove("backupRelays");
        o.remove("prefs");
        let c: Config = serde_json::from_value(v).unwrap();
        assert_eq!(c.backup, BackupFlags::legacy());
        assert!(c.backup_relays.len() >= 4);
        assert!(c.prefs.is_null());
        let json = serde_json::to_value(&c.backup).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "passkey": false, "phrase": true, "seedOrigin": "phrase" })
        );
    }

    #[test]
    fn names() {
        assert_eq!(check_name("  Rainy day ").unwrap(), "Rainy day");
        assert!(check_name("   ").is_err());
        assert!(check_name(&"x".repeat(33)).is_err());
        // Characters, not bytes.
        assert!(check_name(&"₿".repeat(32)).is_ok());
    }
}
