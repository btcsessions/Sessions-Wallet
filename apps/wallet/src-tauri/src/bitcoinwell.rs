//! Bitcoin Well on the Buy/Sell screen: buying by Interac e-Transfer and
//! selling to the bank, in Canada (the checks are in
//! `sessions_spend::bitcoinwell`).
//!
//! Nothing here talks to Bitcoin Well.
//! * **Sell** is the normal pay sheet on `<welltag>@sell.btcw.app`. The
//!   welltag is the one thing the user types in, once.
//! * **Buy** needs no set-up here. Its screen is three steps: tell Bitcoin
//!   Well to send e-Transfer buys to this wallet's Lightning address (once;
//!   the wallet remembers the address the user said they gave), read the
//!   e-Transfer instructions on Bitcoin Well's own buy page, and send the
//!   e-Transfer from the bank's app (phones only: the user picks the app
//!   from the apps on the phone, once).
//!
//! What's kept, and where:
//! * `bitcoinwell.bin`: the welltag, the Lightning address the user said
//!   Bitcoin Well has, and the banking app picked. Sealed with the key that
//!   seals the rest of what stays on this device. Not in the backup, not
//!   synced: each device is set up for itself.
//! * Until 0.1.90 it also held pasted e-Transfer details (recipient,
//!   question, answer, message) and a bank link. The first read on a newer
//!   version writes the file again without them: nothing for the user to do.
//! * The list of apps on the phone is asked for when the picker opens, goes
//!   to the screen and nowhere else, and isn't kept.

use serde::Serialize;
use sessions_core::{Error, Result};
use sessions_spend::bitcoinwell::{self, Details};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::config::write_atomic;
use crate::state::{AppState, Paths};

/// Binds `bitcoinwell.bin` to its purpose.
const LOCAL_LABEL: &[u8] = b"bitcoinwell-local";

/// One change to `bitcoinwell.bin` at a time.
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl Paths {
    /// This device's Bitcoin Well details (sealed; local).
    fn bitcoinwell(&self) -> std::path::PathBuf {
        self.root.join("bitcoinwell.bin")
    }
}

fn write(state: &AppState, key: &sessions_spend::cards::CardKey, details: &Details) -> Result<()> {
    if details.is_empty() {
        return match std::fs::remove_file(state.paths.bitcoinwell()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Storage(e.to_string())),
        };
    }
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(details).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.bitcoinwell(), &key.seal(LOCAL_LABEL, &plain)?)
}

/// What's kept. A file from 0.1.90 or earlier is written again here without
/// its pasted e-Transfer details and bank link (call with `GATE` held).
fn load(state: &AppState, key: &sessions_spend::cards::CardKey) -> Details {
    let Some(plain) = std::fs::read(state.paths.bitcoinwell())
        .ok()
        .and_then(|sealed| key.open(LOCAL_LABEL, &sealed).ok())
    else {
        return Details::default();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&plain) else {
        return Details::default();
    };
    let old = bitcoinwell::had_pasted_details(&value);
    let details: Details = serde_json::from_value(value).unwrap_or_default();
    if old {
        // Best effort: if it can't be written now, the next read tries again.
        let _ = write(state, key, &details);
    }
    details
}

/// `bitcoinwell_state`: what the tile and the sheets draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// A welltag has been saved: selling is set up.
    pub set_up: bool,
    pub welltag: String,
    /// The Lightning address that sells whatever is paid to it.
    pub sell_address: Option<String>,
    /// The Lightning address the user said Bitcoin Well sends buys to.
    pub buys_to: Option<String>,
    /// The name of the banking app picked on this phone.
    pub bank_app: Option<String>,
}

fn view_of(d: &Details) -> View {
    View {
        set_up: d.is_set_up(),
        welltag: d.welltag.clone(),
        sell_address: d.sell_address(),
        buys_to: d.buys_to.clone(),
        bank_app: d.bank_app.as_ref().map(|a| a.label.clone()),
    }
}

pub async fn view(state: &AppState) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    Ok(view_of(&load(state, &key)))
}

/// Change what's kept, leaving the rest as it is.
async fn change(state: &AppState, f: impl FnOnce(&mut Details) -> Result<()>) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    let mut details = load(state, &key);
    f(&mut details)?;
    write(state, &key, &details)?;
    Ok(view_of(&details))
}

/// Keep the welltag (selling). What's kept for buying stays.
pub async fn store_welltag(state: &AppState, typed: &str) -> Result<View> {
    let welltag = bitcoinwell::welltag(typed)?;
    change(state, |d| {
        d.welltag = welltag;
        Ok(())
    })
    .await
}

/// The user says Bitcoin Well now sends e-Transfer buys to this Lightning
/// address (`None`: they want to go through that step again).
pub async fn store_buys_to(state: &AppState, address: Option<&str>) -> Result<View> {
    let address = address.map(bitcoinwell::lightning_address).transpose()?;
    change(state, |d| {
        d.buys_to = address;
        Ok(())
    })
    .await
}

