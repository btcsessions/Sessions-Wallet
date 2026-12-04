//! BTC Map on the Spend screen: places that take bitcoin near a point.
//!
//! The list of places is public, so it's kept as a plain file
//! (`btcmap.json`) on this device: not sealed, not in the backup, not synced.
//! Looking near a point happens here, so the point never leaves the device.
//! Nothing is asked of BTC Map unless the user is on the module: the list is
//! brought up to date at most once a day, and a place's details are fetched
//! when it's opened (kept for an hour).

use std::collections::HashMap;

use serde::Serialize;
use sessions_core::{Error, Result};
use sessions_spend::btcmap::{self, Details, Kind, List, Nearby};
use sessions_spend::now;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

/// "Update now" is honoured this often at most.
const FORCE_EVERY_SECS: u64 = 10 * 60;
/// A place's details are asked for again after this long.
const DETAILS_FOR_SECS: u64 = 60 * 60;
/// The most places handed to the screen at once.
const MAX_SHOWN: usize = 200;

/// Kept in [`AppState`].
#[derive(Default)]
pub struct BtcMap {
    http: std::sync::OnceLock<reqwest::Client>,
    /// The list, read from disk the first time it's needed. One sync at a time.
    list: tokio::sync::Mutex<Option<List>>,
    details: std::sync::Mutex<HashMap<u64, (u64, Details)>>,
}

impl BtcMap {
    fn http(&self) -> reqwest::Client {
        self.http.get_or_init(|| btcmap::client().unwrap_or_default()).clone()
    }
}

impl Paths {
    /// BTC Map's list of places (public data; this device only).
    fn btcmap(&self) -> std::path::PathBuf {
        self.root.join("btcmap.json")
    }
}

/// `btcmap_status`: whether the list is here and how old it is.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// How many places are saved on this device (0: not downloaded yet).
    pub places: usize,
    /// When the list was last brought up to date (Unix seconds).
    pub synced_at: u64,
}

fn status(list: &List) -> Status {
    Status { places: list.places.len(), synced_at: list.synced_at }
}

/// The wallet must be open: Spend isn't reachable from the lock screen.
async fn unlocked(state: &AppState) -> Result<()> {
    state.check_screen()?;
    if state.inner.lock().await.is_none() {
        return Err(Error::Locked);
    }
    Ok(())
}

fn load(paths: &Paths) -> List {
    std::fs::read(paths.btcmap())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(paths: &Paths, list: &List) -> Result<()> {
    let bytes = serde_json::to_vec(list).map_err(|e| Error::Storage(e.to_string()))?;
    write_atomic(&paths.btcmap(), &bytes)
}

fn kind(name: Option<&str>) -> Result<Option<Kind>> {
    match name {
        None | Some("") | Some("all") => Ok(None),
        Some(k) => serde_json::from_value(serde_json::Value::String(k.to_string()))
            .map(Some)
            .map_err(|_| Error::Invalid(format!("Unknown kind of place: {k}"))),
    }
}

/// Bring the list up to date if it's due (or `force`d), and say what's here.
pub async fn sync_at(state: &AppState, base: &str, force: bool) -> Result<Status> {
    unlocked(state).await?;
    let mut guard = state.btcmap.list.lock().await;
    let list = guard.get_or_insert_with(|| load(&state.paths));
    let at = now();
    let due = if force { at.saturating_sub(list.synced_at) >= FORCE_EVERY_SECS } else { list.stale(at) };
    if due {
        // On a copy: a failed download leaves what's here as it was.
        let mut next = list.clone();
        btcmap::sync(&state.btcmap.http(), base, &mut next).await?;
        save(&state.paths, &next)?;
        *list = next;
    }
    Ok(status(list))
}

/// The places around a point, from the list on this device. No network.
pub async fn near_at(state: &AppState, lat: f64, lon: f64, radius_km: Option<f64>, kind_name: Option<&str>, limit: Option<usize>) -> Result<Nearby> {
    unlocked(state).await?;
    if !lat.is_finite() || !lon.is_finite() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(Error::Invalid("That isn't a place on the map".into()));
    }
    let want = kind(kind_name)?;
    let mut guard = state.btcmap.list.lock().await;
    let list = guard.get_or_insert_with(|| load(&state.paths));
    Ok(list.near(lat, lon, radius_km.filter(|km| km.is_finite() && *km > 0.0), want, limit.unwrap_or(60).min(MAX_SHOWN), now()))
}

async fn details_at(state: &AppState, base: &str, id: u64) -> Result<Details> {
    unlocked(state).await?;
    let at = now();
    if let Some((when, known)) = state.btcmap.details.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
        if at.saturating_sub(*when) < DETAILS_FOR_SECS {
            return Ok(known.clone());
        }
    }
    let fresh = btcmap::details(&state.btcmap.http(), base, id).await?;
    let mut cache = state.btcmap.details.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(id, (at, fresh.clone()));
    Ok(fresh)
}

#[tauri::command]
pub async fn btcmap_status(state: State<'_, AppState>) -> Result<Status> {
    unlocked(&state).await?;
    let mut guard = state.btcmap.list.lock().await;
    Ok(status(guard.get_or_insert_with(|| load(&state.paths))))
}

#[tauri::command]
pub async fn btcmap_sync(state: State<'_, AppState>, force: bool) -> Result<Status> {
    sync_at(&state, btcmap::API, force).await
}

#[tauri::command]
pub async fn btcmap_near(state: State<'_, AppState>, lat: f64, lon: f64, radius_km: Option<f64>, kind: Option<String>, limit: Option<usize>) -> Result<Nearby> {
    near_at(&state, lat, lon, radius_km, kind.as_deref(), limit).await
}

