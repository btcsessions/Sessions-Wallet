//! Bitcoin Well on the Buy/Sell screen: buying by Interac e-Transfer and
//! selling to the bank, in Canada (the checks are in
//! `sessions_spend::bitcoinwell`).
//!
//! Nothing here talks to Bitcoin Well. The user copies their welltag and
//! their e-Transfer details out of their own Bitcoin Well account once, and
//! the wallet keeps them so that:
//! * **Sell** is the normal pay sheet on `<welltag>@sell.btcw.app`;
//! * **Buy** shows the e-Transfer details with copy buttons, and opens the
//!   user's bank.
//!
//! What's kept, and where:
//! * `bitcoinwell.bin`: the welltag, the e-Transfer recipient, security
//!   question, answer and message, and the bank link. Sealed with the key
//!   that seals the rest of what stays on this device. Not in the backup,
//!   not synced: each device is set up for itself.

use serde::Serialize;
use sessions_core::{Error, Result};
use sessions_spend::bitcoinwell::{self, Details, Edit};
use tauri::{AppHandle, State};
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

fn load(state: &AppState, key: &sessions_spend::cards::CardKey) -> Details {
    std::fs::read(state.paths.bitcoinwell())
        .ok()
        .and_then(|sealed| key.open(LOCAL_LABEL, &sealed).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

/// `bitcoinwell_state`: what the tile and the sheets draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// A welltag has been saved.
    pub set_up: bool,
    pub welltag: String,
    /// The Lightning address that sells whatever is paid to it.
    pub sell_address: Option<String>,
    pub send_to: Option<String>,
    pub question: Option<String>,
    pub answer: Option<String>,
    pub message: Option<String>,
    pub bank_link: Option<String>,
}

fn view_of(d: &Details) -> View {
    View {
        set_up: d.is_set_up(),
        welltag: d.welltag.clone(),
        sell_address: d.sell_address(),
        send_to: d.send_to.clone(),
        question: d.question.clone(),
        answer: d.answer.clone(),
        message: d.message.clone(),
        bank_link: d.bank_link.clone(),
    }
}

pub async fn view(state: &AppState) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    Ok(view_of(&load(state, &key)))
}

/// Keep what the form holds, in place of what was here.
pub async fn store(state: &AppState, edit: &Edit) -> Result<View> {
    let details = bitcoinwell::details(edit)?;
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(&details).map_err(|e| Error::Storage(e.to_string()))?);
    write_atomic(&state.paths.bitcoinwell(), &key.seal(LOCAL_LABEL, &plain)?)?;
    Ok(view_of(&details))
}

/// Forget Bitcoin Well on this device.
pub async fn forget(state: &AppState) -> Result<View> {
    let _key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    match std::fs::remove_file(state.paths.bitcoinwell()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::Storage(e.to_string())),
    }
    Ok(view_of(&Details::default()))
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
pub async fn bitcoinwell_save(state: State<'_, AppState>, edit: Edit) -> Result<View> {
    unlocked(&state).await?;
    store(&state, &edit).await
}

#[tauri::command]
pub async fn bitcoinwell_forget(state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    forget(&state).await
}

/// Open the saved bank link in the browser (the bank's own app, where the
/// phone hands that address to it). Only the saved link can be opened.
#[tauri::command]
pub async fn bitcoinwell_open_bank(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    unlocked(&state).await?;
    let link = view(&state)
        .await?
        .bank_link
        .filter(|l| bitcoinwell::link_ok(l))
        .ok_or_else(|| Error::Invalid("Add your bank's sign-in page first".into()))?;
    app.opener()
        .open_url(link, None::<&str>)
        .map_err(|e| Error::Invalid(format!("Couldn't open the browser ({e})")))
}

/// Open Bitcoin Well's own site in the browser, to copy the details from.
#[tauri::command]
pub async fn bitcoinwell_open_site(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    unlocked(&state).await?;
    app.opener()
        .open_url(bitcoinwell::SITE, None::<&str>)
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

    fn typed() -> Edit {
        Edit {
            welltag: "Satoshi123@sell.btcw.app".into(),
            send_to: "buy@example.ca".into(),
            question: "What is your Welltag?".into(),
            answer: "Blue Heron 42".into(),
            message: "satoshi123".into(),
            bank_link: "bank.example.ca/login".into(),
        }
    }

    #[tokio::test]
    async fn kept_sealed_read_back_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;

        // Nothing yet.
        let empty = view(&state).await.unwrap();
        assert!(!empty.set_up);
        assert_eq!(empty.sell_address, None);

        let saved = store(&state, &typed()).await.unwrap();
        assert!(saved.set_up);
        assert_eq!(saved.welltag, "satoshi123");
        assert_eq!(saved.sell_address.as_deref(), Some("satoshi123@sell.btcw.app"));
        assert_eq!(saved.answer.as_deref(), Some("Blue Heron 42"));
        assert_eq!(saved.bank_link.as_deref(), Some("https://bank.example.ca/login"));

        // On disk it's sealed: nothing of it in the clear.
        let raw = std::fs::read(state.paths.bitcoinwell()).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("satoshi123") && !text.contains("Blue Heron") && !text.contains("example.ca"));

        // After a restart it's all still here.
        drop(state);
        let state = wallet(dir.path()).await;
        assert_eq!(view(&state).await.unwrap(), saved);

        // Something that can't be a welltag changes nothing.
        assert!(store(&state, &Edit { welltag: "someone@breez.tips".into(), ..typed() }).await.is_err());
        assert_eq!(view(&state).await.unwrap(), saved);

        // Saving again replaces the lot: an emptied line is gone.
        let fewer = store(&state, &Edit { answer: String::new(), bank_link: String::new(), ..typed() }).await.unwrap();
        assert_eq!((fewer.answer.clone(), fewer.bank_link.clone()), (None, None));
        assert_eq!(fewer.send_to.as_deref(), Some("buy@example.ca"));

        let gone = forget(&state).await.unwrap();
        assert!(!gone.set_up);
        assert!(!state.paths.bitcoinwell().exists());
        // Forgetting twice is fine.
        assert!(forget(&state).await.is_ok());
        assert_eq!(view(&state).await.unwrap(), gone);
    }
}
