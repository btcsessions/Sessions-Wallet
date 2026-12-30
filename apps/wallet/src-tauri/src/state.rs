use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use serde::{Deserialize, Serialize};

use rail_ecash::{EcashAccount, EcashConfig, EcashWallet};
use rail_liquid::{BoltzConfig, BoltzSwaps};
use rail_onchain::{descriptors, OnchainAccount, OnchainConfig};
use rail_spark::{SparkAccount, SparkChain, SparkConfig, SparkForwarder};
use sessions_core::keystore::{child, KdfParams, Seed, Vault};
use sessions_core::{AccountId, Custody, Error, Network, Result, Wallet};
use tokio::sync::Mutex;

use crate::backup::Backup;
use crate::config::{check_name, write_atomic, AccountSpec, BackupFlags, Config};
use crate::monitor::{Activity, Monitor, Watcher};

/// Called with an account's id when it reports a change (e.g. a payment
/// arrived, history finished loading).
pub type Notify = Arc<dyn Fn(&AccountId) + Send + Sync>;

/// Mainnet. Change only for development builds.
pub const NETWORK: Network = Network::Bitcoin;

/// Breez issues free API keys; set BREEZ_API_KEY when building releases.
const BUILT_IN_BREEZ_KEY: Option<&str> = option_env!("BREEZ_API_KEY");

pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn vault(&self) -> PathBuf {
        self.root.join("vault.json")
    }
    /// Wrong-passcode count and lockout, kept across restarts.
    pub fn lockout(&self) -> PathBuf {
        self.root.join("lockout.json")
    }
    pub fn config(&self) -> PathBuf {
        self.root.join("config.json")
    }
    fn onchain(&self, id: &AccountId) -> PathBuf {
        self.root.join("onchain").join(format!("{id}.db"))
    }
    /// Everything an on-chain account keeps on disk.
    pub fn onchain_files(&self, id: &AccountId) -> Vec<PathBuf> {
        let db = self.onchain(id);
        vec![
            db.with_extension("scanned"),
            db.with_extension("labels.json"),
            db,
        ]
    }
    /// The block that holds private accounts, if any (see `hidden`). Every
    /// wallet has one.
    pub fn hidden(&self) -> PathBuf {
        self.root.join("block.bin")
    }
    /// What the private accounts have learned from the chain, sealed (every
    /// wallet has the file, the same size; see `hidden::cache`).
    pub fn private_cache(&self) -> PathBuf {
        self.root.join("cache.bin")
    }
    /// An on-chain account's labels and frozen coins (BIP329 JSON), as
    /// `rail_onchain` keeps them next to its database.
    pub fn labels(&self, id: &AccountId) -> PathBuf {
        self.onchain(id).with_extension("labels.json")
    }
    /// Labels typed on the Receive screen that are waiting for their
    /// payment (see `paylabels`). This device's own.
    pub fn pending_labels(&self) -> PathBuf {
        self.root.join("pending-labels.json")
    }
    fn spark(&self, id: &AccountId) -> PathBuf {
        self.root.join("spark").join(&id.0)
    }
    fn ecash(&self, id: &AccountId) -> PathBuf {
        self.root.join("ecash").join(format!("{id}.redb"))
    }
    fn swaps(&self) -> PathBuf {
        self.root.join("swaps")
    }
    /// What the Liquid account has learned from the chain.
    pub(crate) fn liquid(&self) -> PathBuf {
        self.root.join("liquid")
    }
    /// Journal of Lightning → on-chain forwards through a Spending account.
    fn forwards(&self, id: &AccountId) -> PathBuf {
        self.root.join("forwards").join(format!("{id}.json"))
    }
}

pub struct Unlocked {
    pub seed: Seed,
    pub wallet: Arc<Wallet>,
    pub config: Config,
    pub onchain: HashMap<AccountId, Arc<OnchainAccount>>,
    pub spark: HashMap<AccountId, Arc<SparkAccount>>,
    pub ecash: HashMap<AccountId, Arc<EcashAccount>>,
    /// Ecash accounts that are switched off (ecash as a whole, or this mint
    /// paused; see `config::ecash_in_use`). Open, so their last balance can
    /// be read from the device, but not in the wallet: nothing shows them,
    /// routes through them or contacts their mint.
    pub ecash_off: HashMap<AccountId, Arc<EcashAccount>>,
    /// What the running wallet shows for ecash: one wallet per group of
    /// ecash accounts in use (`config::ecash_groups`), by the wallet's id.
    /// `ecash` holds the accounts themselves, one per mint.
    pub ecash_wallets: HashMap<AccountId, Arc<EcashWallet>>,
    /// The Liquid account, when it has been added (see `liquid`).
    pub liquid: Option<Arc<rail_liquid::LiquidAccount>>,
    /// The Spending account that forwards Lightning payments to on-chain
    /// accounts, once one is open.
    pub forwarder: Option<AccountId>,
    /// Accounts that failed to open (e.g. offline at startup), with the reason.
    pub unavailable: Vec<(AccountId, String)>,
    /// Push updates for on-chain accounts (the running app only).
    pub monitor: Option<Monitor>,
    /// Nostr Wallet Connect, while any app is connected.
    pub nwc: Option<crate::nwc::Handle>,
    /// Private accounts, while a PIN is entered (see `hidden`).
    pub hidden: Option<crate::hidden::Session>,
}

impl Unlocked {
    /// Tell the monitor which on-chain accounts exist (after adding or
    /// removing one).
    pub fn refresh_monitor(&self) {
        if let Some(m) = &self.monitor {
            m.set_accounts(self.onchain.values().cloned().collect());
        }
    }
}

/// A platform key store that wraps and unwraps small secrets with a key
/// that never leaves the device (Android Keystore).
#[async_trait::async_trait]
pub trait DeviceKey: Send + Sync {
    async fn wrap(&self, secret: &[u8]) -> Result<Vec<u8>>;
    async fn unwrap(&self, wrapped: &[u8]) -> Result<Vec<u8>>;
}

/// Wrong passcodes so far and when the next try is allowed (Unix seconds).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Lockout {
    failures: u32,
    until: u64,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn device_key_gone() -> Error {
    Error::Invalid(
        "This phone's security key for the wallet is gone (the phone was reset or its lock screen changed). \
         Restore the wallet with your recovery phrase or passkey"
            .into(),
    )
}

pub struct AppState {
    pub paths: Paths,
    /// Called when an account reports a change (e.g. a payment arrived).
    /// Set in the running app; tests leave it out and stay offline (no
    /// background monitor).
    pub(crate) notify: Option<Notify>,
    pub inner: Mutex<Option<Unlocked>>,
    /// Held while a passcode is checked (one guess at a time).
    failures: Mutex<()>,
    device_key: std::sync::OnceLock<Arc<dyn DeviceKey>>,
    /// The encrypted state backup on relays.
    pub backup: Arc<Backup>,
    /// Payment alerts (new payments → UI event + notification).
    pub alerts: Arc<crate::alerts::Alerts>,
    /// The app's screen is locked while the wallet keeps running (so it can
    /// keep watching for payments): unlocking only checks the passcode.
    pub screen_locked: std::sync::atomic::AtomicBool,
    /// Saves a Nostr Wallet Connect connection's budget use (set by the app).
    pub nwc_saver: std::sync::OnceLock<Arc<dyn sessions_nwc::ConnectionStore>>,
    /// The Spend screen: Bitrefill sign-in and requests (see `spend`).
    pub spend: crate::spend::Spend,
    /// BTC Map on the Spend screen: the list of places and requests (see `btcmap`).
    pub btcmap: crate::btcmap::BtcMap,
    /// Freedomia on the Spend screen: cards, balances and requests (see `freedomia`).
    pub freedomia: crate::freedomia::Freedomia,
}

impl AppState {
    /// The unlocked wallet's network.
    /// The wallet's network. Doesn't wait more than a moment for the wallet:
    /// a hardware wallet screen shouldn't hang behind a slow sync or open.
    pub async fn network(&self) -> Result<Network> {
        let g = match tokio::time::timeout(std::time::Duration::from_secs(3), self.inner.lock()).await {
            Ok(g) => g,
            Err(_) => {
                tracing::warn!("network: wallet busy for 3s, using the default network");
                return Err(Error::Locked);
            }
        };
        Ok(g.as_ref().ok_or(Error::Locked)?.config.network)
    }

