//! Tor for the wallet: an in-process Tor client (Arti) that listens on a
//! local SOCKS5 port.
//!
//! Everything in the wallet that should go through Tor is pointed at
//! `socks5h://127.0.0.1:<port>`: hostnames (onion addresses included) are
//! handed to Tor unresolved, so no DNS lookup ever leaves the device.
//!
//! * [`start`] binds the port at once and connects to Tor in the background;
//!   connections made before Tor is ready simply wait for it.
//! * The SOCKS username/password pair is used only to keep things apart:
//!   connections with different pairs never share a Tor circuit, connections
//!   with the same pair may.
//! * Only `127.0.0.1` is listened on, and only `CONNECT` is served.
//!
//! The C ABI at the bottom (`tor_bridge_call` / `tor_bridge_free`) is what
//! the wallet loads; the Rust functions are used by the tests and the probe.

mod socks;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use arti_client::config::CfgPath;
use arti_client::{IsolationToken, TorClient, TorClientConfig};
use futures::StreamExt;
use serde::Serialize;
use tor_rtcompat::PreferredRuntime;

pub(crate) type Client = Arc<TorClient<PreferredRuntime>>;

/// Where Tor is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not running.
    Off,
    /// Running, still connecting to the Tor network.
    Starting,
    /// Connected: traffic can flow.
    Ready,
    /// Couldn't start; see `error`.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: State,
    /// How far connecting has got, 0 to 100.
    pub progress: u8,
    /// The local SOCKS5 port, while running.
    pub port: Option<u16>,
    /// Why it failed or is held up, in plain words.
    pub error: Option<String>,
}

struct Running {
    port: u16,
    progress: Arc<AtomicU8>,
    ready: Arc<std::sync::atomic::AtomicBool>,
    note: Arc<Mutex<Option<String>>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        // Arti's TLS needs a crypto provider chosen once per process. `ring`
        // is what the wallet itself uses; its replacement needs a C toolchain
        // set-up we don't have on every target yet.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tor-bridge")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

fn config(dir: &Path) -> Result<TorClientConfig, String> {
    let mut b = TorClientConfig::builder();
    b.storage()
        .cache_dir(CfgPath::new_literal(dir.join("cache")))
        .state_dir(CfgPath::new_literal(dir.join("state")));
    b.address_filter().allow_onion_addrs(true);
    b.build().map_err(|e| format!("Tor settings: {e}"))
}

/// Start Tor, keeping its files in `dir`, and return the local SOCKS5 port.
/// Already running: returns the port it has.
pub fn start(dir: &Path) -> Result<u16, String> {
    let mut slot = RUNNING.lock().map_err(|_| "Tor state is poisoned".to_string())?;
    if let Some(r) = slot.as_ref() {
        return Ok(r.port);
    }
    *LAST_ERROR.lock().unwrap() = None;
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create Tor's folder: {e}"))?;
    let cfg = config(dir)?;
    let rt = runtime();
    let _guard = rt.enter();

    let client: Client = TorClient::builder()
        .config(cfg)
        .create_unbootstrapped()
        .map_err(|e| format!("Couldn't set up Tor: {e}"))?;

    let listener = rt
        .block_on(tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))))
        .map_err(|e| format!("Couldn't open a local port for Tor: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();

    let progress = Arc::new(AtomicU8::new(0));
    let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let note: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // Progress, for the status line.
    let mut events = client.bootstrap_events();
    let (p, r, n) = (progress.clone(), ready.clone(), note.clone());
    let watch = rt.spawn(async move {
        while let Some(s) = events.next().await {
            p.store((s.as_frac() * 100.0).round().clamp(0.0, 100.0) as u8, Ordering::Relaxed);
            r.store(s.ready_for_traffic(), Ordering::Relaxed);
            *n.lock().unwrap() = s.blocked().map(|b| b.to_string());
        }
    });

    // Connect in the background, retrying: a phone may start with no network.
    let boot = client.clone();
    let n = note.clone();
    let connect = rt.spawn(async move {
        let mut wait = 2u64;
        loop {
            match boot.bootstrap().await {
                Ok(()) => return,
                Err(e) => {
                    *n.lock().unwrap() = Some(format!("Couldn't reach the Tor network: {e}"));
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                    wait = (wait * 2).min(60);
                }
            }
        }
    });

    let serve = rt.spawn(socks::serve(listener, socks::TorDialer { client, isolation: Isolation::default() }));

    *slot = Some(Running { port, progress, ready, note, tasks: vec![watch, connect, serve] });
    Ok(port)
}

/// Stop Tor and close the local port. Open connections are dropped.
pub fn stop() {
    if let Ok(mut slot) = RUNNING.lock() {
        if let Some(r) = slot.take() {
            for t in r.tasks {
                t.abort();
            }
        }
    }
}

pub fn status() -> Status {
    let slot = RUNNING.lock().unwrap();
    match slot.as_ref() {
        None => {
            let error = LAST_ERROR.lock().unwrap().clone();
            Status { state: if error.is_some() { State::Failed } else { State::Off }, progress: 0, port: None, error }
        }
        Some(r) => {
            let ready = r.ready.load(Ordering::Relaxed);
            Status {
                state: if ready { State::Ready } else { State::Starting },
                progress: r.progress.load(Ordering::Relaxed),
                port: Some(r.port),
                error: if ready { None } else { r.note.lock().unwrap().clone() },
            }
        }
    }
}

/// A SOCKS username/password pair.
type Pair = (Vec<u8>, Vec<u8>);

/// Keeps connections apart: one Tor isolation group per SOCKS
/// username/password pair, and one shared by connections that give none.
#[derive(Clone)]
pub(crate) struct Isolation {
    groups: Arc<Mutex<HashMap<Pair, IsolationToken>>>,
    shared: IsolationToken,
}

impl Default for Isolation {
    fn default() -> Self {
        Isolation { groups: Arc::default(), shared: IsolationToken::new() }
    }
}

impl Isolation {
    /// Most groups remembered at once; beyond it the oldest are forgotten
    /// wholesale (their connections just get fresh circuits next time).
    const MAX_GROUPS: usize = 4096;

    pub(crate) fn token(&self, auth: Option<Pair>) -> IsolationToken {
        match auth {
            None => self.shared,
            Some(pair) => {
                let mut g = self.groups.lock().unwrap();
                if g.len() >= Self::MAX_GROUPS && !g.contains_key(&pair) {
                    g.clear();
                }
                *g.entry(pair).or_insert_with(IsolationToken::new)
            }
        }
    }
}

// ---------------------------------------------------------------- C ABI

#[derive(serde::Deserialize)]
struct Request {
    method: String,
    #[serde(default)]
    args: serde_json::Value,
}

fn handle(raw: &str) -> serde_json::Value {
    let req: Request = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(e) => return serde_json::json!({ "error": format!("bad request: {e}") }),
    };
    match req.method.as_str() {
        "start" => {
            let Some(dir) = req.args.get("dir").and_then(|d| d.as_str()) else {
                return serde_json::json!({ "error": "start needs a dir" });
            };
            match start(&PathBuf::from(dir)) {
                Ok(port) => serde_json::json!({ "ok": { "port": port } }),
                Err(e) => {
                    *LAST_ERROR.lock().unwrap() = Some(e.clone());
                    serde_json::json!({ "error": e })
                }
            }
        }
        "stop" => {
            stop();
            serde_json::json!({ "ok": {} })
        }
        "status" => serde_json::json!({ "ok": status() }),
        "version" => serde_json::json!({ "ok": { "bridge": env!("CARGO_PKG_VERSION") } }),
        other => serde_json::json!({ "error": format!("unknown method {other}") }),
    }
}

