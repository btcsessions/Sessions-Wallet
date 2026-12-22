//! Inheritance vaults, proven end to end without a network: every way of
//! spending is built by the account, signed with real keys and checked
//! against Bitcoin's own consensus code (`bitcoinconsensus`).

use std::str::FromStr;

use bdk_wallet::bitcoin::bip32::Xpriv;
use bdk_wallet::bitcoin::hashes::Hash;
use bdk_wallet::bitcoin::{
    absolute, consensus, transaction, Amount, BlockHash, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid,
    Witness,
};
use bdk_wallet::chain::{BlockId, ConfirmationBlockTime, TxUpdate};
use bdk_wallet::KeychainKind;
use sessions_core::keystore::Seed;
use sessions_core::types::*;
use sessions_core::Rail;

use crate::multisig::{Cosigner, MultisigConfig, Policy};
use crate::{descriptors, inherit, OnchainAccount, OnchainConfig};

const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ZOO: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";
const LEGAL: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
const TIMER: u16 = 144;
const PAYEE: &str = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";

fn master(phrase: &str) -> Xpriv {
    Seed::from_phrase(phrase).unwrap().master_xpriv(Network::Bitcoin).unwrap()
}

fn key(x: &Xpriv) -> Cosigner {
    Cosigner::parse(&descriptors::multisig_cosigner_key(x, Network::Bitcoin, 0).unwrap(), Network::Bitcoin).unwrap()
}

/// The vault of doc 42: the owner's phone, the owner's hardware wallet, the heir.
fn config() -> MultisigConfig {
    MultisigConfig::decaying(TIMER, vec![key(&master(ABANDON)), key(&master(ZOO)), key(&master(LEGAL))])
}

/// The vault as one of its three holders sees it.
fn open(dir: &std::path::Path, name: &str, phrase: &str) -> OnchainAccount {
    OnchainAccount::open(OnchainConfig {
        id: name.into(),
        name: name.into(),
        network: Network::Bitcoin,
        db_path: dir.join(format!("{name}.db")),
        esplora_url: None,
        electrum_url: None,
        descriptors: config().descriptors().unwrap(),
        custody: Custody::Multisig { threshold: 2, total: 3, local_signers: 1 },
        signer: Some(master(phrase)),
        payjoin_receive: false,
        payjoin_dir: None,
        group: None,
        account_index: None,
    })
    .unwrap()
}

/// Make `height` the newest block the account knows.
async fn tip(a: &OnchainAccount, height: u32) {
    let mut inner = a.inner.lock().await;
    let block = BlockId { height, hash: BlockHash::from_byte_array([(height % 251) as u8; 32]) };
    let cp = inner.wallet.latest_checkpoint().insert(block);
    inner.wallet.apply_update(bdk_wallet::Update { chain: Some(cp), ..Default::default() }).unwrap();
}

/// A coin of `sats` at receive address `index`, confirmed in block `height`.
async fn coin(a: &OnchainAccount, index: u32, sats: u64, height: u32, salt: u8) -> OutPoint {
    let mut inner = a.inner.lock().await;
    let _ = inner.wallet.reveal_addresses_to(KeychainKind::External, index).count();
    let spk = inner.wallet.peek_address(KeychainKind::External, index).script_pubkey();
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
    let block = BlockId { height, hash: BlockHash::from_byte_array([salt; 32]) };
    let cp = inner.wallet.latest_checkpoint().insert(block);
    let mut tu = TxUpdate::default();
    tu.txs = vec![std::sync::Arc::new(tx)];
    tu.anchors = [(ConfirmationBlockTime { block_id: block, confirmation_time: 1_700_000_000 }, txid)].into();
    inner
        .wallet
        .apply_update(bdk_wallet::Update { chain: Some(cp), tx_update: tu, ..Default::default() })
        .unwrap();
    OutPoint { txid, vout: 0 }
}

