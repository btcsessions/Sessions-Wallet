//! Labels on payments of accounts that aren't on-chain (Spending, ecash),
//! and a label typed on the Receive screen that waits for its payment.
//!
//! On-chain accounts keep their own labels (`rail_onchain::labels`: on
//! addresses, transactions and coins). The other accounts' payments have
//! only an id, so their labels are kept here, in the same place and shape:
//! the account's labels file (`Paths::labels`), a list of BIP329 records
//! `{"type": "tx", "ref": <payment id>, "label": …}`. The backup and the
//! sync between linked devices already carry that file for every account,
//! whatever its kind, and so do versions from before these labels existed.
//!
//! A label is only ever the user's own note: nothing here goes into an
//! invoice or anywhere a payer could see it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sessions_core::{AccountId, Direction, Error, Payment, Result, Sats};

use crate::config::write_atomic;

/// Longest label kept (as the label boxes allow).
pub const MAX_LABEL: usize = 80;
/// A label waits this long for its payment before it's dropped.
const WAIT_SECS: u64 = 48 * 3600;
/// Clocks differ: a payment stamped this much before the label was typed
/// can still be the one it was typed for.
const SKEW_SECS: u64 = 120;

fn storage(e: impl std::fmt::Display) -> Error {
    Error::Storage(format!("labels: {e}"))
}

/// Trimmed and cut to [`MAX_LABEL`]; `None` when empty.
pub fn clean(label: Option<String>) -> Option<String> {
    let l: String = label?.trim().chars().take(MAX_LABEL).collect();
    (!l.is_empty()).then_some(l)
}

/// A payment as the UI gets it: with the user's label, if it has one.
#[derive(Debug, Clone, Serialize)]
pub struct Labelled {
    #[serde(flatten)]
    pub payment: Payment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One account's payment labels, by payment id. Records of other kinds in
/// the file (there are none today) are kept as they are.
#[derive(Debug, Default)]
pub struct PayLabels {
    path: PathBuf,
    by_id: BTreeMap<String, String>,
    other: Vec<serde_json::Value>,
}

impl PayLabels {
    /// A missing file is an empty store. One that can't be read as a list
    /// is an error, so it's never overwritten blind.
    pub fn load(path: PathBuf) -> Result<Self> {
        let mut me = PayLabels {
            path,
            ..Default::default()
        };
        let bytes = match std::fs::read(&me.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(me),
            Err(e) => return Err(storage(e)),
        };
        let records: Vec<serde_json::Value> = serde_json::from_slice(&bytes).map_err(storage)?;
        for r in records {
            let label = clean(r.get("label").and_then(|l| l.as_str()).map(String::from));
            match (r.get("type").and_then(|t| t.as_str()), r.get("ref").and_then(|t| t.as_str()), label) {
                (Some("tx"), Some(id), Some(label)) => {
                    me.by_id.insert(id.to_string(), label);
                }
                (Some("tx"), _, _) => {}
                _ => me.other.push(r),
            }
        }
        Ok(me)
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.by_id.get(id).map(String::as_str)
    }

    /// Set, or with `None` / empty remove, the label of payment `id`.
    pub fn set(&mut self, id: &str, label: Option<String>) -> Result<()> {
        match clean(label) {
            Some(l) => self.by_id.insert(id.to_string(), l),
            None => self.by_id.remove(id),
        };
        self.save()
    }

    fn save(&self) -> Result<()> {
        let mut records = self.other.clone();
        records.extend(
            self.by_id
                .iter()
                .map(|(id, label)| serde_json::json!({ "type": "tx", "ref": id, "label": label })),
        );
        write_atomic(&self.path, &serde_json::to_vec_pretty(&records).map_err(storage)?)
    }
}

/// A label typed on the Receive screen, waiting for the payment it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub account: AccountId,
    pub label: String,
    /// The amount asked for, when the request named one.
    #[serde(default)]
    pub amount_sat: Option<Sats>,
    /// Unix seconds.
    pub since: u64,
}

/// The labels waiting on this device (`pending-labels.json`; not in the
/// backup: a request is shown, and usually paid, on the device that made it).
pub fn waiting(path: &Path) -> Vec<Waiting> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_waiting(path: &Path, list: &[Waiting]) -> Result<()> {
    write_atomic(path, &serde_json::to_vec(list).map_err(storage)?)
}

