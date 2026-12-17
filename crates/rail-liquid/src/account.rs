//! The Liquid account: holds L-BTC on keys from the recovery phrase.
//!
//! Built on Blockstream's LWK (`lwk_wollet` watches and builds, `lwk_signer`
//! signs). The chain server is an Esplora, reached through this crate's own
//! HTTP client so it follows the Tor switch like everything else here.
//!
//! LWK brings `elements` 0.27; the swap half of this crate uses 0.26 from
//! `boltz-client`. Nothing here shares a type with it: addresses and
//! transactions cross as text.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use lwk_common::Signer;
use lwk_signer::SwSigner;
use lwk_wollet::clients::blocking::BlockchainBackend;
use lwk_wollet::History;
use lwk_wollet::elements::encode::{deserialize, serialize_hex};
use lwk_wollet::elements::pset::PartiallySignedTransaction;
use lwk_wollet::elements::{Address, AddressParams, BlockHash, BlockHeader, Script, Transaction, Txid};
use lwk_wollet::{Network as ElementsNetwork, Wollet, WolletBuilder, WolletDescriptor};
use parking_lot::Mutex;
use serde::Deserialize;
use sessions_core::{
    AccountId, AccountInfo, Balance, Custody, Direction, Error, Method, Network, Payment,
    PaymentRequest, PaymentStatus, Rail, RailKind, ReceiveRequest, ReceiveTarget, Result,
    SendQuote, SendRequest,
};

use crate::esplora::{Broadcast, Esplora};

/// Blockstream's public Esplora for Liquid: the same server the swaps use.
pub const DEFAULT_LIQUID_ESPLORA: &str = "https://blockstream.info/liquid/api";
const DEFAULT_LIQUID_TESTNET_ESPLORA: &str = "https://blockstream.info/liquidtestnet/api";

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
// Pacing. Blockstream's public server allows each IP address 700 requests
// an hour (and answers 429 past that). A full read of the chain asks about
// 40 addresses, one request each, so full reads are rare; in between, the
// account asks one small question at a time about the things it is
// actually waiting for.
//
/// A full read, when nothing is expected: about 120 requests an hour.
const SCAN_EVERY: Duration = Duration::from_secs(20 * 60);
/// A full read a person asked for is allowed this often.
const SCAN_ASKED_EVERY: Duration = Duration::from_secs(30);
/// One question about each thing being waited for (an address that was
/// shown, a payment not yet in a block), this often...
const WATCH_EVERY: Duration = Duration::from_secs(20);
/// ...for this long after it was last of interest.
const WATCH_FOR: Duration = Duration::from_secs(10 * 60);
/// One address and one payment are waited for at a time (the newest of each).
#[cfg(test)]
const WATCH_MAX: usize = 2;
/// Opening the wallet reads the chain afresh, unless it was read this
/// recently (opening and closing the app shouldn't cost 40 requests a time).
const SCAN_ON_OPEN_AFTER: Duration = Duration::from_secs(5 * 60);
/// After the server says "too many requests", it isn't asked for this long.
const BACK_OFF: Duration = Duration::from_secs(10 * 60);
/// How many requests go to the server at once.
const AT_ONCE: usize = 2;
/// A quote is good for this long.
const QUOTE_TTL: Duration = Duration::from_secs(10 * 60);