/// One JSON request in (`{"method": "...", "args": {...}}`), one JSON answer
/// out (`{"ok": ...}` or `{"error": "..."}`). The answer must be handed back
/// to [`tor_bridge_free`].
///
/// # Safety
/// `request` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn tor_bridge_call(request: *const std::ffi::c_char) -> *mut std::ffi::c_char {
    let answer = std::panic::catch_unwind(|| {
        if request.is_null() {
            return serde_json::json!({ "error": "no request" });
        }
        // SAFETY: the caller passes a valid C string.
        let raw = unsafe { std::ffi::CStr::from_ptr(request) }.to_string_lossy().into_owned();
        handle(&raw)
    })
    .unwrap_or_else(|_| serde_json::json!({ "error": "Tor stopped unexpectedly" }));
    std::ffi::CString::new(answer.to_string())
        .map(|c| c.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Free an answer returned by [`tor_bridge_call`].
///
/// # Safety
/// `answer` must come from `tor_bridge_call` and be freed once.
#[no_mangle]
pub unsafe extern "C" fn tor_bridge_free(answer: *mut std::ffi::c_char) {
    if !answer.is_null() {
        // SAFETY: allocated by CString::into_raw in tor_bridge_call.
        drop(unsafe { std::ffi::CString::from_raw(answer) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_pair_shares_a_group_and_different_pairs_do_not() {
        let iso = Isolation::default();
        let a = iso.token(Some((b"a".to_vec(), b"1".to_vec())));
        let a2 = iso.token(Some((b"a".to_vec(), b"1".to_vec())));
        let b = iso.token(Some((b"b".to_vec(), b"1".to_vec())));
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(iso.token(None), iso.token(None));
        assert_ne!(iso.token(None), a);
    }

    #[test]
    fn unknown_methods_and_bad_json_are_errors_not_panics() {
        assert!(handle("not json")["error"].is_string());
        assert!(handle(r#"{"method":"nope"}"#)["error"].is_string());
        assert!(handle(r#"{"method":"start"}"#)["error"].is_string());
        assert_eq!(handle(r#"{"method":"status"}"#)["ok"]["state"], "off");
    }
}
