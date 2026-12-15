//! Silent payments (BIP352), the receiving side: the keys and the reusable
//! `sp1…` address of a hot on-chain account, finding which outputs of a
//! transaction are ours, and the key that spends each.
//!
//! A silent payment lands on an ordinary Taproot address that the *sender*
//! worked out from our reusable address and their own inputs. Nobody can
//! predict it, so the wallet's engine (BDK) can't watch for it. A scanning
//! server (Frigate) that holds our scan key tells us which transactions pay
//! us and gives each one's "tweak" (public data made from its inputs). From
//! that and our scan key we work out the outputs here, and the number to add
//! to our spend key to sign for each.
//!
//! Everything in this file is plain arithmetic with no network and no
//! storage, tested against the BIP's own test vectors
//! (`tests/fixtures/bip352-vectors.json`).

use bdk_wallet::bitcoin;
use bitcoin::bip32::{DerivationPath, Xpriv};
use bitcoin::hashes::{sha256t_hash_newtype, Hash, HashEngine};
use bitcoin::secp256k1::{self, PublicKey, Scalar, Secp256k1, SecretKey, XOnlyPublicKey};
use bitcoin::Network;
use sessions_core::{Error, Result};

sha256t_hash_newtype! {
    struct SharedSecretTag = hash_str("BIP0352/SharedSecret");
    /// `hash_BIP0352/SharedSecret`
    #[hash_newtype(forward)]
    struct SharedSecretHash(_);

    struct LabelTag = hash_str("BIP0352/Label");
    /// `hash_BIP0352/Label`
    #[hash_newtype(forward)]
    struct LabelHash(_);

    struct InputsTag = hash_str("BIP0352/Inputs");
    /// `hash_BIP0352/Inputs`
    #[hash_newtype(forward)]
    struct InputsHash(_);
}

/// The most outputs of one transaction looked for (the BIP's `K_max`).
const K_MAX: u32 = 2323;
/// The label for change (the only one this wallet scans for: Sparrow, on the
/// same phrase, sends its change there).
pub const CHANGE_LABEL: u32 = 0;

fn bad(what: &str) -> Error {
    Error::Invalid(format!("Silent payments: {what}"))
}

/// The two keys of an account's silent payments.
#[derive(Clone)]
pub struct Keys {
    /// Finds payments. This is what the scanning server is given.
    pub scan: SecretKey,
    /// Spends them. Never leaves the wallet.
    pub spend: SecretKey,
    pub network: Network,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "silent::Keys({})", self.address())
    }
}

impl Keys {
    /// From the wallet's master key, on BIP352's paths:
    /// `m/352'/coin'/account'/1'/0` (scan) and `…/0'/0` (spend). The same
    /// phrase gives the same keys in any wallet that follows the BIP.
    pub fn derive(master: &Xpriv, network: Network, account: u32) -> Result<Self> {
        let secp = Secp256k1::new();
        let coin = if network == Network::Bitcoin { 0 } else { 1 };
        let key = |branch: u32| -> Result<SecretKey> {
            let path: DerivationPath = format!("m/352'/{coin}'/{account}'/{branch}'/0").parse().map_err(|_| bad("the key path isn't valid"))?;
            Ok(master.derive_priv(&secp, &path).map_err(|_| bad("the keys couldn't be made"))?.private_key)
        };
        Ok(Keys { scan: key(1)?, spend: key(0)?, network })
    }

    pub fn scan_public(&self) -> PublicKey {
        self.scan.public_key(&Secp256k1::new())
    }

    pub fn spend_public(&self) -> PublicKey {
        self.spend.public_key(&Secp256k1::new())
    }

    /// The reusable address: `sp1q…` (or `tsp1q…` off mainnet).
    pub fn address(&self) -> String {
        encode_address(&self.scan_public(), &self.spend_public(), self.network)
    }

    /// What a label adds to the spend key: `hash(scan key ‖ m)`.
    fn label_tweak(&self, m: u32) -> Result<Scalar> {
        let mut engine = LabelHash::engine();
        engine.input(&self.scan.secret_bytes());
        engine.input(&m.to_be_bytes());
        Scalar::from_be_bytes(LabelHash::from_engine(engine).to_byte_array()).map_err(|_| bad("a label came out unusable"))
    }
}

fn encode_address(scan: &PublicKey, spend: &PublicKey, network: Network) -> String {
    use bech32::primitives::iter::{ByteIterExt, Fe32IterExt};
    let hrp = bech32::Hrp::parse_unchecked(if network == Network::Bitcoin { "sp" } else { "tsp" });
    let mut data = Vec::with_capacity(66);
    data.extend_from_slice(&scan.serialize());
    data.extend_from_slice(&spend.serialize());
    // Version 0 ("q"), then the two keys; bech32m, longer than a normal address.
    data.into_iter().bytes_to_fes().with_checksum::<bech32::Bech32m>(&hrp).with_witness_version(bech32::Fe32::Q).chars().collect()
}

// ── paying someone else's reusable address ──────────────────────────────────

/// Someone's reusable address, read: their two public keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub scan: PublicKey,
    /// Their spend key (with their label already in it, if the address has one).
    pub spend: PublicKey,
}