    pub fn new(root: PathBuf, notify: Option<Notify>) -> Self {
        AppState {
            backup: Arc::new(Backup::new(&root, notify.is_some())),
            paths: Paths { root },
            notify,
            inner: Mutex::new(None),
            failures: Mutex::new(()),
            device_key: std::sync::OnceLock::new(),
            alerts: Arc::default(),
            screen_locked: std::sync::atomic::AtomicBool::new(false),
            nwc_saver: std::sync::OnceLock::new(),
            spend: Default::default(),
            btcmap: Default::default(),
            freedomia: Default::default(),
        }
    }

    /// Refuse while the screen is locked (the wallet runs, the user hasn't
    /// entered the passcode).
    pub fn check_screen(&self) -> Result<()> {
        if self.screen_locked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Locked);
        }
        Ok(())
    }

    /// Where the NWC service reports budget use (a no-op in tests).
    pub fn nwc_store(&self) -> Arc<dyn sessions_nwc::ConnectionStore> {
        self.nwc_saver
            .get()
            .cloned()
            .unwrap_or_else(|| Arc::new(|_: &sessions_nwc::Connection| {}))
    }

    pub fn has_vault(&self) -> bool {
        self.paths.vault().exists()
    }

    /// The platform key store that binds the vault to this device (Android
    /// Keystore). Set once at startup; absent on desktop for now.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn set_device_key(&self, key: Arc<dyn DeviceKey>) {
        let _ = self.device_key.set(key);
    }

    /// A new device secret for sealing, wrapped by the key store (`None`
    /// where there's no key store).
    async fn new_device_secret(&self) -> Result<Option<sessions_core::keystore::DeviceSecret>> {
        let Some(k) = self.device_key.get().cloned() else { return Ok(None) };
        let secret = sessions_core::keystore::new_device_secret();
        let wrapped = k.wrap(&secret[..]).await?;
        Ok(Some(sessions_core::keystore::DeviceSecret { secret, wrapped }))
    }

    /// The device secret a version 2 vault needs.
    async fn device_secret_for(&self, vault: &Vault) -> Result<Option<zeroize::Zeroizing<[u8; 32]>>> {
        let Some(wrapped) = &vault.device else { return Ok(None) };
        let k = self.device_key.get().cloned().ok_or_else(device_key_gone)?;
        let raw = zeroize::Zeroizing::new(k.unwrap(wrapped).await.map_err(|_| device_key_gone())?);
        let secret: [u8; 32] = raw.as_slice().try_into().map_err(|_| device_key_gone())?;
        Ok(Some(zeroize::Zeroizing::new(secret)))
    }

    fn read_lockout(&self) -> Lockout {
        std::fs::read(self.paths.lockout())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write_lockout(&self, l: &Lockout) {
        if let Ok(b) = serde_json::to_vec(l) {
            let _ = write_atomic(&self.paths.lockout(), &b);
        }
    }

    fn read_vault(&self) -> Result<Vault> {
        let bytes = std::fs::read(self.paths.vault()).map_err(|e| Error::Storage(e.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Storage(e.to_string()))
    }

    /// Open the vault, slowing down repeated wrong guesses.
    pub async fn open_vault(&self, passcode: &str) -> Result<Seed> {
        // One guess at a time, and the count survives closing the app.
        let _one = self.failures.lock().await;
        let mut lock = self.read_lockout();
        let now = unix_now();
        if lock.until > now {
            return Err(Error::TooManyAttempts { wait_secs: lock.until - now + 1 });
        }
        let vault = self.read_vault()?;
        let device = self.device_secret_for(&vault).await?;
        // Argon2 is CPU-heavy; keep it off the async workers.
        let pass = zeroize::Zeroizing::new(passcode.to_string());
        let v = vault.clone();
        let res = tokio::task::spawn_blocking(move || v.open_with(&pass, device.as_deref()))
            .await
            .map_err(|e| Error::Crypto(e.to_string()))?;
        match res {
            Ok(seed) => {
                if lock.failures > 0 {
                    self.write_lockout(&Lockout::default());
                }
                // Older vaults: bind to this device's key store now.
                if vault.device.is_none() {
                    if let Err(e) = self.reseal(&seed, passcode).await {
                        tracing::warn!("vault: couldn't bind to the device key store: {e}");
                    }
                }
                Ok(seed)
            }
            Err(e) => {
                lock.failures += 1;
                if lock.failures >= 3 {
                    // 2 s, 4 s, 8 s … capped at 15 minutes.
                    lock.until = unix_now() + (1u64 << (lock.failures - 2).min(10)).min(900);
                }
                self.write_lockout(&lock);
                Err(e)
            }
        }
    }

    /// Seal the vault again (same passcode), bound to the device key store.
    async fn reseal(&self, seed: &Seed, passcode: &str) -> Result<()> {
        let Some(device) = self.new_device_secret().await? else { return Ok(()) };
        let pass = zeroize::Zeroizing::new(passcode.to_string());
        let phrase = seed.phrase();
        let vault = tokio::task::spawn_blocking(move || {
            Vault::seal_with(&Seed::from_phrase(&phrase)?, &pass, KdfParams::default(), Some(&device))
        })
        .await
        .map_err(|e| Error::Crypto(e.to_string()))??;
        write_atomic(
            &self.paths.vault(),
            &serde_json::to_vec(&vault).map_err(|e| Error::Storage(e.to_string()))?,
        )
    }

    /// A new phrase wallet (not yet confirmed written down).
    pub async fn create(&self, seed: Seed, passcode: &str) -> Result<()> {
        self.create_with(seed, passcode, BackupFlags::new_phrase(), false)
            .await
    }

    /// Seal `seed` under the passcode and open the wallet. `flags` say how
    /// it's backed up; `restored` holds state uploads until its old backup
    /// is found or ruled out (see `backup::restore_state`).
    pub async fn create_with(
        &self,
        seed: Seed,
        passcode: &str,
        flags: BackupFlags,
        restored: bool,
    ) -> Result<()> {
        if self.has_vault() {
            return Err(Error::Invalid(
                "A wallet already exists on this device".into(),
            ));
        }
        let pass = zeroize::Zeroizing::new(passcode.to_string());
        let phrase = seed.phrase();
        let device = self.new_device_secret().await?;
        let vault = tokio::task::spawn_blocking(move || {
            Vault::seal_with(&Seed::from_phrase(&phrase)?, &pass, KdfParams::default(), device.as_ref())
        })
        .await
        .map_err(|e| Error::Crypto(e.to_string()))??;
        let mut config =
            Config::load(&self.paths.config())?.unwrap_or_else(|| Config::new(NETWORK));
        config.backup = flags;
        config.save(&self.paths.config())?;
        self.backup.reset(restored);
        let _ = std::fs::remove_file(self.paths.lockout());
        write_atomic(
            &self.paths.vault(),
            &serde_json::to_vec(&vault).map_err(|e| Error::Storage(e.to_string()))?,
        )?;
        self.unlock_with(seed).await
    }

    pub async fn unlock_with(&self, seed: Seed) -> Result<()> {
        let config = Config::load(&self.paths.config())?.unwrap_or_else(|| Config::new(NETWORK));
        // Direct or through Tor: decided here, from the wallet's setting,
        // before any account opens a connection. If Tor is wanted and can't
        // start, connections that follow the route fail; they don't go direct.
        let tor_on = config
            .prefs
            .pointer("/privacy/tor")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match tokio::task::spawn_blocking(move || sessions_tor::apply(tor_on)).await {
            Ok(sessions_tor::route::Route::Blocked(why)) => tracing::warn!("Tor is on but didn't start: {why}"),
            Ok(_) => {}
            Err(e) => tracing::warn!("Tor: {e}"),
        }
        self.alerts.reset();
        self.alerts
            .apply(crate::alerts::Settings::from_prefs(&config.prefs), false);
        let wallet = Arc::new(Wallet::new());
        let mut onchain = HashMap::new();
        let mut spark = HashMap::new();
        let mut ecash = HashMap::new();
        let mut ecash_off = HashMap::new();
        let mut forwarder = None;
        let mut unavailable = Vec::new();

        let master = seed.master_xpriv(config.network)?;
        let backup_keys = sessions_backup::keys::StateKeys::from_master(&master)?;
        for spec in &config.accounts {
            match self.open_account(spec, &seed, &master, &config).await {
                Ok(Opened::Onchain(a)) => {
                    onchain.insert(spec.id().clone(), a.clone());
                    wallet.add_account(a).await;
                }
                Ok(Opened::Ecash(a)) => {
                    if crate::config::ecash_in_use(&config.prefs, spec.id()) {
                        self.start_ecash(&a);
                        ecash.insert(spec.id().clone(), a);
                    } else {
                        ecash_off.insert(spec.id().clone(), a);
                    }
                }
                Ok(Opened::Spark(a)) => {
                    spark.insert(spec.id().clone(), a.clone());
                    if forwarder.is_none() {
                        forwarder = self.add_forwarder(&wallet, spec.id(), &a).await;
                    }
                    wallet.add_account(a).await;
                }
                Err(e) => {
                    tracing::warn!(account = %spec.id(), "couldn't open account: {e}");
                    unavailable.push((spec.id().clone(), e.to_string()));
                }
            }
        }

        // Registered after the Spending forwarder: Boltz now only bridges
        // Liquid (its Lightning → on-chain bridge is withdrawn while paused).
        match BoltzSwaps::new(BoltzConfig {
            network: config.network,
            data_dir: self.paths.swaps(),
            mnemonic: seed.bip85_child(child::SWAPS)?.phrase().to_string(),
            liquid_esplora: None,
            bitcoin_esplora: config.esplora_url.clone(),
            api_url: None,
        }) {
            Ok(b) => wallet.add_swap_provider(Arc::new(b)).await,
            Err(e) => tracing::warn!("Liquid swaps unavailable: {e}"),
        }
        wallet.set_liquid_swaps(config.liquid.swaps.clone()).await;
        // The Liquid account, when it has been added. Opening it touches no
        // network; its first read of the chain runs on its own.
        let mut liquid = None;
        if let Some(name) = &config.liquid.account {
            match crate::liquid::open(&seed, config.network, name, self.paths.liquid()) {
                Ok(a) => {
                    self.start_liquid(&a);
                    wallet.add_account(a.clone()).await;
                    liquid = Some(a);
                }
                Err(e) => {
                    tracing::warn!("couldn't open the Liquid account: {e}");
                    unavailable.push((crate::liquid::ACCOUNT_ID.into(), e.to_string()));
                }
            }
        }

        let monitor = match (&self.notify, config.chain_server()) {
            (Some(_), Ok(server)) => {
                Some(Monitor::start(&server, onchain.values().cloned().collect()))
            }
            (Some(_), Err(e)) => {
                tracing::warn!("no push updates: {e}");
                None
            }
            (None, _) => None,
        };
        if let Some(m) = &monitor {
            for (id, a) in &spark {
                let name = config
                    .accounts
                    .iter()
                    .find(|s| s.id() == id)
                    .map(|s| s.name().to_string())
                    .unwrap_or_default();
                watch_deposits(m.watcher(), id.clone(), name, a, self.alerts.clone());
            }
        }
        let mut ecash_wallets = HashMap::new();
        for w in build_ecash_wallets(&config, &ecash) {
            let id = sessions_core::Rail::id(w.as_ref()).clone();
            wallet.add_account(w.clone()).await;
            ecash_wallets.insert(id, w);
        }
        let backup_config = config.clone();
        *self.inner.lock().await = Some(Unlocked {
            seed,
            wallet,
            config,
            onchain,
            spark,
            ecash,
            ecash_off,
            ecash_wallets,
            liquid,
            forwarder,
            unavailable,
            monitor,
            nwc: None,
            hidden: None,
        });
        crate::scrub::set_quiet(Vec::new());
        // Every wallet has the block; rewriting it at each unlock keeps its
        // timestamp from saying anything.
        if let Err(e) = crate::hidden::Block::load(&self.paths.hidden()) {
            tracing::warn!("block: {e}");
        }
        // And the cache file beside it: there on every wallet, its time
        // brought up to now.
        if let Err(e) = crate::hidden::cache(&self.paths).ensure() {
            tracing::warn!("cache: {e}");
        }
        if self.notify.is_some() {
            if let Some(u) = self.inner.lock().await.as_mut() {
                crate::nwc::sync_service(u, self.nwc_store());
            }
        }
        // `screen_locked` stays as it is: only the passcode clears it (a
        // restore applied in the background must not open the screen).
        self.backup.unlocked(backup_keys, &backup_config);
        self.alerts.apply(
            crate::alerts::Settings::from_prefs(&backup_config.prefs),
            true,
        );
        Ok(())
    }

    /// Save the config, and back it up.
    pub fn save_config(&self, config: &Config) -> Result<()> {
        config.save(&self.paths.config())?;
        self.backup.config_saved(config);
        Ok(())
    }

    /// Let on-chain accounts receive over Lightning through this Spending
    /// account. Returns the account id when registered.
    async fn add_forwarder(
        &self,
        wallet: &Wallet,
        id: &AccountId,
        account: &Arc<SparkAccount>,
    ) -> Option<AccountId> {
        match SparkForwarder::new(account.clone(), self.paths.forwards(id)) {
            Ok(f) => {
                wallet.add_swap_provider(Arc::new(f)).await;
                Some(id.clone())
            }
            Err(e) => {
                tracing::warn!(account = %id, "Lightning → on-chain forwarding unavailable: {e}");
                None
            }
        }
    }

    pub(crate) async fn open_account(
        &self,
        spec: &AccountSpec,
        seed: &Seed,
        master: &rail_onchain::Xpriv,
        cfg: &Config,
    ) -> Result<Opened> {
        self.open_account_in(spec, seed, master, cfg, false, None).await
    }

    /// Open a private account: in memory only, no file of its own.
    /// `snapshot`: what it had learned when it was last open, from the
    /// sealed cache (see `hidden::cache`), so it needn't start from nothing.
    pub(crate) async fn open_private(
        &self,
        spec: &AccountSpec,
        seed: &Seed,
        master: &rail_onchain::Xpriv,
        cfg: &Config,
        snapshot: Option<&[u8]>,
    ) -> Result<Opened> {
        self.open_account_in(spec, seed, master, cfg, true, snapshot).await
    }

    async fn open_account_in(
        &self,
        spec: &AccountSpec,
        seed: &Seed,
        master: &rail_onchain::Xpriv,
        cfg: &Config,
        memory: bool,
        snapshot: Option<&[u8]>,
    ) -> Result<Opened> {
        let (group, account_index) = (spec.group(), spec.account_index());
        let onchain = |id: &AccountId,
                       name: &str,
                       descriptors,
                       custody,
                       signer,
                       payjoin_receive: bool|
         -> Result<Opened> {
            let account = OnchainAccount::open_seeded(OnchainConfig {
                id: id.clone(),
                name: name.to_string(),
                network: cfg.network,
                db_path: if memory { PathBuf::new() } else { self.paths.onchain(id) },
                esplora_url: cfg.esplora_url.clone(),
                electrum_url: cfg.electrum_url.clone(),
                descriptors,
                custody,
                signer,
                payjoin_receive,
                payjoin_dir: (!memory).then(|| self.paths.root.join("payjoin").join(&id.0)),
                group: group.clone(),
                account_index,
            }, snapshot.filter(|_| memory))?;
            if let Some(notify) = self.notify.clone() {
                account.on_change(notify);
            }
            Ok(Opened::Onchain(Arc::new(account)))
        };
        match spec {
            AccountSpec::Savings {
                id,
                name,
                account_index,
                payjoin_receive,
            } => {
                let opened = onchain(
                    id,
                    name,
                    descriptors::hot_single_sig(master, cfg.network, *account_index)?,
                    Custody::Hot,
                    Some(*master),
                    *payjoin_receive,
                )?;
                // Silent payments, when this is the account that receives
                // them. Never for a private account (nothing of it is kept).
                if let (Opened::Onchain(account), false) = (&opened, memory) {
                    cfg.silent.apply_to(id, account).await;
                }
                Ok(opened)
            }
            AccountSpec::Multisig {
                id,
                name,
                threshold,
                total,
                descriptors,
                local_account,
                ..
            } => onchain(
                id,
                name,
                descriptors.clone(),
                Custody::Multisig {
                    threshold: *threshold,
                    total: *total,
                    local_signers: u8::from(local_account.is_some()),
                },
                local_account.map(|_| *master),
                false,
            ),
            AccountSpec::Hardware {
                id,
                name,
                device,
                fingerprint,
                descriptors,
            } => onchain(
                id,
                name,
                descriptors.clone(),
                Custody::Hardware {
                    device: device.clone(),
                    fingerprint: fingerprint.clone(),
                },
                None,
                false,
            ),
            AccountSpec::WatchOnly {
                id,
                name,
                descriptors,
            } => onchain(
                id,
                name,
                descriptors.clone(),
                Custody::WatchOnly,
                None,
                false,
            ),
            AccountSpec::Spending { id, name } => {
                let api_key = cfg
                    .breez_api_key
                    .clone()
                    .or(BUILT_IN_BREEZ_KEY.map(str::to_string))
                    .ok_or_else(|| {
                        Error::Invalid("It needs a Breez API key. Add one in Settings".into())
                    })?;
                let account = SparkAccount::connect(SparkConfig {
                    id: id.clone(),
                    name: name.clone(),
                    mnemonic: seed.bip85_child(child::SPARK)?.phrase().to_string(),
                    network: cfg.network,
                    storage_dir: self.paths.spark(id),
                    api_key,
                    chain: spark_chain(cfg),
                })
                .await?;
                if let Some(notify) = self.notify.clone() {
                    let id = id.clone();
                    account.on_change(move || notify(&id)).await;
                }
                Ok(Opened::Spark(Arc::new(account)))
            }
            AccountSpec::Ecash { id, name, mint_url } => {
                let account = EcashAccount::open(EcashConfig {
                    id: id.clone(),
                    name: name.clone(),
                    mint_url: mint_url.clone(),
                    mnemonic: seed.bip85_child(child::ECASH)?.phrase().to_string(),
                    db_path: self.paths.ecash(id),
                })
                .await?;
                // Not at work yet: see `start_ecash`.
                Ok(Opened::Ecash(Arc::new(account)))
            }
        }
    }

    /// Put an open ecash account to work: its counter range, and the mint's
    /// websocket (spent ecash and paid invoices, pushed). Only accounts that
    /// are in use get this; a switched-off one never contacts its mint.
    pub(crate) fn start_ecash(&self, a: &Arc<EcashAccount>) {
        crate::commands::prepare_ecash(self, a);
        a.start_live();
    }

    /// Ecash was switched on or off, a mint paused or resumed, or the mints
    /// regrouped: bring the running wallet in line with the preferences. An
    /// account that's switched off stays open (its balance can be read) but
    /// its websocket is closed and nothing contacts its mint.
    pub async fn apply_ecash_prefs(&self, u: &mut Unlocked) {
        let ids: Vec<AccountId> = u
            .config
            .accounts
            .iter()
            .filter(|s| matches!(s, AccountSpec::Ecash { .. }))
            .map(|s| s.id().clone())
            .collect();
        for id in ids {
            let on = crate::config::ecash_in_use(&u.config.prefs, &id);
            if on {
                if let Some(a) = u.ecash_off.remove(&id) {
                    self.start_ecash(&a);
                    u.ecash.insert(id, a);
                }
            } else if let Some(a) = u.ecash.remove(&id) {
                a.stop_live();
                u.ecash_off.insert(id, a);
            }
        }
        regroup_ecash(u).await;
    }

    /// Add an account to the config and open it in the running wallet.
    pub async fn add_account(&self, spec: AccountSpec) -> Result<AccountId> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.config.check_new(&spec)?;
        let master = u.seed.master_xpriv(u.config.network)?;
        let opened = self
            .open_account(&spec, &u.seed, &master, &u.config)
            .await?;
        let id = spec.id().clone();
        match opened {
            Opened::Onchain(a) => {
                u.onchain.insert(id.clone(), a.clone());
                u.wallet.add_account(a).await;
                u.refresh_monitor();
            }
            Opened::Ecash(a) => {
                if crate::config::ecash_in_use(&u.config.prefs, &id) {
                    self.start_ecash(&a);
                    u.ecash.insert(id.clone(), a);
                } else {
                    u.ecash_off.insert(id.clone(), a);
                }
            }
            Opened::Spark(a) => {
                u.spark.insert(id.clone(), a.clone());
                if u.forwarder.is_none() {
                    u.forwarder = self.add_forwarder(&u.wallet, &id, &a).await;
                }
                if let Some(m) = &u.monitor {
                    watch_deposits(
                        m.watcher(),
                        id.clone(),
                        spec.name().to_string(),
                        &a,
                        self.alerts.clone(),
                    );
                }
                u.wallet.add_account(a).await;
            }
        }
        let ecash = matches!(spec, AccountSpec::Ecash { .. });
        u.config.accounts.push(spec);
        if ecash {
            regroup_ecash(u).await;
        }
        self.save_config(&u.config)?;
        Ok(id)
    }

    /// "Connect to spend": turn a watch-only account into a hardware account
    /// of the device that holds its key. The account keeps its id, so its
    /// name, history, labels and place on every screen stay. `device_export`
    /// is what the device just gave (a descriptor); nothing changes unless it
    /// is this very account. Works on a private account too.
    pub async fn connect_hardware(&self, id: &AccountId, device_export: &str, device: &str) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let private = u.hidden.as_ref().is_some_and(|h| h.specs.iter().any(|s| s.id() == id));
        let old = if private {
            u.hidden.as_ref().and_then(|h| h.specs.iter().find(|s| s.id() == id)).cloned()
        } else {
            u.config.accounts.iter().find(|a| a.id() == id).cloned()
        }
        .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        let new = hardware_from_watched(&old, device_export, device, u.config.network)?;

        // Swap the running account: the same file, opened as the device's.
        let master = u.seed.master_xpriv(u.config.network)?;
        u.wallet.remove_account(id).await;
        u.onchain.remove(id);
        u.refresh_monitor();
        let open = |spec: &AccountSpec| {
            let spec = spec.clone();
            let (seed, cfg) = (&u.seed, &u.config);
            async move {
                if private {
                    self.open_private(&spec, seed, &master, cfg, None).await
                } else {
                    self.open_account(&spec, seed, &master, cfg).await
                }
            }
        };
        let opened = match open(&new).await {
            Ok(Opened::Onchain(a)) => Ok(a),
            Ok(_) => Err(Error::Invalid("Only an on-chain account can be connected".into())),
            Err(e) => Err(e),
        };
        let (account, result) = match opened {
            Ok(a) => (Some(a), Ok(())),
            // Couldn't: put the watch-only account back as it was.
            Err(e) => match open(&old).await {
                Ok(Opened::Onchain(a)) => (Some(a), Err(e)),
                _ => (None, Err(e)),
            },
        };
        let mut result = result;
        if result.is_ok() {
            if private {
                let session = u.hidden.as_mut().ok_or(Error::Locked)?;
                if let Some(s) = session.specs.iter_mut().find(|s| s.id() == id) {
                    *s = new.clone();
                }
                if let Err(e) = self.private_save(session) {
                    if let Some(s) = session.specs.iter_mut().find(|s| s.id() == id) {
                        *s = old.clone();
                    }
                    result = Err(e);
                }
            } else {
                if let Some(s) = u.config.accounts.iter_mut().find(|a| a.id() == id) {
                    *s = new.clone();
                }
                if let Err(e) = self.save_config(&u.config) {
                    if let Some(s) = u.config.accounts.iter_mut().find(|a| a.id() == id) {
                        *s = old.clone();
                    }
                    result = Err(e);
                }
            }
        }
        if let Some(a) = account {
            u.onchain.insert(id.clone(), a.clone());
            u.wallet.add_account(a).await;
        }
        u.refresh_monitor();
        result
    }

    /// Rename an account, in the config and in the running wallet.
    pub async fn rename_account(&self, id: &AccountId, name: &str) -> Result<()> {
        let name = check_name(name)?;
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        // The Liquid account isn't in the account list (see `liquid`).
        if id.0 == crate::liquid::ACCOUNT_ID && u.config.liquid.account.is_some() {
            if let Some(a) = &u.liquid {
                sessions_core::Rail::set_name(a.as_ref(), &name)?;
            }
            u.config.liquid.account = Some(name);
            return self.save_config(&u.config);
        }
        let spec = u
            .config
            .accounts
            .iter_mut()
            .find(|a| a.id() == id)
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        // An account that failed to open only has its config entry.
        if let Ok(live) = u.wallet.account(id).await {
            live.set_name(&name)?;
        }
        *spec.name_mut() = name;
        self.save_config(&u.config)
    }

    /// Turn payjoin receiving on or off for a hot on-chain account.
    pub async fn set_payjoin_receive(&self, id: &AccountId, enabled: bool) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let spec = u
            .config
            .accounts
            .iter_mut()
            .find(|a| a.id() == id)
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        let AccountSpec::Savings {
            payjoin_receive, ..
        } = spec
        else {
            return Err(Error::Invalid(
                "Payjoin receiving is only for hot on-chain wallets".into(),
            ));
        };
        let account = u
            .onchain
            .get(id)
            .cloned()
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        *payjoin_receive = account.set_payjoin_receive(enabled);
        self.save_config(&u.config)
    }

    /// Hot on-chain accounts. Their payjoin sessions are driven even after
    /// receiving is switched off, so in-flight payjoins still finish.
    pub async fn payjoin_receivers(&self) -> Vec<Arc<OnchainAccount>> {
        let guard = self.inner.lock().await;
        let Some(u) = guard.as_ref() else {
            return vec![];
        };
        u.config
            .accounts
            .iter()
            .filter_map(|a| match a {
                AccountSpec::Savings { id, .. } => u.onchain.get(id).cloned(),
                _ => None,
            })
            .collect()
    }

    pub async fn lock(&self) {
        // Private accounts close first, so what they learned is kept.
        self.private_close().await;
        // A change still waiting goes out now; the keys go with the lock.
        crate::backup::flush_on_lock(self).await;
        self.backup.locked();
        // Dropping Unlocked drops the seed and all rails (private accounts
        // with it).
        *self.inner.lock().await = None;
        crate::scrub::set_quiet(Vec::new());
        self.screen_locked
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.alerts.reset();
        let settings = self.alerts.settings();
        self.alerts.apply(settings, false);
    }
}

