//! One recovery phrase for everything.
//!
//! * On-chain accounts use the master phrase directly (BIP84/86/48), so the
//!   phrase restores in Sparrow, Nunchuk, etc.
//! * Spark and ecash each get their **own BIP85 child phrase**, so a bug or
//!   leak in one SDK can never expose on-chain keys, while the single master
//!   phrase still recovers every account.
//!
//! At rest the phrase is encrypted with XChaCha20-Poly1305 under a key
//! stretched from the user's passcode with Argon2id. Where the platform has
//! a hardware key store (Android Keystore), the key also mixes in a random
//! device secret that only that store can unwrap (vault version 2), so a
//! copy of the vault file can't be brute-forced off the device.

use std::str::FromStr;

use argon2::{Algorithm, Argon2, Params, Version};
use bip39::{Language, Mnemonic};
use bitcoin::bip32::{DerivationPath, Xpriv};
use bitcoin::hashes::{hmac, sha512, Hash, HashEngine};
use bitcoin::secp256k1::Secp256k1;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::types::Network;
use crate::{Error, Result};

/// BIP85 child indices. Never change these once shipped.
pub mod child {
    pub const SPARK: u32 = 0;
    pub const ECASH: u32 = 1;
    pub const SWAPS: u32 = 2;
    /// The Liquid account's own phrase.
    pub const LIQUID: u32 = 3;
}

pub struct Seed {
    mnemonic: Mnemonic,
}

impl Seed {
    pub fn generate(words: usize) -> Result<Self> {
        let mnemonic = Mnemonic::generate_in(Language::English, words)
            .map_err(|e| Error::InvalidMnemonic(e.to_string()))?;
        Ok(Self { mnemonic })
    }

    pub fn from_phrase(phrase: &str) -> Result<Self> {
        let normalised = phrase
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalised)
            .map_err(|e| Error::InvalidMnemonic(e.to_string()))?;
        Ok(Self { mnemonic })
    }

    /// The phrase for this BIP39 entropy (16 bytes: 12 words, 32: 24).
    /// Passkey wallets derive their entropy from the passkey.
    pub fn from_entropy(entropy: &[u8]) -> Result<Self> {
        let mnemonic = Mnemonic::from_entropy_in(Language::English, entropy)
            .map_err(|e| Error::InvalidMnemonic(e.to_string()))?;
        Ok(Self { mnemonic })
    }

    pub fn phrase(&self) -> Zeroizing<String> {
        Zeroizing::new(self.mnemonic.to_string())
    }

    pub fn word_count(&self) -> usize {
        self.mnemonic.word_count()
    }

    pub fn master_xpriv(&self, network: Network) -> Result<Xpriv> {
        let seed = Zeroizing::new(self.mnemonic.to_seed(""));
        Xpriv::new_master(network.to_bitcoin(), &seed[..]).map_err(|e| Error::Crypto(e.to_string()))
    }

    pub fn fingerprint(&self) -> Result<String> {
        let xprv = self.master_xpriv(Network::Bitcoin)?;
        Ok(xprv.fingerprint(&Secp256k1::new()).to_string())
    }

    /// BIP85 child mnemonic (application 39, English, 12 words).
    pub fn bip85_child(&self, index: u32) -> Result<Seed> {
        bip85_from_master(&self.master_xpriv(Network::Bitcoin)?, index)
    }
}

/// Sessions Signer: the most signers one wallet can hold keys for.
pub const MAX_SIGNER: u32 = 999;

impl Seed {
    /// The unlock code for Sessions Signer number `signer` (0 for the first):
    /// the text of the QR that signer scans to save a wallet on its card, and
    /// later to open it again.
    ///
    /// `SESSIONS-UNLOCK:1:<signer>:<64 hex>:<8 hex check>`
    ///
    /// The key is standard BIP85, the "hex" application, 32 bytes, index =
    /// signer number (`m/83696968'/128169'/32'/<signer>'`), so any BIP85 tool
    /// can remake it from the recovery phrase. This is a separate index space
    /// from the 12-word children in [`child`]. The check is the first 8 hex
    /// characters of the SHA-256 of everything before the last colon.
    ///
    /// **Never change any of this once shipped**: every saved signer depends
    /// on it. The signer firmware's `models/unlock_code.py` is the other half
    /// and its tests pin the same values as ours.
    pub fn signer_unlock_code(&self, signer: u32) -> Result<Zeroizing<String>> {
        if signer > MAX_SIGNER {
            return Err(Error::Crypto("signer number out of range".into()));
        }
        let key = bip85_hex(&self.master_xpriv(Network::Bitcoin)?, 32, signer)?;
        let mut body = Zeroizing::new(format!("SESSIONS-UNLOCK:1:{signer}:"));
        for b in key.iter() {
            body.push_str(&format!("{b:02X}"));
        }
        let check = bitcoin::hashes::sha256::Hash::hash(body.as_bytes()).to_byte_array();
        let mut code = Zeroizing::new(String::with_capacity(body.len() + 9));
        code.push_str(&body);
        code.push(':');
        for b in &check[..4] {
            code.push_str(&format!("{b:02X}"));
        }
        Ok(code)
    }
}

