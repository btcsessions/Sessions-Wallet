//! Freedomia on the Spend screen: a reloadable Visa card topped up with
//! bitcoin. The user signs in on Freedomia's own page, shown in a view of
//! its own, and the wallet asks Freedomia for the cards and their balances
//! (the logic is in `sessions_spend::freedomia`).
//!
//! How the sign-in works:
//! * Android: Freedomia's page opens in a plain WebView inside the app
//!   (`tauri-plugin-siteview`). Computers: in a second window. Neither can
//!   call any of the wallet's commands: an outside page is refused by Tauri
//!   itself (no capability names an outside address), and the Android view
//!   has no bridge at all.
//! * The password is typed on Freedomia's page and never passes through
//!   the wallet. What the wallet uses afterwards is the sign-in cookie
//!   Freedomia's page set, read from the app's own web view store.
//!
//! What's kept, and where:
//! * `freedomia.bin`: the cards (id, last four digits, name, Lightning
//!   address), their last balances, and the sign-in cookie last used.
//!   Sealed with a key from the seed. This device only: not in the backup,
//!   not synced. Each device signs in for itself.
//!
//! Nothing is asked of Freedomia unless the user taps: one request for the
//! card list and one per card, never on a timer.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use sessions_core::{Error, Result};
use sessions_spend::freedomia::{self, Card, FreedomiaError};
use sessions_spend::now;
use tauri::{AppHandle, State};

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

/// Binds `freedomia.bin` to its purpose.
const LOCAL_LABEL: &[u8] = b"freedomia-local";
/// Taps closer together than this are answered from what's here.
const MIN_GAP_SECS: u64 = 5;
/// The second window's label (computers).
#[cfg(desktop)]
const WINDOW: &str = "freedomia";

/// Kept in [`AppState`].
#[derive(Default)]
pub struct Freedomia {
    http: std::sync::OnceLock<reqwest::Client>,
    /// One change to `freedomia.bin`, and one refresh, at a time.
    gate: tokio::sync::Mutex<()>,
    /// When Freedomia was last asked (Unix seconds).
    asked_at: std::sync::atomic::AtomicU64,
    /// The last few answers' outlines, for "Copy details for support".
    notes: std::sync::Mutex<VecDeque<String>>,
}

impl Freedomia {
    fn http(&self) -> reqwest::Client {
        self.http.get_or_init(|| freedomia::client().unwrap_or_default()).clone()
    }

    fn note(&self, line: String) {
        let mut notes = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        if notes.len() >= 10 {
            notes.pop_front();
        }
        notes.push_back(line);
    }

    /// For "Copy details for support": outlines only.
    pub fn notes(&self) -> Vec<String> {
        self.notes.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }
}

impl Paths {
    /// This device's Freedomia cards and sign-in (sealed; local).
    fn freedomia(&self) -> std::path::PathBuf {
        self.root.join("freedomia.bin")
    }
}

/// What `freedomia.bin` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Local {
    /// Freedomia accepted the sign-in the last time it was asked.
    signed_in: bool,
    /// The sign-in cookie last used (a fallback for when the web view's own
    /// store can't be read).
    cookie: Option<String>,
    cards: Vec<Card>,
    /// When the balances were last read (Unix seconds).
    updated_at: u64,
}

fn load(state: &AppState, key: &sessions_spend::cards::CardKey) -> Local {
    std::fs::read(state.paths.freedomia())
        .ok()
        .and_then(|sealed| key.open(LOCAL_LABEL, &sealed).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, key: &sessions_spend::cards::CardKey, local: &Local) -> Result<()> {
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(local).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.freedomia(), &key.seal(LOCAL_LABEL, &plain)?)
}

/// `freedomia_state`: what the tile and the sheet draw. No cookie in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub signed_in: bool,
    pub cards: Vec<Card>,
    /// Every card's balance added up, in dollars (when at least one is known).
    pub total: Option<f64>,
    pub updated_at: u64,
}

fn view_of(local: &Local) -> View {
    let known: Vec<f64> = local.cards.iter().filter_map(|c| c.balance).collect();
    View {
        signed_in: local.signed_in,
        cards: local.cards.clone(),
        total: (!known.is_empty()).then(|| known.iter().sum()),
        updated_at: local.updated_at,
    }
}

pub async fn view(state: &AppState) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let _gate = state.freedomia.gate.lock().await;
    Ok(view_of(&load(state, &key)))
}