/// Where a Spending account's SDK reads the chain: the wallet's Electrum
/// servers (the default on mainnet, and a server of your own), or your own
/// Esplora. Otherwise (test networks) the SDK's built-in default.
fn spark_chain(cfg: &Config) -> SparkChain {
    match cfg.chain_server() {
        Ok(rail_onchain::ChainServer::Electrum(servers)) => {
            match rail_onchain::electrum_chain::ElectrumChain::for_servers(&servers, cfg.network) {
                Ok(c) => SparkChain::Electrum(c),
                Err(e) => {
                    tracing::warn!("Spending: no Electrum chain backend ({e}); using Breez's");
                    SparkChain::Default
                }
            }
        }
        Ok(rail_onchain::ChainServer::Esplora(url))
            if !url.eq_ignore_ascii_case(rail_onchain::default_esplora(cfg.network)) =>
        {
            SparkChain::Esplora {
                mempool: crate::monitor::ws_url(&url).is_some(),
                url,
            }
        }
        _ => SparkChain::Default,
    }
}

/// The ecash wallets to show: one per group, made of the group's accounts
/// that are in use (main mint first). A group with none in use has no wallet.
pub(crate) fn build_ecash_wallets(
    config: &Config,
    ecash: &HashMap<AccountId, Arc<EcashAccount>>,
) -> Vec<Arc<EcashWallet>> {
    let mut out = Vec::new();
    for g in crate::config::ecash_groups(&config.prefs, &config.accounts) {
        let mints: Vec<_> = g.mints.iter().filter_map(|m| ecash.get(m).cloned()).collect();
        let name = config
            .accounts
            .iter()
            .find(|a| a.id() == &g.id)
            .map(|a| a.name().to_string())
            .unwrap_or_else(|| "Ecash".into());
        match EcashWallet::new(g.id.clone(), name, mints) {
            Ok(w) => out.push(Arc::new(w)),
            // No mint of it in use: nothing to show.
            Err(_) => continue,
        }
    }
    out
}

