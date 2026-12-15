//! Silent payments inside a hot on-chain account, end to end: a fake
//! scanning server announces payments, the account finds its outputs, shows
//! them in the one balance, and spends them in transactions that Bitcoin
//! Core's own consensus code accepts. And: every other kind of account
//! never touches any of it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use bdk_wallet::bitcoin::hashes::Hash;
use bdk_wallet::bitcoin::secp256k1::{PublicKey, Secp256k1, SecretKey};
use bdk_wallet::bitcoin::{
    self, absolute, transaction, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid,
    Witness,
};
use bdk_wallet::KeychainKind;
use serde_json::{json, Value};
use sessions_core::keystore::Seed;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;
use crate::electrum::script_hash;

const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const DEST: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
const HEADER: &str = "0100000000000000000000000000000000000000000000000000000000000000000000003ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4a29ab5f49ffff001d1dac2b7c";

fn master() -> bdk_wallet::bitcoin::bip32::Xpriv {
    Seed::from_phrase(ABANDON).unwrap().master_xpriv(Network::Bitcoin).unwrap()
}

fn config(dir: &std::path::Path, custody: Custody, with_key: bool) -> OnchainConfig {
    OnchainConfig {
        id: "savings".into(),
        name: "Savings".into(),
        network: Network::Bitcoin,
        db_path: dir.join("savings.db"),
        esplora_url: None,
        electrum_url: None,
        descriptors: descriptors::hot_single_sig(&master(), Network::Bitcoin, 0).unwrap(),
        custody,
        signer: with_key.then(master),
        payjoin_receive: false,
        payjoin_dir: None,
        group: None,
        account_index: None,
    }
}

fn hot(dir: &std::path::Path) -> OnchainAccount {
    OnchainAccount::open(config(dir, Custody::Hot, true)).unwrap()
}

fn keys() -> silent::Keys {
    silent::Keys::derive(&master(), bitcoin::Network::Bitcoin, 0).unwrap()
}

/// Public tweak data for a made-up sender's transaction.
fn tweak(n: u8) -> PublicKey {
    SecretKey::from_slice(&[n; 32]).unwrap().public_key(&Secp256k1::new())
}

/// A transaction paying `sats` to our reusable address (as its sender would).
fn payment(n: u8, sats: u64) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint { txid: Txid::from_byte_array([n; 32]), vout: 0 },
            script_sig: ScriptBuf::new(),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: vec![
            // Someone else's output first, so ours isn't at index 0.
            TxOut { value: Amount::from_sat(1_234), script_pubkey: Address::from_str(DEST).unwrap().assume_checked().script_pubkey() },
            TxOut { value: Amount::from_sat(sats), script_pubkey: silent::pay_script(&keys(), &tweak(n), 0) },
        ],
    }
}

#[derive(Default)]
struct Chain {
    /// Every request line the server was sent.
    lines: Vec<String>,
    connections: usize,
    /// Doesn't advertise silent payments.
    plain: bool,
    tip: u32,
    txs: HashMap<String, String>,
    /// Script hash → (txid, height).
    history: HashMap<String, Vec<(String, i64)>>,
    /// What a subscribe is answered with: (height, txid, tweak key).
    announce: Vec<(u32, String, String)>,
    /// Answer `transaction.get` with a different transaction.
    lie: bool,
}

struct Frigate {
    url: String,
    chain: Arc<StdMutex<Chain>>,
    push: tokio::sync::broadcast::Sender<String>,
}

impl Frigate {
    /// The server learns of a transaction paying us (in the mempool, or in a block).
    fn pays(&self, tx: &Transaction, n: u8, height: u32) {
        let mut c = self.chain.lock().unwrap();
        let txid = tx.compute_txid().to_string();
        c.txs.insert(txid.clone(), bitcoin::consensus::encode::serialize_hex(tx));
        for o in &tx.output {
            let h = c.history.entry(script_hash(&o.script_pubkey)).or_default();
            h.retain(|(t, _)| *t != txid);
            h.push((txid.clone(), height as i64));
        }
        c.announce.retain(|(_, t, _)| *t != txid);
        c.announce.push((height, txid, tweak(n).to_string()));
    }

    /// The server sees `tx` spend the output `spent` sat on.
    fn spends(&self, tx: &Transaction, spent: &ScriptBuf, height: u32) {
        let mut c = self.chain.lock().unwrap();
        let txid = tx.compute_txid().to_string();
        c.txs.insert(txid.clone(), bitcoin::consensus::encode::serialize_hex(tx));
        let h = c.history.entry(script_hash(spent)).or_default();
        h.retain(|(t, _)| *t != txid);
        h.push((txid, height as i64));
    }

    fn touched(&self, script: &ScriptBuf) {
        let _ = self.push.send(json!({"jsonrpc": "2.0", "method": "blockchain.scripthash.subscribe", "params": [script_hash(script), "changed"]}).to_string());
    }

    fn live(&self, address: &str, tx: &Transaction, n: u8) {
        self.pays(tx, n, 0);
        let _ = self.push.send(json!({"jsonrpc": "2.0", "method": "blockchain.silentpayments.subscribe", "params": [
            {"address": address, "labels": [0], "start_height": 1},
            1.0,
            [{"height": 0, "tx_hash": tx.compute_txid().to_string(), "tweak_key": tweak(n).to_string()}]
        ]}).to_string());
    }

    /// The scanner announces a payment before the ordinary server behind it
    /// has it in the address's history (the real server does this: its
    /// scanner hears of a transaction first). `height` 0: in the mempool.
    fn live_ahead(&self, address: &str, tx: &Transaction, n: u8, height: u32) {
        let txid = tx.compute_txid().to_string();
        self.chain.lock().unwrap().txs.insert(txid.clone(), bitcoin::consensus::encode::serialize_hex(tx));
        let _ = self.push.send(json!({"jsonrpc": "2.0", "method": "blockchain.silentpayments.subscribe", "params": [
            {"address": address, "labels": [0], "start_height": 1},
            1.0,
            [{"height": height, "tx_hash": txid, "tweak_key": tweak(n).to_string()}]
        ]}).to_string());
    }

    fn subscribes(&self) -> Vec<Value> {
        self.chain.lock().unwrap().lines.iter().filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            (v["method"] == "blockchain.silentpayments.subscribe").then(|| v["params"].clone())
        }).collect()
    }
}

