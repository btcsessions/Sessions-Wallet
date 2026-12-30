//! On-chain bitcoin accounts (BDK).
//!
//! One [`OnchainAccount`] covers every on-chain flavour:
//!
//! | flavour        | descriptors                 | who signs                          |
//! |----------------|-----------------------------|------------------------------------|
//! | hot single-sig | BIP84 from the app seed     | this device                        |
//! | hardware       | imported from the device    | the device (PSBT via QR / file)    |
//! | multisig       | `wsh(sortedmulti)`          | this device (optionally) + others  |
//! | watch-only     | any imported descriptor     | nobody                             |

pub mod bitbox;
mod bump;
pub mod chain;
pub mod descriptors;
pub mod discovery;
pub mod electrum;
pub mod mdns;
pub mod netlog;
pub mod electrum_chain;
pub mod inherit;
mod labels;
pub mod multisig;
pub mod net;
pub mod payjoin;
pub mod price;
pub mod privacy;
pub mod push;
pub mod silent;
pub mod silent_watch;
mod socks;
pub mod trezor;

use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
pub use bdk_esplora::esplora_client;
use bdk_wallet::bitcoin::{Address, Amount, FeeRate, OutPoint, Psbt, ScriptBuf};
use bdk_wallet::chain::ChainPosition;
use bdk_wallet::file_store::Store;
use bdk_wallet::{ChangeSet, KeychainKind, PersistedWallet, SignOptions, Wallet};
use tokio::sync::Mutex;

use sessions_core::types::*;
use sessions_core::{Error, Rail, Result};

pub use bdk_wallet::bitcoin::bip32::Xpriv;
pub use bdk_wallet::bitcoin::Txid;
pub use chain::{Backend, ChainServer};
pub use descriptors::DescriptorPair;
pub use net::ChangeHook;
pub use payjoin::{PayjoinEndpoints, PjVersion, DEFAULT_DIRECTORY, DEFAULT_RELAYS};

const RAIL: &str = "on-chain";
/// File header for the wallet database. Never change once shipped.
const DB_MAGIC: &[u8] = b"sessions-wallet-onchain-v1";

/// Where an account keeps what it has learned from the chain: a file, or
/// nowhere (memory only: nothing about the account is ever written to disk,
/// and it's scanned afresh each time it's opened).
enum Db {
    File(Box<Store<ChangeSet>>),
    /// Everything learned so far, held here and nowhere else. It can be
    /// handed out whole ([`OnchainAccount::snapshot`]) for its owner to
    /// keep sealed, and given back when the account is next opened
    /// ([`OnchainAccount::open_seeded`]).
    Memory(Box<ChangeSet>),
}

impl bdk_wallet::WalletPersister for Db {
    type Error = String;

    fn initialize(db: &mut Self) -> std::result::Result<ChangeSet, String> {
        match db {
            Db::File(s) => s.dump().map(Option::unwrap_or_default).map_err(|e| e.to_string()),
            Db::Memory(all) => Ok((**all).clone()),
        }
    }

    fn persist(db: &mut Self, changeset: &ChangeSet) -> std::result::Result<(), String> {
        match db {
            Db::File(s) => s.append(changeset).map_err(|e| e.to_string()),
            Db::Memory(all) => {
                bdk_wallet::chain::Merge::merge(&mut **all, changeset.clone());
                Ok(())
            }
        }
    }
}

/// How long [`Rail::receive`] waits for a new account's first scan of its
/// receive addresses, so it doesn't hand out an address that was already
/// used. After that it gives the first unused address it knows of.
const RECEIVE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

fn encode_handle(psbt: &Psbt, payjoin_uri: Option<&str>) -> String {
    match payjoin_uri {
        Some(uri) => format!("{psbt}\n{uri}"),
        None => psbt.to_string(),
    }
}

/// mempool.space's onion address (its own `Onion-Location` header names it).
pub const MEMPOOL_ONION: &str = "http://mempoolhqx4isw62xs7abwphsq7ldayuidyx2v2oethdhhj6mlo2r6ad.onion";

/// The address to use for `url` on the wallet's current route.
///
/// mempool.space refuses connections that arrive from Tor (checked through
/// real Tor on 2026-12-13: every request failed to connect, while the same
/// paths on its onion address answered in under a second). So while Tor is
/// on, its web address is swapped for its onion address: prices, fee
/// estimates, the Esplora API and the live-update websocket all hang off it.
/// Any other address is returned as it is.
pub fn tor_url(url: &str) -> String {
    tor_url_for(url, sessions_tor::route::tor_wanted())
}

fn tor_url_for(url: &str, tor: bool) -> String {
    const WEB: &str = "https://mempool.space";
    let u = url.trim();
    let is_mempool = u.len() >= WEB.len() && u[..WEB.len()].eq_ignore_ascii_case(WEB) && matches!(u.as_bytes().get(WEB.len()), None | Some(b'/'));
    if tor && is_mempool {
        format!("{MEMPOOL_ONION}{}", &u[WEB.len()..])
    } else {
        url.to_string()
    }
}

pub fn default_esplora(network: Network) -> &'static str {
    match network {
        Network::Bitcoin => "https://mempool.space/api",
        Network::Testnet => "https://mempool.space/testnet/api",
        Network::Signet => "https://mempool.space/signet/api",
        Network::Regtest => "http://127.0.0.1:3002",
    }
}

pub struct OnchainConfig {
    pub id: AccountId,
    pub name: String,
    pub network: Network,
    /// The account's database file. Empty: keep everything in memory and
    /// write nothing to disk (no database, labels file or payjoin sessions).
    pub db_path: PathBuf,
    /// Esplora base URL. Point this at your own node (Umbrel, Start9) for privacy.
    pub esplora_url: Option<String>,
    /// Electrum server (`ssl://host:port`, `tcp://host:port`). Wins over
    /// `esplora_url`; with neither, mainnet uses the public Electrum servers
    /// (see [`ChainServer::choose`]).
    pub electrum_url: Option<String>,
    pub descriptors: DescriptorPair,
    pub custody: Custody,
    /// Master key from the app seed, when this device is one of the signers.
    pub signer: Option<Xpriv>,
    /// Offer payjoin (BIP77) when receiving. Off by default; only honoured
    /// for `Custody::Hot` and when `payjoin_dir` is set.
    pub payjoin_receive: bool,
    /// Where payjoin receive sessions are stored.
    pub payjoin_dir: Option<PathBuf>,
    /// The wallet this account shares keys with (see [`AccountInfo::group`]).
    pub group: Option<String>,
    /// Account number within that wallet (see [`AccountInfo::account_index`]).
    pub account_index: Option<u32>,
}

struct Inner {
    wallet: PersistedWallet<Db>,
    conn: Db,
    /// Set after the first successful full scan (both keychains); later
    /// syncs are incremental. Remembered on disk by a marker file next to
    /// the database, because the database alone exists as soon as the
    /// account is created.
    scanned: bool,
    /// The receive keychain's first full scan is done (half of `scanned`).
    external_scanned: bool,
    /// When every revealed address was last checked. In between, syncs only
    /// look where something can change (see [`light_sync_request`]).
    last_wide_sync: Option<std::time::Instant>,
    /// Labels and frozen coins, saved next to the wallet database.
    labels: labels::Labels,
    /// Labels waiting for their quoted transaction to be broadcast.
    pending: labels::Pending,
    /// Coins received by silent payment, kept beside the wallet's own
    /// database (BDK can't know them). Empty unless the feature was ever on.
    silent: silent::Store,
    /// Quoted payments to someone's reusable address, by the quoted
    /// transaction's id: the `sp1…` address and the output that pays it.
    /// Written down for good when the transaction is broadcast.
    silent_quotes: std::collections::HashMap<bdk_wallet::bitcoin::Txid, (String, ScriptBuf)>,
}

pub struct OnchainAccount {
    id: AccountId,
    name: std::sync::RwLock<String>,
    group: Option<String>,
    account_index: Option<u32>,
    network: Network,
    custody: Custody,
    signer: Option<Xpriv>,
    /// An inheritance vault's timer in blocks (read from its descriptor);
    /// `None` for every other account.
    timer: Option<u16>,
    chain: Backend,
    inner: std::sync::Arc<Mutex<Inner>>,
    pj: payjoin::PayjoinState,
    /// Server budget, background jobs and the change hook.
    net: std::sync::Arc<net::Net>,
    /// Silent payments: only a hot single-key account made from this
    /// device's phrase can have them (see [`OnchainAccount::open`]).
    silent: Option<std::sync::Arc<silent_watch::Watch>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How often a sync checks every revealed address (catching payments to
/// old, reused addresses). Syncs in between are light.
const WIDE_SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Receive addresses watched live beyond the ones this device handed out.
const WATCH_AHEAD: usize = 2;

/// A refresh the person asked for repeats its full check no sooner than this.
const FULL_REFRESH_GAP: std::time::Duration = std::time::Duration::from_secs(30);

/// A sync that only asks about what can change between wide syncs: unused
/// addresses (where new payments land), unconfirmed transactions (waiting to
/// confirm) and our unspent coins (spent from another device). Far fewer
/// server requests than checking every revealed address, so it finishes
/// quickly even with several accounts syncing at once.
fn light_sync_request(
    wallet: &Wallet,
) -> bdk_wallet::chain::spk_client::SyncRequest<(KeychainKind, u32)> {
    let unused: Vec<_> = wallet.spk_index().unused_spks().collect();
    let unconfirmed: Vec<_> = wallet
        .transactions()
        .filter(|t| !t.chain_position.is_confirmed())
        .map(|t| t.tx_node.txid)
        .collect();
    let outpoints: Vec<_> = wallet.list_unspent().map(|u| u.outpoint).collect();
    bdk_wallet::chain::spk_client::SyncRequest::builder()
        .chain_tip(wallet.local_chain().tip())
        .spks_with_indexes(unused)
        .txids(unconfirmed)
        .outpoints(outpoints)
        .build()
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::rail(RAIL, e)
}

/// What a memory-only account had learned, as bytes for its owner to keep.
#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    version: u8,
    /// Its first read of the chain was finished.
    scanned: bool,
    changes: ChangeSet,
}

const SNAPSHOT_VERSION: u8 = 1;

impl OnchainAccount {
    pub fn open(cfg: OnchainConfig) -> Result<Self> {
        Self::open_seeded(cfg, None)
    }

    /// Open a memory-only account (`db_path` empty) from what it had learned
    /// when [`OnchainAccount::snapshot`] was last taken, so it needn't read
    /// the chain from nothing again. A snapshot that can't be read, or is
    /// of another wallet, is ignored: the account opens empty, as without.
    /// Ignored too for an account with a file of its own.
    pub fn open_seeded(cfg: OnchainConfig, snapshot: Option<&[u8]>) -> Result<Self> {
        descriptors::validate(&cfg.descriptors)?;
        let in_memory = cfg.db_path.as_os_str().is_empty();
        let seed = snapshot
            .filter(|_| in_memory)
            .and_then(|b| bincode::deserialize::<Snapshot>(b).ok())
            .filter(|s| s.version == SNAPSHOT_VERSION);
        let seeded_scanned = seed.as_ref().is_some_and(|s| s.scanned);
        let (mut conn, labels) = if in_memory {
            (Db::Memory(Box::new(seed.map(|s| s.changes).unwrap_or_default())), labels::Labels::default())
        } else {
            if let Some(parent) = cfg.db_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::Storage(e.to_string()))?;
            }
            let (store, _) = Store::load_or_create(DB_MAGIC, &cfg.db_path)
                .map_err(|e| Error::Storage(e.to_string()))?;
            (
                Db::File(Box::new(store)),
                labels::Labels::load(labels::path_for(&cfg.db_path))?,
            )
        };
        let net = cfg.network.to_bitcoin();
        let ext = cfg.descriptors.external.clone();
        let int = cfg.descriptors.internal.clone();

        let load = |conn: &mut Db| {
            Wallet::load()
                .descriptor(KeychainKind::External, Some(ext.clone()))
                .descriptor(KeychainKind::Internal, Some(int.clone()))
                .check_network(net)
                .load_wallet(conn)
                .map_err(|e| Error::Storage(e.to_string()))
        };
        let mut loaded = if in_memory {
            // A snapshot of another wallet (or a damaged one) is no reason
            // to fail: start empty.
            match load(&mut conn) {
                Ok(w) => w,
                Err(e) => {
                    tracing::info!("a kept snapshot wasn't used: {e}");
                    conn = Db::Memory(Box::default());
                    None
                }
            }
        } else {
            load(&mut conn)?
        };
        // A watch-only account that became a hardware account ("Connect to
        // spend") can have its descriptor rewritten with the device's key
        // origin, here or on a linked device. The file would still open (the
        // coins are the same) but keeps the old wording, and a transaction
        // built from it wouldn't tell the device which key signs. The file
        // is only what the chain said: start it again. Labels are a file of
        // their own and stay. Never for a hot account or a vault.
        let reworded = |w: &PersistedWallet<Db>| {
            let same = |k: KeychainKind, want: &str| {
                bdk_wallet::miniscript::Descriptor::<bdk_wallet::miniscript::DescriptorPublicKey>::from_str(want)
                    .is_ok_and(|d| d.to_string() == w.public_descriptor(k).to_string())
            };
            !(same(KeychainKind::External, &ext) && same(KeychainKind::Internal, &int))
        };
        if in_memory && loaded.as_ref().is_some_and(reworded) {
            // Kept under the descriptor's old wording: read the chain again.
            drop(loaded.take());
            conn = Db::Memory(Box::default());
        }
        if !in_memory && matches!(cfg.custody, Custody::Hardware { .. }) && loaded.as_ref().is_some_and(reworded) {
            drop(loaded.take());
            drop(conn);
            let _ = std::fs::remove_file(cfg.db_path.with_extension("scanned"));
            std::fs::remove_file(&cfg.db_path).map_err(|e| Error::Storage(e.to_string()))?;
            let (store, _) = Store::load_or_create(DB_MAGIC, &cfg.db_path)
                .map_err(|e| Error::Storage(e.to_string()))?;
            conn = Db::File(Box::new(store));
        }
        // A database that was never fully scanned (e.g. the app closed while
        // a big wallet's first scan was running) gets scanned again.
        let marker = (!in_memory).then(|| cfg.db_path.with_extension("scanned"));
        let (wallet, scanned) = match loaded {
            Some(w) => (w, if in_memory { seeded_scanned } else { marker.as_ref().is_some_and(|m| m.exists()) }),
            None => (
                Wallet::create(ext, int)
                    .network(net)
                    .create_wallet(&mut conn)
                    .map_err(|e| Error::Storage(e.to_string()))?,
                false,
            ),
        };

        let server = ChainServer::choose(
            cfg.network,
            cfg.electrum_url.as_deref(),
            cfg.esplora_url.as_deref(),
        )?;
        let chain = server.backend(cfg.network)?;
        let net = std::sync::Arc::new(net::Net::new(cfg.id.clone(), chain.clone(), marker)?);