/// The hardware account a watch-only account becomes when `device_export`
/// (what a device just gave) is that same account. An error, in words for
/// the person, when it isn't, or when the account can't be connected.
pub(crate) fn hardware_from_watched(
    old: &AccountSpec,
    device_export: &str,
    device: &str,
    network: sessions_core::Network,
) -> Result<AccountSpec> {
    use rail_onchain::descriptors;
    let AccountSpec::WatchOnly { id, name, descriptors: watched } = old else {
        return Err(Error::Invalid("Only a watch-only account can be connected to a device".into()));
    };
    if !descriptors::is_single_key(watched) {
        return Err(Error::Invalid(
            "A watched vault can't be connected to one device. Add the vault itself to sign with its keys".into(),
        ));
    }
    let theirs = descriptors::import(device_export, network)?;
    if !descriptors::same_coins(watched, &theirs) {
        return Err(Error::Invalid(DIFFERENT_WALLET.into()));
    }
    let fingerprint = descriptors::fingerprints(&theirs.external)?
        .into_iter()
        .next()
        .filter(|f| f != "00000000")
        .ok_or_else(|| Error::Invalid("The device didn't say which key this is. Export the account from the device again".into()))?;
    if descriptors::account_index(&theirs.external).is_none() {
        return Err(Error::Invalid("The device didn't say where this account's key is. Export the account from the device again".into()));
    }
    let device = device.trim();
    if device.is_empty() || device.chars().count() > 40 {
        return Err(Error::Invalid("Pick the device first".into()));
    }
    Ok(AccountSpec::Hardware {
        id: id.clone(),
        name: name.clone(),
        device: device.to_string(),
        fingerprint,
        // Written the same way already (the usual case): nothing about the
        // account's files changes. Otherwise the device's wording, which has
        // the key origin a device needs to sign (see `OnchainAccount::open`).
        descriptors: if descriptors::same_account(watched, &theirs) { watched.clone() } else { theirs },
    })
}