/// A scanning server: an Electrum server that also answers
/// `blockchain.silentpayments.subscribe`, as Frigate's README describes.
async fn frigate(address: &str) -> Frigate {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (push, _) = tokio::sync::broadcast::channel::<String>(64);
    let chain: Arc<StdMutex<Chain>> = Arc::new(StdMutex::new(Chain { tip: 900_000, ..Default::default() }));
    let (p, c, address) = (push.clone(), chain.clone(), address.to_string());
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            c.lock().unwrap().connections += 1;
            let (mut sub, c, address) = (p.subscribe(), c.clone(), address.clone());
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut lines = BufReader::new(r).lines();
                loop {
                    tokio::select! {
                        line = lines.next_line() => {
                            let Ok(Some(line)) = line else { return };
                            let req: Value = serde_json::from_str(&line).unwrap();
                            let mut after: Vec<String> = Vec::new();
                            let result = {
                                let mut c = c.lock().unwrap();
                                c.lines.push(line.clone());
                                let p0 = req["params"][0].as_str().unwrap_or("").to_string();
                                match req["method"].as_str().unwrap() {
                                    "server.version" => json!(["Frigate 1.4", "1.4"]),
                                    "server.ping" => Value::Null,
                                    "server.features" if c.plain => json!({"hosts": {}}),
                                    "server.features" => json!({"hosts": {}, "silent_payments": [0]}),
                                    "blockchain.headers.subscribe" => json!({"height": c.tip, "hex": HEADER}),
                                    "blockchain.block.header" => json!(HEADER),
                                    "blockchain.silentpayments.subscribe" => {
                                        let sub = json!({"address": address, "labels": [0], "start_height": req["params"][2]});
                                        let history: Vec<Value> = c.announce.iter().map(|(h, t, k)| json!({"height": h, "tx_hash": t, "tweak_key": k})).collect();
                                        // Numbered, as the real server's are (and with numbers that
                                        // collide with our own requests').
                                        after.push(json!({"jsonrpc": "2.0", "method": "blockchain.silentpayments.subscribe", "params": [sub, 0.5, []], "id": 1}).to_string());
                                        after.push(json!({"jsonrpc": "2.0", "method": "blockchain.silentpayments.subscribe", "params": [sub, 1.0, history], "id": req["id"]}).to_string());
                                        sub
                                    }
                                    "blockchain.transaction.get" if c.lie => json!(bitcoin::consensus::encode::serialize_hex(&payment(99, 1))),
                                    "blockchain.transaction.get" => match c.txs.get(&p0) {
                                        Some(hex) => json!(hex),
                                        None => Value::Null,
                                    },
                                    "blockchain.scripthash.subscribe" => Value::Null,
                                    "blockchain.scripthash.get_history" => json!(c.history.get(&p0).cloned().unwrap_or_default().iter().map(|(t, h)| json!({"tx_hash": t, "height": h})).collect::<Vec<_>>()),
                                    _ => Value::Null,
                                }
                            };
                            let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": result});
                            if w.write_all(format!("{reply}\n").as_bytes()).await.is_err() { return; }
                            for line in after {
                                if w.write_all(format!("{line}\n").as_bytes()).await.is_err() { return; }
                            }
                        }
                        msg = sub.recv() => {
                            let Ok(msg) = msg else { return };
                            if msg == "close" { return; }
                            if w.write_all(format!("{msg}\n").as_bytes()).await.is_err() { return; }
                        }
                    }
                }
            });
        }
    });
    Frigate { url: format!("tcp://127.0.0.1:{port}"), chain, push }
}

async fn until<F, Fut>(what: &str, f: F)
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..400 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("never happened: {what}");
}

async fn status(a: &OnchainAccount) -> silent_watch::Status {
    a.silent_status().await.unwrap()
}

/// Switch it on against the fake server and wait until it's up to date.
async fn on(a: &OnchainAccount, f: &Frigate) {
    a.silent_set(true, Some(&f.url), None).await.unwrap();
    until("up to date", || async { status(a).await.phase == "ready" }).await;
}

/// One of the wallet's own (ordinary) coins, confirmed.
async fn own_coin(a: &OnchainAccount, sats: u64, salt: u8) {
    use bdk_wallet::chain::{BlockId, ConfirmationBlockTime, TxUpdate};
    let mut inner = a.inner.lock().await;
    let spk = inner.wallet.peek_address(KeychainKind::External, salt as u32).script_pubkey();
    let tx = Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint { txid: Txid::from_byte_array([salt; 32]), vout: 0 },
            script_sig: ScriptBuf::new(),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: vec![TxOut { value: Amount::from_sat(sats), script_pubkey: spk }],
    };
    let txid = tx.compute_txid();
    let block = BlockId { height: 100, hash: bitcoin::BlockHash::from_byte_array([salt; 32]) };
    let cp = inner.wallet.latest_checkpoint().insert(block);
    let mut tu = TxUpdate::default();
    tu.txs = vec![Arc::new(tx)];
    tu.anchors = [(ConfirmationBlockTime { block_id: block, confirmation_time: 1_700_000_000 }, txid)].into();
    inner.wallet.apply_update(bdk_wallet::Update { chain: Some(cp), tx_update: tu, ..Default::default() }).unwrap();
}

fn req(sats: Option<u64>) -> SendRequest {
    SendRequest {
        destination: PaymentRequest::BitcoinAddress { address: DEST.into(), amount_sat: None, label: None, payjoin: None },
        amount_sat: sats,
        send_max: sats.is_none(),
        fee: FeePriority::Custom(3),
        note: None,
        style: Default::default(),
        coins: None,
    }
}

/// Sign, complete and "broadcast" a quote (no network), then have Bitcoin
/// Core's consensus code check every input of the finished transaction.
async fn send_checked(a: &OnchainAccount, q: &SendQuote) -> Transaction {
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    let quoted = psbt.unsigned_tx.compute_txid();
    let (psbt, _) = a.sign_and_finalize(psbt, None).await.unwrap();
    let tx = psbt.extract_tx().unwrap();
    let spent: Vec<TxOut> = {
        let inner = a.inner.lock().await;
        tx.input
            .iter()
            .map(|i| match inner.silent.coin(&i.previous_output) {
                Some(c) => c.txout(),
                None => inner.wallet.tx_graph().get_txout(i.previous_output).unwrap().clone(),
            })
            .collect()
    };
    let bytes = bitcoin::consensus::serialize(&tx);
    let utxos: Vec<bitcoinconsensus::Utxo> = spent
        .iter()
        .map(|o| bitcoinconsensus::Utxo {
            script_pubkey: o.script_pubkey.as_bytes().as_ptr(),
            script_pubkey_len: o.script_pubkey.len() as u32,
            value: o.value.to_sat() as i64,
        })
        .collect();
    for (i, o) in spent.iter().enumerate() {
        bitcoinconsensus::verify(o.script_pubkey.as_bytes(), o.value.to_sat(), &bytes, Some(&utxos), i)
            .unwrap_or_else(|e| panic!("input {i} is not valid: {e:?}"));
    }
    // The quoted fee is the fee actually paid.
    let paid: u64 = spent.iter().map(|o| o.value.to_sat()).sum::<u64>() - tx.output.iter().map(|o| o.value.to_sat()).sum::<u64>();
    assert_eq!(paid, q.fee_sat);
    // ... and it reaches the rate asked for (3 sat/vB) on the signed size.
    assert!(paid as f64 / tx.vsize() as f64 >= 2.95, "{paid} sats for {} vB", tx.vsize());
    a.record_broadcast(quoted, &tx).await.unwrap();
    tx
}