#[tauri::command]
pub async fn btcmap_place(state: State<'_, AppState>, id: u64) -> Result<Details> {
    details_at(&state, btcmap::API, id).await
}

/// Open something of a place's outside the wallet: `directions`, `website`,
/// `call`, `app` (the app it needs to pay) or `page` (its page on BTC Map).
/// The link comes from the listing as BTC Map sent it, never from the screen.
#[tauri::command]
pub async fn btcmap_open(app: AppHandle, state: State<'_, AppState>, id: u64, what: String) -> Result<()> {
    let place = details_at(&state, btcmap::API, id).await?;
    let url = match what.as_str() {
        "directions" => Some(if cfg!(target_os = "android") { btcmap::geo_url(place.lat, place.lon) } else { btcmap::map_url(place.lat, place.lon) }),
        "website" => place.website,
        "call" => place.phone.as_deref().and_then(btcmap::tel_url),
        "app" => place.needs_app,
        "page" => Some(btcmap::page_url(id)),
        _ => None,
    };
    let url = url.ok_or_else(|| Error::Invalid("This listing doesn't have that".into()))?;
    app.opener().open_url(url, None::<&str>).map_err(|e| Error::Invalid(format!("Couldn't open it: {e}")))
}

/// Forget the list (Settings). It's downloaded again when the module is next set up.
#[tauri::command]
pub async fn btcmap_forget(state: State<'_, AppState>) -> Result<Status> {
    unlocked(&state).await?;
    let mut guard = state.btcmap.list.lock().await;
    let _ = std::fs::remove_file(state.paths.btcmap());
    *guard = Some(List::default());
    state.btcmap.details.lock().unwrap_or_else(|e| e.into_inner()).clear();
    Ok(status(&List::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const PLACES: &str = include_str!("../../../../crates/sessions-spend/tests/fixtures/btcmap-places.json");

    /// A stand-in for BTC Map: answers every request with `body` and counts them.
    fn server(body: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (h, a) = (hits.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                a.lock().unwrap().push(request.lines().next().unwrap_or("").to_string());
                h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body);
            }
        });
        (base, hits, asked)
    }

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    /// A wallet in `dir`: made the first time, unlocked after that.
    async fn wallet(dir: &std::path::Path) -> AppState {
        let state = AppState::new(dir.to_path_buf(), None);
        let seed = sessions_core::keystore::Seed::from_phrase(PHRASE).unwrap();
        if state.paths.vault().exists() {
            state.unlock_with(seed).await.unwrap();
        } else {
            state.create(seed, "123456").await.unwrap();
        }
        state
    }

    #[tokio::test]
    async fn downloads_once_then_answers_from_the_device() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let (base, hits, asked) = server(PLACES);

        // Nothing here yet: looking near a point finds nothing and asks nobody.
        let none = near_at(&state, 51.0447, -114.0719, Some(5.0), None, None).await.unwrap();
        assert_eq!(none.total, 0);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);

        let first = sync_at(&state, &base, false).await.unwrap();
        assert!(first.places > 40, "{}", first.places);
        assert!(first.synced_at > 0);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let line = asked.lock().unwrap()[0].clone();
        assert!(line.starts_with("GET /v4/places?fields=id%2Clat%2Clon%2Cicon%2Cname%2Cverified_at%2Cupdated_at%2Cdeleted_at&updated_since=1970-01-01T00%3A00%3A00Z&include_deleted=true&limit="), "{line}");
        // Where the user is appears in no request.
        assert!(!line.contains("51.04") && !line.contains("114.07"));

        // Looking around downtown Calgary: from the device, no request.
        let near = near_at(&state, 51.0447, -114.0719, Some(5.0), None, None).await.unwrap();
        assert!(near.total >= 10, "{}", near.total);
        assert!(near.places.iter().all(|p| p.distance_m <= 5000));
        let atms = near_at(&state, 51.0447, -114.0719, Some(5.0), Some("atm"), None).await.unwrap();
        assert!(atms.total > 0 && atms.total <= near.total);
        assert!(near_at(&state, 51.0447, -114.0719, Some(5.0), Some("casinos"), None).await.is_err());
        assert!(near_at(&state, 151.0, 0.0, None, None, None).await.is_err());

        // Opening the module again the same day asks for nothing, forced or not.
        sync_at(&state, &base, false).await.unwrap();
        sync_at(&state, &base, true).await.unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // It's on disk: a restart reads it without the network.
        let again = wallet(dir.path()).await;
        let kept = near_at(&again, 51.0447, -114.0719, Some(5.0), None, None).await.unwrap();
        assert_eq!(kept.total, near.total);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_download_keeps_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let (base, _, _) = server(PLACES);
        let first = sync_at(&state, &base, false).await.unwrap();
        // A day later the server sends something unreadable.
        {
            let mut guard = state.btcmap.list.lock().await;
            guard.as_mut().unwrap().synced_at = 1;
        }
        let (broken, _, _) = server("<html>busy</html>");
        assert!(sync_at(&state, &broken, false).await.is_err());
        let near = near_at(&state, 51.0447, -114.0719, None, None, None).await.unwrap();
        assert_eq!(near.total, first.places);
    }

    #[tokio::test]
    async fn locked_wallet_gets_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        assert!(near_at(&state, 51.0, -114.0, None, None, None).await.is_err());
        assert!(sync_at(&state, "http://127.0.0.1:9", false).await.is_err());
    }
}