fn rail(e: impl std::fmt::Display) -> Error {
    Error::rail("Liquid", e)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct LiquidConfig {
    pub id: AccountId,
    pub name: String,
    pub network: Network,
    /// The account's own phrase: a BIP85 child of the wallet's.
    pub mnemonic: String,
    /// Folder for what the account has learned from the chain. Empty: keep
    /// nothing (a private account).
    pub db_path: PathBuf,
    /// Esplora base address, when not the default.
    pub esplora: Option<String>,
}

struct Quote {
    pset: PartiallySignedTransaction,
    made: Instant,
    note: Option<String>,
}

type Notify = Arc<dyn Fn(&AccountId) + Send + Sync>;

pub struct LiquidAccount {
    id: AccountId,
    name: Mutex<String>,
    network: ElementsNetwork,
    wollet: Arc<Mutex<Wollet>>,
    signer: SwSigner,
    esplora: Esplora,
    /// When the chain was last read, and whether that worked.
    last_scan: Mutex<Option<Instant>>,
    /// What the account is waiting for, and when each was last asked about.
    watching: Mutex<Vec<Watch>>,
    /// Set when the server said "too many requests": nothing is asked
    /// until then.
    quiet_until: Mutex<Option<Instant>>,
    scanned_once: Mutex<bool>,
    scan_error: Mutex<Option<String>>,
    /// One read of the chain at a time.
    scanning: tokio::sync::Mutex<()>,
    quotes: Mutex<HashMap<String, Quote>>,
    notes: Mutex<Notes>,
    notes_path: Option<PathBuf>,
    /// Where the time of the last full read is kept (see `SCAN_ON_OPEN_AFTER`).
    scanned_at_path: Option<PathBuf>,
    notify: Mutex<Option<Notify>>,
    /// Transactions the server listed for an address on screen that a full
    /// read then didn't count as ours (another asset, or not readable with
    /// our keys). Remembered so they don't set off a full read every time.
    not_ours: Mutex<HashSet<String>>,
}

/// What the user called their payments, by transaction id. Local to the
/// device, like the rest of the account's folder.
#[derive(Default, serde::Serialize, Deserialize)]
struct Notes {
    #[serde(default)]
    by_txid: HashMap<String, String>,
}

/// The `ct(slip77(…),elwpkh(…))` descriptor LWK's own apps (and Aqua,
/// Green's single-sig) use for a phrase: native segwit at `m/84'/1776'/0'`.
pub fn descriptor_for(mnemonic: &str, network: Network) -> Result<String> {
    let signer = SwSigner::new_with_network(mnemonic, elements_network(network)).map_err(rail)?;
    lwk_common::singlesig_desc(
        &signer,
        lwk_common::Singlesig::Wpkh,
        lwk_common::DescriptorBlindingKey::Slip77,
    )
    .map_err(rail)
}

fn elements_network(network: Network) -> ElementsNetwork {
    match network {
        Network::Bitcoin => ElementsNetwork::Liquid,
        Network::Testnet | Network::Signet => ElementsNetwork::TestnetLiquid,
        Network::Regtest => ElementsNetwork::default_regtest(),
    }
}

impl LiquidAccount {
    pub fn open(cfg: LiquidConfig) -> Result<Self> {
        let network = elements_network(cfg.network);
        let signer = SwSigner::new_with_network(&cfg.mnemonic, network).map_err(rail)?;
        let descriptor = WolletDescriptor::from_str(&descriptor_for(&cfg.mnemonic, cfg.network)?)
            .map_err(rail)?;
        let memory = cfg.db_path.as_os_str().is_empty();
        let builder = WolletBuilder::new(network, descriptor);
        let wollet = if memory {
            builder.build()
        } else {
            std::fs::create_dir_all(&cfg.db_path).map_err(|e| Error::Storage(e.to_string()))?;
            builder.with_legacy_fs_store(&cfg.db_path).and_then(|b| b.build())
        }
        .map_err(rail)?;
        let base = cfg.esplora.unwrap_or_else(|| {
            match cfg.network {
                Network::Bitcoin => DEFAULT_LIQUID_ESPLORA,
                _ => DEFAULT_LIQUID_TESTNET_ESPLORA,
            }
            .to_string()
        });
        let notes_path = (!memory).then(|| cfg.db_path.join("notes.json"));
        let notes = notes_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let scanned_once = !wollet.never_scanned();
        let scanned_at_path = (!memory).then(|| cfg.db_path.join("scanned-at"));
        // Read a moment ago (the app was just closed and opened): carry on
        // from then instead of reading it all again.
        let last_scan = scanned_at_path
            .as_ref()
            .filter(|_| scanned_once)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| t.trim().parse::<u64>().ok())
            .map(|at| Duration::from_secs(now().saturating_sub(at)))
            .filter(|ago| *ago < SCAN_ON_OPEN_AFTER)
            .and_then(|ago| Instant::now().checked_sub(ago));
        Ok(Self {
            id: cfg.id,
            name: Mutex::new(cfg.name),
            network,
            wollet: Arc::new(Mutex::new(wollet)),
            signer,
            esplora: Esplora::new(&base, HTTP_TIMEOUT),
            last_scan: Mutex::new(last_scan),
            watching: Mutex::new(Vec::new()),
            quiet_until: Mutex::new(None),
            scanned_once: Mutex::new(scanned_once),
            scan_error: Mutex::new(None),
            scanning: tokio::sync::Mutex::new(()),
            quotes: Mutex::new(HashMap::new()),
            notes: Mutex::new(notes),
            notes_path,
            scanned_at_path,
            notify: Mutex::new(None),
            not_ours: Mutex::new(HashSet::new()),
        })
    }

    /// Called when the balance or history changed.
    pub fn on_change(&self, f: impl Fn(&AccountId) + Send + Sync + 'static) {
        *self.notify.lock() = Some(Arc::new(f));
    }

    fn changed(&self) {
        let f = self.notify.lock().clone();
        if let Some(f) = f {
            f(&self.id);
        }
    }

    /// Wait for news about an address or a payment for a while.
    fn watch(&self, what: Watched) {
        let mut w = self.watching.lock();
        // The same thing again keeps its place in the queue of questions.
        if let Some(x) = w.iter_mut().find(|x| x.what == what) {
            x.until = Instant::now() + WATCH_FOR;
            return;
        }
        w.retain(|x| std::mem::discriminant(&x.what) != std::mem::discriminant(&what));
        w.push(Watch { what, until: Instant::now() + WATCH_FOR, asked: None });
    }

    /// The server said "too many requests" a while ago and isn't asked yet.
    fn quiet(&self) -> bool {
        self.quiet_until.lock().is_some_and(|t| Instant::now() < t)
    }

    /// Turn a failed request into the wallet's error, backing off when the
    /// server is limiting requests.
    fn chain_error(&self, e: &str) -> Error {
        if rate_limited(e) {
            *self.quiet_until.lock() = Some(Instant::now() + BACK_OFF);
        }
        Error::Invalid(plain_chain_error(e))
    }

    /// Ask one small question about each thing being waited for that is
    /// due. `true`: something moved, and a full read is worth making.
    async fn ask_watched(&self) -> Result<bool> {
        let due: Vec<Watched> = {
            let mut w = self.watching.lock();
            let now = Instant::now();
            w.retain(|x| now < x.until);
            w.iter_mut()
                .filter(|x| x.asked.is_none_or(|t| t.elapsed() >= WATCH_EVERY))
                .map(|x| {
                    x.asked = Some(now);
                    x.what.clone()
                })
                .collect()
        };
        let mut news = false;
        for what in due {
            match &what {
                Watched::Address(address) => {
                    let txids = self.esplora.address_txids(address).await.map_err(|e| self.chain_error(&e))?;
                    let ours = self.known_txids()?;
                    let not_ours = self.not_ours.lock();
                    news |= txids.iter().any(|t| !ours.contains(t) && !not_ours.contains(t));
                }
                Watched::Payment(txid) => {
                    if self.esplora.tx_confirmed(txid).await.map_err(|e| self.chain_error(&e))? {
                        news = true;
                        self.watching.lock().retain(|x| x.what != what);
                    }
                }
            }
        }
        Ok(news)
    }

    fn known_txids(&self) -> Result<HashSet<String>> {
        Ok(self.wollet.lock().transactions().map_err(rail)?.into_iter().map(|t| t.txid.to_string()).collect())
    }

    fn params(&self) -> &'static AddressParams {
        self.network.address_params()
    }

    /// A confidential address on this account's network.
    fn parse_address(&self, address: &str) -> Result<Address> {
        let a = Address::parse_with_params(address.trim(), self.params())
            .map_err(|e| Error::Invalid(format!("That isn't a Liquid address for this network ({e})")))?;
        if a.blinding_pubkey.is_none() {
            return Err(Error::Invalid(
                "Only confidential Liquid addresses (lq1… or VJL…) can be paid".into(),
            ));
        }
        Ok(a)
    }

    /// The next address nobody has paid yet.
    pub fn next_address(&self) -> Result<String> {
        Ok(self.wollet.lock().address(None).map_err(rail)?.address().to_string())
    }

    /// The first receiving address: the same on every device and after any
    /// restore from the phrase.
    pub fn first_address(&self) -> Result<String> {
        Ok(self.wollet.lock().address(Some(0)).map_err(rail)?.address().to_string())
    }

    fn lbtc(&self) -> lwk_wollet::elements::AssetId {
        *self.network.policy_asset()
    }

    fn balance(&self) -> Result<Balance> {
        let w = self.wollet.lock();
        let asset = w.policy_asset();
        let (mut confirmed, mut pending_in) = (0u64, 0u64);
        for u in w.utxos().map_err(rail)? {
            if u.unblinded.asset != asset {
                continue;
            }
            if u.height.is_some() {
                confirmed += u.unblinded.value;
            } else {
                pending_in += u.unblinded.value;
            }
        }
        Ok(Balance { confirmed, pending_in, pending_out: 0 })
    }

    /// The account's payments in short: which there are and which have
    /// confirmed. A new block alone doesn't change it.
    fn fingerprint(&self) -> Vec<(String, bool)> {
        let mut f: Vec<(String, bool)> = self
            .wollet
            .lock()
            .transactions()
            .map(|txs| txs.into_iter().map(|t| (t.txid.to_string(), t.height.is_some())).collect())
            .unwrap_or_default();
        f.sort();
        f
    }

    /// Read the chain now and take in what's new. `true` when a payment
    /// arrived, left or confirmed.
    async fn scan(&self) -> Result<bool> {
        self.scan_with(Backend {
            esplora: self.esplora.clone(),
            rt: tokio::runtime::Handle::current(),
            network: self.network,
        })
        .await
    }

    async fn scan_with<B: BlockchainBackend + Send + 'static>(&self, mut backend: B) -> Result<bool> {
        let _one = self.scanning.lock().await;
        let before = self.fingerprint();
        let wollet = self.wollet.clone();
        let result = tokio::task::spawn_blocking(move || -> std::result::Result<(), lwk_wollet::Error> {
            for attempt in 0..2 {
                // The scan reads a snapshot of the wallet's state, so the
                // lock isn't held while the server is asked.
                let state = wollet.lock().state();
                let Some(update) = backend.full_scan(&state)? else { break };
                match wollet.lock().apply_update(update) {
                    // A payment was sent while the server was being read:
                    // what was read no longer fits. Read once more.
                    Err(lwk_wollet::Error::UpdateOnDifferentStatus { .. }) if attempt == 0 => continue,
                    other => {
                        other?;
                        break;
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(rail)?;
        *self.last_scan.lock() = Some(Instant::now());
        match result {
            Ok(_) => {
                let after = self.fingerprint();
                let changed = after != before;
                // Payments not yet in a block are waited for one by one.
                for (txid, confirmed) in &after {
                    if !confirmed {
                        self.watch(Watched::Payment(txid.clone()));
                    }
                }
                *self.scan_error.lock() = None;
                if let Some(p) = &self.scanned_at_path {
                    let _ = std::fs::write(p, now().to_string());
                }
                let first = !std::mem::replace(&mut *self.scanned_once.lock(), true);
                if changed || first {
                    self.changed();
                }
                Ok(changed)
            }
            Err(e) => {
                let e = self.chain_error(&e.to_string());
                *self.scan_error.lock() = Some(e.to_string());
                Err(e)
            }
        }
    }

    /// The cheap check, for the wallet's background loop: one small
    /// question about each thing being waited for (at most every 20
    /// seconds each, and nothing at all when nothing is expected), and a
    /// full read only when one of them moved. Never a full read on a timer.
    pub async fn watch_tick(&self) -> Result<()> {
        if self.quiet() {
            return Ok(());
        }
        // A claim arrived that couldn't be read in directly.
        let owed = *self.scanned_once.lock() && self.last_scan.lock().is_none();
        if owed || self.ask_watched().await? {
            self.scan().await?;
        }
        Ok(())
    }

    fn scan_due(&self, every: Duration) -> bool {
        self.last_scan.lock().is_none_or(|t| t.elapsed() >= every)
    }

    /// Read the chain now (a person asked). Asked again within half a
    /// minute, or while the server is limiting requests, it does nothing.
    pub async fn refresh(&self) -> Result<()> {
        if self.quiet() || !self.scan_due(SCAN_ASKED_EVERY) {
            return Ok(());
        }
        self.scan().await.map(|_| ())
    }

    fn save_note(&self, txid: &str, note: Option<String>) {
        let Some(note) = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { return };
        let mut notes = self.notes.lock();
        notes.by_txid.insert(txid.to_string(), note);
        if let Some(p) = &self.notes_path {
            if let Ok(bytes) = serde_json::to_vec(&*notes) {
                let _ = std::fs::write(p, bytes);
            }
        }
    }

    /// Sign a quote's transaction with this account's keys. Used once: the
    /// quote is gone afterwards.
    fn sign_quote(&self, handle: &str) -> Result<(Transaction, Option<String>)> {
        let Quote { mut pset, note, .. } = self.take_quote(handle)?;
        self.signer.sign(&mut pset).map_err(rail)?;
        let tx = self.wollet.lock().finalize(&mut pset).map_err(rail)?;
        Ok((tx, note))
    }

    fn take_quote(&self, handle: &str) -> Result<Quote> {
        let mut quotes = self.quotes.lock();
        quotes.retain(|_, q| q.made.elapsed() < QUOTE_TTL);
        quotes
            .remove(handle)
            .ok_or_else(|| Error::Invalid("That quote has expired. Start the payment again".into()))
    }
}

/// Something the account is waiting for news about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Watched {
    /// An address that was shown to someone (or given to a swap).
    Address(String),
    /// A payment that isn't in a block yet.
    Payment(String),
}

struct Watch {
    what: Watched,
    until: Instant,
    asked: Option<Instant>,
}

fn rate_limited(e: &str) -> bool {
    e.contains("429") || e.to_ascii_lowercase().contains("too many requests")
}

/// A chain-server failure in words a person can use.
fn plain_chain_error(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if rate_limited(e) {
        return "The Liquid server is limiting requests right now. What you see is the last balance read; it will try again in a few minutes.".into();
    }
    if l.contains("error sending request") || l.contains("timed out") || l.contains("dns") || l.contains("connect") {
        "Couldn't reach the Liquid server. Check the connection; it will try again.".into()
    } else {
        format!("The Liquid server answered with an error: {e}")
    }
}

#[async_trait]
impl Rail for LiquidAccount {
    fn id(&self) -> &AccountId {
        &self.id
    }

    fn kind(&self) -> RailKind {
        RailKind::Liquid
    }

    async fn info(&self) -> Result<AccountInfo> {
        let scanned = *self.scanned_once.lock();
        let scan_error = self.scan_error.lock().clone();
        Ok(AccountInfo {
            id: self.id.clone(),
            name: self.name.lock().clone(),
            rail: RailKind::Liquid,
            custody: Custody::Hot,
            balance: self.balance()?,
            receives: vec![Method::LiquidAddress],
            pays: vec![Method::LiquidAddress],
            group: None,
            account_index: None,
            scanning: !scanned,
            scan_status: (!scanned && scan_error.is_none()).then(|| "Reading the Liquid chain".to_string()),
            scan_error,
        })
    }

    fn set_name(&self, name: &str) -> Result<()> {
        *self.name.lock() = name.to_string();
        Ok(())
    }

    /// A transaction the wallet's swaps just sent (a claim paying this
    /// account, or a refund back to it): shown at once as incoming. When
    /// it pays an address this account is waiting on but can't be read in
    /// yet, the chain is read at the next sync instead.
    async fn take_transaction(&self, hex: &str) -> Result<bool> {
        let tx: Transaction = deserialize(&hex_bytes(hex.trim()).map_err(rail)?).map_err(rail)?;
        let txid = tx.txid().to_string();
        let pays_watched = {
            let params = self.params();
            let watched: Vec<Script> = self
                .watching
                .lock()
                .iter()
                .filter_map(|w| match &w.what {
                    Watched::Address(a) => Address::parse_with_params(a, params).ok().map(|a| a.script_pubkey()),
                    Watched::Payment(_) => None,
                })
                .collect();
            tx.output.iter().any(|o| watched.contains(&o.script_pubkey))
        };
        let before = self.fingerprint();
        if let Err(e) = self.wollet.lock().apply_transaction(tx) {
            tracing::warn!("liquid: couldn't take in {txid}: {e}");
        }
        let changed = self.fingerprint() != before;
        if changed {
            self.watch(Watched::Payment(txid));
            self.changed();
        } else if pays_watched {
            *self.last_scan.lock() = None;
        }
        Ok(changed)
    }

    /// Called every few seconds while the app is open. Mostly it does
    /// nothing: a full read when one is due, otherwise one small question
    /// about each thing being waited for, and a full read if one moved.
    async fn sync(&self) -> Result<()> {
        if self.quiet() {
            return Ok(());
        }
        if self.scan_due(SCAN_EVERY) || self.ask_watched().await? {
            self.scan().await?;
        }
        Ok(())
    }

    /// One question to the server about the address that was shown (at
    /// most every 20 seconds); a full read only when it has something this
    /// account hasn't seen.
    async fn check_incoming(&self, watch_id: &str) -> Result<bool> {
        if self.quiet() {
            return Ok(false);
        }
        // Still on screen: keep waiting for it.
        self.watch(Watched::Address(watch_id.to_string()));
        if !self.ask_watched().await? {
            return Ok(false);
        }
        let changed = self.scan().await?;
        // What the server lists there that still isn't ours never will be.
        if let Ok(txids) = self.esplora.address_txids(watch_id).await {
            let ours = self.known_txids()?;
            self.not_ours.lock().extend(txids.into_iter().filter(|t| !ours.contains(t)));
        }
        Ok(changed)
    }

    async fn receive(&self, req: ReceiveRequest) -> Result<ReceiveTarget> {
        if req.method != Method::LiquidAddress {
            return Err(Error::Unsupported(format!("receive via {:?}", req.method)));
        }
        let address = self.next_address()?;
        self.watch(Watched::Address(address.clone()));
        let request = match req.amount_sat {
            Some(sat) if sat > 0 => crate::fees::liquid_bip21(&address, sat, &self.lbtc().to_string()),
            _ => address.clone(),
        };
        Ok(ReceiveTarget {
            method: Method::LiquidAddress,
            request,
            amount_sat: req.amount_sat,
            fee_sat: None,
            expires_at: None,
            watch_id: Some(address),
            via: None,
        })
    }

    async fn prepare_send(&self, req: SendRequest) -> Result<SendQuote> {
        let PaymentRequest::LiquidAddress { address, amount_sat } = &req.destination else {
            return Err(Error::Unsupported(format!(
                "pay {:?} from a Liquid account",
                req.destination.method()
            )));
        };
        let to = self.parse_address(address)?;
        let (pset, amount, fee) = {
            let w = self.wollet.lock();
            let builder = w.tx_builder();
            let (builder, asked) = if req.send_max {
                (builder.drain_lbtc_wallet().drain_lbtc_to(&to).map_err(rail)?, None)
            } else {
                let sat = req.amount_sat.or(*amount_sat).filter(|s| *s > 0).ok_or(Error::AmountRequired)?;
                (builder.add_lbtc_recipient(&to, sat).map_err(rail)?, Some(sat))
            };
            let pset = builder.finish().map_err(|e| insufficient(&e, &w, asked))?;
            let details = w.get_details(&pset).map_err(rail)?;
            let asset = w.policy_asset();
            let fee = details.balance().fees().get(&asset).copied().unwrap_or(0);
            // What leaves the account, less the fee, is what the payee gets.
            let out = details.balance().balances().get(&asset).copied().unwrap_or(0).unsigned_abs();
            let amount = asked.unwrap_or(out.saturating_sub(fee));
            (pset, amount, fee)
        };
        if amount == 0 {
            return Err(Error::InsufficientFunds { needed: fee + 1, available: self.balance()?.total() });
        }
        let handle = format!("liquid-{}-{}", now(), pset.unique_id().map(|u| u.to_string()).unwrap_or_default());
        self.quotes.lock().insert(handle.clone(), Quote { pset, made: Instant::now(), note: req.note });
        Ok(SendQuote {
            account: self.id.clone(),
            method: Method::LiquidAddress,
            amount_sat: amount,
            fee_sat: fee,
            handle,
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: vec![],
        })
    }

    async fn send(&self, quote: SendQuote, _signed: Option<String>) -> Result<Payment> {
        let (tx, note) = self.sign_quote(&quote.handle)?;
        let txid = tx.txid().to_string();
        match self.esplora.broadcast(&serialize_hex(&tx), &txid).await {
            Ok(()) => {}
            Err(Broadcast::Rejected(why)) => {
                return Err(Error::Invalid(format!("The Liquid network refused the payment: {why}")))
            }
            Err(Broadcast::Transport(why)) => {
                return Err(Error::Invalid(format!(
                    "Couldn't reach the Liquid server to send this. Nothing was sent. ({why})"
                )))
            }
        }
        // Show it straight away; the next read of the chain confirms it.
        if let Err(e) = self.wollet.lock().apply_transaction(tx) {
            tracing::warn!("liquid: sent {txid} but couldn't note it locally: {e}");
        }
        self.save_note(&txid, note.clone());
        self.watch(Watched::Payment(txid.clone()));
        self.changed();
        Ok(Payment {
            id: txid,
            account: self.id.clone(),
            direction: Direction::Outgoing,
            amount_sat: quote.amount_sat,
            fee_sat: quote.fee_sat,
            status: PaymentStatus::Pending,
            method: Method::LiquidAddress,
            timestamp: now(),
            description: note,
            token: None,
        })
    }

    async fn payments(&self, limit: usize) -> Result<Vec<Payment>> {
        let w = self.wollet.lock();
        let asset = w.policy_asset();
        let notes = self.notes.lock();
        let mut out = Vec::new();
        for t in w.transactions().map_err(rail)? {
            let net = t.balance.get(&asset).copied().unwrap_or(0);
            if net == 0 {
                continue;
            }
            let txid = t.txid.to_string();
            let (direction, amount, fee) = if net > 0 {
                (Direction::Incoming, net.unsigned_abs(), 0)
            } else {
                (Direction::Outgoing, net.unsigned_abs().saturating_sub(t.fee), t.fee)
            };
            out.push(Payment {
                description: notes.by_txid.get(&txid).cloned(),
                id: txid,
                account: self.id.clone(),
                direction,
                amount_sat: amount,
                fee_sat: fee,
                status: if t.height.is_some() { PaymentStatus::Complete } else { PaymentStatus::Pending },
                method: Method::LiquidAddress,
                timestamp: t.timestamp.map(u64::from).unwrap_or_else(now),
                token: None,
            });
        }
        out.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        out.truncate(limit);
        Ok(out)
    }
}

/// LWK's "not enough" as the wallet's own error, so every screen words it
/// the same way.
fn insufficient(e: &lwk_wollet::Error, w: &Wollet, asked: Option<u64>) -> Error {
    let text = e.to_string();
    if text.to_ascii_lowercase().contains("insufficient") {
        let asset = w.policy_asset();
        let available = w.balance().ok().and_then(|b| b.get(&asset).copied()).unwrap_or(0);
        return Error::InsufficientFunds { needed: asked.unwrap_or(available + 1), available };
    }
    rail(text)
}

/// LWK's view of a chain server, answered by this crate's Esplora client.
/// LWK's scan is blocking, so it runs on a blocking thread and each request
/// waits on the async client from there.
struct Backend {
    esplora: Esplora,
    rt: tokio::runtime::Handle,
    network: ElementsNetwork,
}

#[derive(Deserialize)]
struct EsploraTx {
    txid: Txid,
    status: EsploraStatus,
}

#[derive(Deserialize)]
struct EsploraStatus {
    block_height: Option<i32>,
    block_hash: Option<BlockHash>,
    block_time: Option<u32>,
}

fn generic(e: impl std::fmt::Display) -> lwk_wollet::Error {
    lwk_wollet::Error::Generic(e.to_string())
}

impl Backend {
    /// Run `f` over `items`, a few at a time, keeping their order.
    fn each<T, I, F, Fut>(&self, items: Vec<I>, f: F) -> std::result::Result<Vec<T>, lwk_wollet::Error>
    where
        F: Fn(Esplora, I) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, String>>,
    {
        self.rt.block_on(async {
            let mut out = Vec::with_capacity(items.len());
            let mut items = items.into_iter().peekable();
            while items.peek().is_some() {
                let batch: Vec<_> = items.by_ref().take(AT_ONCE).map(|i| f(self.esplora.clone(), i)).collect();
                for r in join_all(batch).await {
                    out.push(r.map_err(generic)?);
                }
            }
            Ok(out)
        })
    }
}

/// Wait for every future, in order (no extra dependency for one helper).
async fn join_all<F: std::future::Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut pinned: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = pinned.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (f, slot) in pinned.iter_mut().zip(out.iter_mut()) {
            if slot.is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => *slot = Some(v),
                    std::task::Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    out.into_iter().flatten().collect()
}

async fn header(esplora: &Esplora, hash: &str) -> std::result::Result<BlockHeader, String> {
    let hex = esplora.get_text(&format!("/block/{}/header", hash.trim())).await?;
    let bytes = hex_bytes(hex.trim())?;
    deserialize(&bytes).map_err(|e| format!("block header: {e}"))
}

fn hex_bytes(hex: &str) -> std::result::Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("odd-length hex".into());
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| format!("bad hex: {e}")))
        .collect()
}

