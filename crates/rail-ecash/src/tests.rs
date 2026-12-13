use std::path::PathBuf;
use std::sync::Arc;

use cdk::wallet::types::{Transaction, TransactionDirection, TransactionStatus};
use cdk::wallet::MintConnector;
use sessions_core::{FeePriority, Rail};

use super::*;
use crate::fake_mint::{fake_invoice, FakeLn, FakeMint, FEE_PAID, FEE_RESERVE};

const MINT: &str = "https://fake.mint";
const OTHER_MINT: &str = "https://other.mint";
const PHRASE_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PHRASE_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

// ---------- mapping ----------

fn tx(
    direction: TransactionDirection,
    method: Option<PaymentMethod>,
    status: TransactionStatus,
) -> Transaction {
    Transaction {
        mint_url: MintUrl::from_str(MINT).unwrap(),
        direction,
        amount: Amount::from(21u64),
        fee: Amount::from(2u64),
        unit: CurrencyUnit::Sat,
        ys: vec![],
        timestamp: 1_700_000_000,
        memo: Some("hi".into()),
        metadata: HashMap::new(),
        quote_id: None,
        payment_request: None,
        payment_proof: None,
        payment_method: method,
        saga_id: None,
        status,
    }
}

#[test]
fn maps_methods_and_statuses() {
    assert_eq!(method_from_cdk(None), Method::CashuToken);
    assert_eq!(
        method_from_cdk(Some(&PaymentMethod::BOLT11)),
        Method::Bolt11
    );
    assert_eq!(
        method_from_cdk(Some(&PaymentMethod::BOLT12)),
        Method::Bolt12
    );
    assert_eq!(
        status_from_cdk(TransactionStatus::Pending),
        PaymentStatus::Pending
    );
    assert_eq!(
        status_from_cdk(TransactionStatus::Completed),
        PaymentStatus::Complete
    );
    assert_eq!(
        status_from_cdk(TransactionStatus::Failed),
        PaymentStatus::Failed
    );
}

#[test]
fn maps_transaction_to_payment() {
    let acct = AccountId::from("e1");
    let mut t = tx(
        TransactionDirection::Outgoing,
        Some(PaymentMethod::BOLT11),
        TransactionStatus::Completed,
    );
    t.quote_id = Some("q1".into());
    let p = payment_from_tx(&acct, &t);
    assert_eq!(p.id, "q1");
    assert_eq!(p.direction, Direction::Outgoing);
    assert_eq!((p.amount_sat, p.fee_sat), (21, 2));
    assert_eq!(p.status, PaymentStatus::Complete);
    assert_eq!(p.method, Method::Bolt11);
    assert_eq!(p.timestamp, 1_700_000_000);
    assert_eq!(p.description.as_deref(), Some("hi"));
    assert!(p.token.is_none());

    // Our own id wins over the quote id; with neither we fall back to CDK's tx id.
    t.metadata.insert(META_PAYMENT_ID.into(), "mine".into());
    assert_eq!(payment_id(&t), "mine");
    let t = tx(
        TransactionDirection::Incoming,
        None,
        TransactionStatus::Pending,
    );
    let p = payment_from_tx(&acct, &t);
    assert_eq!(p.id, t.id().to_string());
    assert_eq!(p.direction, Direction::Incoming);
    assert_eq!(p.method, Method::CashuToken);
    assert_eq!(p.status, PaymentStatus::Pending);
}

#[test]
fn bolt11_destination_selection() {
    let inv = fake_invoice(10, 1);
    assert_eq!(
        bolt11_of(&PaymentRequest::Bolt11 {
            invoice: inv.clone()
        })
        .unwrap(),
        inv
    );
    let unified = PaymentRequest::Unified {
        options: vec![
            PaymentRequest::BitcoinAddress {
                address: "bc1q...".into(),
                amount_sat: None,
                label: None,
                payjoin: None,
            },
            PaymentRequest::Bolt11 {
                invoice: inv.clone(),
            },
        ],
    };
    assert_eq!(bolt11_of(&unified).unwrap(), inv);
    let addr = PaymentRequest::BitcoinAddress {
        address: "bc1q...".into(),
        amount_sat: None,
        label: None,
        payjoin: None,
    };
    assert!(matches!(bolt11_of(&addr), Err(Error::Unsupported(_))));
}

