//! Wallet messages inside a vault group.
//!
//! Each is a custom event kind (outside the kinds Marmot reserves) with JSON
//! content. Chat uses Marmot's own chat messages. Every message carries ids
//! so receiving it twice (a resend after a fork, a retry) changes nothing.

use serde::{Deserialize, Serialize};
use sessions_core::{Error, Result};

pub const KIND_VAULT_PROPOSAL: u16 = 4601;
pub const KIND_KEY: u16 = 4602;
pub const KIND_FINALIZE: u16 = 4603;
pub const KIND_CONFIRM: u16 = 4604;
pub const KIND_SPEND: u16 = 4605;
pub const KIND_SIGNATURE: u16 = 4606;
pub const KIND_CANCEL: u16 = 4607;
pub const KIND_BROADCAST: u16 = 4608;
/// "This is me": a member's name, sent on joining.
pub const KIND_HELLO: u16 = 4609;

/// "Not from me": a member turns a spend down (since 0.1.76; older apps
/// don't read this kind).
pub const KIND_DECLINE: u16 = 4610;

/// The proposal of an inheritance vault (since 0.1.98). Its own kind, so an
/// older app (which can't build that vault) sees no proposal at all rather
/// than mistaking it for a plain 2-of-3.
pub const KIND_INHERIT_PROPOSAL: u16 = 4611;

/// The heir's app reports that its backup test passed (since 0.1.98).
pub const KIND_KEY_CHECK: u16 = 4612;

pub const WALLET_KINDS: [u16; 12] = [
    KIND_VAULT_PROPOSAL,
    KIND_KEY,
    KIND_FINALIZE,
    KIND_CONFIRM,
    KIND_SPEND,
    KIND_SIGNATURE,
    KIND_CANCEL,
    KIND_BROADCAST,
    KIND_HELLO,
    KIND_DECLINE,
    KIND_INHERIT_PROPOSAL,
    KIND_KEY_CHECK,
];

/// Protocol version in every message.
pub const VERSION: u8 = 1;

/// A message as it came out of the group: the sender is authenticated by
/// the group (their wallet's Nostr public key, hex).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Msg {
    pub id: String,
    pub sender: String,
    pub kind: u16,
    pub content: String,
    pub created_at: u64,
}

/// One slot of a proposed vault: whose key goes there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    /// The member who fills it (wallet public key, hex).
    pub holder: String,
    /// Shown to everyone: "Ben's Coldcard", "Mom".
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultProposal {
    pub id: String,
    pub name: String,
    pub threshold: u8,
    pub slots: Vec<Slot>,
    /// "bitcoin", "testnet", "signet", "regtest".
    pub network: String,
    /// An inheritance vault: the timer in blocks. The slots are then, in
    /// order, the owner's phone, the owner's hardware wallet and the heir.
    /// Absent for every ordinary vault (and in every message before 0.1.98).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<u16>,
}

