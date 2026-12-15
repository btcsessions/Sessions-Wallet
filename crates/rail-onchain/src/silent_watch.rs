//! Receiving silent payments: the conversation with a scanning server
//! (Frigate, an Electrum server with `blockchain.silentpayments.*`).
//!
//! One connection per account with the feature on, separate from the
//! account's ordinary chain server:
//!
//! 1. Check the server scans for silent payments at all (`server.features`).
//! 2. Subscribe with the account's scan key. The server answers with the
//!    transactions that pay the address since `start` (then live ones).
//! 3. Fetch each announced transaction, work out *here* which outputs are
//!    ours ([`silent::scan`]) and keep them as coins.
//! 4. Watch each coin's address on the same connection: that is where its
//!    confirmation and its spending come from.
//!
//! The server is given the scan key, so it sees what this address receives.
//! It never gets the spend key. The account's ordinary server is never
//! asked about these coins.
//!
//! Going easy on the server: one connection, one subscription, a rescan of
//! only the last 100 blocks on reconnect, coins that are long settled are
//! not asked about again, and reconnects back off (5 s doubling to 5 min).

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use bdk_wallet::bitcoin::secp256k1::PublicKey;
use bdk_wallet::bitcoin::{self, OutPoint, Transaction, Txid};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::electrum::{script_hash, ServerUrl};
use crate::net::Net;
use crate::push::{Notification, PushConn, SilentTx, SILENT_SUBSCRIBE};
use crate::silent::{self, Coin, Keys};
use crate::{now, Inner};

/// The public scanning server (run by 2140.dev; the one Sparrow uses).
pub const PUBLIC_SERVER: &str = "ssl://frigate.2140.dev:50002";
/// Blocks a reorg is assumed never to go deeper than.
pub const REORG: u32 = 100;
/// A coin this wallet just spent stays spent this long even if the server
/// hasn't heard of the spend (it was sent through another server).
const OWN_SPEND_GRACE: u64 = 10 * 60;
#[cfg(not(test))]
const PING_EVERY: Duration = Duration::from_secs(60);
#[cfg(test)]
const PING_EVERY: Duration = Duration::from_millis(150);
/// How long a coin the scanning server announced may be missing from its
/// address's ordinary history before it is taken for dropped. The server
/// announces a payment before the Electrum server behind it has caught up
/// (usually seconds), and announces it only once.
#[cfg(not(test))]
const AWAIT_HISTORY: u64 = 10 * 60;
#[cfg(test)]
const AWAIT_HISTORY: u64 = 2;
#[cfg(not(test))]
const RETRY_FIRST: Duration = Duration::from_secs(5);
#[cfg(test)]
const RETRY_FIRST: Duration = Duration::from_millis(30);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// A sync can hurry a waiting retry along, but no more often than this.
const NUDGE_GAP: Duration = Duration::from_secs(30);
/// Requests sent together at most.
const BATCH: usize = 20;

/// What the watcher is doing, for the settings screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Off,
    Connecting,
    /// Looking through the past, in thousandths.
    Scanning(u16),
    UpToDate,
    /// Not working right now (it keeps trying): why.
    Failed(String),
}

/// An account's silent payments, as the app shows them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub on: bool,
    /// The reusable address (`sp1…`).
    pub address: String,
    pub server: String,
    /// "off" | "connecting" | "scanning" | "ready" | "error"
    pub phase: String,
    /// While scanning: percent done.
    pub percent: Option<u8>,
    pub error: Option<String>,
    pub start_height: u32,
    pub scanned_to: u32,
    /// Unspent coins received this way, and what they add up to.
    pub coins: usize,
    pub balance_sat: u64,
}