        let pj = payjoin::PayjoinState::new(
            &cfg.custody,
            cfg.payjoin_receive,
            cfg.payjoin_dir.filter(|_| !in_memory),
        );
        // Silent payments: only for the plain hot account of this device's
        // phrase. Its keys sit beside the account's own (same account number).
        let silent_keys = match (&cfg.custody, &cfg.signer) {
            (Custody::Hot, Some(master)) => (0..=cfg.account_index.unwrap_or(0).max(20))
                .filter(|i| cfg.account_index.is_none_or(|a| a == *i))
                .find(|i| {
                    descriptors::hot_single_sig(master, cfg.network, *i)
                        .is_ok_and(|d| d.external == cfg.descriptors.external && d.internal == cfg.descriptors.internal)
                })
                .and_then(|i| silent::Keys::derive(master, cfg.network.to_bitcoin(), i).ok()),
            _ => None,
        };
        let mut wallet = wallet;
        let (silent_store, silent) = match silent_keys {
            Some(keys) => {
                let store = if in_memory {
                    silent::Store::default()
                } else {
                    silent::Store::load(silent::Store::path_for(&cfg.db_path))
                };
                // So the wallet can price transactions that spend these coins.
                for c in &store.coins {
                    wallet.insert_txout(c.outpoint, c.txout());
                }
                let server = store
                    .server
                    .as_deref()
                    .unwrap_or(silent_watch::PUBLIC_SERVER);
                let server = electrum::ServerUrl::parse(server)
                    .or_else(|_| electrum::ServerUrl::parse(silent_watch::PUBLIC_SERVER))?;
                (store, Some(std::sync::Arc::new(silent_watch::Watch::new(keys, server))))
            }
            None => (silent::Store::default(), None),
        };
        Ok(Self {
            pj,
            silent,
            timer: inherit::timer_of(&cfg.descriptors.external),
            id: cfg.id,
            name: std::sync::RwLock::new(cfg.name),
            group: cfg.group,
            account_index: cfg.account_index,
            network: cfg.network,
            custody: cfg.custody,
            signer: cfg.signer,
            chain,
            net,
            inner: std::sync::Arc::new(Mutex::new(Inner {
                wallet,
                conn,
                scanned,
                external_scanned: scanned,
                last_wide_sync: None,
                labels,
                pending: Default::default(),
                silent: silent_store,
                silent_quotes: Default::default(),
            })),
        })
    }

    /// Everything a memory-only account has learned from the chain, for its
    /// owner to keep (sealed) and hand back to [`OnchainAccount::open_seeded`].
    /// `None` for an account with a file of its own, or one that has
    /// learned nothing yet.
    pub async fn snapshot(&self) -> Option<Vec<u8>> {
        let mut guard = self.inner.lock().await;
        let i = &mut *guard;
        // Anything applied but not yet handed to the store.
        i.wallet.persist(&mut i.conn).ok()?;
        let Db::Memory(all) = &i.conn else { return None };
        if bdk_wallet::chain::Merge::is_empty(&**all) {
            return None;
        }
        bincode::serialize(&Snapshot { version: SNAPSHOT_VERSION, scanned: i.scanned, changes: (**all).clone() }).ok()
    }

    /// Turn payjoin receiving on or off without reopening the account.
    /// Sessions already in progress are still finished by `payjoin_tick`.
    /// Returns whether it's now on (always off for non-hot accounts).
    pub fn set_payjoin_receive(&self, on: bool) -> bool {
        let on = on && self.pj.receive_dir.is_some();
        self.pj
            .receive_on
            .store(on, std::sync::atomic::Ordering::SeqCst);
        on
    }

    /// Public descriptors, for backup / exporting to a coordinator.
    pub async fn descriptors(&self) -> DescriptorPair {
        let inner = self.inner.lock().await;
        DescriptorPair {
            external: inner
                .wallet
                .public_descriptor(KeychainKind::External)
                .to_string(),
            internal: inner
                .wallet
                .public_descriptor(KeychainKind::Internal)
                .to_string(),
        }
    }

    async fn fee_rate(&self, priority: FeePriority) -> Result<FeeRate> {
        if let FeePriority::Custom(sat_vb) = priority {
            return FeeRate::from_sat_per_vb(sat_vb).ok_or_else(|| err("fee rate too high"));
        }
        let target = match priority {
            FeePriority::Fast => 1,
            FeePriority::Normal => 6,
            FeePriority::Slow => 144,
            FeePriority::Custom(_) => unreachable!(),
        };
        let estimates = self.chain.fee_estimates().await?;
        let sat_vb = esplora_client::convert_fee_rate(target, estimates)
            .unwrap_or(2.0)
            .max(1.0);
        // Round up to the nearest 0.25 sat/vB expressed as sat/kwu.
        Ok(FeeRate::from_sat_per_kwu(
            ((sat_vb as f64) * 250.0).ceil() as u64
        ))
    }

    /// Current fee rates in sat/vB for (next block, ~1 hour, no rush), from
    /// this account's chain server.
    pub async fn fee_rates(&self) -> Result<(f32, f32, f32)> {
        let est = self.chain.fee_estimates().await?;
        let at = |t| {
            esplora_client::convert_fee_rate(t, est.clone())
                .unwrap_or(1.0)
                .max(1.0)
        };
        Ok((at(1), at(6), at(144)))
    }

    fn signatures_needed(&self) -> u8 {
        match &self.custody {
            Custody::Hot => 0,
            Custody::Hardware { .. } | Custody::WatchOnly => 1,
            Custody::Multisig {
                threshold,
                local_signers,
                ..
            } => threshold.saturating_sub(*local_signers),
            Custody::Mint { .. } => 1,
        }
    }

    fn sign_locally(&self, psbt: &mut Psbt) -> Result<()> {
        if let Some(xprv) = &self.signer {
            let secp = bdk_wallet::bitcoin::secp256k1::Secp256k1::new();
            // Partial success is normal for multisig: we only sign our inputs' keys.
            let _ = psbt.sign(xprv, &secp);
        }
        Ok(())
    }

    /// Sign a PSBT with this account's own key, when it has one (a vault
    /// whose phone key is here). Returns the PSBT, unchanged when there is
    /// no key here or it isn't one of the transaction's.
    pub fn sign_own(&self, psbt_base64: &str) -> Result<String> {
        let mut psbt = Self::psbt_from_b64(psbt_base64)?;
        self.sign_locally(&mut psbt)?;
        Ok(psbt.to_string())
    }

    /// An inheritance vault's timer in blocks; `None` for any other account.
    pub fn timer_blocks(&self) -> Option<u16> {
        self.timer
    }

    /// Where an inheritance vault's timer stands, as far as this device
    /// has read the chain.
    pub async fn timer_status(&self) -> Option<inherit::TimerStatus> {
        let blocks = self.timer?;
        Some(inherit::status(&self.inner.lock().await.wallet, blocks))
    }

    /// The heir's claim: everything that has unlocked, to `to`, signed by
    /// the heir's key on this device alone. Refused while nothing has
    /// unlocked, and on a device that doesn't hold the heir's key.
    pub async fn prepare_claim(&self, to: &str, fee: FeePriority) -> Result<SendQuote> {
        let blocks = self.timer.ok_or_else(|| Error::Unsupported("do this: it isn't an inheritance vault".into()))?;
        let to = Address::from_str(to.trim())
            .map_err(|e| Error::Invalid(format!("That isn't a bitcoin address: {e}")))?
            .require_network(self.network.to_bitcoin())
            .map_err(|_| Error::Network("that address is for a different network".into()))?;
        let fee_rate = self.fee_rate(fee).await?;
        let mut inner = self.inner.lock().await;
        let (mut psbt, out) = inherit::build_claim(&mut inner.wallet, blocks, &to, fee_rate)?;
        drop(inner);
        self.sign_locally(&mut psbt)?;
        if !inherit::signed_alone(&psbt) {
            return Err(Error::Invalid(
                "Only the heir's key can move funds this way, and it isn't on this device".into(),
            ));
        }
        let fee_sat = psbt.fee().map_err(err)?.to_sat();
        Ok(SendQuote {
            account: self.id.clone(),
            method: Method::BitcoinAddress,
            amount_sat: out,
            fee_sat,
            handle: encode_handle(&psbt, None),
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: vec![],
        })
    }

    /// The owner's reset: coins whose timer has `within` blocks or fewer
    /// left (all confirmed coins for `None`) move to a fresh address of
    /// this vault, which starts their timer again. An everyday spend: it
    /// needs the second signature like any other.
    pub async fn prepare_reset(&self, within: Option<u32>, fee: FeePriority) -> Result<SendQuote> {
        let blocks = self.timer.ok_or_else(|| Error::Unsupported("do this: it isn't an inheritance vault".into()))?;
        let fee_rate = self.fee_rate(fee).await?;
        let mut inner = self.inner.lock().await;
        let (psbt, out) = inherit::build_reset(&mut inner.wallet, blocks, within, fee_rate)?;
        let Inner { wallet, conn, .. } = &mut *inner;
        wallet.persist(conn).map_err(|e| Error::Storage(e.to_string()))?;
        drop(inner);
        self.quote(psbt, out, vec![], None)
    }

    /// The quote handle: the PSBT, plus the payjoin URI when we'll try payjoin.
    fn decode_handle(handle: &str) -> Result<(Psbt, Option<String>)> {
        match handle.split_once('\n') {
            Some((psbt, uri)) => Ok((Self::psbt_from_b64(psbt)?, Some(uri.to_string()))),
            None => Ok((Self::psbt_from_b64(handle)?, None)),
        }
    }

    fn psbt_from_b64(s: &str) -> Result<Psbt> {
        Psbt::from_str(s.trim()).map_err(|e| err(format!("invalid PSBT: {e}")))
    }

    /// Wrap a built PSBT as a quote. Accounts that need outside signatures
    /// get `needs_signature`, with our own signature already added.
    fn quote(
        &self,
        mut psbt: Psbt,
        amount_sat: u64,
        notes: Vec<String>,
        payjoin_uri: Option<&str>,
    ) -> Result<SendQuote> {
        let fee_sat = psbt.fee().map_err(err)?.to_sat();
        let needed = self.signatures_needed();
        let needs_signature = if needed > 0 {
            // Multisig: add our own signature first so the PSBT shown to the
            // user only needs the remaining cosigners.
            self.sign_locally(&mut psbt)?;
            Some(UnsignedPsbt {
                psbt_base64: psbt.to_string(),
                signatures_needed: needed,
            })
        } else {
            None
        };
        Ok(SendQuote {
            account: self.id.clone(),
            method: Method::BitcoinAddress,
            amount_sat,
            fee_sat,
            handle: encode_handle(&psbt, payjoin_uri),
            needs_signature,
            private: false,
            payjoin: payjoin_uri.is_some(),
            notes,
            parts: vec![],
        })
    }

    /// Merge outside signatures, add ours and finalize. Returns the
    /// finalized PSBT and the same PSBT just before finalizing.
    async fn sign_and_finalize(
        &self,
        mut psbt: Psbt,
        signed_psbt: Option<String>,
    ) -> Result<(Psbt, Psbt)> {
        if let Some(signed) = signed_psbt {
            let other = Self::psbt_from_b64(&signed)?;
            if other.unsigned_tx.compute_txid() != psbt.unsigned_tx.compute_txid() {
                return Err(err("the signed PSBT is for a different transaction"));
            }
            psbt.combine(other).map_err(err)?;
        }
        self.sign_locally(&mut psbt)?;
        // An inheritance vault's everyday spend must never be completed
        // the heir-alone way (see `inherit::drop_alone_signatures`).
        if let Some(blocks) = self.timer {
            inherit::drop_alone_signatures(&mut psbt, blocks);
        }
        let unfinalized = psbt.clone();
        let inner = self.inner.lock().await;
        // Coins received by silent payment have keys only this code can
        // make: sign and complete those inputs here; the wallet does the rest.
        if let Some(watch) = &self.silent {
            silent::sign_inputs(&watch.keys, &inner.silent.coins, &mut psbt)?;
        }
        let finalized = inner
            .wallet
            .finalize_psbt(&mut psbt, SignOptions::default())
            .map_err(err)?;
        if !finalized {
            return Err(Error::Unsupported(
                "send yet – signatures are still missing".into(),
            ));
        }
        Ok((psbt, unfinalized))
    }
}

/// Add a transaction we just broadcast to the wallet. Anything it replaces
/// (an RBF speed-up or cancel) drops out of the history and balance.
fn record_tx(wallet: &mut Wallet, tx: bdk_wallet::bitcoin::Transaction) {
    let txid = tx.compute_txid();
    let spends: std::collections::HashSet<_> = tx.input.iter().map(|i| i.previous_output).collect();
    let mut latest = 0;
    let replaced: Vec<_> = wallet
        .transactions()
        .filter(|t| t.tx_node.txid != txid)
        .filter(|t| {
            t.tx_node
                .tx
                .input
                .iter()
                .any(|i| spends.contains(&i.previous_output))
        })
        .filter_map(|t| match t.chain_position {
            ChainPosition::Unconfirmed {
                first_seen,
                last_seen,
            } => {
                latest = latest.max(last_seen.or(first_seen).unwrap_or(0));
                Some(t.tx_node.txid)
            }
            ChainPosition::Confirmed { .. } => None,
        })
        .collect();
    // Newer than whatever it replaces, so it wins BDK's conflict resolution
    // even within the same second.
    let seen = now().max(latest + 1);
    wallet.apply_evicted_txs(replaced.into_iter().map(|t| (t, seen)));
    wallet.apply_unconfirmed_txs([(tx, seen)]);
}

/// The coins picked by hand for coin control, checked to be ours and unspent.
fn chosen_coins(wallet: &Wallet, coins: &[String]) -> Result<Vec<bdk_wallet::LocalOutput>> {
    if coins.is_empty() {
        return Err(Error::Invalid("Choose at least one coin to spend".into()));
    }
    let mut out: Vec<bdk_wallet::LocalOutput> = Vec::with_capacity(coins.len());
    for c in coins {
        let op = labels::parse_outpoint(c)?;
        if out.iter().any(|u| u.outpoint == op) {
            continue;
        }
        let utxo = wallet
            .list_unspent()
            .find(|u| u.outpoint == op)
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "Coin {op} isn't available in this account. It may already be spent"
                ))
            })?;
        out.push(utxo);
    }
    Ok(out)
}

#[async_trait]
impl Rail for OnchainAccount {
    fn id(&self) -> &AccountId {
        &self.id
    }

    fn kind(&self) -> RailKind {
        RailKind::Onchain
    }

    async fn info(&self) -> Result<AccountInfo> {
        let inner = self.inner.lock().await;
        let b = inner.wallet.balance();
        // Coins received by silent payment are part of the same balance.
        // (Nothing here for an account that never had the feature on.)
        let fx = silent_effects(&inner.silent);
        let (silent_confirmed, silent_pending) = inner.silent.unspent().fold((0u64, 0u64), |(c, p), coin| {
            // Like the wallet's own: confirmed, or our own unconfirmed change.
            if coin.height > 0 || coin.change { (c + coin.value_sat, p) } else { (c, p + coin.value_sat) }
        });
        // Pending outgoing = unconfirmed txs where we're net senders.
        let mut pending_out: u64 = inner
            .wallet
            .transactions()
            .filter(|t| matches!(t.chain_position, ChainPosition::Unconfirmed { .. }))
            .map(|t| {
                let (sent, received) = inner.wallet.sent_and_received(&t.tx_node.tx);
                let (s_in, s_out) = fx.get(&t.tx_node.txid).copied().unwrap_or((0, 0));
                (sent.to_sat() + s_in).saturating_sub(received.to_sat() + s_out)
            })
            .sum();
        // ... and spends of such coins the wallet itself holds no part of.
        for c in inner.silent.coins.iter().filter(|c| c.spent_height == 0) {
            if let Some(t) = c.spent_by {
                if inner.wallet.get_tx(t).is_none() {
                    pending_out += c.value_sat;
                }
            }
        }
        Ok(AccountInfo {
            id: self.id.clone(),
            name: self.name.read().unwrap_or_else(|e| e.into_inner()).clone(),
            rail: RailKind::Onchain,
            custody: self.custody.clone(),
            balance: Balance {
                confirmed: (b.confirmed + b.trusted_pending).to_sat() + silent_confirmed,
                pending_in: (b.untrusted_pending + b.immature).to_sat() + silent_pending,
                pending_out,
            },
            receives: vec![Method::BitcoinAddress],
            pays: if matches!(self.custody, Custody::WatchOnly) {
                vec![]
            } else if self.silent.is_some() {
                // A hot account of this device's phrase holds every key of
                // every coin it spends, which is what paying a reusable
                // (silent payment) address takes.
                vec![Method::BitcoinAddress, Method::SilentPayment]
            } else {
                vec![Method::BitcoinAddress]
            },
            group: self.group.clone(),
            account_index: self.account_index,
            scanning: !inner.scanned,
            scan_error: if inner.scanned {
                None
            } else {
                self.net.last_error()
            },
            scan_status: if inner.scanned {
                None
            } else {
                self.net.status()
            },
        })
    }

    fn set_name(&self, name: &str) -> Result<()> {
        *self.name.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
        Ok(())
    }

    /// Never waits for long work: an account's first full scan and the
    /// periodic wide sync run in the background (see [`net`]) and report
    /// through the change hook when done. Otherwise a light sync, here.
    async fn sync(&self) -> Result<()> {
        self.silent_ensure().await;
        let (scanned, wide_due) = {
            let inner = self.inner.lock().await;
            (
                inner.scanned,
                inner
                    .last_wide_sync
                    .is_none_or(|t| t.elapsed() >= WIDE_SYNC_EVERY),
            )
        };
        if !scanned {
            net::start(net::Job::FirstScan, &self.inner, &self.net);
            return Ok(());
        }
        // A wide sync covers everything a light one would. While it's only
        // queued behind other accounts' jobs, keep doing light syncs.
        if wide_due && net::start(net::Job::Wide, &self.inner, &self.net) && self.net.active() {
            return Ok(());
        }
        self.light_sync().await
    }

    /// One request for the address on screen: anything new (even
    /// still in the mempool) goes straight into the wallet as unconfirmed.
    /// The next full sync adds confirmations.
    async fn check_incoming(&self, watch_id: &str) -> Result<bool> {
        let address = Address::from_str(
            watch_id
                .trim_start_matches("bitcoin:")
                .split('?')
                .next()
                .unwrap_or(""),
        )
        .map_err(err)?
        .require_network(self.network.to_bitcoin())
        .map_err(|_| Error::Network("that address is for a different network".into()))?;
        let spk = address.script_pubkey();
        let seen = {
            let _permit = self.net.lanes.quick.acquire().await.map_err(err)?;
            self.chain.script_txids(&spk).await?
        };
        self.apply_txids(seen).await
    }

    async fn receive(&self, req: ReceiveRequest) -> Result<ReceiveTarget> {
        if req.method != Method::BitcoinAddress {
            return Err(Error::Unsupported(format!(
                "receive via {:?} on-chain",
                req.method
            )));
        }
        // A new account's first address may have been used already: wait
        // (briefly) for the scan to find out.
        net::wait_for_receive_scan(&self.inner, &self.net, RECEIVE_WAIT).await;
        let info = {
            let mut inner = self.inner.lock().await;
            let Inner {
                wallet,
                conn,
                labels,
                ..
            } = &mut *inner;
            // Reuse the first unused address so repeated taps don't burn the gap limit.
            let info = wallet.next_unused_address(KeychainKind::External);
            wallet
                .persist(conn)
                .map_err(|e| Error::Storage(e.to_string()))?;
            // The description becomes the address's label (not part of the URI).
            if let Some(label) = labels::clean(req.description.clone()) {
                labels.set(LabelKind::Address, &info.address.to_string(), Some(label))?;
            }
            info
        };

        // Payjoin receive (opt-in, hot only). Falls back to a plain request.
        if let Some(pj_uri) = self
            .payjoin_receive_uri(&info.address, req.amount_sat)
            .await
        {
            return Ok(ReceiveTarget {
                method: Method::BitcoinAddress,
                request: pj_uri,
                amount_sat: req.amount_sat,
                fee_sat: None,
                expires_at: None,
                watch_id: Some(info.address.to_string()),
                via: None,
            });
        }

        let mut uri = format!("bitcoin:{}", info.address.to_string().to_uppercase());
        if let Some(sats) = req.amount_sat {
            uri.push_str(&format!("?amount={}", Amount::from_sat(sats).to_btc()));
        }
        Ok(ReceiveTarget {
            method: Method::BitcoinAddress,
            request: if req.amount_sat.is_some() {
                uri
            } else {
                info.address.to_string()
            },
            amount_sat: req.amount_sat,
            fee_sat: None,
            expires_at: None,
            watch_id: Some(info.address.to_string()),
            via: None,
        })
    }

