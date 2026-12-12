//! Tor in the app: where the Tor library is on each platform, and the two
//! commands the Privacy page uses. The loading itself is `sessions-tor`.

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
    Arc::new(Tor::new(candidates, data_dir.join("tor")))
}

/// Where Tor stands, for the Privacy page.
#[tauri::command]
pub async fn tor_status(tor: State<'_, Arc<Tor>>) -> Result<TorStatus, String> {
    let tor = tor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || tor.status()).await.map_err(|e| e.to_string())
}

/// Turn Tor on or off on this device.
#[tauri::command]
pub async fn tor_set(tor: State<'_, Arc<Tor>>, on: bool) -> Result<TorStatus, String> {
    let tor = tor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || if on { tor.start() } else { tor.stop() })
        .await
        .map_err(|e| e.to_string())?
}