/// Bitcoin's own check of every input (all rules, the wait included).
async fn consensus_check(a: &OnchainAccount, tx: &Transaction) -> Result<(), String> {
    let spent: Vec<TxOut> = {
        let inner = a.inner.lock().await;
        tx.input
            .iter()
            .map(|i| inner.wallet.tx_graph().get_txout(i.previous_output).unwrap().clone())
            .collect()
    };
    let bytes = consensus::serialize(tx);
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
            .map_err(|e| format!("input {i}: {e:?}"))?;
    }
    Ok(())
}

fn send(sats: u64) -> SendRequest {
    SendRequest {
        destination: PaymentRequest::BitcoinAddress { address: PAYEE.into(), amount_sat: None, label: None, payjoin: None },
        amount_sat: Some(sats),
        send_max: false,
        fee: FeePriority::Custom(3),
        note: None,
        style: Default::default(),
        coins: None,
    }
}

/// Finish a quote with `cosigner`'s signature and hand back the transaction.
async fn finish(a: &OnchainAccount, q: &SendQuote, cosigner: Option<&OnchainAccount>) -> Transaction {
    let signed = cosigner.map(|c| c.sign_own(&q.needs_signature.as_ref().unwrap().psbt_base64).unwrap());
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    let (psbt, _) = a.sign_and_finalize(psbt, signed).await.unwrap();
    psbt.extract_tx().unwrap()
}

#[test]
fn the_descriptor_is_the_agreed_one_and_reads_back() {
    let c = config();
    let pair = c.descriptors().unwrap();
    let k: Vec<String> = c.cosigners.iter().map(|c| c.key_expression()).collect();
    assert_eq!(
        pair.external,
        format!(
            "wsh(or_d(multi(2,{a}/0/*,{b}/0/*,{h}/0/*),and_v(v:pkh({h}/2/*),older(144))))",
            a = k[0],
            b = k[1],
            h = k[2]
        )
    );
    assert_eq!(pair.internal, pair.external.replace("/0/*", "/1/*").replace("/2/*", "/3/*"));
    descriptors::validate(&pair).unwrap();
    assert_eq!(c.threshold(), 2);
    assert_eq!(c.policy.timer_blocks(), Some(144));
    assert_eq!(inherit::timer_of(&pair.external), Some(144));
    assert_eq!(inherit::timer_of(&pair.internal), Some(144));

    // The one-line form (what the vault file and other wallets carry),
    // with its checksum, gives the same vault back.
    let line = c.descriptor_with_checksum().unwrap();
    assert!(line.contains("/<0;1>/*") && line.contains("/<2;3>/*"), "{line}");
    assert_eq!(descriptors::import(&line, Network::Bitcoin).unwrap(), pair);
    let back = MultisigConfig::from_descriptor(&line, Network::Bitcoin).unwrap();
    assert_eq!(back.policy, Policy::Decaying { blocks: 144 });
    assert_eq!(back.descriptors().unwrap().external, pair.external);
    // ... and so does the receive descriptor alone.
    let back = MultisigConfig::from_descriptor(&pair.external, Network::Bitcoin).unwrap();
    assert_eq!(back.descriptors().unwrap().internal, pair.internal);

    // An ordinary vault is still read as an ordinary vault, and has no timer.
    let plain = MultisigConfig::sorted_p2wsh(2, c.cosigners.clone());
    let plain_pair = plain.descriptors().unwrap();
    assert_eq!(inherit::timer_of(&plain_pair.external), None);
    let back = MultisigConfig::from_descriptor(&plain.descriptor_with_checksum().unwrap(), Network::Bitcoin).unwrap();
    assert_eq!(back.policy, Policy::Multi { threshold: 2, sorted: true });
    assert!(!descriptors::multipath(&plain_pair).contains("<2;3>"));
}