/// Read an `sp1…` address for `network` (`tsp1…` off mainnet).
pub fn decode_address(address: &str, network: Network) -> Result<Recipient> {
    use bech32::primitives::decode::CheckedHrpstring;
    let mut parsed = CheckedHrpstring::new::<bech32::Bech32m>(address.trim()).map_err(|_| bad("that isn't a valid reusable address"))?;
    let hrp = parsed.hrp().to_lowercase();
    let expected = if network == Network::Bitcoin { "sp" } else { "tsp" };
    if hrp != expected {
        return Err(if hrp == "sp" || hrp == "tsp" { Error::Network("that address is for a different network".into()) } else { bad("that isn't a reusable address") });
    }
    // Version 0 ("q") is the only one there is. A later one may mean
    // something this wallet doesn't know how to pay.
    match parsed.remove_witness_version() {
        Some(v) if v == bech32::Fe32::Q => {}
        _ => return Err(bad("that address is a newer kind this wallet can't pay yet")),
    }
    let data: Vec<u8> = parsed.byte_iter().collect();
    if data.len() != 66 {
        return Err(bad("that isn't a valid reusable address"));
    }
    let key = |b: &[u8]| PublicKey::from_slice(b).map_err(|_| bad("that isn't a valid reusable address"));
    Ok(Recipient { scan: key(&data[..33])?, spend: key(&data[33..])? })
}

/// One input of the paying transaction that counts towards the shared
/// secret, with the key that signs for it.
pub struct InputKey {
    pub key: SecretKey,
    /// A Taproot input: its key counts as the one with an even Y.
    pub taproot: bool,
}

/// The Taproot keys that pay `recipients`, in the order given, from a
/// transaction whose counted inputs have the keys `inputs` and whose
/// inputs (all of them) are `outpoints`.
///
/// The result depends on exactly which coins are spent: change the inputs
/// and every output here has to be worked out again.
pub fn pay_keys(inputs: &[InputKey], outpoints: &[bitcoin::OutPoint], recipients: &[Recipient]) -> Result<Vec<XOnlyPublicKey>> {
    let secp = Secp256k1::new();
    if inputs.is_empty() || outpoints.is_empty() {
        return Err(bad("there are no coins to pay from"));
    }
    // a = the sum of the input keys. Summed on top of a throwaway number
    // that is taken off at the end, so a running total that happens to pass
    // through zero doesn't stop a sum that doesn't end there.
    let blind = SecretKey::from_slice(&bitcoin::hashes::sha256::Hash::hash(&inputs.iter().flat_map(|i| i.key.secret_bytes()).chain(*b"sessions/sum").collect::<Vec<u8>>()).to_byte_array())
        .map_err(|_| bad("the keys couldn't be added up"))?;
    let mut sum = blind;
    for i in inputs {
        let key = if i.taproot && i.key.x_only_public_key(&secp).1 == secp256k1::Parity::Odd { i.key.negate() } else { i.key };
        sum = sum.add_tweak(&Scalar::from(key)).map_err(|_| bad("the keys couldn't be added up"))?;
    }
    let a = sum.add_tweak(&Scalar::from(blind.negate())).map_err(|_| bad("these coins can't pay a reusable address together"))?;
    // input_hash = hash(smallest outpoint ‖ A)
    let smallest = outpoints.iter().map(bitcoin::consensus::serialize).min().expect("not empty");
    let mut engine = InputsHash::engine();
    engine.input(&smallest);
    engine.input(&a.public_key(&secp).serialize());
    let input_hash = Scalar::from_be_bytes(InputsHash::from_engine(engine).to_byte_array()).map_err(|_| bad("the coins' hash came out unusable"))?;
    let partial = a.mul_tweak(&input_hash).map_err(|_| bad("the coins' hash came out unusable"))?;

    // Recipients who share a scan key take numbers 0, 1, 2… between them.
    let mut counts: Vec<(PublicKey, u32)> = Vec::new();
    let mut out = Vec::with_capacity(recipients.len());
    for r in recipients {
        let k = match counts.iter_mut().find(|(scan, _)| *scan == r.scan) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                counts.push((r.scan, 0));
                0
            }
        };
        if k >= K_MAX {
            return Err(bad("too many payments to one recipient in one transaction"));
        }
        let shared = r.scan.mul_tweak(&secp, &Scalar::from(partial)).map_err(|_| bad("the shared secret came out unusable"))?;
        let mut engine = SharedSecretHash::engine();
        engine.input(&shared.serialize());
        engine.input(&k.to_be_bytes());
        let t_k = Scalar::from_be_bytes(SharedSecretHash::from_engine(engine).to_byte_array()).map_err(|_| bad("an output's number came out unusable"))?;
        let p = r.spend.add_exp_tweak(&secp, &t_k).map_err(|_| bad("an output's key came out unusable"))?;
        out.push(p.x_only_public_key().0);
    }
    Ok(out)
}

/// The script (a Taproot address) for one of [`pay_keys`]' keys.
pub fn pay_script_for(key: XOnlyPublicKey) -> bitcoin::ScriptBuf {
    bitcoin::ScriptBuf::new_p2tr_tweaked(bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(key))
}

