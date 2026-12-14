//! Hodl Hodl, the part done on the user's side when selling: opening the
//! escrow seed with the payment password, telling which escrow key is the
//! user's, and checking and co-signing a payout out of the escrow.
//!
//! All of it follows "Client-side operations" in Hodl Hodl's API
//! documentation (hodlhodl.com/api/docs, read 2026-12-14), and is tested
//! against that page's own examples:
//!
//! * The account's seed is kept by Hodl Hodl encrypted with the user's
//!   **payment password**: `ES1:<ciphertext>:<salt>:pbkdf2:10000`. The key is
//!   PBKDF2-HMAC-SHA256 of the password (16 bytes, 10 000 rounds); the
//!   cipher is AES-128-GCM with the first 12 bytes of the ciphertext as the
//!   nonce and the last 16 as the tag; and the first 16 bytes of
//!   HMAC-SHA256(password, seed) must equal the salt.
//! * A contract's key is the seed's BIP32 child `m/i`, `i` being the
//!   contract's `escrow.index`.
//! * A payout (release to the buyer, or refund to the seller) arrives as a
//!   transaction whose 2-of-3 witness already has Hodl Hodl's signature and
//!   a run of zeros where the user's goes. The user checks it, signs, and
//!   sends it back; Hodl Hodl broadcasts it.
//!
//! Nothing here keeps the password or the seed: both live for the length of
//! one call and are wiped.

use bitcoin::bip32::{ChildNumber, Xpriv, Xpub};
use bitcoin::hashes::{sha256, Hash, HashEngine, Hmac, HmacEngine};
use bitcoin::secp256k1::{self, ecdsa, Message, Secp256k1};
use bitcoin::sighash::{EcdsaSighashType, SighashCache};
use bitcoin::{Amount, Network, ScriptBuf, Transaction, Witness};
use zeroize::Zeroizing;

use crate::hodlhodl::{check_escrow, HodlError, Result};

/// PBKDF2 rounds: fixed by the format.
const ROUNDS: u32 = 10_000;
/// The most inputs a payout may have (an escrow is one deposit, now and then a few).
const MAX_INPUTS: usize = 20;

fn wrong_password() -> HodlError {
    HodlError::Invalid("That isn't your Hodl Hodl payment password".into())
}

fn unhex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut engine = HmacEngine::<sha256::Hash>::new(key);
    engine.input(message);
    Hmac::<sha256::Hash>::from_engine(engine).to_byte_array()
}

/// PBKDF2-HMAC-SHA256, first block only (all that 16 bytes of key needs).
fn pbkdf2_first_block(password: &[u8], salt: &[u8], rounds: u32) -> Zeroizing<[u8; 32]> {
    let mut first = Vec::with_capacity(salt.len() + 4);
    first.extend_from_slice(salt);
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = Zeroizing::new(hmac_sha256(password, &first));
    let mut out = Zeroizing::new(*u);
    for _ in 1..rounds {
        *u = hmac_sha256(password, &u[..]);
        for (o, x) in out.iter_mut().zip(u.iter()) {
            *o ^= x;
        }
    }
    out
}

