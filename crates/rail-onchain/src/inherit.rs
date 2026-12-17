//! Inheritance vaults: the timer, the heir's claim and the owner's reset.
//!
//! The vault's descriptor has two ways to spend (see
//! `multisig::Policy::Decaying`): any two of the three keys at any time,
//! or the heir's key alone once a coin has been in the chain for `blocks`
//! blocks. The timer is per coin (`older`, BIP68/112) and starts when the
//! coin confirms, so every deposit and every piece of change has its own.
//!
//! Three things the wallet must do itself, because BDK won't:
//!
//! * **Say which way a spend goes.** BDK can't choose between the two
//!   branches; every transaction built from the vault names one, for both
//!   the receive and the change descriptor ([`paths`]).
//! * **Check a coin's age.** BDK will happily build and finalize the heir's
//!   spend of a coin that is too young; the network would refuse it. The
//!   claim here only ever takes coins that are old enough *now*.
//! * **Sign with rust-bitcoin's `psbt.sign`** (what the account does
//!   already), not BDK's `Wallet::sign`, which signs only one of the
//!   heir's two key positions.

use std::collections::BTreeMap;

use bdk_wallet::bitcoin::{Address, FeeRate, OutPoint};
use bdk_wallet::chain::ChainPosition;
use bdk_wallet::descriptor::policy::SatisfiableItem;
use bdk_wallet::{KeychainKind, Wallet};
use serde::Serialize;
use sessions_core::{Error, Result};

use crate::err;

/// Which of the vault's two ways to spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Two of the three keys.
    Everyday,
    /// The heir's key alone, for coins old enough.
    HeirAlone,
}

/// For each of the wallet's two descriptors that offers a choice of ways
/// to spend in the shape of an inheritance vault, the choice of `way`.
/// Empty for every other wallet, so nothing changes for them.
pub(crate) type Paths = Vec<(KeychainKind, BTreeMap<String, Vec<usize>>)>;

// BDK 3.2 marks these two as deprecated in favour of `set_condition`; they
// are what the proof run in doc 42 used and still what the builder reads.
#[allow(deprecated)]
pub(crate) fn paths(wallet: &Wallet, way: Way) -> Paths {
    [KeychainKind::External, KeychainKind::Internal]
        .into_iter()
        .filter_map(|k| {
            let policy = wallet.policies(k).ok().flatten()?;
            if !policy.requires_path() {
                return None;
            }
            // Exactly "one of two": the everyday keys first, the heir alone second.
            match &policy.item {
                SatisfiableItem::Thresh { items, threshold: 1 } if items.len() == 2 => {}
                _ => return None,
            }
            let branch = match way {
                Way::Everyday => 0,
                Way::HeirAlone => 1,
            };
            Some((k, BTreeMap::from([(policy.id.clone(), vec![branch])])))
        })
        .collect()
}

/// The timer (in blocks) of an inheritance vault's descriptor; `None` for
/// any other descriptor.
pub fn timer_of(descriptor: &str) -> Option<u16> {
    if !crate::descriptors::is_decaying(descriptor) {
        return None;
    }
    let (_, rest) = descriptor.rsplit_once("),older(")?;
    rest.split(')').next()?.parse().ok()
}

/// The heir's own keys sit on branches 2 (receive) and 3 (change).
fn is_alone_key(path: &bdk_wallet::bitcoin::bip32::DerivationPath) -> bool {
    let p: &[bdk_wallet::bitcoin::bip32::ChildNumber] = path.as_ref();
    p.len() >= 2 && matches!(u32::from(p[p.len() - 2]), 2 | 3)
}

/// Take the heir-alone signatures off every input that doesn't carry the
/// vault's wait.
///
/// The heir's phone signs with both of its key positions. On an everyday
/// spend of an old coin, the finalizer would then prefer the heir-alone
/// way (it is smaller), but the transaction doesn't carry the wait that
/// way needs, and the network would refuse it. Without that signature
/// only the two-of-three way is left.
pub(crate) fn drop_alone_signatures(psbt: &mut bdk_wallet::bitcoin::Psbt, blocks: u16) {
    let wait = bdk_wallet::bitcoin::Sequence::from_height(blocks);
    for (input, txin) in psbt.inputs.iter_mut().zip(&psbt.unsigned_tx.input) {
        if txin.sequence == wait {
            continue;
        }
        let alone: Vec<_> = input
            .bip32_derivation
            .iter()
            .filter(|(_, (_, path))| is_alone_key(path))
            .map(|(k, _)| bdk_wallet::bitcoin::PublicKey::new(*k))
            .collect();
        input.partial_sigs.retain(|k, _| !alone.contains(k));
    }
}