/// One output of a transaction that is ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Which output of the transaction.
    pub vout: u32,
    /// What to add to the spend key to get this output's key.
    pub tweak: [u8; 32],
    /// The output was paid to our change label.
    pub change: bool,
}

/// Which of a transaction's outputs are ours.
///
/// `tweak`: the transaction's public tweak data as the scanning server gives
/// it (`input_hash · A`, 33 bytes). `outputs`: every output's
/// `(index, script)`; only Taproot ones can match. `labels`: the labels to
/// look for besides plain payments (this wallet: just [`CHANGE_LABEL`]).
pub fn scan(keys: &Keys, tweak: &PublicKey, outputs: &[(u32, &bitcoin::Script)], labels: &[u32]) -> Result<Vec<Found>> {
    let secp = Secp256k1::new();
    let scan_scalar = Scalar::from(keys.scan);
    let shared = tweak.mul_tweak(&secp, &scan_scalar).map_err(|_| bad("the server's data for a transaction isn't usable"))?;
    let spend_public = keys.spend_public();
    let label_points: Vec<(u32, Scalar, PublicKey)> = labels
        .iter()
        .map(|m| {
            let t = keys.label_tweak(*m)?;
            let point = SecretKey::from_slice(&t.to_be_bytes()).map_err(|_| bad("a label came out unusable"))?.public_key(&secp);
            Ok((*m, t, point))
        })
        .collect::<Result<_>>()?;
    // The Taproot outputs, as points (both of the two a 32-byte key can mean).
    let mut candidates: Vec<(u32, XOnlyPublicKey)> = outputs
        .iter()
        .filter(|(_, script)| script.is_p2tr())
        .filter_map(|(vout, script)| XOnlyPublicKey::from_slice(&script.as_bytes()[2..34]).ok().map(|x| (*vout, x)))
        .collect();
    let mut found = Vec::new();
    let mut k: u32 = 0;
    while k < K_MAX && !candidates.is_empty() {
        let mut engine = SharedSecretHash::engine();
        engine.input(&shared.serialize());
        engine.input(&k.to_be_bytes());
        let t_k = Scalar::from_be_bytes(SharedSecretHash::from_engine(engine).to_byte_array()).map_err(|_| bad("a payment's key came out unusable"))?;
        let p_k = spend_public.add_exp_tweak(&secp, &t_k).map_err(|_| bad("a payment's key came out unusable"))?;
        let mut hit: Option<(usize, [u8; 32], bool)> = None;
        'outputs: for (at, (_, x)) in candidates.iter().enumerate() {
            if *x == p_k.x_only_public_key().0 {
                hit = Some((at, t_k.to_be_bytes(), false));
                break;
            }
            // A labelled payment: the output is P_k plus the label's point.
            for parity in [secp256k1::Parity::Even, secp256k1::Parity::Odd] {
                let output = PublicKey::from_x_only_public_key(*x, parity);
                let Ok(difference) = output.combine(&p_k.negate(&secp)) else { continue };
                if let Some((m, label, _)) = label_points.iter().find(|(_, _, point)| *point == difference) {
                    let total = SecretKey::from_slice(&t_k.to_be_bytes()).and_then(|s| s.add_tweak(label)).map_err(|_| bad("a payment's key came out unusable"))?;
                    hit = Some((at, total.secret_bytes(), *m == CHANGE_LABEL));
                    break 'outputs;
                }
            }
        }
        match hit {
            Some((at, tweak, change)) => {
                let (vout, _) = candidates.remove(at);
                found.push(Found { vout, tweak, change });
                k += 1;
            }
            None => break,
        }
    }
    found.sort_by_key(|f| f.vout);
    Ok(found)
}

/// What a sender would pay to (tests only): the `k`th output for a
/// transaction whose public tweak data is `tweak`.
#[cfg(test)]
pub(crate) fn pay_script(keys: &Keys, tweak: &PublicKey, k: u32) -> bitcoin::ScriptBuf {
    let secp = Secp256k1::new();
    let shared = tweak.mul_tweak(&secp, &Scalar::from(keys.scan)).unwrap();
    let mut engine = SharedSecretHash::engine();
    engine.input(&shared.serialize());
    engine.input(&k.to_be_bytes());
    let t_k = Scalar::from_be_bytes(SharedSecretHash::from_engine(engine).to_byte_array()).unwrap();
    let p_k = keys.spend_public().add_exp_tweak(&secp, &t_k).unwrap();
    bitcoin::ScriptBuf::new_p2tr_tweaked(bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(p_k.x_only_public_key().0))
}

/// A transaction's public tweak data, as a scanning server works it out
/// from the chain (tests only): `input_hash · A`, where A is the sum of the
/// inputs' public keys (Taproot ones as their even-Y key).
#[cfg(test)]
pub(crate) fn server_tweak(input_keys: &[PublicKey], outpoints: &[bitcoin::OutPoint]) -> PublicKey {
    let secp = Secp256k1::new();
    let a = PublicKey::combine_keys(&input_keys.iter().collect::<Vec<_>>()).unwrap();
    let smallest = outpoints.iter().map(bitcoin::consensus::serialize).min().unwrap();
    let mut engine = InputsHash::engine();
    engine.input(&smallest);
    engine.input(&a.serialize());
    let input_hash = Scalar::from_be_bytes(InputsHash::from_engine(engine).to_byte_array()).unwrap();
    a.mul_tweak(&secp, &input_hash).unwrap()
}