// ---------- end to end against an in-process fake mint ----------

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p =
            std::env::temp_dir().join(format!("rail-ecash-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn open(
    dir: &TempDir,
    id: &str,
    mint_url: &str,
    phrase: &str,
    mint: &Arc<FakeMint>,
) -> EcashAccount {
    let client: Arc<dyn MintConnector + Send + Sync> = mint.clone();
    EcashAccount::open_inner(
        EcashConfig {
            id: AccountId::from(id),
            name: format!("Ecash {id}"),
            mint_url: mint_url.into(),
            mnemonic: phrase.into(),
            db_path: dir.0.join(format!("{id}.redb")),
        },
        Some(client),
    )
    .await
    .unwrap()
}

fn bolt11_send(invoice: String) -> SendRequest {
    SendRequest {
        destination: PaymentRequest::Bolt11 { invoice },
        amount_sat: None,
        send_max: false,
        fee: FeePriority::default(),
        note: None,
        style: Default::default(),
        coins: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mint_token_redeem_melt_end_to_end() {
    let dir = TempDir::new("e2e");
    let mint = Arc::new(FakeMint::new(1));
    let alice = open(&dir, "alice", MINT, PHRASE_A, &mint).await;
    let bob = open(&dir, "bob", MINT, PHRASE_B, &mint).await;

    // --- info basics
    let info = alice.info().await.unwrap();
    assert_eq!(alice.kind(), RailKind::Ecash);
    assert_eq!(info.custody, Custody::Mint { url: MINT.into() });
    assert_eq!(info.balance, Balance::default());
    assert_eq!(
        (info.receives, info.pays),
        (vec![Method::Bolt11], vec![Method::Bolt11])
    );

    // --- receive needs an amount, and only over BOLT11
    let req = |method, amount_sat| ReceiveRequest {
        method,
        amount_sat,
        description: None,
    };
    assert!(matches!(
        alice.receive(req(Method::Bolt11, None)).await,
        Err(Error::AmountRequired)
    ));
    assert!(matches!(
        alice.receive(req(Method::CashuToken, Some(5))).await,
        Err(Error::Unsupported(_))
    ));

    // --- Lightning in: quote, unpaid sync is a no-op, pay, sync mints
    let target = alice
        .receive(ReceiveRequest {
            method: Method::Bolt11,
            amount_sat: Some(100),
            description: Some("top up".into()),
        })
        .await
        .unwrap();
    assert!(target.request.starts_with("lnbc"));
    assert_eq!(target.amount_sat, Some(100));
    let quote_id = target.watch_id.clone().unwrap();

    alice.sync().await.unwrap();
    assert_eq!(alice.info().await.unwrap().balance.confirmed, 0);

    mint.pay_mint_quote(&quote_id);
    // The websocket says so (without it, the next check comes a minute on).
    alice.live.mark_paid(&quote_id);
    alice.sync().await.unwrap();
    assert_eq!(alice.info().await.unwrap().balance.confirmed, 100);

    let history = alice.payments(10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, quote_id);
    assert_eq!(
        (history[0].direction, history[0].method),
        (Direction::Incoming, Method::Bolt11)
    );
    assert_eq!(
        (history[0].amount_sat, history[0].status),
        (100, PaymentStatus::Complete)
    );

    // --- token out
    let sent = alice
        .create_token(30, Some("for bob".into()))
        .await
        .unwrap();
    let token = sent.token.clone().unwrap();
    assert!(token.starts_with("cashu"));
    assert_eq!(
        (sent.direction, sent.method, sent.amount_sat),
        (Direction::Outgoing, Method::CashuToken, 30)
    );
    assert_eq!(sent.status, PaymentStatus::Pending);
    let info = alice.info().await.unwrap();
    assert_eq!(info.balance.confirmed, 70);
    assert_eq!(
        info.balance.pending_out, 30,
        "unclaimed token counts as pending out"
    );
    let hist = alice.payments(10).await.unwrap();
    let out = hist
        .iter()
        .find(|p| p.id == sent.id)
        .expect("token send in history under the same id");
    assert_eq!(out.status, PaymentStatus::Pending);

    // --- a token from another mint is refused without touching it
    let carol = open(&dir, "carol", OTHER_MINT, PHRASE_B, &mint).await;
    match carol
        .redeem(PaymentRequest::CashuToken {
            token: token.clone(),
        })
        .await
    {
        Err(Error::Unsupported(msg)) => {
            assert_eq!(msg, format!("token is from another mint: {MINT}"))
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }

    // --- bob redeems it
    let got = bob
        .redeem(PaymentRequest::CashuToken {
            token: token.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        (got.direction, got.method, got.amount_sat, got.fee_sat),
        (Direction::Incoming, Method::CashuToken, 30, 0)
    );
    assert_eq!(got.description.as_deref(), Some("for bob"));
    assert_eq!(bob.info().await.unwrap().balance.confirmed, 30);
    let bob_hist = bob.payments(10).await.unwrap();
    assert_eq!(bob_hist.len(), 1);
    assert_eq!(bob_hist[0].id, got.id);

    // double redeem fails
    assert!(bob
        .redeem(PaymentRequest::CashuToken {
            token: token.clone()
        })
        .await
        .is_err());
    assert_eq!(bob.info().await.unwrap().balance.confirmed, 30);

    // --- alice's sync notices the token was claimed
    alice.sync().await.unwrap();
    let info = alice.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_out), (70, 0));
    let out = alice
        .payments(10)
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.id == sent.id)
        .unwrap();
    assert_eq!(out.status, PaymentStatus::Complete);

    // --- Lightning out
    let addr = SendRequest {
        destination: PaymentRequest::BitcoinAddress {
            address: "bc1qxyz".into(),
            amount_sat: Some(5),
            label: None,
            payjoin: None,
        },
        ..bolt11_send(String::new())
    };
    assert!(matches!(
        alice.prepare_send(addr).await,
        Err(Error::Unsupported(_))
    ));

    let too_big = alice.prepare_send(bolt11_send(fake_invoice(500, 2))).await;
    assert!(
        matches!(too_big, Err(Error::InsufficientFunds { needed, available: 70 }) if needed == 500 + FEE_RESERVE),
        "{too_big:?}"
    );

    let invoice = fake_invoice(20, 3);
    let quote = alice
        .prepare_send(bolt11_send(invoice.clone()))
        .await
        .unwrap();
    assert_eq!(
        (quote.amount_sat, quote.fee_sat, quote.method),
        (20, FEE_RESERVE, Method::Bolt11)
    );
    let paid = alice.send(quote.clone(), None).await.unwrap();
    assert_eq!(paid.id, quote.handle);
    assert_eq!(
        (paid.amount_sat, paid.fee_sat, paid.status),
        (20, FEE_PAID, PaymentStatus::Complete)
    );
    assert_eq!(mint.paid_invoices.lock().unwrap().as_slice(), &[invoice]);
    assert_eq!(
        alice.info().await.unwrap().balance.confirmed,
        70 - 20 - FEE_PAID,
        "unused fee reserve came back as change"
    );

    let melt = alice
        .payments(10)
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.id == quote.handle)
        .unwrap();
    assert_eq!(
        (melt.direction, melt.method, melt.status),
        (Direction::Outgoing, Method::Bolt11, PaymentStatus::Complete)
    );

    // --- spending more than we have as a token
    let r = alice.create_token(1_000, None).await;
    assert!(
        matches!(
            r,
            Err(Error::InsufficientFunds {
                needed: 1_000,
                available: 49
            })
        ),
        "{r:?}"
    );

    // --- state survives a restart (redb file)
    drop(alice);
    let alice = open(&dir, "alice", MINT, PHRASE_A, &mint).await;
    assert_eq!(alice.info().await.unwrap().balance.confirmed, 49);
    assert_eq!(alice.payments(10).await.unwrap().len(), 3);
    assert_eq!(alice.payments(1).await.unwrap().len(), 1);
}

#[tokio::test]
async fn rejects_bad_config() {
    let dir = TempDir::new("cfg");
    let cfg = |mint_url: &str, mnemonic: &str| EcashConfig {
        id: AccountId::from("x"),
        name: "x".into(),
        mint_url: mint_url.into(),
        mnemonic: mnemonic.into(),
        db_path: dir.0.join("x.redb"),
    };
    assert!(matches!(
        EcashAccount::open(cfg(MINT, "not a phrase")).await,
        Err(Error::InvalidMnemonic(_))
    ));
    assert!(EcashAccount::open(cfg("", PHRASE_A)).await.is_err());
    // Opening without network works (nothing is fetched until sync/receive/send).
    let acct = EcashAccount::open(cfg("https://Mint.Example.com/", PHRASE_A))
        .await
        .unwrap();
    assert_eq!(acct.mint_url(), "https://mint.example.com");
}

// ---------- private Lightning through an ecash hub ----------

/// Stands in for Spending: pays invoices by paying the fake mint's quotes,
/// hands out fake invoices, resolves "addresses" to fake invoices.
struct FakeSpending {
    id: AccountId,
    mint: Arc<FakeMint>,
    tag: std::sync::atomic::AtomicU64,
}

#[async_trait::async_trait]
impl Rail for FakeSpending {
    fn id(&self) -> &AccountId {
        &self.id
    }
    fn kind(&self) -> RailKind {
        RailKind::Spark
    }
    async fn info(&self) -> Result<AccountInfo> {
        Ok(AccountInfo {
            id: self.id.clone(),
            name: "Spending".into(),
            rail: RailKind::Spark,
            custody: Custody::Hot,
            balance: Balance::default(),
            receives: vec![Method::Bolt11],
            pays: vec![Method::Bolt11],
            group: None,
            account_index: None,
            scanning: false,
            scan_error: None,
            scan_status: None,
        })
    }
    async fn sync(&self) -> Result<()> {
        Ok(())
    }
    async fn receive(&self, req: ReceiveRequest) -> Result<ReceiveTarget> {
        let n = self.tag.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(ReceiveTarget {
            method: Method::Bolt11,
            request: fake_invoice(req.amount_sat.unwrap(), 1000 + n),
            amount_sat: req.amount_sat,
            fee_sat: None,
            expires_at: None,
            watch_id: None,
            via: None,
        })
    }
    async fn invoice_for(&self, _r: &PaymentRequest, amount: Sats) -> Result<String> {
        Ok(fake_invoice(amount, 77))
    }
    async fn prepare_send(&self, req: SendRequest) -> Result<SendQuote> {
        let PaymentRequest::Bolt11 { invoice } = req.destination else { panic!("bolt11") };
        Ok(SendQuote {
            account: self.id.clone(),
            method: Method::Bolt11,
            amount_sat: req.amount_sat.unwrap(),
            fee_sat: 1,
            handle: invoice,
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: vec![],
        })
    }
    async fn send(&self, quote: SendQuote, _: Option<String>) -> Result<Payment> {
        assert!(self.mint.pay_invoice(&quote.handle), "paid an invoice that isn't the mint's");
        Ok(Payment {
            id: "p1".into(),
            account: self.id.clone(),
            direction: Direction::Outgoing,
            amount_sat: quote.amount_sat,
            fee_sat: 1,
            status: PaymentStatus::Complete,
            method: Method::Bolt11,
            timestamp: 0,
            description: None,
            token: None,
        })
    }
    async fn payments(&self, _: usize) -> Result<Vec<Payment>> {
        Ok(vec![])
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_send_and_receive_hop_through_ecash() {
    let dir = TempDir::new("private");
    let mint = Arc::new(FakeMint::new(3));
    let hub = Arc::new(open(&dir, "hub", MINT, PHRASE_A, &mint).await);
    let spending = Arc::new(FakeSpending {
        id: AccountId::from("spending"),
        mint: mint.clone(),
        tag: Default::default(),
    });
    let w = sessions_core::Wallet::new();
    w.add_account(hub.clone()).await;
    w.add_account(spending.clone()).await;

    // --- send 1,000 sats to "alice@example.com", privately
    let p = w
        .prepare_private_pay("alice@example.com", Some(1_000), &"spending".into(), &"hub".into())
        .await
        .unwrap();
    assert_eq!(p.amount_sat, 1_000);
    assert!(p.fund_sat >= 1_000 + FEE_RESERVE, "{}", p.fund_sat);
    // The recipient's invoice (same payment hash; the timestamp may differ).
    let hash = |i: &str| *i.parse::<cdk::lightning_invoice::Bolt11Invoice>().unwrap().payment_hash();
    assert_eq!(hash(&p.invoice), hash(&fake_invoice(1_000, 77)));
    let paid = w.pay_private(p.clone()).await.unwrap();
    assert_eq!(paid.len(), 2);
    assert_eq!(paid[0].direction, Direction::Internal);
    // The mint paid the recipient's invoice, not ours.
    assert!(mint.paid_invoices.lock().unwrap().contains(&p.invoice));
    // Unused reserve and margin stay in the hub as change.
    let left = hub.info().await.unwrap().balance.confirmed;
    assert_eq!(left, p.fund_sat - 1_000 - FEE_PAID);

    // --- receive 5,000 privately into Spending
    let target = hub
        .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(5_000), description: None })
        .await
        .unwrap();
    let quote = target.watch_id.unwrap();
    // Not paid yet: nothing to forward.
    assert!(w
        .forward_private_receive(&"hub".into(), &quote, &"spending".into(), 5_000)
        .await
        .unwrap()
        .is_none());
    mint.pay_mint_quote(&quote);
    hub.live.mark_paid(&quote);
    let fwd = w
        .forward_private_receive(&"hub".into(), &quote, &"spending".into(), 5_000)
        .await
        .unwrap()
        .expect("forwarded");
    assert_eq!(fwd.direction, Direction::Internal);
    assert!(fwd.amount_sat >= 5_000 - 60 && fwd.amount_sat < 5_000, "{}", fwd.amount_sat);
    // Most of it moved on; only fee change is left behind.
    let after = hub.info().await.unwrap().balance.confirmed;
    assert!(after < left + 60, "{after}");
}

#[tokio::test]
async fn a_damaged_database_is_set_aside_and_rebuilt() {
    let dir = TempDir::new("damaged");
    let mint = Arc::new(FakeMint::new(9));
    drop(open(&dir, "e", MINT, PHRASE_A, &mint).await);
    let path = dir.0.join("e.redb");
    // Scribble over everything after the header.
    let mut bytes = std::fs::read(&path).unwrap();
    for (i, b) in bytes.iter_mut().enumerate().skip(512) {
        *b = (i * 7 % 251) as u8;
    }
    std::fs::write(&path, &bytes).unwrap();
    let a = open(&dir, "e", MINT, PHRASE_A, &mint).await;
    assert_eq!(a.info().await.unwrap().balance.confirmed, 0);
    let aside = std::fs::read_dir(&dir.0)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().contains("damaged-"));
    assert!(aside, "the damaged file is kept");
}