/// "My backup test passed": sent by the heir's app after it has opened its
/// saved backup and found the wallet's own phrase in it. It is that app's
/// word, not a proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    /// Which vault (its descriptor hash).
    pub vault: String,
    /// "passkey" or "phrase": how the backup was opened.
    #[serde(default)]
    pub method: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySubmission {
    pub proposal: String,
    pub slot: usize,
    /// `[fingerprint/48h/0h/0h/2h]xpub…`.
    pub key: String,
    /// "Coldcard Q", "This phone"…
    #[serde(default)]
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finalize {
    pub proposal: String,
    /// Receive descriptor, with checksum.
    pub descriptor: String,
    /// [`crate::setup::descriptor_hash`] of it.
    pub hash: String,
}

/// "I checked address #0 on my own device and it matches."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirm {
    pub proposal: String,
    pub hash: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    pub id: String,
    /// Which vault (its descriptor hash).
    pub vault: String,
    /// Base64 PSBT, unsigned or partly signed.
    pub psbt: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub spend: String,
    /// Base64 PSBT carrying the sender's signatures.
    pub psbt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cancel {
    pub spend: String,
    /// The fee bump that replaces it, when there is one.
    #[serde(default)]
    pub replacement: Option<String>,
}

/// A member won't sign this spend. A later signature from them takes it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decline {
    pub spend: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Broadcast {
    pub spend: String,
    pub txid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalletMsg {
    Hello(Hello),
    Proposal(VaultProposal),
    Key(KeySubmission),
    Finalize(Finalize),
    Confirm(Confirm),
    Spend(Spend),
    Signature(Signature),
    Cancel(Cancel),
    Broadcast(Broadcast),
    Decline(Decline),
    KeyCheck(KeyCheck),
}

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    v: u8,
    #[serde(flatten)]
    body: T,
}

fn enc<T: Serialize>(body: &T) -> String {
    serde_json::to_string(&Envelope { v: VERSION, body }).expect("serializable")
}

fn dec<T: for<'de> Deserialize<'de>>(content: &str) -> Result<T> {
    let e: Envelope<T> = serde_json::from_str(content)
        .map_err(|e| Error::Invalid(format!("unreadable wallet message: {e}")))?;
    if e.v != VERSION {
        return Err(Error::Invalid(format!(
            "wallet message version {} (update the app)",
            e.v
        )));
    }
    Ok(e.body)
}

impl WalletMsg {
    pub fn kind(&self) -> u16 {
        match self {
            WalletMsg::Hello(_) => KIND_HELLO,
            WalletMsg::Proposal(p) if p.timer.is_some() => KIND_INHERIT_PROPOSAL,
            WalletMsg::Proposal(_) => KIND_VAULT_PROPOSAL,
            WalletMsg::KeyCheck(_) => KIND_KEY_CHECK,
            WalletMsg::Key(_) => KIND_KEY,
            WalletMsg::Finalize(_) => KIND_FINALIZE,
            WalletMsg::Confirm(_) => KIND_CONFIRM,
            WalletMsg::Spend(_) => KIND_SPEND,
            WalletMsg::Signature(_) => KIND_SIGNATURE,
            WalletMsg::Cancel(_) => KIND_CANCEL,
            WalletMsg::Broadcast(_) => KIND_BROADCAST,
            WalletMsg::Decline(_) => KIND_DECLINE,
        }
    }

    /// The event content.
    pub fn content(&self) -> String {
        match self {
            WalletMsg::Hello(b) => enc(b),
            WalletMsg::Proposal(b) => enc(b),
            WalletMsg::Key(b) => enc(b),
            WalletMsg::Finalize(b) => enc(b),
            WalletMsg::Confirm(b) => enc(b),
            WalletMsg::Spend(b) => enc(b),
            WalletMsg::Signature(b) => enc(b),
            WalletMsg::Cancel(b) => enc(b),
            WalletMsg::Broadcast(b) => enc(b),
            WalletMsg::Decline(b) => enc(b),
            WalletMsg::KeyCheck(b) => enc(b),
        }
    }

    pub fn parse(kind: u16, content: &str) -> Result<Self> {
        Ok(match kind {
            KIND_HELLO => WalletMsg::Hello(dec(content)?),
            // A plain proposal never carries a timer, and an inheritance
            // proposal always does: neither kind can pass for the other.
            KIND_VAULT_PROPOSAL => {
                let p: VaultProposal = dec(content)?;
                if p.timer.is_some() {
                    return Err(Error::Invalid("a plain vault proposal with a timer".into()));
                }
                WalletMsg::Proposal(p)
            }
            KIND_INHERIT_PROPOSAL => {
                let p: VaultProposal = dec(content)?;
                if p.timer.is_none() {
                    return Err(Error::Invalid("an inheritance proposal without a timer".into()));
                }
                WalletMsg::Proposal(p)
            }
            KIND_KEY_CHECK => WalletMsg::KeyCheck(dec(content)?),
            KIND_KEY => WalletMsg::Key(dec(content)?),
            KIND_FINALIZE => WalletMsg::Finalize(dec(content)?),
            KIND_CONFIRM => WalletMsg::Confirm(dec(content)?),
            KIND_SPEND => WalletMsg::Spend(dec(content)?),
            KIND_SIGNATURE => WalletMsg::Signature(dec(content)?),
            KIND_CANCEL => WalletMsg::Cancel(dec(content)?),
            KIND_BROADCAST => WalletMsg::Broadcast(dec(content)?),
            KIND_DECLINE => WalletMsg::Decline(dec(content)?),
            k => return Err(Error::Invalid(format!("not a wallet message kind: {k}"))),
        })
    }
}

/// A fresh random id (16 bytes, hex).
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_version() {
        let m = WalletMsg::Confirm(Confirm {
            proposal: "p".into(),
            hash: "h".into(),
            address: "bc1q".into(),
        });
        let c = m.content();
        assert!(c.contains("\"v\":1"));
        assert_eq!(WalletMsg::parse(m.kind(), &c).unwrap(), m);
        let future = c.replace("\"v\":1", "\"v\":9");
        assert!(WalletMsg::parse(KIND_CONFIRM, &future).is_err());
        assert!(WalletMsg::parse(9, &c).is_err());
    }

    #[test]
    fn an_inheritance_proposal_travels_as_its_own_kind() {
        let slot = |h: &str| Slot { holder: h.repeat(64), label: "k".into() };
        let mut p = VaultProposal {
            id: "p".into(),
            name: "Family".into(),
            threshold: 2,
            slots: vec![slot("a"), slot("a"), slot("b")],
            network: "bitcoin".into(),
            timer: Some(52_560),
        };
        let m = WalletMsg::Proposal(p.clone());
        assert_eq!(m.kind(), KIND_INHERIT_PROPOSAL);
        assert_eq!(WalletMsg::parse(KIND_INHERIT_PROPOSAL, &m.content()).unwrap(), m);
        // Passed off as a plain proposal, it is refused: an app that reads
        // the plain kind never builds a 2-of-3 out of it.
        assert!(WalletMsg::parse(KIND_VAULT_PROPOSAL, &m.content()).is_err());
        // A plain proposal is exactly what it was before: no new field in it.
        p.timer = None;
        let plain = WalletMsg::Proposal(p);
        assert_eq!(plain.kind(), KIND_VAULT_PROPOSAL);
        assert!(!plain.content().contains("timer"));
        assert!(WalletMsg::parse(KIND_INHERIT_PROPOSAL, &plain.content()).is_err());
        assert!(WALLET_KINDS.contains(&KIND_INHERIT_PROPOSAL) && WALLET_KINDS.contains(&KIND_KEY_CHECK));
        let k = WalletMsg::KeyCheck(KeyCheck { vault: "h".into(), method: "passkey".into() });
        assert_eq!(WalletMsg::parse(k.kind(), &k.content()).unwrap(), k);
    }
}