#[test]
fn a_vault_needs_three_keys_and_a_timer_of_at_least_an_hour() {
    let keys = config().cosigners;
    assert!(MultisigConfig::decaying(6, keys.clone()).validate(Network::Bitcoin).is_ok());
    assert!(MultisigConfig::decaying(65_535, keys.clone()).validate(Network::Bitcoin).is_ok());
    assert!(MultisigConfig::decaying(5, keys.clone()).validate(Network::Bitcoin).is_err());
    assert!(MultisigConfig::decaying(144, keys[..2].to_vec()).validate(Network::Bitcoin).is_err());
    // The same key twice is refused, as for any vault.
    assert!(MultisigConfig::decaying(144, vec![keys[0].clone(), keys[0].clone(), keys[2].clone()])
        .validate(Network::Bitcoin)
        .is_err());
}

#[tokio::test]
async fn the_owners_two_keys_spend_at_any_time() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, hardware) = (open(dir.path(), "phone", ABANDON), open(dir.path(), "hw", ZOO));
    coin(&phone, 0, 500_000, 100, 1).await;
    tip(&phone, 101).await;

    let q = phone.prepare_send(send(120_000)).await.unwrap();
    let need = q.needs_signature.as_ref().expect("the second signature is asked for");
    assert_eq!(need.signatures_needed, 1);
    let tx = finish(&phone, &q, Some(&hardware)).await;
    consensus_check(&phone, &tx).await.unwrap();
    // An everyday spend carries no wait.
    assert!(tx.input.iter().all(|i| i.sequence != Sequence::from_height(TIMER)));
    // The change is the vault's own, at a change address (its timer starts again).
    let inner = phone.inner.lock().await;
    let change: Vec<_> = tx.output.iter().filter(|o| inner.wallet.is_mine(o.script_pubkey.clone())).collect();
    assert_eq!(change.len(), 1);
    assert_eq!(
        inner.wallet.derivation_of_spk(change[0].script_pubkey.clone()).unwrap().0,
        KeychainKind::Internal
    );
}

#[tokio::test]
async fn one_key_alone_is_never_enough_for_an_everyday_spend() {
    let dir = tempfile::tempdir().unwrap();
    let phone = open(dir.path(), "phone", ABANDON);
    coin(&phone, 0, 500_000, 100, 1).await;
    tip(&phone, 100_000).await;
    let q = phone.prepare_send(send(120_000)).await.unwrap();
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    assert!(phone.sign_and_finalize(psbt, None).await.is_err());
}

/// The case that would go wrong without care: an old coin, co-signed by
/// the heir. The heir's phone signs with both of its keys, and the smaller
/// heir-alone way would be picked for a transaction that doesn't carry the
/// wait. Bitcoin's own check must pass.
#[tokio::test]
async fn owner_and_heir_together_spend_an_old_coin_the_everyday_way() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, heir) = (open(dir.path(), "phone", ABANDON), open(dir.path(), "heir", LEGAL));
    for a in [&phone, &heir] {
        coin(a, 0, 500_000, 100, 1).await;
        tip(a, 100 + u32::from(TIMER) + 500).await;
    }
    // Asked by the owner, co-signed by the heir.
    let q = phone.prepare_send(send(120_000)).await.unwrap();
    let tx = finish(&phone, &q, Some(&heir)).await;
    consensus_check(&phone, &tx).await.unwrap();
    // Asked by the heir, co-signed by the owner.
    let q = heir.prepare_send(send(120_000)).await.unwrap();
    let tx = finish(&heir, &q, Some(&phone)).await;
    consensus_check(&heir, &tx).await.unwrap();
    // Two signatures each: the two-of-three way, not the heir's own.
    assert!(tx.input.iter().all(|i| i.witness.len() == 4), "{:?}", tx.input[0].witness.len());
}

