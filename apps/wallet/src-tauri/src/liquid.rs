//! Liquid: the wallet's setting and its commands. The work itself is in
//! `rail_liquid` (the account in `account`, the swaps in the crate root).
//!
//! * **The Liquid account** holds L-BTC on keys from the recovery phrase
//!   (a BIP85 child). There is one per phrase, so it is a setting, not an
//!   entry in the account list: added or removed, with a name.
//! * **"Liquid swaps"** is a switch on any other account that speaks
//!   Lightning. On, that account can pay Liquid addresses and be paid at
//!   one, each payment swapped as it happens. It never holds L-BTC.
//!
//! Both travel to linked devices and into the backup among `layouts` (see
//! `backup::LIQUID`), where versions that don't know them pass them along
//! untouched. A version before 0.1.95 never sees a Liquid account at all,
//! so nothing of it can trip that version up.
//!
//! Until 0.1.94 there was a "Liquid" tile in the Transfer section that
//! swapped through Spending. The switch replaces it: [`LiquidSettings::
//! take_over_old_tile`] removes that tile from a home screen and turns the
//! switch on for Spending.

use std::sync::Arc;

use rail_liquid::{LiquidAccount, LiquidConfig};
use serde::{Deserialize, Serialize};
use sessions_core::keystore::{child, Seed};
use sessions_core::{AccountId, AccountInfo, Error, Layout, Network, Rail, Result, SwapEstimate};
use tauri::State;

use crate::config::Config;
use crate::state::AppState;

/// The Liquid account's id. There is only ever one.
pub const ACCOUNT_ID: &str = "liquid";
/// The home-screen tile of the Liquid account.
pub const TILE: &str = "liquid:liquid";
/// The tile versions up to 0.1.94 had (swap through Spending).
const OLD_TILE: &str = "liquid";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiquidSettings {
    /// The Liquid account's name, when the account has been added.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Accounts with "Liquid swaps" on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub swaps: Vec<AccountId>,
}

impl LiquidSettings {
    /// Remove the old "swap through" tile from `layout`, turning the switch
    /// on for every Spending account in its place. `true` when it was there.
    pub fn take_over_old_tile(&mut self, layout: &mut Layout, spending: &[AccountId]) -> bool {
        let before = layout.modules.len();
        layout.modules.retain(|m| m.id != OLD_TILE);
        if layout.modules.len() == before {
            return false;
        }
        for id in spending {
            if !self.swaps.contains(id) {
                self.swaps.push(id.clone());
            }
        }
        true
    }
}

/// Open the Liquid account from the phrase.
pub fn open(
    seed: &Seed,
    network: Network,
    name: &str,
    db_path: std::path::PathBuf,
) -> Result<Arc<LiquidAccount>> {
    Ok(Arc::new(LiquidAccount::open(LiquidConfig {
        id: ACCOUNT_ID.into(),
        name: name.to_string(),
        network,
        mnemonic: seed.bip85_child(child::LIQUID)?.phrase().to_string(),
        db_path,
        esplora: None,
    })?))
}

/// The ids "Liquid swaps" can be switched on for: accounts in the running
/// wallet that pay Lightning invoices and aren't the Liquid account.
fn can_switch(accounts: &[AccountInfo]) -> Vec<AccountId> {
    accounts
        .iter()
        .filter(|a| a.rail != sessions_core::RailKind::Liquid)
        .filter(|a| a.pays.contains(&sessions_core::Method::Bolt11))
        .map(|a| a.id.clone())
        .collect()
}

impl AppState {
    /// Add the Liquid account (and its tile on this device's home screen).
    pub async fn liquid_add(&self, name: &str) -> Result<AccountId> {
        let name = crate::config::check_name(if name.trim().is_empty() { "Liquid" } else { name })?;
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        if u.config.liquid.account.is_some() {
            return Err(Error::Invalid("The Liquid account is already added".into()));
        }
        let account = open(&u.seed, u.config.network, &name, self.paths.liquid())?;
        self.start_liquid(&account);
        u.wallet.add_account(account.clone()).await;
        u.liquid = Some(account);
        u.config.liquid.account = Some(name);
        if !u.config.layout.modules.iter().any(|m| m.id == TILE) {
            u.config.layout.modules.push(sessions_core::InstalledModule {
                id: TILE.into(),
                size: "small".into(),
                config: serde_json::Value::Null,
            });
        }
        self.save_config(&u.config)?;
        Ok(ACCOUNT_ID.into())
    }

    /// Remove the Liquid account from this wallet. Its keys still come from
    /// the phrase: adding it again finds whatever it holds.
    pub async fn liquid_remove(&self) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.wallet.remove_account(&ACCOUNT_ID.into()).await;
        u.liquid = None;
        u.config.liquid.account = None;
        u.config.layout.modules.retain(|m| m.id != TILE);
        self.save_config(&u.config)
    }

    /// Tell the screens when the Liquid account changes, and read the chain
    /// for the first time without holding up the unlock.
    pub(crate) fn start_liquid(&self, account: &Arc<LiquidAccount>) {
        if let Some(notify) = self.notify.clone() {
            account.on_change(move |id| notify(id));
            let a = account.clone();
            tokio::spawn(async move {
                if let Err(e) = a.sync().await {
                    tracing::warn!("liquid: first read of the chain: {e}");
                }
            });
        }
    }
}

