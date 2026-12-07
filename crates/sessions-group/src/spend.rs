//! Payments from a finished group vault, worked out from the group's messages.
//!
//! Rules (every member's app applies the same ones, so they agree):
//!
//! * A spend is the first `Spend` with that id, for this vault, from someone
//!   who holds a key. Its sender is the proposer.
//! * A signature or a decline counts only from a key holder. Each holder has
//!   one standing answer: whichever of the two they sent last.
//! * Only the proposer cancels. A cancelled spend takes no more answers.
//! * Any key holder can report it sent; the first report stands.
//!
//! The PSBTs are carried as text: checking and combining signatures is the
//! app's job (it has the vault's keys), not this module's.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::msg::{Msg, WalletMsg};

/// A signature as a member sent it (a PSBT carrying theirs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Signed {
    pub by: String,
    pub psbt: String,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Declined {
    pub by: String,
    pub note: String,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendState {
    pub id: String,
    pub proposer: String,
    /// The PSBT as proposed (with the proposer's own signature, if any).
    pub psbt: String,
    pub note: String,
    pub created_at: u64,
    pub signatures: Vec<Signed>,
    pub declined: Vec<Declined>,
    pub cancelled: bool,
    /// The fee bump that replaced it, when it was cancelled for one.
    pub replacement: Option<String>,
    /// The transaction id, once someone sent it.
    pub broadcast: Option<String>,
}

impl SpendState {
    /// Still waiting on people: not cancelled, not sent.
    pub fn open(&self) -> bool {
        !self.cancelled && self.broadcast.is_none()
    }
}

/// The spends of the vault whose descriptor hash is `vault`, oldest first.
/// `holders` are the members with a key in it.
pub fn reduce(msgs: &[Msg], vault: &str, holders: &[String]) -> Vec<SpendState> {
    let holds = |who: &str| holders.iter().any(|h| h == who);
    let mut order: Vec<String> = Vec::new();
    let mut spends: BTreeMap<String, SpendState> = BTreeMap::new();
    let mut seen: std::collections::BTreeSet<&str> = Default::default();
    for m in msgs {
        if !seen.insert(m.id.as_str()) || !holds(&m.sender) {
            continue;
        }
        let Ok(w) = WalletMsg::parse(m.kind, &m.content) else {
            continue;
        };
        match w {
            WalletMsg::Spend(s) if s.vault == vault && !s.id.is_empty() && !spends.contains_key(&s.id) => {
                order.push(s.id.clone());
                spends.insert(
                    s.id.clone(),
                    SpendState {
                        id: s.id,
                        proposer: m.sender.clone(),
                        psbt: s.psbt,
                        note: s.note.chars().take(140).collect(),
                        created_at: m.created_at,
                        signatures: Vec::new(),
                        declined: Vec::new(),
                        cancelled: false,
                        replacement: None,
                        broadcast: None,
                    },
                );
            }
            WalletMsg::Signature(g) => {
                let Some(s) = spends.get_mut(&g.spend).filter(|s| s.open()) else {
                    continue;
                };
                s.declined.retain(|d| d.by != m.sender);
                s.signatures.retain(|x| x.by != m.sender);
                s.signatures.push(Signed {
                    by: m.sender.clone(),
                    psbt: g.psbt,
                    at: m.created_at,
                });
            }
            WalletMsg::Decline(d) => {
                let Some(s) = spends.get_mut(&d.spend).filter(|s| s.open()) else {
                    continue;
                };
                s.signatures.retain(|x| x.by != m.sender);
                s.declined.retain(|x| x.by != m.sender);
                s.declined.push(Declined {
                    by: m.sender.clone(),
                    note: d.note.chars().take(140).collect(),
                    at: m.created_at,
                });
            }
            WalletMsg::Cancel(c) => {
                let Some(s) = spends.get_mut(&c.spend).filter(|s| s.open()) else {
                    continue;
                };
                if s.proposer == m.sender {
                    s.cancelled = true;
                    s.replacement = c.replacement;
                }
            }
            WalletMsg::Broadcast(b) => {
                if let Some(s) = spends.get_mut(&b.spend).filter(|s| s.open()) {
                    s.broadcast = Some(b.txid);
                }
            }
            _ => {}
        }
    }
    order.into_iter().filter_map(|id| spends.remove(&id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::*;

    const A: &str = "aa";
    const B: &str = "bb";
    const C: &str = "cc";
    const OUT: &str = "ee";

    fn msg(n: usize, sender: &str, w: WalletMsg) -> Msg {
        Msg {
            id: format!("m{n}"),
            sender: sender.into(),
            kind: w.kind(),
            content: w.content(),
            created_at: n as u64,
        }
    }
    fn spend(id: &str, vault: &str) -> WalletMsg {
        WalletMsg::Spend(Spend {
            id: id.into(),
            vault: vault.into(),
            psbt: "psbt0".into(),
            note: "Roof".into(),
        })
    }
    fn sig(id: &str, psbt: &str) -> WalletMsg {
        WalletMsg::Signature(Signature {
            spend: id.into(),
            psbt: psbt.into(),
        })
    }
    fn holders() -> Vec<String> {
        vec![A.into(), B.into(), C.into()]
    }

    #[test]
    fn propose_sign_decline_and_send() {
        let msgs = vec![
            msg(1, A, spend("s1", "v")),
            msg(2, OUT, sig("s1", "x")),                       // not a holder
            msg(3, B, WalletMsg::Decline(Decline { spend: "s1".into(), note: "wait".into() })),
            msg(4, C, sig("s1", "psbtC")),
            msg(5, B, sig("s1", "psbtB")),                     // B changes their mind
            msg(6, A, spend("s1", "v")),                       // a resend changes nothing
            msg(7, A, spend("s2", "other-vault")),             // another vault's
            msg(8, C, WalletMsg::Broadcast(Broadcast { spend: "s1".into(), txid: "t1".into() })),
            msg(9, B, WalletMsg::Broadcast(Broadcast { spend: "s1".into(), txid: "t2".into() })),
        ];
        let s = reduce(&msgs, "v", &holders());
        assert_eq!(s.len(), 1);
        let s = &s[0];
        assert_eq!((s.proposer.as_str(), s.note.as_str(), s.created_at), (A, "Roof", 1));
        assert!(s.declined.is_empty());
        assert_eq!(s.signatures.iter().map(|x| x.by.as_str()).collect::<Vec<_>>(), [C, B]);
        assert_eq!(s.broadcast.as_deref(), Some("t1"));
        assert!(!s.open());
    }

    #[test]
    fn only_the_proposer_cancels_and_a_cancelled_spend_is_closed() {
        let msgs = vec![
            msg(1, A, spend("s1", "v")),
            msg(2, B, WalletMsg::Cancel(Cancel { spend: "s1".into(), replacement: None })),
            msg(3, B, sig("s1", "psbtB")),
        ];
        let s = reduce(&msgs, "v", &holders());
        assert!(s[0].open() && s[0].signatures.len() == 1);

        let mut msgs = msgs;
        msgs.push(msg(4, A, WalletMsg::Cancel(Cancel { spend: "s1".into(), replacement: Some("s9".into()) })));
        msgs.push(msg(5, C, sig("s1", "psbtC")));
        msgs.push(msg(6, C, WalletMsg::Broadcast(Broadcast { spend: "s1".into(), txid: "t".into() })));
        let s = reduce(&msgs, "v", &holders());
        assert!(s[0].cancelled && s[0].replacement.as_deref() == Some("s9"));
        assert_eq!(s[0].signatures.len(), 1);
        assert!(s[0].broadcast.is_none());
    }

    #[test]
    fn a_decline_after_signing_withdraws_the_answer_shown() {
        let msgs = vec![
            msg(1, A, spend("s1", "v")),
            msg(2, B, sig("s1", "psbtB")),
            msg(3, B, WalletMsg::Decline(Decline { spend: "s1".into(), note: String::new() })),
        ];
        let s = reduce(&msgs, "v", &holders());
        assert!(s[0].signatures.is_empty());
        assert_eq!(s[0].declined[0].by, B);
    }
}