/// Open the account's seed with the payment password. A wrong password (or
/// a seed that isn't in the one known format) is an error; nothing is kept.
pub fn decrypt_seed(encrypted_seed: &str, payment_password: &str) -> Result<Zeroizing<Vec<u8>>> {
    use aes_gcm::aead::{Aead, KeyInit};
    let unreadable = || HodlError::Unreadable("the escrow seed isn't in a form this wallet knows".into());
    let parts: Vec<&str> = encrypted_seed.trim().split(':').collect();
    let (ciphertext, salt) = match parts.as_slice() {
        ["ES1", ciphertext, salt, "pbkdf2", "10000"] => (unhex(ciphertext).ok_or_else(unreadable)?, unhex(salt).ok_or_else(unreadable)?),
        _ => return Err(unreadable()),
    };
    // The format is lower-case hex throughout.
    if encrypted_seed.trim().bytes().any(|b| b.is_ascii_uppercase() && b != b'E' && b != b'S') || ciphertext.len() < 12 + 16 + 16 || ciphertext.len() > 12 + 16 + 128 || salt.len() != 16 {
        return Err(unreadable());
    }
    if payment_password.is_empty() {
        return Err(wrong_password());
    }
    let key = pbkdf2_first_block(payment_password.as_bytes(), &salt, ROUNDS);
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(&key[..16]).map_err(|_| unreadable())?;
    // `content ‖ tag` is how the cipher takes it; the nonce is the first 12 bytes.
    let (nonce, sealed) = ciphertext.split_at(12);
    let seed = Zeroizing::new(cipher.decrypt(aes_gcm::Nonce::from_slice(nonce), sealed).map_err(|_| wrong_password())?);
    let mac = Zeroizing::new(hmac_sha256(payment_password.as_bytes(), &seed));
    let same = mac[..16].iter().zip(salt.iter()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
    if !same {
        return Err(wrong_password());
    }
    Ok(seed)
}

/// The seed's extended public key, as Hodl Hodl shows it for the account.
pub fn xpub_of(seed: &[u8], network: Network) -> Result<String> {
    let secp = Secp256k1::new();
    let master = Xpriv::new_master(network, seed).map_err(|_| HodlError::Unreadable("the escrow seed isn't usable".into()))?;
    Ok(Xpub::from_priv(&secp, &master).to_string())
}

fn child(index: u32) -> Result<ChildNumber> {
    ChildNumber::from_normal_idx(index).map_err(|_| HodlError::Escrow("This trade's escrow has a key number this wallet can't use. Finish it on Hodl Hodl".into()))
}

/// The private key for one contract: `m/index`.
pub fn contract_key(seed: &[u8], index: u32, network: Network) -> Result<secp256k1::SecretKey> {
    let secp = Secp256k1::new();
    let master = Xpriv::new_master(network, seed).map_err(|_| HodlError::Unreadable("the escrow seed isn't usable".into()))?;
    Ok(master.derive_priv(&secp, &[child(index)?]).map_err(|_| HodlError::Unreadable("the escrow key couldn't be made".into()))?.private_key)
}

/// The public key for one contract from the account's xpub: what must be
/// one of the three keys of that contract's escrow. Needs no password.
pub fn contract_pubkey(xpub: &str, index: u32) -> Result<String> {
    let secp = Secp256k1::new();
    let xpub: Xpub = xpub.trim().parse().map_err(|_| HodlError::Unreadable("the account's escrow key isn't readable".into()))?;
    let key = xpub.derive_pub(&secp, &[child(index)?]).map_err(|_| HodlError::Unreadable("the escrow key couldn't be made".into()))?;
    Ok(bitcoin::PublicKey::new(key.public_key).to_string())
}

/// The escrow is a plain 2-of-3 at its address ([`check_escrow`]) **and**
/// one of its three keys is this account's for this contract. Returns the
/// place (0, 1 or 2) of the user's key. Before a seller sends coins to an
/// escrow, this is what says they can get them out again.
pub fn check_own_escrow(address: &str, witness_script: &str, xpub: &str, index: u32, network: Network) -> Result<usize> {
    let keys = check_escrow(address, witness_script, network)?;
    let mine = contract_pubkey(xpub, index)?;
    keys.iter().position(|k| *k == mine).ok_or_else(|| {
        HodlError::Escrow("This wallet can't find your key among this escrow's three. Don't send coins to it from here. Finish this trade on Hodl Hodl's site, or cancel it".into())
    })
}

/// Where a payout sends coins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayoutOutput {
    /// The address, or how the output reads when it has none.
    pub address: String,
    pub sats: u64,
}

/// A payout as checked: what goes where, and what the miners get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payout {
    pub outputs: Vec<PayoutOutput>,
    pub total_in_sat: u64,
    pub fee_sat: u64,
}

struct Parsed {
    tx: Transaction,
    script: ScriptBuf,
    keys: Vec<bitcoin::PublicKey>,
    amounts: Vec<u64>,
    /// For each input: the place (0..3) of the key whose signature is already there.
    signed_by: Vec<usize>,
    payout: Payout,
}

fn bad(why: &str) -> HodlError {
    HodlError::Escrow(format!("This payout isn't what it should be ({why}). Nothing was signed. Finish this trade on Hodl Hodl, or ask their support"))
}

fn sighash(tx: &Transaction, input: usize, script: &ScriptBuf, sats: u64) -> Result<Message> {
    let hash = SighashCache::new(tx).p2wsh_signature_hash(input, script, Amount::from_sat(sats), EcdsaSighashType::All).map_err(|_| bad("it can't be hashed for signing"))?;
    Ok(Message::from_digest(hash.to_byte_array()))
}

/// A signature as it sits in a witness: DER, then the "all" marker.
fn read_signature(item: &[u8]) -> Option<ecdsa::Signature> {
    let (last, der) = item.split_last()?;
    (*last == EcdsaSighashType::All as u8).then(|| ecdsa::Signature::from_der(der).ok()).flatten()
}