/// The same, to the change label (as Sparrow, on the same phrase, pays its change).
#[cfg(test)]
pub(crate) fn pay_change_script(keys: &Keys, tweak: &PublicKey, k: u32) -> bitcoin::ScriptBuf {
    let secp = Secp256k1::new();
    let plain = XOnlyPublicKey::from_slice(&pay_script(keys, tweak, k).as_bytes()[2..34]).unwrap();
    let label = keys.label_tweak(CHANGE_LABEL).unwrap();
    // Either of the two points the plain key can mean pays us; take the even one.
    let p = PublicKey::from_x_only_public_key(plain, secp256k1::Parity::Even).add_exp_tweak(&secp, &label).unwrap();
    bitcoin::ScriptBuf::new_p2tr_tweaked(bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(p.x_only_public_key().0))
}

/// The private key for one of our outputs: the spend key plus its tweak.
/// Checked against the output's own key (`x_only`) before it's handed back,
/// so a wrong tweak can never produce a signature for someone else's coin.
pub fn output_key(keys: &Keys, tweak: &[u8; 32], x_only: &XOnlyPublicKey) -> Result<secp256k1::Keypair> {
    let secp = Secp256k1::new();
    let scalar = Scalar::from_be_bytes(*tweak).map_err(|_| bad("a coin's tweak isn't usable"))?;
    let key = keys.spend.add_tweak(&scalar).map_err(|_| bad("a coin's key couldn't be made"))?;
    let pair = secp256k1::Keypair::from_secret_key(&secp, &key);
    if pair.x_only_public_key().0 != *x_only {
        return Err(bad("a coin's key doesn't match its address. It was left alone"));
    }
    Ok(pair)
}

// ── spending ────────────────────────────────────────────────────────────────

/// Weight of what a Taproot key spend adds to an input: one 64-byte
/// signature in the witness (count byte + length byte + signature).
pub const SPEND_WEIGHT: bitcoin::Weight = bitcoin::Weight::from_wu(66);

/// The sequence number these inputs get: replaceable (BIP125), like every
/// other input this wallet makes.
pub const SEQUENCE: bitcoin::Sequence = bitcoin::Sequence::ENABLE_RBF_NO_LOCKTIME;

/// Sign and complete every input of `psbt` that spends one of `coins`.
/// Other inputs are left exactly as they are. Returns how many were signed.
///
/// Each signature commits to every input's amount and address (BIP341), so
/// every input needs its previous output in the PSBT.
pub fn sign_inputs(keys: &Keys, coins: &[Coin], psbt: &mut bitcoin::Psbt) -> Result<usize> {
    use bitcoin::sighash::{Prevouts, SighashCache, TapSighashType};
    let ours: Vec<(usize, &Coin)> = psbt
        .unsigned_tx
        .input
        .iter()
        .enumerate()
        .filter_map(|(i, input)| coins.iter().find(|c| c.outpoint == input.previous_output).map(|c| (i, c)))
        .filter(|(i, _)| psbt.inputs.get(*i).is_some_and(|p| p.final_script_witness.is_none()))
        .collect();
    if ours.is_empty() {
        return Ok(0);
    }
    let mut spent = Vec::with_capacity(psbt.inputs.len());
    for (i, input) in psbt.unsigned_tx.input.iter().enumerate() {
        let p = psbt.inputs.get(i).ok_or_else(|| bad("the transaction is missing an input's details"))?;
        let out = match (&p.witness_utxo, &p.non_witness_utxo) {
            (Some(o), _) => o.clone(),
            (None, Some(tx)) if tx.compute_txid() == input.previous_output.txid => tx
                .output
                .get(input.previous_output.vout as usize)
                .cloned()
                .ok_or_else(|| bad("the transaction is missing an input's details"))?,
            _ => return Err(bad("the transaction is missing an input's details")),
        };
        spent.push(out);
    }
    let secp = Secp256k1::new();
    let mut cache = SighashCache::new(&psbt.unsigned_tx);
    let mut done = Vec::with_capacity(ours.len());
    for (i, coin) in &ours {
        // What we're about to sign for must be the coin we know.
        if spent[*i] != coin.txout() {
            return Err(bad("a coin in the transaction doesn't match what was received"));
        }
        let pair = output_key(keys, &coin.tweak_bytes()?, &coin.x_only()?)?;
        let hash = cache
            .taproot_key_spend_signature_hash(*i, &Prevouts::All(&spent), TapSighashType::Default)
            .map_err(|e| bad(&format!("couldn't work out what to sign: {e}")))?;
        let msg = secp256k1::Message::from_digest(hash.to_byte_array());
        let signature = secp.sign_schnorr_no_aux_rand(&msg, &pair);
        secp.verify_schnorr(&signature, &msg, &coin.x_only()?)
            .map_err(|_| bad("a signature didn't check out"))?;
        done.push((*i, bitcoin::taproot::Signature { signature, sighash_type: TapSighashType::Default }));
    }
    for (i, sig) in done {
        let input = &mut psbt.inputs[i];
        input.final_script_witness = Some(bitcoin::Witness::p2tr_key_spend(&sig));
        // Finished: nothing else about this input needs to travel.
        input.partial_sigs.clear();
        input.tap_key_sig = None;
        input.bip32_derivation.clear();
        input.tap_key_origins.clear();
        input.tap_internal_key = None;
    }
    Ok(ours.len())
}