/// Label the next payment into `account` (one label waits per account: a
/// new one replaces it, an empty one clears it).
pub fn wait_for(path: &Path, account: &AccountId, label: Option<String>, amount_sat: Option<Sats>, now: u64) -> Result<()> {
    let mut list = waiting(path);
    list.retain(|w| &w.account != account && now.saturating_sub(w.since) < WAIT_SECS);
    if let Some(label) = clean(label) {
        list.push(Waiting {
            account: account.clone(),
            label,
            amount_sat,
            since: now,
        });
    }
    save_waiting(path, &list)
}

/// Give each waiting label to the payment it was typed for: the earliest
/// incoming payment into its account since it was typed, that has no label
/// yet, and that is for the amount asked (when the request named one).
/// `payments` is the account's activity, in any order. Returns the labels
/// to keep, as (payment id, label), and the list still waiting.
pub fn settle(waiting: &[Waiting], payments: &[Payment], labelled: &dyn Fn(&Payment) -> bool, now: u64) -> (Vec<(AccountId, String, String)>, Vec<Waiting>) {
    let mut found = Vec::new();
    let mut still = Vec::new();
    for w in waiting {
        let hit = payments
            .iter()
            .filter(|p| {
                p.account == w.account
                    && p.direction == Direction::Incoming
                    && p.timestamp + SKEW_SECS >= w.since
                    && w.amount_sat.is_none_or(|a| a == p.amount_sat)
                    && !labelled(p)
                    && !found.iter().any(|(_, id, _): &(AccountId, String, String)| id == &p.id)
            })
            .min_by_key(|p| p.timestamp);
        match hit {
            Some(p) => found.push((w.account.clone(), p.id.clone(), w.label.clone())),
            None if now.saturating_sub(w.since) < WAIT_SECS => still.push(w.clone()),
            None => {}
        }
    }
    (found, still)
}