/// Everything the server has for one address: unconfirmed first, then the
/// whole confirmed history (25 a page).
async fn address_history(esplora: Esplora, address: String) -> std::result::Result<Vec<History>, String> {
    let page = |body: String| -> std::result::Result<Vec<EsploraTx>, String> {
        serde_json::from_str(&body).map_err(|e| format!("address history: {e}"))
    };
    let mut all = page(esplora.get_text(&format!("/address/{address}/txs")).await?)?;
    let mut confirmed_in_page = all.iter().filter(|t| t.status.block_height.is_some()).count();
    let mut seen: HashSet<Txid> = HashSet::new();
    while confirmed_in_page >= 25 {
        let Some(last) = all.last().map(|t| t.txid) else { break };
        if !seen.insert(last) {
            return Err("the server's address history didn't move on".into());
        }
        let next = page(esplora.get_text(&format!("/address/{address}/txs/chain/{last}")).await?)?;
        confirmed_in_page = next.len();
        all.extend(next);
    }
    Ok(all
        .into_iter()
        .map(|t| History {
            txid: t.txid,
            height: t.status.block_height.unwrap_or(0),
            block_hash: t.status.block_hash,
            block_timestamp: t.status.block_time,
            v: 0,
        })
        .collect())
}

impl BlockchainBackend for Backend {
    fn tip(&mut self) -> std::result::Result<BlockHeader, lwk_wollet::Error> {
        self.rt
            .block_on(async {
                let hash = self.esplora.get_text("/blocks/tip/hash").await?;
                header(&self.esplora, &hash).await
            })
            .map_err(generic)
    }