/// What the screens need about Liquid, in one answer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiquidView {
    /// The Liquid account's id, when it has been added.
    pub account: Option<AccountId>,
    /// Accounts with "Liquid swaps" on.
    pub swaps: Vec<AccountId>,
    /// Accounts the switch can be shown for.
    pub can_switch: Vec<AccountId>,
    /// Who does the swaps.
    pub provider: &'static str,
}

#[tauri::command]
pub async fn liquid_view(state: State<'_, AppState>) -> Result<LiquidView> {
    let (wallet, settings) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        (u.wallet.clone(), u.config.liquid.clone())
    };
    let can_switch = can_switch(&wallet.accounts().await?);
    Ok(LiquidView {
        account: settings.account.map(|_| ACCOUNT_ID.into()),
        swaps: settings.swaps.into_iter().filter(|id| can_switch.contains(id)).collect(),
        can_switch,
        provider: "Indra",
    })
}

#[tauri::command]
pub async fn liquid_add(state: State<'_, AppState>, name: Option<String>) -> Result<AccountId> {
    state.check_screen()?;
    state.liquid_add(name.as_deref().unwrap_or("")).await
}

/// Switch "Liquid swaps" on or off for one account.
#[tauri::command]
pub async fn liquid_set_swaps(state: State<'_, AppState>, account: AccountId, on: bool) -> Result<()> {
    state.check_screen()?;
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    if on && !can_switch(&u.wallet.accounts().await?).contains(&account) {
        return Err(Error::Invalid(
            "Liquid swaps need an account that pays over Lightning".into(),
        ));
    }
    u.config.liquid.swaps.retain(|id| id != &account);
    if on {
        u.config.liquid.swaps.push(account);
    }
    u.wallet.set_liquid_swaps(u.config.liquid.swaps.clone()).await;
    state.save_config(&u.config)
}

/// What swapping `amount_sat` out of `from` into `to` costs and delivers.
/// `None`: the two aren't joined by a single swap.
#[tauri::command]
pub async fn liquid_swap_estimate(
    state: State<'_, AppState>,
    from: AccountId,
    to: AccountId,
    amount_sat: Option<u64>,
) -> Result<Option<SwapEstimate>> {
    let wallet = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.wallet.clone()
    };
    wallet.swap_estimate(&from, &to, amount_sat).await
}

/// Read the Liquid chain now (a person asked: pull to refresh).
#[tauri::command]
pub async fn liquid_refresh(state: State<'_, AppState>) -> Result<()> {
    let account = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.liquid.clone()
    };
    match account {
        Some(a) => a.refresh().await,
        None => Ok(()),
    }
}

/// Set this config's Liquid state from what a backup says, and bring an
/// old home screen up to date. `theirs`: the backup's `layouts.liquid`.
pub fn from_backup(restored: &mut Config, theirs: Option<LiquidSettings>, ours: &LiquidSettings) {
    // A snapshot from a version without it leaves ours alone.
    restored.liquid = theirs.unwrap_or_else(|| ours.clone());
    migrate(restored);
}

/// Bring a config up to date: the old tile hands over to the switch.
pub fn migrate(config: &mut Config) {
    let spending: Vec<AccountId> = config
        .accounts
        .iter()
        .filter(|a| matches!(a, crate::config::AccountSpec::Spending { .. }))
        .map(|a| a.id().clone())
        .collect();
    config.liquid.take_over_old_tile(&mut config.layout, &spending);
    // The account's tile only makes sense with the account.
    if config.liquid.account.is_none() {
        config.layout.modules.retain(|m| m.id != TILE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::InstalledModule;

    fn tile(id: &str) -> InstalledModule {
        InstalledModule { id: id.into(), size: "small".into(), config: serde_json::Value::Null }
    }

    fn ids(l: &Layout) -> Vec<&str> {
        l.modules.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn the_old_tile_becomes_the_switch_on_spending() {
        let mut layout = Layout::default();
        layout.modules.insert(1, tile("liquid"));
        let mut s = LiquidSettings::default();
        assert!(s.take_over_old_tile(&mut layout, &["spending".into()]));
        assert_eq!(ids(&layout), ["balance", "spending", "pay-receive", "activity"]);
        assert_eq!(s.swaps, vec![AccountId::from("spending")]);
        // Again: nothing to do, and nothing changes.
        let before = (layout.clone(), s.clone());
        assert!(!s.take_over_old_tile(&mut layout, &["spending".into()]));
        assert_eq!((layout, s), before);
    }

    #[test]
    fn a_home_screen_without_the_old_tile_is_left_exactly_as_it_is() {
        let mut layout = Layout::default();
        layout.modules.push(tile(TILE));
        layout.modules.push(tile("ecash:ecash-1-00aa"));
        let before = layout.clone();
        let mut s = LiquidSettings::default();
        assert!(!s.take_over_old_tile(&mut layout, &["spending".into()]));
        assert_eq!(layout, before);
        // The switch stays off: nobody asked for it.
        assert!(s.swaps.is_empty());
    }

    #[test]
    fn a_switch_someone_turned_off_is_not_turned_back_on_without_the_tile() {
        let mut layout = Layout::default();
        let mut s = LiquidSettings { account: None, swaps: vec![] };
        s.take_over_old_tile(&mut layout, &["spending".into()]);
        assert!(s.swaps.is_empty());
    }

    #[test]
    fn settings_read_from_nothing_and_skip_what_is_empty() {
        let s: LiquidSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, LiquidSettings::default());
        assert_eq!(serde_json::to_string(&s).unwrap(), "{}");
        let s = LiquidSettings { account: Some("Liquid".into()), swaps: vec!["spending".into()] };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"account":"Liquid","swaps":["spending"]}"#);
    }
}