/// Reopening an account while the previous handle is still alive (an unlock
/// while something holds the old wallet) shares the database instead of
/// failing "Database already open. Cannot acquire lock."
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopening_while_still_open_shares_the_database() {
    let dir = TempDir::new("reopen");
    let mint = Arc::new(FakeMint::new(9));
    let first = open(&dir, "e", MINT, PHRASE_A, &mint).await;
    let second = open(&dir, "e", MINT, PHRASE_A, &mint).await;
    assert_eq!(second.info().await.unwrap().balance.confirmed, 0);
    drop(first);
    drop(second);
    // Once everything has let go, it opens afresh.
    let third = open(&dir, "e", MINT, PHRASE_A, &mint).await;
    assert_eq!(third.info().await.unwrap().balance.confirmed, 0);
}

/// Manual: how long a fresh account's first sync (the restore scan) takes
/// against a real mint. `cargo test -p rail-ecash real_mint_first_sync -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn real_mint_first_sync_timing() {
    let dir = TempDir::new("realmint");
    let acct = EcashAccount::open(EcashConfig {
        id: AccountId::from("e"),
        name: "Ecash".into(),
        mint_url: "https://mint.minibits.cash/Bitcoin".into(),
        mnemonic: PHRASE_A.into(),
        db_path: dir.0.join("e.redb"),
    })
    .await
    .unwrap();
    for round in 1..=2 {
        let t = std::time::Instant::now();
        let r = acct.sync().await;
        eprintln!("sync {round}: {:?} in {:.1} s", r.map(|_| ()), t.elapsed().as_secs_f64());
    }
}