    fn broadcast(&self, tx: &Transaction) -> std::result::Result<Txid, lwk_wollet::Error> {
        let txid = tx.txid();
        self.rt
            .block_on(self.esplora.broadcast(&serialize_hex(tx), &txid.to_string()))
            .map_err(generic)?;
        Ok(txid)
    }

    fn get_transactions(&self, txids: &[Txid]) -> std::result::Result<Vec<Transaction>, lwk_wollet::Error> {
        self.each(txids.to_vec(), |esplora, txid| async move {
            let hex = esplora.get_text(&format!("/tx/{txid}/hex")).await?;
            let tx: Transaction = deserialize(&hex_bytes(hex.trim())?).map_err(|e| format!("transaction: {e}"))?;
            if tx.txid() != txid {
                return Err("the server sent a different transaction than asked for".to_string());
            }
            Ok(tx)
        })
    }

    fn get_headers(
        &self,
        heights: &[u32],
        height_blockhash: &HashMap<u32, BlockHash>,
    ) -> std::result::Result<Vec<BlockHeader>, lwk_wollet::Error> {
        let asks: Vec<(u32, Option<BlockHash>)> =
            heights.iter().map(|h| (*h, height_blockhash.get(h).copied())).collect();
        self.each(asks, |esplora, (height, known)| async move {
            let hash = match known {
                Some(h) => h.to_string(),
                None => esplora.get_text(&format!("/block-height/{height}")).await?,
            };
            header(&esplora, &hash).await
        })
    }