/// Read a payout and check everything that can be checked without the key:
/// every input spends this contract's escrow script, each already carries
/// exactly one valid signature by one of the escrow's keys (so the amounts
/// Hodl Hodl gave are the real ones: a signature commits to them) and an
/// empty place for one more, nothing is locked for later, and the fee is
/// in reason.
fn parse(hex: &str, in_amounts: &[u64], address: &str, witness_script: &str, network: Network) -> Result<Parsed> {
    let key_hex = check_escrow(address, witness_script, network)?;
    let keys: Vec<bitcoin::PublicKey> = key_hex.iter().filter_map(|k| k.parse().ok()).collect();
    let script = ScriptBuf::from_bytes(unhex(witness_script).ok_or_else(|| bad("its script isn't readable"))?);
    if keys.len() != 3 {
        return Err(bad("its script isn't readable"));
    }
    if hex.len() > 40_000 {
        return Err(bad("it's far too big"));
    }
    let bytes = unhex(hex.trim()).ok_or_else(|| bad("it isn't readable"))?;
    let tx: Transaction = bitcoin::consensus::deserialize(&bytes).map_err(|_| bad("it isn't a transaction"))?;
    if tx.input.is_empty() || tx.input.len() > MAX_INPUTS || tx.input.len() != in_amounts.len() {
        return Err(bad("its inputs and their amounts don't line up"));
    }
    if tx.output.is_empty() || tx.output.len() > 4 {
        return Err(bad("it pays an unexpected number of places"));
    }
    if tx.lock_time != bitcoin::absolute::LockTime::ZERO && tx.input.iter().any(|i| i.sequence.enables_absolute_lock_time()) {
        return Err(bad("it's locked until later"));
    }
    let escrow: bitcoin::Address = address.trim().parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>().map_err(|_| bad("its escrow address isn't readable"))?.assume_checked();
    let wrapped = escrow.script_pubkey().is_p2sh();
    // What a P2SH-wrapped escrow puts in the input: one push of `0 <sha256 of the script>`.
    let redeem = ScriptBuf::new_p2wsh(&script.wscript_hash());
    let expected_script_sig = if wrapped { bitcoin::script::Builder::new().push_slice(<&bitcoin::script::PushBytes>::try_from(redeem.as_bytes()).map_err(|_| bad("its script isn't readable"))?).into_script() } else { ScriptBuf::new() };
    let secp = Secp256k1::verification_only();
    let mut signed_by = Vec::new();
    for (n, input) in tx.input.iter().enumerate() {
        if input.script_sig != expected_script_sig {
            return Err(bad("an input isn't from this trade's escrow"));
        }
        let items: Vec<&[u8]> = input.witness.iter().collect();
        // Empty (the multisig quirk), two signature places, the script.
        let [empty, a, b, last] = items.as_slice() else {
            return Err(bad("an input's signatures aren't laid out as expected"));
        };
        if !empty.is_empty() || *last != script.as_bytes() {
            return Err(bad("an input isn't from this trade's escrow"));
        }
        let is_blank = |item: &[u8]| !item.is_empty() && item.iter().all(|x| *x == 0);
        let present = match (is_blank(a), is_blank(b)) {
            (false, true) => *a,
            (true, false) => *b,
            _ => return Err(bad("it should carry Hodl Hodl's signature and a place for yours")),
        };
        let signature = read_signature(present).ok_or_else(|| bad("the signature on it isn't readable"))?;
        let message = sighash(&tx, n, &script, in_amounts[n])?;
        let who = keys.iter().position(|k| secp.verify_ecdsa(&message, &signature, &k.inner).is_ok()).ok_or_else(|| bad("the signature on it isn't by one of the escrow's keys, or the amounts given aren't the real ones"))?;
        signed_by.push(who);
    }
    let total_in = in_amounts.iter().try_fold(0u64, |sum, a| sum.checked_add(*a)).ok_or_else(|| bad("its amounts are absurd"))?;
    let total_out = tx.output.iter().try_fold(0u64, |sum, o| sum.checked_add(o.value.to_sat())).ok_or_else(|| bad("its amounts are absurd"))?;
    let fee = total_in.checked_sub(total_out).ok_or_else(|| bad("it pays out more than the escrow holds"))?;
    // Miners' fee: generous room for a busy day, but never a slice of the trade.
    if fee > (total_in / 20).max(100_000).min(total_in / 2) {
        return Err(bad("its network fee is far too high"));
    }
    let outputs = tx
        .output
        .iter()
        .map(|o| PayoutOutput {
            address: bitcoin::Address::from_script(&o.script_pubkey, network).map(|a| a.to_string()).unwrap_or_else(|_| format!("script {}", o.script_pubkey.to_hex_string())),
            sats: o.value.to_sat(),
        })
        .collect();
    Ok(Parsed { tx, script, keys, amounts: in_amounts.to_vec(), signed_by, payout: Payout { outputs, total_in_sat: total_in, fee_sat: fee } })
}