/// Manual: claiming someone else's paid quote against a real mint is refused
/// (the key doesn't come from this phrase) and changes nothing.
/// `cargo test -p rail-ecash real_mint_claim -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn real_mint_claim_foreign_quote_is_refused() {
    let dir = TempDir::new("realclaim");
    let acct = EcashAccount::open(EcashConfig {
        id: AccountId::from("e"),
        name: "Ecash".into(),
        mint_url: "https://mint.minibits.cash/Bitcoin".into(),
        mnemonic: PHRASE_A.into(),
        db_path: dir.0.join("e.redb"),
    })
    .await
    .unwrap();
    acct.sync().await.unwrap();
    let t = std::time::Instant::now();
    let r = acct.claim_quote("01a20e5e-e71b-7720-9882-1e994c2c5393").await;
    eprintln!("claim: {r:?} in {:.1} s", t.elapsed().as_secs_f64());
    assert!(r.unwrap_err().to_string().contains("recovery phrase"));
    let r = acct.claim_quote("not-a-quote").await;
    eprintln!("bad id: {r:?}");
    assert!(r.is_err());
}

/// Ecash another device on the same phrase spent drops out of this device's
/// balance on its next sync (and only once the throttle allows a check).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ecash_spent_on_another_device_drops_out() {
    let dir = TempDir::new("spentelsewhere");
    let mint = Arc::new(FakeMint::new(11));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    let target = a
        .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(100), description: None })
        .await
        .unwrap();
    mint.pay_mint_quote(target.watch_id.as_deref().unwrap());
    a.sync().await.unwrap();
    assert_eq!(a.info().await.unwrap().balance.confirmed, 100);

    // Another device spends all of it.
    let proofs = a.wallet.get_unspent_proofs().await.unwrap();
    mint.spend_elsewhere(proofs.iter().map(|p| p.y().unwrap()));
    *a.last_spent_check.lock().unwrap() = None;
    a.sync().await.unwrap();
    assert_eq!(a.info().await.unwrap().balance.confirmed, 0);
}

async fn receive_paid(acct: &EcashAccount, mint: &FakeMint, sats: u64) {
    let t = acct
        .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(sats), description: None })
        .await
        .unwrap();
    mint.pay_mint_quote(t.watch_id.as_deref().unwrap());
    acct.sync().await.unwrap();
}

async fn counter(acct: &EcashAccount) -> u32 {
    let ks = acct.wallet.keysets(Default::default()).await.unwrap();
    acct.wallet.localstore.increment_keyset_counter(&ks[0].id, 0).await.unwrap()
}

/// What the app does with shared counters: the highest per key, everyone's.
fn merged(all: &[std::collections::BTreeMap<String, u32>]) -> std::collections::BTreeMap<String, u32> {
    let mut out = std::collections::BTreeMap::new();
    for m in all {
        for (k, v) in m {
            let e = out.entry(k.clone()).or_insert(0);
            *e = (*e).max(*v);
        }
    }
    out
}

/// Two linked devices in their own ranges: each sees the other's ecash
/// through the shared counters, never collides, and stays in its range.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linked_devices_share_ecash_through_counters() {
    let dir = TempDir::new("twodev");
    let mint = Arc::new(FakeMint::new(21));
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    desk.set_slot(1);
    phone.set_slot(2);

    receive_paid(&desk, &mint, 100).await;
    let c = counter(&desk).await;
    assert!((repair::SLOT..2 * repair::SLOT).contains(&c), "desk in its range: {c}");

    phone.set_peer_counters(&desk.counters().await.unwrap());
    phone.sync().await.unwrap();
    assert_eq!(phone.info().await.unwrap().balance.confirmed, 100);
    assert!(counter(&phone).await >= 2 * repair::SLOT, "phone in its range");

    receive_paid(&phone, &mint, 50).await;
    let shared = merged(&[desk.counters().await.unwrap(), phone.counters().await.unwrap()]);
    desk.set_peer_counters(&shared);
    phone.set_peer_counters(&shared);
    desk.sync().await.unwrap();
    phone.sync().await.unwrap();
    receive_paid(&desk, &mint, 25).await;
    let shared = merged(&[desk.counters().await.unwrap(), phone.counters().await.unwrap()]);
    phone.set_peer_counters(&shared);
    phone.sync().await.unwrap();
    assert_eq!(desk.info().await.unwrap().balance.confirmed, 175);
    assert_eq!(phone.info().await.unwrap().balance.confirmed, 175);
}

/// Following another device asks the mint for just its new outputs: one
/// request for a receive, none when it hasn't added anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn following_a_device_asks_only_for_its_new_outputs() {
    let dir = TempDir::new("follow");
    let mint = Arc::new(FakeMint::new(25));
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    desk.set_slot(1);
    phone.set_slot(2);
    receive_paid(&desk, &mint, 177).await;
    phone.set_peer_counters(&desk.counters().await.unwrap());

    let before = mint.count("post_restore");
    assert_eq!(phone.follow_peers().await.unwrap(), 177);
    assert_eq!(mint.count("post_restore") - before, 1);
    let before = mint.total();
    assert_eq!(phone.follow_peers().await.unwrap(), 0);
    assert_eq!(mint.total(), before, "nothing new, no requests");
}

/// A new database finds ecash in the shared range and in every device's
/// range, without being told which ranges are in use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_finds_ecash_in_every_range() {
    let dir = TempDir::new("restore");
    let mint = Arc::new(FakeMint::new(23));
    let old = open(&dir, "old", MINT, PHRASE_A, &mint).await; // an older version
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    desk.set_slot(1);
    phone.set_slot(3);
    receive_paid(&old, &mint, 10).await;
    receive_paid(&desk, &mint, 20).await;
    receive_paid(&phone, &mint, 40).await;
    // A gap inside a range (a skip after a collision) is crossed.
    phone.skip_ahead().await.unwrap();
    receive_paid(&phone, &mint, 80).await;

    let fresh = open(&dir, "fresh", MINT, PHRASE_A, &mint).await;
    fresh.set_slot(2);
    assert_eq!(fresh.restore_scan().await.unwrap(), 150);
    assert_eq!(fresh.info().await.unwrap().balance.confirmed, 150);
    // It then mints in its own range, past nothing of anyone else's.
    fresh.ensure_slot().await.unwrap();
    receive_paid(&fresh, &mint, 5).await;
    assert_eq!(fresh.info().await.unwrap().balance.confirmed, 155);
}