/// Freedomia no longer accepts the sign-in: the cards stay (a top-up only
/// needs a card's Lightning address), the balances and the cookie go.
fn signed_out(local: &mut Local) {
    local.signed_in = false;
    local.cookie = None;
    local.updated_at = 0;
    for c in &mut local.cards {
        c.balance = None;
    }
}

/// Ask Freedomia for the cards and each balance. `live` is the sign-in
/// cookie as the web view has it now (`None`: couldn't be read, or none).
pub async fn refresh_at(state: &AppState, base: &str, live: Option<String>) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let _gate = state.freedomia.gate.lock().await;
    let mut local = load(state, &key);
    let from = if live.is_some() { "the web view" } else if local.cookie.is_some() { "the copy here" } else { "nowhere" };
    let Some(cookie) = live.or_else(|| local.cookie.clone()) else {
        state.freedomia.note("refresh: no sign-in on this device".into());
        if local.signed_in {
            signed_out(&mut local);
            save(state, &key, &local)?;
        }
        return Ok(view_of(&local));
    };
    // A second tap right after the first: what's here is fresh enough.
    let at = now();
    let last = state.freedomia.asked_at.load(std::sync::atomic::Ordering::SeqCst);
    if local.signed_in && at.saturating_sub(last) < MIN_GAP_SECS {
        return Ok(view_of(&local));
    }
    state.freedomia.asked_at.store(at, std::sync::atomic::Ordering::SeqCst);
    state
        .freedomia
        .note(format!("refresh: sign-in from {from}, cookies: {}", freedomia::cookie_names(&cookie).join(", ")));

    let http = state.freedomia.http();
    let result: std::result::Result<Vec<Card>, FreedomiaError> = async {
        let (mut cards, shape) = freedomia::cards(&http, base, &cookie).await?;
        state.freedomia.note(format!("cards: {shape}"));
        for card in &mut cards {
            card.balance = Some(freedomia::balance(&http, base, &cookie, &card.id).await?);
        }
        Ok(cards)
    }
    .await;
    match result {
        Ok(cards) => {
            state.freedomia.note(format!("ok: {} cards with balances", cards.len()));
            local = Local { signed_in: true, cookie: Some(cookie), cards, updated_at: at };
            save(state, &key, &local)?;
            Ok(view_of(&local))
        }
        Err(FreedomiaError::SignedOut) => {
            state.freedomia.note("signed out: Freedomia didn't accept the sign-in".into());
            signed_out(&mut local);
            save(state, &key, &local)?;
            Ok(view_of(&local))
        }
        // Offline, busy or unreadable: what's here stays as it was.
        Err(e) => {
            state.freedomia.note(format!("failed: {e}"));
            Err(e.into())
        }
    }
}

/// Forget Freedomia on this device (the caller clears the web view's cookies).
pub async fn forget(state: &AppState) -> Result<View> {
    let _key = crate::spend::local_key(state).await?;
    let _gate = state.freedomia.gate.lock().await;
    match std::fs::remove_file(state.paths.freedomia()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::Storage(e.to_string())),
    }
    state.freedomia.asked_at.store(0, std::sync::atomic::Ordering::SeqCst);
    state.freedomia.note("signed out here".into());
    Ok(view_of(&Local::default()))
}

/// The page to show: signing in, or the dashboard (card details live there).
fn page_url(page: &str) -> Result<(String, &'static str)> {
    match page {
        // The view closes by itself once the dashboard is reached.
        "signin" => Ok((format!("{}{}", freedomia::SITE, freedomia::SIGN_IN_PATH), freedomia::DASHBOARD_PATH)),
        "dashboard" => Ok((format!("{}{}", freedomia::SITE, freedomia::DASHBOARD_PATH), "")),
        _ => Err(Error::Invalid("Unknown Freedomia page".into())),
    }
}

/// The sign-in cookie as the web view has it now.
#[cfg(target_os = "android")]
async fn live_cookie(app: &AppHandle) -> Option<String> {
    use tauri::Manager;
    let view = app.state::<tauri_plugin_siteview::SiteView<tauri::Wry>>();
    view.cookies(freedomia::SITE).await.ok().and_then(|header| freedomia::cookie_from_header(&header))
}