#[tokio::test]
async fn the_heir_alone_claims_only_what_has_unlocked_and_never_early() {
    let dir = tempfile::tempdir().unwrap();
    let heir = open(dir.path(), "heir", LEGAL);
    let old = coin(&heir, 0, 500_000, 100, 1).await;
    let young = coin(&heir, 1, 300_000, 200, 2).await;
    let unlock = 100 + u32::from(TIMER);

    // One block too early: nothing is offered, nothing is built.
    tip(&heir, unlock - 2).await;
    let st = heir.timer_status().await.unwrap();
    assert_eq!((st.earliest_unlock, st.blocks_left, st.unlocked_sat, st.total_sat), (Some(unlock), Some(1), 0, 800_000));
    let e = heir.prepare_claim(PAYEE, FeePriority::Custom(3)).await.unwrap_err();
    assert!(e.to_string().contains("unlocked yet"), "{e}");

    // The block before the unlock block: the claim can be mined next.
    tip(&heir, unlock - 1).await;
    let st = heir.timer_status().await.unwrap();
    assert_eq!((st.blocks_left, st.unlocked_sat), (Some(0), 500_000));
    let q = heir.prepare_claim(PAYEE, FeePriority::Custom(3)).await.unwrap();
    assert!(q.needs_signature.is_none(), "the heir's key is enough");
    assert_eq!(q.amount_sat + q.fee_sat, 500_000);
    let tx = finish(&heir, &q, None).await;
    // Only the unlocked coin; the young one stays put.
    assert_eq!(tx.input.len(), 1);
    assert_eq!(tx.input[0].previous_output, old);
    assert_ne!(tx.input[0].previous_output, young);
    assert_eq!(tx.output.len(), 1);
    assert_eq!(tx.output[0].script_pubkey, bdk_wallet::bitcoin::Address::from_str(PAYEE).unwrap().assume_checked().script_pubkey());
    // It carries the wait, and passes Bitcoin's own check.
    assert_eq!(tx.version, transaction::Version::TWO);
    assert_eq!(tx.input[0].sequence, Sequence::from_height(TIMER));
    consensus_check(&heir, &tx).await.unwrap();
    assert!(q.fee_sat as f64 / tx.vsize() as f64 >= 2.9, "{} sats for {} vB", q.fee_sat, tx.vsize());

    // The wait is enforced by the script itself: the same signed
    // transaction claiming a shorter wait is refused.
    let mut cheat = tx.clone();
    cheat.input[0].sequence = Sequence::from_height(TIMER - 1);
    assert!(consensus_check(&heir, &cheat).await.is_err());
    let mut cheat = tx.clone();
    cheat.input[0].sequence = Sequence::MAX;
    assert!(consensus_check(&heir, &cheat).await.is_err());

    // Later, both have unlocked: one claim takes both.
    tip(&heir, 200 + u32::from(TIMER)).await;
    let q = heir.prepare_claim(PAYEE, FeePriority::Custom(3)).await.unwrap();
    let tx = finish(&heir, &q, None).await;
    assert_eq!(tx.input.len(), 2);
    consensus_check(&heir, &tx).await.unwrap();
}

#[tokio::test]
async fn the_owners_keys_cant_claim_alone_and_an_unconfirmed_coin_has_no_timer() {
    let dir = tempfile::tempdir().unwrap();
    let phone = open(dir.path(), "phone", ABANDON);
    coin(&phone, 0, 500_000, 100, 1).await;
    tip(&phone, 100_000).await;
    let e = phone.prepare_claim(PAYEE, FeePriority::Custom(3)).await.unwrap_err();
    assert!(e.to_string().contains("heir's key"), "{e}");

    // A vault with nothing confirmed has nothing counting down.
    let empty = open(dir.path(), "empty", LEGAL);
    let st = empty.timer_status().await.unwrap();
    assert_eq!((st.earliest_unlock, st.blocks_left, st.unlocked_sat), (None, None, 0));
    assert!(empty.prepare_claim(PAYEE, FeePriority::Custom(3)).await.is_err());
}