/// The banking app picked (`None`: pick again).
pub async fn store_bank_app(state: &AppState, app: Option<(&str, &str)>) -> Result<View> {
    let app = app.map(|(package, label)| bitcoinwell::bank_app(package, label)).transpose()?;
    change(state, |d| {
        d.bank_app = app;
        Ok(())
    })
    .await
}

/// Forget selling on this device: the welltag goes; buying stays as it is.
pub async fn forget(state: &AppState) -> Result<View> {
    change(state, |d| {
        d.welltag.clear();
        Ok(())
    })
    .await
}

/// The wallet must be open: this isn't reachable from the lock screen.
async fn unlocked(state: &AppState) -> Result<()> {
    state.check_screen()?;
    if state.inner.lock().await.is_none() {
        return Err(Error::Locked);
    }
    Ok(())
}

#[tauri::command]
pub async fn bitcoinwell_state(state: State<'_, AppState>) -> Result<View> {
    view(&state).await
}

#[tauri::command]
pub async fn bitcoinwell_save(state: State<'_, AppState>, welltag: String) -> Result<View> {
    unlocked(&state).await?;
    store_welltag(&state, &welltag).await
}

#[tauri::command]
pub async fn bitcoinwell_forget(state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    forget(&state).await
}

#[tauri::command]
pub async fn bitcoinwell_buys_to(state: State<'_, AppState>, address: Option<String>) -> Result<View> {
    unlocked(&state).await?;
    store_buys_to(&state, address.as_deref()).await
}