#[cfg(not(target_os = "android"))]
async fn live_cookie(app: &AppHandle) -> Option<String> {
    use tauri::Manager;
    let app = app.clone();
    // Off the async threads: reading cookies waits on the web view (and on
    // Windows must not run where the window's own events do).
    tauri::async_runtime::spawn_blocking(move || {
        let url: tauri::Url = freedomia::SITE.parse().ok()?;
        // The Freedomia window while it's open, else the wallet's own: they
        // share one cookie store.
        ["freedomia", "main"].iter().find_map(|label| {
            let cookies = app.get_webview_window(label)?.cookies_for_url(url.clone()).ok()?;
            freedomia::cookie_header(cookies.iter().map(|c| (c.name(), c.value())))
        })
    })
    .await
    .ok()
    .flatten()
}

/// Remove Freedomia's cookies from the web view's store.
#[cfg(target_os = "android")]
async fn clear_cookies(app: &AppHandle) {
    use tauri::Manager;
    let view = app.state::<tauri_plugin_siteview::SiteView<tauri::Wry>>();
    let _ = view.clear(freedomia::SITE).await;
}

#[cfg(not(target_os = "android"))]
async fn clear_cookies(app: &AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(desktop)]
        {
            if let Some(w) = app.get_webview_window(WINDOW) {
                let _ = w.destroy();
            }
        }
        let Ok(url) = freedomia::SITE.parse::<tauri::Url>() else { return };
        if let Some(main) = app.get_webview_window("main") {
            for cookie in main.cookies_for_url(url).unwrap_or_default() {
                let _ = main.delete_cookie(cookie);
            }
        }
    })
    .await;
}

/// `freedomia://closed`: the Freedomia window closed (computers).
#[cfg(desktop)]
#[derive(Clone, Serialize)]
struct Closed {
    /// The dashboard was reached, so the sign-in went through.
    reached: bool,
}

/// May the Freedomia window load this? Its own pages, and pages inside its
/// pages from elsewhere over HTTPS (the top of the window is checked by the
/// watcher below). Never the wallet's own address.
#[cfg(desktop)]
fn may_load(url: &tauri::Url) -> bool {
    if url.scheme() == "about" {
        return true;
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    url.scheme() == "https" && !host.is_empty() && host != "localhost" && !host.ends_with(".localhost")
}

/// Computers: Freedomia's page in a window of its own.
#[cfg(desktop)]
fn open_window(app: &AppHandle, url: &str, close_on: &'static str) -> Result<()> {
    use tauri::{Emitter, Manager};
    let target: tauri::Url = url.parse().map_err(|_| Error::Invalid("That page can't be opened here".into()))?;
    if let Some(old) = app.get_webview_window(WINDOW) {
        // Already open: show it. Its watcher is still running.
        let _ = old.unminimize();
        let _ = old.set_focus();
        return Ok(());
    }
    let window = tauri::WebviewWindowBuilder::new(app, WINDOW, tauri::WebviewUrl::External(target))
        .title("Freedomia")
        .inner_size(460.0, 780.0)
        .min_inner_size(360.0, 520.0)
        .on_navigation(may_load)
        .build()
        .map_err(|e| Error::Invalid(format!("Couldn't open Freedomia: {e}")))?;
    let app = app.clone();
    let home: Option<tauri::Url> = format!("{}{}", freedomia::SITE, freedomia::DASHBOARD_PATH).parse().ok();
    tauri::async_runtime::spawn(async move {
        let mut reached = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            // Closed by the user?
            if app.get_webview_window(WINDOW).is_none() {
                break;
            }
            let Ok(at) = window.url() else { break };
            if at.scheme() == "about" {
                continue;
            }
            if !freedomia::url_ok(at.as_str()) {
                // The window is for Freedomia only: anything else goes back.
                if let Some(home) = home.clone() {
                    let _ = window.navigate(home);
                }
                continue;
            }
            if !close_on.is_empty() && at.path().starts_with(close_on) {
                reached = true;
                // A moment for the page to finish setting its cookies.
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                let _ = window.destroy();
                break;
            }
        }
        let _ = app.emit("freedomia://closed", Closed { reached });
    });
    Ok(())
}

/// The wallet must be open: Spend isn't reachable from the lock screen.
async fn unlocked(state: &AppState) -> Result<()> {
    state.check_screen()?;
    if state.inner.lock().await.is_none() {
        return Err(Error::Locked);
    }
    Ok(())
}