// ── what's kept ─────────────────────────────────────────────────────────────

/// A coin received by silent payment. BDK can't know it (its key isn't one
/// of the account's descriptors'), so it's kept here, beside BDK's database.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Coin {
    pub outpoint: bitcoin::OutPoint,
    pub value_sat: u64,
    pub script: bitcoin::ScriptBuf,
    /// Hex of the 32 bytes to add to the spend key.
    pub tweak: String,
    /// Block height; 0 while unconfirmed.
    pub height: u32,
    /// Unix seconds: the block's time when known, else when it was first seen here.
    pub time: u64,
    /// Paid to our change label.
    #[serde(default)]
    pub change: bool,
    /// The transaction that spends it, once one is known.
    #[serde(default)]
    pub spent_by: Option<bitcoin::Txid>,
    /// That transaction's block height; 0 while unconfirmed.
    #[serde(default)]
    pub spent_height: u32,
    /// Unix seconds when this wallet sent that transaction itself (0: the
    /// server told us of it). For a while after, the server not knowing the
    /// spend yet doesn't make the coin spendable again.
    #[serde(default)]
    pub spent_at: u64,
    /// Unix seconds when the scanning server told us of it, for as long as
    /// its address's ordinary history hasn't shown it yet (0: it has). The
    /// server's two halves can be seconds apart, so a coin that is waiting
    /// is kept as announced, not taken for one that was dropped.
    #[serde(default)]
    pub awaiting: u64,
}

impl Coin {
    pub fn tweak_bytes(&self) -> Result<[u8; 32]> {
        let bytes: Vec<u8> = (0..self.tweak.len()).step_by(2).filter_map(|i| self.tweak.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
        <[u8; 32]>::try_from(bytes).map_err(|_| bad("a coin's tweak isn't readable"))
    }

    pub fn x_only(&self) -> Result<XOnlyPublicKey> {
        if !self.script.is_p2tr() {
            return Err(bad("a coin isn't at a Taproot address"));
        }
        XOnlyPublicKey::from_slice(&self.script.as_bytes()[2..34]).map_err(|_| bad("a coin's address isn't readable"))
    }

    /// What a transaction builder needs to spend it: the output itself.
    /// (No derivation paths: no descriptor or hardware device knows this key.)
    pub fn psbt_input(&self) -> bitcoin::psbt::Input {
        bitcoin::psbt::Input { witness_utxo: Some(self.txout()), ..Default::default() }
    }

    pub fn txout(&self) -> bitcoin::TxOut {
        bitcoin::TxOut { value: bitcoin::Amount::from_sat(self.value_sat), script_pubkey: self.script.clone() }
    }
}

/// An account's silent payments, as saved next to its database
/// (`<name>.silent.json`). Absent file: never switched on.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Store {
    /// Receiving is switched on. Off: nothing is asked of any server, but
    /// coins already found stay part of the account.
    pub on: bool,
    /// Nothing before this height is looked for.
    pub start_height: u32,
    /// The server said it was up to date as of this height.
    pub scanned_to: u32,
    /// The scanning server (`ssl://host:port`); none: the public one.
    pub server: Option<String>,
    pub coins: Vec<Coin>,
    /// Transactions that spent such coins: what the history shows for the
    /// ones the wallet's own database holds no part of.
    pub sent: Vec<Sent>,
    /// Payments this account made to other people's reusable addresses
    /// (the last hundred).
    pub paid: Vec<Paid>,
    #[serde(skip)]
    path: Option<std::path::PathBuf>,
}

/// A transaction this account sent that pays someone's reusable address.
/// Kept so a replacement that spends other coins can work the output out
/// again (it depends on the coins spent).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Paid {
    pub txid: bitcoin::Txid,
    /// The `sp1…` address paid.
    pub address: String,
    /// The output that pays it in that transaction.
    pub script: bitcoin::ScriptBuf,
}

/// A transaction that spent coins received by silent payment.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sent {
    pub txid: bitcoin::Txid,
    /// 0 when it isn't known (sent from another wallet on the same phrase,
    /// together with coins this one doesn't know).
    pub fee_sat: u64,
    /// Unix seconds: when it was sent or first seen, or its block's time.
    pub time: u64,
}

impl Store {
    /// Where an account's store goes, from its database's path.
    pub fn path_for(db_path: &std::path::Path) -> std::path::PathBuf {
        db_path.with_extension("silent.json")
    }