/// Once caught up, more syncs ask the mint nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_again_asks_the_mint_nothing() {
    let dir = TempDir::new("quiet");
    let mint = Arc::new(FakeMint::new(29));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    a.set_slot(1);
    receive_paid(&a, &mint, 100).await;
    // An invoice that's never paid, too.
    a.receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(7), description: None })
        .await
        .unwrap();
    a.sync().await.unwrap();
    let before = mint.total();
    for _ in 0..5 {
        a.sync().await.unwrap();
    }
    let made: Vec<_> = mint.requests.lock().unwrap()[before..].to_vec();
    assert!(made.is_empty(), "requests: {made:?}");
}

/// An expired invoice nobody paid gets one last look, then is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_unpaid_quotes_are_forgotten() {
    let dir = TempDir::new("expired");
    let mint = Arc::new(FakeMint::new(30));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    mint.expired_quotes.store(true, std::sync::atomic::Ordering::SeqCst);
    a.receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(7), description: None })
        .await
        .unwrap();
    assert_eq!(a.wallet.get_unissued_mint_quotes().await.unwrap().len(), 1);
    a.sync().await.unwrap();
    assert!(a.wallet.get_unissued_mint_quotes().await.unwrap().is_empty());
}

/// "Check the mint" can't be pressed over and over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn check_the_mint_is_rate_limited() {
    let dir = TempDir::new("checkrate");
    let mint = Arc::new(FakeMint::new(31));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    a.set_slot(1);
    a.check_mint().await.unwrap();
    let before = mint.total();
    let e = a.check_mint().await.unwrap_err().to_string();
    assert!(e.contains("try again"), "{e}");
    assert_eq!(mint.total(), before);
}

/// Two devices still in the shared range (an older version on one): one
/// collides with outputs the other used, skips ahead and retries, and the
/// receive still lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_behind_recovers_from_a_collision() {
    let dir = TempDir::new("collide");
    let mint = Arc::new(FakeMint::new(22));
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    receive_paid(&desk, &mint, 100).await;
    // The phone hasn't caught up: its counter starts where the desk's did.
    receive_paid(&phone, &mint, 40).await;
    let info = phone.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (40, 0));
    // The desk's ecash arrives through its counter, as usual.
    phone.set_peer_counters(&desk.counters().await.unwrap());
    phone.sync().await.unwrap();
    assert_eq!(phone.info().await.unwrap().balance.confirmed, 140);
}

/// The same, against a mint that answers a reused output with 20006 "already
/// paid" (Minibits): CDK files the attempt as ambiguous; the wallet confirms
/// with the mint that nothing was issued, releases it, skips ahead, retries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_behind_recovers_when_the_mint_says_already_paid() {
    let dir = TempDir::new("collide20006");
    let mint = Arc::new(FakeMint::new(24));
    mint.collisions_like_minibits.store(true, std::sync::atomic::Ordering::SeqCst);
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    receive_paid(&desk, &mint, 100).await;
    receive_paid(&phone, &mint, 40).await;
    let info = phone.info().await.unwrap();
    assert_eq!((info.balance.confirmed, info.balance.pending_in), (40, 0));
    // And nothing is left stuck for the next sync.
    phone.set_peer_counters(&desk.counters().await.unwrap());
    phone.sync().await.unwrap();
    assert_eq!(phone.info().await.unwrap().balance.confirmed, 140);
}

/// Manual: a restore scan and "Check the mint" against a real mint.
/// `cargo test -p rail-ecash real_mint_check -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn real_mint_check_the_mint() {
    let dir = TempDir::new("realcheck");
    let acct = EcashAccount::open(EcashConfig {
        id: AccountId::from("e"),
        name: "Ecash".into(),
        mint_url: "https://mint.minibits.cash/Bitcoin".into(),
        mnemonic: PHRASE_A.into(),
        db_path: dir.0.join("e.redb"),
    })
    .await
    .unwrap();
    let t = std::time::Instant::now();
    let r = acct.restore_scan().await;
    eprintln!("restore_scan: {r:?} in {:.1} s", t.elapsed().as_secs_f64());
    r.unwrap();
    let r = acct.check_mint().await;
    eprintln!("check_mint: {r:?}");
    r.unwrap();
}

/// The NUT-20 quote-lock counter travels with the shared counters, so the
/// next quote on the other device locks with a fresh key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quote_lock_counter_is_shared_between_devices() {
    let dir = TempDir::new("quotectr");
    let mint = Arc::new(FakeMint::new(26));
    let desk = open(&dir, "desk", MINT, PHRASE_A, &mint).await;
    let phone = open(&dir, "phone", MINT, PHRASE_A, &mint).await;
    receive_paid(&desk, &mint, 10).await;
    receive_paid(&desk, &mint, 20).await;
    let desk_counters = desk.counters().await.unwrap();
    let key = format!("nut20_quote:{}", desk.wallet.mint_url);
    assert_eq!(desk_counters[&key], 2);
    phone.set_peer_counters(&desk_counters);
    phone.follow_peers().await.unwrap();
    assert_eq!(phone.counters().await.unwrap()[&key], 2);
    // And the phone's next quote doesn't reuse the desk's lock keys.
    receive_paid(&phone, &mint, 5).await;
    assert_eq!(phone.counters().await.unwrap()[&key], 3);
}

/// Reachability comes from how requests went: a connection error marks the
/// mint unreachable, any answer (even a refusal) clears it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mint_contact_tracks_connection_errors_only() {
    let dir = TempDir::new("contact");
    let mint = Arc::new(FakeMint::new(27));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    assert!(a.mint_contact().error.is_none());
    a.note_contact::<()>(&Err(sessions_core::Error::Network(
        "ecash error: Http transport error None: No route to host (os error 65)".into(),
    )));
    assert!(a.mint_contact().error.unwrap().contains("No route"));
    a.note_contact::<()>(&Err(sessions_core::Error::Invalid("Token already spent".into())));
    let c = a.mint_contact();
    assert!(c.error.is_none() && c.last_ok_at.is_some());
}

/// A mint this device can't reach is reported as unreachable after a sync,
/// stays reported on the next syncs (even ones that don't need the mint),
/// and clears once a request gets through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_mint_is_reported_until_it_answers() {
    let dir = TempDir::new("offline");
    let mint = Arc::new(FakeMint::new(28));
    let a = open(&dir, "a", MINT, PHRASE_A, &mint).await;
    receive_paid(&a, &mint, 100).await;
    assert!(a.mint_contact().error.is_none());

    mint.offline.store(true, std::sync::atomic::Ordering::SeqCst);
    *a.last_spent_check.lock().unwrap() = None;
    let _ = a.sync().await;
    assert!(a.mint_contact().error.is_some(), "reported after the first sync");
    for _ in 0..3 {
        let _ = a.sync().await;
        assert!(a.mint_contact().error.is_some(), "still reported on later syncs");
    }

    mint.offline.store(false, std::sync::atomic::Ordering::SeqCst);
    *a.last_spent_check.lock().unwrap() = None;
    a.sync().await.unwrap();
    assert!(a.mint_contact().error.is_none());
}