    fn get_scripts_history(&self, scripts: &[&Script]) -> std::result::Result<Vec<Vec<History>>, lwk_wollet::Error> {
        let params = self.network.address_params();
        let addresses: Vec<String> = scripts
            .iter()
            .map(|s| {
                Address::from_script(s, None, params)
                    .map(|a| a.to_string())
                    .ok_or_else(|| generic("an address of this account has an unknown form"))
            })
            .collect::<std::result::Result<_, _>>()?;
        self.each(addresses, address_history)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The BIP39 test phrase. Never holds funds of ours.
    const ABANDON: &str =
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn open(mnemonic: &str) -> LiquidAccount {
        LiquidAccount::open(LiquidConfig {
            id: "liquid-1".into(),
            name: "Liquid".into(),
            network: Network::Bitcoin,
            mnemonic: mnemonic.into(),
            db_path: PathBuf::new(),
            esplora: Some("http://127.0.0.1:9".into()),
        })
        .unwrap()
    }

    /// Restoring from the phrase gives the same wallet: the descriptor and
    /// first address are pinned, and are the ones LWK (and so Aqua and
    /// Green's single-sig) derive for this phrase.
    #[test]
    fn the_phrase_gives_the_same_wallet_every_time() {
        let d = descriptor_for(ABANDON, Network::Bitcoin).unwrap();
        assert_eq!(
            d,
            "ct(slip77(9c8e4f05c7711a98c838be228bcb84924d4570ca53f35fa1c793e58841d47023),elwpkh([73c5da0a/84h/1776h/0h]xpub6CRFzUgHFDaiDAQFNX7VeV9JNPDRabq6NYSpzVZ8zW8ANUCiDdenkb1gBoEZuXNZb3wPc1SVcDXgD2ww5UBtTb8s8ArAbTkoRQ8qn34KgcY/<0;1>/*))#y8jljyxl"
        );
        let a = open(ABANDON);
        let b = open(ABANDON);
        assert_eq!(a.first_address().unwrap(), b.first_address().unwrap());
        assert_eq!(
            a.first_address().unwrap(),
            "lq1qqvxk052kf3qtkxmrakx50a9gc3smqad2ync54hzntjt980kfej9kkfe0247rp5h4yzmdftsahhw64uy8pzfe7cpg4fgykm7cv"
        );
        // Another phrase is another wallet.
        let other = "legal winner thank year wave sausage worth useful legal winner thank yellow";
        assert_ne!(open(other).first_address().unwrap(), a.first_address().unwrap());
    }

    #[tokio::test]
    async fn a_new_account_is_empty_and_says_what_it_can_do() {
        let a = open(ABANDON);
        let info = a.info().await.unwrap();
        assert_eq!(info.rail, RailKind::Liquid);
        assert_eq!(info.balance, Balance::default());
        assert_eq!(info.receives, vec![Method::LiquidAddress]);
        assert_eq!(info.pays, vec![Method::LiquidAddress]);
        // Not read yet: it says so instead of showing a confident zero.
        assert!(info.scanning);
        assert!(a.payments(10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn receiving_shows_an_address_and_an_amount_when_asked() {
        let a = open(ABANDON);
        let plain = a
            .receive(ReceiveRequest { method: Method::LiquidAddress, amount_sat: None, description: None })
            .await
            .unwrap();
        assert!(plain.request.starts_with("lq1qq"));
        assert_eq!(plain.watch_id.as_deref(), Some(plain.request.as_str()));
        let with = a
            .receive(ReceiveRequest { method: Method::LiquidAddress, amount_sat: Some(50_000), description: None })
            .await
            .unwrap();
        assert!(with.request.starts_with("liquidnetwork:lq1qq"));
        assert!(with.request.contains("amount=0.0005&assetid=6f0279e9ed041c3d710a9f57d0c02928416460c4b722ae3457a11eec381c526d"));
        // Lightning isn't something this account does itself.
        assert!(a
            .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(1), description: None })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn sending_refuses_what_it_cannot_pay() {
        let a = open(ABANDON);
        let to = |address: &str, sat| SendRequest {
            destination: PaymentRequest::LiquidAddress { address: address.into(), amount_sat: None },
            amount_sat: sat,
            send_max: false,
            fee: Default::default(),
            note: None,
            style: Default::default(),
            coins: None,
        };
        let own = a.first_address().unwrap();
        // Empty account: not enough, said as such.
        let e = a.prepare_send(to(&own, Some(10_000))).await.unwrap_err();
        assert!(matches!(e, Error::InsufficientFunds { available: 0, .. }), "{e}");
        // No amount.
        assert!(matches!(a.prepare_send(to(&own, None)).await.unwrap_err(), Error::AmountRequired));
        // A bitcoin address, a testnet Liquid address, and an unconfidential one.
        for bad in [
            "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4",
            "tlq1qq2xvpcvfup5j8zscjq05u2wxxjcyewk7979f3mmz5l7uw5pqmx6xf5xy50hsn6vhkm5euwt72x878eq6zxx2z58hd7zrsg9qn",
            "ex1q7gkeyjut0mrxc3j0kjlt7rmcnvsh0gt45d3fud",
        ] {
            let e = a.prepare_send(to(bad, Some(10_000))).await.unwrap_err();
            assert!(matches!(e, Error::Invalid(_)), "{bad}: {e}");
        }
        // An expired or unknown quote is never signed.
        let q = SendQuote {
            account: "liquid-1".into(),
            method: Method::LiquidAddress,
            amount_sat: 1,
            fee_sat: 1,
            handle: "nope".into(),
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: vec![],
        };
        assert!(a.send(q, None).await.is_err());
    }

    /// Reads the real Liquid chain (Blockstream's public server) for the
    /// public test phrase, which strangers have used: the whole path from
    /// the server's answers to a balance and a history. Nothing is sent.
    /// `cargo test -p rail-liquid live_liquid_scan -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "talks to blockstream.info"]
    async fn live_liquid_scan() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            LiquidAccount::open(LiquidConfig {
                id: "liquid-1".into(),
                name: "Liquid".into(),
                network: Network::Bitcoin,
                mnemonic: ABANDON.into(),
                db_path: dir.path().join("liquid"),
                // Set to go through a local relay where the server can't
                // be reached directly.
                esplora: std::env::var("LIQUID_ESPLORA").ok(),
            })
            .unwrap()
        };
        let a = open();
        let t = Instant::now();
        a.refresh().await.unwrap();
        let info = a.info().await.unwrap();
        let payments = a.payments(1_000).await.unwrap();
        println!(
            "scan took {:?}: balance {:?}, {} L-BTC payments, next address {}",
            t.elapsed(),
            info.balance,
            payments.len(),
            a.next_address().unwrap()
        );
        for p in payments.iter().take(5) {
            println!("  {:?} {} sats fee {} {:?} at {}", p.direction, p.amount_sat, p.fee_sat, p.status, p.timestamp);
        }
        assert!(!info.scanning);
        assert!(!payments.is_empty(), "the test phrase has history on Liquid");
        // A second look so soon is skipped (the server isn't asked again).
        let t = Instant::now();
        a.sync().await.unwrap();
        a.refresh().await.unwrap();
        assert!(t.elapsed() < Duration::from_millis(50), "{:?}", t.elapsed());
        // The one-address check finds nothing new, and asks once in 20 seconds.
        let first = a.first_address().unwrap();
        assert!(!a.check_incoming(&first).await.unwrap());
        assert!(!a.check_incoming(&first).await.unwrap());
        assert_eq!(a.watching.lock().iter().filter(|x| matches!(x.what, Watched::Address(_))).count(), 1);
        // What was learned is kept: reopening shows it without the server,
        // and so soon after, doesn't read it all again.
        drop(a);
        let b = open();
        assert!(!b.scan_due(SCAN_EVERY));
        let again = b.info().await.unwrap();
        assert!(!again.scanning);
        assert_eq!(again.balance, info.balance);
        assert_eq!(b.payments(1_000).await.unwrap().len(), payments.len());
    }

    /// A chain server in memory: every transaction it is given, one block each.
    #[derive(Clone, Default)]
    struct FakeChain(Arc<Mutex<Vec<Transaction>>>);

    impl FakeChain {
        fn add(&self, tx: &Transaction) {
            self.0.lock().push(tx.clone());
        }
        fn header(height: u32) -> BlockHeader {
            BlockHeader {
                version: 0x2000_0000,
                prev_blockhash: BlockHash::from_byte_array([0; 32]),
                merkle_root: lwk_wollet::elements::TxMerkleNode::from_byte_array([0; 32]),
                time: 1_797_000_000 + height * 60,
                height,
                ext: Default::default(),
            }
        }
    }

    impl BlockchainBackend for FakeChain {
        fn tip(&mut self) -> std::result::Result<BlockHeader, lwk_wollet::Error> {
            Ok(Self::header(self.0.lock().len() as u32 + 1))
        }
        fn broadcast(&self, tx: &Transaction) -> std::result::Result<Txid, lwk_wollet::Error> {
            self.add(tx);
            Ok(tx.txid())
        }
        fn get_transactions(&self, txids: &[Txid]) -> std::result::Result<Vec<Transaction>, lwk_wollet::Error> {
            let all = self.0.lock();
            txids
                .iter()
                .map(|id| all.iter().find(|t| t.txid() == *id).cloned().ok_or_else(|| generic("no such transaction")))
                .collect()
        }
        fn get_headers(
            &self,
            heights: &[u32],
            _known: &HashMap<u32, BlockHash>,
        ) -> std::result::Result<Vec<BlockHeader>, lwk_wollet::Error> {
            Ok(heights.iter().map(|h| Self::header(*h)).collect())
        }
        fn get_scripts_history(&self, scripts: &[&Script]) -> std::result::Result<Vec<Vec<History>>, lwk_wollet::Error> {
            let all = self.0.lock();
            let pays = |tx: &Transaction, s: &Script| tx.output.iter().any(|o| &o.script_pubkey == s);
            let spends = |tx: &Transaction, s: &Script| {
                tx.input.iter().any(|i| {
                    all.iter()
                        .find(|t| t.txid() == i.previous_output.txid)
                        .and_then(|t| t.output.get(i.previous_output.vout as usize))
                        .is_some_and(|o| &o.script_pubkey == s)
                })
            };
            Ok(scripts
                .iter()
                .map(|s| {
                    all.iter()
                        .enumerate()
                        .filter(|(_, tx)| pays(tx, s) || spends(tx, s))
                        .map(|(i, tx)| History {
                            txid: tx.txid(),
                            height: i as i32 + 1,
                            block_hash: Some(Self::header(i as u32 + 1).block_hash()),
                            block_timestamp: None,
                            v: 0,
                        })
                        .collect()
                })
                .collect())
        }
    }

    /// Put `sats` of L-BTC into the account, as a payment from a stranger
    /// would arrive: a blinded output to its next address, in a block.
    async fn fund(chain: &FakeChain, a: &LiquidAccount, sats: u64) -> Transaction {
        use lwk_wollet::elements::confidential::{AssetBlindingFactor, ValueBlindingFactor};
        use lwk_wollet::elements::{LockTime, OutPoint, TxIn, TxOut, TxOutSecrets};
        let secp = lwk_wollet::elements::secp256k1_zkp::Secp256k1::new();
        let mut rng = lwk_wollet::elements::secp256k1_zkp::rand::thread_rng();
        let asset = a.lbtc();
        let address = Address::from_str(&a.next_address().unwrap()).unwrap();
        // The stranger's coin: unblinded, a little more than is sent.
        let spent = TxOutSecrets::new(asset, AssetBlindingFactor::zero(), sats + 50, ValueBlindingFactor::zero());
        let (out, _, _, _) = TxOut::new_not_last_confidential(&mut rng, &secp, sats, &address, asset, &[spent]).unwrap();
        let mut funding_id = [7u8; 32];
        funding_id[..8].copy_from_slice(&sats.to_le_bytes());
        let tx = Transaction {
            version: 2,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_str(&hex(&funding_id)).unwrap(), 0),
                ..Default::default()
            }],
            output: vec![out, TxOut::new_fee(50, asset)],
        };
        chain.add(&tx);
        a.scan_with(chain.clone()).await.unwrap();
        tx
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn pay(address: &str, sat: Option<u64>, send_max: bool) -> SendRequest {
        SendRequest {
            destination: PaymentRequest::LiquidAddress { address: address.into(), amount_sat: None },
            amount_sat: sat,
            send_max,
            fee: Default::default(),
            note: Some("Coffee".into()),
            style: Default::default(),
            coins: None,
        }
    }