    async fn prepare_send(&self, req: SendRequest) -> Result<SendQuote> {
        // Someone's reusable (silent payment) address: only an account that
        // holds the key of every coin it spends can pay one. The real output
        // is worked out from the coins once they are chosen, so the
        // transaction is first built to a stand-in of the same size.
        let silent_to = match &req.destination {
            PaymentRequest::SilentPayment { address } if self.silent.is_some() => {
                Some((address.clone(), silent::decode_address(address, self.network.to_bitcoin())?))
            }
            _ => None,
        };
        let (no_amount, no_payjoin) = (None, None);
        let (address, req_amount, payjoin_uri) = match (&req.destination, &silent_to) {
            (PaymentRequest::BitcoinAddress { address, amount_sat, payjoin, .. }, _) => {
                if matches!(self.custody, Custody::WatchOnly) {
                    return Err(Error::Unsupported("spend from a watch-only account".into()));
                }
                let address = Address::from_str(address)
                    .map_err(err)?
                    .require_network(self.network.to_bitcoin())
                    .map_err(|_| Error::Network("that address is for a different network".into()))?;
                (address, amount_sat, payjoin)
            }
            (_, Some((sp, _))) => {
                use bdk_wallet::bitcoin::hashes::{sha256, Hash};
                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let stand_in = sha256::Hash::hash(format!("sessions/stand-in/{sp}/{n}/{}", now()).as_bytes());
                let program = bdk_wallet::bitcoin::WitnessProgram::new(bdk_wallet::bitcoin::WitnessVersion::V1, stand_in.as_byte_array()).map_err(err)?;
                let script = ScriptBuf::new_witness_program(&program);
                let address = Address::from_script(&script, self.network.to_bitcoin()).map_err(err)?;
                (address, &no_amount, &no_payjoin)
            }
            _ => {
                return Err(Error::Unsupported(
                    "pay that from an on-chain account".into(),
                ))
            }
        };
        let fee_rate = self.fee_rate(req.fee).await?;

        let mut inner = self.inner.lock().await;
        let Inner {
            wallet,
            conn,
            labels,
            pending,
            silent,
            silent_quotes,
            ..
        } = &mut *inner;
        // Coins received by silent payment are spendable like any others,
        // but the wallet database doesn't know them: they are handed to the
        // transaction builder one by one. Everything silent-payment below
        // is empty, and does nothing, for an account that holds none.
        // (Private mode's layout isn't made for a reusable address.)
        let private_wanted = req.style == SpendStyle::Private && silent_to.is_none();
        // Picked by hand (coin control), split from the wallet's own.
        let mut silent_chosen: Vec<silent::Coin> = Vec::new();
        let own_names: Option<Vec<String>> = req.coins.as_ref().map(|coins| {
            coins
                .iter()
                .filter(|name| {
                    let found = labels::parse_outpoint(name)
                        .ok()
                        .and_then(|op| silent.unspent().find(|c| c.outpoint == op));
                    match found {
                        Some(c) => {
                            if !silent_chosen.iter().any(|x| x.outpoint == c.outpoint) {
                                silent_chosen.push(c.clone());
                            }
                            false
                        }
                        None => true,
                    }
                })
                .cloned()
                .collect()
        });
        // Free to be picked automatically: unspent and not frozen,
        // confirmed ones first, then the largest.
        let mut silent_free: Vec<silent::Coin> = match (&req.coins, private_wanted) {
            (None, false) => silent
                .unspent()
                .filter(|c| !labels.is_frozen(&c.outpoint))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        silent_free.sort_by_key(|c| (c.height == 0, std::cmp::Reverse(c.value_sat)));
        // Coin control: exactly these coins, frozen or not.
        let chosen = match &own_names {
            Some(names) if names.is_empty() && !silent_chosen.is_empty() => Some(Vec::new()),
            Some(names) => Some(chosen_coins(wallet, names)?),
            None => None,
        };
        let frozen: Vec<OutPoint> = labels.frozen().iter().copied().collect();
        // Unconfirmed incoming coins are spendable too (0-conf). Frozen ones
        // aren't picked automatically.
        let silent_sat: u64 = silent_chosen.iter().chain(&silent_free).map(|c| c.value_sat).sum();
        let available = silent_sat + match &chosen {
            Some(coins) => coins.iter().map(|u| u.txout.value.to_sat()).sum::<u64>(),
            None => {
                let bal = wallet.balance();
                let frozen_sat: u64 = wallet
                    .list_unspent()
                    .filter(|u| labels.is_frozen(&u.outpoint))
                    .map(|u| u.txout.value.to_sat())
                    .sum();
                (bal.trusted_spendable() + bal.untrusted_pending)
                    .to_sat()
                    .saturating_sub(frozen_sat)
            }
        };

        // Payjoin (sender): hot wallets only, and not when sending
        // everything (the receiver adds to the transaction).
        let payjoin = payjoin_uri.is_some()
            && matches!(self.custody, Custody::Hot)
            && !req.send_max;
        let private = private_wanted;
        // An inheritance vault's everyday spends say so (see `inherit`);
        // empty, and so nothing, for every other account.
        let ways = inherit::paths(wallet, inherit::Way::Everyday);
        // Private: payjoin when the recipient offers it, else the
        // coinjoin-style layout (payjoin's receiver rebuilds it anyway).
        let decoy = private && !payjoin;
        let mut notes = Vec::new();
        let psbt = if decoy {
            if !silent_chosen.is_empty() {
                return Err(Error::Invalid("Private mode can't spend coins received at your reusable address yet. Use Efficient, or leave those coins out".into()));
            }
            if req.send_max {
                return Err(Error::Invalid("Private mode can't send the whole balance, since the decoy needs a matching amount. Use Efficient".into()));
            }
            let amount = req
                .amount_sat
                .or(*req_amount)
                .ok_or(Error::AmountRequired)?;
            let utxos = match &chosen {
                Some(coins) => coins.clone(),
                None => privacy::spendable(wallet, labels.frozen()),
            };
            let preferred = privacy::settled(&utxos);
            let input_weight = privacy::input_weight(wallet)?;
            let fresh = [
                wallet
                    .reveal_next_address(KeychainKind::Internal)
                    .script_pubkey(),
                wallet
                    .reveal_next_address(KeychainKind::Internal)
                    .script_pubkey(),
                wallet
                    .reveal_next_address(KeychainKind::Internal)
                    .script_pubkey(),
            ];
            let dest = address.script_pubkey();
            // Confirmed coins and our own change first; fall back to also
            // using unconfirmed incoming coins. Chosen coins are used as given.
            let plan = match chosen {
                Some(_) => privacy::plan(&utxos, input_weight, &dest, amount, fee_rate, fresh)?,
                None => match privacy::plan(
                    &preferred,
                    input_weight,
                    &dest,
                    amount,
                    fee_rate,
                    fresh.clone(),
                ) {
                    Ok(p) => p,
                    Err(_) => privacy::plan(&utxos, input_weight, &dest, amount, fee_rate, fresh)?,
                },
            };
            notes.extend(plan.notes);
            let mut b = wallet.build_tx();
            inherit::apply(&mut b, &ways);
            b.add_utxos(&plan.inputs).map_err(err)?;
            b.manually_selected_only();
            for (spk, value) in plan.outputs {
                b.add_recipient(spk, Amount::from_sat(value));
            }
            b.fee_absolute(Amount::from_sat(plan.fee));
            b.finish().map_err(err)?
        } else {
            let amount = if req.send_max {
                None
            } else {
                Some(
                    req.amount_sat
                        .or(*req_amount)
                        .ok_or(Error::AmountRequired)?,
                )
            };
            if let Some(coins) = &chosen {
                let ops: Vec<OutPoint> = coins.iter().map(|u| u.outpoint).collect();
                let mut b = wallet.build_tx();
            inherit::apply(&mut b, &ways);
                b.fee_rate(fee_rate);
                b.add_utxos(&ops).map_err(err)?;
                for c in &silent_chosen {
                    b.add_foreign_utxo_with_sequence(c.outpoint, c.psbt_input(), silent::SPEND_WEIGHT, silent::SEQUENCE)
                        .map_err(err)?;
                }
                b.manually_selected_only();
                match amount {
                    // Everything in the chosen coins, minus the fee.
                    None => {
                        b.drain_to(address.script_pubkey());
                    }
                    Some(sats) => {
                        b.add_recipient(address.script_pubkey(), Amount::from_sat(sats));
                    }
                }
                b.finish().map_err(|e| match e {
                    bdk_wallet::error::CreateTxError::CoinSelection(_) => {
                        Error::Invalid(match amount {
                            Some(sats) => format!(
                                "The chosen coins ({available} sats) don't cover {sats} sats plus the network fee. Choose more coins"
                            ),
                            None => format!(
                                "The chosen coins ({available} sats) don't cover the network fee"
                            ),
                        })
                    }
                    other => err(other),
                })?
            } else {
                // Unconfirmed incoming coins (not our own change) are held
                // back on the first try, so they're only used when needed.
                let unsettled: Vec<_> = wallet
                    .list_unspent()
                    .filter(|u| {
                        !u.chain_position.is_confirmed()
                            && u.keychain == KeychainKind::External
                            && !labels.is_frozen(&u.outpoint)
                    })
                    .map(|u| u.outpoint)
                    .collect();
                let tiers: &[bool] = match (amount, unsettled.is_empty()) {
                    (Some(_), false) => &[true, false],
                    _ => &[false],
                };
                let mut result = None;
                for &hold_back in tiers {
                    let mut b = wallet.build_tx();
            inherit::apply(&mut b, &ways);
                    b.fee_rate(fee_rate);
                    let mut skip = frozen.clone();
                    if hold_back {
                        skip.extend(unsettled.iter().copied());
                    }
                    if !skip.is_empty() {
                        b.unspendable(skip);
                    }
                    match amount {
                        None => {
                            // Everything: those received by silent payment too.
                            for c in &silent_free {
                                b.add_foreign_utxo_with_sequence(c.outpoint, c.psbt_input(), silent::SPEND_WEIGHT, silent::SEQUENCE)
                                    .map_err(err)?;
                            }
                            b.drain_wallet().drain_to(address.script_pubkey());
                        }
                        Some(sats) => {
                            b.add_recipient(address.script_pubkey(), Amount::from_sat(sats));
                        }
                    }
                    result = Some(b.finish());
                    if matches!(result, Some(Ok(_))) {
                        break;
                    }
                }
                // The wallet's own coins don't cover it: add coins received
                // by silent payment, one more each try, until they do.
                if let (Some(sats), Some(Err(bdk_wallet::error::CreateTxError::CoinSelection(_)))) = (amount, &result) {
                    for n in 1..=silent_free.len() {
                        let mut b = wallet.build_tx();
            inherit::apply(&mut b, &ways);
                        b.fee_rate(fee_rate);
                        if !frozen.is_empty() {
                            b.unspendable(frozen.clone());
                        }
                        for c in &silent_free[..n] {
                            b.add_foreign_utxo_with_sequence(c.outpoint, c.psbt_input(), silent::SPEND_WEIGHT, silent::SEQUENCE)
                                .map_err(err)?;
                        }
                        b.add_recipient(address.script_pubkey(), Amount::from_sat(sats));
                        result = Some(b.finish());
                        if matches!(result, Some(Ok(_))) {
                            break;
                        }
                    }
                }
                result.expect("at least one attempt").map_err(|e| match e {
                    bdk_wallet::error::CreateTxError::CoinSelection(_) => match amount {
                        Some(needed) => Error::InsufficientFunds { needed, available },
                        None => Error::Invalid(format!(
                            "This account's {available} sats don't cover the network fee"
                        )),
                    },
                    other => err(other),
                })?
            }
        };
        // A reusable address: now that the coins are chosen, put the real
        // output where the stand-in is. Nothing is signed yet.
        let mut psbt = psbt;
        let mut paid_script = address.script_pubkey();
        if let Some((sp, to)) = &silent_to {
            let real = self.silent_pay_script(&psbt, silent, to)?;
            let mut swapped = 0;
            for o in psbt.unsigned_tx.output.iter_mut().filter(|o| o.script_pubkey == paid_script) {
                o.script_pubkey = real.clone();
                swapped += 1;
            }
            if swapped != 1 {
                return Err(Error::Invalid("Silent payments: the payment's output went missing".into()));
            }
            paid_script = real.clone();
            if silent_quotes.len() >= 64 {
                silent_quotes.clear();
            }
            silent_quotes.insert(psbt.unsigned_tx.compute_txid(), (sp.clone(), real));
            if req.style == SpendStyle::Private {
                notes.push("Private mode isn't available when paying a reusable address, so this goes as a normal payment. The recipient's address on the chain is new and unlinkable either way.".into());
            }
        }
        // Label the transaction once it's broadcast.
        if let Some(note) = labels::clean(req.note.clone()) {
            pending.remember(psbt.unsigned_tx.compute_txid(), note);
        }

        // No payjoin with coins received by silent payment (the recipient
        // would rebuild a transaction only this code can sign).
        let uses_silent = psbt
            .unsigned_tx
            .input
            .iter()
            .any(|i| silent.coin(&i.previous_output).is_some());
        if uses_silent && payjoin && private {
            notes.push("Private mode isn't available with coins from your reusable address, so this goes as a normal payment.".into());
        }
        let private = private && !(uses_silent && payjoin);
        let payjoin = payjoin && !uses_silent;
        if payjoin && private {
            notes.push("Private: a payjoin with the recipient, so the coins in it don't all look like yours. If they don't answer, it goes as a normal payment.".into());
        } else if payjoin {
            notes.push("The recipient supports payjoin. The wallet will try it first and send this transaction if they don't respond.".into());
        }

        // Persist so the change address we just used isn't handed out again.
        wallet
            .persist(conn)
            .map_err(|e| Error::Storage(e.to_string()))?;

        let spk = paid_script;
        let amount_sat: u64 = psbt
            .unsigned_tx
            .output
            .iter()
            .filter(|o| o.script_pubkey == spk)
            .map(|o| o.value.to_sat())
            .sum();

        let mut quote = self.quote(
            psbt,
            amount_sat,
            notes,
            payjoin_uri.as_deref().filter(|_| payjoin),
        )?;
        quote.private = private;
        if silent_to.is_some() {
            quote.method = Method::SilentPayment;
        }
        Ok(quote)
    }

    async fn send(&self, quote: SendQuote, signed_psbt: Option<String>) -> Result<Payment> {
        let (psbt, payjoin_uri) = Self::decode_handle(&quote.handle)?;
        let quoted_txid = psbt.unsigned_tx.compute_txid();
        let payjoin_uri =
            payjoin_uri.filter(|_| signed_psbt.is_none() && matches!(self.custody, Custody::Hot));
        let (psbt, unfinalized) = self.sign_and_finalize(psbt, signed_psbt).await?;
        let original = psbt.clone().extract_tx().map_err(err)?;

        // Payjoin first; any problem means the Original goes out instead.
        let (tx, used_payjoin, extra_fee) = match &payjoin_uri {
            Some(uri) => {
                let choice = self
                    .payjoin_or_original(&psbt, &unfinalized, uri, self.pj.http.as_ref())
                    .await;
                if choice.payjoin {
                    match self.broadcast_idempotent(&choice.tx).await {
                        Ok(()) => (choice.tx, true, choice.extra_fee_sat),
                        Err(e) => {
                            tracing::info!("payjoin broadcast failed ({e}); sending the original");
                            self.broadcast_idempotent(&original).await?;
                            (original, false, 0)
                        }
                    }
                } else {
                    self.broadcast_idempotent(&original).await?;
                    (original, false, 0)
                }
            }
            None => {
                self.chain.broadcast(&original).await?;
                (original, false, 0)
            }
        };
        if payjoin_uri.is_some() {
            tracing::info!(
                "on-chain send {} {}",
                tx.compute_txid(),
                if used_payjoin {
                    "used payjoin"
                } else {
                    "fell back to a normal transaction"
                }
            );
        }

        let label = self.record_broadcast(quoted_txid, &tx).await?;

        Ok(Payment {
            id: tx.compute_txid().to_string(),
            account: self.id.clone(),
            direction: Direction::Outgoing,
            amount_sat: quote.amount_sat,
            fee_sat: quote.fee_sat + extra_fee,
            status: PaymentStatus::Pending,
            method: Method::BitcoinAddress,
            timestamp: now(),
            description: label.or(match (payjoin_uri.is_some(), used_payjoin) {
                (_, true) => Some(payjoin::DESCRIPTION_PAYJOIN.into()),
                (true, false) => Some(payjoin::DESCRIPTION_FALLBACK.into()),
                _ => None,
            }),
            token: None,
        })
    }

    async fn tx_details(&self, txid: &str) -> Result<TxDetails> {
        self.details(txid).await
    }

    async fn prepare_bump(
        &self,
        txid: &str,
        action: BumpAction,
        fee: FeePriority,
    ) -> Result<SendQuote> {
        self.bump(txid, action, fee).await
    }

    async fn payments(&self, limit: usize) -> Result<Vec<Payment>> {
        let inner = self.inner.lock().await;
        let w = &inner.wallet;
        // Coins received by silent payment aren't the wallet database's, so
        // what they add to or take from each transaction is counted here.
        let fx = silent_effects(&inner.silent);
        let mut out: Vec<Payment> = w
            .transactions()
            .map(|t| {
                let tx = &t.tx_node.tx;
                let (sent, received) = w.sent_and_received(tx);
                let fee = w.calculate_fee(tx).map(|a| a.to_sat()).unwrap_or(0);
                let (s_in, s_out) = fx.get(&t.tx_node.txid).copied().unwrap_or((0, 0));
                let (sent, received) = (sent.to_sat() + s_in, received.to_sat() + s_out);
                let (direction, amount) = if sent > received {
                    (
                        Direction::Outgoing,
                        sent - received - fee.min(sent - received),
                    )
                } else {
                    (Direction::Incoming, received - sent)
                };
                let (status, timestamp) = match &t.chain_position {
                    ChainPosition::Confirmed { anchor, .. } => {
                        (PaymentStatus::Complete, anchor.confirmation_time)
                    }
                    ChainPosition::Unconfirmed {
                        first_seen,
                        last_seen,
                    } => (
                        PaymentStatus::Pending,
                        first_seen.or(*last_seen).unwrap_or_else(now),
                    ),
                };
                Payment {
                    id: t.tx_node.txid.to_string(),
                    account: self.id.clone(),
                    direction,
                    amount_sat: amount,
                    fee_sat: if direction == Direction::Outgoing {
                        fee
                    } else {
                        0
                    },
                    status,
                    method: if s_out > 0 && direction == Direction::Incoming {
                        Method::SilentPayment
                    } else {
                        Method::BitcoinAddress
                    },
                    timestamp,
                    description: self.activity_label(&inner, tx, direction),
                    token: None,
                }
            })
            .collect();
        // Transactions the wallet database holds no part of: a silent
        // payment received, or one spent with nothing coming back.
        for (txid, (s_in, s_out)) in &fx {
            if w.get_tx(*txid).is_some() {
                continue;
            }
            let label = inner.labels.tx(txid).map(str::to_string);
            if s_out > s_in {
                let Some(coin) = inner.silent.coins.iter().find(|c| c.outpoint.txid == *txid) else {
                    continue;
                };
                out.push(Payment {
                    id: txid.to_string(),
                    account: self.id.clone(),
                    direction: Direction::Incoming,
                    amount_sat: s_out - s_in,
                    fee_sat: 0,
                    status: if coin.height > 0 { PaymentStatus::Complete } else { PaymentStatus::Pending },
                    method: Method::SilentPayment,
                    timestamp: coin.time,
                    description: label,
                    token: None,
                });
            } else {
                let sent = inner.silent.sent.iter().find(|s| s.txid == *txid);
                let fee = sent.map(|s| s.fee_sat).unwrap_or(0);
                let confirmed = inner.silent.coins.iter().any(|c| c.spent_by == Some(*txid) && c.spent_height > 0);
                out.push(Payment {
                    id: txid.to_string(),
                    account: self.id.clone(),
                    direction: Direction::Outgoing,
                    amount_sat: (s_in - s_out).saturating_sub(fee),
                    fee_sat: fee,
                    status: if confirmed { PaymentStatus::Complete } else { PaymentStatus::Pending },
                    method: Method::BitcoinAddress,
                    timestamp: sent.map(|s| s.time).unwrap_or_else(now),
                    description: label,
                    token: None,
                });
            }
        }
        out.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        out.truncate(limit);
        Ok(out)
    }

    async fn list_utxos(&self) -> Result<Vec<Utxo>> {
        let inner = self.inner.lock().await;
        let w = &inner.wallet;
        let tip = w.latest_checkpoint().height();
        let net = self.network.to_bitcoin();
        // (unconfirmed?, height or first seen): larger is newer.
        let mut rows: Vec<((bool, u64), Utxo)> = w
            .list_unspent()
            .map(|u| {
                let address = Address::from_script(&u.txout.script_pubkey, net)
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                let (confirmations, key) = match &u.chain_position {
                    ChainPosition::Confirmed { anchor, .. } => (
                        tip.saturating_sub(anchor.block_id.height).saturating_add(1),
                        (false, anchor.block_id.height as u64),
                    ),
                    ChainPosition::Unconfirmed {
                        first_seen,
                        last_seen,
                    } => (0, (true, first_seen.or(*last_seen).unwrap_or(u64::MAX))),
                };
                let utxo = Utxo {
                    outpoint: u.outpoint.to_string(),
                    txid: u.outpoint.txid.to_string(),
                    vout: u.outpoint.vout,
                    amount_sat: u.txout.value.to_sat(),
                    label: inner
                        .labels
                        .effective_output(&u.outpoint, Some(address.as_str())),
                    address,
                    confirmations,
                    frozen: inner.labels.is_frozen(&u.outpoint),
                    change: u.keychain == KeychainKind::Internal,
                    silent: false,
                };
                (key, utxo)
            })
            .collect();
        // Coins received by silent payment sit in the same list.
        rows.extend(inner.silent.unspent().map(|c| {
            let address = Address::from_script(&c.script, net)
                .map(|a| a.to_string())
                .unwrap_or_default();
            let (confirmations, key) = match c.height {
                0 => (0, (true, c.time)),
                h => (tip.saturating_sub(h).saturating_add(1).max(1), (false, h as u64)),
            };
            let utxo = Utxo {
                outpoint: c.outpoint.to_string(),
                txid: c.outpoint.txid.to_string(),
                vout: c.outpoint.vout,
                amount_sat: c.value_sat,
                label: inner.labels.effective_output(&c.outpoint, Some(address.as_str())),
                address,
                confirmations,
                frozen: inner.labels.is_frozen(&c.outpoint),
                change: c.change,
                silent: true,
            };
            (key, utxo)
        }));
        rows.sort_by(|(ka, a), (kb, b)| kb.cmp(ka).then_with(|| a.outpoint.cmp(&b.outpoint)));
        Ok(rows.into_iter().map(|(_, u)| u).collect())
    }

    async fn set_label(
        &self,
        kind: LabelKind,
        reference: &str,
        label: Option<String>,
    ) -> Result<()> {
        let reference = match kind {
            LabelKind::Address => Address::from_str(reference.trim())
                .map_err(|_| Error::Invalid("That isn't a bitcoin address".into()))?
                .require_network(self.network.to_bitcoin())
                .map_err(|_| Error::Network("that address is for a different network".into()))?
                .to_string(),
            LabelKind::Tx | LabelKind::Output => reference.trim().to_string(),
        };
        self.inner.lock().await.labels.set(kind, &reference, label)
    }

    async fn set_frozen(&self, outpoint: &str, frozen: bool) -> Result<()> {
        let op = labels::parse_outpoint(outpoint)?;
        let mut inner = self.inner.lock().await;
        if frozen && inner.wallet.get_utxo(op).is_none() && !inner.silent.unspent().any(|c| c.outpoint == op) {
            return Err(Error::Invalid("This account doesn't have that coin".into()));
        }
        inner.labels.set_frozen(op, frozen)
    }
}

impl Drop for OnchainAccount {
    fn drop(&mut self) {
        self.net.abort();
        if let Some(w) = &self.silent {
            w.stop();
        }
    }
}

/// What silent payments add to or take from a transaction of this account:
/// sats of such coins it spends and sats of such coins it makes.
fn silent_effects(store: &silent::Store) -> std::collections::HashMap<bdk_wallet::bitcoin::Txid, (u64, u64)> {
    let mut map: std::collections::HashMap<bdk_wallet::bitcoin::Txid, (u64, u64)> = Default::default();
    for c in &store.coins {
        map.entry(c.outpoint.txid).or_default().1 += c.value_sat;
        if let Some(t) = c.spent_by {
            map.entry(t).or_default().0 += c.value_sat;
        }
    }
    map
}

impl OnchainAccount {
    /// The output that pays `to` from exactly the coins `psbt` spends
    /// (BIP352: it is made from the spent coins' keys, so it is only right
    /// for this set of inputs). Every input must be a coin whose key this
    /// account holds: its own native segwit coins and coins received at its
    /// reusable address. Anything else is refused.
    fn silent_pay_script(&self, psbt: &Psbt, store: &silent::Store, to: &silent::Recipient) -> Result<ScriptBuf> {
        use bdk_wallet::bitcoin::secp256k1::Secp256k1;
        let unsupported = || Error::Unsupported("pay a reusable address with these coins".into());
        let (Some(watch), Some(master)) = (&self.silent, &self.signer) else {
            return Err(unsupported());
        };
        let secp = Secp256k1::new();
        let mut keys = Vec::with_capacity(psbt.inputs.len());
        for (txin, input) in psbt.unsigned_tx.input.iter().zip(&psbt.inputs) {
            if let Some(coin) = store.coin(&txin.previous_output) {
                let pair = silent::output_key(&watch.keys, &coin.tweak_bytes()?, &coin.x_only()?)?;
                keys.push(silent::InputKey { key: pair.secret_key(), taproot: true });
                continue;
            }
            let script = match (&input.witness_utxo, &input.non_witness_utxo) {
                (Some(o), _) => o.script_pubkey.clone(),
                (None, Some(tx)) => tx
                    .output
                    .get(txin.previous_output.vout as usize)
                    .map(|o| o.script_pubkey.clone())
                    .ok_or_else(unsupported)?,
                _ => return Err(unsupported()),
            };
            // The key that signs for it, found by its path and checked
            // against the coin's own address.
            let key = input
                .bip32_derivation
                .values()
                .filter_map(|(_, path)| master.derive_priv(&secp, path).ok())
                .map(|x| x.private_key)
                .find(|k| {
                    let public = bdk_wallet::bitcoin::CompressedPublicKey(k.public_key(&secp));
                    ScriptBuf::new_p2wpkh(&public.wpubkey_hash()) == script
                })
                .ok_or_else(unsupported)?;
            keys.push(silent::InputKey { key, taproot: false });
        }
        let outpoints: Vec<OutPoint> = psbt.unsigned_tx.input.iter().map(|i| i.previous_output).collect();
        let key = silent::pay_keys(&keys, &outpoints, std::slice::from_ref(to))?;
        Ok(silent::pay_script_for(key[0]))
    }

