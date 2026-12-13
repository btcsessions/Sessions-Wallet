//! Tor in the app: where the Tor library is on each platform, and the status
//! command the Privacy page uses. The loading itself is `sessions-tor`; Tor
//! is started and stopped whenever the wallet's accounts are opened (`state.rs`
//! `unlock_with`: at unlock, and again when the setting changes), from the
//! wallet's setting, so nothing connects before the route is decided.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sessions_tor::{Tor, TorStatus, FILE};
use tauri::{Manager, Runtime, State};

/// The app's Tor, with its files under the app's data folder.
pub fn new<R: Runtime>(app: &tauri::AppHandle<R>, data_dir: &Path) -> Arc<Tor> {
    let mut candidates = Vec::new();
    if let Ok(p) = std::env::var("SESSIONS_TOR_BRIDGE") {
        candidates.push(PathBuf::from(p));
    }
    // Android: the library is in the APK beside the app's own; the system
    // finds it by name.
    if cfg!(target_os = "android") {
        candidates.push(PathBuf::from(FILE));
    } else {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                // macOS app bundle: Contents/MacOS/<exe> → Contents/Frameworks.
                candidates.push(dir.join("../Frameworks").join(FILE));
                candidates.push(dir.join(FILE));
                candidates.push(dir.join("frameworks").join(FILE));
                candidates.push(dir.join("../lib/sessions-wallet").join(FILE));
            }
        }
        if let Ok(res) = app.path().resource_dir() {
            candidates.push(res.join(FILE));
            candidates.push(res.join("frameworks").join(FILE));
        }
    }
    let tor = Arc::new(Tor::new(candidates, data_dir.join("tor")));
    // The same Tor is what unlocking starts (`sessions_tor::apply`).
    sessions_tor::install(tor.clone());
    tor
}

/// Where Tor stands, for the Privacy page.
#[tauri::command]
pub async fn tor_status(tor: State<'_, Arc<Tor>>) -> Result<TorStatus, String> {
    let tor = tor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || tor.status()).await.map_err(|e| e.to_string())
}

/// Ask the Tor Project's check page, through the wallet's own route,
/// whether the wallet's traffic is arriving through Tor.
#[tauri::command]
pub async fn tor_check() -> Result<sessions_tor::route::TorCheck, String> {
    sessions_tor::route::check().await
}