/// Whether every input carries a signature by the heir's own key.
pub(crate) fn signed_alone(psbt: &bdk_wallet::bitcoin::Psbt) -> bool {
    !psbt.inputs.is_empty()
        && psbt.inputs.iter().all(|input| {
            input.bip32_derivation.iter().any(|(k, (_, path))| {
                is_alone_key(path) && input.partial_sigs.contains_key(&bdk_wallet::bitcoin::PublicKey::new(*k))
            })
        })
}

/// Tell a transaction being built which way it spends.
#[allow(deprecated)]
pub(crate) fn apply<C>(b: &mut bdk_wallet::TxBuilder<'_, C>, paths: &Paths) {
    for (keychain, path) in paths {
        b.policy_path(path.clone(), *keychain);
    }
}

/// One coin in the vault and where its timer stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedCoin {
    pub outpoint: String,
    pub sats: u64,
    /// The block it confirmed in. `None`: not in a block yet, so its timer
    /// hasn't started.
    pub confirmed_at: Option<u32>,
    /// The first block in which the heir's key alone can spend it.
    pub unlocks_at: Option<u32>,
}

/// Where an inheritance vault's timer stands, from the chain alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerStatus {
    /// The timer's length in blocks.
    pub blocks: u16,
    /// The newest block this device knows.
    pub tip: u32,
    pub coins: Vec<TimedCoin>,
    /// The earliest any coin unlocks. `None`: the vault is empty, or
    /// nothing in it has confirmed.
    pub earliest_unlock: Option<u32>,
    /// Blocks until then (0 once it has passed).
    pub blocks_left: Option<u32>,
    /// What the heir's key alone can spend right now.
    pub unlocked_sat: u64,
    /// Everything in the vault, confirmed or not.
    pub total_sat: u64,
}

/// The first block in which a coin confirmed at `confirmed_at` satisfies
/// `older(blocks)`: BIP68 needs the spending block to be at least `blocks`
/// after the coin's own.
pub fn unlock_height(confirmed_at: u32, blocks: u16) -> u32 {
    confirmed_at.saturating_add(u32::from(blocks))
}

/// A transaction spending a coin that unlocks at `unlocks_at` can be mined
/// in the block after `tip` when that block is `unlocks_at` or later.
pub fn spendable_alone(unlocks_at: u32, tip: u32) -> bool {
    tip.saturating_add(1) >= unlocks_at
}

pub(crate) fn status(wallet: &Wallet, blocks: u16) -> TimerStatus {
    let tip = wallet.latest_checkpoint().height();
    let mut coins: Vec<TimedCoin> = wallet
        .list_unspent()
        .map(|u| {
            let confirmed_at = match &u.chain_position {
                ChainPosition::Confirmed { anchor, .. } => Some(anchor.block_id.height),
                ChainPosition::Unconfirmed { .. } => None,
            };
            TimedCoin {
                outpoint: u.outpoint.to_string(),
                sats: u.txout.value.to_sat(),
                confirmed_at,
                unlocks_at: confirmed_at.map(|h| unlock_height(h, blocks)),
            }
        })
        .collect();
    coins.sort_by_key(|c| (c.unlocks_at.unwrap_or(u32::MAX), c.outpoint.clone()));
    let earliest_unlock = coins.iter().filter_map(|c| c.unlocks_at).min();
    TimerStatus {
        blocks,
        tip,
        earliest_unlock,
        blocks_left: earliest_unlock.map(|h| h.saturating_sub(tip.saturating_add(1))),
        unlocked_sat: coins
            .iter()
            .filter(|c| c.unlocks_at.is_some_and(|h| spendable_alone(h, tip)))
            .map(|c| c.sats)
            .sum(),
        total_sat: coins.iter().map(|c| c.sats).sum(),
        coins,
    }
}

fn outpoints(coins: &[&TimedCoin]) -> Result<Vec<OutPoint>> {
    coins
        .iter()
        .map(|c| c.outpoint.parse::<OutPoint>().map_err(err))
        .collect()
}

