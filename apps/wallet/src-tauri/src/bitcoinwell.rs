//! Bitcoin Well on the Buy/Sell screen: buying by Interac e-Transfer and
//! selling to the bank, in Canada (the checks are in
//! `sessions_spend::bitcoinwell`).
//!
//! Nothing here talks to Bitcoin Well, and nothing here pays: every payment
//! is the normal pay sheet, which the person confirms.
//!
//! Since 0.1.114 everything is on-chain. Bitcoin Well switched Lightning off
//! (seen in Ben's own account, December 2026), and sats sent to a Lightning
//! sell address may not be retrievable, so the wallet no longer offers it
//! and refuses to pay one (`commands::parse`).
//! * **Buy**: Bitcoin Well is given a bitcoin address of this wallet (once;
//!   the wallet remembers the address the user said they gave), then the
//!   e-Transfer instructions on Bitcoin Well's buy page, then the bank's app.
//! * **Sell**: the on-chain sell address from Bitcoin Well, saved once.
//! * **Pay bills**: each payee has its own bitcoin address at Bitcoin Well;
//!   sending to it pays that bill. The wallet keeps the payees and what it
//!   sent to each.
//!
//! **Guarding saved addresses.** A saved address is where money goes for
//! months, so nothing may change one quietly:
//! * payees and the sell address are shared with linked devices (in the
//!   config, carried in the backup's `layouts`, see `backup::WELL`);
//! * but each device keeps, for itself and never synced, the address it last
//!   *confirmed* for each of them (`Details::confirmed`);
//! * an address is handed to the pay sheet only when it is exactly the one
//!   this device confirmed (`pay_target`). One that arrived by sync is
//!   confirmed here once first; one that differs, for any reason (an edit on
//!   another device, a bad merge, a tampered file, a bug), stops the payment
//!   and shows both.
//!
//! This catches silent swaps. It cannot stop software that controls the
//! phone or the app itself, the same as Send.
//!
//! What's kept, and where:
//! * the config's `well`: payees and the sell address. Synced.
//! * `bitcoinwell.bin`: the confirmed addresses, what was sent to each
//!   payee, the address buys go to, the banking app picked, and (unused
//!   since 0.1.114, kept in case Lightning returns) the welltag and the
//!   Lightning address for buys. Sealed with the key that seals the rest of
//!   what stays on this device. Not in the backup, not synced.
//! * Until 0.1.90 it also held pasted e-Transfer details (recipient,
//!   question, answer, message) and a bank link. The first read on a newer
//!   version writes the file again without them: nothing for the user to do.
//! * The list of apps on the phone is asked for when the picker opens, goes
//!   to the screen and nowhere else, and isn't kept.

use serde::Serialize;
use sessions_core::{Error, Result};
use sessions_spend::bitcoinwell::{self, BillPayment, BuysAddress, Confirmed, Details, Payee, SellAddress, Shared, Standing, SELL};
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
    /// The bitcoin address the user said Bitcoin Well sends buys to.
    pub buys_address: Option<BuysAddress>,
    /// The on-chain sell address, and where it stands on this device.
    pub sell: Option<Saved>,
    /// Bill payees, in the order they were added.
    pub payees: Vec<Saved>,
}

/// A saved address (a payee's, or the sell address) as a screen needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    /// A payee's id, or `sell`.
    pub id: String,
    pub name: String,
    pub biller: String,
    pub address: String,
    pub standing: Standing,
    /// What this device last confirmed, and when.
    pub confirmed: Option<Confirmed>,
    pub changed_at: u64,
    /// The last payment this device sent to it.
    pub last_paid: Option<u64>,
    pub payments: usize,
}

fn saved(id: &str, name: &str, biller: &str, address: &str, changed_at: u64, d: &Details) -> Saved {
    let confirmed = d.confirmed.get(id).cloned();
    let mine = d.history.iter().filter(|h| h.payee == id);
    Saved {
        id: id.to_string(),
        name: name.to_string(),
        biller: biller.to_string(),
        address: address.to_string(),
        standing: bitcoinwell::standing(address, confirmed.as_ref()),
        confirmed,
        changed_at,
        last_paid: mine.clone().map(|h| h.at).max(),
        payments: mine.count(),
    }
}