fn silent_coin_script(n: u8) -> ScriptBuf {
    silent::pay_script(&keys(), &tweak(n), 0)
}

#[tokio::test]
async fn a_payment_is_found_joins_the_balance_and_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let address = keys().address();
    assert!(address.starts_with("sp1q"));
    assert!(a.silent_capable());
    // Off until switched on, and nothing on disk or on the network before then.
    assert_eq!(status(&a).await.phase, "off");
    assert!(!silent::Store::path_for(&dir.path().join("savings.db")).exists());

    let f = frigate(&address).await;
    let pay = payment(3, 50_000);
    f.pays(&pay, 3, 0);
    own_coin(&a, 30_000, 1).await;
    on(&a, &f).await;

    // What the server was given: the scan key and the spend *public* key.
    let k = keys();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let subs = f.subscribes();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0][0], hex(&k.scan.secret_bytes()));
    assert_eq!(subs[0][1], hex(&k.spend_public().serialize()));
    // First time on: from about now (the tip, a few blocks back), not from 2021.
    assert_eq!(subs[0][2], 900_000 - 6);
    // The spend key never leaves.
    let spend = hex(&k.spend.secret_bytes());
    assert!(f.chain.lock().unwrap().lines.iter().all(|l| !l.contains(&spend)));

    // One balance: the wallet's own 30,000 and the silent payment (unconfirmed).
    let s = status(&a).await;
    assert_eq!((s.coins, s.balance_sat, s.address.as_str()), (1, 50_000, address.as_str()));
    let info = a.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (30_000, 50_000));
    // History: it's there, incoming, tagged as a silent payment, pending.
    let p = a.payments(10).await.unwrap();
    let got = p.iter().find(|p| p.id == pay.compute_txid().to_string()).unwrap();
    assert_eq!((got.direction, got.amount_sat, got.status, got.method), (Direction::Incoming, 50_000, PaymentStatus::Pending, Method::SilentPayment));
    // Coin list: there too, marked.
    let coins = a.list_utxos().await.unwrap();
    let c = coins.iter().find(|u| u.silent).unwrap();
    assert_eq!((c.amount_sat, c.confirmations, c.vout), (50_000, 0, 1));
    assert!(c.address.starts_with("bc1p"));
    assert_eq!(coins.iter().filter(|u| !u.silent).count(), 1);

    // It confirms: the server says the address's history changed.
    f.pays(&pay, 3, 899_999);
    f.touched(&silent_coin_script(3));
    until("confirmed", || async { a.info().await.unwrap().balance.confirmed == 80_000 }).await;
    let p = a.payments(10).await.unwrap();
    assert_eq!(p.iter().find(|p| p.id == pay.compute_txid().to_string()).unwrap().status, PaymentStatus::Complete);

    // A second one arrives live, while connected.
    let pay2 = payment(4, 7_000);
    f.live(&address, &pay2, 4);
    until("second payment", || async { status(&a).await.balance_sat == 57_000 }).await;

    // The transaction screen says what's known of it, and offers no
    // speed-up (it isn't ours to bump).
    let d = a.tx_details(&pay.compute_txid().to_string()).await.unwrap();
    assert_eq!((d.confirmations, d.block_height, d.can_speed_up, d.can_cancel), (2, Some(899_999), false, false));
    let d2 = a.tx_details(&pay2.compute_txid().to_string()).await.unwrap();
    assert_eq!((d2.confirmations, d2.block_height), (0, None));

    // Kept on disk: reopening has them without asking anyone.
    drop(a);
    let before = f.chain.lock().unwrap().connections;
    let a = hot(dir.path());
    let s = status(&a).await;
    assert_eq!((s.on, s.coins, s.balance_sat), (true, 2, 57_000));
    // (The test's ordinary coin was never written to disk; the silent
    // payment coins were.)
    let info = a.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (50_000, 7_000));
    assert_eq!(f.chain.lock().unwrap().connections, before);
    // ... and the next sync reconnects, rescanning only the last 100 blocks.
    a.silent_ensure().await;
    until("up to date again", || async { status(&a).await.phase == "ready" }).await;
    // (Here that would be before it was first switched on, so: from then.)
    assert_eq!(f.subscribes().last().unwrap()[2], 900_000 - 6);
}

/// Ben's report on 0.1.93: a payment from Sparrow, still unconfirmed, never
/// showed while the wallet stayed open and said "Up to date"; closing and
/// reopening the app found it. The scanner announces a payment before the
/// address's ordinary history has it, and only once. The wallet used to
/// read "not in the history" as "dropped" and delete what it had just found.
#[tokio::test]
async fn a_payment_announced_before_its_history_catches_up_stays() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let address = keys().address();
    let f = frigate(&address).await;
    on(&a, &f).await;

    let pay = payment(3, 50_000);
    f.live_ahead(&address, &pay, 3, 0);
    until("shows, pending", || async { a.info().await.unwrap().balance.pending_in == 50_000 }).await;
    // Still there after several looks at a history that doesn't have it.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let s = status(&a).await;
    assert_eq!((s.coins, s.balance_sat, s.phase.as_str()), (1, 50_000, "ready"));
    let p = a.payments(10).await.unwrap();
    assert_eq!(p.iter().find(|p| p.id == pay.compute_txid().to_string()).unwrap().status, PaymentStatus::Pending);

    // The history catches up (the ordinary notice for that address), then it confirms.
    f.pays(&pay, 3, 0);
    f.touched(&silent_coin_script(3));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(a.info().await.unwrap().balance.pending_in, 50_000);
    f.pays(&pay, 3, 899_999);
    f.touched(&silent_coin_script(3));
    until("confirmed", || async { a.info().await.unwrap().balance.confirmed == 50_000 }).await;

    // Seen once, a later disappearance is a real one (replaced or dropped):
    // a second payment, seen in the history, then gone from it.
    let pay2 = payment(4, 7_000);
    f.live(&address, &pay2, 4);
    until("second payment", || async { status(&a).await.balance_sat == 57_000 }).await;
    f.chain.lock().unwrap().history.remove(&script_hash(&silent_coin_script(4)));
    f.touched(&silent_coin_script(4));
    until("the replaced one goes", || async { status(&a).await.balance_sat == 50_000 }).await;
}

/// The history catching up with no notice for the address at all: the
/// wallet looks again by itself.
#[tokio::test]
async fn a_waiting_payment_is_looked_at_again_without_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let address = keys().address();
    let f = frigate(&address).await;
    on(&a, &f).await;
    let pay = payment(3, 50_000);
    f.live_ahead(&address, &pay, 3, 0);
    until("shows, pending", || async { a.info().await.unwrap().balance.pending_in == 50_000 }).await;
    // Confirmed in the history, and nobody tells us.
    f.pays(&pay, 3, 899_999);
    until("confirmed", || async { a.info().await.unwrap().balance.confirmed == 50_000 }).await;
}