/// Said when a device's account isn't the watched one.
pub(crate) const DIFFERENT_WALLET: &str = "This device holds a different wallet";

/// Replace the running wallet's ecash wallets with ones built from the
/// accounts in use and their grouping now.
pub(crate) async fn regroup_ecash(u: &mut Unlocked) {
    for id in u.ecash_wallets.keys() {
        u.wallet.remove_account(id).await;
    }
    u.ecash_wallets.clear();
    for w in build_ecash_wallets(&u.config, &u.ecash) {
        let id = sessions_core::Rail::id(w.as_ref()).clone();
        u.wallet.add_account(w.clone()).await;
        u.ecash_wallets.insert(id, w);
    }
}

/// Watch a Spending account's bitcoin deposit address on the chain server:
/// a payment to it makes the SDK look for (and claim) the deposit at once,
/// and new blocks while one waits for confirmations claim it as soon as it
/// matures. The address may need the Spark operators, so it's found in the
/// background.
fn watch_deposits(
    watcher: Watcher,
    id: AccountId,
    name: String,
    account: &Arc<SparkAccount>,
    alerts: Arc<crate::alerts::Alerts>,
) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let weak = Arc::downgrade(account);
    rt.spawn(async move {
        let Some(account) = weak.upgrade() else {
            return;
        };
        let address = match account.deposit_address().await {
            Ok(a) => a,
            Err(e) => {
                tracing::info!(account = %id, "not watching the deposit address: {e}");
                return;
            }
        };
        // What's there already isn't news.
        // (Nothing known if that fails: then the next look announces all.)
        let outputs = account.deposit_outputs().await.unwrap_or_default();
        alerts.deposits(&id, &name, &outputs);
        drop(account);
        let owner = id.clone();
        let hook = Arc::new(move |activity: Activity| {
            if let Some(a) = weak.upgrade() {
                let (alerts, owner, name) = (alerts.clone(), owner.clone(), name.clone());
                tokio::spawn(async move {
                    if activity == Activity::Payment {
                        // Tell the user first: the SDK's sync can take a while.
                        if let Ok(outputs) = a.deposit_outputs().await {
                            alerts.deposits(&owner, &name, &outputs);
                        }
                    }
                    a.chain_activity(activity == Activity::Payment).await
                });
            }
        });
        watcher.watch_external(id, address, hook);
    });
}