    const OTHER: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

    /// The whole send path without a network: a funded account prices,
    /// signs and finalises a payment, and the payee's own wallet reads the
    /// amount out of the signed transaction with nothing but its keys.
    #[tokio::test]
    async fn a_payment_is_signed_and_the_payee_can_read_it() {
        let chain = FakeChain::default();
        let (alice, bob) = (open(ABANDON), open(OTHER));
        // Bob has looked at the chain before (his addresses are known to him).
        bob.scan_with(chain.clone()).await.unwrap();
        let first = alice.next_address().unwrap();
        let funding = fund(&chain, &alice, 100_000).await;
        let info = alice.info().await.unwrap();
        assert_eq!((info.balance.confirmed, info.balance.pending_in, info.scanning), (100_000, 0, false));
        // A used address isn't offered again.
        assert_ne!(alice.next_address().unwrap(), first);

        let to = bob.next_address().unwrap();
        let q = alice.prepare_send(pay(&to, Some(30_000), false)).await.unwrap();
        assert_eq!(q.amount_sat, 30_000);
        assert!(q.fee_sat > 0 && q.fee_sat < 200, "fee {}", q.fee_sat);
        // Pricing moved nothing.
        assert_eq!(alice.info().await.unwrap().balance.total(), 100_000);

        let (tx, note) = alice.sign_quote(&q.handle).unwrap();
        assert_eq!(note.as_deref(), Some("Coffee"));
        // Every input carries a signature, and the amounts add up under the
        // blinding (what the network checks before it accepts it).
        assert!(tx.input.iter().all(|i| !i.witness.script_witness.is_empty()));
        let secp = lwk_wollet::elements::secp256k1_zkp::Secp256k1::new();
        tx.verify_tx_amt_proofs(&secp, &[funding.output[0].clone()]).unwrap();
        // The quote can't be used twice.
        assert!(alice.sign_quote(&q.handle).is_err());

        // Straight after sending, before any block: Alice is down the
        // amount and fee (her change is on its way back), and Bob, handed
        // the transaction, finds exactly the amount.
        alice.wollet.lock().apply_transaction(tx.clone()).unwrap();
        bob.wollet.lock().apply_transaction(tx.clone()).unwrap();
        let left = 100_000 - 30_000 - q.fee_sat;
        let bal = alice.info().await.unwrap().balance;
        assert_eq!((bal.confirmed, bal.pending_in), (0, left));
        let got = &bob.payments(10).await.unwrap()[0];
        assert_eq!((got.direction, got.amount_sat, got.status), (Direction::Incoming, 30_000, PaymentStatus::Pending));

        // Once it is in a block, both read the same from the chain alone.
        chain.add(&tx);
        assert!(alice.scan_with(chain.clone()).await.unwrap());
        assert!(bob.scan_with(chain.clone()).await.unwrap());
        // Nothing new: a further read reports no change.
        assert!(!bob.scan_with(chain.clone()).await.unwrap());
        assert_eq!(bob.info().await.unwrap().balance.confirmed, 30_000);
        assert_eq!(alice.info().await.unwrap().balance.confirmed, left);
        let sent = &alice.payments(10).await.unwrap()[0];
        assert_eq!(
            (sent.direction, sent.amount_sat, sent.fee_sat, sent.status),
            (Direction::Outgoing, 30_000, q.fee_sat, PaymentStatus::Complete)
        );

        // A fresh install with the same phrase finds the same money.
        let restored = open(ABANDON);
        restored.scan_with(chain.clone()).await.unwrap();
        assert_eq!(restored.info().await.unwrap().balance.confirmed, left);
        assert_eq!(restored.payments(10).await.unwrap().len(), 2);

        // More than there is: refused in the wallet's usual words.
        let e = alice.prepare_send(pay(&to, Some(90_000), false)).await.unwrap_err();
        assert!(matches!(e, Error::InsufficientFunds { .. }), "{e}");
    }