/// Announced as already in a block, before the ordinary server has that
/// block: it shows as confirmed, not as unconfirmed or missing.
#[tokio::test]
async fn a_confirmed_payment_announced_ahead_of_its_history_shows_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let address = keys().address();
    let f = frigate(&address).await;
    on(&a, &f).await;
    let pay = payment(3, 50_000);
    f.live_ahead(&address, &pay, 3, 899_999);
    until("shows, confirmed", || async { a.info().await.unwrap().balance.confirmed == 50_000 }).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let info = a.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (50_000, 0));
}

/// Announced, and the history never shows it (replaced before the ordinary
/// server ever saw it): it goes after the wait, not straight away and not never.
#[tokio::test]
async fn a_payment_that_never_reaches_the_history_goes_after_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let address = keys().address();
    let f = frigate(&address).await;
    on(&a, &f).await;
    let pay = payment(3, 50_000);
    f.live_ahead(&address, &pay, 3, 0);
    until("shows, pending", || async { status(&a).await.balance_sat == 50_000 }).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(status(&a).await.balance_sat, 50_000);
    until("goes", || async { status(&a).await.balance_sat == 0 }).await;
    assert_eq!(a.info().await.unwrap().balance.pending_in, 0);
}

#[tokio::test]
async fn spending_is_valid_by_bitcoin_cores_rules() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    let (pay, pay2) = (payment(3, 50_000), payment(4, 20_000));
    f.pays(&pay, 3, 899_000);
    f.pays(&pay2, 4, 899_001);
    own_coin(&a, 30_000, 1).await;
    on(&a, &f).await;
    assert_eq!(a.info().await.unwrap().balance.confirmed, 100_000);

    // The wallet's own coins cover it: silent payment coins are left alone,
    // and the transaction is an ordinary one.
    let q = a.prepare_send(req(Some(10_000))).await.unwrap();
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    assert_eq!(psbt.unsigned_tx.input.len(), 1);
    assert!(a.inner.lock().await.silent.coin(&psbt.unsigned_tx.input[0].previous_output).is_none());

    // More than the wallet's own coins hold: the largest silent payment
    // coin is added. Two kinds of input, one transaction, both valid.
    let q = a.prepare_send(req(Some(60_000))).await.unwrap();
    assert_eq!(q.amount_sat, 60_000);
    assert!(q.needs_signature.is_none() && !q.payjoin);
    let first_fee = q.fee_sat;
    let tx = send_checked(&a, &q).await;
    assert_eq!(tx.input.len(), 2);
    assert!(tx.input.iter().any(|i| i.previous_output == OutPoint { txid: pay.compute_txid(), vout: 1 }));
    assert!(tx.input.iter().all(|i| i.sequence.is_rbf()));
    // Change goes to one of the account's ordinary change addresses.
    let change = tx.output.iter().find(|o| o.script_pubkey != Address::from_str(DEST).unwrap().assume_checked().script_pubkey()).unwrap();
    assert!(matches!(a.inner.lock().await.wallet.derivation_of_spk(change.script_pubkey.clone()), Some((KeychainKind::Internal, _))));
    assert!(change.script_pubkey.is_p2wpkh());

    // After: 100,000 − 60,000 − fee, in one balance. The coin is gone from
    // the list, and history shows one outgoing payment of 60,000.
    let info = a.info().await.unwrap();
    assert_eq!(info.balance.confirmed, 100_000 - 60_000 - q.fee_sat);
    assert_eq!(info.balance.pending_out, 60_000 + q.fee_sat);
    assert_eq!(status(&a).await.balance_sat, 20_000);
    let p = a.payments(10).await.unwrap();
    let sent = p.iter().find(|p| p.id == tx.compute_txid().to_string()).unwrap();
    assert_eq!((sent.direction, sent.amount_sat, sent.fee_sat, sent.status), (Direction::Outgoing, 60_000, q.fee_sat, PaymentStatus::Pending));
    assert_eq!(p.iter().filter(|p| p.method == Method::SilentPayment).count(), 2);

    // It can't be cancelled or replaced (not all its inputs are the wallet
    // database's), but it can be sped up through its change (CPFP).
    let txid = tx.compute_txid().to_string();
    assert!(a.prepare_bump(&txid, BumpAction::Cancel, FeePriority::Custom(30)).await.is_err());
    let bump = a.prepare_bump(&txid, BumpAction::SpeedUp, FeePriority::Custom(30)).await.unwrap();
    let (child, _) = OnchainAccount::decode_handle(&bump.handle).unwrap();
    assert!(child.unsigned_tx.input.iter().all(|i| i.previous_output.txid == tx.compute_txid()));

    // Everything that's left, in one go: the other silent payment coin and
    // the change, to one output.
    let q = a.prepare_send(req(None)).await.unwrap();
    let all = send_checked(&a, &q).await;
    assert_eq!(all.output.len(), 1);
    assert_eq!(all.input.len(), 2);
    assert_eq!(all.output[0].value.to_sat(), 100_000 - 60_000 - first_fee - q.fee_sat);
    let info = a.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (0, 0));
    assert_eq!(status(&a).await.coins, 0);
}

#[tokio::test]
async fn only_silent_payment_coins_and_coin_control() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    let (pay, pay2) = (payment(3, 50_000), payment(4, 20_000));
    f.pays(&pay, 3, 899_000);
    f.pays(&pay2, 4, 899_001);
    on(&a, &f).await;
    let small = OutPoint { txid: pay2.compute_txid(), vout: 1 };

    // Private mode can't use them: said plainly when picked by hand ...
    let mut private = req(Some(5_000));
    private.style = SpendStyle::Private;
    private.coins = Some(vec![small.to_string()]);
    let e = a.prepare_send(private).await.unwrap_err().to_string();
    assert!(e.contains("reusable address"), "{e}");

    // Coin control: exactly the coin picked, though the bigger one would do.
    let mut picked = req(Some(5_000));
    picked.coins = Some(vec![small.to_string()]);
    let q = a.prepare_send(picked).await.unwrap();
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    assert_eq!(psbt.unsigned_tx.input.iter().map(|i| i.previous_output).collect::<Vec<_>>(), vec![small]);

    // Frozen coins aren't picked automatically.
    a.set_frozen(&small.to_string(), true).await.unwrap();
    let e = a.prepare_send(req(Some(60_000))).await.unwrap_err();
    assert!(matches!(e, Error::InsufficientFunds { available: 50_000, .. }), "{e:?}");
    a.set_frozen(&small.to_string(), false).await.unwrap();

    // An account holding nothing but silent payment coins sends, with
    // change, and with a label that sticks.
    let mut r = req(Some(60_000));
    r.note = Some("rent".into());
    let q = a.prepare_send(r).await.unwrap();
    let tx = send_checked(&a, &q).await;
    assert_eq!(tx.input.len(), 2);
    let p = a.payments(10).await.unwrap();
    let sent = p.iter().find(|p| p.id == tx.compute_txid().to_string()).unwrap();
    assert_eq!((sent.amount_sat, sent.description.as_deref()), (60_000, Some("rent")));

    // Switched off: the connection goes, the coins (here: the change, an
    // ordinary coin now) stay spendable, and nothing reconnects.
    a.silent_set(false, None, None).await.unwrap();
    assert_eq!(status(&a).await.phase, "off");
    let before = f.chain.lock().unwrap().connections;
    a.silent_ensure().await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(f.chain.lock().unwrap().connections, before);
    let q = a.prepare_send(req(None)).await.unwrap();
    send_checked(&a, &q).await;
}

