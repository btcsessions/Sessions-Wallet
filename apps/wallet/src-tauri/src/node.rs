//! Your own node: test a server before saving it, and whether the wallet
//! can reach its chain server right now.

use rail_onchain::electrum::{self, ServerUrl};
use rail_onchain::ChainServer;
use serde::Serialize;
use sessions_core::{Error, Result};
use tauri::{AppHandle, Manager, State};

/// Android 17+: may the app reach your home network?
async fn local_network(app: &AppHandle, ask: bool) -> bool {
    let alerts = app.state::<tauri_plugin_alerts::Alerts<tauri::Wry>>();
    if ask {
        alerts.request_local_network().await
    } else {
        alerts.local_network().await
    }
}

const NEEDS_LOCAL_NETWORK: &str = "Sessions Wallet isn't allowed on your home network yet. Allow \"Nearby devices\" when asked, or in Settings › Apps › Sessions Wallet › Permissions.";

use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub ok: bool,
    /// The address in full (`tcp://host:50001`): what to save. When the
    /// address was typed without `ssl://`/`tcp://` and the guess was wrong,
    /// this is the one that worked.
    pub url: Option<String>,
    pub height: Option<usize>,
    pub encrypted: bool,
    pub millis: u64,
    pub error: Option<String>,
}

/// Try an Electrum server (as typed or pasted in Settings) without saving
/// it. Every sensible reading of the address is tried at the same time
/// (see `Typed::candidates`); `url` in the answer is the one that worked.
#[tauri::command]
pub async fn test_connection(app: AppHandle, url: String) -> Result<ConnectionTest> {
    let typed = ServerUrl::typed(&url)?;
    let failed = |error: String| ConnectionTest {
        ok: false,
        url: None,
        height: None,
        encrypted: false,
        millis: 0,
        error: Some(error),
    };
    if typed.server.is_local() && !local_network(&app, true).await {
        return Ok(failed(NEEDS_LOCAL_NETWORK.into()));
    }
    let tries = typed.candidates();
    rail_onchain::netlog::note(format!(
        "test: trying {}",
        tries.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", ")
    ));
    let found = tokio::task::spawn_blocking(move || electrum::probe_first(&tries))
        .await
        .map_err(|e| Error::Network(e.to_string()))?;
    Ok(match found {
        Ok(f) => ConnectionTest {
            ok: true,
            url: Some(f.server.to_string()),
            height: Some(f.height),
            encrypted: f.server.tls,
            millis: f.millis,
            error: None,
        },
        Err(e) => failed(e),
    })
}

/// How connecting to the node has gone lately, for support: the app's
/// version, then `rail_onchain::netlog`. Server addresses and timings only.
#[tauri::command]
pub async fn node_log(app: AppHandle) -> Result<String> {
    let log = rail_onchain::netlog::dump();
    Ok(format!(
        "Sessions Wallet {} ({})\n{}",
        app.package_info().version,
        std::env::consts::OS,
        if log.is_empty() { "No connection attempts yet.".to_string() } else { log }
    ))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainStatus {
    /// Your own server (not the public defaults).
    pub custom: bool,
    /// What's being used: your server, or "public servers".
    pub server: String,
    /// The name your server is saved under, if any.
    pub name: Option<String>,
    pub connected: bool,
    pub height: Option<usize>,
    pub error: Option<String>,
    /// Your node is on the home network and the app isn't allowed there
    /// (Android 17+): show an Allow button ([`allow_local_network`]).
    pub needs_permission: bool,
}

/// Ask for home-network access (Android 17+'s "Nearby devices").
#[tauri::command]
pub async fn allow_local_network(app: AppHandle) -> Result<bool> {
    Ok(local_network(&app, true).await)
}

/// Can the wallet reach its chain server right now?
#[tauri::command]
pub async fn chain_status(app: AppHandle, state: State<'_, AppState>) -> Result<ChainStatus> {
    let config = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.clone()
    };
    let custom = config.electrum_url.is_some() || config.esplora_url.is_some();
    let name = config.electrum_url.as_ref().and_then(|url| {
        config
            .nodes
            .iter()
            .find(|n| &n.url == url)
            .map(|n| n.name.clone())
            // A public server picked by name goes by its operator's name.
            .or_else(|| electrum::PUBLIC_SERVERS.iter().find(|p| p.url == url.as_str()).map(|p| p.name.to_string()))
    });
    match config.chain_server()? {
        ChainServer::Electrum(servers) => {
            let label = match (custom, servers.first()) {
                (true, Some(s)) => s.to_string(),
                _ => "public servers".into(),
            };
            if custom && servers.iter().any(|s| s.is_local()) && !local_network(&app, false).await {
                return Ok(ChainStatus {
                    name: name.clone(),
                    custom,
                    server: label,
                    connected: false,
                    height: None,
                    error: Some(NEEDS_LOCAL_NETWORK.into()),
                    needs_permission: true,
                });
            }
            let pool = electrum::pool_for(&servers)?;
            let first = servers.first().cloned();
            let r = tokio::task::spawn_blocking(move || pool.conn().tip_height())
                .await
                .map_err(|e| Error::Network(e.to_string()))?;
            Ok(match r {
                Ok(h) => ChainStatus {
                    name: name.clone(),
                    custom,
                    server: label,
                    connected: true,
                    height: Some(h),
                    error: None,
                    needs_permission: false,
                },
                Err(e) => ChainStatus {
                    name: name.clone(),
                    needs_permission: false,
                    custom,
                    server: label,
                    connected: false,
                    height: None,
                    error: Some(match (custom, first) {
                        (true, Some(s)) => electrum::explain(&s, &e),
                        _ => format!("Couldn't reach the bitcoin network: {e}"),
                    }),
                },
            })
        }
        ChainServer::Esplora(url) => {
            let tip = format!("{}/blocks/tip/height", rail_onchain::tor_url(&url).trim_end_matches('/'));
            let r = async {
                let resp = sessions_tor::route::http(reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    ).build()?
                    .get(&tip)
                    .send()
                    .await?
                    .error_for_status()?;
                resp.text().await
            }
            .await;
            Ok(match r.map(|t| t.trim().parse::<usize>().ok()) {
                Ok(Some(h)) => ChainStatus {
                    name: name.clone(),
                    custom,
                    server: url,
                    connected: true,
                    height: Some(h),
                    error: None,
                    needs_permission: false,
                },
                Ok(None) => ChainStatus {
                    name: name.clone(),
                    custom,
                    server: url.clone(),
                    connected: false,
                    height: None,
                    error: Some(format!("{url} answered, but not like an Esplora server")),
                    needs_permission: false,
                },
                Err(e) => ChainStatus {
                    name: name.clone(),
                    custom,
                    server: url.clone(),
                    connected: false,
                    height: None,
                    error: Some(format!("Couldn't reach {url}: {e}")),
                    needs_permission: false,
                },
            })
        }
    }
}