fn view_of(d: &Details, shared: &Shared) -> View {
    let mut payees: Vec<(&String, &Payee)> = shared.payees.iter().collect();
    payees.sort_by(|a, b| a.1.added_at.cmp(&b.1.added_at).then_with(|| a.0.cmp(b.0)));
    View {
        set_up: d.is_set_up(),
        welltag: d.welltag.clone(),
        sell_address: d.sell_address(),
        buys_to: d.buys_to.clone(),
        bank_app: d.bank_app.as_ref().map(|a| a.label.clone()),
        buys_address: d.buys_address.clone(),
        sell: shared.sell.as_ref().map(|s| saved(SELL, "", "", &s.address, s.changed_at, d)),
        payees: payees.into_iter().map(|(id, p)| saved(id, &p.name, &p.biller, &p.address, p.changed_at, d)).collect(),
    }
}

/// What linked devices share (see the top of this file).
async fn shared(state: &AppState) -> Result<Shared> {
    Ok(state.inner.lock().await.as_ref().ok_or(Error::Locked)?.config.well.clone())
}

pub async fn view(state: &AppState) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let shared = shared(state).await?;
    let _gate = GATE.lock().await;
    Ok(view_of(&load(state, &key), &shared))
}

/// Change what's kept on this device, leaving the rest as it is.
async fn change(state: &AppState, f: impl FnOnce(&mut Details) -> Result<()>) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let shared = shared(state).await?;
    let _gate = GATE.lock().await;
    let mut details = load(state, &key);
    f(&mut details)?;
    write(state, &key, &details)?;
    Ok(view_of(&details, &shared))
}

/// Change what linked devices share. Saved with the config, which is what
/// the backup picks up.
async fn change_shared<T>(state: &AppState, f: impl FnOnce(&mut Shared, bitcoin::Network) -> Result<T>) -> Result<T> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let mut well = u.config.well.clone();
    let out = f(&mut well, u.config.network.to_bitcoin())?;
    if u.config.well != well {
        u.config.well = well;
        state.save_config(&u.config)?;
    }
    Ok(out)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_id() -> String {
    let mut b = [0u8; 6];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// An address may be saved once: the same one under two names is a mistake
/// waiting to pay the wrong bill.
fn not_already_saved(shared: &Shared, address: &str, except: &str) -> Result<()> {
    if let Some((_, p)) = shared.payees.iter().find(|(id, p)| p.address == address && id.as_str() != except) {
        return Err(Error::Invalid(format!("That address is already saved for {}", p.name)));
    }
    if except != SELL && shared.sell.as_ref().is_some_and(|s| s.address == address) {
        return Err(Error::Invalid("That is your sell address: it sells to your bank, it doesn't pay a bill".into()));
    }
    Ok(())
}

/// Add a payee. The person has just matched the address against Bitcoin
/// Well on this device, so it is confirmed here.
pub async fn add_payee(state: &AppState, name: &str, biller: &str, address: &str) -> Result<View> {
    let (name, biller) = (bitcoinwell::name(name, true)?, bitcoinwell::name(biller, false)?);
    let at = now();
    let id = new_id();
    let address = change_shared(state, |s, network| {
        let address = bitcoinwell::bitcoin_address(address, network)?;
        not_already_saved(s, &address, "")?;
        if s.payees.len() >= bitcoinwell::MAX_PAYEES {
            return Err(Error::Invalid("That's as many payees as the wallet keeps. Remove one first.".into()));
        }
        s.payees.insert(id.clone(), Payee { name, biller, address: address.clone(), added_at: at, changed_at: at });
        Ok(address)
    })
    .await?;
    change(state, |d| {
        d.confirmed.insert(id, Confirmed { address, at });
        Ok(())
    })
    .await
}

/// A payee's name and biller. Its address is not changed this way.
pub async fn edit_payee(state: &AppState, id: &str, name: &str, biller: &str) -> Result<View> {
    let (name, biller) = (bitcoinwell::name(name, true)?, bitcoinwell::name(biller, false)?);
    change_shared(state, |s, _| {
        let p = s.payees.get_mut(id).ok_or_else(|| Error::Invalid("That payee isn't saved any more".into()))?;
        p.name = name;
        p.biller = biller;
        Ok(())
    })
    .await?;
    view(state).await
}

pub async fn remove_payee(state: &AppState, id: &str) -> Result<View> {
    change_shared(state, |s, _| {
        s.payees.remove(id);
        Ok(())
    })
    .await?;
    change(state, |d| {
        d.confirmed.remove(id);
        d.history.retain(|h| h.payee != id);
        Ok(())
    })
    .await
}

/// Set a new address for a payee (or, with `sell`, save or replace the sell
/// address). The screen asks for the passcode or fingerprint first and has
/// the person match the address against Bitcoin Well; here it is checked,
/// shared, and confirmed for this device.
pub async fn replace_address(state: &AppState, id: &str, address: &str) -> Result<View> {
    let at = now();
    let address = change_shared(state, |s, network| {
        let address = bitcoinwell::bitcoin_address(address, network)?;
        not_already_saved(s, &address, id)?;
        if id == SELL {
            s.sell = Some(SellAddress { address: address.clone(), changed_at: at });
        } else {
            let p = s.payees.get_mut(id).ok_or_else(|| Error::Invalid("That payee isn't saved any more".into()))?;
            p.address = address.clone();
            p.changed_at = at;
        }
        Ok(address)
    })
    .await?;
    let id = id.to_string();
    change(state, |d| {
        d.confirmed.insert(id, Confirmed { address, at });
        Ok(())
    })
    .await
}

fn address_of<'a>(shared: &'a Shared, id: &str) -> Option<&'a str> {
    if id == SELL {
        shared.sell.as_ref().map(|s| s.address.as_str())
    } else {
        shared.payees.get(id).map(|p| p.address.as_str())
    }
}