#[tokio::test]
async fn a_send_with_no_change_still_shows_in_history() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    let pay = payment(3, 50_000);
    f.pays(&pay, 3, 899_000);
    on(&a, &f).await;
    // Everything out: no output of this transaction is the wallet database's.
    let q = a.prepare_send(req(None)).await.unwrap();
    let tx = send_checked(&a, &q).await;
    assert_eq!(tx.output.len(), 1);
    assert!(a.inner.lock().await.wallet.get_tx(tx.compute_txid()).is_none());
    let info = a.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_out), (0, 50_000));
    let p = a.payments(10).await.unwrap();
    let sent = p.iter().find(|p| p.id == tx.compute_txid().to_string()).unwrap();
    assert_eq!((sent.direction, sent.amount_sat, sent.fee_sat, sent.status), (Direction::Outgoing, 50_000 - q.fee_sat, q.fee_sat, PaymentStatus::Pending));
    // The server sees it confirm.
    f.spends(&tx, &silent_coin_script(3), 900_001);
    f.touched(&silent_coin_script(3));
    until("spend confirmed", || async {
        a.payments(10).await.unwrap().iter().any(|p| p.id == tx.compute_txid().to_string() && p.status == PaymentStatus::Complete)
    }).await;
    assert_eq!(a.info().await.unwrap().balance.pending_out, 0);
}

#[tokio::test]
async fn a_coin_spent_from_another_wallet_leaves_the_balance() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    let pay = payment(3, 50_000);
    f.pays(&pay, 3, 899_000);
    on(&a, &f).await;
    assert_eq!(a.info().await.unwrap().balance.confirmed, 50_000);
    // The same phrase, in another wallet, spends it.
    let elsewhere = Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn { previous_output: OutPoint { txid: pay.compute_txid(), vout: 1 }, script_sig: ScriptBuf::new(), sequence: Sequence::MAX, witness: Witness::new() }],
        output: vec![TxOut { value: Amount::from_sat(49_000), script_pubkey: Address::from_str(DEST).unwrap().assume_checked().script_pubkey() }],
    };
    f.spends(&elsewhere, &silent_coin_script(3), 0);
    f.touched(&silent_coin_script(3));
    until("gone", || async { a.info().await.unwrap().balance.confirmed == 0 }).await;
    assert_eq!(status(&a).await.coins, 0);
    let p = a.payments(10).await.unwrap();
    let sent = p.iter().find(|p| p.id == elsewhere.compute_txid().to_string()).unwrap();
    assert_eq!((sent.direction, sent.amount_sat, sent.fee_sat), (Direction::Outgoing, 49_000, 1_000));
    // Change that other wallet sent itself (to the change label) is found
    // too, and counted like our own change: spendable before it confirms.
    let mut theirs = payment(6, 1);
    theirs.output[1] = TxOut { value: Amount::from_sat(31_000), script_pubkey: silent::pay_change_script(&keys(), &tweak(6), 0) };
    f.live(&keys().address(), &theirs, 6);
    until("their change", || async { a.info().await.unwrap().balance.confirmed == 31_000 }).await;
    let change = a.list_utxos().await.unwrap();
    assert!(change.iter().any(|u| u.silent && u.change && u.amount_sat == 31_000));
    let q = a.prepare_send(req(Some(10_000))).await.unwrap();
    send_checked(&a, &q).await;
    // And an unconfirmed payment that never confirms (replaced) goes away.
    let ghost = payment(5, 9_000);
    f.live(&keys().address(), &ghost, 5);
    let before = status(&a).await.balance_sat;
    until("ghost seen", || async { status(&a).await.balance_sat == before + 9_000 }).await;
    f.chain.lock().unwrap().history.remove(&script_hash(&silent_coin_script(5)));
    f.touched(&silent_coin_script(5));
    until("ghost gone", || async { status(&a).await.balance_sat == before }).await;
}

#[tokio::test]
async fn a_server_that_lies_or_cant_scan_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    // Not a scanning server: said so, nothing subscribed (no key sent).
    f.chain.lock().unwrap().plain = true;
    a.silent_set(true, Some(&f.url), None).await.unwrap();
    until("refused", || async { status(&a).await.phase == "error" }).await;
    assert!(status(&a).await.error.unwrap().contains("doesn't scan for silent payments"));
    assert!(f.subscribes().is_empty());
    // Screens that sync every few seconds don't turn into a retry every
    // few seconds: the server is left alone between its own retries.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let tries = f.chain.lock().unwrap().connections;
    for _ in 0..20 {
        a.silent_ensure().await;
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(f.chain.lock().unwrap().connections <= tries + 1, "nudges made it reconnect in a burst");
    a.silent_set(false, None, None).await.unwrap();

    // A scanning server that announces a transaction that pays someone
    // else, and one whose contents aren't what was asked for.
    let f = frigate(&keys().address()).await;
    let stranger = Transaction { output: vec![TxOut { value: Amount::from_sat(5_000), script_pubkey: silent::pay_script(&silent::Keys::derive(&master(), bitcoin::Network::Bitcoin, 7).unwrap(), &tweak(3), 0) }], ..payment(3, 1) };
    f.pays(&stranger, 3, 899_000);
    on(&a, &f).await;
    assert_eq!((status(&a).await.coins, a.info().await.unwrap().balance.confirmed), (0, 0));
    a.silent_set(false, None, None).await.unwrap();

    let f = frigate(&keys().address()).await;
    f.pays(&payment(3, 50_000), 3, 899_000);
    f.chain.lock().unwrap().lie = true;
    a.silent_set(true, Some(&f.url), None).await.unwrap();
    until("caught", || async { status(&a).await.phase == "error" }).await;
    assert!(status(&a).await.error.unwrap().contains("different transaction"));
    assert_eq!(status(&a).await.coins, 0);
    // An address typed wrong is refused before anything is saved.
    assert!(a.silent_set(true, Some("ftp://example.com"), None).await.is_err());
}