/// The saved nodes, and the one this device uses.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeList {
    pub saved: Vec<crate::config::SavedNode>,
    /// The address in use here; `None`: the public servers.
    pub current: Option<String>,
}

impl NodeList {
    fn of(config: &crate::config::Config) -> Self {
        NodeList {
            saved: config.nodes.clone(),
            current: config.electrum_url.clone(),
        }
    }
}

/// A node's name: trimmed, at most 32 characters; blank means its host.
fn node_name(name: &str, url: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(crate::config::node_host(url));
    }
    crate::config::check_name(name)
}

/// Save the config, and when the server in use changed, reopen every
/// account on it (as saving settings does).
async fn apply_nodes(
    state: &AppState,
    mut guard: tokio::sync::MutexGuard<'_, Option<crate::state::Unlocked>>,
    server_changed: bool,
) -> Result<NodeList> {
    let u = guard.as_mut().ok_or(Error::Locked)?;
    state.save_config(&u.config)?;
    let list = NodeList::of(&u.config);
    if server_changed {
        let seed = guard.take().map(|u| u.seed).ok_or(Error::Locked)?;
        drop(guard);
        state.unlock_with(seed).await?;
    } else {
        drop(guard);
    }
    state.backup.touch();
    Ok(list)
}

#[tauri::command]
pub async fn nodes(state: State<'_, AppState>) -> Result<NodeList> {
    let guard = state.inner.lock().await;
    Ok(NodeList::of(&guard.as_ref().ok_or(Error::Locked)?.config))
}

/// Save a node under a name (or rename one already saved). `url` is in
/// any form the address box takes; it's kept in full. With `select`, this
/// device starts using it.
#[tauri::command]
pub async fn save_node(state: State<'_, AppState>, url: String, name: String, select: bool) -> Result<NodeList> {
    let url = ServerUrl::parse(&url)?.to_string();
    let name = node_name(&name, &url)?;
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    u.config.save_node(&url, &name);
    let changed = select && u.config.use_node(Some(url));
    apply_nodes(&state, guard, changed).await
}

/// The public servers that can be picked by name, and whether each works
/// through Tor.
#[tauri::command]
pub fn public_servers() -> Vec<electrum::PublicServer> {
    electrum::PUBLIC_SERVERS.to_vec()
}

/// Use a saved node on this device, one public server picked by name, or
/// let the wallet choose among the public servers (`null`).
#[tauri::command]
pub async fn use_node(state: State<'_, AppState>, url: Option<String>) -> Result<NodeList> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    if let Some(url) = &url {
        // A node saved under a name, or one of the public servers picked by name.
        if !u.config.nodes.iter().any(|n| &n.url == url) && !electrum::is_public_server(url) {
            return Err(Error::Invalid("That node isn't saved any more".into()));
        }
    }
    let changed = u.config.use_node(url);
    apply_nodes(&state, guard, changed).await
}

/// Remove a saved node, on every linked device. A device using it goes
/// back to the public servers: this one now, the others when they hear.
#[tauri::command]
pub async fn forget_node(state: State<'_, AppState>, url: String) -> Result<NodeList> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let changed = u.config.electrum_url.as_deref() == Some(url.as_str()) && u.config.use_node(None);
    u.config.nodes.retain(|n| n.url != url);
    apply_nodes(&state, guard, changed).await
}