    /// Whether this account can receive silent payments at all: only the
    /// plain hot account of this device's phrase.
    pub fn silent_capable(&self) -> bool {
        self.silent.is_some()
    }

    /// The account's silent payments, for the app. `None`: not this kind of account.
    pub async fn silent_status(&self) -> Option<silent_watch::Status> {
        let watch = self.silent.as_ref()?;
        let inner = self.inner.lock().await;
        let s = &inner.silent;
        let (confirmed, pending) = s.balance();
        let phase = if s.on { watch.phase() } else { silent_watch::Phase::Off };
        use silent_watch::Phase;
        Some(silent_watch::Status {
            on: s.on,
            address: watch.keys.address(),
            server: watch.server().to_string(),
            phase: match &phase {
                Phase::Off => "off",
                Phase::Connecting => "connecting",
                Phase::Scanning(_) => "scanning",
                Phase::UpToDate => "ready",
                Phase::Failed(_) => "error",
            }
            .into(),
            percent: match &phase {
                Phase::Scanning(p) => Some((p / 10).min(99) as u8),
                _ => None,
            },
            error: match phase {
                Phase::Failed(e) => Some(e),
                _ => None,
            },
            start_height: s.start_height,
            scanned_to: s.scanned_to,
            coins: s.unspent().count(),
            balance_sat: confirmed + pending,
        })
    }

    /// Switch receiving silent payments on or off, and say where to scan
    /// (`server`: `None` keeps what it has; `Some("")` is the public server).
    /// `start_height` is only taken when none is known yet (a restored
    /// wallet brings its own). Off: the connection is dropped and nothing
    /// more is asked of any server; coins already received stay in the
    /// account and stay spendable.
    pub async fn silent_set(
        &self,
        on: bool,
        server: Option<&str>,
        start_height: Option<u32>,
    ) -> Result<silent_watch::Status> {
        let watch = self.silent.as_ref().ok_or_else(|| {
            Error::Unsupported("use silent payments with this kind of account".into())
        })?;
        let chosen = match server.map(str::trim) {
            None => None,
            Some("") => {
                if self.network != Network::Bitcoin {
                    return Err(Error::Invalid("There is no public scanning server for this network. Enter your own".into()));
                }
                Some((None, electrum::ServerUrl::parse(silent_watch::PUBLIC_SERVER)?))
            }
            Some(s) => {
                let url = electrum::ServerUrl::parse(s)?;
                Some((Some(url.to_string()), url))
            }
        };
        {
            let mut inner = self.inner.lock().await;
            let s = &mut inner.silent;
            let mut restart = s.on != on;
            if let Some((saved, url)) = chosen {
                if watch.server() != url {
                    watch.set_server(url);
                    restart = true;
                }
                s.server = saved;
            }
            if s.start_height == 0 {
                s.start_height = start_height.unwrap_or(0);
            }
            s.on = on;
            s.save()?;
            if restart {
                watch.stop();
            }
        }
        if on {
            watch.start(&self.inner, &self.net);
        }
        Ok(self.silent_status().await.expect("checked above"))
    }

    /// Look again from `height` (payments made before the wallet was first
    /// switched on here, e.g. to the same phrase in another wallet).
    pub async fn silent_rescan(&self, height: u32) -> Result<silent_watch::Status> {
        let watch = self.silent.as_ref().ok_or_else(|| {
            Error::Unsupported("use silent payments with this kind of account".into())
        })?;
        let on = {
            let mut inner = self.inner.lock().await;
            let s = &mut inner.silent;
            s.start_height = height.max(1);
            s.scanned_to = 0;
            s.save()?;
            watch.stop();
            s.on
        };
        if on {
            watch.start(&self.inner, &self.net);
        }
        Ok(self.silent_status().await.expect("checked above"))
    }

    /// Keep the silent payments watcher going while the feature is on.
    async fn silent_ensure(&self) {
        if let Some(watch) = &self.silent {
            if watch.running() {
                watch.nudge();
            } else if self.inner.lock().await.silent.on {
                watch.start(&self.inner, &self.net);
            }
        }
    }

    /// Call `hook` (with this account's id) whenever the balance or history
    /// changes because of something found on the network: a background
    /// scan or sync, a quick check or a pushed transaction.
    pub fn on_change(&self, hook: ChangeHook) {
        self.net.set_hook(hook);
    }

    /// The chain server this account talks to.
    pub fn chain(&self) -> &Backend {
        &self.chain
    }

    /// The server in use: the connected Electrum server (`None` before the
    /// first connection), or the Esplora URL.
    pub fn chain_in_use(&self) -> Option<String> {
        match &self.chain {
            Backend::Electrum(p, _) => p.conn().connected_to().map(|s| s.to_string()),
            Backend::Esplora { client, .. } => Some(client.url().to_string()),
        }
    }

    /// The history is still loading (first full scan not finished).
    pub async fn scanning(&self) -> bool {
        !self.inner.lock().await.scanned
    }

    /// Where new payments to this account are expected: up to `max`
    /// receive addresses that were handed out (revealed) but haven't been
    /// paid yet, oldest first, and then the next [`WATCH_AHEAD`] this device
    /// hasn't handed out: another device or app sharing the account (a linked
    /// phone, a vault's other key holders, a hardware wallet's own app) hands
    /// those out next. Reveals nothing new.
    pub async fn watch_addresses(&self, max: usize) -> Vec<String> {
        let inner = self.inner.lock().await;
        let net = self.network.to_bitcoin();
        let index = inner.wallet.spk_index();
        let ahead = WATCH_AHEAD.min(max);
        let from = index
            .last_revealed_index(KeychainKind::External)
            .map_or(0, |i| i + 1);
        let next = (from..from.saturating_add(ahead as u32))
            .map(|i| inner.wallet.peek_address(KeychainKind::External, i).address);
        index
            .unused_keychain_spks(KeychainKind::External)
            .filter_map(|(_, spk)| Address::from_script(&spk, net).ok())
            .take(max - ahead)
            .chain(next)
            .map(|a| a.to_string())
            .collect()
    }

    /// The person asked for a refresh: the next sync checks everything,
    /// including addresses other devices may have handed out, instead of
    /// waiting for the next routine wide sync. At most once in
    /// [`FULL_REFRESH_GAP`]. Returns whether it will.
    pub async fn want_full_refresh(&self) -> bool {
        let mut inner = self.inner.lock().await;
        let due = inner.scanned
            && inner
                .last_wide_sync
                .is_none_or(|t| t.elapsed() >= FULL_REFRESH_GAP);
        if due {
            inner.last_wide_sync = None;
            self.net
                .force_ahead
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        due
    }

    /// Whether `address` is one of this account's (revealed) addresses.
    pub async fn owns_address(&self, address: &str) -> bool {
        let Ok(a) = Address::from_str(address.trim()) else {
            return false;
        };
        let Ok(a) = a.require_network(self.network.to_bitcoin()) else {
            return false;
        };
        self.inner.lock().await.wallet.is_mine(a.script_pubkey())
    }

    /// Add transactions seen paying to or spending from this account (e.g.
    /// pushed by a mempool websocket) as unconfirmed. Fetches the ones the
    /// wallet doesn't have yet; ignores any that don't touch the account.
    /// `true` when something new was added. A later sync adds confirmations.
    pub async fn apply_txids(&self, txids: Vec<Txid>) -> Result<bool> {
        let new: Vec<Txid> = {
            let inner = self.inner.lock().await;
            let mut seen = std::collections::HashSet::new();
            txids
                .into_iter()
                .filter(|t| seen.insert(*t) && inner.wallet.get_tx(*t).is_none())
                .collect()
        };
        if new.is_empty() {
            return Ok(false);
        }
        let mut txs = Vec::new();
        {
            let _permit = self.net.lanes.quick.acquire().await.map_err(err)?;
            for txid in new {
                if let Some(tx) = self.chain.get_tx(txid).await? {
                    txs.push(tx);
                }
            }
        }
        let mut inner = self.inner.lock().await;
        let Inner { wallet, conn, .. } = &mut *inner;
        use bdk_wallet::chain::Indexer;
        let ours: Vec<_> = txs
            .into_iter()
            .filter(|tx| wallet.spk_index().is_tx_relevant(tx))
            .collect();
        if ours.is_empty() {
            return Ok(false);
        }
        let before = net::fingerprint(wallet);
        let seen = now();
        wallet.apply_unconfirmed_txs(ours.into_iter().map(|tx| (tx, seen)));
        wallet
            .persist(conn)
            .map_err(|e| Error::Storage(e.to_string()))?;
        let changed = net::fingerprint(wallet) != before;
        drop(inner);
        if changed {
            self.net.changed();
        }
        Ok(changed)
    }

    /// Ask only about what can change between wide syncs (see
    /// [`light_sync_request`]). One at a time per account.
    async fn light_sync(&self) -> Result<()> {
        let _one = self.net.light.lock().await;
        let before = net::fingerprint(&self.inner.lock().await.wallet);
        let update = {
            let _permit = self.net.lanes.light.acquire().await.map_err(err)?;
            chain::with_retries("sync", self.chain.extra_tries(), || async {
                let (request, known) = {
                    let inner = self.inner.lock().await;
                    (
                        light_sync_request(&inner.wallet),
                        chain::Known::of(&inner.wallet),
                    )
                };
                self.chain.sync(request, known).await
            })
            .await?
        };
        let mut inner = self.inner.lock().await;
        let Inner { wallet, conn, .. } = &mut *inner;
        wallet.apply_update(update).map_err(err)?;
        wallet
            .persist(conn)
            .map_err(|e| Error::Storage(e.to_string()))?;
        let changed = net::fingerprint(wallet) != before;
        drop(inner);
        if changed {
            self.net.changed();
        }
        Ok(())
    }

    /// Record a transaction we just broadcast for the quote `quoted_txid`,
    /// and label it with that quote's label. Returns the label.
    async fn record_broadcast(
        &self,
        quoted_txid: bdk_wallet::bitcoin::Txid,
        tx: &bdk_wallet::bitcoin::Transaction,
    ) -> Result<Option<String>> {
        let mut inner = self.inner.lock().await;
        let Inner {
            wallet,
            conn,
            labels,
            pending,
            silent,
            silent_quotes,
            ..
        } = &mut *inner;
        record_tx(wallet, tx.clone());
        wallet
            .persist(conn)
            .map_err(|e| Error::Storage(e.to_string()))?;
        // A payment to someone's reusable address: remember which output
        // pays it, for a replacement that has to work it out again.
        let paid = silent_quotes.remove(&quoted_txid).filter(|(_, script)| tx.output.iter().any(|o| o.script_pubkey == *script));
        let noted = match paid {
            Some((address, script)) => {
                silent.paid.push(silent::Paid { txid: tx.compute_txid(), address, script });
                let extra = silent.paid.len().saturating_sub(100);
                silent.paid.drain(..extra);
                true
            }
            None => false,
        };
        // Coins received by silent payment that it spends are spent now.
        if silent.note_spend(tx, 0, now(), true) || noted {
            if let Err(e) = silent.save() {
                // Already broadcast: don't turn this into a failed send.
                tracing::warn!("couldn't save the silent payment coins: {e}");
            }
        }
        // The send's label goes on the transaction that actually went out
        // (the payjoin one, when it was used); its change inherits it.
        let label = pending.take(&quoted_txid);
        if let Some(l) = &label {
            if let Err(e) = labels.set(
                LabelKind::Tx,
                &tx.compute_txid().to_string(),
                Some(l.clone()),
            ) {
                // Already broadcast: don't turn this into a failed send.
                tracing::warn!("couldn't save the transaction label: {e}");
            }
        }
        Ok(label)
    }

    /// What the activity list shows for a transaction: its label, or for an
    /// incoming one, the label of the address it paid.
    fn activity_label(
        &self,
        inner: &Inner,
        tx: &bdk_wallet::bitcoin::Transaction,
        direction: Direction,
    ) -> Option<String> {
        if let Some(l) = inner.labels.tx(&tx.compute_txid()) {
            return Some(l.to_string());
        }
        if direction != Direction::Incoming {
            return None;
        }
        let net = self.network.to_bitcoin();
        tx.output.iter().find_map(|o| {
            if !matches!(
                inner.wallet.derivation_of_spk(o.script_pubkey.clone()),
                Some((KeychainKind::External, _))
            ) {
                return None;
            }
            let a = Address::from_script(&o.script_pubkey, net).ok()?;
            inner.labels.address(&a.to_string()).map(str::to_string)
        })
    }
}

#[cfg(test)]
mod silent_tests;
#[cfg(test)]
mod inherit_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mempool_space_is_reached_at_its_onion_address_only_while_tor_is_on() {
        let onion = MEMPOOL_ONION;
        // Tor on: the web address becomes the onion address, path kept.
        assert_eq!(tor_url_for("https://mempool.space/api", true), format!("{onion}/api"));
        assert_eq!(tor_url_for(" https://Mempool.Space/testnet/api/ ", true), format!("{onion}/testnet/api/"));
        assert_eq!(tor_url_for("https://mempool.space", true), onion);
        // Tor off: untouched.
        assert_eq!(tor_url_for("https://mempool.space/api", false), "https://mempool.space/api");
        // Anything else is never rewritten, whatever it looks like.
        for other in ["https://mempool.space.evil.example/api", "https://blockstream.info/api", "http://umbrel.local:3006/api", "https://mempool.spacex/api"] {
            assert_eq!(tor_url_for(other, true), other);
        }
    }
    use sessions_core::keystore::Seed;

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn hot(dir: &std::path::Path) -> OnchainAccount {
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        OnchainAccount::open(OnchainConfig {
            id: "savings".into(),
            name: "Savings".into(),
            network: Network::Bitcoin,
            db_path: dir.join("savings.db"),
            esplora_url: None,
            electrum_url: None,
            descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, 0).unwrap(),
            custody: Custody::Hot,
            signer: Some(master),
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        })
        .unwrap()
    }

