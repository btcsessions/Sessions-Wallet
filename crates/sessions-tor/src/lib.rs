//! Tor, from the wallet's side.
//!
//! Tor itself lives in a library of its own (`native/tor-bridge`: Arti behind
//! a SOCKS5 port on this device), because Arti and the Spark SDK need
//! different versions of SQLite and one program can link only one. The app
//! loads that library when Tor is first asked for and talks to it in JSON,
//! the way the group-messaging bridge is used on desktop.
//!
//! This crate only loads the library and starts, stops and reports on Tor.
//! Sending the wallet's connections through the port is each connection's
//! own job. It is a crate of its own, without the app's windowing code, so
//! it can be tested anywhere.

use std::ffi::{c_char, CStr, CString};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

type CallFn = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type FreeFn = unsafe extern "C" fn(*mut c_char);

/// The loaded library. It is never unloaded: Tor runs threads of its own
/// inside it, and unloading code that threads are still running crashes the
/// program (seen on Windows).
struct Lib {
    call: CallFn,
    free: FreeFn,
}

#[cfg(target_os = "windows")]
pub const FILE: &str = "tor_bridge.dll";
#[cfg(target_os = "macos")]
pub const FILE: &str = "libtor_bridge.dylib";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const FILE: &str = "libtor_bridge.so";

/// What the Privacy page shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TorStatus {
    /// Is the Tor library in this build at all? `false`: the switch can't work here.
    pub available: bool,
    /// "off", "starting", "ready" or "failed".
    pub state: String,
    /// How far connecting has got, 0 to 100.
    pub progress: u8,
    /// The local SOCKS5 port, while running.
    pub port: Option<u16>,
    /// Why it failed or is held up, in plain words.
    pub error: Option<String>,
}

impl TorStatus {
    fn off(available: bool, error: Option<String>) -> Self {
        TorStatus { available, state: "off".into(), progress: 0, port: None, error }
    }
}

#[derive(Deserialize)]
struct BridgeStatus {
    state: String,
    progress: u8,
    port: Option<u16>,
    error: Option<String>,
}

pub struct Tor {
    /// Places the library may be, in order.
    candidates: Vec<PathBuf>,
    /// Tor's own files (its copy of the network directory, its guards).
    dir: PathBuf,
    lib: OnceLock<Option<Arc<Lib>>>,
}

const MISSING: &str = "Tor isn't included in this build of the app.";

impl Tor {
    /// `candidates`: places the library may be, in order (a bare file name
    /// is left for the system to find). `dir`: where Tor keeps its files.
    pub fn new(candidates: Vec<PathBuf>, dir: PathBuf) -> Self {
        Tor { candidates, dir, lib: OnceLock::new() }
    }

    fn lib(&self) -> Option<Arc<Lib>> {
        self.lib
            .get_or_init(|| {
                for path in &self.candidates {
                    // A bare name is for the system to find; anything else must exist.
                    if path.components().count() > 1 && !path.exists() {
                        continue;
                    }
                    // SAFETY: our own library, exporting the two functions
                    // with these exact C signatures.
                    let loaded = unsafe {
                        libloading::Library::new(path).and_then(|lib| {
                            let call = *lib.get::<CallFn>(b"tor_bridge_call\0")?;
                            let free = *lib.get::<FreeFn>(b"tor_bridge_free\0")?;
                            std::mem::forget(lib);
                            Ok(Lib { call, free })
                        })
                    };
                    match loaded {
                        Ok(l) => return Some(Arc::new(l)),
                        Err(e) => tracing::warn!("tor: couldn't load {}: {e}", path.display()),
                    }
                }
                None
            })
            .clone()
    }

    /// One request to the library. Quick: starting returns at once and
    /// connecting carries on inside the library.
    fn call(&self, method: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
        let lib = self.lib().ok_or_else(|| MISSING.to_string())?;
        let req = serde_json::json!({ "method": method, "args": args }).to_string();
        let c = CString::new(req).map_err(|e| e.to_string())?;
        // SAFETY: a valid C string in; the answer is a C string we copy and
        // hand back to the library to free.
        let raw = unsafe {
            let p = (lib.call)(c.as_ptr());
            if p.is_null() {
                return Err("Tor gave no answer".into());
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (lib.free)(p);
            s
        };
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("Tor's answer wasn't understood: {e}"))?;
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            return Err(e.to_string());
        }
        Ok(v.get("ok").cloned().unwrap_or(serde_json::Value::Null))
    }

    pub fn status(&self) -> TorStatus {
        if self.lib().is_none() {
            return TorStatus::off(false, None);
        }
        match self.call("status", serde_json::Value::Null).and_then(|v| serde_json::from_value::<BridgeStatus>(v).map_err(|e| e.to_string())) {
            Ok(s) => TorStatus { available: true, state: s.state, progress: s.progress, port: s.port, error: s.error },
            Err(e) => TorStatus::off(true, Some(e)),
        }
    }

    /// Start Tor if it isn't running. Returns as soon as the local port is
    /// open; `status` says when the network is reached.
    pub fn start(&self) -> Result<TorStatus, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("Couldn't make Tor's folder: {e}"))?;
        self.call("start", serde_json::json!({ "dir": self.dir }))?;
        Ok(self.status())
    }

    pub fn stop(&self) -> Result<TorStatus, String> {
        if self.lib().is_some() {
            self.call("stop", serde_json::Value::Null)?;
        }
        Ok(self.status())
    }

    /// The SOCKS5 address to send a connection through, once Tor is running.
    /// `socks5h`: names (and onion addresses) are resolved by Tor, never here.
    pub fn proxy(&self) -> Option<String> {
        self.status().port.map(|p| format!("socks5h://127.0.0.1:{p}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_the_library_says_so_and_stays_off() {
        let tor = Tor::new(vec![PathBuf::from("/nowhere/at/all/libtor_bridge.so")], std::env::temp_dir().join("sw-tor-none"));
        assert_eq!(tor.status(), TorStatus::off(false, None));
        assert_eq!(tor.start().unwrap_err(), MISSING);
        assert_eq!(tor.stop().unwrap(), TorStatus::off(false, None));
        assert!(tor.proxy().is_none());
    }

    /// With the real library (SESSIONS_TOR_BRIDGE_TEST points at it): it
    /// loads, starts with a port open, and stops. Reaching the Tor network
    /// is tested by the library's own probe, not here.
    #[test]
    fn the_real_library_loads_starts_and_stops() {
        let Ok(path) = std::env::var("SESSIONS_TOR_BRIDGE_TEST") else { return };
        let dir = std::env::temp_dir().join(format!("sw-tor-{}", std::process::id()));
        let tor = Tor::new(vec![PathBuf::from(path)], dir.clone());
        assert_eq!(tor.status(), TorStatus::off(true, None));
        eprintln!("loaded; starting");
        let s = tor.start().expect("starts");
        eprintln!("started: {s:?}");
        assert!(s.available && s.port.is_some(), "{s:?}");
        assert!(s.state == "starting" || s.state == "ready", "{s:?}");
        assert_eq!(tor.proxy(), s.port.map(|p| format!("socks5h://127.0.0.1:{p}")));
        // Starting again is not an error and keeps the same port.
        assert_eq!(tor.start().expect("again").port, s.port);
        assert_eq!(tor.stop().expect("stops").state, "off");
        eprintln!("stopped");
        let _ = std::fs::remove_dir_all(dir);
    }
}