/// BIP85 "hex" application (128169'): `bytes` (16 to 64) of entropy at `index`.
fn bip85_hex(master: &Xpriv, bytes: usize, index: u32) -> Result<Zeroizing<Vec<u8>>> {
    if !(16..=64).contains(&bytes) {
        return Err(Error::Crypto("BIP85 hex is 16 to 64 bytes".into()));
    }
    let secp = Secp256k1::new();
    let path = DerivationPath::from_str(&format!("m/83696968'/128169'/{bytes}'/{index}'"))
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let derived = master
        .derive_priv(&secp, &path)
        .map_err(|e| Error::Crypto(e.to_string()))?;

    let mut engine = hmac::HmacEngine::<sha512::Hash>::new(b"bip-entropy-from-k");
    engine.input(&derived.private_key.secret_bytes());
    let mut entropy = hmac::Hmac::<sha512::Hash>::from_engine(engine).to_byte_array();
    let out = Zeroizing::new(entropy[..bytes].to_vec());
    entropy.zeroize();
    Ok(out)
}

fn bip85_from_master(master: &Xpriv, index: u32) -> Result<Seed> {
    let words = 12u32;
    let secp = Secp256k1::new();
    let path = DerivationPath::from_str(&format!("m/83696968'/39'/0'/{words}'/{index}'"))
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let derived = master
        .derive_priv(&secp, &path)
        .map_err(|e| Error::Crypto(e.to_string()))?;

    let mut engine = hmac::HmacEngine::<sha512::Hash>::new(b"bip-entropy-from-k");
    engine.input(&derived.private_key.secret_bytes());
    let mut entropy = hmac::Hmac::<sha512::Hash>::from_engine(engine).to_byte_array();

    let mnemonic = Mnemonic::from_entropy_in(Language::English, &entropy[..16])
        .map_err(|e| Error::Crypto(e.to_string()));
    entropy.zeroize();
    Ok(Seed {
        mnemonic: mnemonic?,
    })
}

/// Encrypted phrase as stored on disk / in the OS keychain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vault {
    pub version: u8,
    pub kdf: KdfParams,
    #[serde(with = "hex_bytes")]
    pub salt: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub nonce: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub ciphertext: Vec<u8>,
    /// Version 2: the device secret, wrapped by the platform key store.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "opt_hex_bytes")]
    pub device: Option<Vec<u8>>,
}

