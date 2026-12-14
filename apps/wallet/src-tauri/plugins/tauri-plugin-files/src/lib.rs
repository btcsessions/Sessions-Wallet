//! Save or share a file the wallet made (multisig wallet exports, PSBTs).
//!
//! Android: "Share" opens the share sheet (send it to Signal, Drive, Files…);
//! "Save" opens the system save-as screen. Desktop: saved to the Downloads
//! folder (share does the same).
//!
//! Also here, because it is the same kind of hand-off to another app: the
//! apps on the phone that can be opened, and opening one (Bitcoin Well's
//! "Open banking app"). Android only; a computer has neither.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("files")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            {
                let handle = _api.register_android_plugin("io.btcsessions.files", "FilesPlugin")?;
                app.manage(Files::<R> { handle });
            }
            #[cfg(not(target_os = "android"))]
            app.manage(Files::<R> {
                app: app.clone(),
            });
            Ok(())
        })
        .build()
}

pub struct Files<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: tauri::plugin::PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    app: tauri::AppHandle<R>,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Done {
    done: bool,
}

/// An app on the phone that has a launcher icon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneApp {
    /// `ca.example.bank`.
    pub package: String,
    /// Its name as the phone shows it.
    pub label: String,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Apps {
    apps: Vec<PhoneApp>,
}

/// What happened: `Ok(true)` saved or shared, `Ok(false)` the user backed
/// out, `Err` with a plain message.
pub type Outcome = Result<bool, String>;

#[cfg(target_os = "android")]
impl<R: Runtime> Files<R> {
    async fn call(&self, method: &str, filename: &str, mime: &str, content: &str) -> Outcome {
        self.handle
            .run_mobile_plugin_async::<Done>(
                method,
                serde_json::json!({ "filename": filename, "mime": mime, "content": content }),
            )
            .await
            .map(|d| d.done)
            .map_err(|e| match e {
                tauri::plugin::mobile::PluginInvokeError::InvokeRejected(r) => {
                    r.message.unwrap_or_else(|| "Couldn't save the file".into())
                }
                other => other.to_string(),
            })
    }

    pub async fn share(&self, filename: &str, mime: &str, content: &str) -> Outcome {
        self.call("share", filename, mime, content).await
    }

    pub async fn save(&self, filename: &str, mime: &str, content: &str) -> Outcome {
        self.call("save", filename, mime, content).await
    }

    /// The apps on the phone with a launcher icon (this one left out).
    pub async fn apps(&self) -> Result<Vec<PhoneApp>, String> {
        self.handle
            .run_mobile_plugin_async::<Apps>("apps", serde_json::json!({}))
            .await
            .map(|a| a.apps)
            .map_err(|e| match e {
                tauri::plugin::mobile::PluginInvokeError::InvokeRejected(r) => {
                    r.message.unwrap_or_else(|| "the phone didn't answer".into())
                }
                other => other.to_string(),
            })
    }

    /// Open an app by its package name. `Ok(false)`: it isn't installed.
    pub async fn open_app(&self, package: &str) -> Outcome {
        self.handle
            .run_mobile_plugin_async::<Done>("openApp", serde_json::json!({ "packageName": package }))
            .await
            .map(|d| d.done)
            .map_err(|e| match e {
                tauri::plugin::mobile::PluginInvokeError::InvokeRejected(r) => {
                    r.message.unwrap_or_else(|| "the phone didn't open it".into())
                }
                other => other.to_string(),
            })
    }
}

#[cfg(not(target_os = "android"))]
impl<R: Runtime> Files<R> {
    /// Desktop: into Downloads (a new name if one exists). Returns the path
    /// in the error-free case through `saved_to`.
    pub async fn save(&self, filename: &str, _mime: &str, content: &str) -> Outcome {
        let dir = self
            .app
            .path()
            .download_dir()
            .map_err(|e| format!("No Downloads folder: {e}"))?;
        let safe: String = filename
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "._- ".contains(c) { c } else { '_' })
            .collect();
        let mut path = dir.join(&safe);
        let mut n = 1;
        while path.exists() {
            let (stem, ext) = safe.rsplit_once('.').unwrap_or((safe.as_str(), ""));
            path = dir.join(if ext.is_empty() {
                format!("{stem} ({n})")
            } else {
                format!("{stem} ({n}).{ext}")
            });
            n += 1;
        }
        std::fs::write(&path, content).map_err(|e| format!("Couldn't save to {}: {e}", path.display()))?;
        Ok(true)
    }

    pub async fn share(&self, filename: &str, mime: &str, content: &str) -> Outcome {
        self.save(filename, mime, content).await
    }

    /// A computer has no list of apps to pick a bank's from.
    pub async fn apps(&self) -> Result<Vec<PhoneApp>, String> {
        Ok(Vec::new())
    }

    pub async fn open_app(&self, _package: &str) -> Outcome {
        Err("that only works on a phone".into())
    }
}