pub(crate) enum Opened {
    Onchain(Arc<OnchainAccount>),
    Spark(Arc<SparkAccount>),
    Ecash(Arc<EcashAccount>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::{Method, ReceiveRequest};

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    /// Stands in for the Android Keystore: XOR with a key only it holds.
    struct FakeKeystore([u8; 32]);

    #[async_trait::async_trait]
    impl DeviceKey for FakeKeystore {
        async fn wrap(&self, secret: &[u8]) -> Result<Vec<u8>> {
            Ok(secret.iter().zip(self.0.iter().cycle()).map(|(a, b)| a ^ b).collect())
        }
        async fn unwrap(&self, wrapped: &[u8]) -> Result<Vec<u8>> {
            self.wrap(wrapped).await
        }
    }

    #[tokio::test]
    async fn vault_is_bound_to_the_device_and_lockout_survives_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let ks = Arc::new(FakeKeystore([0x5a; 32]));
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.set_device_key(ks.clone());
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let vault: Vault = serde_json::from_slice(&std::fs::read(a.paths.vault()).unwrap()).unwrap();
        assert_eq!(vault.version, 2);
        assert!(vault.device.is_some());
        // The file alone (no key store) doesn't open, even with the passcode.
        assert!(vault.open("123456").is_err());
        assert_eq!(a.open_vault("123456").await.unwrap().phrase().as_str(), ABANDON);

        // Wrong guesses count across a restart.
        for _ in 0..3 {
            assert!(a.open_vault("000000").await.is_err());
        }
        let b = AppState::new(dir.path().to_path_buf(), None);
        b.set_device_key(ks.clone());
        assert!(matches!(b.open_vault("123456").await, Err(Error::TooManyAttempts { .. })));

        // Without the key store (another device), a clear message.
        let c = AppState::new(dir.path().to_path_buf(), None);
        std::fs::remove_file(c.paths.lockout()).unwrap();
        let err = c.open_vault("123456").await.err().unwrap();
        assert!(err.to_string().contains("security key"), "{err}");
    }