/// "This is the right address": confirm, on this device, the address now
/// saved. `expected` is the address the person was looking at; if what is
/// saved has moved on since, nothing is confirmed.
pub async fn accept_address(state: &AppState, id: &str, expected: &str) -> Result<View> {
    let shared = shared(state).await?;
    let now_saved = address_of(&shared, id).ok_or_else(|| Error::Invalid("That isn't saved any more".into()))?.to_string();
    if now_saved != expected {
        return Err(Error::Invalid("The address changed again while you were looking. Check it once more.".into()));
    }
    let id = id.to_string();
    change(state, |d| {
        d.confirmed.insert(id, Confirmed { address: now_saved, at: now() });
        Ok(())
    })
    .await
}

/// "Keep the old address": put back the one this device confirmed, for
/// every linked device.
pub async fn keep_confirmed(state: &AppState, id: &str) -> Result<View> {
    let key = crate::spend::local_key(state).await?;
    let old = {
        let _gate = GATE.lock().await;
        load(state, &key).confirmed.get(id).cloned()
    }
    .ok_or_else(|| Error::Invalid("This phone hasn't confirmed an address for it yet".into()))?;
    change_shared(state, |s, _| {
        if id == SELL {
            match s.sell.as_mut() {
                Some(sell) if sell.address != old.address => *sell = SellAddress { address: old.address.clone(), changed_at: now() },
                Some(_) => {}
                None => s.sell = Some(SellAddress { address: old.address.clone(), changed_at: now() }),
            }
        } else if let Some(p) = s.payees.get_mut(id).filter(|p| p.address != old.address) {
            p.address = old.address.clone();
            p.changed_at = now();
        }
        Ok(())
    })
    .await?;
    view(state).await
}

/// Remove the sell address, on every linked device.
pub async fn forget_sell(state: &AppState) -> Result<View> {
    change_shared(state, |s, _| {
        s.sell = None;
        Ok(())
    })
    .await?;
    change(state, |d| {
        d.confirmed.remove(SELL);
        Ok(())
    })
    .await
}