#[tauri::command]
pub async fn freedomia_state(state: State<'_, AppState>) -> Result<View> {
    view(&state).await
}

/// What opening the view came to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    /// The view has already closed again (phones: this answers when it
    /// closes). Computers answer at once and say `freedomia://closed` later.
    pub closed: bool,
    /// The dashboard was reached before it closed.
    pub reached: bool,
}

/// Open Freedomia's own page in its view: `signin`, or `dashboard`.
#[tauri::command]
pub async fn freedomia_open(app: AppHandle, state: State<'_, AppState>, page: String) -> Result<Opened> {
    unlocked(&state).await?;
    let (url, close_on) = page_url(&page)?;
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let view = app.state::<tauri_plugin_siteview::SiteView<tauri::Wry>>();
        // With Tor on, the page goes through Tor too, or doesn't open.
        let tor_port = match sessions_tor::route::current() {
            sessions_tor::route::Route::Direct => None,
            sessions_tor::route::Route::Tor { port } => Some(port),
            sessions_tor::route::Route::Blocked(why) => {
                return Err(Error::Invalid(format!("Tor is on but isn't running, so Freedomia's page wasn't opened ({why})")));
            }
        };
        let reached = view.open(&url, &["freedomia.io"], close_on, tor_port).await.map_err(Error::Invalid)?;
        state.freedomia.note(format!("view closed: {page}, dashboard reached: {reached}"));
        Ok(Opened { closed: true, reached })
    }
    #[cfg(desktop)]
    {
        open_window(&app, &url, close_on)?;
        Ok(Opened { closed: false, reached: false })
    }
    #[cfg(not(any(target_os = "android", desktop)))]
    {
        let _ = (app, url, close_on);
        Err(Error::Invalid("Freedomia isn't available on this device yet".into()))
    }
}

/// Ask Freedomia for the cards and balances now (the refresh button, and
/// once after signing in).
#[tauri::command]
pub async fn freedomia_refresh(app: AppHandle, state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    let live = live_cookie(&app).await;
    refresh_at(&state, freedomia::SITE, live).await
}