#[tokio::test]
async fn looking_further_back_and_a_restored_start() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    // A restored wallet brings the height it first switched on at.
    a.silent_set(true, Some(&f.url), Some(850_000)).await.unwrap();
    until("ready", || async { status(&a).await.phase == "ready" }).await;
    assert_eq!(f.subscribes()[0][2], 850_000);
    assert_eq!((status(&a).await.start_height, status(&a).await.scanned_to), (850_000, 900_000));
    // "Look further back": from Taproot's start.
    a.silent_rescan(709_632).await.unwrap();
    until("rescanned", || async { f.subscribes().len() == 2 && status(&a).await.phase == "ready" }).await;
    assert_eq!(f.subscribes()[1][2], 709_632);
    // A dropped connection comes back by itself.
    let _ = f.push.send("close".into());
    until("reconnected", || async { f.subscribes().len() == 3 && status(&a).await.phase == "ready" }).await;
    assert_eq!(f.subscribes()[2][2], 900_000 - 100);
}

#[tokio::test]
async fn a_damaged_file_never_stops_the_account_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = silent::Store::path_for(&dir.path().join("savings.db"));
    std::fs::create_dir_all(dir.path()).unwrap();
    std::fs::write(&path, b"{ not json").unwrap();
    let a = hot(dir.path());
    own_coin(&a, 30_000, 1).await;
    // The account works as ever; silent payments are simply off.
    assert_eq!(a.info().await.unwrap().balance.confirmed, 30_000);
    assert!(a.prepare_send(req(Some(10_000))).await.is_ok());
    assert_eq!((status(&a).await.on, status(&a).await.coins), (false, 0));
    // The bad file is kept aside, not deleted.
    assert!(!path.exists() && path.with_extension("json.bad").exists());
    // A file from a newer version with fields this one doesn't know still reads.
    std::fs::write(&path, br#"{"on":false,"start_height":900000,"something_new":[1,2,3],"coins":[]}"#).unwrap();
    drop(a);
    let a = hot(dir.path());
    assert_eq!(status(&a).await.start_height, 900_000);
}

#[tokio::test]
async fn other_kinds_of_account_have_none_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let hardware = Custody::Hardware { device: "Coldcard Q".into(), fingerprint: "73c5da0a".into() };
    for (custody, with_key) in [(hardware, false), (Custody::WatchOnly, false)] {
        let d = dir.path().join(format!("{with_key}{}", matches!(custody, Custody::WatchOnly)));
        let a = OnchainAccount::open(config(&d, custody, with_key)).unwrap();
        assert!(!a.silent_capable());
        assert!(a.silent_status().await.is_none());
        assert!(a.silent_set(true, None, None).await.is_err());
        assert!(a.silent_rescan(1).await.is_err());
        a.silent_ensure().await;
        assert!(!silent::Store::path_for(&d.join("savings.db")).exists());
    }
    // A multisig with this phone's key in it: not this either.
    let theirs = Seed::generate(12).unwrap().master_xpriv(Network::Bitcoin).unwrap();
    let pair = descriptors::multisig(2, &[
        descriptors::multisig_cosigner_key(&master(), Network::Bitcoin, 0).unwrap(),
        descriptors::multisig_cosigner_key(&theirs, Network::Bitcoin, 0).unwrap(),
    ]).unwrap();
    let mut cfg = config(&dir.path().join("vault"), Custody::Multisig { threshold: 2, total: 2, local_signers: 1 }, true);
    cfg.descriptors = pair;
    let a = OnchainAccount::open(cfg).unwrap();
    assert!(!a.silent_capable());
    // A hot account of a different phrase's descriptors (an imported one): no.
    let mut cfg = config(&dir.path().join("other"), Custody::Hot, true);
    cfg.descriptors = descriptors::hot_single_sig(&theirs, Network::Bitcoin, 0).unwrap();
    assert!(!OnchainAccount::open(cfg).unwrap().silent_capable());
    // The second hot account of this phrase has its own address.
    let mut cfg = config(&dir.path().join("second"), Custody::Hot, true);
    cfg.descriptors = descriptors::hot_single_sig(&master(), Network::Bitcoin, 1).unwrap();
    cfg.account_index = Some(1);
    let second = OnchainAccount::open(cfg).unwrap();
    assert_ne!(status(&second).await.address, keys().address());
    assert_eq!(status(&second).await.address, silent::Keys::derive(&master(), bitcoin::Network::Bitcoin, 1).unwrap().address());
}

// ── paying someone else's reusable address ──────────────────────────────────

const LEGAL: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

/// The person being paid: another phrase's reusable address.
fn payee() -> silent::Keys {
    let m = Seed::from_phrase(LEGAL).unwrap().master_xpriv(Network::Bitcoin).unwrap();
    silent::Keys::derive(&m, bitcoin::Network::Bitcoin, 0).unwrap()
}

fn sp_req(to: &silent::Keys, sats: Option<u64>) -> SendRequest {
    SendRequest { destination: PaymentRequest::SilentPayment { address: to.address() }, ..req(sats) }
}

/// What the payee's wallet would find in `tx`, going only by what is on
/// the chain: the inputs' public keys (as a scanning server reads them from
/// the witnesses and the spent outputs) and the payee's own keys.
/// Returns the amounts found.
async fn payee_finds(a: &OnchainAccount, to: &silent::Keys, tx: &Transaction) -> Vec<u64> {
    let inner = a.inner.lock().await;
    let public: Vec<PublicKey> = tx
        .input
        .iter()
        .map(|i| match inner.silent.coin(&i.previous_output) {
            // Taproot: the output's own key, taken as the even one.
            Some(c) => PublicKey::from_x_only_public_key(c.x_only().unwrap(), bitcoin::secp256k1::Parity::Even),
            // Native segwit: the key shown in the witness.
            None => PublicKey::from_slice(i.witness.last().unwrap()).unwrap(),
        })
        .collect();
    let outpoints: Vec<OutPoint> = tx.input.iter().map(|i| i.previous_output).collect();
    let tweak = silent::server_tweak(&public, &outpoints);
    let outputs: Vec<(u32, &bitcoin::Script)> = tx.output.iter().enumerate().filter(|(_, o)| o.script_pubkey.is_p2tr()).map(|(i, o)| (i as u32, o.script_pubkey.as_script())).collect();
    silent::scan(to, &tweak, &outputs, &[]).unwrap().iter().map(|f| tx.output[f.vout as usize].value.to_sat()).collect()
}