/// A random secret held by the platform's key store, mixed into the vault key.
pub struct DeviceSecret {
    /// The secret itself (in memory only).
    pub secret: Zeroizing<[u8; 32]>,
    /// As the key store wrapped it: what's saved in the vault.
    pub wrapped: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// 64 MiB / 3 passes: ~0.5s on a recent phone.
    fn default() -> Self {
        Self {
            m_cost_kib: 64 * 1024,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

impl Vault {
    pub fn seal(seed: &Seed, passcode: &str, kdf: KdfParams) -> Result<Vault> {
        Self::seal_with(seed, passcode, kdf, None)
    }

    /// Seal, mixing in `device` when the platform has a key store.
    pub fn seal_with(seed: &Seed, passcode: &str, kdf: KdfParams, device: Option<&DeviceSecret>) -> Result<Vault> {
        let mut salt = vec![0u8; 16];
        let mut nonce = vec![0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        rand::rngs::OsRng.fill_bytes(&mut nonce);

        let key = derive_key(passcode, &salt, kdf, device.map(|d| &*d.secret))?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key[..])
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let phrase = seed.phrase();
        let ciphertext = cipher
            .encrypt(XNonce::from_slice(&nonce), phrase.as_bytes())
            .map_err(|e| Error::Crypto(e.to_string()))?;

        Ok(Vault {
            version: if device.is_some() { 2 } else { 1 },
            kdf,
            salt,
            nonce,
            ciphertext,
            device: device.map(|d| d.wrapped.clone()),
        })
    }

    pub fn open(&self, passcode: &str) -> Result<Seed> {
        self.open_with(passcode, None)
    }

    /// Open; a version 2 vault needs its device secret (unwrapped by the
    /// key store from [`Vault::device`]).
    pub fn open_with(&self, passcode: &str, device: Option<&[u8; 32]>) -> Result<Seed> {
        if self.device.is_some() && device.is_none() {
            return Err(Error::Crypto("this wallet's device key isn't available".into()));
        }
        let key = derive_key(passcode, &self.salt, self.kdf, device)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key[..])
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(XNonce::from_slice(&self.nonce), self.ciphertext.as_ref())
                .map_err(|_| Error::WrongPasscode)?,
        );
        let phrase = std::str::from_utf8(&plain).map_err(|e| Error::Crypto(e.to_string()))?;
        Seed::from_phrase(phrase)
    }
}

fn derive_key(passcode: &str, salt: &[u8], kdf: KdfParams, device: Option<&[u8; 32]>) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(kdf.m_cost_kib, kdf.t_cost, kdf.p_cost, Some(32))
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passcode.as_bytes(), salt, &mut key[..])
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let Some(device) = device else { return Ok(key) };
    // HMAC-SHA256 keyed by the device secret over the stretched passcode.
    let mut e = hmac::HmacEngine::<bitcoin::hashes::sha256::Hash>::new(&device[..]);
    e.input(b"sessions-vault/v2");
    e.input(&key[..]);
    let mixed = hmac::Hmac::<bitcoin::hashes::sha256::Hash>::from_engine(e).to_byte_array();
    key.copy_from_slice(&mixed);
    Ok(key)
}

/// A fresh device secret (the key store wraps it).
pub fn new_device_secret() -> Zeroizing<[u8; 32]> {
    let mut s = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng.fill_bytes(&mut s[..]);
    s
}

