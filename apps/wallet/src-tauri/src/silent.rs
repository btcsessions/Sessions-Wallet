//! Silent payments (BIP352), receiving: the wallet's setting and its
//! commands. The work itself is in `rail_onchain` (`silent`, `silent_watch`).
//!
//! One hot on-chain account receives them, at a reusable `sp1…` address.
//! A scanning server finds the payments: the public one, or your own. That
//! server is given the account's scan key, so it sees what the address
//! receives; it can never spend. Off until switched on (Settings › Privacy).
//!
//! The setting travels to linked devices and into the backup among
//! `layouts` (see `backup::SILENT`), with the block height each account
//! first had it on: a restored wallet scans again from there, which is how
//! it finds the coins again.

use std::collections::BTreeMap;

use rail_onchain::silent_watch::{Status, PUBLIC_SERVER};
use serde::{Deserialize, Serialize};
use sessions_core::{AccountId, Error, Network, Result};
use tauri::State;

use crate::config::{AccountSpec, Config};
use crate::state::AppState;

/// Where Taproot (and so silent payments) begins on mainnet.
const TAPROOT_HEIGHT: u32 = 709_632;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SilentSettings {
    pub on: bool,
    /// The hot on-chain account that receives them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Your own scanning server (`ssl://host:port`); none: the public one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// The block height each account first had it on, by account id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub starts: BTreeMap<String, u32>,
}

impl SilentSettings {
    /// Bring a just-opened hot account in line with the setting. Does
    /// nothing at all (no file, no connection) for an account that isn't
    /// the chosen one and never had it on.
    pub async fn apply_to(&self, id: &AccountId, account: &rail_onchain::OnchainAccount) {
        let Some(status) = account.silent_status().await else {
            return;
        };
        let want = self.on && self.account.as_ref() == Some(id);
        if !want && !status.on {
            return;
        }
        let start = self.starts.get(&id.0).copied();
        let server = self.server.as_deref().unwrap_or("");
        if let Err(e) = account.silent_set(want, Some(server), start).await {
            tracing::warn!(account = %id, "silent payments: {e}");
        }
    }
}

/// Everything the screens need, in one answer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SilentView {
    pub on: bool,
    /// The account that receives them (chosen, or the one that would be).
    pub account: Option<AccountId>,
    /// The accounts that can: hot on-chain ones.
    pub accounts: Vec<SilentAccount>,
    /// Your own server, when one is set.
    pub own_server: Option<String>,
    /// The public server's name, for the screen (none on test networks).
    pub public_server: Option<String>,
    /// The receiving account's address and how its scan stands.
    pub status: Option<Status>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SilentAccount {
    pub id: AccountId,
    pub name: String,
}