#[tokio::test]
async fn a_reset_moves_coins_to_a_fresh_address_of_the_same_vault() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, hardware) = (open(dir.path(), "phone", ABANDON), open(dir.path(), "hw", ZOO));
    let near = coin(&phone, 0, 500_000, 100, 1).await;
    let far = coin(&phone, 1, 300_000, 200, 2).await;
    tip(&phone, 100 + u32::from(TIMER) - 11).await; // 10 blocks left on the first

    // Nothing within 5 blocks of unlocking.
    assert!(phone.prepare_reset(Some(5), FeePriority::Custom(3)).await.is_err());
    // Within 20: only the first coin.
    let q = phone.prepare_reset(Some(20), FeePriority::Custom(3)).await.unwrap();
    assert_eq!(q.needs_signature.as_ref().unwrap().signatures_needed, 1);
    let tx = finish(&phone, &q, Some(&hardware)).await;
    consensus_check(&phone, &tx).await.unwrap();
    assert_eq!(tx.input.len(), 1);
    assert_eq!(tx.input[0].previous_output, near);
    assert_eq!(tx.output.len(), 1);
    assert_eq!(q.amount_sat + q.fee_sat, 500_000);
    {
        let inner = phone.inner.lock().await;
        let (chain, index) = inner.wallet.derivation_of_spk(tx.output[0].script_pubkey.clone()).expect("the vault's own");
        // A receive address never used before.
        assert_eq!(chain, KeychainKind::External);
        assert!(index >= 2, "{index}");
    }
    // Everything: both coins, one output.
    let q = phone.prepare_reset(None, FeePriority::Custom(3)).await.unwrap();
    let tx = finish(&phone, &q, Some(&hardware)).await;
    consensus_check(&phone, &tx).await.unwrap();
    let mut spent: Vec<_> = tx.input.iter().map(|i| i.previous_output).collect();
    spent.sort();
    let mut want = vec![near, far];
    want.sort();
    assert_eq!(spent, want);

    // Once it confirms, the timer runs from the new block.
    let phone2 = open(dir.path(), "phone2", ABANDON);
    coin(&phone2, 5, 499_000, 1_000, 9).await;
    tip(&phone2, 1_001).await;
    assert_eq!(phone2.timer_status().await.unwrap().earliest_unlock, Some(1_000 + u32::from(TIMER)));
}

/// What a QR signer (Sessions Signer) needs to check and sign a vault
/// transaction by itself: on every input the coin, the script and where the
/// keys sit; on every output of the vault's own, where the keys sit, so the
/// signer can show it as "back to you" and not as a payment.
#[tokio::test]
async fn a_vault_transaction_carries_what_an_air_gapped_signer_needs() {
    let dir = tempfile::tempdir().unwrap();
    let phone = open(dir.path(), "phone", ABANDON);
    coin(&phone, 0, 500_000, 100, 1).await;
    tip(&phone, 150).await;
    let read = |q: &SendQuote| OnchainAccount::psbt_from_b64(&q.needs_signature.as_ref().unwrap().psbt_base64).unwrap();
    let inputs_are_complete = |psbt: &bdk_wallet::bitcoin::Psbt| {
        for input in &psbt.inputs {
            assert!(input.witness_utxo.is_some() || input.non_witness_utxo.is_some());
            assert!(input.witness_script.is_some());
            // All three people's keys, and the heir's second position.
            assert_eq!(input.bip32_derivation.len(), 4, "{:?}", input.bip32_derivation);
        }
    };
    // A reset: one output, the vault's own.
    let reset = read(&phone.prepare_reset(None, FeePriority::Custom(3)).await.unwrap());
    inputs_are_complete(&reset);
    assert_eq!(reset.outputs.len(), 1);
    assert_eq!(reset.outputs[0].bip32_derivation.len(), 4);
    // A payment with change: the change carries them, the payment doesn't.
    let pay = read(&phone.prepare_send(send(100_000)).await.unwrap());
    inputs_are_complete(&pay);
    assert_eq!(pay.outputs.len(), 2);
    let ours: Vec<_> = pay.outputs.iter().filter(|o| !o.bip32_derivation.is_empty()).collect();
    assert_eq!(ours.len(), 1, "exactly the change is marked as the vault's own");
    assert_eq!(ours[0].bip32_derivation.len(), 4);
}