    #[tokio::test]
    async fn old_vaults_are_bound_on_the_next_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let a = AppState::new(dir.path().to_path_buf(), None);
        a.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        let v1: Vault = serde_json::from_slice(&std::fs::read(a.paths.vault()).unwrap()).unwrap();
        assert_eq!(v1.version, 1);
        let b = AppState::new(dir.path().to_path_buf(), None);
        b.set_device_key(Arc::new(FakeKeystore([7; 32])));
        b.open_vault("123456").await.unwrap();
        let v2: Vault = serde_json::from_slice(&std::fs::read(b.paths.vault()).unwrap()).unwrap();
        assert_eq!(v2.version, 2);
        assert_eq!(b.open_vault("123456").await.unwrap().phrase().as_str(), ABANDON);
    }

    #[tokio::test]
    async fn create_lock_unlock_and_rate_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        assert!(!state.has_vault());

        state
            .create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        assert!(state.has_vault());
        // A second wallet can't overwrite the first.
        assert!(state
            .create(Seed::generate(12).unwrap(), "654321")
            .await
            .is_err());

        {
            let guard = state.inner.lock().await;
            let u = guard.as_ref().unwrap();
            // No hot on-chain account by default.
            assert!(u.wallet.account(&"savings".into()).await.is_err());
            // Without a Breez key, Spending is reported, not fatal (unless one was baked in).
            if BUILT_IN_BREEZ_KEY.is_none() {
                assert!(u.unavailable.iter().any(|(id, _)| id.0 == "spending"));
            }
            // Config on disk holds no secrets.
            let cfg = std::fs::read_to_string(state.paths.config()).unwrap();
            assert!(!cfg.contains("abandon") && !cfg.contains("xprv"));
        }

        state.lock().await;
        assert!(state.inner.lock().await.is_none());

        // Three wrong guesses trigger a lockout, even for the right passcode.
        for _ in 0..3 {
            assert!(matches!(
                state.open_vault("000000").await,
                Err(Error::WrongPasscode)
            ));
        }
        assert!(matches!(
            state.open_vault("123456").await,
            Err(Error::TooManyAttempts { .. })
        ));

        // After the lockout the right passcode works and resets the counter.
        tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
        let seed = state.open_vault("123456").await.unwrap();
        assert_eq!(seed.phrase().as_str(), ABANDON);
        state.unlock_with(seed).await.unwrap();
        assert!(state.inner.lock().await.is_some());

        // Opting in to a hot on-chain account gives the BIP84 vector address, offline.
        let id = state
            .add_account(AccountSpec::Savings {
                id: "savings".into(),
                name: "Savings".into(),
                account_index: 0,
                payjoin_receive: false,
            })
            .await
            .unwrap();
        let savings = state
            .inner
            .lock()
            .await
            .as_ref()
            .unwrap()
            .wallet
            .account(&id)
            .await
            .unwrap();
        let r = savings
            .receive(ReceiveRequest {
                method: Method::BitcoinAddress,
                amount_sat: None,
                description: None,
            })
            .await
            .unwrap();
        assert_eq!(r.request, "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
    }

    /// "Connect to spend" (0.1.115): a watch-only account becomes a
    /// hardware account in place, only for the device that holds its key.
    #[tokio::test]
    async fn a_watched_account_becomes_a_hardware_account_in_place() {
        use rail_onchain::descriptors;
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        state.create(Seed::from_phrase(ABANDON).unwrap(), "123456").await.unwrap();
        // The "device": another phrase's accounts 0 and 1.
        let device = Seed::from_phrase("legal winner thank year wave sausage worth useful legal winner thank yellow")
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let acct = |n| descriptors::hot_single_sig(&device, Network::Bitcoin, n).unwrap();
        let export = |n| descriptors::multipath(&acct(n));
        let strip = |d: &str| {
            let (a, rest) = d.split_once('[').unwrap();
            format!("{a}{}", rest.split_once(']').unwrap().1)
        };
        let watch = |id: &str, name: &str, d: rail_onchain::DescriptorPair| AccountSpec::WatchOnly {
            id: id.into(),
            name: name.into(),
            descriptors: d,
        };
        let j = |a: &AccountSpec| serde_json::to_value(a).unwrap();
        let cold = state.add_account(watch("watch-1", "Cold storage", acct(0))).await.unwrap();
        // Watched without its key origin (a pasted `wpkh(xpub…)`).
        let bare = rail_onchain::DescriptorPair { external: strip(&acct(1).external), internal: strip(&acct(1).internal) };
        let old = state.add_account(watch("watch-2", "Old one", bare.clone())).await.unwrap();
        let spec = |id: &AccountId| {
            let (state, id) = (&state, id.clone());
            async move { state.inner.lock().await.as_ref().unwrap().config.accounts.iter().find(|a| a.id() == &id).cloned().unwrap() }
        };
        let info = |id: &AccountId| {
            let (state, id) = (&state, id.clone());
            async move {
                let w = state.inner.lock().await.as_ref().unwrap().wallet.clone();
                w.account(&id).await.unwrap().info().await.unwrap()
            }
        };
        let before_others: Vec<AccountSpec> = {
            let g = state.inner.lock().await;
            g.as_ref().unwrap().config.accounts.iter().filter(|a| a.id() != &cold && a.id() != &old).cloned().collect()
        };
        assert!(matches!(info(&cold).await.custody, sessions_core::Custody::WatchOnly));
        let labels = state.paths.labels(&cold);
        std::fs::write(&labels, b"[]").unwrap();

        // Another account of the same device, and another wallet: refused, nothing changes.
        for wrong in [export(1), descriptors::multipath(&descriptors::hot_single_sig(&Seed::from_phrase(ABANDON).unwrap().master_xpriv(Network::Bitcoin).unwrap(), Network::Bitcoin, 0).unwrap())] {
            let e = state.connect_hardware(&cold, &wrong, "Trezor Safe 7").await.unwrap_err();
            assert_eq!(e.to_string(), Error::Invalid(DIFFERENT_WALLET.into()).to_string());
            assert_eq!(j(&spec(&cold).await), j(&watch("watch-1", "Cold storage", acct(0))));
            assert!(matches!(info(&cold).await.custody, sessions_core::Custody::WatchOnly));
        }
        // The right one, with no device named: refused.
        assert!(state.connect_hardware(&cold, &export(0), "  ").await.is_err());

        // The device that holds it: same id, name and descriptors; now the device's.
        state.connect_hardware(&cold, &export(0), "Trezor Safe 7").await.unwrap();
        let fp = descriptors::fingerprints(&acct(0).external).unwrap().remove(0);
        assert_eq!(
            j(&spec(&cold).await),
            j(&AccountSpec::Hardware {
                id: "watch-1".into(),
                name: "Cold storage".into(),
                device: "Trezor Safe 7".into(),
                fingerprint: fp.clone(),
                descriptors: acct(0),
            })
        );
        let i = info(&cold).await;
        assert!(matches!(&i.custody, sessions_core::Custody::Hardware { device, fingerprint } if device == "Trezor Safe 7" && fingerprint == &fp));
        assert_eq!((i.name.as_str(), i.account_index), ("Cold storage", Some(0)));
        assert_eq!(std::fs::read(&labels).unwrap(), b"[]");
        // Twice is refused (it's no longer watch-only), and it can't be added again.
        assert!(state.connect_hardware(&cold, &export(0), "Trezor Safe 7").await.is_err());

        // The one watched without its origin takes the device's wording.
        state.connect_hardware(&old, &export(1), "Trezor Safe 7").await.unwrap();
        let AccountSpec::Hardware { descriptors: d, name, .. } = spec(&old).await else { panic!("not hardware") };
        assert_eq!((d, name.as_str()), (acct(1), "Old one"));
        assert_eq!(info(&old).await.account_index, Some(1));

        // Every other account is exactly as it was.
        let after_others: Vec<AccountSpec> = {
            let g = state.inner.lock().await;
            g.as_ref().unwrap().config.accounts.iter().filter(|a| a.id() != &cold && a.id() != &old).cloned().collect()
        };
        assert_eq!(serde_json::to_value(&before_others).unwrap(), serde_json::to_value(&after_others).unwrap());

        // It is saved, and opens the same after the wallet is locked and opened again.
        let cfg = Config::load(&state.paths.config()).unwrap().unwrap();
        assert!(cfg.accounts.iter().filter(|a| matches!(a, AccountSpec::Hardware { .. })).count() == 2);
        state.lock().await;
        state.unlock_with(Seed::from_phrase(ABANDON).unwrap()).await.unwrap();
        let down: Vec<String> = state.inner.lock().await.as_ref().unwrap().unavailable.iter().map(|(id, why)| format!("{id}: {why}")).collect();
        assert!(!down.iter().any(|d| d.starts_with("watch-")), "{down:?}");
        assert!(matches!(info(&old).await.custody, sessions_core::Custody::Hardware { .. }));

        // A watched vault and a hardware account are never changed.
        let k = |n| descriptors::multisig_cosigner_key(&device, Network::Bitcoin, n).unwrap();
        let vault = watch("watch-3", "Vault", descriptors::multisig(2, &[k(0), k(1)]).unwrap());
        let e = hardware_from_watched(&vault, &export(0), "Trezor", Network::Bitcoin).unwrap_err();
        assert!(e.to_string().contains("vault"));
        assert!(hardware_from_watched(&spec(&cold).await, &export(0), "Trezor", Network::Bitcoin).is_err());
    }

    #[tokio::test]
    async fn accounts_in_one_wallet_rename_and_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        state
            .create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        let savings = |id: &str, account_index| AccountSpec::Savings {
            id: id.into(),
            name: "On-Chain".into(),
            account_index,
            payjoin_receive: false,
        };
        let a = state.add_account(savings("savings", 0)).await.unwrap();
        let b = state.add_account(savings("savings-7", 3)).await.unwrap();
        // Same account number twice is refused.
        let e = state
            .add_account(savings("savings-8", 3))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("already added"));

        let info = |id: AccountId| {
            let state = &state;
            async move {
                let w = state.inner.lock().await.as_ref().unwrap().wallet.clone();
                w.account(&id).await.unwrap().info().await.unwrap()
            }
        };
        let (ia, ib) = (info(a.clone()).await, info(b.clone()).await);
        assert_eq!(
            (ia.group.as_deref(), ia.account_index),
            (Some("hot"), Some(0))
        );
        assert_eq!(
            (ib.group.as_deref(), ib.account_index),
            (Some("hot"), Some(3))
        );
        let json = serde_json::to_value(&ib).unwrap();
        assert_eq!(json["group"], "hot");
        assert_eq!(json["accountIndex"], 3);

        // Rename: live account and config on disk.
        state.rename_account(&b, "  Rainy day  ").await.unwrap();
        assert_eq!(info(b.clone()).await.name, "Rainy day");
        let cfg = Config::load(&state.paths.config()).unwrap().unwrap();
        assert!(cfg
            .accounts
            .iter()
            .any(|s| matches!(s, AccountSpec::Savings { id, name, .. } if *id == b && name == "Rainy day")));
        assert!(state.rename_account(&b, "   ").await.is_err());
        assert!(state.rename_account(&"nope".into(), "X").await.is_err());

        // Survives a lock/unlock.
        state.lock().await;
        state
            .unlock_with(Seed::from_phrase(ABANDON).unwrap())
            .await
            .unwrap();
        assert_eq!(info(b).await.name, "Rainy day");
    }
    /// Ecash switched off (as a whole, or one mint paused) takes the account
    /// out of the wallet without losing it, and switching it on brings it
    /// back. Nothing here reaches a mint: opening an account doesn't.
    #[tokio::test]
    async fn ecash_switches_off_and_on() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        state
            .create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        let mint = |id: &str| AccountSpec::Ecash {
            id: id.into(),
            name: format!("Ecash {id}"),
            mint_url: format!("https://{id}.mint.invalid"),
        };
        let a = state.add_account(mint("ecash-a")).await.unwrap();
        let b = state.add_account(mint("ecash-b")).await.unwrap();
        let s = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(ecash_shape(&state).await, (s(&["ecash-a", "ecash-b"]), s(&[])));

        // One mint paused: only that one leaves.
        set_privacy(&state, serde_json::json!({ "hub": null, "pausedMints": ["ecash-a"] })).await;
        assert_eq!(ecash_shape(&state).await, (s(&["ecash-b"]), s(&["ecash-a"])));

        // Ecash off: both leave, and it stays that way through a lock.
        set_privacy(&state, serde_json::json!({ "hub": null, "ecashOff": true, "pausedMints": ["ecash-a"] })).await;
        assert_eq!(ecash_shape(&state).await, (s(&[]), s(&["ecash-a", "ecash-b"])));
        state.lock().await;
        state
            .unlock_with(Seed::from_phrase(ABANDON).unwrap())
            .await
            .unwrap();
        assert_eq!(ecash_shape(&state).await, (s(&[]), s(&["ecash-a", "ecash-b"])));
        // Still in the config (and so in the backup).
        let cfg = Config::load(&state.paths.config()).unwrap().unwrap();
        assert_eq!(
            cfg.accounts
                .iter()
                .filter(|x| matches!(x, AccountSpec::Ecash { .. }))
                .count(),
            2
        );

        // Back on: the paused mint stays paused, the other returns.
        set_privacy(&state, serde_json::json!({ "hub": null, "ecashOff": false, "pausedMints": ["ecash-a"] })).await;
        assert_eq!(ecash_shape(&state).await, (s(&["ecash-b"]), s(&["ecash-a"])));
        set_privacy(&state, serde_json::json!({ "hub": null })).await;
        assert_eq!(ecash_shape(&state).await, (s(&["ecash-a", "ecash-b"]), s(&[])));
        let _ = (a, b);
    }

    /// (ecash accounts in use, ecash accounts switched off), by id.
    async fn ecash_shape(state: &AppState) -> (Vec<String>, Vec<String>) {
        let g = state.inner.lock().await;
        let u = g.as_ref().unwrap();
        let mut on: Vec<String> = u.ecash.keys().map(|k| k.0.clone()).collect();
        let mut off: Vec<String> = u.ecash_off.keys().map(|k| k.0.clone()).collect();
        on.sort();
        off.sort();
        let mut in_wallet = Vec::new();
        for id in ["ecash-a", "ecash-b"] {
            if u.wallet.account(&id.into()).await.is_ok() {
                in_wallet.push(id.to_string());
            }
        }
        assert_eq!(on, in_wallet, "the wallet holds exactly the accounts in use");
        (on, off)
    }

    /// As `save_prefs` does when the UI changes the ecash switches.
    async fn set_privacy(state: &AppState, privacy: serde_json::Value) {
        let mut g = state.inner.lock().await;
        let u = g.as_mut().unwrap();
        u.config.prefs = serde_json::json!({ "theme": "sessions", "privacy": privacy });
        state.apply_ecash_prefs(u).await;
        state.save_config(&u.config).unwrap();
    }

    /// Whatever the synced preferences say, every ecash account is in
    /// exactly one wallet and a wallet's id is one of its own accounts.
    #[test]
    fn ecash_groups_are_always_sound() {
        use crate::config::{ecash_groups, set_ecash_groups, EcashGroup};
        let mint = |id: &str| AccountSpec::Ecash {
            id: id.into(),
            name: id.into(),
            mint_url: format!("https://{id}.mint.invalid"),
        };
        let accounts = vec![mint("a"), mint("b"), mint("c"), mint("d")];
        let ids = |g: &[EcashGroup]| -> Vec<(String, Vec<String>)> {
            g.iter()
                .map(|g| (g.id.0.clone(), g.mints.iter().map(|m| m.0.clone()).collect()))
                .collect()
        };
        let s = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        // Nothing said: each account is its own wallet (as before 0.1.71).
        let none = serde_json::json!({ "privacy": { "hub": null } });
        assert_eq!(
            ids(&ecash_groups(&none, &accounts)),
            vec![("a".into(), s(&["a"])), ("b".into(), s(&["b"])), ("c".into(), s(&["c"])), ("d".into(), s(&["d"]))]
        );

        // A wallet keeps its order (main first) and its own id.
        let two = serde_json::json!({ "privacy": { "wallets": [{ "id": "a", "mints": ["c", "a"] }] } });
        assert_eq!(
            ids(&ecash_groups(&two, &accounts)),
            vec![("a".into(), s(&["c", "a"])), ("b".into(), s(&["b"])), ("d".into(), s(&["d"]))]
        );

        // Nonsense is put right: unknown ids dropped, an account claimed
        // twice stays with the first, an id that isn't one of the wallet's
        // accounts becomes its first, an empty wallet vanishes.
        let odd = serde_json::json!({ "privacy": { "wallets": [
            { "id": "gone", "mints": ["gone", "b", "b", "a"] },
            { "id": "c", "mints": ["a", "c"] },
            { "id": "d", "mints": ["nope"] },
            "junk",
        ] } });
        assert_eq!(
            ids(&ecash_groups(&odd, &accounts)),
            vec![("b".into(), s(&["b", "a"])), ("c".into(), s(&["c"])), ("d".into(), s(&["d"]))]
        );

        // Saving writes only wallets of more than one mint, and reads back.
        let mut prefs = serde_json::json!({ "theme": "sessions", "privacy": { "hub": "a", "ecashOff": false } });
        let groups = ecash_groups(&two, &accounts);
        set_ecash_groups(&mut prefs, &groups);
        assert_eq!(prefs["privacy"]["wallets"], serde_json::json!([{ "id": "a", "mints": ["c", "a"] }]));
        assert_eq!(prefs["privacy"]["hub"], "a", "the rest of privacy is kept");
        assert_eq!(ecash_groups(&prefs, &accounts), groups);
        set_ecash_groups(&mut prefs, &ecash_groups(&none, &accounts));
        assert!(prefs["privacy"].get("wallets").is_none());

        // The same mint twice is refused, however its address is spelled.
        let mut config = Config::new(Network::Bitcoin);
        config.accounts = accounts;
        let again = AccountSpec::Ecash { id: "e".into(), name: "e".into(), mint_url: "HTTPS://A.mint.invalid/".into() };
        assert!(config.check_new(&again).is_err());
        assert!(config.check_new(&mint("e")).is_ok());
    }

    /// Mints grouped into one wallet show as one account; pausing one mint
    /// leaves the wallet; removing the mint a wallet began as moves the
    /// wallet's id, card, name and private-payments choice to its next mint.
    #[tokio::test]
    async fn ecash_mints_make_one_wallet() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        state
            .create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        let mint = |id: &str, name: &str| AccountSpec::Ecash {
            id: id.into(),
            name: name.into(),
            mint_url: format!("https://{id}.mint.invalid"),
        };
        state.add_account(mint("ecash-a", "My ecash")).await.unwrap();
        state.add_account(mint("ecash-b", "b.mint")).await.unwrap();
        state.add_account(mint("ecash-c", "Travel")).await.unwrap();
        let s = |l: &[(&str, &str)]| l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-a", "My ecash"), ("ecash-b", "b.mint"), ("ecash-c", "Travel")]));

        // a and b become one wallet (b its main mint); c stays its own.
        let wallets = serde_json::json!([{ "id": "ecash-a", "mints": ["ecash-b", "ecash-a"] }]);
        set_privacy(&state, serde_json::json!({ "hub": "ecash-a", "wallets": wallets })).await;
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-a", "My ecash"), ("ecash-c", "Travel")]));
        {
            let g = state.inner.lock().await;
            let u = g.as_ref().unwrap();
            assert_eq!(u.ecash.len(), 3, "every mint's account is still open and in use");
            let w = &u.ecash_wallets[&AccountId::from("ecash-a")];
            let order: Vec<_> = w.mints().iter().map(|m| m.mint_url()).collect();
            assert_eq!(order, vec!["https://ecash-b.mint.invalid", "https://ecash-a.mint.invalid"]);
        }

        // Pausing one mint leaves the wallet, on its other mint.
        set_privacy(&state, serde_json::json!({ "hub": "ecash-a", "wallets": wallets, "pausedMints": ["ecash-a"] })).await;
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-a", "My ecash"), ("ecash-c", "Travel")]));
        // Pausing both hides it; through a lock too.
        set_privacy(&state, serde_json::json!({ "hub": "ecash-a", "wallets": wallets, "pausedMints": ["ecash-a", "ecash-b"] })).await;
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-c", "Travel")]));
        state.lock().await;
        state.unlock_with(Seed::from_phrase(ABANDON).unwrap()).await.unwrap();
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-c", "Travel")]));
        set_privacy(&state, serde_json::json!({ "hub": "ecash-a", "wallets": wallets })).await;
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-a", "My ecash"), ("ecash-c", "Travel")]));

        // A wallet's only mint isn't removed this way.
        assert!(crate::commands::remove_ecash_mint(&state, "ecash-c".into()).await.is_err());

        // Remove the mint the wallet began as (it's empty).
        {
            let mut g = state.inner.lock().await;
            let u = g.as_mut().unwrap();
            let mut card = u.config.layout.modules[0].clone();
            card.id = "ecash:ecash-a".into();
            u.config.layout.modules.push(card);
        }
        crate::commands::remove_ecash_mint(&state, "ecash-a".into()).await.unwrap();
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-b", "My ecash"), ("ecash-c", "Travel")]));
        let cfg = Config::load(&state.paths.config()).unwrap().unwrap();
        assert!(cfg.accounts.iter().all(|a| a.id().0 != "ecash-a"));
        assert!(cfg.layout.modules.iter().any(|m| m.id == "ecash:ecash-b"));
        assert!(cfg.layout.modules.iter().all(|m| m.id != "ecash:ecash-a"));
        assert_eq!(cfg.prefs["privacy"]["hub"], "ecash-b");
        assert!(cfg.prefs["privacy"].get("wallets").is_none(), "one mint left: nothing to list");
        // And it's the same after a lock.
        state.lock().await;
        state.unlock_with(Seed::from_phrase(ABANDON).unwrap()).await.unwrap();
        assert_eq!(ecash_shown(&state).await, s(&[("ecash-b", "My ecash"), ("ecash-c", "Travel")]));
    }

    /// The ecash accounts the wallet shows: (id, name).
    async fn ecash_shown(state: &AppState) -> Vec<(String, String)> {
        let g = state.inner.lock().await;
        let u = g.as_ref().unwrap();
        let mut out = Vec::new();
        for a in u.wallet.accounts().await.unwrap() {
            if a.rail == sessions_core::RailKind::Ecash {
                out.push((a.id.0.clone(), a.name.clone()));
            }
        }
        out
    }

}
