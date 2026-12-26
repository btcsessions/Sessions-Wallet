//! A RoboSats robot: the token it is made from, and everything a coordinator
//! derives or checks from that token. Read from RoboSats' own code (v0.8.9):
//!
//! * the token is 36 letters and digits;
//! * the coordinator is shown `base91(sha256(token))`, never the token;
//! * the robot's Nostr key is `sha256(sha512(token))`;
//! * its PGP key is locked with the token, named `RoboSats ID <hash>`, and
//!   must be dated at least 12 hours in the past or it is refused;
//! * every action carries a PGP clear-signed line, and the coordinator reads
//!   it by looking for the exact header `Hash: SHA512`.

use bitcoin::hashes::{hmac, sha256, sha512, Hash, HashEngine};
use bitcoin::hex::DisplayHex;
use pgp::composed::{
    ArmorOptions, CleartextSignedMessage, Deserializable, EncryptionCaps, KeyType, Message, MessageBuilder, SecretKeyParamsBuilder, SignedPublicKey,
    SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::{ecc_curve::ECCCurve, hash::HashAlgorithm, sym::SymmetricKeyAlgorithm};
use pgp::packet::{SignatureConfig, SignatureType, Subpacket, SubpacketData};
use pgp::types::{KeyDetails, Password, Timestamp};
use sessions_backup::keys::NostrKey;
use zeroize::Zeroizing;

use crate::{Error, Result};

/// How long a token is (RoboSats' own length).
pub const TOKEN_LEN: usize = 36;
const BASE62: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
/// A new key is dated this far back: coordinators refuse one newer than 12
/// hours, and RoboSats' own app dates its keys a day back.
const KEY_AGE_SECS: u64 = 24 * 3600;

/// basE91, as RoboSats' coordinators decode it.
pub fn base91(bytes: &[u8]) -> String {
    const TABLE: &[u8; 91] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%&()*+,./:;<=>?@[]^_`{|}~\"";
    let (mut b, mut n) = (0u32, 0u32);
    let mut out = String::new();
    for &byte in bytes {
        b |= (byte as u32) << n;
        n += 8;
        if n > 13 {
            let mut v = b & 8191;
            if v > 88 {
                b >>= 13;
                n -= 13;
            } else {
                v = b & 16383;
                b >>= 14;
                n -= 14;
            }
            out.push(TABLE[(v % 91) as usize] as char);
            out.push(TABLE[(v / 91) as usize] as char);
        }
    }
    if n > 0 {
        out.push(TABLE[(b % 91) as usize] as char);
        if n > 7 || b > 90 {
            out.push(TABLE[(b / 91) as usize] as char);
        }
    }
    out
}

/// Robot number `n` of this wallet: the same root and number always give the
/// same token, so a robot that was dropped can be made again.
pub fn token(root: &[u8], n: u32) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(TOKEN_LEN));
    let mut block = 0u32;
    while out.len() < TOKEN_LEN {
        let mut engine = hmac::HmacEngine::<sha512::Hash>::new(root);
        engine.input(format!("sessions-wallet robosats robot {n} block {block}").as_bytes());
        let bytes = Zeroizing::new(hmac::Hmac::<sha512::Hash>::from_engine(engine).to_byte_array());
        for &b in bytes.iter() {
            // 248 = 4 × 62: every letter equally likely.
            if b < 248 && out.len() < TOKEN_LEN {
                out.push(BASE62[(b % 62) as usize] as char);
            }
        }
        block += 1;
    }
    out
}

fn sha256_hex(input: &[u8]) -> String {
    sha256::Hash::hash(input).to_byte_array().to_lower_hex_string()
}

/// What stands for the token in every request.
pub fn token_b91(token: &str) -> String {
    base91(&sha256::Hash::hash(token.as_bytes()).to_byte_array())
}

/// The id a coordinator makes the robot's nickname and picture from.
pub fn hash_id(token: &str) -> String {
    sha256_hex(sha256_hex(token.as_bytes()).as_bytes())
}

/// The robot's Nostr key (its chat identity).
pub fn nostr_key(token: &str) -> Result<NostrKey> {
    let inner = Zeroizing::new(sha512::Hash::hash(token.as_bytes()).to_byte_array());
    let secret = Zeroizing::new(sha256::Hash::hash(&inner[..]).to_byte_array());
    NostrKey::from_secret_bytes(&secret).map_err(|e| Error::Key(e.to_string()))
}

/// A robot's PGP key pair, as text. The private half is locked with the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub public: String,
    pub private: String,
}

fn pgp_err(e: impl std::fmt::Display) -> Error {
    Error::Key(e.to_string())
}

/// A new key pair for the robot made from `token`.
pub fn generate_keys(token: &str, now: u64) -> Result<Keys> {
    let created = Timestamp::from_secs(now.saturating_sub(KEY_AGE_SECS).min(u32::MAX as u64) as u32);
    let mut sub = SubkeyParamsBuilder::default();
    sub.key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_sign(false)
        .can_encrypt(EncryptionCaps::All)
        .created_at(created)
        .passphrase(Some(token.into()));
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .can_encrypt(EncryptionCaps::None)
        .created_at(created)
        .primary_user_id(format!("RoboSats ID {}", hash_id(token)))
        .passphrase(Some(token.into()))
        .subkeys(vec![sub.build().map_err(pgp_err)?]);
    let key = params.build().map_err(pgp_err)?.generate(&mut rand10::rng()).map_err(pgp_err)?;
    Ok(Keys {
        public: SignedPublicKey::from(key.clone()).to_armored_string(ArmorOptions::default()).map_err(pgp_err)?,
        private: key.to_armored_string(ArmorOptions::default()).map_err(pgp_err)?,
    })
}

/// Line endings as a coordinator stores them. (Keys travel in a header with
/// every line break written as a backslash.)
pub fn from_header(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\\', "\n")
}

pub fn to_header(text: &str) -> String {
    text.replace("\r\n", "\n").trim().split('\n').collect::<Vec<_>>().join("\\")
}

fn secret(private: &str) -> Result<SignedSecretKey> {
    SignedSecretKey::from_string(private).map(|(k, _)| k).map_err(pgp_err)
}

fn public(key: &str) -> Result<SignedPublicKey> {
    SignedPublicKey::from_string(key).map(|(k, _)| k).map_err(pgp_err)
}

/// `text`, clear-signed by the robot with SHA-512: how an action, a payout
/// invoice or an address is handed to a coordinator.
pub fn clearsign(text: &str, private: &str, token: &str) -> Result<String> {
    let key = secret(private)?;
    let k = &key.primary_key;
    let mut config = SignatureConfig::v4(SignatureType::Text, k.algorithm(), HashAlgorithm::Sha512);
    config.hashed_subpackets = vec![
        Subpacket::regular(SubpacketData::SignatureCreationTime(Timestamp::now())).map_err(pgp_err)?,
        Subpacket::regular(SubpacketData::IssuerFingerprint(k.fingerprint())).map_err(pgp_err)?,
    ];
    config.unhashed_subpackets = vec![Subpacket::regular(SubpacketData::IssuerKeyId(k.legacy_key_id())).map_err(pgp_err)?];
    CleartextSignedMessage::new(text, config, k, &Password::from(token))
        .map_err(pgp_err)?
        .to_armored_string(ArmorOptions::default())
        .map_err(pgp_err)
}

/// The words of a clear-signed message, if `key` signed it.
pub fn verify_clearsigned(signed: &str, key: &str) -> Result<String> {
    let (msg, _) = CleartextSignedMessage::from_string(signed).map_err(pgp_err)?;
    msg.verify(&public(key)?.primary_key).map_err(pgp_err)?;
    Ok(msg.signed_text().replace("\r\n", "\n"))
}

/// A chat message for the coordinator's copy: readable by both robots,
/// signed by this one.
pub fn encrypt_chat(text: &str, own_public: &str, peer_public: &str, private: &str, token: &str) -> Result<String> {
    let key = secret(private)?;
    let mut rng = rand10::rng();
    let mut b = MessageBuilder::from_bytes("", text.as_bytes().to_vec()).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    for who in [own_public, peer_public] {
        let cert = public(who)?;
        let sub = cert.public_subkeys.iter().find(|s| s.algorithm().can_encrypt()).ok_or_else(|| Error::Key("a key that can't be written to".into()))?;
        b.encrypt_to_key(&mut rng, sub).map_err(pgp_err)?;
    }
    b.sign(&key.primary_key, Password::from(token), HashAlgorithm::Sha512);
    b.to_armored_string(&mut rng, ArmorOptions::default()).map_err(pgp_err)
}

/// A chat message from the coordinator's copy, and whether `signer` signed it.
pub fn decrypt_chat(message: &str, signer: &str, private: &str, token: &str) -> Result<(String, bool)> {
    let key = secret(private)?;
    let (msg, _) = Message::from_string(message).map_err(pgp_err)?;
    let mut plain = msg.decrypt(&Password::from(token), &key).map_err(pgp_err)?;
    if plain.is_compressed() {
        plain = plain.decompress().map_err(pgp_err)?;
    }
    let text = plain.as_data_string().map_err(pgp_err)?;
    let signed = public(signer).map(|k| plain.verify(&k.primary_key).is_ok()).unwrap_or(false);
    Ok((text, signed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RoboSats' own test robot (its coordinator tests): the token, what the
    /// coordinator is shown for it.
    const TOKEN: &str = "C2etfi7nPeUD7rCcwAOy4XoLvEAxbTRGSK6H";

    #[test]
    fn a_token_gives_what_robosats_itself_derives() {
        assert_eq!(token_b91(TOKEN), "Y#>]mLP@:Ka2/t_;no*:0GeGd}j2rSQ{}1qwZCED");
        // The Nostr key has no published example to check against: the rule
        // (SHA-256 of the SHA-512 of the token, both as raw bytes) is read
        // from RoboSats' `Slot.model.ts`. The same token always gives the same key.
        assert_eq!(nostr_key(TOKEN).unwrap().public_hex(), nostr_key(TOKEN).unwrap().public_hex());
        assert_ne!(nostr_key(TOKEN).unwrap().public_hex(), nostr_key("another").unwrap().public_hex());
        // 39 or 40 characters from the coordinator's own alphabet, or it is refused.
        let b91 = token_b91(&token(b"root", 7));
        assert!(b91.len() == 39 || b91.len() == 40, "{b91}");
    }

    #[test]
    fn robots_are_made_again_from_the_same_root_and_number() {
        let a = token(&[7u8; 64], 0);
        assert_eq!(a.len(), TOKEN_LEN);
        assert!(a.bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(*a, *token(&[7u8; 64], 0));
        assert_ne!(*a, *token(&[7u8; 64], 1));
        assert_ne!(*a, *token(&[8u8; 64], 0));
    }

    #[test]
    fn a_key_is_dated_a_day_back_named_for_the_robot_and_locked_with_the_token() {
        let now = 1_800_000_000;
        let keys = generate_keys(TOKEN, now).unwrap();
        assert!(keys.public.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n"), "{}", keys.public);
        let cert = public(&keys.public).unwrap();
        assert_eq!(cert.primary_key.created_at().as_secs() as u64, now - KEY_AGE_SECS);
        assert_eq!(cert.details.users[0].id.id(), format!("RoboSats ID {}", hash_id(TOKEN)).as_bytes());
        // The header form and back.
        assert!(!to_header(&keys.public).contains('\n'));
        assert_eq!(from_header(&to_header(&keys.public)), keys.public.trim());
        // Signing needs the token.
        assert!(clearsign("take:1:temple", &keys.private, "wrong").is_err());
    }

    #[test]
    fn an_action_is_signed_the_way_a_coordinator_reads_it() {
        let keys = generate_keys(TOKEN, 1_800_000_000).unwrap();
        let text = "lnbc1u1pexample\n- a line starting with a dash";
        let signed = clearsign(text, &keys.private, TOKEN).unwrap();
        // The coordinator splits on this exact header.
        let header = "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\n";
        assert!(signed.starts_with(header), "{signed}");
        let body = signed.split(header).nth(1).unwrap().split("-----BEGIN PGP SIGNATURE-----").next().unwrap();
        let read: String = body.replace("\r\n", "\n").split('\n').map(|l| l.strip_prefix("- ").unwrap_or(l)).collect::<Vec<_>>().join("\n");
        assert_eq!(read.trim(), text);
        assert_eq!(verify_clearsigned(&signed, &keys.public).unwrap().trim_end(), text);
        let other = generate_keys("another token", 1_800_000_000).unwrap();
        assert!(verify_clearsigned(&signed, &other.public).is_err());
    }

    #[test]
    fn a_chat_message_opens_for_both_robots_and_names_its_signer() {
        let me = generate_keys(TOKEN, 1_800_000_000).unwrap();
        let peer = generate_keys("peer token", 1_800_000_000).unwrap();
        let sealed = encrypt_chat("Send it to ben@example.com", &me.public, &peer.public, &me.private, TOKEN).unwrap();
        assert_eq!(decrypt_chat(&sealed, &me.public, &peer.private, "peer token").unwrap(), ("Send it to ben@example.com".to_string(), true));
        assert_eq!(decrypt_chat(&sealed, &me.public, &me.private, TOKEN).unwrap().0, "Send it to ben@example.com");
        // Signed by me, not by the peer.
        assert!(!decrypt_chat(&sealed, &peer.public, &peer.private, "peer token").unwrap().1);
    }

    /// With GnuPG on the machine (it is what coordinators run): it imports
    /// both halves of a key made here and accepts a signature made here.
    #[test]
    fn gnupg_takes_the_key_and_the_signature() {
        use std::process::Command;
        if Command::new("gpg").arg("--version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("sw-robosats-gpg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let keys = generate_keys(TOKEN, sessions_now()).unwrap();
        let signed = clearsign("confirm:42:temple", &keys.private, TOKEN).unwrap();
        for (name, text) in [("pub.asc", &keys.public), ("sec.asc", &keys.private), ("msg.asc", &signed)] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let gpg = |args: &[&str]| {
            let out = Command::new("gpg").arg("--homedir").arg(&dir).args(["--batch", "--pinentry-mode", "loopback", "--passphrase", TOKEN]).args(args).output().unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
        };
        let (ok, err) = gpg(&["--import", dir.join("pub.asc").to_str().unwrap()]);
        assert!(ok, "{err}");
        let (ok, err) = gpg(&["--import", dir.join("sec.asc").to_str().unwrap()]);
        assert!(ok, "{err}");
        let (ok, err) = gpg(&["--verify", dir.join("msg.asc").to_str().unwrap()]);
        assert!(ok && err.contains("Good signature"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sessions_now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    }
}