/// The heir's claim: every coin that is old enough right now, to `to`,
/// signed later by the heir's key alone. Coins still on their timer are
/// left where they are. Refused when nothing has unlocked.
pub(crate) fn build_claim(
    wallet: &mut Wallet,
    blocks: u16,
    to: &Address,
    fee_rate: FeeRate,
) -> Result<(bdk_wallet::bitcoin::Psbt, u64)> {
    let st = status(wallet, blocks);
    let ready: Vec<&TimedCoin> = st
        .coins
        .iter()
        .filter(|c| c.unlocks_at.is_some_and(|h| spendable_alone(h, st.tip)))
        .collect();
    if ready.is_empty() {
        return Err(Error::Invalid(match st.blocks_left {
            Some(left) => format!("Nothing in this vault has unlocked yet. The first coin unlocks in about {left} blocks"),
            None => "There is nothing in this vault to move".into(),
        }));
    }
    let total: u64 = ready.iter().map(|c| c.sats).sum();
    let path = paths(wallet, Way::HeirAlone);
    if path.is_empty() {
        return Err(Error::Unsupported("move funds this way: this isn't an inheritance vault".into()));
    }
    let mut b = wallet.build_tx();
    apply(&mut b, &path);
    b.add_utxos(&outpoints(&ready)?).map_err(err)?;
    b.manually_selected_only();
    b.drain_to(to.script_pubkey());
    b.fee_rate(fee_rate);
    let psbt = b.finish().map_err(|e| match e {
        bdk_wallet::error::CreateTxError::CoinSelection(_) => {
            Error::Invalid(format!("The {total} sats that have unlocked don't cover the network fee"))
        }
        other => err(other),
    })?;
    // BDK sets the wait itself from the path chosen; make sure of it, since
    // a claim without it could never confirm.
    let want = bdk_wallet::bitcoin::Sequence::from_height(blocks);
    if psbt.unsigned_tx.version.0 < 2 || psbt.unsigned_tx.input.iter().any(|i| i.sequence != want) {
        return Err(err("the claim wasn't built with the vault's timer"));
    }
    let out: u64 = psbt.unsigned_tx.output.iter().map(|o| o.value.to_sat()).sum();
    Ok((psbt, out))
}

/// The owner's reset: coins whose timer has `within` blocks or fewer left
/// (all of them when `within` is `None`) move to a fresh address of the
/// same vault, the everyday way, which starts their timer again. Needs two
/// signatures like any everyday spend.
pub(crate) fn build_reset(
    wallet: &mut Wallet,
    blocks: u16,
    within: Option<u32>,
    fee_rate: FeeRate,
) -> Result<(bdk_wallet::bitcoin::Psbt, u64)> {
    let st = status(wallet, blocks);
    let due: Vec<&TimedCoin> = st
        .coins
        .iter()
        .filter(|c| match (c.unlocks_at, within) {
            // Not confirmed: its timer hasn't started, nothing to reset.
            (None, _) => false,
            (Some(_), None) => true,
            (Some(h), Some(w)) => h.saturating_sub(st.tip.saturating_add(1)) <= w,
        })
        .collect();
    if due.is_empty() {
        return Err(Error::Invalid("No coin in this vault needs its timer reset yet".into()));
    }
    let total: u64 = due.iter().map(|c| c.sats).sum();
    let path = paths(wallet, Way::Everyday);
    if path.is_empty() {
        return Err(Error::Unsupported("reset a timer: this isn't an inheritance vault".into()));
    }
    let to = wallet.reveal_next_address(KeychainKind::External).script_pubkey();
    let mut b = wallet.build_tx();
    apply(&mut b, &path);
    b.add_utxos(&outpoints(&due)?).map_err(err)?;
    b.manually_selected_only();
    b.drain_to(to);
    b.fee_rate(fee_rate);
    let psbt = b.finish().map_err(|e| match e {
        bdk_wallet::error::CreateTxError::CoinSelection(_) => {
            Error::Invalid(format!("The {total} sats to move don't cover the network fee"))
        }
        other => err(other),
    })?;
    let out: u64 = psbt.unsigned_tx.output.iter().map(|o| o.value.to_sat()).sum();
    Ok((psbt, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coin_unlocks_exactly_when_the_network_would_accept_the_spend() {
        // Confirmed in block 1,000 with a 144-block timer: BIP68 lets the
        // spend into block 1,144, so it can be sent once 1,143 is the tip.
        assert_eq!(unlock_height(1_000, 144), 1_144);
        assert!(!spendable_alone(1_144, 1_142));
        assert!(spendable_alone(1_144, 1_143));
        assert!(spendable_alone(1_144, 5_000));
        // The longest timer there is.
        assert_eq!(unlock_height(900_000, 65_535), 965_535);
    }
}