    /// A swap's claim is handed to the account the moment the wallet sends
    /// it: the amount shows as incoming with no read of the chain, once.
    #[tokio::test]
    async fn a_transaction_the_wallet_sent_shows_at_once() {
        let chain = FakeChain::default();
        let (alice, bob) = (open(ABANDON), open(OTHER));
        bob.scan_with(chain.clone()).await.unwrap();
        fund(&chain, &alice, 100_000).await;
        let seen = Arc::new(Mutex::new(0u32));
        let n = seen.clone();
        bob.on_change(move |_| *n.lock() += 1);
        // Bob shows an address (as he does to a swap), and is paid at it.
        let target = bob
            .receive(ReceiveRequest { method: Method::LiquidAddress, amount_sat: None, description: None })
            .await
            .unwrap();
        let q = alice.prepare_send(pay(&target.request, Some(30_000), false)).await.unwrap();
        let (tx, _) = alice.sign_quote(&q.handle).unwrap();
        let hex = serialize_hex(&tx);

        assert!(bob.take_transaction(&hex).await.unwrap());
        let bal = bob.info().await.unwrap().balance;
        assert_eq!((bal.confirmed, bal.pending_in), (0, 30_000));
        assert_eq!(*seen.lock(), 1, "the screen is told once");
        // It is now waited on until it confirms.
        assert!(bob.watching.lock().iter().any(|w| w.what == Watched::Payment(tx.txid().to_string())));
        // Handed over again (a retry), nothing changes and nothing is announced.
        assert!(!bob.take_transaction(&hex).await.unwrap());
        assert_eq!(*seen.lock(), 1);
        // Someone else's transaction is not this account's business.
        let carol = open("letter advice cage absurd amount doctor acoustic avoid letter advice cage above");
        carol.scan_with(chain.clone()).await.unwrap();
        assert!(!carol.take_transaction(&hex).await.unwrap());
        assert_eq!(carol.info().await.unwrap().balance.total(), 0);
        // Nonsense is refused, not swallowed.
        assert!(bob.take_transaction("zz").await.is_err());
        // The block then confirms it, from the chain.
        chain.add(&tx);
        assert!(bob.scan_with(chain.clone()).await.unwrap());
        assert_eq!(bob.info().await.unwrap().balance.confirmed, 30_000);
    }