mod opt_hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(b) => super::hex_bytes::serialize(b, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        match Option::<String>::deserialize(d)? {
            None => Ok(None),
            Some(s) => super::hex_bytes::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(&s)).map(Some),
        }
    }
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() % 2 != 0 {
            return Err(serde::de::Error::custom("odd hex length"));
        }
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(serde::de::Error::custom))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn fast() -> KdfParams {
        KdfParams {
            m_cost_kib: 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    #[test]
    fn vault_round_trip_and_wrong_passcode() {
        let seed = Seed::from_phrase(ABANDON).unwrap();
        let vault = Vault::seal(&seed, "123456", fast()).unwrap();
        let json = serde_json::to_string(&vault).unwrap();
        let vault: Vault = serde_json::from_str(&json).unwrap();
        assert_eq!(vault.open("123456").unwrap().phrase().as_str(), ABANDON);
        assert!(matches!(vault.open("000000"), Err(Error::WrongPasscode)));
    }

    #[test]
    fn device_bound_vault_needs_the_device_secret() {
        let seed = Seed::from_phrase(ABANDON).unwrap();
        let secret = new_device_secret();
        let dev = DeviceSecret { secret: secret.clone(), wrapped: vec![1, 2, 3] };
        let vault = Vault::seal_with(&seed, "123456", fast(), Some(&dev)).unwrap();
        assert_eq!(vault.version, 2);
        let vault: Vault = serde_json::from_str(&serde_json::to_string(&vault).unwrap()).unwrap();
        assert_eq!(vault.device.as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(vault.open_with("123456", Some(&secret)).unwrap().phrase().as_str(), ABANDON);
        // Right passcode, no device secret (a copied file): nothing.
        assert!(vault.open("123456").is_err());
        assert!(vault.open_with("123456", Some(&[7u8; 32])).is_err());
        // Old vaults still open.
        let v1: Vault = serde_json::from_str(&serde_json::to_string(&Vault::seal(&seed, "123456", fast()).unwrap()).unwrap()).unwrap();
        assert!(v1.device.is_none());
        assert_eq!(v1.open("123456").unwrap().phrase().as_str(), ABANDON);
    }

    #[test]
    fn phrase_is_normalised() {
        let messy = format!("  {}  ", ABANDON.to_uppercase().replace(' ', "   "));
        assert_eq!(
            Seed::from_phrase(&messy).unwrap().phrase().as_str(),
            ABANDON
        );
    }

    /// Official BIP85 test vector (BIP39, English, 12 words, index 0).
    #[test]
    fn bip85_vector() {
        // Master key from the BIP85 spec test vectors.
        let xprv = Xpriv::from_str(
            "xprv9s21ZrQH143K2LBWUUQRFXhucrQqBpKdRRxNVq2zBqsx8HVqFk2uYo8kmbaLLHRdqtQpUm98uKfu3vca1LqdGhUtyoFnCNkfmXRyPXLjbKb",
        )
        .unwrap();
        let m = bip85_from_master(&xprv, 0).unwrap();
        assert_eq!(
            m.phrase().as_str(),
            "girl mad pet galaxy egg matter matrix prison refuse sense ordinary nose"
        );
    }

    /// Official BIP85 test vector (hex application, 64 bytes, index 0).
    #[test]
    fn bip85_hex_vector() {
        let xprv = Xpriv::from_str(
            "xprv9s21ZrQH143K2LBWUUQRFXhucrQqBpKdRRxNVq2zBqsx8HVqFk2uYo8kmbaLLHRdqtQpUm98uKfu3vca1LqdGhUtyoFnCNkfmXRyPXLjbKb",
        )
        .unwrap();
        let hex: String = bip85_hex(&xprv, 64, 0).unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "492db4698cf3b73a5a24998aa3e9d7fa96275d85724a91e71aa2d645442f878555d078fd1f1f67e368976f04137b1f7a0d19232136ca50c44614af72b5582a5c"
        );
        assert!(bip85_hex(&xprv, 15, 0).is_err() && bip85_hex(&xprv, 65, 0).is_err());
    }

    /// Pinned against the Sessions Signer firmware (its `tests/test_unlock_code.py`
    /// and `sessions/os/target_selftest.py` hold the same values). If this test
    /// ever needs changing, saved signers stop opening: don't.
    #[test]
    fn signer_unlock_code_is_pinned() {
        let zoo = Seed::from_phrase("zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong").unwrap();
        assert_eq!(
            zoo.signer_unlock_code(0).unwrap().as_str(),
            "SESSIONS-UNLOCK:1:0:C8E13C54DFEBEA496B2F3BCDE9D92FC548119EC977037BA200294B7BE6AC83D3:89E2D03C"
        );
        let abandon = Seed::from_phrase(ABANDON).unwrap();
        let key = |n: u32| abandon.signer_unlock_code(n).unwrap().split(':').nth(3).unwrap().to_lowercase();
        assert_eq!(key(0), "e477d4694160a384b28ee2f72b54edcf0822fd6e1ee1780447455cdbed8f8c45");
        assert_eq!(key(1), "1cbcb9200cc786c83bc6307b112d113fb1f8426ca52aa1acdad4bb8b29a52169");
    }

    #[test]
    fn signer_unlock_codes_differ_per_signer_and_stay_in_range() {
        let seed = Seed::from_phrase(ABANDON).unwrap();
        let a = seed.signer_unlock_code(0).unwrap();
        let b = seed.signer_unlock_code(1).unwrap();
        assert_ne!(*a, *b);
        assert_eq!(*a, *seed.signer_unlock_code(0).unwrap());
        // Only characters a QR stores compactly, in five parts
        assert!(a.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ':' || c == '-'));
        assert_eq!(a.split(':').count(), 5);
        assert!(seed.signer_unlock_code(MAX_SIGNER).is_ok());
        assert!(seed.signer_unlock_code(MAX_SIGNER + 1).is_err());
        // The signer's key is not one of the wallet's 12-word children
        let spark = seed.bip85_child(child::SPARK).unwrap().phrase().to_string();
        assert!(!a.contains(&spark));
    }

    #[test]
    fn children_differ_and_are_deterministic() {
        let seed = Seed::from_phrase(ABANDON).unwrap();
        let a = seed.bip85_child(child::SPARK).unwrap().phrase();
        let b = seed.bip85_child(child::ECASH).unwrap().phrase();
        assert_ne!(*a, *b);
        assert_eq!(*a, *seed.bip85_child(child::SPARK).unwrap().phrase());
    }
}
