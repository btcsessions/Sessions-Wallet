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