    #[tokio::test]
    async fn sending_everything_leaves_nothing_behind() {
        let chain = FakeChain::default();
        let (alice, bob) = (open(ABANDON), open(OTHER));
        bob.scan_with(chain.clone()).await.unwrap();
        fund(&chain, &alice, 60_000).await;
        fund(&chain, &alice, 40_000).await;
        let q = alice.prepare_send(pay(&bob.next_address().unwrap(), None, true)).await.unwrap();
        assert_eq!(q.amount_sat + q.fee_sat, 100_000);
        let (tx, _) = alice.sign_quote(&q.handle).unwrap();
        assert_eq!(tx.input.len(), 2);
        bob.wollet.lock().apply_transaction(tx.clone()).unwrap();
        alice.wollet.lock().apply_transaction(tx).unwrap();
        assert_eq!(bob.info().await.unwrap().balance.total(), q.amount_sat);
        assert_eq!(alice.info().await.unwrap().balance.total(), 0);
    }

    /// The public server allows 700 requests an hour. When it says "too
    /// many", the account stops asking for a while and says so plainly,
    /// keeping what it last read.
    #[tokio::test]
    async fn a_limiting_server_is_left_alone_for_a_while() {
        let a = open(ABANDON);
        assert!(!a.quiet());
        let e = a.chain_error("GET https://blockstream.info/liquid/api/address/ex1q/txs: 429 Too Many Requests <h1>Blockstream Explorer API NOTICE</h1>");
        assert_eq!(
            e.to_string(),
            "The Liquid server is limiting requests right now. What you see is the last balance read; it will try again in a few minutes."
        );
        assert!(a.quiet());
        // Nothing is asked now: these return at once (the test's server
        // address goes nowhere, so asking would fail).
        let t = Instant::now();
        a.sync().await.unwrap();
        a.refresh().await.unwrap();
        assert!(!a.check_incoming(&a.first_address().unwrap()).await.unwrap());
        assert!(t.elapsed() < Duration::from_millis(100), "{:?}", t.elapsed());
        // Any other failure doesn't start a pause, and reads as what it is.
        let b = open(ABANDON);
        let e = b.chain_error("GET http://127.0.0.1:9/blocks/tip/hash: error sending request for url");
        assert_eq!(e.to_string(), "Couldn't reach the Liquid server. Check the connection; it will try again.");
        assert!(!b.quiet());
    }

    #[test]
    fn only_a_few_things_are_waited_for_at_once() {
        let a = open(ABANDON);
        for i in 0..10 {
            a.watch(Watched::Address(format!("lq1-{i}")));
            a.watch(Watched::Payment(format!("tx-{i}")));
        }
        a.watch(Watched::Address("lq1-9".into()));
        let w = a.watching.lock();
        // The newest address and the newest payment, each once.
        let kept: Vec<Watched> = w.iter().map(|x| x.what.clone()).collect();
        assert_eq!(kept, vec![Watched::Address("lq1-9".into()), Watched::Payment("tx-9".into())]);
        assert_eq!(w.len(), WATCH_MAX);
        // A day of steady use stays far under the server's 700 an hour:
        // full reads (41 requests) plus one question per watched thing.
        let per_hour = 3_600 / SCAN_EVERY.as_secs() * 41 + 3_600 / WATCH_EVERY.as_secs() * WATCH_MAX as u64;
        assert!(per_hour < 700, "{per_hour}");
    }

    #[test]
    fn hex_reads_or_refuses() {
        assert_eq!(hex_bytes("00ff10").unwrap(), vec![0, 255, 16]);
        assert!(hex_bytes("0").is_err());
        assert!(hex_bytes("zz").is_err());
    }
}