/// The address to hand to the pay sheet for a payee (or `sell`): only the
/// one this device confirmed. Anything else stops here.
pub async fn pay_target(state: &AppState, id: &str) -> Result<String> {
    let shared = shared(state).await?;
    let address = address_of(&shared, id).ok_or_else(|| Error::Invalid("That isn't saved any more".into()))?.to_string();
    let key = crate::spend::local_key(state).await?;
    let confirmed = {
        let _gate = GATE.lock().await;
        load(state, &key).confirmed.get(id).cloned()
    };
    match bitcoinwell::standing(&address, confirmed.as_ref()) {
        Standing::Confirmed => Ok(address),
        Standing::New => Err(Error::Invalid("This address came from a linked device. Check it against Bitcoin Well on this phone before paying it.".into())),
        Standing::Changed => Err(Error::Invalid("This address has changed. It isn't the one you last confirmed on this phone. Nothing has been sent.".into())),
    }
}

/// Note a payment the pay sheet has just sent to a payee.
pub async fn paid(state: &AppState, mut p: BillPayment) -> Result<View> {
    let shared = shared(state).await?;
    let payee = shared.payees.get(&p.payee).ok_or_else(|| Error::Invalid("That payee isn't saved any more".into()))?;
    p.address = payee.address.clone();
    p.at = now();
    p.tidy();
    // Only what the wallet priced when sending is "recorded".
    p.fiat_about.clear();
    p.account_name = p.account_name.chars().filter(|c| !c.is_control()).take(60).collect();
    change(state, |d| {
        d.history.insert(0, p);
        d.history.truncate(bitcoinwell::MAX_HISTORY);
        Ok(())
    })
    .await
}

/// Keep the looked-up figure for one line of a payee's history, in a
/// currency that wasn't recorded when it was sent (so it is asked for once).
pub async fn note_price(state: &AppState, id: &str, at: u64, sats: u64, currency: &str, cents: u64) -> Result<Vec<BillPayment>> {
    let id = id.to_string();
    let currency = currency.to_string();
    change(state, |d| {
        if let Some(h) = d.history.iter_mut().find(|h| h.payee == id && h.at == at && h.sats == sats) {
            h.note_about(&currency, cents);
        }
        Ok(())
    })
    .await?;
    history(state, &id).await
}

pub async fn history(state: &AppState, id: &str) -> Result<Vec<BillPayment>> {
    let key = crate::spend::local_key(state).await?;
    let _gate = GATE.lock().await;
    Ok(load(state, &key).history.into_iter().filter(|h| h.payee == id).collect())
}