#[tokio::test]
async fn a_hot_account_pays_a_reusable_address_in_one_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    own_coin(&a, 150_000, 1).await;
    own_coin(&a, 80_000, 2).await;
    let to = payee();
    // The account says it can, so the planner sends it straight here.
    assert!(a.info().await.unwrap().pays.contains(&Method::SilentPayment));

    let q = a.prepare_send(sp_req(&to, Some(200_000))).await.unwrap();
    assert_eq!((q.method, q.amount_sat, q.payjoin, q.private), (Method::SilentPayment, 200_000, false, false));
    assert!(q.needs_signature.is_none());
    let tx = send_checked(&a, &q).await;
    // Two of our coins in, the payment and our change out; nothing else.
    assert_eq!((tx.input.len(), tx.output.len()), (2, 2));
    // The payee, from the chain alone, finds exactly that payment.
    assert_eq!(payee_finds(&a, &to, &tx).await, vec![200_000]);
    // Someone else's keys find nothing in it (and neither do ours).
    assert!(payee_finds(&a, &keys(), &tx).await.is_empty());
    // History: one outgoing payment of 200,000.
    let p = a.payments(10).await.unwrap();
    let sent = p.iter().find(|p| p.id == tx.compute_txid().to_string()).unwrap();
    assert_eq!((sent.direction, sent.amount_sat, sent.fee_sat), (Direction::Outgoing, 200_000, q.fee_sat));

    // Everything that's left (the change), in one go.
    let left = a.info().await.unwrap().balance.confirmed;
    let q = a.prepare_send(sp_req(&to, None)).await.unwrap();
    assert_eq!(q.amount_sat + q.fee_sat, left);
    let all = send_checked(&a, &q).await;
    assert_eq!(all.output.len(), 1);
    assert_eq!(payee_finds(&a, &to, &all).await, vec![left - q.fee_sat]);
    assert_eq!(a.info().await.unwrap().balance.confirmed, 0);
}

#[tokio::test]
async fn paying_a_reusable_address_with_coins_received_at_ours() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    let f = frigate(&keys().address()).await;
    f.pays(&payment(3, 50_000), 3, 899_000);
    own_coin(&a, 30_000, 1).await;
    on(&a, &f).await;
    let to = payee();
    // Needs both kinds of coin: an ordinary one and a Taproot one whose key
    // is spend key + tweak.
    let q = a.prepare_send(sp_req(&to, Some(60_000))).await.unwrap();
    let tx = send_checked(&a, &q).await;
    assert_eq!(tx.input.len(), 2);
    assert_eq!(payee_finds(&a, &to, &tx).await, vec![60_000]);
    // Private mode isn't for these: it goes as a normal payment, and says so.
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    own_coin(&a, 150_000, 1).await;
    let mut private = sp_req(&to, Some(20_000));
    private.style = SpendStyle::Private;
    let q = a.prepare_send(private).await.unwrap();
    assert!(!q.private && q.notes.iter().any(|n| n.contains("Private mode isn't available")));
    let tx = send_checked(&a, &q).await;
    assert_eq!(payee_finds(&a, &to, &tx).await, vec![20_000]);
}

#[tokio::test]
async fn speeding_up_or_cancelling_a_payment_to_a_reusable_address() {
    let dir = tempfile::tempdir().unwrap();
    let a = hot(dir.path());
    own_coin(&a, 50_000, 1).await;
    let to = payee();
    let q = a.prepare_send(sp_req(&to, Some(30_000))).await.unwrap();
    let first = send_checked(&a, &q).await;
    let txid = first.compute_txid().to_string();
    let paid_script = |tx: &Transaction| tx.output.iter().find(|o| o.script_pubkey.is_p2tr()).unwrap().script_pubkey.clone();

    // A modest speed-up takes the fee from the change: same coin, so the
    // very same output, and the payee still finds it.
    let bump = a.prepare_bump(&txid, BumpAction::SpeedUp, FeePriority::Custom(10)).await.unwrap();
    let (p, _) = OnchainAccount::decode_handle(&bump.handle).unwrap();
    assert_eq!(p.unsigned_tx.input.len(), 1);
    assert_eq!(paid_script(&p.unsigned_tx), paid_script(&first));

    // A second coin arrives; a steep speed-up now has to add it. The
    // output is made from the coins spent, so it is worked out again:
    // a different address on the chain, and still the payee's.
    own_coin(&a, 80_000, 2).await;
    let bump = a.prepare_bump(&txid, BumpAction::SpeedUp, FeePriority::Custom(400)).await.unwrap();
    let replaced = send_checked(&a, &bump).await;
    assert_eq!(replaced.input.len(), 2);
    assert_ne!(paid_script(&replaced), paid_script(&first));
    assert_eq!(payee_finds(&a, &to, &replaced).await, vec![30_000]);
    // (With the old output it would have gone to nobody.)
    let mut wrong = replaced.clone();
    for o in wrong.output.iter_mut().filter(|o| o.script_pubkey.is_p2tr()) {
        o.script_pubkey = paid_script(&first);
    }
    assert!(payee_finds(&a, &to, &wrong).await.is_empty());

    // The replacement can be sped up again, and it can be cancelled:
    // everything comes back, nothing goes to the payee.
    let rid = replaced.compute_txid().to_string();
    let again = a.prepare_bump(&rid, BumpAction::SpeedUp, FeePriority::Custom(450)).await.unwrap();
    let (p, _) = OnchainAccount::decode_handle(&again.handle).unwrap();
    assert_eq!(paid_script(&p.unsigned_tx), paid_script(&replaced));
    let cancel = a.prepare_bump(&rid, BumpAction::Cancel, FeePriority::Custom(450)).await.unwrap();
    let cancelled = send_checked(&a, &cancel).await;
    assert!(payee_finds(&a, &to, &cancelled).await.is_empty());
    assert!(cancelled.output.iter().all(|o| o.script_pubkey.is_p2wpkh()));
}

#[tokio::test]
async fn only_a_hot_account_pays_reusable_addresses_and_only_real_ones() {
    let dir = tempfile::tempdir().unwrap();
    let to = payee();
    let hardware = Custody::Hardware { device: "Coldcard Q".into(), fingerprint: "73c5da0a".into() };
    for (n, custody) in [hardware, Custody::WatchOnly].into_iter().enumerate() {
        let a = OnchainAccount::open(config(&dir.path().join(n.to_string()), custody, false)).unwrap();
        own_coin(&a, 150_000, 1).await;
        // It doesn't claim to (so the planner routes through Spending) ...
        assert!(!a.info().await.unwrap().pays.contains(&Method::SilentPayment));
        // ... and refuses if asked anyway.
        assert!(matches!(a.prepare_send(sp_req(&to, Some(20_000))).await, Err(Error::Unsupported(_))));
    }
    let a = hot(&dir.path().join("hot"));
    own_coin(&a, 150_000, 1).await;
    let bad = |address: &str| SendRequest { destination: PaymentRequest::SilentPayment { address: address.into() }, ..req(Some(20_000)) };
    // A testnet address, a damaged one, and more than there is.
    let testnet = silent::Keys { network: bitcoin::Network::Testnet, ..to.clone() }.address();
    assert!(matches!(a.prepare_send(bad(&testnet)).await, Err(Error::Network(_))));
    assert!(a.prepare_send(bad(&to.address().replace('q', "p"))).await.is_err());
    assert!(matches!(a.prepare_send(sp_req(&to, Some(900_000))).await, Err(Error::InsufficientFunds { .. })));
    // Nothing was spent or reserved by the refusals.
    assert_eq!(a.info().await.unwrap().balance.confirmed, 150_000);
}