/// A stand-in for the mint's websocket: records what's subscribed, sends
/// what the test hands it.
struct FakeWs {
    url: String,
    subscribed: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    send: tokio::sync::mpsc::UnboundedSender<String>,
}

async fn fake_ws() -> FakeWs {
    use futures_util::{SinkExt, StreamExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let subscribed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (send, mut outbox) = tokio::sync::mpsc::unbounded_channel::<String>();
    let subs = subscribed.clone();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        loop {
            tokio::select! {
                m = ws.next() => match m {
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) => {
                        let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                        let id = v["id"].clone();
                        let sub = v["params"]["subId"].clone();
                        subs.lock().unwrap().push(v);
                        let ok = serde_json::json!({"jsonrpc": "2.0", "result": {"status": "OK", "subId": sub}, "id": id});
                        ws.send(tokio_tungstenite::tungstenite::Message::text(ok.to_string())).await.unwrap();
                    }
                    Some(Ok(_)) => {}
                    _ => return,
                },
                out = outbox.recv() => match out {
                    Some(t) => ws.send(tokio_tungstenite::tungstenite::Message::text(t)).await.unwrap(),
                    None => return,
                },
            }
        }
    });
    FakeWs { url, subscribed, send }
}

impl FakeWs {
    /// Filters subscribed for `kind`.
    fn filters(&self, kind: &str) -> Vec<String> {
        self.subscribed
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["params"]["kind"] == kind)
            .flat_map(|v| v["params"]["filters"].as_array().cloned().unwrap_or_default())
            .filter_map(|f| f.as_str().map(String::from))
            .collect()
    }

    fn notify(&self, payload: serde_json::Value) {
        let m = serde_json::json!({"jsonrpc": "2.0", "method": "subscribe", "params": {"subId": "s", "payload": payload}});
        self.send.send(m.to_string()).unwrap();
    }
}

async fn eventually(what: &str, mut f: impl AsyncFnMut() -> bool) {
    for _ in 0..100 {
        if f().await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

/// The mint's websocket: spent ecash drops out and a paid quote is
/// collected as the mint says so, with no polling.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_websocket_reports_spent_ecash_and_paid_quotes() {
    let dir = TempDir::new("ws");
    let mint = Arc::new(FakeMint::new(32));
    let ws = fake_ws().await;
    let a = Arc::new(open(&dir, "a", MINT, PHRASE_A, &mint).await);
    a.set_slot(1);
    receive_paid(&a, &mint, 100).await;
    a.set_ws_url(&ws.url);
    a.start_live();

    // Every proof gets watched.
    let proofs = a.wallet.get_unspent_proofs().await.unwrap();
    let ys: Vec<String> = proofs.iter().map(|p| p.y().unwrap().to_hex()).collect();
    eventually("proofs subscribed", async || {
        let f = ws.filters("proof_state");
        ys.iter().all(|y| f.contains(y))
    })
    .await;
    assert!(a.live.connected() && a.live.covering());

    // Another device spends one: it drops out, without asking the mint.
    let before = mint.total();
    let gone = proofs[0].amount.to_u64();
    ws.notify(serde_json::json!({"Y": ys[0], "state": "SPENT", "witness": null}));
    eventually("spent ecash dropped", async || {
        a.info().await.unwrap().balance.confirmed == 100 - gone
    })
    .await;
    assert_eq!(mint.total(), before, "no requests");

    // A new invoice is watched; waiting on it doesn't poll.
    let t = a
        .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(30), description: None })
        .await
        .unwrap();
    let quote = t.watch_id.unwrap();
    eventually("quote subscribed", async || ws.filters("bolt11_mint_quote").contains(&quote)).await;
    assert!(!a.check_incoming(&quote).await.unwrap()); // asks once
    let before = mint.total();
    for _ in 0..5 {
        assert!(!a.check_incoming(&quote).await.unwrap());
    }
    assert_eq!(mint.total(), before, "waiting doesn't poll");

    // Paid: the mint says so, and the next check collects it.
    mint.pay_mint_quote(&quote);
    ws.notify(serde_json::json!({"quote": quote, "state": "PAID", "amount_paid": 30, "amount_issued": 0}));
    eventually("paid notice", async || a.live.paid(&quote)).await;
    assert!(a.check_incoming(&quote).await.unwrap());
    assert_eq!(a.info().await.unwrap().balance.confirmed, 130 - gone);
}

// ---------- one wallet, several mints ----------

/// A wallet over two fake mints: "a" is the main mint, "b" the fallback.
struct TwoMints {
    _dir: TempDir,
    wallet: EcashWallet,
    a: Arc<EcashAccount>,
    b: Arc<EcashAccount>,
    mint_a: Arc<FakeMint>,
    mint_b: Arc<FakeMint>,
    ln: Arc<FakeLn>,
}

/// `sharing`: whether each mint shares payments (NUT-15).
async fn two_mints(tag: &str, sharing: (bool, bool)) -> TwoMints {
    let dir = TempDir::new(tag);
    let ln = Arc::new(FakeLn::default());
    let mint_a = Arc::new(FakeMint::new(11));
    let mint_b = Arc::new(FakeMint::new(22));
    if sharing.0 {
        mint_a.share_payments(&ln);
    }
    if sharing.1 {
        mint_b.share_payments(&ln);
    }
    let a = Arc::new(open(&dir, "a", MINT, PHRASE_A, &mint_a).await);
    let b = Arc::new(open(&dir, "b", OTHER_MINT, PHRASE_A, &mint_b).await);
    let wallet =
        EcashWallet::new(AccountId::from("a"), "Ecash".into(), vec![a.clone(), b.clone()]).unwrap();
    TwoMints { _dir: dir, wallet, a, b, mint_a, mint_b, ln }
}