/// Sign out on this device: the web view forgets Freedomia, and so does the wallet.
#[tauri::command]
pub async fn freedomia_sign_out(app: AppHandle, state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    clear_cookies(&app).await;
    forget(&state).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const CARDS: &str = include_str!("../../../../crates/sessions-spend/tests/fixtures/freedomia-cards.json");
    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    /// A stand-in for Freedomia. `ok` decides whether it accepts the sign-in.
    fn server(ok: std::sync::Arc<std::sync::atomic::AtomicBool>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(request);
                let (status, body) = if !ok.load(std::sync::atomic::Ordering::SeqCst) {
                    (401, r#"{"error":"Unauthorized"}"#.to_string())
                } else if path == "/api/cards" {
                    (200, CARDS.to_string())
                } else if path.ends_with("0001") {
                    (200, r#"{"available_credit":364.367706}"#.to_string())
                } else if path.ends_with("0002") {
                    (200, r#"{"available_credit":32.58}"#.to_string())
                } else {
                    (404, "{}".to_string())
                };
                let _ = write!(stream, "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        (base, asked)
    }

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

    /// Lets a second tap through without waiting out the gap.
    fn rested(state: &AppState) {
        state.freedomia.asked_at.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    #[tokio::test]
    async fn signing_in_refreshing_and_running_out() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let accepts = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (base, asked) = server(accepts.clone());

        // Nothing yet, and nothing is asked of Freedomia without a sign-in.
        let empty = refresh_at(&state, &base, None).await.unwrap();
        assert_eq!(empty, View { signed_in: false, cards: vec![], total: None, updated_at: 0 });
        assert_eq!(asked.lock().unwrap().len(), 0);

        // Signed in: one request for the list, one per card.
        let first = refresh_at(&state, &base, Some("session=abc".into())).await.unwrap();
        assert!(first.signed_in);
        assert_eq!(first.cards.len(), 2);
        assert_eq!(first.cards[0].balance, Some(364.367706));
        assert_eq!(first.cards[1].balance, Some(32.58));
        assert!((first.total.unwrap() - 396.947706).abs() < 1e-9);
        assert!(first.updated_at > 0);
        assert_eq!(asked.lock().unwrap().len(), 3);
        assert!(asked.lock().unwrap().iter().all(|r| r.to_ascii_lowercase().contains("cookie: session=abc")));

        // A tap right after is answered from what's here.
        let again = refresh_at(&state, &base, Some("session=abc".into())).await.unwrap();
        assert_eq!(again, first);
        assert_eq!(asked.lock().unwrap().len(), 3);

        // On disk it's sealed: no address, no cookie, no card id in the clear.
        let raw = std::fs::read(state.paths.freedomia()).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("freedomia.io") && !text.contains("session=abc") && !text.contains("cmexample"));

        // The web view's store can't be read: the copy kept here is used.
        rested(&state);
        let from_copy = refresh_at(&state, &base, None).await.unwrap();
        assert!(from_copy.signed_in);
        assert_eq!(asked.lock().unwrap().len(), 6);

        // After a restart it's all still here, without asking.
        drop(state);
        let state = wallet(dir.path()).await;
        let kept = view(&state).await.unwrap();
        assert!(kept.signed_in && kept.cards.len() == 2 && kept.total.is_some());
        assert_eq!(asked.lock().unwrap().len(), 6);

        // Freedomia stops accepting the sign-in: signed out, balances gone,
        // the cards and their addresses stay for topping up.
        accepts.store(false, std::sync::atomic::Ordering::SeqCst);
        let out = refresh_at(&state, &base, Some("session=abc".into())).await.unwrap();
        assert!(!out.signed_in);
        assert_eq!(out.total, None);
        assert_eq!(out.cards.len(), 2);
        assert_eq!(out.cards[0].address.as_deref(), Some("satoshi99@freedomia.io"));
        assert!(out.cards.iter().all(|c| c.balance.is_none()));
        // The cookie that ran out isn't tried again.
        let before = asked.lock().unwrap().len();
        let still = refresh_at(&state, &base, None).await.unwrap();
        assert!(!still.signed_in);
        assert_eq!(asked.lock().unwrap().len(), before);

        // Signing out here removes the file.
        let gone = forget(&state).await.unwrap();
        assert_eq!(gone, View { signed_in: false, cards: vec![], total: None, updated_at: 0 });
        assert!(!state.paths.freedomia().exists());
        // Twice is fine.
        forget(&state).await.unwrap();
    }

    #[tokio::test]
    async fn a_failed_refresh_leaves_what_is_here() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let (base, _) = server(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let first = refresh_at(&state, &base, Some("session=abc".into())).await.unwrap();
        // Nothing listening at this address: offline.
        rested(&state);
        let offline = refresh_at(&state, "http://127.0.0.1:9", Some("session=abc".into())).await;
        assert!(offline.is_err());
        assert_eq!(view(&state).await.unwrap(), first);
        // The support details hold shapes and cookie names, no values.
        let notes = state.freedomia.notes().join("\n");
        assert!(notes.contains("cookies: session") && notes.contains("cards: {"), "{notes}");
        assert!(!notes.contains("abc") && !notes.contains("satoshi") && !notes.contains("364"), "{notes}");
    }

    #[tokio::test]
    async fn locked_means_nothing_is_read_or_asked() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().to_path_buf(), None);
        assert!(view(&state).await.is_err());
        assert!(refresh_at(&state, "http://127.0.0.1:9", Some("session=abc".into())).await.is_err());
        assert!(forget(&state).await.is_err());
    }

    #[test]
    fn only_the_two_pages_open() {
        assert_eq!(page_url("signin").unwrap(), ("https://www.freedomia.io/signin".to_string(), "/dashboard"));
        assert_eq!(page_url("dashboard").unwrap(), ("https://www.freedomia.io/dashboard".to_string(), ""));
        assert!(page_url("https://evil.example").is_err());
    }

    #[cfg(desktop)]
    #[test]
    fn the_window_never_loads_the_wallet_itself() {
        let ok = |u: &str| may_load(&u.parse().unwrap());
        assert!(ok("https://www.freedomia.io/signin"));
        assert!(ok("https://challenges.example.com/frame"));
        assert!(ok("about:blank"));
        assert!(!ok("tauri://localhost/"));
        assert!(!ok("http://tauri.localhost/"));
        assert!(!ok("https://tauri.localhost/"));
        assert!(!ok("http://www.freedomia.io/"));
        assert!(!ok("file:///etc/passwd"));
        assert!(!ok("javascript:alert(1)"));
    }
}