#[tokio::test]
async fn ordinary_vaults_and_accounts_have_no_timer_and_no_claim() {
    let dir = tempfile::tempdir().unwrap();
    let plain = MultisigConfig::sorted_p2wsh(2, config().cosigners);
    let a = OnchainAccount::open(OnchainConfig {
        id: "plain".into(),
        name: "plain".into(),
        network: Network::Bitcoin,
        db_path: dir.path().join("plain.db"),
        esplora_url: None,
        electrum_url: None,
        descriptors: plain.descriptors().unwrap(),
        custody: Custody::Multisig { threshold: 2, total: 3, local_signers: 1 },
        signer: Some(master(ABANDON)),
        payjoin_receive: false,
        payjoin_dir: None,
        group: None,
        account_index: None,
    })
    .unwrap();
    assert_eq!(a.timer_blocks(), None);
    assert!(a.timer_status().await.is_none());
    assert!(a.prepare_claim(PAYEE, FeePriority::Custom(3)).await.is_err());
    assert!(a.prepare_reset(None, FeePriority::Custom(3)).await.is_err());
    assert!(inherit::paths(&a.inner.lock().await.wallet, inherit::Way::Everyday).is_empty());
}

#[tokio::test]
async fn a_vaults_unconfirmed_payment_can_be_sped_up_and_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, hardware) = (open(dir.path(), "phone", ABANDON), open(dir.path(), "hw", ZOO));
    coin(&phone, 0, 500_000, 100, 1).await;
    tip(&phone, 101).await;
    let q = phone.prepare_send(send(120_000)).await.unwrap();
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    let quoted = psbt.unsigned_tx.compute_txid();
    let tx = finish(&phone, &q, Some(&hardware)).await;
    phone.record_broadcast(quoted, &tx).await.unwrap();
    let txid = tx.compute_txid().to_string();

    for action in [BumpAction::SpeedUp, BumpAction::Cancel] {
        let q = phone.prepare_bump(&txid, action, FeePriority::Custom(12)).await.unwrap();
        assert_eq!(q.needs_signature.as_ref().unwrap().signatures_needed, 1);
        let tx = finish(&phone, &q, Some(&hardware)).await;
        consensus_check(&phone, &tx).await.unwrap();
    }
}

/// What the group's payment screen relies on: who has signed, where the
/// money goes, and taking in another phone's signature after checking it.
#[tokio::test]
async fn a_vault_payment_is_read_and_combined_like_any_vaults() {
    use crate::multisig;
    let dir = tempfile::tempdir().unwrap();
    let (phone, heir) = (open(dir.path(), "phone", ABANDON), open(dir.path(), "heir", LEGAL));
    for a in [&phone, &heir] {
        coin(a, 0, 500_000, 100, 1).await;
        tip(a, 101).await;
    }
    let c = config();
    let q = phone.prepare_send(send(120_000)).await.unwrap();
    let asked = OnchainAccount::psbt_from_b64(&q.needs_signature.as_ref().unwrap().psbt_base64).unwrap();
    // The phone has signed; the hardware wallet and the heir have not.
    assert_eq!(multisig::signers(&c, &asked).unwrap(), vec![true, false, false]);
    // One destination: the change is recognised as the vault's own.
    assert_eq!(multisig::destinations(&c, &asked, Network::Bitcoin).unwrap(), vec![(PAYEE.to_string(), 120_000)]);

    // The heir's phone signs (with both its keys); only its everyday
    // signature is taken in.
    let theirs = OnchainAccount::psbt_from_b64(&heir.sign_own(&asked.to_string()).unwrap()).unwrap();
    assert_eq!(theirs.inputs[0].partial_sigs.len(), 3);
    let mut ours = asked.clone();
    assert_eq!(multisig::combine_verified(&c, &mut ours, &theirs).unwrap(), 1);
    assert_eq!(ours.inputs[0].partial_sigs.len(), 2);
    assert_eq!(multisig::signers(&c, &ours).unwrap(), vec![true, false, true]);
    // ... and the result is a transaction Bitcoin accepts.
    let (psbt, _) = OnchainAccount::decode_handle(&q.handle).unwrap();
    let (psbt, _) = phone.sign_and_finalize(psbt, Some(ours.to_string())).await.unwrap();
    consensus_check(&phone, &psbt.extract_tx().unwrap()).await.unwrap();
}