async fn balance(r: &dyn Rail) -> u64 {
    r.info().await.unwrap().balance.confirmed
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wallet_adds_up_its_mints_and_receives_into_the_main_one() {
    let t = two_mints("multi-sum", (true, true)).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    // Receiving goes to the main mint, and says nothing about it.
    let target = t
        .wallet
        .receive(ReceiveRequest { method: Method::Bolt11, amount_sat: Some(1000), description: None })
        .await
        .unwrap();
    assert_eq!(target.via, None);
    let quote = target.watch_id.clone().unwrap();
    t.mint_a.pay_mint_quote(&quote);
    t.wallet.sync().await.unwrap();

    assert_eq!(balance(t.a.as_ref()).await, 1000);
    assert_eq!(balance(t.b.as_ref()).await, 500);
    assert_eq!(balance(&t.wallet).await, 1500);
    let info = t.wallet.info().await.unwrap();
    assert_eq!(info.id, AccountId::from("a"));
    assert_eq!(info.name, "Ecash");

    // One activity list, every line under the wallet's own id.
    let pays = t.wallet.payments(10).await.unwrap();
    assert_eq!(pays.len(), 2);
    assert!(pays.iter().all(|p| p.account == AccountId::from("a")));
    assert_eq!(pays.iter().map(|p| p.amount_sat).sum::<u64>(), 1500);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiving_falls_back_while_the_main_mint_is_down_and_returns_to_it() {
    let t = two_mints("multi-fallback", (true, true)).await;
    let ask = || ReceiveRequest { method: Method::Bolt11, amount_sat: Some(700), description: None };

    t.mint_a.offline.store(true, std::sync::atomic::Ordering::SeqCst);
    let target = t.wallet.receive(ask()).await.unwrap();
    assert_eq!(target.via.as_deref(), Some("other.mint"), "the fallback took it, and it says so");
    assert!(t.a.mint_contact().error.is_some());
    let quote = target.watch_id.clone().unwrap();
    t.mint_b.pay_mint_quote(&quote);
    // The wallet finds the quote at the mint that made it.
    assert!(t.wallet.check_incoming(&quote).await.unwrap());
    assert_eq!(balance(t.b.as_ref()).await, 700);
    assert_eq!(balance(&t.wallet).await, 700);
    // Still down: still the fallback, and syncing isn't an error.
    assert_eq!(t.wallet.receive(ask()).await.unwrap().via.as_deref(), Some("other.mint"));
    t.wallet.sync().await.unwrap();

    // Back: the next receive goes to the main mint again.
    t.mint_a.offline.store(false, std::sync::atomic::Ordering::SeqCst);
    let target = t.wallet.receive(ask()).await.unwrap();
    assert_eq!(target.via, None);
    assert!(t.a.mint_contact().error.is_none());

    // Both down: an error, not a made-up invoice.
    t.mint_a.offline.store(true, std::sync::atomic::Ordering::SeqCst);
    t.mint_b.offline.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(t.wallet.receive(ask()).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_mint_pays_when_one_holds_enough() {
    let t = two_mints("multi-one", (true, true)).await;
    receive_paid(&t.a, &t.mint_a, 1000).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    let invoice = fake_invoice(300, 1);
    let q = t.wallet.prepare_send(bolt11_send(invoice.clone())).await.unwrap();
    assert!(q.parts.is_empty(), "nothing to show: one mint pays");
    assert_eq!((q.amount_sat, q.fee_sat), (300, FEE_RESERVE));
    let p = t.wallet.send(q, None).await.unwrap();
    assert_eq!(p.status, PaymentStatus::Complete);
    assert_eq!((p.amount_sat, p.fee_sat), (300, FEE_PAID));
    assert_eq!(t.mint_a.paid_invoices.lock().unwrap().as_slice(), &[invoice]);
    assert!(t.mint_b.paid_invoices.lock().unwrap().is_empty());
    assert_eq!(balance(t.a.as_ref()).await, 1000 - 300 - FEE_PAID);
    assert_eq!(balance(t.b.as_ref()).await, 500);

    // More than the main mint has left, but the fallback covers it alone.
    receive_paid(&t.b, &t.mint_b, 400).await;
    let q = t.wallet.prepare_send(bolt11_send(fake_invoice(800, 2))).await.unwrap();
    assert!(q.parts.is_empty());
    t.wallet.send(q, None).await.unwrap();
    assert_eq!(balance(t.b.as_ref()).await, 900 - 800 - FEE_PAID);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mints_share_a_payment_no_one_of_them_can_make() {
    let t = two_mints("multi-share", (true, true)).await;
    receive_paid(&t.a, &t.mint_a, 1000).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    let invoice = fake_invoice(1200, 3);
    let q = t.wallet.prepare_send(bolt11_send(invoice.clone())).await.unwrap();
    assert_eq!(q.amount_sat, 1200);
    assert_eq!(q.parts.len(), 2, "{:?}", q.parts);
    assert_eq!(q.parts.iter().map(|p| p.amount_sat).sum::<u64>(), 1200);
    assert_eq!(q.fee_sat, 2 * FEE_RESERVE);
    // The fullest mint takes the bigger part, and each part fits its mint.
    assert_eq!(q.parts[0].source, "fake.mint");
    assert!(q.parts[0].amount_sat + q.parts[0].fee_sat <= 1000);
    assert!(q.parts[1].amount_sat + q.parts[1].fee_sat <= 500);

    let p = t.wallet.send(q, None).await.unwrap();
    assert_eq!(p.status, PaymentStatus::Complete);
    assert_eq!((p.amount_sat, p.fee_sat), (1200, 2 * FEE_PAID));
    assert_eq!(t.ln.settled.lock().unwrap().as_slice(), &[invoice]);
    assert_eq!(balance(&t.wallet).await, 1500 - 1200 - 2 * FEE_PAID);

    // One line in the activity for the whole payment.
    let out: Vec<_> = t
        .wallet
        .payments(10)
        .await
        .unwrap()
        .into_iter()
        .filter(|p| p.direction == Direction::Outgoing)
        .collect();
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!((out[0].amount_sat, out[0].fee_sat), (1200, 2 * FEE_PAID));
    assert_eq!(out[0].status, PaymentStatus::Complete);
    assert_eq!(out[0].id, p.id);

    // More than everything: says how much there is.
    match t.wallet.prepare_send(bolt11_send(fake_invoice(5000, 4))).await {
        Err(Error::InsufficientFunds { needed, available }) => {
            assert_eq!((needed, available), (5000, 1500 - 1200 - 2 * FEE_PAID));
        }
        other => panic!("expected InsufficientFunds, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_payment_that_cannot_complete_gives_everything_back() {
    let t = two_mints("multi-fail", (true, true)).await;
    receive_paid(&t.a, &t.mint_a, 1000).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    let q = t.wallet.prepare_send(bolt11_send(fake_invoice(1200, 5))).await.unwrap();
    assert_eq!(q.parts.len(), 2);
    // One mint drops out between the quote and the payment: its part never
    // goes out, so the other mint's part is never taken.
    t.mint_b.offline.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = t.wallet.send(q, None).await;
    // The main mint's part failed for certain. The other mint never
    // answered, so its part isn't known either way: pending, not "sent".
    if let Ok(p) = &r {
        assert_eq!(p.status, PaymentStatus::Pending, "{p:?}");
    }
    assert!(t.ln.settled.lock().unwrap().is_empty());
    assert_eq!(balance(t.a.as_ref()).await, 1000, "the main mint's part came back at once");

    // When the mint answers again, its part is found unpaid and comes back.
    t.mint_b.offline.store(false, std::sync::atomic::Ordering::SeqCst);
    t.wallet.sync().await.unwrap();
    assert_eq!(balance(t.a.as_ref()).await, 1000, "the main mint's part came back");
    assert_eq!(balance(t.b.as_ref()).await, 500);
    let pending = t.wallet.info().await.unwrap().balance.pending_out;
    assert_eq!(pending, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mints_that_cannot_share_say_so_and_spend_nothing() {
    // The fallback doesn't share payments.
    let t = two_mints("multi-noshare", (true, false)).await;
    receive_paid(&t.a, &t.mint_a, 1000).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    let e = t.wallet.prepare_send(bolt11_send(fake_invoice(1200, 6))).await.unwrap_err();
    assert!(e.to_string().contains("can't share a payment"), "{e}");
    assert_eq!(balance(&t.wallet).await, 1500);
    // Either one alone still pays what it can.
    let q = t.wallet.prepare_send(bolt11_send(fake_invoice(450, 7))).await.unwrap();
    t.wallet.send(q, None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mint_can_be_emptied_into_another() {
    let t = two_mints("multi-move", (true, true)).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    let moved = t
        .wallet
        .move_between(&AccountId::from("b"), &AccountId::from("a"))
        .await
        .unwrap();
    assert!(moved > 450 && moved < 500, "{moved}");
    // The fallback paid the main mint's invoice.
    let invoice = t.mint_b.paid_invoices.lock().unwrap().last().cloned().unwrap();
    assert!(t.mint_a.pay_invoice(&invoice));
    // As the mint's websocket would say (the move already asked once).
    for q in t.a.wallet.get_unissued_mint_quotes().await.unwrap() {
        t.a.live.mark_paid(&q.id);
    }
    t.wallet.sync().await.unwrap();
    assert_eq!(balance(t.a.as_ref()).await, moved);
    let left = balance(t.b.as_ref()).await;
    assert!(left < 20, "what's left is the unused fee reserve: {left}");
    assert_eq!(balance(&t.wallet).await, 500 - FEE_PAID);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tokens_belong_to_one_mint() {
    let t = two_mints("multi-token", (true, true)).await;
    receive_paid(&t.a, &t.mint_a, 100).await;
    receive_paid(&t.b, &t.mint_b, 500).await;

    // Made from a mint that holds enough (here only the fallback does).
    let made = t.wallet.create_token(300, None).await.unwrap();
    assert_eq!(made.account, AccountId::from("a"));
    let token = made.token.clone().unwrap();
    assert_eq!(balance(t.a.as_ref()).await, 100);
    // More than any one mint holds, though the wallet holds it in all.
    receive_paid(&t.a, &t.mint_a, 150).await;
    let e = t.wallet.create_token(400, None).await.unwrap_err();
    assert!(e.to_string().contains("comes from one mint"), "{e}");

    // A second wallet on another phrase redeems it into the mint it's from.
    let dir = TempDir::new("multi-token-2");
    let a2 = Arc::new(open(&dir, "a2", MINT, PHRASE_B, &t.mint_a).await);
    let b2 = Arc::new(open(&dir, "b2", OTHER_MINT, PHRASE_B, &t.mint_b).await);
    let other = EcashWallet::new(AccountId::from("a2"), "Ecash".into(), vec![a2.clone(), b2.clone()]).unwrap();
    let got = other.redeem(PaymentRequest::CashuToken { token }).await.unwrap();
    assert_eq!(got.account, AccountId::from("a2"));
    assert_eq!(balance(b2.as_ref()).await, 300);
    assert_eq!(balance(a2.as_ref()).await, 0);
}


// ---------- Tor ----------

#[test]
fn reads_the_host_out_of_a_mint_address() {
    for (url, host) in [
        ("https://mint.minibits.cash/Bitcoin", "mint.minibits.cash"),
        ("https://mint.example.com:3338", "mint.example.com"),
        ("http://abcdefghijklmnop.onion/", "abcdefghijklmnop.onion"),
        ("  https://user@mint.example.com/x?y#z ", "mint.example.com"),
        ("http://[2001:db8::1]:3338/", "2001:db8::1"),
        ("mint.example.com", "mint.example.com"),
    ] {
        assert_eq!(mint_host(url), host, "{url}");
    }
}

/// With Tor on, the library's requests to a mint go out through Tor's port,
/// naming the mint by host; with Tor on but not running they don't go out.
#[tokio::test(flavor = "multi_thread")]
async fn the_mint_client_goes_through_tor_when_it_is_on() {
    use cdk::wallet::HttpTransport as Transport;
    use sessions_tor::route::{self, Route};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // A stand-in mint: records each request's first line, answers with JSON.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mint_port = l.local_addr().unwrap().port();
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let log = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let first = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                log.lock().unwrap().push(first);
                let body = r#"{"name":"stand-in","nuts":{}}"#;
                let _ = s
                    .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            });
        }
    });
    let (socks_port, seen) = sessions_tor::socks::tests::proxy(mint_port, true, None);
    let mint = "http://mint.example.com:3338";

    route::set(Route::Tor { port: socks_port });
    assert_eq!(sessions_tor::socks::via(&mint_host(mint)).unwrap(), sessions_tor::socks::Via::Tor(socks_port));
    let transport = tor_transport::TorTransport::new().unwrap();
    let client = cdk::wallet::BaseHttpClient::with_transport(MintUrl::from_str(mint).unwrap(), transport.clone(), None);
    let info = client.get_mint_info().await;
    assert_eq!(seen.lock().unwrap().first().map(|s| (s.0.clone(), s.1)), Some(("mint.example.com".to_string(), 3338)), "{info:?}");
    assert!(asked.lock().unwrap().first().is_some_and(|l| l.starts_with("GET /v1/info")), "{:?} {info:?}", asked.lock().unwrap());
    assert_eq!(info.expect("the stand-in's answer is read").name.as_deref(), Some("stand-in"));

    // A POST with a JSON body, as swaps and melts are sent.
    let answer: serde_json::Value = transport
        .http_post(format!("{mint}/v1/swap").parse().unwrap(), None, &serde_json::json!({ "inputs": [] }))
        .await
        .unwrap();
    assert_eq!(answer["name"], "stand-in");
    assert!(asked.lock().unwrap()[1].starts_with("POST /v1/swap"));

    // Tor wanted but not running: nothing goes out, least of all directly.
    route::set(Route::Blocked("not running".into()));
    assert!(sessions_tor::socks::via(&mint_host(mint)).is_err());
    assert!(client.get_mint_info().await.is_err());
    assert_eq!(asked.lock().unwrap().len(), 2, "nothing more reached the mint");

    route::set(Route::Direct);
    assert_eq!(sessions_tor::socks::via(&mint_host(mint)).unwrap(), sessions_tor::socks::Via::Direct);
}