/// One account's watcher: its keys, where it scans, and its running task.
pub struct Watch {
    pub(crate) keys: Keys,
    server: std::sync::Mutex<ServerUrl>,
    phase: std::sync::Mutex<Phase>,
    task: std::sync::Mutex<Option<tokio::task::AbortHandle>>,
    /// Wakes a watcher that is waiting to try again.
    kick: tokio::sync::Notify,
    /// When the last connection attempt began.
    tried: std::sync::Mutex<Option<std::time::Instant>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Watch {
    pub(crate) fn new(keys: Keys, server: ServerUrl) -> Self {
        Watch {
            keys,
            server: std::sync::Mutex::new(server),
            phase: Default::default(),
            task: Default::default(),
            kick: tokio::sync::Notify::new(),
            tried: Default::default(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_phase(&self, p: Phase) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }

    pub fn server(&self) -> ServerUrl {
        self.server.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Scan somewhere else from now on. The caller restarts the watcher.
    pub(crate) fn set_server(&self, server: ServerUrl) {
        *self.server.lock().unwrap_or_else(|e| e.into_inner()) = server;
    }

    pub fn running(&self) -> bool {
        self.task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }

    /// Not connected and waiting to try again: try now (the app is back in
    /// front, or the person asked for a refresh). Some screens sync every
    /// few seconds, so this never brings a retry sooner than
    /// [`NUDGE_GAP`] after the last one: a server that's down, or that
    /// turns us away, isn't hammered.
    pub(crate) fn nudge(&self) {
        let recent = self
            .tried
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() < NUDGE_GAP);
        if !recent && matches!(self.phase(), Phase::Failed(_)) {
            self.kick.notify_one();
        }
    }

    /// Start watching unless already at it. Needs a tokio runtime.
    pub(crate) fn start(self: &Arc<Self>, inner: &Arc<Mutex<Inner>>, net: &Arc<Net>) {
        let mut task = self.task.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        self.set_phase(Phase::Connecting);
        let (me, inner, net) = (self.clone(), inner.clone(), net.clone());
        *task = Some(tokio::spawn(async move { me.run(&inner, &net).await }).abort_handle());
    }

    /// Stop and drop the connection. The server keeps the scan key only in
    /// memory, for as long as the connection lasts.
    pub(crate) fn stop(&self) {
        if let Some(t) = self.task.lock().unwrap_or_else(|e| e.into_inner()).take() {
            t.abort();
        }
        self.set_phase(Phase::Off);
    }

    async fn run(&self, inner: &Mutex<Inner>, net: &Net) {
        let mut wait = RETRY_FIRST;
        loop {
            let server = self.server();
            *self.tried.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            let mut reached = false;
            let why = match session(&server, &self.keys, inner, net, self, &mut reached).await {
                Ok(()) => "the connection closed".to_string(),
                Err(e) => e,
            };
            tracing::info!("silent payments ({server}): {why}");
            if reached {
                // It was working: try again soon, and say nothing yet.
                wait = RETRY_FIRST;
                self.set_phase(Phase::Connecting);
            } else {
                self.set_phase(Phase::Failed(why));
                net.changed();
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.kick.notified() => {}
            }
            wait = (wait * 2).min(RETRY_MAX);
        }
    }
}

/// Coins whose state can still change: unconfirmed or recently confirmed,
/// unspent, or spent by something not yet buried.
fn open(c: &Coin, tip: u32) -> bool {
    let fresh = |h: u32| h == 0 || h.saturating_add(REORG) > tip;
    fresh(c.height) || c.spent_by.is_none() || fresh(c.spent_height)
}

/// One connection's life. Only returns when it ends (always an error or a
/// close); `reached` says whether it got as far as being up to date.
async fn session(
    server: &ServerUrl,
    keys: &Keys,
    inner: &Mutex<Inner>,
    net: &Net,
    watch: &Watch,
    reached: &mut bool,
) -> Result<(), String> {
    let (conn, mut notes) = PushConn::open(server).await?;
    let features = conn.call("server.features", json!([])).await?;
    let scans = features
        .get("silent_payments")
        .and_then(Value::as_array)
        .is_some_and(|v| v.iter().any(|n| n.as_u64() == Some(0)));
    if !scans {
        return Err("This server doesn't scan for silent payments".into());
    }
    let mut tip = conn.subscribe_headers().await?;

    let address = keys.address();
    let start = {
        let mut g = inner.lock().await;
        let s = &mut g.silent;
        if s.start_height == 0 {
            // First time on: nothing can have been paid to an address that
            // didn't exist. A few blocks back, in case the chain moved.
            s.start_height = tip.saturating_sub(6).max(1);
            s.save().map_err(|e| e.to_string())?;
        }
        if s.scanned_to > 0 {
            s.scanned_to.saturating_sub(REORG).max(s.start_height)
        } else {
            s.start_height
        }
    };
    watch.set_phase(Phase::Scanning(0));
    net.changed();

    let mut st = Session {
        conn: &conn,
        keys,
        inner,
        subscribed: HashSet::new(),
        txs: HashMap::new(),
        times: HashMap::new(),
    };
    // What we already hold first, so a spend made elsewhere shows at once.
    let held: Vec<OutPoint> = {
        let g = inner.lock().await;
        g.silent.coins.iter().filter(|c| open(c, tip)).map(|c| c.outpoint).collect()
    };
    if st.refresh(&held, tip).await? {
        net.changed();
    }

    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let sub = conn
        .call(
            SILENT_SUBSCRIBE,
            json!([hex(&keys.scan.secret_bytes()), hex(&keys.spend_public().serialize()), start]),
        )
        .await?;
    if sub.get("address").and_then(Value::as_str) != Some(address.as_str()) {
        return Err("The server answered for a different address".into());
    }

    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    loop {
        tokio::select! {
            n = notes.recv() => match n {
                None => return Err("closed by the server".into()),
                Some(Notification::Silent { address: a, permille, history }) => {
                    if a != address { continue; }
                    let mut changed = false;
                    if !history.is_empty() {
                        let new = st.take_in(&history).await?;
                        if !new.is_empty() {
                            st.refresh(&new, tip).await?;
                            changed = true;
                        }
                    }
                    if permille >= 1000 {
                        let mut g = inner.lock().await;
                        if g.silent.scanned_to != tip {
                            g.silent.scanned_to = tip;
                            g.silent.save().map_err(|e| e.to_string())?;
                        }
                        if !*reached { changed = true; }
                        *reached = true;
                        watch.set_phase(Phase::UpToDate);
                    } else if !*reached {
                        let p = Phase::Scanning(permille);
                        if watch.phase() != p { changed = true; }
                        watch.set_phase(p);
                    }
                    if changed { net.changed(); }
                }
                Some(Notification::Header { height }) => {
                    tip = height;
                    if *reached {
                        let mut g = inner.lock().await;
                        g.silent.scanned_to = tip;
                        g.silent.save().map_err(|e| e.to_string())?;
                    }
                }
                Some(Notification::Script { hash, .. }) => {
                    let which: Vec<OutPoint> = {
                        let g = inner.lock().await;
                        g.silent.coins.iter().filter(|c| script_hash(&c.script) == hash).map(|c| c.outpoint).collect()
                    };
                    if st.refresh(&which, tip).await? {
                        net.changed();
                    }
                }
            },
            _ = ping.tick() => {
                conn.ping().await?;
                // Coins still waiting for their address's history: look
                // again, in case that notice never came.
                let waiting: Vec<OutPoint> = {
                    let g = inner.lock().await;
                    g.silent.coins.iter().filter(|c| c.awaiting > 0).map(|c| c.outpoint).collect()
                };
                if st.refresh(&waiting, tip).await? {
                    net.changed();
                }
            }
        }
    }
}

struct Session<'a> {
    conn: &'a PushConn,
    keys: &'a Keys,
    inner: &'a Mutex<Inner>,
    /// Script hashes watched on this connection.
    subscribed: HashSet<String>,
    /// Transactions fetched on this connection.
    txs: HashMap<Txid, Transaction>,
    /// Block times fetched on this connection, by height.
    times: HashMap<u32, u64>,
}

impl Session<'_> {
    /// Fetch transactions (once each per connection), checking each is the
    /// one asked for.
    async fn fetch(&mut self, ids: &[Txid]) -> Result<(), String> {
        let want: Vec<Txid> = ids
            .iter()
            .filter(|t| !self.txs.contains_key(*t))
            .copied()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for chunk in want.chunks(BATCH) {
            let calls: Vec<(&str, Value)> = chunk
                .iter()
                .map(|t| ("blockchain.transaction.get", json!([t.to_string()])))
                .collect();
            for (txid, r) in chunk.iter().zip(self.conn.call_many(&calls).await) {
                let v = r?;
                let tx: Transaction = v
                    .as_str()
                    .and_then(|h| bitcoin::consensus::encode::deserialize_hex(h).ok())
                    .ok_or("The server sent a transaction that can't be read")?;
                if tx.compute_txid() != *txid {
                    return Err("The server sent a different transaction than asked for".into());
                }
                self.txs.insert(*txid, tx);
            }
        }
        Ok(())
    }

    /// A block's time (0 if the server won't say).
    async fn block_time(&mut self, height: u32) -> u64 {
        if let Some(t) = self.times.get(&height) {
            return *t;
        }
        let t = self
            .conn
            .call("blockchain.block.header", json!([height]))
            .await
            .ok()
            .and_then(|v| {
                let h: bitcoin::block::Header = bitcoin::consensus::encode::deserialize_hex(v.as_str()?).ok()?;
                Some(h.time as u64)
            })
            .unwrap_or(0);
        if t > 0 {
            self.times.insert(height, t);
        }
        t
    }

    /// The server says these transactions pay us. Fetch the ones we don't
    /// hold coins from, find our outputs here, and keep them. Returns the
    /// new coins. A transaction with nothing of ours in it is ignored.
    async fn take_in(&mut self, history: &[SilentTx]) -> Result<Vec<OutPoint>, String> {
        let known: HashSet<Txid> = {
            let g = self.inner.lock().await;
            g.silent.coins.iter().map(|c| c.outpoint.txid).collect()
        };
        let mut todo = Vec::new();
        for h in history {
            let (Ok(txid), Ok(tweak)) = (Txid::from_str(&h.txid), PublicKey::from_str(&h.tweak_key)) else {
                continue;
            };
            if !known.contains(&txid) {
                todo.push((txid, tweak, h.height));
            }
        }
        if todo.is_empty() {
            return Ok(vec![]);
        }
        self.fetch(&todo.iter().map(|t| t.0).collect::<Vec<_>>()).await?;
        let mut coins = Vec::new();
        for (txid, tweak, height) in todo {
            let tx = self.txs.get(&txid).ok_or("a transaction went missing")?.clone();
            let outputs: Vec<(u32, &bitcoin::Script)> = tx
                .output
                .iter()
                .enumerate()
                .filter(|(_, o)| o.script_pubkey.is_p2tr())
                .map(|(i, o)| (i as u32, o.script_pubkey.as_script()))
                .collect();
            // Plain payments, and change sent to the change label by another
            // wallet on the same phrase (the server always scans for it).
            let found = match silent::scan(self.keys, &tweak, &outputs, &[silent::CHANGE_LABEL]) {
                Ok(f) => f,
                Err(e) => {
                    tracing::info!("silent payments: {txid} skipped: {e}");
                    continue;
                }
            };
            if found.is_empty() {
                continue;
            }
            let time = match height {
                0 => 0,
                h => self.block_time(h).await,
            };
            for f in found {
                let out = &tx.output[f.vout as usize];
                coins.push(Coin {
                    outpoint: OutPoint { txid, vout: f.vout },
                    value_sat: out.value.to_sat(),
                    script: out.script_pubkey.clone(),
                    tweak: f.tweak.iter().map(|b| format!("{b:02x}")).collect(),
                    height,
                    time: if time > 0 { time } else { now() },
                    change: f.change,
                    spent_by: None,
                    spent_height: 0,
                    spent_at: 0,
                    // Until its address's history shows it.
                    awaiting: now().max(1),
                });
            }
        }
        if coins.is_empty() {
            return Ok(vec![]);
        }
        let mut g = self.inner.lock().await;
        let Inner { wallet, silent, .. } = &mut *g;
        let mut new = Vec::new();
        for c in coins {
            if silent.coin(&c.outpoint).is_none() {
                // So the wallet can price transactions that spend it.
                wallet.insert_txout(c.outpoint, c.txout());
                new.push(c.outpoint);
                silent.coins.push(c);
            }
        }
        if !new.is_empty() {
            silent.save().map_err(|e| e.to_string())?;
        }
        Ok(new)
    }

    /// Bring these coins' state up to date from their addresses' histories:
    /// confirmed or not, spent or not. Returns whether anything changed.
    async fn refresh(&mut self, which: &[OutPoint], tip: u32) -> Result<bool, String> {
        let coins: Vec<Coin> = {
            let g = self.inner.lock().await;
            which.iter().filter_map(|op| g.silent.coin(op).cloned()).collect()
        };
        if coins.is_empty() {
            return Ok(false);
        }
        let hashes: Vec<String> = coins.iter().map(|c| script_hash(&c.script)).collect();
        let fresh: Vec<String> = hashes
            .iter()
            .filter(|h| !self.subscribed.contains(*h))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for chunk in fresh.chunks(BATCH) {
            for (h, r) in chunk.iter().zip(self.conn.subscribe_scripts(chunk).await) {
                r?;
                self.subscribed.insert(h.clone());
            }
        }
        // Each address's history: (txid, height).
        let mut histories: Vec<Vec<(Txid, u32)>> = Vec::with_capacity(coins.len());
        for chunk in hashes.chunks(BATCH) {
            let calls: Vec<(&str, Value)> = chunk
                .iter()
                .map(|h| ("blockchain.scripthash.get_history", json!([h])))
                .collect();
            for r in self.conn.call_many(&calls).await {
                let v = r?;
                let items = v.as_array().ok_or("The server sent a history that can't be read")?;
                histories.push(
                    items
                        .iter()
                        .filter_map(|i| {
                            let txid = Txid::from_str(i.get("tx_hash")?.as_str()?).ok()?;
                            let h = i.get("height")?.as_i64()?;
                            Some((txid, u32::try_from(h.max(0)).ok()?))
                        })
                        .collect(),
                );
            }
        }
        // Anything else in an address's history may be what spends the coin.
        let others: Vec<Txid> = coins
            .iter()
            .zip(&histories)
            .flat_map(|(c, h)| h.iter().filter(|(t, _)| *t != c.outpoint.txid).map(|(t, _)| *t))
            .collect();
        self.fetch(&others).await?;

        struct Seen {
            outpoint: OutPoint,
            /// `None`: the transaction that made the coin is gone.
            height: Option<u32>,
            spent: Option<(Txid, u32)>,
            time: u64,
        }
        let mut seen = Vec::with_capacity(coins.len());
        for (c, history) in coins.iter().zip(&histories) {
            let height = history.iter().find(|(t, _)| *t == c.outpoint.txid).map(|(_, h)| *h);
            let spent = history.iter().find_map(|(t, h)| {
                let tx = self.txs.get(t)?;
                (*t != c.outpoint.txid && tx.input.iter().any(|i| i.previous_output == c.outpoint)).then_some((*t, *h))
            });
            // Its block's time, the first time it's seen confirmed.
            let time = match height {
                Some(h) if h > 0 && c.height != h => self.block_time(h).await,
                _ => 0,
            };
            seen.push(Seen { outpoint: c.outpoint, height, spent, time });
        }

        let mut g = self.inner.lock().await;
        let silent = &mut g.silent;
        let before = silent.coins.clone();
        for s in seen {
            let Some(i) = silent.coins.iter().position(|c| c.outpoint == s.outpoint) else {
                continue;
            };
            let c = &mut silent.coins[i];
            match s.height {
                Some(h) => {
                    if h > 0 && s.time > 0 {
                        c.time = s.time;
                    }
                    c.height = h;
                    c.awaiting = 0;
                }
                // Just announced, and the ordinary history hasn't caught up
                // with the scanner yet: keep it as announced and look again
                // (when that address's notice comes, and on every ping).
                None if c.awaiting > 0 && now().saturating_sub(c.awaiting) < AWAIT_HISTORY => {}
                // Gone (replaced, dropped, or a reorg): an unconfirmed coin
                // goes; a recently confirmed one is unconfirmed again first.
                // A long-settled one is left alone: that is the server's slip.
                None if c.height == 0 => {
                    silent.coins.remove(i);
                    continue;
                }
                None if c.height.saturating_add(REORG) > tip => c.height = 0,
                None => {}
            }
            match s.spent {
                Some((txid, h)) => {
                    if let Some(tx) = self.txs.get(&txid) {
                        silent.note_spend(tx, h, now(), false);
                    }
                }
                None if c.spent_by.is_some() => {
                    let ours_and_recent = c.spent_at > 0 && now().saturating_sub(c.spent_at) < OWN_SPEND_GRACE;
                    if !ours_and_recent {
                        c.spent_by = None;
                        c.spent_height = 0;
                        c.spent_at = 0;
                    }
                }
                None => {}
            }
        }
        if silent.coins == before {
            return Ok(false);
        }
        silent.save().map_err(|e| e.to_string())?;
        Ok(true)
    }
}