/// `payments` with their labels, for the UI. Also the moment a label
/// waiting from the Receive screen finds its payment: it is saved on that
/// payment (and so backed up) and stops waiting. On-chain accounts label
/// their own payments (`Payment::description` is the label there); a label
/// waiting for one is handed to the account.
pub async fn labelled(state: &crate::state::AppState, payments: Vec<Payment>) -> Vec<Labelled> {
    use std::collections::{HashMap, HashSet};
    // "On-chain" here: every account that isn't Spending or ecash.
    let (wallet, onchain): (std::sync::Arc<sessions_core::Wallet>, HashSet<AccountId>) = {
        let guard = state.inner.lock().await;
        match guard.as_ref() {
            Some(u) => {
                let by_id: HashSet<&AccountId> = u
                    .config
                    .accounts
                    .iter()
                    .filter(|a| matches!(a, crate::config::AccountSpec::Spending { .. } | crate::config::AccountSpec::Ecash { .. }))
                    .map(|a| a.id())
                    .collect();
                let others = payments
                    .iter()
                    .map(|p| &p.account)
                    .chain(u.config.accounts.iter().map(|a| a.id()))
                    .filter(|id| !by_id.contains(id))
                    .cloned()
                    .collect();
                (u.wallet.clone(), others)
            }
            None => return payments.into_iter().map(|payment| Labelled { payment, label: None }).collect(),
        }
    };
    let mut stores: HashMap<AccountId, PayLabels> = HashMap::new();
    let pending_path = state.paths.pending_labels();
    let waiting_now = waiting(&pending_path);
    let accounts = payments
        .iter()
        .map(|p| &p.account)
        .chain(waiting_now.iter().map(|w| &w.account));
    for id in accounts {
        if onchain.contains(id) || stores.contains_key(id) {
            continue;
        }
        match PayLabels::load(state.paths.labels(id)) {
            Ok(s) => {
                stores.insert(id.clone(), s);
            }
            Err(e) => tracing::warn!("payment labels of {id}: {e}"),
        }
    }
    let mut onchain_found: HashMap<String, String> = HashMap::new();
    if !waiting_now.is_empty() {
        let has = |p: &Payment| {
            if onchain.contains(&p.account) {
                p.description.is_some()
            } else {
                stores.get(&p.account).is_none_or(|s| s.get(&p.id).is_some())
            }
        };
        let (found, still) = settle(&waiting_now, &payments, &has, crate::backup::now_secs());
        for (account, id, label) in &found {
            let saved = if onchain.contains(account) {
                onchain_found.insert(id.clone(), label.clone());
                wallet
                    .set_label(account, sessions_core::LabelKind::Tx, id, Some(label.clone()))
                    .await
            } else {
                match stores.get_mut(account) {
                    Some(s) => s.set(id, Some(label.clone())),
                    None => Ok(()),
                }
            };
            if let Err(e) = saved {
                tracing::warn!("couldn't keep a label: {e}");
            }
        }
        if still != waiting_now {
            if let Err(e) = save_waiting(&pending_path, &still) {
                tracing::warn!("labels waiting: {e}");
            }
        }
        if !found.is_empty() {
            state.backup.touch();
        }
    }
    payments
        .into_iter()
        .map(|mut payment| {
            let label = if onchain.contains(&payment.account) {
                if payment.description.is_none() {
                    payment.description = onchain_found.get(&payment.id).cloned();
                }
                None
            } else {
                stores
                    .get(&payment.account)
                    .and_then(|s| s.get(&payment.id))
                    .map(String::from)
            };
            Labelled { payment, label }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::{Method, PaymentStatus};

    fn pay(id: &str, account: &str, direction: Direction, amount: Sats, at: u64) -> Payment {
        Payment {
            id: id.into(),
            account: account.into(),
            direction,
            amount_sat: amount,
            fee_sat: 0,
            status: PaymentStatus::Complete,
            method: Method::Bolt11,
            timestamp: at,
            description: None,
            token: None,
        }
    }

    #[test]
    fn labels_are_kept_as_bip329_and_survive_reloading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("onchain").join("spending.labels.json");
        let mut l = PayLabels::load(path.clone()).unwrap();
        l.set("pay-1", Some("  Podcast sponsor, December  ".into())).unwrap();
        l.set("pay-2", Some("x".repeat(200))).unwrap();
        let on_disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(on_disk[0], serde_json::json!({ "type": "tx", "ref": "pay-1", "label": "Podcast sponsor, December" }));
        let mut l = PayLabels::load(path.clone()).unwrap();
        assert_eq!(l.get("pay-1"), Some("Podcast sponsor, December"));
        assert_eq!(l.get("pay-2").unwrap().chars().count(), MAX_LABEL);
        // Clearing removes the record.
        l.set("pay-1", Some("  ".into())).unwrap();
        l.set("pay-2", None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "[]");
        // A file that isn't a list is refused, not overwritten.
        std::fs::write(&path, b"{").unwrap();
        assert!(PayLabels::load(path).is_err());
    }

    #[test]
    fn a_label_typed_on_receive_goes_to_its_payment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending-labels.json");
        let spending: AccountId = "spending".into();
        wait_for(&path, &spending, Some("old".into()), None, 900).unwrap();
        wait_for(&path, &spending, Some("Rent from Dave".into()), Some(250_000), 1_000).unwrap();
        wait_for(&path, &"ecash-1".into(), Some("Coffee".into()), None, 1_000).unwrap();
        let w = waiting(&path);
        assert_eq!(w.len(), 2, "one per account: the newer replaces the older");

        let none = |_: &Payment| false;
        // Nothing has arrived: both keep waiting.
        let before = [pay("a", "spending", Direction::Incoming, 250_000, 500), pay("b", "spending", Direction::Outgoing, 250_000, 1_100)];
        let (found, still) = settle(&w, &before, &none, 1_200);
        assert!(found.is_empty() && still.len() == 2);

        // Another amount arrives first, then the rent; the ecash arrives too.
        let after = [
            pay("c", "spending", Direction::Incoming, 2_100, 1_050),
            pay("d", "spending", Direction::Incoming, 250_000, 1_300),
            pay("e", "spending", Direction::Incoming, 250_000, 1_400),
            pay("f", "ecash-1", Direction::Incoming, 5_000, 995),
        ];
        let (found, still) = settle(&w, &after, &none, 1_500);
        assert_eq!(
            found,
            vec![(spending.clone(), "d".to_string(), "Rent from Dave".to_string()), ("ecash-1".into(), "f".to_string(), "Coffee".to_string())]
        );
        assert!(still.is_empty());
        // A payment that already has a label is left alone.
        let (found, _) = settle(&w, &after, &|p: &Payment| p.id == "d", 1_500);
        assert_eq!(found[0].1, "e");
        // After two days without a payment the label is dropped.
        let (found, still) = settle(&w, &before, &none, 1_000 + WAIT_SECS + 1);
        assert!(found.is_empty() && still.is_empty());
        // An empty label clears the one waiting.
        wait_for(&path, &spending, Some(" ".into()), None, 1_600).unwrap();
        assert_eq!(waiting(&path).len(), 1);
    }
}