    /// Read an account's store. A file that can't be read never stops the
    /// account itself from opening: it's set aside (`….silent.json.bad`)
    /// and the account opens with the feature off. Its coins are found
    /// again by scanning once it's switched back on.
    pub fn load(path: std::path::PathBuf) -> Self {
        let mut store = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Store>(&bytes) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("silent payments file unreadable ({e}); set aside");
                    let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                    Store::default()
                }
            },
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("silent payments file: {e}");
                }
                Store::default()
            }
        };
        store.path = Some(path);
        store
    }

    /// Written to a new file and moved into place, so a crash can't leave half of it.
    pub fn save(&self) -> Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let bytes = serde_json::to_vec(self).map_err(|e| Error::Storage(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(|e| Error::Storage(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| Error::Storage(e.to_string()))
    }

    pub fn unspent(&self) -> impl Iterator<Item = &Coin> {
        self.coins.iter().filter(|c| c.spent_by.is_none())
    }

    /// Note that `tx` spends some of these coins, if it does (the wallet
    /// just sent it, or the server showed it). Returns whether it did.
    pub fn note_spend(&mut self, tx: &bitcoin::Transaction, height: u32, time: u64, ours: bool) -> bool {
        let txid = tx.compute_txid();
        let mut spent = 0u64;
        let mut all_known = true;
        for i in &tx.input {
            match self.coins.iter_mut().find(|c| c.outpoint == i.previous_output) {
                Some(c) => {
                    spent += c.value_sat;
                    c.spent_by = Some(txid);
                    c.spent_height = height;
                    if ours {
                        c.spent_at = time;
                    }
                }
                None => all_known = false,
            }
        }
        if spent == 0 {
            return false;
        }
        // Earlier versions of the same payment (a fee bump) are forgotten.
        let still: std::collections::HashSet<bitcoin::Txid> = self.coins.iter().filter_map(|c| c.spent_by).collect();
        self.sent.retain(|s| still.contains(&s.txid));
        if !self.sent.iter().any(|s| s.txid == txid) {
            let out: u64 = tx.output.iter().map(|o| o.value.to_sat()).sum();
            self.sent.push(Sent { txid, fee_sat: if all_known { spent.saturating_sub(out) } else { 0 }, time });
        }
        true
    }

    pub fn coin(&self, outpoint: &bitcoin::OutPoint) -> Option<&Coin> {
        self.coins.iter().find(|c| c.outpoint == *outpoint)
    }

    /// Unspent sats: (confirmed, still unconfirmed).
    pub fn balance(&self) -> (u64, u64) {
        self.unspent().fold((0, 0), |(confirmed, pending), c| if c.height > 0 { (confirmed + c.value_sat, pending) } else { (confirmed, pending + c.value_sat) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::str::FromStr;

    const VECTORS: &str = include_str!("../tests/fixtures/bip352-vectors.json");

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn keys_of(given: &Value) -> Keys {
        let m = &given["key_material"];
        Keys {
            scan: SecretKey::from_str(m["scan_priv_key"].as_str().unwrap()).unwrap(),
            spend: SecretKey::from_str(m["spend_priv_key"].as_str().unwrap()).unwrap(),
            network: Network::Bitcoin,
        }
    }

    /// Which of a vector's inputs count, by the BIP's rules, and with which
    /// key. (The wallet itself only ever spends its own native segwit and
    /// Taproot key-path coins, which always count; the vectors also cover
    /// kinds it never makes, so the rules for those live here, in the test.)
    fn counted(vin: &Value) -> Option<InputKey> {
        use bitcoin::hashes::hash160;
        let spk = unhex(vin["prevout"]["scriptPubKey"]["hex"].as_str().unwrap());
        let script_sig = unhex(vin["scriptSig"].as_str().unwrap());
        let key = SecretKey::from_str(vin["private_key"].as_str().unwrap()).unwrap();
        // The witness, as a list of items.
        let raw = unhex(vin["txinwitness"].as_str().unwrap());
        let mut witness: Vec<Vec<u8>> = Vec::new();
        if !raw.is_empty() {
            let mut at = 1;
            for _ in 0..raw[0] {
                let len = raw[at] as usize;
                witness.push(raw[at + 1..at + 1 + len].to_vec());
                at += 1 + len;
            }
        }
        let h160 = |b: &[u8]| hash160::Hash::hash(b).to_byte_array().to_vec();
        let compressed = |b: &[u8]| b.len() == 33 && (b[0] == 2 || b[0] == 3);
        // Pay to public key hash: the key is wherever in the script it hashes right.
        if spk.len() == 25 && spk[..3] == [0x76, 0xa9, 0x14] && spk[23..] == [0x88, 0xac] {
            let found = (33..=script_sig.len()).rev().any(|end| {
                let chunk = &script_sig[end - 33..end];
                compressed(chunk) && h160(chunk) == spk[3..23]
            });
            return found.then_some(InputKey { key, taproot: false });
        }
        // Native segwit, or the same wrapped in a script hash.
        let wrapped = spk.len() == 23 && spk[..2] == [0xa9, 0x14] && script_sig.len() == 23 && script_sig[..3] == [0x16, 0x00, 0x14];
        if (spk.len() == 22 && spk[..2] == [0x00, 0x14]) || wrapped {
            return witness.last().is_some_and(|k| compressed(k)).then_some(InputKey { key, taproot: false });
        }
        // Taproot: not when spent by script with the "nobody's key" internal key.
        if spk.len() == 34 && spk[..2] == [0x51, 0x20] {
            const NUMS: &str = "50929b74c1a04954b78b4b6035e97a5e078a5a0f28ec96d547bfee9ace803ac0";
            if witness.len() > 1 && witness.last().is_some_and(|w| w.first() == Some(&0x50)) {
                witness.pop();
            }
            if witness.len() > 1 && witness.last().is_some_and(|cb| cb.len() >= 33 && hex(&cb[1..33]) == NUMS) {
                return None;
            }
            return Some(InputKey { key, taproot: true });
        }
        None
    }

    /// Every sending case in the BIP's vectors: from the inputs' keys and
    /// the recipients' addresses, the outputs come out as one of the sets
    /// the BIP allows, and where the BIP says sending fails, it fails.
    #[test]
    fn the_bips_sending_vectors() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let (mut cases, mut outputs_checked, mut refused) = (0, 0, 0);
        for vector in vectors.as_array().unwrap() {
            let comment = vector["comment"].as_str().unwrap();
            for sending in vector["sending"].as_array().unwrap() {
                let (given, expected) = (&sending["given"], &sending["expected"]);
                let vins = given["vin"].as_array().unwrap();
                let inputs: Vec<InputKey> = vins.iter().filter_map(counted).collect();
                let outpoints: Vec<bitcoin::OutPoint> = vins
                    .iter()
                    .map(|v| bitcoin::OutPoint { txid: v["txid"].as_str().unwrap().parse().unwrap(), vout: v["vout"].as_u64().unwrap() as u32 })
                    .collect();
                let mut recipients = Vec::new();
                for r in given["recipients"].as_array().unwrap() {
                    let address = r["address"].as_str().unwrap();
                    let to = decode_address(address, Network::Bitcoin).unwrap_or_else(|e| panic!("{comment}: {address}: {e}"));
                    // The address reads as the keys the vector lists.
                    assert_eq!(to.scan.to_string(), r["scan_pub_key"].as_str().unwrap(), "{comment}");
                    assert_eq!(to.spend.to_string(), r["spend_pub_key"].as_str().unwrap(), "{comment}");
                    for _ in 0..r.get("count").and_then(Value::as_u64).unwrap_or(1) {
                        recipients.push(to.clone());
                    }
                }
                let allowed: Vec<Vec<String>> = expected["outputs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|set| {
                        let mut set: Vec<String> = set.as_array().unwrap().iter().map(|o| o.as_str().unwrap().to_string()).collect();
                        set.sort();
                        set
                    })
                    .collect();
                cases += 1;
                match pay_keys(&inputs, &outpoints, &recipients) {
                    Ok(keys) => {
                        let mut got: Vec<String> = keys.iter().map(|k| hex(&k.serialize())).collect();
                        got.sort();
                        outputs_checked += got.len();
                        assert!(allowed.contains(&got), "{comment}: got {got:?}, allowed {allowed:?}");
                    }
                    Err(e) => {
                        refused += 1;
                        assert_eq!(allowed, vec![Vec::<String>::new()], "{comment}: refused ({e}) but the BIP expects outputs");
                    }
                }
            }
        }
        // All of them ran, most with outputs, and exactly the BIP's three
        // failures failed (no usable inputs, keys that cancel out, too many).
        assert_eq!((cases, refused), (31, 3));
        assert!(outputs_checked >= 35, "{outputs_checked}");
    }

    #[test]
    fn addresses_that_arent_payable_are_refused() {
        let ours = "sp1qqgste7k9hx0qftg6qmwlkqtwuy6cycyavzmzj85c6qdfhjdpdjtdgqjuexzk6murw56suy3e0rd2cgqvycxttddwsvgxe2usfpxumr70xc9pkqwv";
        assert!(decode_address(ours, Network::Bitcoin).is_ok());
        assert!(decode_address(&ours.to_uppercase(), Network::Bitcoin).is_ok());
        // Mainnet address on testnet, a changed letter, an ordinary address.
        assert!(matches!(decode_address(ours, Network::Testnet), Err(Error::Network(_))));
        assert!(decode_address(&ours.replace("pkqwv", "pkqwx"), Network::Bitcoin).is_err());
        assert!(decode_address("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", Network::Bitcoin).is_err());
        // What we make reads back as our own keys.
        let k = Keys { scan: SecretKey::from_slice(&[7; 32]).unwrap(), spend: SecretKey::from_slice(&[9; 32]).unwrap(), network: Network::Testnet };
        let back = decode_address(&k.address(), Network::Testnet).unwrap();
        assert_eq!((back.scan, back.spend), (k.scan_public(), k.spend_public()));
    }

    /// Every receiving case in the BIP's test vectors: the address, which
    /// outputs are found, each one's tweak, and that the key made from it is
    /// the output's own.
    #[test]
    fn the_bips_receiving_vectors() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let (mut cases, mut outputs_checked) = (0, 0);
        for vector in vectors.as_array().unwrap() {
            let comment = vector["comment"].as_str().unwrap();
            for receiving in vector["receiving"].as_array().unwrap() {
                let (given, expected) = (&receiving["given"], &receiving["expected"]);
                let keys = keys_of(given);
                // The plain address is always the first one listed.
                assert_eq!(keys.address(), expected["addresses"][0].as_str().unwrap(), "{comment}: address");
                let labels: Vec<u32> = given["labels"].as_array().unwrap().iter().map(|l| l.as_u64().unwrap() as u32).collect();
                let scripts: Vec<bitcoin::ScriptBuf> = given["outputs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|o| {
                        let mut script = vec![0x51, 0x20];
                        script.extend(unhex(o.as_str().unwrap()));
                        bitcoin::ScriptBuf::from_bytes(script)
                    })
                    .collect();
                let outputs: Vec<(u32, &bitcoin::Script)> = scripts.iter().enumerate().map(|(i, s)| (i as u32, s.as_script())).collect();
                // The K_max case gives a count in place of a list.
                let none = Vec::new();
                let want = expected["outputs"].as_array().unwrap_or(&none);
                let count = expected.get("n_outputs").and_then(Value::as_u64);
                // No usable inputs: the server would have no tweak for it, and nothing is ours.
                let Some(tweak) = expected.get("tweak").and_then(Value::as_str).filter(|t| !t.is_empty()) else {
                    assert!(want.is_empty(), "{comment}: outputs expected without a tweak");
                    continue;
                };
                let Ok(tweak) = PublicKey::from_str(tweak) else {
                    panic!("{comment}: tweak {tweak:?} isn't a key");
                };
                let found = scan(&keys, &tweak, &outputs, &labels).unwrap();
                cases += 1;
                let mut got: Vec<(String, String)> = found
                    .iter()
                    .map(|f| {
                        let x_only = XOnlyPublicKey::from_slice(&scripts[f.vout as usize].as_bytes()[2..34]).unwrap();
                        // The key made from the tweak is this output's key.
                        output_key(&keys, &f.tweak, &x_only).unwrap();
                        (hex(&x_only.serialize()), hex(&f.tweak))
                    })
                    .collect();
                let mut wanted: Vec<(String, String)> = want.iter().map(|o| (o["pub_key"].as_str().unwrap().to_string(), o["priv_key_tweak"].as_str().unwrap().to_string())).collect();
                got.sort();
                wanted.sort();
                match count {
                    Some(n) => assert_eq!(got.len() as u64, n, "{comment}"),
                    None => assert_eq!(got, wanted, "{comment}"),
                }
                outputs_checked += got.len();
            }
        }
        assert!(cases >= 28 && outputs_checked >= 40, "{cases} cases, {outputs_checked} outputs");
    }

    #[test]
    fn a_wrong_tweak_never_gives_a_key() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let receiving = &vectors[0]["receiving"][0];
        let keys = keys_of(&receiving["given"]);
        let out = &receiving["expected"]["outputs"][0];
        let x_only = XOnlyPublicKey::from_str(out["pub_key"].as_str().unwrap()).unwrap();
        let mut tweak = [0u8; 32];
        tweak.copy_from_slice(&unhex(out["priv_key_tweak"].as_str().unwrap()));
        assert!(output_key(&keys, &tweak, &x_only).is_ok());
        tweak[31] ^= 1;
        assert!(output_key(&keys, &tweak, &x_only).is_err());
        // Someone else's transaction: nothing found.
        let other = PublicKey::from_str("032562c1ab2d6bd45d7ca4d78f569999e5333dffd3ac5263924fd00d00dedc4bee").unwrap();
        let mut script = vec![0x51, 0x20];
        script.extend(x_only.serialize());
        let script = bitcoin::ScriptBuf::from_bytes(script);
        assert!(scan(&keys, &other, &[(0, script.as_script())], &[CHANGE_LABEL]).unwrap().is_empty());
    }

    /// The keys come from the phrase on BIP352's own paths, and differ by
    /// account and by network.
    #[test]
    fn keys_come_from_the_phrase_on_the_bips_paths() {
        let seed = [7u8; 64];
        let master = Xpriv::new_master(Network::Bitcoin, &seed).unwrap();
        let secp = Secp256k1::new();
        let keys = Keys::derive(&master, Network::Bitcoin, 0).unwrap();
        let at = |p: &str| master.derive_priv(&secp, &DerivationPath::from_str(p).unwrap()).unwrap().private_key;
        assert_eq!(keys.scan, at("m/352'/0'/0'/1'/0"));
        assert_eq!(keys.spend, at("m/352'/0'/0'/0'/0"));
        assert!(keys.address().starts_with("sp1q") && keys.address().len() == 116);
        let second = Keys::derive(&master, Network::Bitcoin, 1).unwrap();
        assert_ne!(second.address(), keys.address());
        let test = Keys::derive(&Xpriv::new_master(Network::Testnet, &seed).unwrap(), Network::Testnet, 0).unwrap();
        assert!(test.address().starts_with("tsp1q"));
        assert_eq!(test.scan, at("m/352'/1'/0'/1'/0"));
    }
}