/// The apps on this phone that can be opened, by name, for picking the
/// banking app. Empty on a computer. Never kept, never sent anywhere.
#[tauri::command]
pub async fn bitcoinwell_apps(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<tauri_plugin_files::PhoneApp>> {
    unlocked(&state).await?;
    let mut apps = app
        .state::<tauri_plugin_files::Files<tauri::Wry>>()
        .apps()
        .await
        .map_err(|e| Error::Invalid(format!("Couldn't list the apps on this phone ({e})")))?;
    apps.retain(|a| bitcoinwell::bank_app(&a.package, &a.label).is_ok());
    apps.sort_by_cached_key(|a| (a.label.to_lowercase(), a.package.clone()));
    Ok(apps)
}

/// Remember the banking app (`None`: forget it, to pick another).
#[tauri::command]
pub async fn bitcoinwell_bank_app(state: State<'_, AppState>, package: Option<String>, label: Option<String>) -> Result<View> {
    unlocked(&state).await?;
    match package {
        Some(package) => store_bank_app(&state, Some((&package, label.as_deref().unwrap_or("")))).await,
        None => store_bank_app(&state, None).await,
    }
}

/// Open the banking app picked on this phone. Only the saved app can be
/// opened. If it's gone (uninstalled), the pick is forgotten and the answer
/// says to pick again.
#[tauri::command]
pub async fn bitcoinwell_open_bank(app: AppHandle, state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    let key = crate::spend::local_key(&state).await?;
    let picked = {
        let _gate = GATE.lock().await;
        load(&state, &key).bank_app
    }
    .ok_or_else(|| Error::Invalid("Pick your banking app first".into()))?;
    let opened = app
        .state::<tauri_plugin_files::Files<tauri::Wry>>()
        .open_app(&picked.package)
        .await
        .map_err(|e| Error::Invalid(format!("Couldn't open {} ({e})", picked.label)))?;
    if !opened {
        store_bank_app(&state, None).await?;
        return Err(Error::Invalid(format!("{} isn't on this phone any more. Pick your banking app again.", picked.label)));
    }
    view(&state).await
}

/// Open one of Bitcoin Well's own pages in the browser (or its installed
/// web app, where the phone hands the address to it): `buy` for the
/// e-Transfer instructions, `wallets` for where buys are sent.
#[tauri::command]
pub async fn bitcoinwell_open_site(app: AppHandle, state: State<'_, AppState>, page: String) -> Result<()> {
    unlocked(&state).await?;
    let url = match page.as_str() {
        "buy" => bitcoinwell::BUY_PAGE,
        "wallets" => bitcoinwell::WALLETS_PAGE,
        _ => return Err(Error::Invalid("No such page".into())),
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| Error::Invalid(format!("Couldn't open the browser ({e})")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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

    fn on_disk(state: &AppState) -> String {
        String::from_utf8_lossy(&std::fs::read(state.paths.bitcoinwell()).unwrap()).into_owned()
    }

    #[tokio::test]
    async fn kept_sealed_read_back_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;

        // Nothing yet, and no file.
        let empty = view(&state).await.unwrap();
        assert!(!empty.set_up);
        assert_eq!((empty.sell_address.clone(), empty.buys_to.clone(), empty.bank_app.clone()), (None, None, None));
        assert!(!state.paths.bitcoinwell().exists());

        // Buying needs no welltag: the step-one tick and the bank app are kept on their own.
        let ticked = store_buys_to(&state, Some(" Sessions@breez.tips ")).await.unwrap();
        assert!(!ticked.set_up);
        assert_eq!(ticked.buys_to.as_deref(), Some("sessions@breez.tips"));
        let banked = store_bank_app(&state, Some(("ca.example.bank", "Prairie Bank"))).await.unwrap();
        assert_eq!(banked.bank_app.as_deref(), Some("Prairie Bank"));
        assert_eq!(banked.buys_to.as_deref(), Some("sessions@breez.tips"));

        // Selling: the welltag, typed as the whole address. Buying is left as it was.
        let saved = store_welltag(&state, "Satoshi123@sell.btcw.app").await.unwrap();
        assert!(saved.set_up);
        assert_eq!(saved.welltag, "satoshi123");
        assert_eq!(saved.sell_address.as_deref(), Some("satoshi123@sell.btcw.app"));
        assert_eq!((saved.buys_to.as_deref(), saved.bank_app.as_deref()), (Some("sessions@breez.tips"), Some("Prairie Bank")));

        // On disk it's sealed: nothing of it in the clear.
        let text = on_disk(&state);
        assert!(!text.contains("satoshi123") && !text.contains("breez") && !text.contains("example.bank") && !text.contains("Prairie"));

        // After a restart it's all still here.
        drop(state);
        let state = wallet(dir.path()).await;
        assert_eq!(view(&state).await.unwrap(), saved);

        // Something that can't be one changes nothing.
        assert!(store_welltag(&state, "someone@breez.tips").await.is_err());
        assert!(store_buys_to(&state, Some("not an address")).await.is_err());
        assert!(store_bank_app(&state, Some(("https://bank.example.ca", "Bank"))).await.is_err());
        assert_eq!(view(&state).await.unwrap(), saved);

        // "Change" on step one, and "Use a different app".
        assert_eq!(store_buys_to(&state, None).await.unwrap().buys_to, None);
        assert_eq!(store_bank_app(&state, None).await.unwrap().bank_app, None);

        // Removing selling forgets the welltag; with nothing else kept, the file goes.
        let gone = forget(&state).await.unwrap();
        assert!(!gone.set_up);
        assert!(!state.paths.bitcoinwell().exists());
        // Forgetting twice is fine.
        assert!(forget(&state).await.is_ok());
        assert_eq!(view(&state).await.unwrap(), gone);

        // With buying still in use, removing selling keeps the buying side.
        store_welltag(&state, "satoshi123").await.unwrap();
        store_buys_to(&state, Some("sessions@breez.tips")).await.unwrap();
        let kept = forget(&state).await.unwrap();
        assert!(!kept.set_up && kept.buys_to.is_some());
        assert!(state.paths.bitcoinwell().exists());
    }

    /// An install from 0.1.90 or earlier: on update, the pasted e-Transfer
    /// details and the bank link are deleted from the device at the first
    /// read, with nothing for the user to do. The welltag stays.
    #[tokio::test]
    async fn an_update_deletes_the_pasted_details() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let key = crate::spend::local_key(&state).await.unwrap();
        let old = br#"{"welltag":"satoshi123","sendTo":"buy@example.ca","question":"What is your Welltag?","answer":"Blue Heron 42","message":"satoshi123","bankLink":"https://bank.example.ca/login"}"#;
        write_atomic(&state.paths.bitcoinwell(), &key.seal(LOCAL_LABEL, old).unwrap()).unwrap();
        let before = std::fs::read(state.paths.bitcoinwell()).unwrap();

        let seen = view(&state).await.unwrap();
        assert!(seen.set_up);
        assert_eq!(seen.sell_address.as_deref(), Some("satoshi123@sell.btcw.app"));
        assert_eq!((seen.buys_to, seen.bank_app), (None, None));

        // The file was written again, and what's in it now has none of them.
        let after = std::fs::read(state.paths.bitcoinwell()).unwrap();
        assert_ne!(before, after);
        let plain = String::from_utf8(key.open(LOCAL_LABEL, &after).unwrap().to_vec()).unwrap();
        assert_eq!(plain, r#"{"welltag":"satoshi123"}"#);

        // A second read leaves it alone.
        view(&state).await.unwrap();
        assert_eq!(std::fs::read(state.paths.bitcoinwell()).unwrap(), after);

        // Only pasted details and no welltag: nothing is left to keep, so no file.
        let only = br#"{"welltag":"","bankLink":"https://bank.example.ca/login"}"#;
        write_atomic(&state.paths.bitcoinwell(), &key.seal(LOCAL_LABEL, only).unwrap()).unwrap();
        assert!(!view(&state).await.unwrap().set_up);
        assert!(!state.paths.bitcoinwell().exists());
    }
}