/// Check a payout Hodl Hodl prepared, without signing it. See [`parse`].
pub fn check_payout(hex: &str, in_amounts: &[u64], address: &str, witness_script: &str, network: Network) -> Result<Payout> {
    Ok(parse(hex, in_amounts, address, witness_script, network)?.payout)
}

/// Check a payout ([`check_payout`]) and add the user's signature to every
/// input, beside the one already there, in the order the escrow's keys are
/// in. The result is checked again (two valid signatures on each input, the
/// rest of the transaction untouched) before it's returned as hex.
pub fn sign_payout(hex: &str, in_amounts: &[u64], address: &str, witness_script: &str, key: &secp256k1::SecretKey, network: Network) -> Result<String> {
    let Parsed { tx, script, keys, amounts, signed_by, .. } = parse(hex, in_amounts, address, witness_script, network)?;
    let secp = Secp256k1::new();
    let own = bitcoin::PublicKey::new(key.public_key(&secp));
    let mine = keys.iter().position(|k| *k == own).ok_or_else(|| HodlError::Escrow("Your escrow key isn't one of this escrow's three. Nothing was signed. Finish this trade on Hodl Hodl".into()))?;
    let mut signed = tx.clone();
    for n in 0..tx.input.len() {
        if signed_by[n] == mine {
            return Err(bad("it's already signed with your key"));
        }
        let message = sighash(&tx, n, &script, amounts[n])?;
        let mut ours = secp.sign_ecdsa(&message, key).serialize_der().to_vec();
        ours.push(EcdsaSighashType::All as u8);
        let items: Vec<&[u8]> = tx.input[n].witness.iter().collect();
        let theirs = if items[1].iter().all(|x| *x == 0) { items[2] } else { items[1] };
        // Signatures go in the order their keys are in the script.
        let (first, second): (&[u8], &[u8]) = if mine < signed_by[n] { (&ours, theirs) } else { (theirs, &ours) };
        let mut witness = Witness::new();
        witness.push([0u8; 0]);
        witness.push(first);
        witness.push(second);
        witness.push(script.as_bytes());
        signed.input[n].witness = witness;
    }
    // Once more, from the bytes that will be sent.
    let out = bitcoin::consensus::encode::serialize_hex(&signed);
    let again: Transaction = bitcoin::consensus::deserialize(&unhex(&out).ok_or_else(|| bad("it couldn't be put together"))?).map_err(|_| bad("it couldn't be put together"))?;
    if again.compute_txid() != tx.compute_txid() || again.output != tx.output {
        return Err(bad("signing changed it"));
    }
    let verify = Secp256k1::verification_only();
    for (n, input) in again.input.iter().enumerate() {
        let items: Vec<&[u8]> = input.witness.iter().collect();
        let message = sighash(&again, n, &script, amounts[n])?;
        let mut next_key = 0;
        for item in &items[1..3] {
            let signature = read_signature(item).ok_or_else(|| bad("a signature didn't come out right"))?;
            // Each signature must match a key further along than the last one did.
            let at = keys[next_key..].iter().position(|k| verify.verify_ecdsa(&message, &signature, &k.inner).is_ok()).ok_or_else(|| bad("a signature didn't come out right"))?;
            next_key += at + 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // "Client-side operations › Example" in Hodl Hodl's API documentation.
    const DOC_SEED: &str = "ES1:7eda9c6f743602a3175d4c522381ab8fb402a75e57cdb3af38aaa0511eac09f28ac45e6f3c368962453de190081f94311fbeab69406e8a36241f0f79bb5d81ee881c73eea3cc488f501cf0030355374f1bba0c16071a773e9e7c1879:8a4acbac1c107faf5652782d5b569a7e:pbkdf2:10000";
    const DOC_XPUB: &str = "xpub661MyMwAqRbcFRUMeZHWy6W9D7MkVbboYehf3RrDPdGFxqfHD3uWBJfMFrrMjTNEddTgYSFktearKrCnoAZV949SSNpakwMGPDeu98DZFiU";
    const DOC_PASSWORD: &str = "gg5GvNZAwgWQeVS";
    const DOC_AES_KEY: &str = "de9bccdb2a8d14136967bc3286f0ce6a";
    const DOC_PLAIN: &str = "646131227d65c6d729bc82ddc9e4d141ab69b1ee0dc840cf07183fc8b6f7faeb9ba2d9f0ad357102c578a74700c4491349cd4002991a1c4e8d41accc538d27cc";
    const DOC_KEY_10164: &str = "4aca31a8e38da930d260253b8c02191abf4bf40bce355712522ac369229b7ea5";

    // "Showing release transaction of contract": Hodl Hodl's signature in place, zeros where the seller's goes.
    const DOC_RELEASE: &str = "01000000000101931f8e609e3e5a15d6c4965f5cbbb29c32a6f2e9e49e5f0194fc41cf8fdd441c0000000023220020cd95d131bdda6c0a2b061f304f369d5fdbedb222251e9e65194c02b6cddb695fffffffff021a5b9041000000001976a914f78cccb98956d9412ec023e18329d98e134c3fa888ac584d0000000000001600149c8653aa0f661dec64a4cd2dc7f7a817a69cfa270400473044022068b0fa4ecd1760821d2b10686d60b42d53424d4d548f8aa1131b97f357c1b9750220720b333d173d59c28ceea65aab4db87674dfbfe9d09b23dfc2dd8412068264d701460000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000069522103e27f9040e7fc6fde805fb85dee6f1702c78e68893d3c1122139806c9e78cdc9c2102b87111f1d810619104a3e39804de7e78f78e0b803c0f3f4ac53ced0db612c69b2102146c3eccb0e066935cdaa763700e24c038f552f365eff35516a2aac48759c25653ae00000000";
    const DOC_RELEASE_SCRIPT: &str = "522103e27f9040e7fc6fde805fb85dee6f1702c78e68893d3c1122139806c9e78cdc9c2102b87111f1d810619104a3e39804de7e78f78e0b803c0f3f4ac53ced0db612c69b2102146c3eccb0e066935cdaa763700e24c038f552f365eff35516a2aac48759c25653ae";
    const DOC_RELEASE_IN: u64 = 1_100_000_000;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn address_of(script_hex: &str, network: Network) -> String {
        bitcoin::Address::p2shwsh(&ScriptBuf::from_bytes(unhex(script_hex).unwrap()), network).to_string()
    }

    #[test]
    fn the_documentations_seed_opens_with_its_password() {
        let salt = unhex("8a4acbac1c107faf5652782d5b569a7e").unwrap();
        assert_eq!(hex(&pbkdf2_first_block(DOC_PASSWORD.as_bytes(), &salt, ROUNDS)[..16]), DOC_AES_KEY);
        let seed = decrypt_seed(DOC_SEED, DOC_PASSWORD).unwrap();
        assert_eq!(hex(&seed), DOC_PLAIN);
        assert_eq!(xpub_of(&seed, Network::Bitcoin).unwrap(), DOC_XPUB);
        // The public key from the xpub alone is the private key's, index by index.
        let secp = Secp256k1::new();
        let key = contract_key(&seed, 10164, Network::Bitcoin).unwrap();
        assert_eq!(contract_pubkey(DOC_XPUB, 10164).unwrap(), bitcoin::PublicKey::new(key.public_key(&secp)).to_string());
        assert_ne!(contract_pubkey(DOC_XPUB, 10165).unwrap(), contract_pubkey(DOC_XPUB, 10164).unwrap());
    }

    /// NOT CONFIRMED BY THE DOCUMENTATION: its "derived private key for index
    /// 10164" is not `m/10164` of its own example seed (nor any single child
    /// up to 300 000, hardened or not, nor a dozen common longer paths:
    /// searched 2026-12-14). That key is instead the second key of the
    /// documentation's example escrow script, so the page's examples seem to
    /// come from two different accounts. The seed, AES key and xpub examples
    /// do all agree with what's here.
    ///
    /// So `m/i` rests on the documentation's sentence, not on a worked
    /// example. What makes that safe: [`check_own_escrow`] refuses before any
    /// coins are sent unless the key made this way is one of the escrow's
    /// three, and [`sign_payout`] refuses to sign with a key that isn't. If
    /// the derivation were something else, selling would stop at "can't find
    /// your key", with nothing sent. This test keeps the finding on record.
    #[test]
    fn the_documentations_example_key_is_not_from_its_example_seed() {
        let secp = Secp256k1::new();
        let seed = decrypt_seed(DOC_SEED, DOC_PASSWORD).unwrap();
        let ours = contract_key(&seed, 10164, Network::Bitcoin).unwrap();
        assert_ne!(hex(&ours.secret_bytes()), DOC_KEY_10164);
        let theirs = secp256k1::SecretKey::from_slice(&unhex(DOC_KEY_10164).unwrap()).unwrap();
        let example_script = "522103327a0c6b641047a0a1579fe524c585bbfa79a5eb72c369e4a76f8fb31dbd69ee2102f2f4b089dcfbdf5e129c7747f4a63bfa0c503c0eaf391140998bcd7abafafeab210276f96783752ec81e2afee2b2b24f225ff04174b3d9da220c4b8a2c7a71f8689453ae";
        let keys = check_escrow(&address_of(example_script, Network::Bitcoin), example_script, Network::Bitcoin).unwrap();
        assert_eq!(keys[1], bitcoin::PublicKey::new(theirs.public_key(&secp)).to_string());
    }

    #[test]
    fn a_wrong_password_or_a_damaged_seed_opens_nothing() {
        for wrong in ["", "gg5GvNZAwgWQeVs", "gg5GvNZAwgWQeVS ", "password"] {
            assert!(matches!(decrypt_seed(DOC_SEED, wrong), Err(HodlError::Invalid(m)) if m.contains("payment password")), "{wrong:?}");
        }
        // One byte of the ciphertext changed: the tag no longer fits.
        let damaged = DOC_SEED.replacen("7eda", "7edb", 1);
        assert!(matches!(decrypt_seed(&damaged, DOC_PASSWORD), Err(HodlError::Invalid(_))));
        // The salt changed: another key, so it doesn't open.
        let resalted = DOC_SEED.replace("8a4acbac", "8a4acbad");
        assert!(decrypt_seed(&resalted, DOC_PASSWORD).is_err());
        for unreadable in ["", "12345", "ES2:00:00:pbkdf2:10000", "ES1:zz:8a4acbac1c107faf5652782d5b569a7e:pbkdf2:10000", "ES1:7eda:8a4a:pbkdf2:10000", &DOC_SEED.replace(":10000", ":1000"), &DOC_SEED.replace("pbkdf2", "scrypt"), &DOC_SEED.to_uppercase(), &format!("{DOC_SEED}:x")] {
            assert!(matches!(decrypt_seed(unreadable, DOC_PASSWORD), Err(HodlError::Unreadable(_))), "{unreadable:?}");
        }
    }

    /// The documentation's own release transaction: Hodl Hodl's signature on
    /// it verifies against the first key of its script for the amount given.
    /// This is what shows the hashing here is the hashing Hodl Hodl uses.
    #[test]
    fn the_documentations_release_reads_and_its_signature_verifies() {
        let address = address_of(DOC_RELEASE_SCRIPT, Network::Bitcoin);
        let parsed = parse(DOC_RELEASE, &[DOC_RELEASE_IN], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).unwrap();
        assert_eq!(parsed.signed_by, vec![0], "Hodl Hodl's key is the first of the three");
        let payout = check_payout(DOC_RELEASE, &[DOC_RELEASE_IN], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).unwrap();
        // "goes_to_buyer": "10.99979546" in the same example.
        assert_eq!(payout.outputs[0].sats, 1_099_979_546);
        assert!(payout.outputs[0].address.starts_with('1'));
        assert_eq!(payout.outputs[1].sats, 19_800);
        assert_eq!(payout.total_in_sat, DOC_RELEASE_IN);
        assert_eq!(payout.fee_sat, DOC_RELEASE_IN - 1_099_979_546 - 19_800);

        // Told another amount, the signature no longer fits: refused.
        assert!(check_payout(DOC_RELEASE, &[DOC_RELEASE_IN + 1], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
        // Another contract's escrow script: refused.
        let other_script = DOC_RELEASE_SCRIPT.replace("03e27f9040", "03e27f9041");
        assert!(check_payout(DOC_RELEASE, &[DOC_RELEASE_IN], &address, &other_script, Network::Bitcoin).is_err());
        // An output changed after Hodl Hodl signed: refused.
        let redirected = DOC_RELEASE.replacen("f78cccb98956d9412ec023e18329d98e134c3fa8", "f78cccb98956d9412ec023e18329d98e134c3fa9", 1);
        assert!(check_payout(&redirected, &[DOC_RELEASE_IN], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
        // The wrong number of amounts, rubbish, and nothing.
        assert!(check_payout(DOC_RELEASE, &[], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
        assert!(check_payout(DOC_RELEASE, &[1, 2], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
        assert!(check_payout("00", &[1], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
        assert!(check_payout("", &[1], &address, DOC_RELEASE_SCRIPT, Network::Bitcoin).is_err());
    }

    /// A whole payout made here, the way Hodl Hodl makes one: an escrow of
    /// Hodl Hodl's key, the seller's (from the documentation's seed) and a
    /// buyer's; Hodl Hodl signs and leaves zeros; the seller's side checks,
    /// signs, and the result carries two good signatures in key order.
    fn prepared(seller_place: usize, inputs: &[u64], fee: u64) -> (String, String, String, secp256k1::SecretKey) {
        let secp = Secp256k1::new();
        let seed = decrypt_seed(DOC_SEED, DOC_PASSWORD).unwrap();
        let seller = contract_key(&seed, 66, Network::Bitcoin).unwrap();
        let hodl = secp256k1::SecretKey::from_slice(&[7u8; 32]).unwrap();
        let buyer = secp256k1::SecretKey::from_slice(&[9u8; 32]).unwrap();
        // Hodl Hodl's key first; the seller's second or third.
        let order = if seller_place == 1 { [hodl, seller, buyer] } else { [hodl, buyer, seller] };
        let pubs: Vec<bitcoin::PublicKey> = order.iter().map(|k| bitcoin::PublicKey::new(k.public_key(&secp))).collect();
        let script = bitcoin::script::Builder::new()
            .push_opcode(bitcoin::opcodes::all::OP_PUSHNUM_2)
            .push_key(&pubs[0])
            .push_key(&pubs[1])
            .push_key(&pubs[2])
            .push_opcode(bitcoin::opcodes::all::OP_PUSHNUM_3)
            .push_opcode(bitcoin::opcodes::all::OP_CHECKMULTISIG)
            .into_script();
        let address = bitcoin::Address::p2shwsh(&script, Network::Bitcoin);
        let redeem = ScriptBuf::new_p2wsh(&script.wscript_hash());
        let script_sig = bitcoin::script::Builder::new().push_slice(<&bitcoin::script::PushBytes>::try_from(redeem.as_bytes()).unwrap()).into_script();
        let total: u64 = inputs.iter().sum();
        let exchange_fee = total / 200;
        let to_buyer: bitcoin::Address = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4".parse::<bitcoin::Address<_>>().unwrap().assume_checked();
        let to_hodl = bitcoin::Address::p2wpkh(&bitcoin::CompressedPublicKey(hodl.public_key(&secp)), Network::Bitcoin);
        let mut tx = Transaction {
            version: bitcoin::transaction::Version::ONE,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: inputs
                .iter()
                .enumerate()
                .map(|(n, _)| bitcoin::TxIn {
                    previous_output: bitcoin::OutPoint { txid: bitcoin::Txid::from_byte_array([n as u8 + 1; 32]), vout: 0 },
                    script_sig: script_sig.clone(),
                    sequence: bitcoin::Sequence::MAX,
                    witness: Witness::new(),
                })
                .collect(),
            output: vec![
                bitcoin::TxOut { value: Amount::from_sat(total - exchange_fee - fee), script_pubkey: to_buyer.script_pubkey() },
                bitcoin::TxOut { value: Amount::from_sat(exchange_fee), script_pubkey: to_hodl.script_pubkey() },
            ],
        };
        for (n, sats) in inputs.iter().enumerate() {
            let message = sighash(&tx, n, &script, *sats).unwrap();
            let mut theirs = secp.sign_ecdsa(&message, &hodl).serialize_der().to_vec();
            theirs.push(1);
            let mut witness = Witness::new();
            witness.push([0u8; 0]);
            witness.push(&theirs);
            witness.push([0u8; 70]);
            witness.push(script.as_bytes());
            tx.input[n].witness = witness;
        }
        (bitcoin::consensus::encode::serialize_hex(&tx), address.to_string(), script.to_hex_string(), seller)
    }

    #[test]
    fn a_payout_is_checked_signed_and_comes_out_valid() {
        for seller_place in [1, 2] {
            let inputs = [318_900u64, 50_000];
            let (hex, address, script, seller) = prepared(seller_place, &inputs, 412);
            // The seller's key is one of the escrow's three, by the xpub alone.
            assert_eq!(check_own_escrow(&address, &script, DOC_XPUB, 66, Network::Bitcoin).unwrap(), seller_place);
            assert!(matches!(check_own_escrow(&address, &script, DOC_XPUB, 67, Network::Bitcoin), Err(HodlError::Escrow(m)) if m.contains("can't find your key")));

            let payout = check_payout(&hex, &inputs, &address, &script, Network::Bitcoin).unwrap();
            assert_eq!(payout.total_in_sat, 368_900);
            assert_eq!(payout.fee_sat, 412);
            assert_eq!(payout.outputs[0], PayoutOutput { address: "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4".into(), sats: 368_900 - 1_844 - 412 });

            let signed = sign_payout(&hex, &inputs, &address, &script, &seller, Network::Bitcoin).unwrap();
            let before: Transaction = bitcoin::consensus::deserialize(&unhex(&hex).unwrap()).unwrap();
            let after: Transaction = bitcoin::consensus::deserialize(&unhex(&signed).unwrap()).unwrap();
            // The same transaction: only the witnesses differ, and no zeros are left.
            assert_eq!(before.compute_txid(), after.compute_txid());
            for (b, a) in before.input.iter().zip(&after.input) {
                let (b, a): (Vec<&[u8]>, Vec<&[u8]>) = (b.witness.iter().collect(), a.witness.iter().collect());
                assert_eq!(a.len(), 4);
                assert!(a[0].is_empty() && a[3] == b[3]);
                // Hodl Hodl's signature is kept as it was, first (its key is first).
                assert_eq!(a[1], b[1]);
                assert!(a[2].iter().any(|x| *x != 0) && a[2].last() == Some(&1));
            }
            // Signing twice, or with a key that isn't in the escrow, is refused.
            assert!(sign_payout(&signed, &inputs, &address, &script, &seller, Network::Bitcoin).is_err());
            let stranger = secp256k1::SecretKey::from_slice(&[3u8; 32]).unwrap();
            assert!(matches!(sign_payout(&hex, &inputs, &address, &script, &stranger, Network::Bitcoin), Err(HodlError::Escrow(m)) if m.contains("isn't one of this escrow's three")));
            // Told a wrong amount for one input: nothing is signed.
            assert!(sign_payout(&hex, &[318_900, 50_001], &address, &script, &seller, Network::Bitcoin).is_err());
        }
    }

    #[test]
    fn a_payout_that_is_off_is_refused() {
        let inputs = [318_900u64];
        // A network fee that eats the trade.
        let (hex, address, script, seller) = prepared(1, &inputs, 150_000);
        assert!(matches!(sign_payout(&hex, &inputs, &address, &script, &seller, Network::Bitcoin), Err(HodlError::Escrow(m)) if m.contains("network fee")));
        // A normal one passes even when fees are high for a small escrow.
        let (hex, address, script, seller) = prepared(1, &inputs, 40_000);
        assert!(sign_payout(&hex, &inputs, &address, &script, &seller, Network::Bitcoin).is_ok());

        let (hex, address, script, seller) = prepared(1, &inputs, 412);
        let mut tx: Transaction = bitcoin::consensus::deserialize(&unhex(&hex).unwrap()).unwrap();
        // No signature from Hodl Hodl at all (two blanks).
        let items: Vec<Vec<u8>> = tx.input[0].witness.iter().map(|i| i.to_vec()).collect();
        let mut witness = Witness::new();
        witness.push([0u8; 0]);
        witness.push([0u8; 70]);
        witness.push([0u8; 70]);
        witness.push(&items[3]);
        tx.input[0].witness = witness;
        let blank = bitcoin::consensus::encode::serialize_hex(&tx);
        assert!(sign_payout(&blank, &inputs, &address, &script, &seller, Network::Bitcoin).is_err());
        // An input that isn't the escrow's (another script in the witness).
        let mut tx: Transaction = bitcoin::consensus::deserialize(&unhex(&hex).unwrap()).unwrap();
        let mut witness = Witness::new();
        witness.push([0u8; 0]);
        witness.push(&items[1]);
        witness.push(&items[2]);
        witness.push(unhex(DOC_RELEASE_SCRIPT).unwrap());
        tx.input[0].witness = witness;
        let other = bitcoin::consensus::encode::serialize_hex(&tx);
        assert!(sign_payout(&other, &inputs, &address, &script, &seller, Network::Bitcoin).is_err());
        // Locked until later.
        let mut tx: Transaction = bitcoin::consensus::deserialize(&unhex(&hex).unwrap()).unwrap();
        tx.lock_time = bitcoin::absolute::LockTime::from_height(2_000_000).unwrap();
        tx.input[0].sequence = bitcoin::Sequence::ENABLE_LOCKTIME_NO_RBF;
        assert!(sign_payout(&bitcoin::consensus::encode::serialize_hex(&tx), &inputs, &address, &script, &seller, Network::Bitcoin).is_err());
    }
}