/// Live check against the public scanning server (manual, and in CI on the
/// `silent-check` branch): `cargo test -p rail-onchain live_frigate -- --ignored --nocapture`.
/// A throwaway key made on the spot: no real wallet's scan key is sent.
#[tokio::test]
#[ignore]
async fn live_frigate() {
    use crate::push::{Notification, PushConn, SILENT_SUBSCRIBE};
    let url = std::env::var("SESSIONS_FRIGATE_URL").unwrap_or_else(|_| silent_watch::PUBLIC_SERVER.into());
    let server = electrum::ServerUrl::parse(&url).unwrap();
    let throwaway = Seed::generate(12).unwrap().master_xpriv(Network::Bitcoin).unwrap();
    let k = silent::Keys::derive(&throwaway, bitcoin::Network::Bitcoin, 0).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();

    // 0. Every line the server sends, unparsed, for a little while.
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let io = crate::push::connect_stream(&server).await.expect("connects");
        let (r, mut w) = tokio::io::split(io);
        let mut lines = tokio::io::BufReader::new(r).lines();
        let t0 = std::time::Instant::now();
        let send = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "server.version", "params": ["SessionsWallet", "1.4"]}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "blockchain.headers.subscribe", "params": []}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "blockchain.silentpayments.subscribe", "params": [hex(&k.scan.secret_bytes()), hex(&k.spend_public().serialize()), 980_000]}),
        ];
        for m in &send {
            w.write_all(format!("{m}\n").as_bytes()).await.unwrap();
        }
        w.flush().await.unwrap();
        let mut pinged = false;
        while t0.elapsed() < Duration::from_secs(25) {
            match tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await {
                Ok(Ok(Some(l))) => {
                    let shown: String = l.chars().take(600).collect();
                    println!("raw +{:?}: {shown}", t0.elapsed());
                }
                Ok(other) => {
                    println!("raw +{:?}: connection ended: {other:?}", t0.elapsed());
                    break;
                }
                Err(_) => {
                    println!("raw +{:?}: (10 s of silence)", t0.elapsed());
                    if !pinged {
                        pinged = true;
                        w.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"server.ping\",\"params\":[]}\n").await.unwrap();
                        w.flush().await.unwrap();
                    }
                }
            }
        }
    }

    // 1. The raw conversation, printed, so its real shape is on record.
    let started = std::time::Instant::now();
    let (conn, mut notes) = PushConn::open(&server).await.expect("connects");
    println!("connected to {server} in {:?}", started.elapsed());
    let features = conn.call("server.features", json!([])).await.unwrap();
    println!("server.features: {features}");
    assert!(features["silent_payments"].as_array().unwrap().iter().any(|v| v == 0));
    let tip = conn.subscribe_headers().await.unwrap();
    println!("tip: {tip}");
    let sub = conn
        .call(SILENT_SUBSCRIBE, json!([hex(&k.scan.secret_bytes()), hex(&k.spend_public().serialize()), tip - 200]))
        .await
        .unwrap();
    println!("subscribe → {sub}");
    assert_eq!(sub["address"], k.address(), "the server's address for these keys is ours");
    let mut count = 0;
    loop {
        let n = tokio::time::timeout(Duration::from_secs(120), notes.recv()).await.expect("a notification within two minutes").expect("still connected");
        if let Notification::Silent { address, permille, history } = n {
            count += 1;
            println!("notification {count} after {:?}: {permille}/1000, {} transactions", started.elapsed(), history.len());
            assert_eq!(address, k.address());
            assert!(history.is_empty(), "nobody has paid a key made a moment ago");
            if permille == 1000 {
                break;
            }
        }
    }
    // The ordinary calls the watcher makes are passed on to the backend.
    let h = conn.call("blockchain.block.header", json!([tip])).await.unwrap();
    assert_eq!(h.as_str().unwrap().len(), 160);
    let hash = script_hash(&silent::pay_script(&k, &tweak(3), 0));
    assert_eq!(conn.subscribe_scripts(std::slice::from_ref(&hash)).await, vec![Ok(None)]);
    assert!(conn.history(&hash).await.unwrap().is_empty());
    let tx = conn.call("blockchain.transaction.get", json!(["f4184fc596403b9d638783cf57adfe4c75c605f6356fbc91338530e9831e9e16"])).await.unwrap();
    let tx: Transaction = bitcoin::consensus::encode::deserialize_hex(tx.as_str().unwrap()).unwrap();
    assert_eq!(tx.compute_txid().to_string(), "f4184fc596403b9d638783cf57adfe4c75c605f6356fbc91338530e9831e9e16");
    let un = conn.call("blockchain.silentpayments.unsubscribe", json!([hex(&k.scan.secret_bytes()), hex(&k.spend_public().serialize())])).await;
    println!("unsubscribe → {un:?}");
    drop(conn);

    // 2. The account's own watcher, start to "up to date".
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path(), Custody::Hot, true);
    cfg.descriptors = descriptors::hot_single_sig(&throwaway, Network::Bitcoin, 0).unwrap();
    cfg.signer = Some(throwaway);
    let a = OnchainAccount::open(cfg).unwrap();
    let started = std::time::Instant::now();
    a.silent_set(true, Some(&url), None).await.unwrap();
    for _ in 0..600 {
        let s = status(&a).await;
        if s.phase == "ready" {
            println!("watcher up to date in {:?}: {s:?}", started.elapsed());
            assert_eq!((s.coins, s.scanned_to >= tip, s.start_height >= tip - 6), (0, true, true));
            // 3. "Look further back": the whole of Taproot's history, timed.
            let started = std::time::Instant::now();
            a.silent_rescan(709_632).await.unwrap();
            let mut last = String::new();
            for _ in 0..3000 {
                let s = status(&a).await;
                let line = format!("{} {:?}", s.phase, s.percent);
                if line != last {
                    println!("full scan +{:?}: {line}", started.elapsed());
                    last = line;
                }
                if s.phase == "ready" {
                    println!("full scan from 709,632 done in {:?}", started.elapsed());
                    return;
                }
                assert_ne!(s.phase, "error", "{:?}", s.error);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            panic!("the full scan didn't finish in ten minutes: {:?}", status(&a).await);
        }
        assert_ne!(s.phase, "error", "{:?}", s.error);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the watcher never got up to date: {:?}", status(&a).await);
}