    /// A memory-only account (a private one) as the app opens it.
    fn memory_account(index: u32, snapshot: Option<&[u8]>) -> OnchainAccount {
        let master = Seed::from_phrase(ABANDON).unwrap().master_xpriv(Network::Bitcoin).unwrap();
        OnchainAccount::open_seeded(
            OnchainConfig {
                id: "watch-p1".into(),
                name: "Private".into(),
                network: Network::Bitcoin,
                db_path: std::path::PathBuf::new(),
                esplora_url: None,
                electrum_url: None,
                descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, index).unwrap(),
                custody: Custody::WatchOnly,
                signer: None,
                payjoin_receive: false,
                payjoin_dir: None,
                group: None,
                account_index: None,
            },
            snapshot,
        )
        .unwrap()
    }

    /// What a memory-only account learned can be taken out and given back:
    /// it opens with its coins, its history, its place among its addresses
    /// and its first read done, without asking the chain anything.
    #[tokio::test]
    async fn a_memory_account_opens_again_from_its_snapshot() {
        use bdk_wallet::bitcoin::{absolute, transaction, Amount, OutPoint, Transaction, TxIn, TxOut};
        let a = memory_account(0, None);
        assert!(a.snapshot().await.is_some(), "a new wallet's own description is already something to keep");
        let (txid, next) = {
            let mut guard = a.inner.lock().await;
            let i = &mut *guard;
            // Seven addresses handed out, a payment to the fifth.
            let spk = (0..7).map(|_| i.wallet.reveal_next_address(KeychainKind::External)).nth(4).unwrap().script_pubkey();
            let tx = Transaction {
                version: transaction::Version::TWO,
                lock_time: absolute::LockTime::ZERO,
                input: vec![TxIn { previous_output: OutPoint::new("11".repeat(32).parse().unwrap(), 0), ..Default::default() }],
                output: vec![TxOut { value: Amount::from_sat(59_576_191), script_pubkey: spk }],
            };
            let txid = tx.compute_txid();
            i.wallet.apply_unconfirmed_txs([(tx, 1_798_000_000)]);
            i.scanned = true;
            (txid, i.wallet.next_derivation_index(KeychainKind::External))
        };
        let before = sessions_core::Rail::info(&a).await.unwrap();
        assert_eq!(before.balance.pending_in, 59_576_191);
        // Taken while changes were applied but not yet stored: nothing is missed.
        let snapshot = a.snapshot().await.expect("something to keep");
        drop(a);

        let b = memory_account(0, Some(&snapshot));
        let after = sessions_core::Rail::info(&b).await.unwrap();
        assert_eq!(after.balance, before.balance);
        assert!(!after.scanning, "its first read is already done");
        {
            let inner = b.inner.lock().await;
            assert!(inner.wallet.get_tx(txid).is_some());
            assert_eq!(inner.wallet.next_derivation_index(KeychainKind::External), next);
        }
        // And it can be taken again, whole, from the account opened from it.
        let again = b.snapshot().await.unwrap();
        let c = memory_account(0, Some(&again));
        assert_eq!(sessions_core::Rail::info(&c).await.unwrap().balance, before.balance);

        // A snapshot of another wallet, or rubbish, is ignored: the account opens empty.
        for bad in [snapshot.as_slice(), b"not a snapshot".as_slice(), &snapshot[..snapshot.len() / 2]] {
            let other = memory_account(if bad.len() == snapshot.len() { 1 } else { 0 }, Some(bad));
            let info = sessions_core::Rail::info(&other).await.unwrap();
            assert_eq!(info.balance.pending_in + info.balance.confirmed, 0);
            assert!(info.scanning, "it reads the chain from the start");
        }
        // An account with a file of its own has nothing to hand out.
        let dir = tempfile::tempdir().unwrap();
        assert!(hot(dir.path()).snapshot().await.is_none());
    }

    /// A fake Esplora server for an empty wallet: every address is unused.
    /// Each response takes `delay`. Tracks how many requests were served and
    /// the most that were in flight at once.
    struct FakeEsplora {
        url: String,
        served: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        peak: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    async fn fake_esplora(delay: std::time::Duration) -> FakeEsplora {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering::SeqCst;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        const GENESIS: &str = "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let (s, p) = (served.clone(), peak.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let (s, p, f) = (s.clone(), p.clone(), in_flight.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 2048];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let now = f.fetch_add(1, SeqCst) + 1;
                    p.fetch_max(now, SeqCst);
                    tokio::time::sleep(delay).await;
                    let head = String::from_utf8_lossy(&buf).to_string();
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, body) = if path == "/blocks" {
                        (
                            "200 OK",
                            format!(
                                r#"[{{"id":"{GENESIS}","height":0,"version":1,"timestamp":1231006505,"tx_count":1,"size":285,"weight":816,"merkle_root":"4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b","previousblockhash":null,"mediantime":1231006505,"nonce":2083236893,"bits":486604799,"difficulty":1.0}}]"#
                            ),
                        )
                    } else if path.starts_with("/scripthash/") {
                        ("200 OK", "[]".to_string())
                    } else if path == "/block-height/0" {
                        ("200 OK", GENESIS.to_string())
                    } else {
                        ("404 Not Found", String::new())
                    };
                    s.fetch_add(1, SeqCst);
                    f.fetch_sub(1, SeqCst);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        FakeEsplora { url, served, peak }
    }

    fn hot_on(dir: &std::path::Path, id: &str, index: u32, url: &str) -> OnchainAccount {
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        OnchainAccount::open(OnchainConfig {
            id: id.into(),
            name: id.into(),
            network: Network::Bitcoin,
            db_path: dir.join(format!("{id}.db")),
            esplora_url: Some(url.into()),
            electrum_url: None,
            descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, index).unwrap(),
            custody: Custody::Hot,
            signer: Some(master),
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        })
        .unwrap()
    }

    async fn until_scanned(a: &OnchainAccount) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while a.info().await.unwrap().scanning {
            assert!(std::time::Instant::now() < deadline, "scan never finished");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// A scan that can't reach the server says why, and keeps retrying by
    /// itself instead of waiting for the next sync round.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_first_scan_reports_why_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on(dir.path(), "down", 0, "http://127.0.0.1:9");
        a.sync().await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let i = a.info().await.unwrap();
            if i.scan_error.is_some() {
                assert!(i.scanning);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no error reported");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Still retrying on its own.
        assert!(a.net.running());
    }

    /// The first scan runs in the background: a caller that gives up (like
    /// the sync round's time limit) doesn't cancel it, and once it's done it
    /// is remembered across restarts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn first_scan_finishes_even_when_the_caller_gives_up() {
        use std::sync::atomic::Ordering::SeqCst;
        let server = fake_esplora(std::time::Duration::from_millis(15)).await;
        let dir = tempfile::tempdir().unwrap();
        let a = std::sync::Arc::new(hot_on(dir.path(), "hw", 0, &server.url));
        let changes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = changes.clone();
        a.on_change(std::sync::Arc::new(move |id: &AccountId| {
            assert_eq!(id.0, "hw");
            c.fetch_add(1, SeqCst);
        }));
        assert!(a.info().await.unwrap().scanning);

        // Like `Wallet::sync_all` with a limit far shorter than the scan.
        let wallet = sessions_core::Wallet::new();
        wallet.add_account(a.clone()).await;
        let results = wallet
            .sync_all_within(std::time::Duration::from_millis(1))
            .await;
        assert_eq!(results.len(), 1);
        // Only one scan at a time, however often sync is called.
        a.sync().await.unwrap();
        a.sync().await.unwrap();

        until_scanned(&a).await;
        // 20 unused receive and 20 unused change addresses (plus block info).
        let served = server.served.load(SeqCst);
        assert!((40..60).contains(&served), "served {served}");
        assert_eq!(changes.load(SeqCst), 1);
        assert!(dir.path().join("hw.scanned").exists());
        drop(wallet);
        drop(a);

        // Reopened: no second full scan.
        let a = hot_on(dir.path(), "hw", 0, &server.url);
        assert!(!a.info().await.unwrap().scanning);
    }

    /// A payment to an address this app never showed (the hardware wallet's
    /// own app handed it out) is found: the wide sync looks past the
    /// addresses it has revealed, and the wallet takes what it finds there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn payments_to_addresses_this_app_never_showed_are_found() {
        use bdk_wallet::bitcoin::{absolute, transaction, Amount, OutPoint, Transaction, TxIn, TxOut};
        use std::sync::atomic::Ordering::SeqCst;
        let server = fake_esplora(std::time::Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        // A second account of the same keys (index 1), nothing received yet.
        let a = hot_on(dir.path(), "second", 1, &server.url);
        a.sync().await.unwrap();
        until_scanned(&a).await;

        // The address another app would hand out fifth.
        let (spk, asked_plain, asked_ahead) = {
            let inner = a.inner.lock().await;
            let spk = inner.wallet.peek_address(KeychainKind::External, 4).script_pubkey();
            let has = |ahead| {
                net::wide_sync_request(&inner.wallet, ahead)
                    .iter_spks_with_expected_txids()
                    .any(|s| s.spk == spk)
            };
            (spk.clone(), has(false), has(true))
        };
        assert!(!asked_plain, "revealed addresses alone don't include it");
        assert!(asked_ahead, "looking ahead does");

        // The wide sync asks the server about the next 20 of each keychain.
        let before = server.served.load(SeqCst);
        a.inner.lock().await.last_wide_sync = None;
        a.sync().await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while server.served.load(SeqCst) - before < 40 {
            assert!(std::time::Instant::now() < deadline, "only {} requests", server.served.load(SeqCst) - before);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        // And what the server returns for it lands in the balance.
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::new("11".repeat(32).parse().unwrap(), 0),
                ..Default::default()
            }],
            output: vec![TxOut { value: Amount::from_sat(250_000), script_pubkey: spk }],
        };
        let mut update = bdk_wallet::Update::default();
        update.tx_update.seen_ats.insert((tx.compute_txid(), 1_800_000_000));
        update.tx_update.txs.push(std::sync::Arc::new(tx));
        {
            let mut inner = a.inner.lock().await;
            inner.wallet.apply_update(update).unwrap();
        }
        let info = a.info().await.unwrap();
        assert_eq!(info.balance.pending_in + info.balance.confirmed, 250_000);
    }

    /// An address this device never handed out is watched live, and a
    /// requested refresh looks ahead straight away (once per gap).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watches_ahead_and_refreshes_fully_on_request() {
        let server = fake_esplora(std::time::Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on(dir.path(), "shared", 1, &server.url);
        a.sync().await.unwrap();
        until_scanned(&a).await;

        let (first, second) = {
            let inner = a.inner.lock().await;
            let at = |i| inner.wallet.peek_address(KeychainKind::External, i).address.to_string();
            (at(0), at(1))
        };
        // Nothing handed out here: the next two are watched anyway.
        assert_eq!(a.watch_addresses(5).await, vec![first.clone(), second.clone()]);
        assert!(a.owns_address(&first).await);

        // One handed out: it comes first, then the two after it.
        let shown = a
            .receive(ReceiveRequest { method: Method::BitcoinAddress, amount_sat: None, description: None })
            .await
            .unwrap();
        let watched = a.watch_addresses(5).await;
        assert_eq!(watched.len(), 3);
        assert!(shown.request.contains(&watched[0]), "{} / {watched:?}", shown.request);
        assert_eq!(a.watch_addresses(1).await.len(), 1);

        // A refresh on request makes the wide sync due and looking ahead.
        a.inner.lock().await.last_wide_sync = Some(std::time::Instant::now() - FULL_REFRESH_GAP);
        assert!(a.want_full_refresh().await);
        assert!(a.net.force_ahead.load(std::sync::atomic::Ordering::SeqCst));
        assert!(a.inner.lock().await.last_wide_sync.is_none());
        // Asked again straight after a wide sync: not yet.
        a.inner.lock().await.last_wide_sync = Some(std::time::Instant::now());
        assert!(!a.want_full_refresh().await);
    }

    /// A wallet database without the scan marker (the old app saved the
    /// database before the first scan finished) is scanned again.
    #[tokio::test]
    async fn unfinished_scan_is_redone_after_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on(dir.path(), "old", 0, "http://127.0.0.1:9");
        a.receive(ReceiveRequest {
            method: Method::BitcoinAddress,
            amount_sat: None,
            description: None,
        })
        .await
        .unwrap();
        drop(a);
        assert!(dir.path().join("old.db").exists());
        let a = hot_on(dir.path(), "old", 0, "http://127.0.0.1:9");
        assert!(a.info().await.unwrap().scanning);
    }

    /// Receive waits for the receive addresses to be scanned once, so it
    /// doesn't hand out an address the wallet used before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn receive_waits_for_the_first_scan_of_receive_addresses() {
        let server = fake_esplora(std::time::Duration::from_millis(10)).await;
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on(dir.path(), "new", 0, &server.url);
        a.sync().await.unwrap();
        let r = a
            .receive(ReceiveRequest {
                method: Method::BitcoinAddress,
                amount_sat: None,
                description: None,
            })
            .await
            .unwrap();
        assert!(a.inner.lock().await.external_scanned);
        assert_eq!(r.request, "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
        // The address handed out, then the next two (another device's turn).
        let watched = a.watch_addresses(5).await;
        assert_eq!(watched.len(), 1 + WATCH_AHEAD);
        assert_eq!(watched[0], "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
        assert!(
            a.owns_address("bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu")
                .await
        );
        assert!(
            !a.owns_address("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq")
                .await
        );
        until_scanned(&a).await;
    }

    fn hot_on_electrum(dir: &std::path::Path, id: &str, server: &str) -> OnchainAccount {
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        OnchainAccount::open(OnchainConfig {
            id: id.into(),
            name: id.into(),
            network: Network::Bitcoin,
            db_path: dir.join(format!("{id}.db")),
            esplora_url: Some("http://127.0.0.1:9".into()),
            electrum_url: Some(server.into()),
            descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, 0).unwrap(),
            custody: Custody::Hot,
            signer: Some(master),
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        })
        .unwrap()
    }

    /// Over Electrum: the first scan finishes in a few batched round trips
    /// (not a request per address), and later syncs, quick checks and fee
    /// estimates work on the same connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn electrum_scans_in_batches_over_one_connection() {
        let server = crate::push::tests::fake_server().await;
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on_electrum(dir.path(), "el", &server.url.to_string());
        assert!(a.chain.electrum().is_some());
        a.sync().await.unwrap();
        until_scanned(&a).await;
        let info = a.info().await.unwrap();
        assert!(info.scan_error.is_none(), "{:?}", info.scan_error);
        assert_eq!(info.balance.confirmed, 0);
        // Light sync, a quick check and fees.
        a.sync().await.unwrap();
        assert!(!a
            .check_incoming("bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu")
            .await
            .unwrap());
        let (fast, normal, slow) = a.fee_rates().await.unwrap();
        for r in [fast, normal, slow] {
            assert!((r - 10.0).abs() < 1e-3, "{r}");
        }
        let seen = server.seen.lock().unwrap().clone();
        let histories = seen
            .iter()
            .filter(|m| *m == "blockchain.scripthash.get_history")
            .count();
        // 20 receive + 20 change addresses (+ the light sync and the check).
        assert!(
            (40..=70).contains(&histories),
            "{histories} history requests"
        );
        assert_eq!(
            server.connections.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    /// A connection that drops mid-scan costs one retried call, not the scan.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn electrum_scan_survives_a_dropped_connection() {
        let server = crate::push::tests::fake_server_dropping(Some(4)).await;
        let dir = tempfile::tempdir().unwrap();
        let a = hot_on_electrum(dir.path(), "drop", &server.url.to_string());
        a.sync().await.unwrap();
        until_scanned(&a).await;
        let info = a.info().await.unwrap();
        assert!(info.scan_error.is_none(), "{:?}", info.scan_error);
        assert!(server.connections.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    }

    /// Live check against the public Electrum servers (manual, needs the
    /// internet): `cargo test -p rail-onchain live_electrum -- --ignored
    /// --nocapture`. Scans BIP84 accounts 0 and 1 of the "abandon … about"
    /// wallet and prints counts and timings. Set
    /// SESSIONS_ELECTRUM_HTTP_PROXY=host:port behind an HTTP CONNECT proxy.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn live_electrum() {
        let dir = tempfile::tempdir().unwrap();
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let open = |index: u32| {
            OnchainAccount::open(OnchainConfig {
                id: format!("live-{index}").as_str().into(),
                name: "live".into(),
                network: Network::Bitcoin,
                db_path: dir.path().join(format!("live-{index}.db")),
                esplora_url: None,
                electrum_url: std::env::var("SESSIONS_ELECTRUM_URL").ok(),
                descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, index).unwrap(),
                custody: Custody::Hot,
                signer: Some(master),
                payjoin_receive: false,
                payjoin_dir: None,
                group: None,
                account_index: Some(index),
            })
            .unwrap()
        };
        let (a0, a1) = (open(0), open(1));
        let started = std::time::Instant::now();
        a0.sync().await.unwrap();
        a1.sync().await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while a0.scanning().await || a1.scanning().await {
            assert!(std::time::Instant::now() < deadline, "scan never finished");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let first = started.elapsed();
        for a in [&a0, &a1] {
            let i = a.info().await.unwrap();
            println!(
                "{}: {} transactions, balance {} sat, error {:?}",
                i.id,
                a.payments(10_000).await.unwrap().len(),
                i.balance.confirmed + i.balance.pending_in,
                i.scan_error
            );
        }
        println!("first scans: {:.1} s", first.as_secs_f32());
        let t = std::time::Instant::now();
        a0.light_sync().await.unwrap();
        println!("light sync: {:.2} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        net::start(net::Job::Wide, &a0.inner, &a0.net);
        while a0.net.running() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        println!("wide sync: {:.2} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        println!(
            "fees: {:?} in {:.2} s",
            a0.fee_rates().await.unwrap(),
            t.elapsed().as_secs_f32()
        );
        if let Some(p) = a0.chain.electrum() {
            println!("server: {:?}", p.conn().connected_to());
        }
    }

    /// Accounts on the same server share its request budget: first scans
    /// never put more than (long-job slots × requests each) on the server.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn scans_on_one_server_take_turns() {
        use std::sync::atomic::Ordering::SeqCst;
        let server = fake_esplora(std::time::Duration::from_millis(15)).await;
        let dir = tempfile::tempdir().unwrap();
        let accounts: Vec<_> = (0..5)
            .map(|i| hot_on(dir.path(), &format!("a{i}"), i, &server.url))
            .collect();
        for a in &accounts {
            a.sync().await.unwrap();
        }
        for a in &accounts {
            until_scanned(a).await;
        }
        let peak = server.peak.load(SeqCst);
        assert!(
            peak <= net::BACKGROUND_PERMITS * net::PARALLEL_REQUESTS,
            "peak {peak}"
        );
    }

    #[tokio::test]
    async fn first_address_matches_bip84_vector_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        let r = a
            .receive(ReceiveRequest {
                method: Method::BitcoinAddress,
                amount_sat: None,
                description: None,
            })
            .await
            .unwrap();
        // BIP84 test vector: m/84'/0'/0'/0/0 for "abandon … about".
        assert_eq!(r.request, "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
        drop(a);

        // Reopen from disk: same wallet, unused address is reused.
        let a = hot(dir.path());
        let r2 = a
            .receive(ReceiveRequest {
                method: Method::BitcoinAddress,
                amount_sat: Some(12_345),
                description: None,
            })
            .await
            .unwrap();
        assert_eq!(
            r2.request,
            "bitcoin:BC1QCR8TE4KR609GCAWUTMRZA0J4XV80JY8Z306FYU?amount=0.00012345"
        );
        assert_eq!(a.info().await.unwrap().balance, Balance::default());
    }

    #[tokio::test]
    async fn rejects_other_methods_and_networks() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        assert!(a
            .receive(ReceiveRequest {
                method: Method::Bolt11,
                amount_sat: None,
                description: None
            })
            .await
            .is_err());
        let q = a
            .prepare_send(SendRequest {
                destination: PaymentRequest::BitcoinAddress {
                    address: "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx".into(),
                    amount_sat: Some(1000),
                    label: None,
                    payjoin: None,
                },
                amount_sat: None,
                send_max: false,
                fee: FeePriority::Custom(2),
                note: None,
                style: Default::default(),
                coins: None,
            })
            .await;
        assert!(matches!(q, Err(Error::Network(_))));
    }

    /// Give a wallet a fake unconfirmed coin paying its first receive address.
    async fn fund(a: &OnchainAccount, sats: u64) {
        use bdk_wallet::bitcoin::hashes::Hash;
        use bdk_wallet::bitcoin::{
            absolute, transaction, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid,
            Witness,
        };
        let mut inner = a.inner.lock().await;
        let spk = inner
            .wallet
            .peek_address(KeychainKind::External, 0)
            .script_pubkey();
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                // Any non-null outpoint: a null one would make this a coinbase.
                previous_output: OutPoint {
                    txid: Txid::from_byte_array([7; 32]),
                    vout: 0,
                },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(sats),
                script_pubkey: spk,
            }],
        };
        inner.wallet.apply_unconfirmed_txs([(tx, now())]);
    }

    fn send_req(sats: u64) -> SendRequest {
        SendRequest {
            destination: PaymentRequest::BitcoinAddress {
                address: "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".into(),
                amount_sat: None,
                label: None,
                payjoin: None,
            },
            amount_sat: Some(sats),
            send_max: false,
            fee: FeePriority::Custom(3),
            note: None,
            style: Default::default(),
            coins: None,
        }
    }

    async fn finalizes(a: &OnchainAccount, psbt_b64: &str) -> bool {
        let mut psbt = OnchainAccount::psbt_from_b64(psbt_b64).unwrap();
        a.sign_locally(&mut psbt).unwrap();
        a.inner
            .lock()
            .await
            .wallet
            .finalize_psbt(&mut psbt, SignOptions::default())
            .unwrap()
    }

    #[tokio::test]
    async fn hot_wallet_signs_and_finalizes() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 100_000).await;
        let q = a.prepare_send(send_req(40_000)).await.unwrap();
        assert_eq!(q.amount_sat, 40_000);
        assert!(q.fee_sat > 0 && q.fee_sat < 2_000, "fee {}", q.fee_sat);
        assert!(q.needs_signature.is_none());
        assert!(finalizes(&a, &q.handle).await);
    }

    #[tokio::test]
    async fn insufficient_funds_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 10_000).await;
        assert!(matches!(
            a.prepare_send(send_req(50_000)).await,
            Err(Error::InsufficientFunds { .. })
        ));
    }

    #[tokio::test]
    async fn two_of_two_multisig_needs_and_accepts_cosigner() {
        let dir = tempfile::tempdir().unwrap();
        let ours = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let theirs = Seed::generate(12)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let keys = [
            descriptors::multisig_cosigner_key(&ours, Network::Bitcoin, 0).unwrap(),
            descriptors::multisig_cosigner_key(&theirs, Network::Bitcoin, 0).unwrap(),
        ];
        let pair = descriptors::multisig(2, &keys).unwrap();
        let open = |name: &str, signer: Xpriv| {
            OnchainAccount::open(OnchainConfig {
                id: name.into(),
                name: name.into(),
                network: Network::Bitcoin,
                db_path: dir.path().join(format!("{name}.db")),
                esplora_url: None,
                electrum_url: None,
                descriptors: pair.clone(),
                custody: Custody::Multisig {
                    threshold: 2,
                    total: 2,
                    local_signers: 1,
                },
                signer: Some(signer),
                payjoin_receive: false,
                payjoin_dir: None,
                group: None,
                account_index: None,
            })
            .unwrap()
        };
        let a = open("vault", ours);
        let cosigner = open("cosigner", theirs);
        fund(&a, 200_000).await;

        let q = a.prepare_send(send_req(50_000)).await.unwrap();
        let unsigned = q.needs_signature.clone().expect("needs cosigner");
        assert_eq!(unsigned.signatures_needed, 1);
        // Our signature alone isn't enough.
        assert!(!finalizes(&a, &q.handle).await);

        // The cosigner (e.g. a hardware wallet) signs the PSBT we exported.
        let mut theirs_psbt = OnchainAccount::psbt_from_b64(&unsigned.psbt_base64).unwrap();
        cosigner.sign_locally(&mut theirs_psbt).unwrap();

        let mut combined = OnchainAccount::psbt_from_b64(&q.handle).unwrap();
        combined.combine(theirs_psbt).unwrap();
        assert!(finalizes(&a, &combined.to_string()).await);
    }

    #[tokio::test]
    async fn vault_signers_destinations_and_verified_combine() {
        use crate::multisig::{self, Cosigner, MultisigConfig};
        let dir = tempfile::tempdir().unwrap();
        let m = |s: Seed| s.master_xpriv(Network::Bitcoin).unwrap();
        let ours = m(Seed::from_phrase(ABANDON).unwrap());
        let theirs = m(Seed::generate(12).unwrap());
        let third = m(Seed::generate(12).unwrap());
        let key = |x: &Xpriv| {
            Cosigner::parse(
                &descriptors::multisig_cosigner_key(x, Network::Bitcoin, 0).unwrap(),
                Network::Bitcoin,
            )
            .unwrap()
        };
        let config = MultisigConfig::sorted_p2wsh(2, vec![key(&ours), key(&theirs), key(&third)]);
        let pair = config.descriptors().unwrap();
        let open = |name: &str, signer: Xpriv| {
            OnchainAccount::open(OnchainConfig {
                id: name.into(),
                name: name.into(),
                network: Network::Bitcoin,
                db_path: dir.path().join(format!("{name}.db")),
                esplora_url: None,
                electrum_url: None,
                descriptors: pair.clone(),
                custody: Custody::Multisig {
                    threshold: 2,
                    total: 3,
                    local_signers: 1,
                },
                signer: Some(signer),
                payjoin_receive: false,
                payjoin_dir: None,
                group: None,
                account_index: None,
            })
            .unwrap()
        };
        let a = open("vault", ours);
        let cosigner = open("cosigner", theirs);
        fund(&a, 200_000).await;
        let q = a.prepare_send(send_req(50_000)).await.unwrap();
        let psbt = OnchainAccount::psbt_from_b64(&q.needs_signature.unwrap().psbt_base64).unwrap();

        // Only this phone has signed; the money goes to one place (change hidden).
        assert_eq!(
            multisig::signers(&config, &psbt).unwrap(),
            vec![true, false, false]
        );
        let dest = multisig::destinations(&config, &psbt, Network::Bitcoin).unwrap();
        assert_eq!(dest.len(), 1);
        assert_eq!(dest[0].1, 50_000);

        // A cosigner's signature is checked and added once.
        let mut signed = psbt.clone();
        cosigner.sign_locally(&mut signed).unwrap();
        let mut running = psbt.clone();
        assert!(multisig::combine_verified(&config, &mut running, &signed).unwrap() > 0);
        assert_eq!(
            multisig::signers(&config, &running).unwrap(),
            vec![true, true, false]
        );
        assert_eq!(
            multisig::combine_verified(&config, &mut running, &signed).unwrap(),
            0
        );
        assert!(finalizes(&a, &running.to_string()).await);

        // A forged signature (right key, wrong message) is ignored.
        let mut forged = signed.clone();
        for input in &mut forged.inputs {
            for sig in input.partial_sigs.values_mut() {
                let mut der = sig.signature.serialize_compact();
                der[5] ^= 1;
                if let Ok(bad) =
                    bdk_wallet::bitcoin::secp256k1::ecdsa::Signature::from_compact(&der)
                {
                    sig.signature = bad;
                }
            }
        }
        let mut fresh = psbt.clone();
        assert_eq!(
            multisig::combine_verified(&config, &mut fresh, &forged).unwrap(),
            0
        );

        // Signatures from a finalized witness are read and checked too.
        let mut finalized = running.clone();
        {
            let inner = a.inner.lock().await;
            assert!(inner
                .wallet
                .finalize_psbt(&mut finalized, SignOptions::default())
                .unwrap());
        }
        let mut again = psbt.clone();
        assert!(multisig::combine_verified(&config, &mut again, &finalized).unwrap() > 0);
        assert_eq!(
            multisig::signers(&config, &again).unwrap(),
            vec![true, true, false]
        );
    }

    /// Fund receive address `index` with one coin of `sats`.
    async fn fund_at(a: &OnchainAccount, index: u32, sats: u64, salt: u8) {
        use bdk_wallet::bitcoin::hashes::Hash;
        use bdk_wallet::bitcoin::{
            absolute, transaction, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid,
            Witness,
        };
        let mut inner = a.inner.lock().await;
        let spk = inner
            .wallet
            .peek_address(KeychainKind::External, index)
            .script_pubkey();
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint {
                    txid: Txid::from_byte_array([salt; 32]),
                    vout: 0,
                },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(sats),
                script_pubkey: spk,
            }],
        };
        inner.wallet.apply_unconfirmed_txs([(tx, now())]);
    }

    fn private_req(sats: u64, to: &str) -> SendRequest {
        let mut r = send_req(sats);
        r.style = SpendStyle::Private;
        if let PaymentRequest::BitcoinAddress { address, .. } = &mut r.destination {
            *address = to.into();
        }
        r
    }

    const DEST: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";

    #[tokio::test]
    async fn private_send_spends_unconfirmed_incoming_coins() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        for i in 0..4 {
            fund_at(&a, i, 40_000, 10 + i as u8).await;
        }
        // Incoming coins that haven't confirmed yet can be spent (0-conf).
        let q = a.prepare_send(private_req(30_000, DEST)).await.unwrap();
        assert!(q.private);
        assert!(finalizes(&a, &q.handle).await);
    }

    #[tokio::test]
    async fn private_plan_shape() {
        use bdk_wallet::bitcoin::{Address, FeeRate};
        // Plan directly over synthetic coins: four coins at four addresses.
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        for i in 0..4 {
            fund_at(&a, i, 40_000, 20 + i as u8).await;
        }
        let mut inner = a.inner.lock().await;
        let utxos: Vec<_> = inner.wallet.list_unspent().collect();
        assert_eq!(utxos.len(), 4);
        let weight = privacy::input_weight(&inner.wallet).unwrap();
        let fresh = [
            inner
                .wallet
                .reveal_next_address(KeychainKind::Internal)
                .script_pubkey(),
            inner
                .wallet
                .reveal_next_address(KeychainKind::Internal)
                .script_pubkey(),
            inner
                .wallet
                .reveal_next_address(KeychainKind::Internal)
                .script_pubkey(),
        ];
        let dest = Address::from_str(DEST)
            .unwrap()
            .assume_checked()
            .script_pubkey();
        let rate = FeeRate::from_sat_per_vb(3).unwrap();
        let plan = privacy::plan(&utxos, weight, &dest, 30_000, rate, fresh.clone()).unwrap();

        // Exactly two outputs of the payment amount: the payment and the decoy.
        let equal: Vec<_> = plan.outputs.iter().filter(|(_, v)| *v == 30_000).collect();
        assert_eq!(equal.len(), 2);
        assert!(equal.iter().any(|(s, _)| *s == dest) && equal.iter().any(|(s, _)| *s == fresh[0]));
        // Two coins per side are needed (40k each side covers 30k + fee share).
        assert_eq!(plan.inputs.len(), 2);
        // Value is conserved.
        let out: u64 = plan.outputs.iter().map(|(_, v)| v).sum();
        assert_eq!(out + plan.fee, 80_000);
        // Fee is close to 3 sat/vB for 2 P2WPKH inputs + 4 outputs (~273 vB).
        assert!((700..=900).contains(&plan.fee), "fee {}", plan.fee);
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);

        // A taproot recipient gets a "weaker cover" note.
        let tr =
            Address::from_str("bc1p5d7rjq7g6rdk2yhzks9smlaqtedr4dekq08ge8ztwac72sfr9rusxg3297")
                .unwrap()
                .assume_checked()
                .script_pubkey();
        let plan = privacy::plan(&utxos, weight, &tr, 30_000, rate, fresh.clone()).unwrap();
        assert!(plan
            .notes
            .iter()
            .any(|n| n.contains("different address type")));

        // Too big for two separate sides.
        // 80k per side plus fees is more than four 40k coins can cover.
        assert!(privacy::plan(&utxos, weight, &dest, 80_000, rate, fresh).is_err());
    }

    #[tokio::test]
    async fn private_send_builds_and_signs() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        // Coins on our own change keychain count as spendable before confirming.
        {
            use bdk_wallet::bitcoin::hashes::Hash;
            use bdk_wallet::bitcoin::{
                absolute, transaction, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut,
                Txid, Witness,
            };
            let mut inner = a.inner.lock().await;
            for i in 0..3u8 {
                let spk = inner
                    .wallet
                    .reveal_next_address(KeychainKind::Internal)
                    .script_pubkey();
                let tx = Transaction {
                    version: transaction::Version::TWO,
                    lock_time: absolute::LockTime::ZERO,
                    input: vec![TxIn {
                        previous_output: OutPoint {
                            txid: Txid::from_byte_array([40 + i; 32]),
                            vout: 0,
                        },
                        script_sig: ScriptBuf::new(),
                        sequence: Sequence::MAX,
                        witness: Witness::new(),
                    }],
                    output: vec![TxOut {
                        value: Amount::from_sat(50_000),
                        script_pubkey: spk,
                    }],
                };
                inner.wallet.apply_unconfirmed_txs([(tx, now())]);
            }
        }
        let q = a.prepare_send(private_req(20_000, DEST)).await.unwrap();
        assert!(q.private);
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let equal = psbt
            .unsigned_tx
            .output
            .iter()
            .filter(|o| o.value.to_sat() == 20_000)
            .count();
        assert_eq!(equal, 2);
        assert!(psbt.unsigned_tx.input.len() >= 2);
        assert!(finalizes(&a, &q.handle).await);

        // Sending everything privately isn't possible.
        let mut all = private_req(0, DEST);
        all.send_max = true;
        assert!(a.prepare_send(all).await.is_err());
    }

    #[tokio::test]
    async fn trezor_request_and_signed_tx_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 100_000).await;
        let q = a.prepare_send(send_req(40_000)).await.unwrap();
        let (unsigned, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let b64 = unsigned.to_string();

        let req = trezor::sign_request(&b64, Network::Bitcoin).unwrap();
        assert_eq!(req["coin"], "btc");
        let input = &req["inputs"][0];
        assert_eq!(input["script_type"], "SPENDWITNESS");
        // m/84'/0'/0'/0/0
        assert_eq!(
            input["address_n"],
            serde_json::json!([0x8000_0054u32, 0x8000_0000u32, 0x8000_0000u32, 0, 0])
        );
        assert_eq!(input["amount"], "100000");
        assert_eq!(req["refTxs"].as_array().unwrap().len(), 1);
        let outs = req["outputs"].as_array().unwrap();
        assert!(outs.iter().any(
            |o| o["address"] == "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq"
                && o["amount"] == "40000"
        ));
        assert!(outs
            .iter()
            .any(|o| o["script_type"] == "PAYTOWITNESS" && o["address_n"][3] == 1));

        // Stand in for the device: sign the same transaction elsewhere.
        let mut signed = unsigned.clone();
        a.sign_locally(&mut signed).unwrap();
        assert!(a
            .inner
            .lock()
            .await
            .wallet
            .finalize_psbt(&mut signed, SignOptions::default())
            .unwrap());
        let raw = trezor::extract_hex(signed).unwrap();

        let merged = trezor::merge_signed_tx(&b64, &raw).unwrap();
        let mut merged = OnchainAccount::psbt_from_b64(&merged).unwrap();
        assert!(a
            .inner
            .lock()
            .await
            .wallet
            .finalize_psbt(&mut merged, SignOptions::default())
            .unwrap());
        assert_eq!(trezor::extract_hex(merged).unwrap(), raw);

        // A different transaction is refused.
        let other = a.prepare_send(send_req(30_000)).await.unwrap();
        let (other, _) = OnchainAccount::decode_handle(&other.handle).unwrap();
        assert!(trezor::merge_signed_tx(&other.to_string(), &raw).is_err());
    }

    #[tokio::test]
    async fn a_hardware_account_whose_descriptor_was_rewritten_starts_its_cache_again() {
        let dir = tempfile::tempdir().unwrap();
        let master = Seed::from_phrase(ABANDON).unwrap().master_xpriv(Network::Bitcoin).unwrap();
        let with_origin = descriptors::hot_single_sig(&master, Network::Bitcoin, 0).unwrap();
        let strip = |d: &str| {
            let (a, rest) = d.split_once('[').unwrap();
            format!("{a}{}", rest.split_once(']').unwrap().1)
        };
        let bare = DescriptorPair { external: strip(&with_origin.external), internal: strip(&with_origin.internal) };
        let db = dir.path().join("watch-1.db");
        let cfg = |descriptors: &DescriptorPair, custody: Custody| OnchainConfig {
            id: "watch-1".into(),
            name: "Cold storage".into(),
            network: Network::Bitcoin,
            db_path: db.clone(),
            esplora_url: None,
            electrum_url: None,
            descriptors: descriptors.clone(),
            custody,
            signer: None,
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        };
        let hw = || Custody::Hardware { device: "Trezor".into(), fingerprint: "73c5da0a".into() };
        // Watched without its key origin, with a label and a finished scan.
        drop(OnchainAccount::open(cfg(&bare, Custody::WatchOnly)).unwrap());
        let labels = labels::path_for(&db);
        std::fs::write(&labels, b"[]").unwrap();
        std::fs::write(db.with_extension("scanned"), b"").unwrap();
        // The same wording, now a hardware account: the file is kept as is.
        let before = std::fs::read(&db).unwrap();
        drop(OnchainAccount::open(cfg(&bare, hw())).unwrap());
        assert_eq!(std::fs::read(&db).unwrap(), before);
        assert!(db.with_extension("scanned").exists());
        // A watch-only account never has its file thrown away.
        drop(OnchainAccount::open(cfg(&with_origin, Custody::WatchOnly)).unwrap());
        assert_eq!(std::fs::read(&db).unwrap(), before);
        assert!(db.with_extension("scanned").exists());
        // Rewritten with the device's origin: it opens, scans again, and the
        // labels are untouched.
        let a = OnchainAccount::open(cfg(&with_origin, hw())).unwrap();
        assert!(!db.with_extension("scanned").exists());
        assert_eq!(std::fs::read(&labels).unwrap(), b"[]");
        drop(a);
        // And it opens again the ordinary way afterwards, file kept.
        let after = std::fs::read(&db).unwrap();
        assert_ne!(after, before);
        OnchainAccount::open(cfg(&with_origin, hw())).unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), after);
    }

    #[test]
    fn signatures_needed_by_custody() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = hot(dir.path());
        assert_eq!(a.signatures_needed(), 0);
        a.custody = Custody::Multisig {
            threshold: 2,
            total: 3,
            local_signers: 1,
        };
        assert_eq!(a.signatures_needed(), 1);
        a.custody = Custody::Hardware {
            device: "Coldcard Q".into(),
            fingerprint: "73c5da0a".into(),
        };
        assert_eq!(a.signatures_needed(), 1);
    }

    // --- 0-conf, RBF, speed up and cancel ----------------------------------

    use bdk_wallet::bitcoin::{Transaction, TxOut};

    /// Everything `send` does except talking to the network.
    async fn broadcast_offline(
        a: &OnchainAccount,
        q: &SendQuote,
        signed: Option<String>,
    ) -> Transaction {
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let quoted = psbt.unsigned_tx.compute_txid();
        let (psbt, _) = a.sign_and_finalize(psbt, signed).await.unwrap();
        let tx = psbt.extract_tx().unwrap();
        a.record_broadcast(quoted, &tx).await.unwrap();
        tx
    }

    /// A confirmed coin of `sats` at receive index `index`.
    async fn fund_confirmed(a: &OnchainAccount, index: u32, sats: u64, salt: u8) -> Txid {
        use bdk_wallet::bitcoin::hashes::Hash;
        use bdk_wallet::bitcoin::{
            absolute, transaction, BlockHash, OutPoint, ScriptBuf, Sequence, TxIn, Witness,
        };
        use bdk_wallet::chain::{BlockId, ConfirmationBlockTime, TxUpdate};
        let mut inner = a.inner.lock().await;
        let spk = inner
            .wallet
            .peek_address(KeychainKind::External, index)
            .script_pubkey();
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint {
                    txid: Txid::from_byte_array([salt; 32]),
                    vout: 0,
                },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(sats),
                script_pubkey: spk,
            }],
        };
        let txid = tx.compute_txid();
        let block = BlockId {
            height: 100,
            hash: BlockHash::from_byte_array([salt; 32]),
        };
        let cp = inner.wallet.latest_checkpoint().insert(block);
        let mut tu = TxUpdate::default();
        tu.txs = vec![std::sync::Arc::new(tx)];
        tu.anchors = [(
            ConfirmationBlockTime {
                block_id: block,
                confirmation_time: 1_700_000_000,
            },
            txid,
        )]
        .into();
        inner
            .wallet
            .apply_update(bdk_wallet::Update {
                chain: Some(cp),
                tx_update: tu,
                ..Default::default()
            })
            .unwrap();
        txid
    }

    use bdk_wallet::bitcoin::Txid;

    fn dest_spk() -> bdk_wallet::bitcoin::ScriptBuf {
        Address::from_str(DEST)
            .unwrap()
            .assume_checked()
            .script_pubkey()
    }

    fn all_signal_rbf(tx: &Transaction) -> bool {
        tx.input
            .iter()
            .all(|i| i.sequence.to_consensus_u32() <= 0xFFFF_FFFD)
    }

    fn fee_of(a_wallet: &Wallet, tx: &Transaction) -> u64 {
        a_wallet.calculate_fee(tx).unwrap().to_sat()
    }

    /// Send 40k to DEST at 3 sat/vB from a hot wallet holding one unconfirmed 100k coin.
    async fn sent_payment(a: &OnchainAccount) -> Transaction {
        fund(a, 100_000).await;
        let q = a.prepare_send(send_req(40_000)).await.unwrap();
        broadcast_offline(a, &q, None).await
    }

    #[tokio::test]
    async fn zero_conf_incoming_is_spendable_and_confirmed_preferred() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 100_000).await;
        let b = a.info().await.unwrap().balance;
        assert_eq!((b.confirmed, b.pending_in), (0, 100_000));
        // The only coin is unconfirmed and from someone else: still spendable.
        let q = a.prepare_send(send_req(90_000)).await.unwrap();
        assert!(finalizes(&a, &q.handle).await);

        // With a confirmed coin that covers it, that one is used first.
        let confirmed = fund_confirmed(&a, 1, 60_000, 77).await;
        let q = a.prepare_send(send_req(30_000)).await.unwrap();
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let ins: Vec<_> = psbt
            .unsigned_tx
            .input
            .iter()
            .map(|i| i.previous_output.txid)
            .collect();
        assert_eq!(ins, vec![confirmed]);
        // More than the confirmed coin: the unconfirmed one joins in.
        let q = a.prepare_send(send_req(120_000)).await.unwrap();
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        assert_eq!(psbt.unsigned_tx.input.len(), 2);
        // Not enough even with everything.
        assert!(matches!(
            a.prepare_send(send_req(200_000)).await,
            Err(Error::InsufficientFunds {
                available: 160_000,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn every_send_signals_rbf() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        for i in 0..4 {
            fund_at(&a, i, 40_000, 50 + i as u8).await;
        }
        let normal = a.prepare_send(send_req(30_000)).await.unwrap();
        let private = a.prepare_send(private_req(20_000, DEST)).await.unwrap();
        let mut max = send_req(0);
        max.send_max = true;
        max.amount_sat = None;
        let max = a.prepare_send(max).await.unwrap();
        for q in [normal, private, max] {
            let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
            assert!(all_signal_rbf(&psbt.unsigned_tx), "{:?}", psbt.unsigned_tx);
            let tx = broadcast_offline(&a, &q, None).await;
            assert!(all_signal_rbf(&tx));
            // Undo, so the next quote can use the same coins.
            a.inner
                .lock()
                .await
                .wallet
                .apply_evicted_txs([(tx.compute_txid(), now() + 1_000)]);
        }
    }

    #[tokio::test]
    async fn speed_up_replaces_with_higher_fee_and_same_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        let tx1 = sent_payment(&a).await;
        let txid1 = tx1.compute_txid().to_string();

        let d = a.tx_details(&txid1).await.unwrap();
        assert_eq!(d.confirmations, 0);
        assert!(d.can_speed_up && d.can_cancel);
        assert_eq!(d.speed_up_kind, Some(SpeedUpKind::Rbf));
        assert_eq!(d.vsize, tx1.vsize() as u64);
        let fee1 = d.fee_sat.unwrap();
        assert!(d.fee_rate.unwrap() >= 3.0);

        let q = a
            .prepare_bump(&txid1, BumpAction::SpeedUp, FeePriority::Custom(10))
            .await
            .unwrap();
        assert_eq!(q.amount_sat, 0);
        assert!(q.fee_sat > fee1 && q.needs_signature.is_none() && !q.payjoin);
        assert!(!q.notes.is_empty());
        let tx2 = broadcast_offline(&a, &q, None).await;
        assert!(all_signal_rbf(&tx2));
        assert_eq!(bump::shared_inputs(&tx1, &tx2), tx1.input.len());
        // Same payment output, only the change shrank.
        let pay = |t: &Transaction| {
            t.output
                .iter()
                .filter(|o| o.script_pubkey == dest_spk())
                .map(|o| o.value.to_sat())
                .collect::<Vec<_>>()
        };
        assert_eq!(pay(&tx2), vec![40_000]);
        assert_eq!(tx2.output.len(), tx1.output.len());
        let guard = a.inner.lock().await;
        let w = &guard.wallet;
        let fee2 = fee_of(w, &tx2);
        assert_eq!(fee2, q.fee_sat);
        // BIP125: higher rate, and absolute fee covers the old fee plus 1 sat/vB.
        assert!(fee2 >= fee1 + tx2.vsize() as u64);
        assert!(
            fee2 as f64 / tx2.vsize() as f64 >= 10.0,
            "fee {fee2}, {} vB",
            tx2.vsize()
        );
        drop(guard);

        // The replaced one is gone from history; the replacement is pending.
        let history = a.payments(10).await.unwrap();
        let ids: Vec<_> = history.iter().map(|p| p.id.clone()).collect();
        assert!(!ids.contains(&txid1), "{ids:?}");
        assert!(ids.contains(&tx2.compute_txid().to_string()));
        assert!(a.tx_details(&txid1).await.is_err());
        let b = a.info().await.unwrap().balance;
        assert_eq!(b.pending_out, 40_000 + fee2);

        // Too low a requested rate still yields a valid replacement.
        let txid2 = tx2.compute_txid().to_string();
        let q = a
            .prepare_bump(&txid2, BumpAction::SpeedUp, FeePriority::Custom(1))
            .await
            .unwrap();
        assert!(q.fee_sat >= fee2 + tx2.vsize() as u64);
    }

    #[tokio::test]
    async fn cancel_pays_everything_back_to_a_change_address() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        let tx1 = sent_payment(&a).await;
        let txid1 = tx1.compute_txid().to_string();
        let fee1 = fee_of(&a.inner.lock().await.wallet, &tx1);

        // Even a "slow" request is raised to what BIP125 needs.
        let q = a
            .prepare_bump(&txid1, BumpAction::Cancel, FeePriority::Custom(1))
            .await
            .unwrap();
        assert_eq!(q.amount_sat, 0);
        let tx2 = broadcast_offline(&a, &q, None).await;
        assert_eq!(tx2.input.len(), tx1.input.len());
        assert_eq!(bump::shared_inputs(&tx1, &tx2), tx1.input.len());
        assert_eq!(tx2.output.len(), 1);
        let guard = a.inner.lock().await;
        let w = &guard.wallet;
        assert!(matches!(
            w.derivation_of_spk(tx2.output[0].script_pubkey.clone()),
            Some((KeychainKind::Internal, _))
        ));
        let fee2 = fee_of(w, &tx2);
        assert_eq!(fee2, q.fee_sat);
        assert_eq!(tx2.output[0].value.to_sat(), 100_000 - fee2);
        assert!(fee2 >= fee1 + tx2.vsize() as u64);
        let rate = |f: u64, t: &Transaction| f as f64 / t.vsize() as f64;
        assert!(rate(fee2, &tx2) >= rate(fee1, &tx1) + 1.0);
        drop(guard);

        let ids: Vec<_> = a
            .payments(10)
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids.len(), 2, "{ids:?}"); // the funding coin and the cancel
        assert!(!ids.contains(&txid1));
        // Everything but the fee is ours again.
        let b = a.info().await.unwrap().balance;
        assert_eq!(b.confirmed + b.pending_in, 100_000 - fee2);
    }

    #[tokio::test]
    async fn cpfp_child_meets_the_package_rate() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 50_000).await;
        // Tell the wallet what the sender's input was worth: a 200 sat fee.
        let parent = {
            let mut inner = a.inner.lock().await;
            let t = inner
                .wallet
                .transactions()
                .next()
                .unwrap()
                .tx_node
                .tx
                .clone();
            inner.wallet.insert_txout(
                t.input[0].previous_output,
                TxOut {
                    value: Amount::from_sat(50_200),
                    script_pubkey: dest_spk(),
                },
            );
            t
        };
        let pid = parent.compute_txid().to_string();
        let d = a.tx_details(&pid).await.unwrap();
        assert!(d.can_speed_up && !d.can_cancel);
        assert_eq!(d.speed_up_kind, Some(SpeedUpKind::Cpfp));
        assert_eq!(d.fee_sat, Some(200));
        assert!(matches!(
            a.prepare_bump(&pid, BumpAction::Cancel, FeePriority::Custom(5))
                .await,
            Err(Error::Invalid(_))
        ));

        let q = a
            .prepare_bump(&pid, BumpAction::SpeedUp, FeePriority::Custom(20))
            .await
            .unwrap();
        assert_eq!(q.amount_sat, 0);
        let child = broadcast_offline(&a, &q, None).await;
        assert_eq!(child.input.len(), 1);
        assert_eq!(child.input[0].previous_output.txid, parent.compute_txid());
        assert_eq!(child.output.len(), 1);
        assert!(all_signal_rbf(&child));
        let child_fee = 50_000 - child.output[0].value.to_sat();
        assert_eq!(child_fee, q.fee_sat);
        let package = (200 + child_fee) as f64 / (parent.vsize() + child.vsize()) as f64;
        assert!(package >= 20.0, "package rate {package}");
        assert!(package < 21.0, "package rate {package}");
        {
            let guard = a.inner.lock().await;
            let w = &guard.wallet;
            assert!(matches!(
                w.derivation_of_spk(child.output[0].script_pubkey.clone()),
                Some((KeychainKind::Internal, _))
            ));
        }
        // The parent's output is now spent, so it can't be sped up again;
        // the child itself can (it's ours and replaceable).
        assert!(!a.tx_details(&pid).await.unwrap().can_speed_up);
        let cd = a
            .tx_details(&child.compute_txid().to_string())
            .await
            .unwrap();
        assert_eq!(cd.speed_up_kind, Some(SpeedUpKind::Rbf));

        // Already fast enough.
        assert!(matches!(
            a.prepare_bump(&pid, BumpAction::SpeedUp, FeePriority::Custom(1))
                .await,
            Err(Error::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn cpfp_errors_when_the_output_is_too_small() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 2_000).await;
        let pid = a
            .inner
            .lock()
            .await
            .wallet
            .transactions()
            .next()
            .unwrap()
            .tx_node
            .txid;
        let pid = pid.to_string();
        // The sender's fee is unknown: assumed zero, with a note.
        let d = a.tx_details(&pid).await.unwrap();
        assert_eq!((d.fee_sat, d.fee_rate), (None, None));
        let q = a
            .prepare_bump(&pid, BumpAction::SpeedUp, FeePriority::Custom(2))
            .await
            .unwrap();
        assert!(q.notes.iter().any(|n| n.contains("isn't known")));
        let e = a
            .prepare_bump(&pid, BumpAction::SpeedUp, FeePriority::Custom(50))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("aren't enough"), "{e}");
    }

    #[tokio::test]
    async fn confirmed_and_watch_only_transactions_cant_be_bumped() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = hot(dir.path());
        let txid = fund_confirmed(&a, 0, 30_000, 88).await.to_string();
        let d = a.tx_details(&txid).await.unwrap();
        assert_eq!(d.confirmations, 1);
        assert_eq!(d.block_height, Some(100));
        assert_eq!(d.block_time, Some(1_700_000_000));
        assert!(!d.can_speed_up && !d.can_cancel && d.speed_up_kind.is_none());
        assert!(a
            .prepare_bump(&txid, BumpAction::SpeedUp, FeePriority::Custom(5))
            .await
            .is_err());
        assert!(a.tx_details("nope").await.is_err());

        fund(&a, 10_000).await;
        let pending = a.payments(10).await.unwrap();
        let pending = &pending
            .iter()
            .find(|p| p.status == PaymentStatus::Pending)
            .unwrap()
            .id;
        a.custody = Custody::WatchOnly;
        let d = a.tx_details(pending).await.unwrap();
        assert!(!d.can_speed_up && !d.can_cancel);
        assert!(matches!(
            a.prepare_bump(pending, BumpAction::SpeedUp, FeePriority::Custom(5))
                .await,
            Err(Error::Unsupported(_))
        ));
    }

    #[tokio::test]
    async fn hardware_bumps_need_the_device_signature() {
        let dir = tempfile::tempdir().unwrap();
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let a = OnchainAccount::open(OnchainConfig {
            id: "coldcard".into(),
            name: "Coldcard".into(),
            network: Network::Bitcoin,
            db_path: dir.path().join("coldcard.db"),
            esplora_url: None,
            electrum_url: None,
            descriptors: descriptors::hot_single_sig(&master, Network::Bitcoin, 0).unwrap(),
            custody: Custody::Hardware {
                device: "Coldcard Q".into(),
                fingerprint: "73c5da0a".into(),
            },
            signer: None,
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        })
        .unwrap();
        // The "device" signs whatever PSBT it's shown.
        let device_sign = |b64: &str| {
            let mut p = OnchainAccount::psbt_from_b64(b64).unwrap();
            let secp = bdk_wallet::bitcoin::secp256k1::Secp256k1::new();
            p.sign(&master, &secp).unwrap();
            p.to_string()
        };
        fund(&a, 100_000).await;
        let q = a.prepare_send(send_req(40_000)).await.unwrap();
        let unsigned = q.needs_signature.clone().unwrap();
        let tx1 = broadcast_offline(&a, &q, Some(device_sign(&unsigned.psbt_base64))).await;
        let txid1 = tx1.compute_txid().to_string();

        for action in [BumpAction::SpeedUp, BumpAction::Cancel] {
            let q = a
                .prepare_bump(&txid1, action, FeePriority::Custom(8))
                .await
                .unwrap();
            let unsigned = q.needs_signature.clone().expect("needs the device");
            assert_eq!(unsigned.signatures_needed, 1);
            assert_eq!(q.amount_sat, 0);
            // Without the device signature it can't go out.
            let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
            assert!(a.sign_and_finalize(psbt.clone(), None).await.is_err());
            let (_, _) = a
                .sign_and_finalize(psbt, Some(device_sign(&unsigned.psbt_base64)))
                .await
                .unwrap();
        }
    }

    // --- BitBox02 ------------------------------------------------------------

    /// A hardware account on the "abandon … about" seed, as a BitBox02 adds it.
    fn bitbox_account(dir: &std::path::Path, script: bitbox::ScriptKind) -> OnchainAccount {
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        let path = format!("m/{}'/0'/0'", script.purpose());
        let key = descriptors::key_expression(&master, &path).unwrap();
        let xpub = key.split_once(']').unwrap().1;
        let desc = bitbox::descriptor(script, Network::Bitcoin, "73c5da0a", 0, xpub).unwrap();
        OnchainAccount::open(OnchainConfig {
            id: "bitbox".into(),
            name: "BitBox02".into(),
            network: Network::Bitcoin,
            db_path: dir.join("bitbox.db"),
            esplora_url: None,
            electrum_url: None,
            descriptors: descriptors::import(&desc, Network::Bitcoin).unwrap(),
            custody: Custody::Hardware {
                device: "BitBox02".into(),
                fingerprint: "73c5da0a".into(),
            },
            signer: None,
            payjoin_receive: false,
            payjoin_dir: None,
            group: None,
            account_index: None,
        })
        .unwrap()
    }

    /// The PSBT a hardware account hands to the device has everything the
    /// BitBox02 needs, and its signatures go through the normal resume path.
    #[tokio::test]
    async fn bitbox_psbts_carry_what_the_device_needs() {
        use bdk_wallet::bitcoin::bip32::Fingerprint;
        let ours = Fingerprint::from_str("73c5da0a").unwrap();
        let master = Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap();
        for script in [bitbox::ScriptKind::Wpkh, bitbox::ScriptKind::Tr] {
            let dir = tempfile::tempdir().unwrap();
            let a = bitbox_account(dir.path(), script);
            fund(&a, 100_000).await;
            let q = a.prepare_send(send_req(40_000)).await.unwrap();
            let unsigned = q.needs_signature.clone().expect("needs the device");
            let psbt = OnchainAccount::psbt_from_b64(&unsigned.psbt_base64).unwrap();

            bitbox::check_psbt(&psbt, ours).unwrap();
            assert!(!bitbox::fully_signed(&psbt));
            // A different device is turned away before anything is shown.
            assert!(bitbox::check_psbt(&psbt, Fingerprint::from([1, 2, 3, 4])).is_err());

            // Change carries its key origin, so the device shows it as change.
            let change: Vec<_> = psbt
                .outputs
                .iter()
                .filter_map(|o| match script {
                    bitbox::ScriptKind::Wpkh => o.bip32_derivation.values().next().cloned(),
                    bitbox::ScriptKind::Tr => {
                        o.tap_key_origins.values().next().map(|(_, s)| s.clone())
                    }
                })
                .collect();
            assert_eq!(change.len(), 1, "{script:?}");
            let (fp, path) = &change[0];
            assert_eq!(*fp, ours);
            let path: Vec<u32> = path.into_iter().map(|c| u32::from(*c)).collect();
            assert_eq!(
                path[..4],
                [script.purpose() | 0x8000_0000, 0x8000_0000, 0x8000_0000, 1]
            );

            // SegWit v0 inputs need their previous transactions; Taproot doesn't.
            let mut stripped = psbt.clone();
            for i in &mut stripped.inputs {
                i.non_witness_utxo = None;
            }
            assert_eq!(
                bitbox::check_psbt(&stripped, ours).is_ok(),
                script == bitbox::ScriptKind::Tr
            );
            // Jade reads amounts from the witness UTXOs alone.
            bitbox::check_psbt_on(&bitbox::JADE, &psbt, ours).unwrap();
            bitbox::check_psbt_on(&bitbox::JADE, &stripped, ours).unwrap();
            let wrong =
                bitbox::check_psbt_on(&bitbox::JADE, &psbt, Fingerprint::from([1, 2, 3, 4]));
            assert!(wrong.unwrap_err().to_string().contains("Connect the Jade"));

            // Stand in for the device: add signatures to the same PSBT.
            let mut signed = psbt.clone();
            let secp = bdk_wallet::bitcoin::secp256k1::Secp256k1::new();
            signed.sign(&master, &secp).unwrap();
            assert!(bitbox::fully_signed(&signed));
            broadcast_offline(&a, &q, Some(signed.to_string())).await;
        }
    }

    // --- labels, freezing and coin control ---------------------------------

    /// The outpoints a quote spends, sorted.
    fn inputs_of(q: &SendQuote) -> Vec<String> {
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let mut v: Vec<String> = psbt
            .unsigned_tx
            .input
            .iter()
            .map(|i| i.previous_output.to_string())
            .collect();
        v.sort();
        v
    }

    /// The outpoint of our only coin worth `sats`.
    async fn coin(a: &OnchainAccount, sats: u64) -> String {
        let all = a.list_utxos().await.unwrap();
        let mut m = all.iter().filter(|u| u.amount_sat == sats);
        let u = m.next().expect("coin");
        assert!(m.next().is_none());
        u.outpoint.clone()
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[tokio::test]
    async fn labels_inherit_and_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        let r = a
            .receive(ReceiveRequest {
                method: Method::BitcoinAddress,
                amount_sat: Some(100_000),
                description: Some(" From Alice ".into()),
            })
            .await
            .unwrap();
        // The description isn't put in the request itself.
        assert_eq!(
            r.request,
            "bitcoin:BC1QCR8TE4KR609GCAWUTMRZA0J4XV80JY8Z306FYU?amount=0.001"
        );
        fund_at(&a, 0, 100_000, 61).await;

        // Address label → coin, and → the incoming payment.
        let coins = a.list_utxos().await.unwrap();
        assert_eq!(coins.len(), 1);
        let c = &coins[0];
        assert_eq!(c.address, "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu");
        assert_eq!(c.label.as_deref(), Some("From Alice"));
        assert_eq!((c.amount_sat, c.confirmations), (100_000, 0));
        assert!(!c.frozen && !c.change);
        assert_eq!(c.outpoint, format!("{}:{}", c.txid, c.vout));
        let incoming = a.payments(10).await.unwrap();
        assert_eq!(incoming[0].description.as_deref(), Some("From Alice"));

        // Send note → transaction label → its change.
        let mut req = send_req(30_000);
        req.note = Some("Rent".into());
        let q = a.prepare_send(req).await.unwrap();
        let tx = broadcast_offline(&a, &q, None).await;
        let txid = tx.compute_txid().to_string();
        let coins = a.list_utxos().await.unwrap();
        assert_eq!(coins.len(), 1);
        let change = coins[0].clone();
        assert!(change.change);
        assert_eq!(change.txid, txid);
        assert_eq!(change.label.as_deref(), Some("Rent"));
        let history = a.payments(10).await.unwrap();
        let sent = history.iter().find(|p| p.id == txid).unwrap();
        assert_eq!(sent.direction, Direction::Outgoing);
        assert_eq!(sent.description.as_deref(), Some("Rent"));

        // A coin's own label wins; removing it falls back to the tx's.
        a.set_label(LabelKind::Output, &change.outpoint, Some("Mine".into()))
            .await
            .unwrap();
        assert_eq!(
            a.list_utxos().await.unwrap()[0].label.as_deref(),
            Some("Mine")
        );
        a.set_label(LabelKind::Output, &change.outpoint, Some("".into()))
            .await
            .unwrap();
        assert_eq!(
            a.list_utxos().await.unwrap()[0].label.as_deref(),
            Some("Rent")
        );
        // A tx label on the incoming payment replaces the address label there.
        let funding = history.iter().find(|p| p.id != txid).unwrap().id.clone();
        a.set_label(LabelKind::Tx, &funding, Some("Salary".into()))
            .await
            .unwrap();
        a.set_frozen(&change.outpoint, true).await.unwrap();
        assert!(a
            .set_label(LabelKind::Address, "tb1qnope", None)
            .await
            .is_err());
        assert!(a.set_frozen("nope", true).await.is_err());

        // Everything is still there after reopening.
        drop(a);
        let a = hot(dir.path());
        let coins = a.list_utxos().await.unwrap();
        assert_eq!(coins.len(), 1);
        assert_eq!(coins[0].label.as_deref(), Some("Rent"));
        assert!(coins[0].frozen);
        let history = a.payments(10).await.unwrap();
        let desc = |id: &str| {
            history
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .description
                .clone()
        };
        assert_eq!(desc(&txid).as_deref(), Some("Rent"));
        assert_eq!(desc(&funding).as_deref(), Some("Salary"));
        assert!(dir.path().join("savings.labels.json").exists());
    }

    #[tokio::test]
    async fn frozen_coins_are_skipped_unless_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund_at(&a, 0, 60_000, 71).await;
        fund_at(&a, 1, 50_000, 72).await;
        let big = coin(&a, 60_000).await;
        let small = coin(&a, 50_000).await;
        a.set_frozen(&big, true).await.unwrap();
        // Still counts as owned.
        assert_eq!(a.info().await.unwrap().balance.pending_in, 110_000);

        // Normal send: only the unfrozen coin, even when the frozen one fits better.
        let q = a.prepare_send(send_req(40_000)).await.unwrap();
        assert_eq!(inputs_of(&q), vec![small.clone()]);
        assert!(matches!(
            a.prepare_send(send_req(55_000)).await,
            Err(Error::InsufficientFunds {
                available: 50_000,
                ..
            })
        ));
        // Send max leaves the frozen coin alone.
        let mut max = send_req(0);
        max.send_max = true;
        max.amount_sat = None;
        let q = a.prepare_send(max).await.unwrap();
        assert_eq!(inputs_of(&q), vec![small.clone()]);
        // Private needs two unfrozen addresses.
        assert!(a.prepare_send(private_req(10_000, DEST)).await.is_err());

        // Chosen by hand, a frozen coin is spent.
        let mut req = send_req(55_000);
        req.coins = Some(vec![big.clone()]);
        let q = a.prepare_send(req).await.unwrap();
        assert_eq!(inputs_of(&q), vec![big.clone()]);
        assert!(finalizes(&a, &q.handle).await);

        // Unfrozen, it's back in the pool.
        a.set_frozen(&big, false).await.unwrap();
        assert!(a.prepare_send(send_req(55_000)).await.is_ok());
        assert!(!a.list_utxos().await.unwrap().iter().any(|u| u.frozen));
    }

    #[tokio::test]
    async fn coin_control_spends_exactly_the_chosen_coins() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund_at(&a, 0, 40_000, 81).await;
        fund_at(&a, 1, 30_000, 82).await;
        fund_at(&a, 2, 20_000, 83).await;
        let (c40, c30, c20) = (
            coin(&a, 40_000).await,
            coin(&a, 30_000).await,
            coin(&a, 20_000).await,
        );
        // Every coin is listed, unconfirmed ones included.
        assert_eq!(a.list_utxos().await.unwrap().len(), 3);

        // Both chosen coins are spent, though one would do.
        let mut req = send_req(10_000);
        req.coins = Some(vec![c20.clone(), c30.clone()]);
        let q = a.prepare_send(req).await.unwrap();
        assert_eq!(inputs_of(&q), sorted(vec![c20.clone(), c30.clone()]));
        assert_eq!(q.amount_sat, 10_000);
        assert!(finalizes(&a, &q.handle).await);

        // Not enough in the chosen coins: a clear error, no silent top-up.
        let mut req = send_req(25_000);
        req.coins = Some(vec![c20.clone()]);
        let e = a.prepare_send(req).await.unwrap_err();
        assert!(matches!(e, Error::Invalid(_)), "{e}");
        assert!(e.to_string().contains("chosen coins"), "{e}");
        // Unknown or malformed coins are refused.
        for bad in [
            vec!["nope".to_string()],
            vec![format!("{}:0", "ab".repeat(32))],
            vec![],
        ] {
            let mut req = send_req(1_000);
            req.coins = Some(bad);
            assert!(matches!(a.prepare_send(req).await, Err(Error::Invalid(_))));
        }

        // Send max drains exactly the chosen coins into one output.
        let mut max = send_req(0);
        max.send_max = true;
        max.amount_sat = None;
        max.coins = Some(vec![c40.clone(), c20.clone()]);
        let q = a.prepare_send(max).await.unwrap();
        assert_eq!(inputs_of(&q), sorted(vec![c40.clone(), c20.clone()]));
        let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
        assert_eq!(psbt.unsigned_tx.output.len(), 1);
        assert_eq!(psbt.unsigned_tx.output[0].script_pubkey, dest_spk());
        assert_eq!(q.amount_sat + q.fee_sat, 60_000);

        // Private: planned only over the chosen coins.
        let mut req = private_req(10_000, DEST);
        req.coins = Some(vec![c40.clone(), c30.clone()]);
        let q = a.prepare_send(req).await.unwrap();
        assert!(q.private);
        assert!(inputs_of(&q).iter().all(|i| *i == c40 || *i == c30));
        let mut req = private_req(10_000, DEST);
        req.coins = Some(vec![c40.clone()]);
        assert!(a.prepare_send(req).await.is_err());
    }

    #[tokio::test]
    async fn speed_up_keeps_the_label() {
        let dir = tempfile::tempdir().unwrap();
        let a = hot(dir.path());
        fund(&a, 100_000).await;
        let mut req = send_req(40_000);
        req.note = Some("Laptop".into());
        let q = a.prepare_send(req).await.unwrap();
        let tx1 = broadcast_offline(&a, &q, None).await;
        let q = a
            .prepare_bump(
                &tx1.compute_txid().to_string(),
                BumpAction::SpeedUp,
                FeePriority::Custom(10),
            )
            .await
            .unwrap();
        let tx2 = broadcast_offline(&a, &q, None).await;
        let txid2 = tx2.compute_txid().to_string();
        let p = a.payments(10).await.unwrap();
        let p = p.iter().find(|p| p.id == txid2).unwrap();
        assert_eq!(p.description.as_deref(), Some("Laptop"));
        let change = a.list_utxos().await.unwrap();
        assert_eq!(change.len(), 1);
        assert_eq!(change[0].txid, txid2);
        assert_eq!(change[0].label.as_deref(), Some("Laptop"));
    }

    // ── ordinary accounts, pinned ──────────────────────────────────────────
    //
    // What hot, hardware, watch-only and multisig accounts build, sign and
    // report, written out in a form that doesn't depend on the builder's
    // random ordering (inputs and outputs sorted; signatures left out, since
    // they follow the ordering). The same text, run against 0.1.91's code
    // and against this one, must come out identical.

    fn pin_psbt(p: &Psbt) -> String {
        let tx = &p.unsigned_tx;
        let mut ins: Vec<String> = tx
            .input
            .iter()
            .zip(&p.inputs)
            .map(|(i, pi)| {
                format!(
                    "in {} seq={:x} wutxo={:?} nwutxo={:?} bip32={:?} signed_by={:?} ws={:?} rs={:?} sighash={:?} tapkeys={:?} tapint={:?} final={}",
                    i.previous_output,
                    i.sequence.0,
                    pi.witness_utxo.as_ref().map(|o| (o.value.to_sat(), o.script_pubkey.to_hex_string())),
                    pi.non_witness_utxo.as_ref().map(|t| t.compute_txid()),
                    pi.bip32_derivation,
                    pi.partial_sigs.keys().collect::<Vec<_>>(),
                    pi.witness_script.as_ref().map(|s| s.to_hex_string()),
                    pi.redeem_script.as_ref().map(|s| s.to_hex_string()),
                    pi.sighash_type,
                    pi.tap_key_origins.keys().collect::<Vec<_>>(),
                    pi.tap_internal_key,
                    pi.final_script_witness.is_some() || pi.final_script_sig.is_some(),
                )
            })
            .collect();
        ins.sort();
        let mut outs: Vec<String> = tx
            .output
            .iter()
            .zip(&p.outputs)
            .map(|(o, po)| {
                format!(
                    "out {} {} bip32={:?} ws={:?} rs={:?}",
                    o.script_pubkey.to_hex_string(),
                    o.value.to_sat(),
                    po.bip32_derivation,
                    po.witness_script.as_ref().map(|s| s.to_hex_string()),
                    po.redeem_script.as_ref().map(|s| s.to_hex_string()),
                )
            })
            .collect();
        outs.sort();
        format!("v={} lock={}\n{}\n{}\n", tx.version, tx.lock_time, ins.join("\n"), outs.join("\n"))
    }

    fn pin_quote(q: &SendQuote) -> String {
        let (psbt, pj) = OnchainAccount::decode_handle(&q.handle).unwrap();
        let mut s = format!(
            "amount={} fee={} method={:?} private={} payjoin={} uri={:?} needs={:?} notes={:?} parts={}\n{}",
            q.amount_sat,
            q.fee_sat,
            q.method,
            q.private,
            q.payjoin,
            pj,
            q.needs_signature.as_ref().map(|n| n.signatures_needed),
            q.notes,
            q.parts.len(),
            pin_psbt(&psbt),
        );
        if let Some(n) = &q.needs_signature {
            s += "exported:\n";
            s += &pin_psbt(&OnchainAccount::psbt_from_b64(&n.psbt_base64).unwrap());
        }
        s
    }

    /// A finished transaction: its parts, sorted; each input's public key
    /// (the last witness item) in place of its signature.
    fn pin_tx(tx: &Transaction) -> String {
        let mut ins: Vec<String> = tx
            .input
            .iter()
            .map(|i| {
                format!(
                    "in {} seq={:x} sig={} witness_items={} last={}",
                    i.previous_output,
                    i.sequence.0,
                    i.script_sig.to_hex_string(),
                    i.witness.len(),
                    i.witness.last().map(|w| if w.len() == 33 { w.iter().map(|b| format!("{b:02x}")).collect::<String>() } else { format!("{} bytes", w.len()) }).unwrap_or_default(),
                )
            })
            .collect();
        ins.sort();
        let mut outs: Vec<String> = tx.output.iter().map(|o| format!("out {} {}", o.script_pubkey.to_hex_string(), o.value.to_sat())).collect();
        outs.sort();
        format!("v={} lock={}\n{}\n{}\n", tx.version, tx.lock_time, ins.join("\n"), outs.join("\n"))
    }

    async fn pin_account(a: &OnchainAccount) -> String {
        // On purpose, since 0.1.93: a hot account of this device's phrase
        // also says it can pay reusable (silent payment) addresses. That
        // one word is taken out here; everything else must match 0.1.91.
        let info = serde_json::to_string(&a.info().await.unwrap())
            .unwrap()
            .replace(r#""pays":["bitcoinAddress","silentPayment"]"#, r#""pays":["bitcoinAddress"]"#);
        let mut pays: Vec<String> = a
            .payments(50)
            .await
            .unwrap()
            .iter()
            .map(|p| {
                let mut v = serde_json::to_value(p).unwrap();
                // Unconfirmed ones are stamped with the time the test ran.
                v.as_object_mut().unwrap().remove("timestamp");
                v.to_string()
            })
            .collect();
        pays.sort();
        let mut coins: Vec<String> = a.list_utxos().await.unwrap().iter().map(|u| serde_json::to_string(u).unwrap()).collect();
        coins.sort();
        format!("info {info}\npayments\n{}\ncoins\n{}\n", pays.join("\n"), coins.join("\n"))
    }

    async fn pin_everything() -> String {
        use std::fmt::Write;
        let dir = tempfile::tempdir().unwrap();
        let master = Seed::from_phrase(ABANDON).unwrap().master_xpriv(Network::Bitcoin).unwrap();
        let mut out = String::new();
        // Transactions built here get a different id each run (their parts
        // are ordered at random), so they go by a name instead.
        let mut built: Vec<(String, String)> = Vec::new();
        let other = |name: &str, custody: Custody, signer: Option<Xpriv>, descriptors: DescriptorPair| {
            OnchainAccount::open(OnchainConfig {
                id: name.into(),
                name: name.into(),
                network: Network::Bitcoin,
                db_path: dir.path().join(format!("{name}.db")),
                esplora_url: None,
                electrum_url: None,
                descriptors,
                custody,
                signer,
                payjoin_receive: false,
                payjoin_dir: None,
                group: None,
                account_index: None,
            })
            .unwrap()
        };
        let coin_req = |sats: u64, coins: Vec<String>| SendRequest { coins: Some(coins), ..send_req(sats) };
        let max_req = || SendRequest { amount_sat: None, send_max: true, ..send_req(0) };

        // Hot: one coin; two coins both needed; everything; a coin picked by
        // hand; signed and sent; then sped up and cancelled.
        {
            let d = dir.path().join("hot");
            std::fs::create_dir_all(&d).unwrap();
            let a = hot(&d);
            let first = fund_confirmed(&a, 0, 150_000, 1).await;
            writeln!(out, "## hot, one coin, 40,000\n{}", pin_quote(&a.prepare_send(send_req(40_000)).await.unwrap())).unwrap();
            let second = fund_confirmed(&a, 1, 80_000, 2).await;
            writeln!(out, "## hot, two coins, 200,000\n{}", pin_quote(&a.prepare_send(send_req(200_000)).await.unwrap())).unwrap();
            writeln!(out, "## hot, everything\n{}", pin_quote(&a.prepare_send(max_req()).await.unwrap())).unwrap();
            writeln!(out, "## hot, the second coin by hand, 30,000\n{}", pin_quote(&a.prepare_send(coin_req(30_000, vec![format!("{second}:0")])).await.unwrap())).unwrap();
            writeln!(out, "## hot, too much\n{:?}", a.prepare_send(send_req(900_000)).await.map(|_| ()).map_err(|e| e.to_string())).unwrap();
            let mut labelled = coin_req(60_000, vec![format!("{first}:0")]);
            labelled.note = Some("rent".into());
            let q = a.prepare_send(labelled).await.unwrap();
            let tx = broadcast_offline(&a, &q, None).await;
            built.push((tx.compute_txid().to_string(), "HOT-SENT".into()));
            writeln!(out, "## hot, sent\n{}{}", pin_tx(&tx), pin_account(&a).await).unwrap();
            let txid = tx.compute_txid().to_string();
            let mut details = serde_json::to_value(a.tx_details(&txid).await.unwrap()).unwrap();
            // To the byte, these follow the signature's length (71 or 72 bytes).
            details.as_object_mut().unwrap().remove("feeRate");
            details.as_object_mut().unwrap().remove("vsize");
            writeln!(out, "## hot, details\n{details}").unwrap();
            for action in [BumpAction::SpeedUp, BumpAction::Cancel] {
                let q = a.prepare_bump(&txid, action, FeePriority::Custom(12)).await.unwrap();
                writeln!(out, "## hot, {action:?}\n{}", pin_quote(&q)).unwrap();
            }
            let q = a.prepare_bump(&txid, BumpAction::SpeedUp, FeePriority::Custom(12)).await.unwrap();
            let tx2 = broadcast_offline(&a, &q, None).await;
            built.push((tx2.compute_txid().to_string(), "HOT-SPED-UP".into()));
            writeln!(out, "## hot, sped up\n{}{}", pin_tx(&tx2), pin_account(&a).await).unwrap();
        }

        // Hardware (a Coldcard-style native segwit account) and watch-only.
        let single = descriptors::hot_single_sig(&master, Network::Bitcoin, 0).unwrap();
        for (name, custody) in [
            ("hardware", Custody::Hardware { device: "Coldcard Q".into(), fingerprint: "73c5da0a".into() }),
            ("watch", Custody::WatchOnly),
        ] {
            let a = other(name, custody, None, single.clone());
            fund_confirmed(&a, 0, 150_000, 3).await;
            fund_confirmed(&a, 1, 80_000, 4).await;
            for (what, r) in [("200,000", send_req(200_000)), ("everything", max_req())] {
                let q = a.prepare_send(r).await;
                writeln!(out, "## {name}, {what}\n{}", match &q { Ok(q) => pin_quote(q), Err(e) => format!("refused: {e}\n") }).unwrap();
            }
            if name == "hardware" {
                // The "device" signs; the wallet finishes and records it.
                let q = a.prepare_send(send_req(200_000)).await.unwrap();
                let mut p = OnchainAccount::psbt_from_b64(&q.needs_signature.as_ref().unwrap().psbt_base64).unwrap();
                p.sign(&master, &bdk_wallet::bitcoin::secp256k1::Secp256k1::new()).unwrap();
                let tx = broadcast_offline(&a, &q, Some(p.to_string())).await;
                built.push((tx.compute_txid().to_string(), "HARDWARE-SENT".into()));
                writeln!(out, "## hardware, sent\n{}", pin_tx(&tx)).unwrap();
                let txid = tx.compute_txid().to_string();
                for action in [BumpAction::SpeedUp, BumpAction::Cancel] {
                    let q = a.prepare_bump(&txid, action, FeePriority::Custom(12)).await.unwrap();
                    writeln!(out, "## hardware, {action:?}\n{}", pin_quote(&q)).unwrap();
                }
            }
            writeln!(out, "## {name}, account\n{}", pin_account(&a).await).unwrap();
        }

        // BitBox02, taproot: what its PSBT carries.
        {
            let d = dir.path().join("bitbox");
            std::fs::create_dir_all(&d).unwrap();
            let a = bitbox_account(&d, bitbox::ScriptKind::Tr);
            fund_confirmed(&a, 0, 150_000, 5).await;
            writeln!(out, "## bitbox taproot, 40,000\n{}", pin_quote(&a.prepare_send(send_req(40_000)).await.unwrap())).unwrap();
        }

        // A 2-of-2 vault with this phone's key in it.
        {
            let theirs = Seed::from_phrase("legal winner thank year wave sausage worth useful legal winner thank yellow").unwrap().master_xpriv(Network::Bitcoin).unwrap();
            let keys = [
                descriptors::multisig_cosigner_key(&master, Network::Bitcoin, 0).unwrap(),
                descriptors::multisig_cosigner_key(&theirs, Network::Bitcoin, 0).unwrap(),
            ];
            let pair = descriptors::multisig(2, &keys).unwrap();
            let custody = Custody::Multisig { threshold: 2, total: 2, local_signers: 1 };
            let a = other("vault", custody.clone(), Some(master), pair.clone());
            let cosigner = other("cosigner", custody, Some(theirs), pair);
            fund_confirmed(&a, 0, 150_000, 6).await;
            fund_confirmed(&a, 1, 80_000, 7).await;
            let q = a.prepare_send(send_req(200_000)).await.unwrap();
            writeln!(out, "## vault, 200,000\n{}", pin_quote(&q)).unwrap();
            let mut theirs_psbt = OnchainAccount::psbt_from_b64(&q.needs_signature.as_ref().unwrap().psbt_base64).unwrap();
            cosigner.sign_locally(&mut theirs_psbt).unwrap();
            let tx = broadcast_offline(&a, &q, Some(theirs_psbt.to_string())).await;
            built.push((tx.compute_txid().to_string(), "VAULT-SENT".into()));
            writeln!(out, "## vault, sent\n{}{}", pin_tx(&tx), pin_account(&a).await).unwrap();
        }
        for (txid, name) in &built {
            for vout in 0..4 {
                out = out.replace(&format!("{txid}:{vout}"), &format!("{name}:*"));
                out = out.replace(&format!("\"txid\":\"{txid}\",\"vout\":{vout}"), &format!("\"txid\":\"{name}\",\"vout\":\"*\""));
            }
            out = out.replace(txid, name);
        }
        out
    }

    fn pin_hash(text: &str) -> String {
        use bdk_wallet::bitcoin::hashes::{sha256, Hash};
        sha256::Hash::hash(text.as_bytes()).to_string()
    }

    /// Hot, hardware, watch-only and vault accounts build, sign and report
    /// exactly what 0.1.91 did. The fixture was written by this same test
    /// text running on 0.1.91's code (commit cdb2ece), before silent
    /// payments touched the send path. It only changes on purpose.
    #[tokio::test]
    async fn ordinary_accounts_are_exactly_as_in_0_1_91() {
        let now = pin_everything().await;
        let then = include_str!("../tests/fixtures/ordinary-accounts-0.1.91.txt");
        if now != then {
            for (i, (a, b)) in then.lines().zip(now.lines()).enumerate() {
                if a != b {
                    panic!("line {} differs from 0.1.91:\n  then: {a}\n  now:  {b}", i + 1);
                }
            }
            panic!("differs from 0.1.91 in length: {} lines then, {} now", then.lines().count(), now.lines().count());
        }
        assert_eq!(pin_hash(&now), "69dc173a29f717fe7868575d9641e78c58468026ab379031ecacc26b8481b0f4");
    }
}