/// The user says Bitcoin Well now sends buys to this bitcoin address, which
/// belongs to `account` (`None`: they want to go through that step again).
pub async fn store_buys_address(state: &AppState, to: Option<(&str, &str)>) -> Result<View> {
    let network = state.inner.lock().await.as_ref().ok_or(Error::Locked)?.config.network.to_bitcoin();
    let to = to.map(|(address, account)| Ok::<_, Error>(BuysAddress { address: bitcoinwell::bitcoin_address(address, network)?, account: account.to_string() })).transpose()?;
    change(state, |d| {
        d.buys_address = to;
        Ok(())
    })
    .await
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

#[tauri::command]
pub async fn bitcoinwell_buys_address(state: State<'_, AppState>, address: Option<String>, account: Option<String>) -> Result<View> {
    unlocked(&state).await?;
    match (address, account) {
        (Some(address), Some(account)) => store_buys_address(&state, Some((&address, &account))).await,
        _ => store_buys_address(&state, None).await,
    }
}

#[tauri::command]
pub async fn bitcoinwell_payee_add(state: State<'_, AppState>, name: String, biller: String, address: String) -> Result<View> {
    unlocked(&state).await?;
    add_payee(&state, &name, &biller, &address).await
}

#[tauri::command]
pub async fn bitcoinwell_payee_edit(state: State<'_, AppState>, id: String, name: String, biller: String) -> Result<View> {
    unlocked(&state).await?;
    edit_payee(&state, &id, &name, &biller).await
}

#[tauri::command]
pub async fn bitcoinwell_payee_remove(state: State<'_, AppState>, id: String) -> Result<View> {
    unlocked(&state).await?;
    remove_payee(&state, &id).await
}

/// A new address for a payee, or (id `sell`) saving or replacing the sell address.
#[tauri::command]
pub async fn bitcoinwell_address_replace(state: State<'_, AppState>, id: String, address: String) -> Result<View> {
    unlocked(&state).await?;
    replace_address(&state, &id, &address).await
}

#[tauri::command]
pub async fn bitcoinwell_address_accept(state: State<'_, AppState>, id: String, expected: String) -> Result<View> {
    unlocked(&state).await?;
    accept_address(&state, &id, &expected).await
}

#[tauri::command]
pub async fn bitcoinwell_address_keep(state: State<'_, AppState>, id: String) -> Result<View> {
    unlocked(&state).await?;
    keep_confirmed(&state, &id).await
}

#[tauri::command]
pub async fn bitcoinwell_sell_forget(state: State<'_, AppState>) -> Result<View> {
    unlocked(&state).await?;
    forget_sell(&state).await
}

#[tauri::command]
pub async fn bitcoinwell_pay_target(state: State<'_, AppState>, id: String) -> Result<String> {
    unlocked(&state).await?;
    pay_target(&state, &id).await
}

#[tauri::command]
pub async fn bitcoinwell_paid(state: State<'_, AppState>, payment: BillPayment) -> Result<View> {
    unlocked(&state).await?;
    paid(&state, payment).await
}

#[tauri::command]
pub async fn bitcoinwell_note_price(state: State<'_, AppState>, id: String, at: u64, sats: u64, currency: String, cents: u64) -> Result<Vec<BillPayment>> {
    unlocked(&state).await?;
    note_price(&state, &id, at, sats, &currency, cents).await
}

#[tauri::command]
pub async fn bitcoinwell_history(state: State<'_, AppState>, id: String) -> Result<Vec<BillPayment>> {
    unlocked(&state).await?;
    history(&state, &id).await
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
        "home" => bitcoinwell::HOME_PAGE,
        "rates" => bitcoinwell::RATES_PAGE,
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

    const POWER: &str = "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy";
    const CARD: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
    const OTHER: &str = "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2";

    #[tokio::test]
    async fn payees_are_kept_edited_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        assert!(view(&state).await.unwrap().payees.is_empty());

        let v = add_payee(&state, "  Power ", "Prairie  Power", &format!("bitcoin:{POWER}?amount=1")).await.unwrap();
        let p = v.payees[0].clone();
        assert_eq!((p.name.as_str(), p.biller.as_str(), p.address.as_str(), p.standing, p.payments), ("Power", "Prairie Power", POWER, Standing::Confirmed, 0));
        // Not an address, no name, the same address twice: nothing is saved.
        assert!(add_payee(&state, "Phone", "", "satoshi@sell.btcw.app").await.is_err());
        assert!(add_payee(&state, " ", "", CARD).await.is_err());
        assert!(add_payee(&state, "Power again", "", POWER).await.unwrap_err().to_string().contains("already saved for Power"));
        assert_eq!(view(&state).await.unwrap().payees.len(), 1);

        // The name changes; the address can't be changed that way.
        let v = edit_payee(&state, &p.id, "Electricity", "").await.unwrap();
        assert_eq!((v.payees[0].name.as_str(), v.payees[0].biller.as_str(), v.payees[0].address.as_str()), ("Electricity", "", POWER));

        // The sell address is guarded the same way, and can't double as a payee.
        assert!(pay_target(&state, SELL).await.is_err());
        let v = replace_address(&state, SELL, CARD).await.unwrap();
        assert_eq!((v.sell.as_ref().unwrap().address.as_str(), v.sell.as_ref().unwrap().standing), (CARD, Standing::Confirmed));
        assert_eq!(pay_target(&state, SELL).await.unwrap(), CARD);
        assert!(add_payee(&state, "Card", "", CARD).await.unwrap_err().to_string().contains("sell address"));
        assert!(replace_address(&state, SELL, POWER).await.is_err());

        // A payment is noted against the address it went to.
        let sent = BillPayment { payee: p.id.clone(), sats: 173_180, fiat_cents: Some(12_000), currency: "cad".into(), account: "spending".into(), account_name: "Spending".into(), payment: Some("abc".into()), ..BillPayment::default() };
        let v = paid(&state, sent).await.unwrap();
        assert_eq!((v.payees[0].payments, v.payees[0].last_paid.is_some()), (1, true));
        let h = history(&state, &p.id).await.unwrap();
        assert_eq!((h.len(), h[0].address.as_str(), h[0].sats, h[0].fiat_cents, h[0].currency.as_str()), (1, POWER, 173_180, Some(12_000), "CAD"));
        assert!(paid(&state, BillPayment { payee: "nobody".into(), ..BillPayment::default() }).await.is_err());

        // Replace address: confirmed for this device at once, and the earlier payment keeps its address.
        let v = replace_address(&state, &p.id, OTHER).await.unwrap();
        assert_eq!((v.payees[0].address.as_str(), v.payees[0].standing), (OTHER, Standing::Confirmed));
        assert_eq!(pay_target(&state, &p.id).await.unwrap(), OTHER);
        assert_eq!(history(&state, &p.id).await.unwrap()[0].address, POWER);

        // It survives a restart, sealed: no address or name in the clear in the device file.
        let text = on_disk(&state);
        assert!(!text.contains(POWER) && !text.contains(OTHER) && !text.contains("173180"));
        drop(state);
        let state = wallet(dir.path()).await;
        assert_eq!(view(&state).await.unwrap(), v);

        // Removing a payee takes its history and its confirmation with it.
        let v = remove_payee(&state, &p.id).await.unwrap();
        assert!(v.payees.is_empty());
        assert!(history(&state, &p.id).await.unwrap().is_empty());
        assert!(pay_target(&state, &p.id).await.is_err());
        let v = forget_sell(&state).await.unwrap();
        assert!(v.sell.is_none());
    }

    #[tokio::test]
    async fn an_address_that_changes_under_this_device_is_not_paid() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let id = add_payee(&state, "Power", "", POWER).await.unwrap().payees[0].id.clone();
        // The shared record changes without this device's Replace address screen.
        let swap = |to: &'static str| {
            let id = id.clone();
            let state = &state;
            async move {
                let mut guard = state.inner.lock().await;
                guard.as_mut().unwrap().config.well.payees.get_mut(&id).unwrap().address = to.to_string();
            }
        };
        swap(OTHER).await;
        let v = view(&state).await.unwrap();
        assert_eq!((v.payees[0].standing, v.payees[0].address.as_str(), v.payees[0].confirmed.as_ref().unwrap().address.as_str()), (Standing::Changed, OTHER, POWER));
        assert!(pay_target(&state, &id).await.is_err());
        // Accepting names the address that was looked at: if it moved again meanwhile, nothing is confirmed.
        swap(CARD).await;
        assert!(accept_address(&state, &id, OTHER).await.is_err());
        assert!(pay_target(&state, &id).await.is_err());
        // Looked at again and accepted: now it pays, to the new address.
        accept_address(&state, &id, CARD).await.unwrap();
        assert_eq!(pay_target(&state, &id).await.unwrap(), CARD);
        // Changed back behind its back: stopped again; keeping the confirmed one restores it.
        swap(OTHER).await;
        assert!(pay_target(&state, &id).await.is_err());
        keep_confirmed(&state, &id).await.unwrap();
        assert_eq!(pay_target(&state, &id).await.unwrap(), CARD);
    }

    #[tokio::test]
    async fn buys_go_to_a_bitcoin_address_and_lightning_sell_addresses_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let state = wallet(dir.path()).await;
        let v = store_buys_address(&state, Some((CARD, "spending"))).await.unwrap();
        assert_eq!(v.buys_address, Some(BuysAddress { address: CARD.into(), account: "spending".into() }));
        assert!(store_buys_address(&state, Some(("ben@breez.tips", "spending"))).await.is_err());
        assert_eq!(store_buys_address(&state, None).await.unwrap().buys_address, None);
        // A welltag saved before 0.1.114 stays on the device, unused.
        store_welltag(&state, "satoshi123").await.unwrap();
        assert!(view(&state).await.unwrap().sell.is_none());
        // Send refuses the Lightning sell address, and nothing else.
        let refused = crate::commands::parse("satoshi123@sell.btcw.app".into()).await.err().unwrap().to_string();
        assert!(refused.contains("switched off"), "{refused}");
        assert!(crate::commands::parse(format!("bitcoin:{POWER}")).await.is_ok());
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