fn candidates(config: &Config, private: &[AccountId]) -> Vec<SilentAccount> {
    config
        .accounts
        .iter()
        .filter_map(|a| match a {
            AccountSpec::Savings { id, name, .. } if !private.contains(id) => Some(SilentAccount {
                id: id.clone(),
                name: name.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn public_host(network: Network) -> Option<String> {
    (network == Network::Bitcoin).then(|| crate::config::node_host(PUBLIC_SERVER))
}

pub(crate) async fn view(state: &AppState) -> Result<SilentView> {
    let private = state.private_ids().await;
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let accounts = candidates(&u.config, &private);
    let s = u.config.silent.clone();
    // A chosen account that's gone (removed, or from another device's
    // settings): fall back to the first that can.
    let account = s
        .account
        .clone()
        .filter(|a| accounts.iter().any(|c| c.id == *a))
        .or_else(|| accounts.first().map(|c| c.id.clone()));
    let status = match account.as_ref().and_then(|a| u.onchain.get(a)) {
        Some(a) => a.silent_status().await,
        None => None,
    };
    // The height it started at is learned on the first connection: keep it
    // with the settings, so the backup has it.
    if let (Some(id), Some(st)) = (&account, &status) {
        if st.start_height > 0 && u.config.silent.starts.get(&id.0) != Some(&st.start_height) {
            u.config.silent.starts.insert(id.0.clone(), st.start_height);
            state.save_config(&u.config)?;
        }
    }
    Ok(SilentView {
        on: s.on && status.as_ref().is_some_and(|st| st.on),
        account,
        accounts,
        own_server: s.server,
        public_server: public_host(u.config.network),
        status,
    })
}

#[tauri::command]
pub async fn silent_view(state: State<'_, AppState>) -> Result<SilentView> {
    view(&state).await
}

/// Switch it on or off, choose the account, choose the server (`None` or
/// empty: the public one). The whole setting each time.
#[tauri::command]
pub async fn silent_set(
    state: State<'_, AppState>,
    on: bool,
    account: AccountId,
    server: Option<String>,
) -> Result<SilentView> {
    set(&state, on, account, server).await?;
    view(&state).await
}

pub(crate) async fn set(
    state: &AppState,
    on: bool,
    account: AccountId,
    server: Option<String>,
) -> Result<()> {
    let private = state.private_ids().await;
    let server = server.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    if !candidates(&u.config, &private).iter().any(|c| c.id == account) {
        return Err(Error::Invalid(
            "Silent payments are only for on-chain accounts kept on this device".into(),
        ));
    }
    if server.is_none() && on && public_host(u.config.network).is_none() {
        return Err(Error::Invalid(
            "There is no public scanning server for this network. Enter your own".into(),
        ));
    }
    let chosen = u
        .onchain
        .get(&account)
        .cloned()
        .ok_or_else(|| Error::AccountNotFound(account.0.clone()))?;
    // The server's address is checked before anything changes.
    if let Some(s) = &server {
        rail_onchain::electrum::ServerUrl::parse(s)?;
    }
    // Another account had it: that one stops. Its coins stay in it.
    if let Some(previous) = u.config.silent.account.clone().filter(|p| *p != account) {
        if let Some(a) = u.onchain.get(&previous) {
            if a.silent_status().await.is_some_and(|s| s.on) {
                a.silent_set(false, None, None).await?;
            }
        }
    }
    let start = u.config.silent.starts.get(&account.0).copied();
    let status = chosen
        .silent_set(on, Some(server.as_deref().unwrap_or("")), start)
        .await?;
    let s = &mut u.config.silent;
    s.on = on;
    s.account = Some(account.clone());
    s.server = server;
    if status.start_height > 0 {
        s.starts.insert(account.0.clone(), status.start_height);
    }
    state.save_config(&u.config)
}

/// Look again from the very beginning (payments made to this phrase's
/// reusable address before it was switched on here).
#[tauri::command]
pub async fn silent_rescan(state: State<'_, AppState>) -> Result<SilentView> {
    {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let id = u
            .config
            .silent
            .account
            .clone()
            .ok_or_else(|| Error::Invalid("Switch silent payments on first".into()))?;
        let account = u
            .onchain
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        let from = if u.config.network == Network::Bitcoin { TAPROOT_HEIGHT } else { 1 };
        account.silent_rescan(from).await?;
        u.config.silent.starts.insert(id.0.clone(), from);
        state.save_config(&u.config)?;
    }
    view(&state).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_before_the_feature_read_as_off() {
        let s: SilentSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, SilentSettings::default());
        assert!(!s.on && s.account.is_none() && s.server.is_none() && s.starts.is_empty());
        // And an untouched setting writes nothing but "off".
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"on":false}"#);
    }

    #[test]
    fn settings_round_trip() {
        let s = SilentSettings {
            on: true,
            account: Some("savings".into()),
            server: Some("tcp://umbrel.local:50005".into()),
            starts: [("savings".to_string(), 927_400)].into(),
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["starts"]["savings"], 927_400);
        assert_eq!(serde_json::from_value::<SilentSettings>(json).unwrap(), s);
    }
}
