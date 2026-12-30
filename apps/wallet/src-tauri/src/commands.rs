//! Tauri commands. Names and argument names match `src/api/tauri.ts`.
//! Every command returns `Result<_, sessions_core::Error>`, which serialises
//! to a plain message string for the UI.

use std::sync::Arc;

use rail_onchain::{descriptors, discovery};
use serde::{Deserialize, Serialize};
use sessions_core::keystore::Seed;
use sessions_core::modules::Layout;
use sessions_core::planner::Plan;
use sessions_core::wallet::{Execution, Prepared};
use sessions_core::{
    parse, AccountId, AccountInfo, Error, FeePriority, Method, Payment, PaymentRequest,
    ReceiveTarget, Result, Sats, Wallet,
};
use tauri::{AppHandle, Manager, State};

use crate::backup::{self, BackupStatus, RestoreResult, MAX_PREFS_BYTES};
use crate::config::{check_name, AccountSpec, BackupFlags, SeedOrigin};
use crate::state::AppState;

async fn wallet(state: &AppState) -> Result<Arc<Wallet>> {
    state.check_screen()?;
    Ok(state
        .inner
        .lock()
        .await
        .as_ref()
        .ok_or(Error::Locked)?
        .wallet
        .clone())
}

#[tauri::command]
pub async fn status(state: State<'_, AppState>) -> Result<&'static str> {
    let unlocked = state.inner.lock().await.is_some();
    let screen = state
        .screen_locked
        .load(std::sync::atomic::Ordering::SeqCst);
    Ok(if unlocked && !screen {
        "unlocked"
    } else if unlocked || state.has_vault() {
        "locked"
    } else {
        "empty"
    })
}

#[tauri::command]
pub async fn create_wallet(
    app: AppHandle,
    state: State<'_, AppState>,
    passcode: String,
    words: usize,
) -> Result<String> {
    check_passcode(&passcode)?;
    let seed = Seed::generate(if words == 24 { 24 } else { 12 })?;
    let phrase = seed.phrase().to_string();
    state.create(seed, &passcode).await?;
    // A new wallet never inherits an old one's biometric unlock.
    crate::biometric::forget(&app).await;
    // Shown once, during onboarding, so the user can write it down.
    Ok(phrase)
}

#[tauri::command]
pub async fn restore_wallet(
    app: AppHandle,
    state: State<'_, AppState>,
    phrase: String,
    passcode: String,
) -> Result<()> {
    check_passcode(&passcode)?;
    let seed = Seed::from_phrase(&phrase)?;
    // Its old state backup is looked up by `restore_state` (the UI calls it
    // next; the backup loop keeps trying if the relays can't be reached).
    state
        .create_with(
            seed,
            &passcode,
            BackupFlags {
                passkey: false,
                phrase: true,
                seed_origin: SeedOrigin::Phrase,
                credential_id: None,
                passkey_rp: None,
                last_tested_at: None,
            },
            true,
        )
        .await?;
    crate::biometric::forget(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn unlock(state: State<'_, AppState>, passcode: String) -> Result<()> {
    let passcode = zeroize::Zeroizing::new(passcode);
    unlock_passcode(&state, &passcode).await
}

/// `unlock`, shared with biometric unlock (`biometric::unlock_biometric`).
pub(crate) async fn unlock_passcode(state: &AppState, passcode: &str) -> Result<()> {
    let seed = state.open_vault(passcode).await?;
    // Only the screen was locked (the wallet kept watching): the passcode
    // was the point.
    if state.inner.lock().await.is_some() {
        state
            .screen_locked
            .store(false, std::sync::atomic::Ordering::SeqCst);
        return Ok(());
    }
    state.unlock_with(seed).await
}

#[tauri::command]
pub async fn lock(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<()> {
    // Watching for payments with the app closed: lock the screen only, so
    // the wallet keeps its connections. Otherwise lock it for real.
    if state.alerts.settings().background && state.inner.lock().await.is_some() {
        state.private_close().await;
        state
            .screen_locked
            .store(true, std::sync::atomic::Ordering::SeqCst);
        return Ok(());
    }
    state.lock().await;
    // Group messaging holds the wallet's Nostr key in memory: drop it too.
    {
        use tauri::Manager;
        let m = app.state::<tauri_plugin_marmot::Marmot<tauri::Wry>>();
        if m.available() {
            let _ = m.stop().await;
            crate::group::messaging_stopped();
        }
    }
    Ok(())
}

/// A secret is on screen (`on`) or gone: block screenshots, screen
/// recording and the app switcher's preview of it, and overlay taps.
#[tauri::command]
pub async fn set_secure_screen(app: AppHandle, on: bool) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let v = app.state::<tauri_plugin_biometric_vault::BiometricVault<tauri::Wry>>();
        v.set_secure(on).await.map_err(|e| Error::Invalid(e.to_string()))?;
    }
    #[cfg(desktop)]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_content_protected(on);
    }
    let _ = (&app, on);
    Ok(())
}

#[tauri::command]
pub async fn reveal_phrase(state: State<'_, AppState>, passcode: String) -> Result<String> {
    // Always re-check the passcode, even when unlocked.
    let seed = state.open_vault(&passcode).await?;
    Ok(seed.phrase().to_string())
}

/// The unlock code for Sessions Signer number `signer`, as the text of the
/// QR that signer scans (see `Seed::signer_unlock_code`). The wallet must be
/// open. The code is half of a pair: it opens nothing without the signer's
/// own card, so it is shown without asking for the passcode again, with the
/// screen protected like any other secret.
#[tauri::command]
pub async fn signer_unlock_code(state: State<'_, AppState>, signer: u32) -> Result<String> {
    state.check_screen()?;
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.seed.signer_unlock_code(signer)?.to_string())
}

pub(crate) fn check_passcode(p: &str) -> Result<()> {
    if p.len() < 6 {
        return Err(Error::Invalid("Use a passcode of at least 6 digits".into()));
    }
    Ok(())
}

#[tauri::command]
pub async fn accounts(state: State<'_, AppState>) -> Result<Vec<AccountInfo>> {
    // Private accounts are never part of the wallet's accounts, even open.
    let hidden = state.private_ids().await;
    let mut all = wallet(&state).await?.accounts().await?;
    all.retain(|a| !hidden.contains(&a.id));
    Ok(all)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAccount {
    kind: String,
    name: String,
    threshold: Option<u8>,
    cosigners: Option<Vec<String>>,
    descriptor: Option<String>,
    device: Option<String>,
    mint_url: Option<String>,
    /// Hot on-chain only: add this exact BIP84 account number (e.g. one
    /// found by `discover_hot_accounts`) instead of the next free one.
    account_index: Option<u32>,
    /// Hardware and watch-only: add it to the open private accounts.
    #[serde(default)]
    private: bool,
}

/// The name the user typed, or `default` when they left it blank.
fn name_or(name: &str, default: impl Into<String>) -> Result<String> {
    if name.trim().is_empty() {
        Ok(default.into())
    } else {
        check_name(name)
    }
}

#[tauri::command]
pub async fn add_account(state: State<'_, AppState>, spec: NewAccount) -> Result<AccountInfo> {
    let private = spec.private;
    if private && !matches!(spec.kind.as_str(), "hardware" | "watchOnly") {
        return Err(Error::Invalid(
            "Only hardware and watch-only accounts can be private".into(),
        ));
    }
    let spec = {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        let network = u.config.network;
        let name = spec.name.as_str();
        match spec.kind.as_str() {
            "multisig" => {
                let local_account = u.config.next_multisig_account;
                let master = u.seed.master_xpriv(network)?;
                let mut keys = vec![descriptors::multisig_cosigner_key(
                    &master,
                    network,
                    local_account,
                )?];
                keys.extend(
                    spec.cosigners
                        .unwrap_or_default()
                        .into_iter()
                        .map(|k| k.trim().to_string()),
                );
                let threshold = spec.threshold.unwrap_or(2);
                let descriptors = descriptors::multisig(threshold, &keys)?;
                u.config.next_multisig_account += 1;
                AccountSpec::Multisig {
                    id: u.config.fresh_id("vault"),
                    name: name_or(name, "Vault")?,
                    threshold,
                    total: keys.len() as u8,
                    descriptors,
                    local_account: Some(local_account),
                    keys: vec![],
                    coordination: crate::config::Coordination::Solo,
                }
            }
            "hardware" | "watchOnly" => {
                let d = descriptors::import(spec.descriptor.as_deref().unwrap_or(""), network)?;
                let fingerprint = descriptors::fingerprints(&d.external)?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                if spec.kind == "hardware" {
                    let device = spec.device.unwrap_or_else(|| "Hardware wallet".into());
                    AccountSpec::Hardware {
                        id: if private { crate::hidden::private_id("hw") } else { u.config.fresh_id("hw") },
                        name: name_or(name, device.as_str())?,
                        device,
                        fingerprint,
                        descriptors: d,
                    }
                } else {
                    AccountSpec::WatchOnly {
                        id: if private { crate::hidden::private_id("watch") } else { u.config.fresh_id("watch") },
                        name: name_or(name, "Watch-only")?,
                        descriptors: d,
                    }
                }
            }
            "savings" => {
                // Hot on-chain wallet (BIP84). Opt-in only.
                let used: Vec<u32> = u
                    .config
                    .accounts
                    .iter()
                    .filter_map(|a| match a {
                        AccountSpec::Savings { account_index, .. } => Some(*account_index),
                        _ => None,
                    })
                    .collect();
                let account_index = match spec.account_index {
                    Some(i) if used.contains(&i) => {
                        return Err(Error::Invalid("That account is already added".into()))
                    }
                    Some(i) => i,
                    None => (0..).find(|i| !used.contains(i)).unwrap_or(0),
                };
                let id = if account_index == 0
                    && !u.config.accounts.iter().any(|a| a.id().0 == "savings")
                {
                    AccountId("savings".into())
                } else {
                    u.config.fresh_id("savings")
                };
                AccountSpec::Savings {
                    id,
                    name: name_or(
                        name,
                        if account_index == 0 {
                            "On-Chain".to_string()
                        } else {
                            format!("On-Chain #{account_index}")
                        },
                    )?,
                    account_index,
                    payjoin_receive: false,
                }
            }
            "ecash" => {
                let mint_url = spec.mint_url.unwrap_or_default();
                if !mint_url.starts_with("https://") {
                    return Err(Error::Invalid(
                        "Mint addresses must start with https://".into(),
                    ));
                }
                AccountSpec::Ecash {
                    id: u.config.fresh_id("ecash"),
                    name: name_or(name, "Ecash")?,
                    mint_url,
                }
            }
            other => return Err(Error::Unsupported(format!("add a {other} account"))),
        }
    };
    let id = if private {
        state.private_add(spec).await?
    } else {
        state.add_account(spec).await?
    };
    wallet(&state).await?.account(&id).await?.info().await
}

/// Rename any account (1 to 32 characters).
#[tauri::command]
pub async fn rename_account(
    state: State<'_, AppState>,
    id: AccountId,
    name: String,
) -> Result<AccountInfo> {
    if state.private_ids().await.contains(&id) {
        state.private_rename(&id, &name).await?;
    } else {
        state.rename_account(&id, &name).await?;
    }
    wallet(&state).await?.account(&id).await?.info().await
}

/// An on-chain account with history, found by a scan.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundAccount {
    /// Account number (BIP44 account level).
    index: u32,
    balance_sat: Sats,
    tx_count: usize,
    /// `<0;1>` descriptor; for hardware, pass it back to `add_account`.
    descriptor: String,
}

/// Highest hot account number discovery looks at, plus one.
const DISCOVER_MAX: u32 = 20;
const DISCOVER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

/// The wallet's chain server, ready for requests (Electrum connections are
/// shared with the open accounts).
async fn chain(state: &AppState) -> Result<rail_onchain::Backend> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    u.config.chain_server()?.backend(u.config.network)
}

/// Hot on-chain accounts (BIP84, numbers 0 to 19) this recovery phrase used
/// before and that aren't added yet. Nothing is saved; add the ones you want
/// with `add_account { kind: "savings", accountIndex }`.
#[tauri::command]
pub async fn discover_hot_accounts(state: State<'_, AppState>) -> Result<Vec<FoundAccount>> {
    let chain = chain(&state).await?;
    let (master, network, known) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let known: std::collections::BTreeSet<u32> = u
            .config
            .accounts
            .iter()
            .filter_map(|a| match a {
                AccountSpec::Savings { account_index, .. } => Some(*account_index),
                _ => None,
            })
            .collect();
        let network = u.config.network;
        (u.seed.master_xpriv(network)?, network, known)
    };
    let pair = |i: u32| descriptors::hot_single_sig(&master, network, i);
    let found = discovery::discover(
        &known,
        DISCOVER_MAX,
        discovery::ACCOUNT_GAP,
        discovery::CONCURRENCY,
        tokio::time::Instant::now() + DISCOVER_TIMEOUT,
        |i| {
            // Only the public descriptors go to the scan task.
            let pair = pair(i);
            let chain = chain.clone();
            async move { discovery::scan(&chain, network, &pair?).await }
        },
    )
    .await?;
    found
        .into_iter()
        .map(|(index, a)| {
            Ok(FoundAccount {
                index,
                balance_sat: a.balance_sat,
                tx_count: a.tx_count,
                descriptor: descriptors::multipath(&pair(index)?),
            })
        })
        .collect()
}

/// Which of these descriptors (e.g. accounts 1..n exported from a hardware
/// wallet) have any history. `index` is the account number from each key's
/// origin path (0 when it has none).
#[tauri::command]
pub async fn scan_descriptors(
    state: State<'_, AppState>,
    descriptors: Vec<String>,
) -> Result<Vec<FoundAccount>> {
    if descriptors.len() > 50 {
        return Err(Error::Invalid("Scan at most 50 accounts at a time".into()));
    }
    let network = state.network().await?;
    let chain = chain(&state).await?;
    let pairs = descriptors
        .iter()
        .map(|d| descriptors::import(d, network))
        .collect::<Result<Vec<_>>>()?;
    let pairs = Arc::new(pairs);
    let found = {
        let pairs = pairs.clone();
        discovery::scan_each(
            pairs.len() as u32,
            discovery::CONCURRENCY,
            tokio::time::Instant::now() + DISCOVER_TIMEOUT,
            move |i| {
                let (pairs, chain) = (pairs.clone(), chain.clone());
                async move { discovery::scan(&chain, network, &pairs[i as usize]).await }
            },
        )
        .await?
    };
    Ok(found
        .into_iter()
        .map(|(i, a)| {
            let pair = &pairs[i as usize];
            FoundAccount {
                index: descriptors::account_index(&pair.external).unwrap_or(0),
                balance_sat: a.balance_sat,
                tx_count: a.tx_count,
                descriptor: descriptors::multipath(pair),
            }
        })
        .collect())
}

#[tauri::command]
pub async fn cosigner_key(state: State<'_, AppState>) -> Result<String> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let master = u.seed.master_xpriv(u.config.network)?;
    descriptors::multisig_cosigner_key(&master, u.config.network, u.config.next_multisig_account)
}

/// Ecash: this device's counter range, and how far the other linked
/// devices have got (what to fetch from the mint to show their ecash).
pub fn prepare_ecash(state: &AppState, a: &rail_ecash::EcashAccount) {
    a.set_peer_counters(&state.backup.peer_ecash_counters());
    a.set_slot(state.backup.ecash_slot());
}

/// `full`: the person tapped refresh, so on-chain accounts check everything
/// now (see `OnchainAccount::want_full_refresh`).
#[tauri::command]
pub async fn sync(state: State<'_, AppState>, full: Option<bool>) -> Result<()> {
    let (ecash, onchain): (Vec<_>, Vec<_>) = {
        let guard = state.inner.lock().await;
        guard
            .as_ref()
            .map(|u| (u.ecash.values().cloned().collect(), u.onchain.values().cloned().collect()))
            .unwrap_or_default()
    };
    if full.unwrap_or(false) {
        for a in &onchain {
            a.want_full_refresh().await;
        }
    }
    for a in &ecash {
        prepare_ecash(&state, a);
    }
    let results = wallet(&state).await?.sync_all().await;
    for a in &ecash {
        if let Ok(c) = a.counters().await {
            state.backup.note_ecash_counters(c);
        }
    }
    // Report the first real failure but don't hide progress made on other
    // accounts. A slow server isn't a failure: it finishes next time.
    match results
        .into_iter()
        .filter_map(|(id, r)| r.err().map(|e| (id, e)))
        .find(|(_, e)| !e.to_string().contains("sync took longer than"))
    {
        Some((id, e)) => Err(Error::Rail {
            rail: id.0,
            message: e.to_string(),
        }),
        None => Ok(()),
    }
}

#[tauri::command]
pub async fn activity(state: State<'_, AppState>, limit: usize) -> Result<Vec<crate::paylabels::Labelled>> {
    let hidden = state.private_ids().await;
    let limit = limit.min(500);
    let all = if hidden.is_empty() {
        wallet(&state).await?.activity(limit).await?
    } else {
        // Private accounts' payments stay out, even while they're open.
        let mut all = wallet(&state).await?.activity(500).await?;
        all.retain(|p| !hidden.contains(&p.account));
        all.truncate(limit);
        all
    };
    Ok(crate::paylabels::labelled(&state, all).await)
}

// --- private accounts (see `hidden`) ------------------------------------------

/// Enter the private PIN. Never fails for a "wrong" PIN: one that protects
/// nothing opens an empty set.
#[tauri::command]
pub async fn private_open(state: State<'_, AppState>, pin: String) -> Result<crate::hidden::PrivateView> {
    state.private_open(&pin).await?;
    state.private_view().await
}

#[tauri::command]
pub async fn private_close(state: State<'_, AppState>) -> Result<()> {
    state.private_close().await;
    Ok(())
}

#[tauri::command]
pub async fn private_view(state: State<'_, AppState>) -> Result<crate::hidden::PrivateView> {
    state.private_view().await
}

/// Whether `pin` is the PIN that's open (typed again before a new PIN's
/// first account).
#[tauri::command]
pub async fn private_confirm(state: State<'_, AppState>, pin: String) -> Result<bool> {
    state.private_confirm(&pin).await
}

#[tauri::command]
pub async fn private_activity(state: State<'_, AppState>, limit: usize) -> Result<Vec<Payment>> {
    state.private_activity(limit.min(500)).await
}

/// Save the layout of the private accounts' screen (kept sealed with them).
#[tauri::command]
pub async fn private_save_modules(
    state: State<'_, AppState>,
    modules: Vec<sessions_core::modules::InstalledModule>,
) -> Result<()> {
    state.check_screen()?;
    state.private_save_modules(modules).await
}

/// Move a hardware or watch-only account into the open private accounts.
#[tauri::command]
pub async fn make_account_private(state: State<'_, AppState>, id: AccountId) -> Result<AccountId> {
    state.check_screen()?;
    state.make_private(&id).await
}

/// Make a private account an ordinary one again.
#[tauri::command]
pub async fn make_account_public(state: State<'_, AppState>, id: AccountId) -> Result<AccountId> {
    state.check_screen()?;
    state.make_public(&id).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parsed {
    request: PaymentRequest,
    amount_sat: Option<Sats>,
}

#[tauri::command]
pub async fn parse(input: String) -> Result<Parsed> {
    refuse_lightning_sell(&input)?;
    let request = parse::parse(&input)?;
    Ok(Parsed {
        amount_sat: request.amount_sat(),
        request,
    })
}

#[tauri::command]
pub async fn plan_payment(
    state: State<'_, AppState>,
    input: String,
    amount_sat: Option<Sats>,
    from: Option<AccountId>,
) -> Result<Plan> {
    refuse_lightning_sell(&input)?;
    wallet(&state)
        .await?
        .plan_payment(&input, amount_sat, from)
        .await
}

/// Bitcoin Well's Lightning sell addresses are not paid, from any screen:
/// Lightning is switched off there, and what is sent may not come back.
fn refuse_lightning_sell(input: &str) -> Result<()> {
    if sessions_spend::bitcoinwell::is_lightning_sell(input) {
        return Err(Error::Invalid(sessions_spend::bitcoinwell::LIGHTNING_SELL_OFF.into()));
    }
    Ok(())
}

#[tauri::command]
pub async fn plan_move(
    state: State<'_, AppState>,
    from: AccountId,
    to: AccountId,
    amount_sat: Sats,
) -> Result<Plan> {
    wallet(&state)
        .await?
        .plan_move(&from, &to, amount_sat)
        .await
}

#[tauri::command]
pub async fn prepare(
    state: State<'_, AppState>,
    plan: Plan,
    fee: FeePriority,
    style: Option<sessions_core::SpendStyle>,
    spend: Option<sessions_core::SpendOptions>,
) -> Result<Prepared> {
    wallet(&state)
        .await?
        .prepare_styled(plan, fee, style.unwrap_or_default(), spend)
        .await
}

#[tauri::command]
pub async fn confirm(
    state: State<'_, AppState>,
    prepared: Prepared,
    fee: FeePriority,
) -> Result<Execution> {
    let r = wallet(&state).await?.confirm(prepared, fee).await;
    // A send's note becomes its transaction's label.
    state.backup.touch();
    r
}

#[tauri::command]
pub async fn resume(
    state: State<'_, AppState>,
    paused: Execution,
    signed_psbt: String,
    fee: FeePriority,
) -> Result<Execution> {
    let r = wallet(&state).await?.resume(paused, signed_psbt, fee).await;
    state.backup.touch();
    r
}

#[tauri::command]
pub async fn receive(
    state: State<'_, AppState>,
    into: AccountId,
    method: Method,
    amount_sat: Option<Sats>,
    description: Option<String>,
) -> Result<ReceiveTarget> {
    let target = wallet(&state)
        .await?
        .receive(&into, method, amount_sat, description)
        .await?;
    // A description becomes the address's label.
    state.backup.touch();
    Ok(target)
}

#[tauri::command]
pub async fn redeem(
    state: State<'_, AppState>,
    token: String,
    into: Option<AccountId>,
) -> Result<Payment> {
    wallet(&state).await?.redeem(&token, into).await
}

#[tauri::command]
pub async fn create_token(
    state: State<'_, AppState>,
    from: AccountId,
    amount_sat: Sats,
    memo: Option<String>,
) -> Result<Payment> {
    wallet(&state)
        .await?
        .create_token(&from, amount_sat, memo)
        .await
}

#[tauri::command]
pub async fn layout(state: State<'_, AppState>) -> Result<Layout> {
    Ok(state
        .inner
        .lock()
        .await
        .as_ref()
        .ok_or(Error::Locked)?
        .config
        .layout
        .clone())
}

#[tauri::command]
pub async fn save_layout(state: State<'_, AppState>, layout: Layout) -> Result<()> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    u.config.layout = layout;
    state.save_config(&u.config)
}

#[derive(Serialize)]
pub struct FeeRates {
    fast: f32,
    normal: f32,
    slow: f32,
}

#[tauri::command]
pub async fn fee_rates(state: State<'_, AppState>) -> Result<FeeRates> {
    let account = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        u.onchain.values().next().cloned()
    };
    if let Some(account) = account {
        let (fast, normal, slow) = account.fee_rates().await?;
        return Ok(FeeRates { fast, normal, slow });
    }
    // No on-chain account: ask the chain server directly. Estimates keyed by
    // confirmation target in blocks.
    let est = chain(&state).await?.fee_estimates().await?;
    let at = |target: usize| {
        rail_onchain::esplora_client::convert_fee_rate(target, est.clone())
            .unwrap_or(1.0)
            .max(1.0)
    };
    Ok(FeeRates {
        fast: at(1),
        normal: at(6),
        slow: at(144),
    })
}

/// Spot price from mempool.space (or the user's own mempool instance).
#[tauri::command]
pub async fn btc_price(state: State<'_, AppState>, currency: String) -> Result<Option<f64>> {
    let base = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        u.config
            .esplora_url
            .clone()
            .unwrap_or_else(|| "https://mempool.space/api".into())
    };
    // While Tor is on, mempool.space is asked at its onion address (it
    // refuses Tor exits), and gets longer to answer.
    let base = rail_onchain::tor_url(&base);
    let wait = if sessions_tor::route::tor_wanted() { 25 } else { 8 };
    let url = format!("{}/v1/prices", base.trim_end_matches('/'));
    let res = sessions_tor::route::client()
        .get(url)
        .timeout(std::time::Duration::from_secs(wait))
        .send()
        .await
        .and_then(|r| r.error_for_status());
    let Ok(res) = res else { return Ok(None) };
    let json: serde_json::Value = res.json().await.unwrap_or_default();
    Ok(json
        .get(currency.to_uppercase())
        .and_then(|v| v.as_f64())
        .filter(|p| *p > 0.0))
}

/// What a bitcoin cost at a past moment, from the same place as the spot
/// price (mempool.space's price history, or the user's own mempool
/// instance). `None` when it can't be had: a server without that history, a
/// currency it doesn't keep, or no answer. One request; callers keep the
/// answer so a moment is asked about once.
#[tauri::command]
pub async fn btc_price_at(state: State<'_, AppState>, currency: String, at: u64) -> Result<Option<f64>> {
    let currency = sessions_spend::bitcoinwell::currency_code(&currency);
    if currency.len() < 3 || at == 0 {
        return Ok(None);
    }
    let base = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        u.config.esplora_url.clone().unwrap_or_else(|| "https://mempool.space/api".into())
    };
    let base = rail_onchain::tor_url(&base);
    let wait = if sessions_tor::route::tor_wanted() { 25 } else { 8 };
    let url = format!("{}/v1/historical-price?currency={currency}&timestamp={at}", base.trim_end_matches('/'));
    let res = sessions_tor::route::client().get(url).timeout(std::time::Duration::from_secs(wait)).send().await.and_then(|r| r.error_for_status());
    let Ok(res) = res else { return Ok(None) };
    let json: serde_json::Value = res.json().await.unwrap_or_default();
    Ok(past_price(&json, &currency, at))
}

/// Read mempool's price-history answer: `{"prices":[{"time":…,"CAD":…}], …}`.
/// Only a price from within three days of the moment asked about counts.
fn past_price(json: &serde_json::Value, currency: &str, at: u64) -> Option<f64> {
    let row = json.get("prices")?.as_array()?.first()?;
    let time = row.get("time")?.as_u64()?;
    if time.abs_diff(at) > 3 * 86_400 {
        return None;
    }
    row.get(currency)?.as_f64().filter(|p| *p > 0.0)
}

#[cfg(test)]
mod past_price_tests {
    use super::past_price;

    #[test]
    fn a_past_price_is_read_only_when_it_is_for_that_time_and_currency() {
        let json = serde_json::json!({ "prices": [{ "time": 1_766_700_000u64, "CAD": 123_900.5, "USD": 0, "EUR": -1 }], "exchangeRates": { "USDCAD": 1.37 } });
        assert_eq!(past_price(&json, "CAD", 1_766_703_000), Some(123_900.5));
        // No price kept for that currency (mempool writes 0 or -1), or not that currency at all.
        assert_eq!(past_price(&json, "USD", 1_766_703_000), None);
        assert_eq!(past_price(&json, "EUR", 1_766_703_000), None);
        assert_eq!(past_price(&json, "JPY", 1_766_703_000), None);
        // The nearest price is from another week: not "when sent".
        assert_eq!(past_price(&json, "CAD", 1_766_700_000 + 10 * 86_400), None);
        // A server without the history answers something else.
        assert_eq!(past_price(&serde_json::json!({ "prices": [] }), "CAD", 1), None);
        assert_eq!(past_price(&serde_json::json!("Not found"), "CAD", 1), None);
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    esplora_url: Option<String>,
    /// Your own Electrum server: `ssl://host:50002`, `tcp://host:50001`,
    /// `host:port` (TLS). Wins over `esploraUrl`; unset means the public
    /// servers. On save: missing = leave as is, `null` or "" = clear.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    electrum_url: Option<Option<String>>,
    /// Read only: the server in use right now (`ssl://host:port`, or the
    /// Esplora URL); `null` before the first connection.
    #[serde(default, skip_deserializing)]
    chain_server: Option<String>,
    /// Read only: the public Electrum servers used when none is set.
    #[serde(default, skip_deserializing)]
    default_electrum_servers: Vec<String>,
    /// Never sent back to the UI; only whether one is set.
    #[serde(default, skip_serializing)]
    breez_api_key: Option<String>,
    #[serde(default)]
    has_breez_key: bool,
}

/// `Some(value)` whenever the field is present, even as `null`.
fn present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[tauri::command]
pub async fn settings(state: State<'_, AppState>) -> Result<Settings> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let in_use = u.onchain.values().find_map(|a| a.chain_in_use());
    Ok(Settings {
        esplora_url: u.config.esplora_url.clone(),
        electrum_url: Some(u.config.electrum_url.clone()),
        chain_server: in_use,
        default_electrum_servers: rail_onchain::electrum::default_servers(u.config.network)
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect(),
        breez_api_key: None,
        has_breez_key: u.config.breez_api_key.is_some(),
    })
}

/// Saved, and applied at once: a new chain server reopens the accounts on it.
#[tauri::command]
pub async fn save_settings(state: State<'_, AppState>, settings: Settings) -> Result<()> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let esplora_url = match settings
        .esplora_url
        .map(|s| s.trim().trim_end_matches('/').to_string())
    {
        Some(url) if url.is_empty() => None,
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => Some(url),
        Some(_) => {
            return Err(Error::Invalid(
                "Server addresses start with https:// or http://".into(),
            ))
        }
        None => None,
    };
    let electrum_url = match settings.electrum_url {
        None => u.config.electrum_url.clone(),
        Some(None) => None,
        Some(Some(s)) if s.trim().is_empty() => None,
        // Saved in its full form, e.g. "ssl://host:50002".
        Some(Some(s)) => Some(rail_onchain::electrum::ServerUrl::parse(&s)?.to_string()),
    };
    let mut server_changed = u.config.esplora_url != esplora_url;
    u.config.esplora_url = esplora_url;
    if u.config.electrum_url != electrum_url {
        // This device's choice, saved to the list under its host's name.
        server_changed |= u.config.use_node(electrum_url);
    }
    let mut key_changed = false;
    if let Some(key) = settings
        .breez_api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        key_changed = u.config.breez_api_key.as_deref() != Some(key.as_str());
        u.config.breez_api_key = Some(key);
    }
    state.save_config(&u.config)?;
    if server_changed || key_changed {
        // Reopen every account on the new settings (as a restore does).
        let seed = guard.take().map(|u| u.seed).ok_or(Error::Locked)?;
        drop(guard);
        state.unlock_with(seed).await?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Unavailable {
    id: AccountId,
    name: Option<String>,
    reason: String,
}

/// Accounts that couldn't be opened at unlock (offline, missing key…).
#[tauri::command]
pub async fn unavailable_accounts(state: State<'_, AppState>) -> Result<Vec<Unavailable>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.unavailable
        .iter()
        .map(|(id, reason)| Unavailable {
            id: id.clone(),
            name: u
                .config
                .accounts
                .iter()
                .find(|s| s.id() == id)
                .map(|s| s.name().to_string()),
            reason: reason.clone(),
        })
        .collect())
}

async fn spark_account(state: &AppState, id: &AccountId) -> Result<Arc<rail_spark::SparkAccount>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    u.spark
        .get(id)
        .cloned()
        .ok_or_else(|| Error::Unsupported("have a Lightning address".into()))
}

#[tauri::command]
pub async fn lightning_address(
    state: State<'_, AppState>,
    account: AccountId,
) -> Result<Option<rail_spark::LightningAddress>> {
    spark_account(&state, &account)
        .await?
        .lightning_address()
        .await
}

fn check_username(username: &str) -> Result<String> {
    let u = username.trim().to_lowercase();
    let ok = (2..=32).contains(&u.len())
        && u.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '.'
        });
    if !ok {
        return Err(Error::Invalid(
            "Use 2 to 32 letters, numbers, dots, dashes or underscores".into(),
        ));
    }
    Ok(u)
}

#[tauri::command]
pub async fn lightning_address_available(
    state: State<'_, AppState>,
    account: AccountId,
    username: String,
) -> Result<bool> {
    let username = check_username(&username)?;
    spark_account(&state, &account)
        .await?
        .lightning_address_available(&username)
        .await
}

#[tauri::command]
pub async fn register_lightning_address(
    state: State<'_, AppState>,
    account: AccountId,
    username: String,
) -> Result<rail_spark::LightningAddress> {
    let username = check_username(&username)?;
    spark_account(&state, &account)
        .await?
        .register_lightning_address(&username)
        .await
}

async fn spending(state: &AppState, id: &AccountId) -> Result<Arc<rail_spark::SparkAccount>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    u.spark
        .get(id)
        .cloned()
        .ok_or_else(|| Error::Unsupported("receive bitcoin deposits to claim".into()))
}

/// The ecash accounts in use behind `account`: an ecash wallet's mints (main
/// first), or the one account when `account` is a mint's own id.
async fn ecash_members(
    state: &AppState,
    account: &AccountId,
) -> Result<Vec<Arc<rail_ecash::EcashAccount>>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let groups = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts);
    let ids = match groups.iter().find(|g| &g.id == account) {
        Some(g) => g.mints.clone(),
        None => vec![account.clone()],
    };
    Ok(ids.iter().filter_map(|id| u.ecash.get(id).cloned()).collect())
}

/// Collect a paid ecash quote by its ID (one this device lost track of: made
/// on another device, or before a reinstall). Returns the sats collected.
/// A quote belongs to one mint: each of the wallet's mints is asked in turn
/// until one has it.
#[tauri::command]
pub async fn claim_ecash_quote(
    state: State<'_, AppState>,
    account: AccountId,
    quote_id: String,
) -> Result<u64> {
    let mints = ecash_members(&state, &account).await?;
    let mut first_err = None;
    for a in &mints {
        match a.claim_quote(&quote_id).await {
            Ok(sats) => return Ok(sats),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(first_err.unwrap_or_else(|| Error::Unsupported("collect ecash quotes".into())))
}

/// Ecash accounts whose mint this device can't reach right now (account →
/// what happened). Costs no requests: it reports the accounts' last ones.
#[tauri::command]
pub async fn ecash_contact(
    state: State<'_, AppState>,
) -> Result<std::collections::BTreeMap<String, rail_ecash::MintContact>> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.ecash
        .iter()
        .map(|(id, a)| (id.to_string(), a.mint_contact()))
        .collect())
}

/// One mint of an ecash wallet (an ecash account), for the wallet's Mints
/// screen and Settings → Ecash: switched-off ones included.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EcashMint {
    pub id: AccountId,
    pub name: String,
    pub mint_url: String,
    /// The ecash wallet it's part of (that wallet's account id).
    pub wallet: AccountId,
    /// The wallet's name.
    pub wallet_name: String,
    /// New sats arrive here: the first of the wallet's mints.
    pub main: bool,
    /// In the wallet and talking to its mint. False while ecash is off or
    /// this mint is paused.
    pub active: bool,
    /// What it holds, as this device last knew.
    pub balance_sat: u64,
    /// Whether it can share one payment with other mints (NUT-15), from
    /// what this device has saved about the mint. `None`: not known yet.
    pub splits: Option<bool>,
}

/// Every ecash account in the wallet, grouped: each wallet's mints together
/// in their order (main first), wallets in the order they were added. Reads
/// this device only: no request to any mint.
#[tauri::command]
pub async fn ecash_mints(state: State<'_, AppState>) -> Result<Vec<EcashMint>> {
    let rows: Vec<(EcashMint, Option<Arc<rail_ecash::EcashAccount>>)> = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let mut rows = Vec::new();
        for g in crate::config::ecash_groups(&u.config.prefs, &u.config.accounts) {
            let wallet_name = u
                .config
                .accounts
                .iter()
                .find(|a| a.id() == &g.id)
                .map(|a| a.name().to_string())
                .unwrap_or_default();
            for (i, m) in g.mints.iter().enumerate() {
                let Some(AccountSpec::Ecash { id, name, mint_url }) =
                    u.config.accounts.iter().find(|a| a.id() == m)
                else {
                    continue;
                };
                let active = u.ecash.get(id);
                rows.push((
                    EcashMint {
                        id: id.clone(),
                        name: name.clone(),
                        mint_url: mint_url.clone(),
                        wallet: g.id.clone(),
                        wallet_name: wallet_name.clone(),
                        main: i == 0,
                        active: active.is_some(),
                        balance_sat: 0,
                        splits: None,
                    },
                    active.or(u.ecash_off.get(id)).cloned(),
                ));
            }
        }
        rows
    };
    let mut out = Vec::new();
    for (mut row, account) in rows {
        if let Some(a) = &account {
            row.balance_sat = sessions_core::Rail::info(a.as_ref())
                .await
                .map(|i| i.balance.confirmed + i.balance.pending_in + i.balance.pending_out)
                .unwrap_or(0);
            row.splits = a.splits_payments_known().await;
        }
        out.push(row);
    }
    Ok(out)
}

/// What a mint goes by when it's added to a wallet: its host.
fn mint_label(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    let host = host.strip_prefix("mint.").unwrap_or(host);
    host.chars().take(32).collect()
}

/// Add a mint to an ecash wallet, as its last fallback. The mint is asked
/// for its info once first (one request): an address that isn't a mint, or
/// can't be reached, isn't added. Returns the new mint's account id.
#[tauri::command]
pub async fn ecash_add_mint(
    state: State<'_, AppState>,
    wallet: AccountId,
    mint_url: String,
) -> Result<AccountId> {
    let mint_url = mint_url.trim().trim_end_matches('/').to_string();
    if !mint_url.starts_with("https://") {
        return Err(Error::Invalid("Mint addresses must start with https://".into()));
    }
    // Open it (no request yet), then let go of the wallet while asking.
    let (spec, account) = {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        if !crate::config::ecash_groups(&u.config.prefs, &u.config.accounts)
            .iter()
            .any(|g| g.id == wallet)
        {
            return Err(Error::AccountNotFound(wallet.0.clone()));
        }
        let spec = AccountSpec::Ecash {
            id: u.config.fresh_id("ecash"),
            name: mint_label(&mint_url),
            mint_url: mint_url.clone(),
        };
        u.config.check_new(&spec)?;
        let master = u.seed.master_xpriv(u.config.network)?;
        let crate::state::Opened::Ecash(account) =
            state.open_account(&spec, &u.seed, &master, &u.config).await?
        else {
            return Err(Error::Invalid("That isn't an ecash mint".into()));
        };
        (spec, account)
    };
    if let Err(e) = account.splits_payments().await {
        tracing::warn!("ecash: adding {mint_url}: {e}");
        return Err(Error::Invalid(
            "Couldn't reach a mint at that address. Check it and try again".into(),
        ));
    }
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    u.config.check_new(&spec)?;
    let id = spec.id().clone();
    let mut groups = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts);
    let Some(g) = groups.iter_mut().find(|g| g.id == wallet) else {
        return Err(Error::AccountNotFound(wallet.0.clone()));
    };
    g.mints.push(id.clone());
    u.config.accounts.push(spec);
    crate::config::set_ecash_groups(&mut u.config.prefs, &groups);
    if crate::config::ecash_in_use(&u.config.prefs, &id) {
        state.start_ecash(&account);
        u.ecash.insert(id.clone(), account);
    } else {
        u.ecash_off.insert(id.clone(), account);
    }
    crate::state::regroup_ecash(u).await;
    state.save_config(&u.config)?;
    Ok(id)
}

/// What a mint holds, in use or switched off, as this device last knew.
async fn ecash_held(u: &crate::state::Unlocked, id: &AccountId) -> Result<u64> {
    let a = u
        .ecash
        .get(id)
        .or(u.ecash_off.get(id))
        .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
    let b = sessions_core::Rail::info(a.as_ref()).await?.balance;
    Ok(b.confirmed + b.pending_in + b.pending_out)
}

/// Take an empty mint out of its ecash wallet. The wallet goes on with its
/// other mints. If the mint was the one the wallet began as, the wallet's
/// id becomes its next mint's: this device's home card, the wallet's name
/// and the private-payments choice follow it.
#[tauri::command]
pub async fn ecash_remove_mint(state: State<'_, AppState>, mint: AccountId) -> Result<()> {
    remove_ecash_mint(&state, mint).await
}

/// See [`ecash_remove_mint`].
pub(crate) async fn remove_ecash_mint(state: &AppState, mint: AccountId) -> Result<()> {
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let mut groups = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts);
    let Some(g) = groups.iter_mut().find(|g| g.mints.contains(&mint)) else {
        return Err(Error::AccountNotFound(mint.0.clone()));
    };
    if g.mints.len() < 2 {
        return Err(Error::Invalid(
            "It's this wallet's only mint. Remove the wallet instead, from its options".into(),
        ));
    }
    if ecash_held(u, &mint).await? > 0 {
        return Err(Error::Invalid(
            "It still holds sats. Move them out first: only an empty mint can be removed".into(),
        ));
    }
    g.mints.retain(|m| m != &mint);
    let old = g.id.clone();
    if old == mint {
        let new = g.mints[0].clone();
        g.id = new.clone();
        // The wallet keeps its name.
        let name = u
            .config
            .accounts
            .iter()
            .find(|a| a.id() == &old)
            .map(|a| a.name().to_string());
        if let (Some(name), Some(spec)) = (name, u.config.accounts.iter_mut().find(|a| a.id() == &new)) {
            *spec.name_mut() = name;
        }
        let (from, to) = (format!(":{}", old.0), format!(":{}", new.0));
        for m in u.config.layout.modules.iter_mut() {
            if let Some(kind) = m.id.strip_suffix(&from) {
                m.id = format!("{kind}{to}");
            }
        }
        if let Some(hub) = u.config.prefs.pointer_mut("/privacy/hub") {
            if hub.as_str() == Some(old.0.as_str()) {
                *hub = serde_json::Value::String(new.0.clone());
            }
        }
    }
    u.config.accounts.retain(|a| a.id() != &mint);
    if let Some(a) = u.ecash.remove(&mint) {
        a.stop_live();
    }
    u.ecash_off.remove(&mint);
    if let Some(paused) = u.config.prefs.pointer_mut("/privacy/pausedMints").and_then(|p| p.as_array_mut()) {
        paused.retain(|p| p.as_str() != Some(mint.0.as_str()));
    }
    crate::config::set_ecash_groups(&mut u.config.prefs, &groups);
    crate::state::regroup_ecash(u).await;
    state.save_config(&u.config)
}

/// Move what a fallback mint holds to its wallet's main mint, over
/// Lightning (the fee comes out of what's moved). Returns the sats sent.
#[tauri::command]
pub async fn ecash_move_to_main(state: State<'_, AppState>, mint: AccountId) -> Result<u64> {
    let (wallet, main) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let groups = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts);
        let g = groups
            .iter()
            .find(|g| g.mints.contains(&mint))
            .ok_or_else(|| Error::AccountNotFound(mint.0.clone()))?;
        let main = g.mints[0].clone();
        if main == mint {
            return Err(Error::Invalid("That's already the main mint".into()));
        }
        if !u.ecash.contains_key(&mint) || !u.ecash.contains_key(&main) {
            return Err(Error::Invalid(
                "Both mints need to be switched on to move sats between them".into(),
            ));
        }
        let wallet = u
            .ecash_wallets
            .get(&g.id)
            .cloned()
            .ok_or_else(|| Error::AccountNotFound(g.id.0.clone()))?;
        (wallet, main)
    };
    wallet.move_between(&mint, &main).await
}

/// Ecash: look for ecash this phrase owns that this device doesn't show
/// (received on a linked device, or before a reinstall). Returns sats found.
/// Each of the wallet's mints is checked (each at most once per half hour).
#[tauri::command]
pub async fn check_ecash_mint(state: State<'_, AppState>, account: AccountId) -> Result<u64> {
    let mints = ecash_members(&state, &account).await?;
    if mints.is_empty() {
        return Err(Error::Unsupported("check the mint".into()));
    }
    let mut found = 0;
    let mut first_err = None;
    let mut any_ok = false;
    for a in &mints {
        prepare_ecash(&state, a);
        match a.check_mint().await {
            Ok(n) => {
                found += n;
                any_ok = true;
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
        if let Ok(c) = a.counters().await {
            state.backup.note_ecash_counters(c);
        }
    }
    match first_err {
        Some(e) if !any_ok => Err(e),
        _ => Ok(found),
    }
}

/// On-chain deposits to a Spending account that aren't in its balance yet:
/// waiting for confirmations, being claimed, or needing the user (a claim
/// fee over the automatic limit, a failed claim). Empty most of the time.
#[tauri::command]
pub async fn spending_deposits(
    state: State<'_, AppState>,
    account: AccountId,
) -> Result<Vec<rail_spark::Deposit>> {
    spending(&state, &account).await?.deposits().await
}

/// Claim a Spending deposit, paying up to `max_fee_sat` (taken from the
/// deposit). `instant`: claim it before it has its confirmations, for the
/// provider's spread (`instantFeeSat`); without it a deposit that isn't
/// confirmed enough is refused.
#[tauri::command]
pub async fn claim_deposit(
    state: State<'_, AppState>,
    account: AccountId,
    txid: String,
    vout: u32,
    max_fee_sat: Sats,
    instant: Option<bool>,
) -> Result<rail_spark::ClaimResult> {
    spending(&state, &account)
        .await?
        .claim_deposit(&txid, vout, max_fee_sat, instant.unwrap_or(false))
        .await
}

/// Send a Spending deposit back to an on-chain `address` instead of
/// claiming it (one too small to be worth the claim fee), at
/// `fee_rate_sat_vb`. Returns the refund's txid.
#[tauri::command]
pub async fn refund_deposit(
    state: State<'_, AppState>,
    account: AccountId,
    txid: String,
    vout: u32,
    address: String,
    fee_rate_sat_vb: u64,
) -> Result<String> {
    spending(&state, &account)
        .await?
        .refund_deposit(&txid, vout, &address, fee_rate_sat_vb)
        .await
}

/// Spending's health: when it last synced, why the last sync failed, and
/// funds that left its balance and wait to be recovered on-chain.
#[tauri::command]
pub async fn spending_health(
    state: State<'_, AppState>,
    account: AccountId,
) -> Result<rail_spark::SpendingHealth> {
    spending(&state, &account).await?.health().await
}

/// Price recovering Spending's recoverable funds to `address` (Savings) at
/// `fee_rate_sat_vb`.
#[tauri::command]
pub async fn prepare_spending_recovery(
    state: State<'_, AppState>,
    account: AccountId,
    address: String,
    fee_rate_sat_vb: u64,
) -> Result<rail_spark::RecoveryQuote> {
    spending(&state, &account)
        .await?
        .prepare_recovery(address.trim(), fee_rate_sat_vb)
        .await
}

/// Recover what [`prepare_spending_recovery`] priced. Returns the txids.
#[tauri::command]
pub async fn recover_spending(
    state: State<'_, AppState>,
    account: AccountId,
) -> Result<Vec<String>> {
    spending(&state, &account).await?.recover().await
}

/// Remove an account that holds nothing. Spending can't be removed.
/// Its keys still derive from the recovery phrase, so adding it back later
/// recovers any funds that arrive in the meantime.
#[tauri::command]
pub async fn remove_account(app: AppHandle, state: State<'_, AppState>, id: AccountId) -> Result<()> {
    remove_account_here(&state, &id).await?;
    // A group vault's account takes its group with it (no leftover row).
    crate::group::account_removed(&app, &state, &id.0).await;
    Ok(())
}

async fn remove_account_here(state: &AppState, id: &AccountId) -> Result<()> {
    let id = id.clone();
    if id.0 == "spending" {
        return Err(Error::Invalid("Spending can't be removed".into()));
    }
    // A private account: its keys are elsewhere, so there's nothing to lose.
    if state.private_ids().await.contains(&id) {
        state.check_screen()?;
        return state.private_remove(&id).await.map(|_| ());
    }
    let w = wallet(state).await?;
    // The Liquid account: a setting of its own (see `liquid`).
    if id.0 == crate::liquid::ACCOUNT_ID {
        state.check_screen()?;
        if let Ok(a) = w.account(&id).await {
            let b = a.info().await?.balance;
            if b.confirmed + b.pending_in + b.pending_out > 0 {
                return Err(Error::Invalid(
                    "Move the funds out first. Only empty accounts can be removed".into(),
                ));
            }
        }
        return state.liquid_remove().await;
    }
    // An ecash wallet goes with all its mints, switched off or not. What a
    // switched-off one holds is read from what this device last knew (no
    // request to the mint).
    let ecash_mints: Vec<AccountId> = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let found = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts)
            .into_iter()
            .find(|g| g.id == id)
            .map(|g| g.mints)
            .unwrap_or_default();
        let mut held = 0;
        for m in &found {
            held += ecash_held(u, m).await?;
        }
        if held > 0 {
            return Err(Error::Invalid(
                "Move the funds out first. Only empty accounts can be removed".into(),
            ));
        }
        found
    };
    if ecash_mints.is_empty() {
        let b = w.account(&id).await?.info().await?.balance;
        if b.confirmed + b.pending_in + b.pending_out > 0 {
            return Err(Error::Invalid(
                "Move the funds out first. Only empty accounts can be removed".into(),
            ));
        }
    }
    w.remove_account(&id).await;
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    u.config.accounts.retain(|a| a.id() != &id && !ecash_mints.contains(a.id()));
    for m in &ecash_mints {
        if let Some(a) = u.ecash.remove(m) {
            a.stop_live();
        }
        u.ecash_off.remove(m);
    }
    if !ecash_mints.is_empty() {
        u.ecash_wallets.remove(&id);
        let groups = crate::config::ecash_groups(&u.config.prefs, &u.config.accounts);
        crate::config::set_ecash_groups(&mut u.config.prefs, &groups);
        if let Some(paused) = u.config.prefs.pointer_mut("/privacy/pausedMints").and_then(|p| p.as_array_mut()) {
            paused.retain(|p| !ecash_mints.iter().any(|m| p.as_str() == Some(m.0.as_str())));
        }
        crate::state::regroup_ecash(u).await;
    }
    if u.onchain.remove(&id).is_some() {
        u.refresh_monitor();
    }
    u.ecash.remove(&id);
    if u.spark.remove(&id).is_some() {
        if let Some(m) = &u.monitor {
            m.watcher().unwatch_external(&id);
        }
    }
    u.config
        .layout
        .modules
        .retain(|m| !m.id.ends_with(&format!(":{}", id.0)));
    state.save_config(&u.config)
}

/// Whether a hot on-chain account offers payjoin when receiving.
#[tauri::command]
pub async fn payjoin_receive(state: State<'_, AppState>, account: AccountId) -> Result<bool> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(u.config.accounts.iter().any(
        |a| matches!(a, AccountSpec::Savings { id, payjoin_receive: true, .. } if *id == account),
    ))
}

#[tauri::command]
pub async fn set_payjoin_receive(
    state: State<'_, AppState>,
    account: AccountId,
    enabled: bool,
) -> Result<()> {
    state.set_payjoin_receive(&account, enabled).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorPreview {
    descriptor: String,
    fingerprint: String,
    script_type: String,
    first_address: String,
    /// This very account is already in the wallet (or among the private
    /// accounts on screen) as watch-only: offer "Connect to spend" instead
    /// of refusing it as a duplicate.
    watched: Option<Watched>,
}

/// A watch-only account that a device's export turned out to be.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Watched {
    id: AccountId,
    name: String,
}

/// The single-key watch-only accounts on hand: the wallet's, or the private
/// ones while their screen is open (never both: see `hidden`).
fn watched_accounts(u: &crate::state::Unlocked) -> Vec<&AccountSpec> {
    let specs: &[AccountSpec] = match &u.hidden {
        Some(h) => &h.specs,
        None => &u.config.accounts,
    };
    specs
        .iter()
        .filter(|a| matches!(a, AccountSpec::WatchOnly { descriptors: d, .. } if descriptors::is_single_key(d)))
        .collect()
}

/// What "Connect to spend" needs to know about a watch-only account before
/// asking a device for it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectInfo {
    name: String,
    /// "Native SegWit", "Taproot", "Nested SegWit", "Legacy".
    script_type: String,
    /// How the devices we talk to directly are asked for it: "wpkh" or
    /// "tr". `None` for the older address types, which they aren't asked
    /// for here (a scanned or pasted export still works).
    script: Option<String>,
    /// Its account number on the device, when its descriptor says.
    account: Option<u32>,
    /// Why it can't be connected at all (a watched vault), in words.
    refused: Option<String>,
}

#[tauri::command]
pub async fn connect_info(state: State<'_, AppState>, id: AccountId) -> Result<ConnectInfo> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let spec = u
        .hidden
        .as_ref()
        .and_then(|h| h.specs.iter().find(|s| s.id() == &id))
        .or_else(|| u.config.accounts.iter().find(|a| a.id() == &id))
        .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
    let AccountSpec::WatchOnly { name, descriptors: d, .. } = spec else {
        return Err(Error::Invalid("Only a watch-only account can be connected to a device".into()));
    };
    let label = descriptors::script_label(d);
    Ok(ConnectInfo {
        name: name.clone(),
        script_type: label.into(),
        script: match label {
            "Native SegWit" => Some("wpkh".into()),
            "Taproot" => Some("tr".into()),
            _ => None,
        },
        account: descriptors::account_index(&d.external),
        refused: (!descriptors::is_single_key(d))
            .then(|| "This watches a vault, which several keys sign for. Add the vault itself to spend from it.".into()),
    })
}

/// Is what the device gave this watch-only account? Changes nothing.
/// `false`: the device holds a different wallet. Anything else that stops
/// it (a vault, an export without its key origin) is an error in words.
#[tauri::command]
pub async fn connect_check(
    state: State<'_, AppState>,
    id: AccountId,
    descriptor: String,
    device: String,
) -> Result<bool> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let spec = u
        .hidden
        .as_ref()
        .and_then(|h| h.specs.iter().find(|s| s.id() == &id))
        .or_else(|| u.config.accounts.iter().find(|a| a.id() == &id))
        .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
    match crate::state::hardware_from_watched(spec, &descriptor, &device, u.config.network) {
        Ok(_) => Ok(true),
        Err(Error::Invalid(m)) if m == crate::state::DIFFERENT_WALLET => Ok(false),
        Err(e) => Err(e),
    }
}

/// "Turn on spending": the watch-only account becomes a hardware account of
/// this device, in place (see `AppState::connect_hardware`).
#[tauri::command]
pub async fn connect_hardware(
    state: State<'_, AppState>,
    id: AccountId,
    descriptor: String,
    device: String,
) -> Result<AccountInfo> {
    state.check_screen()?;
    state.connect_hardware(&id, &descriptor, &device).await?;
    wallet(&state).await?.account(&id).await?.info().await
}

/// Check an export from a hardware wallet before adding it.
#[tauri::command]
pub async fn inspect_descriptor(
    state: State<'_, AppState>,
    descriptor: String,
) -> Result<DescriptorPreview> {
    let network = state.network().await?;
    let d = descriptors::import(&descriptor, network)?;
    let watched = {
        let guard = state.inner.lock().await;
        guard.as_ref().and_then(|u| {
            watched_accounts(u).into_iter().find_map(|a| match a {
                AccountSpec::WatchOnly { id, name, descriptors: w } if descriptors::same_coins(w, &d) => {
                    Some(Watched { id: id.clone(), name: name.clone() })
                }
                _ => None,
            })
        })
    };
    Ok(DescriptorPreview {
        watched,
        fingerprint: descriptors::fingerprints(&d.external)?
            .into_iter()
            .next()
            .unwrap_or_default(),
        script_type: descriptors::script_label(&d).into(),
        first_address: descriptors::address_at(&d, network, 0)?,
        descriptor: d.external,
    })
}

/// Trezor Connect `signTransaction` parameters for an unsigned PSBT.
#[tauri::command]
pub async fn trezor_sign_request(
    state: State<'_, AppState>,
    psbt: String,
) -> Result<serde_json::Value> {
    let network = state.network().await?;
    rail_onchain::trezor::sign_request(&psbt, network)
}

/// The PSBT with the Trezor-signed transaction folded back in.
#[tauri::command]
pub async fn trezor_merge(psbt: String, signed_tx: String) -> Result<String> {
    rail_onchain::trezor::merge_signed_tx(&psbt, &signed_tx)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailRow {
    label: String,
    value: String,
    /// Something to copy or check: shown in monospace with a copy button.
    mono: bool,
}

fn row(label: &str, value: impl Into<String>, mono: bool) -> DetailRow {
    DetailRow {
        label: label.into(),
        value: value.into(),
        mono,
    }
}

/// The xpub(s) in a descriptor, with their origins.
fn key_rows(descriptor: &str) -> Vec<DetailRow> {
    let mut out = Vec::new();
    let mut rest = descriptor;
    while let Some(start) = rest.find('[') {
        let tail = &rest[start..];
        let end = tail.find([',', ')']).unwrap_or(tail.len());
        let key = &tail[..end];
        let (origin, xpub) = key.split_once(']').unwrap_or(("", key));
        let xpub = xpub.split('/').next().unwrap_or(xpub);
        let origin = origin.trim_start_matches('[');
        let (fp, path) = origin.split_once('/').unwrap_or((origin, ""));
        out.push(row("Fingerprint", fp, true));
        if !path.is_empty() {
            out.push(row("Derivation path", format!("m/{path}"), true));
        }
        out.push(row("Extended public key", xpub, true));
        rest = &tail[end..];
    }
    out
}

fn descriptor_rows(d: &rail_onchain::DescriptorPair) -> Vec<DetailRow> {
    let mut out = vec![row("Address type", descriptors::script_label(d), false)];
    out.extend(key_rows(&d.external));
    // One line that restores this account in Sparrow, Bitcoin Core and others.
    out.push(row(
        "Descriptor",
        d.external.replacen("/0/*", "/<0;1>/*", usize::MAX),
        true,
    ));
    out
}

/// The technical details behind an account, for the "Wallet details" view.
#[tauri::command]
pub async fn account_details(state: State<'_, AppState>, id: AccountId) -> Result<Vec<DetailRow>> {
    let (spec, network, master) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let spec = u
            .config
            .accounts
            .iter()
            .find(|a| a.id() == &id)
            .cloned()
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))?;
        let network = u.config.network;
        (spec, network, u.seed.master_xpriv(network)?)
    };
    let info = wallet(&state).await?.account(&id).await?.info().await?;
    let mut rows = match &spec {
        AccountSpec::Savings { account_index, .. } => {
            let mut r = vec![row(
                "Keys",
                "On this device, from your recovery phrase",
                false,
            )];
            r.extend(descriptor_rows(&descriptors::hot_single_sig(
                &master,
                network,
                *account_index,
            )?));
            r
        }
        AccountSpec::Hardware {
            device,
            descriptors: d,
            ..
        } => {
            let mut r = vec![row("Device", device.as_str(), false)];
            r.extend(descriptor_rows(d));
            r
        }
        AccountSpec::Multisig {
            threshold,
            total,
            descriptors: d,
            ..
        } => {
            let mut r = vec![row("Policy", format!("{threshold} of {total} keys"), false)];
            r.extend(descriptor_rows(d));
            r
        }
        AccountSpec::WatchOnly { descriptors: d, .. } => {
            let mut r = vec![row("Keys", "None. This account can only watch", false)];
            r.extend(descriptor_rows(d));
            r
        }
        AccountSpec::Spending { .. } => vec![
            row("Network", "Lightning and Spark", false),
            row("Keys", "On this device, from your recovery phrase", false),
        ],
        AccountSpec::Ecash { mint_url, .. } => vec![
            row("Mint", mint_url.as_str(), true),
            row(
                "Keys",
                "Ecash notes held on this device; the mint holds the bitcoin",
                false,
            ),
        ],
    };
    let methods: Vec<String> = info.receives.iter().map(|m| format!("{m:?}")).collect();
    rows.push(row("Receives with", methods.join(", "), false));
    rows.push(row("Account id", id.0.as_str(), true));
    Ok(rows)
}

/// Limits and fees for receiving `method` into `into` through a swap, before
/// anything is created. `null` when the account receives `method` natively.
#[tauri::command]
pub async fn receive_quote(
    state: State<'_, AppState>,
    into: AccountId,
    method: Method,
    amount_sat: Option<Sats>,
) -> Result<Option<sessions_core::ReceiveQuote>> {
    wallet(&state)
        .await?
        .receive_quote(&into, method, amount_sat)
        .await
}

/// Chain details and speed-up / cancel options for an on-chain transaction.
/// `null` for accounts that aren't on-chain.
#[tauri::command]
pub async fn tx_details(
    state: State<'_, AppState>,
    account: AccountId,
    txid: String,
) -> Result<Option<sessions_core::TxDetails>> {
    wallet(&state).await?.tx_details(&account, &txid).await
}

/// Price speeding up or cancelling an unconfirmed on-chain transaction.
/// Send it with `confirm_quote`, or, when it `needsSignature`, with `resume`
/// on `{ payments: [], awaitingSignature: quote, remaining: [], amountSat: 0 }`.
#[tauri::command]
pub async fn prepare_bump(
    state: State<'_, AppState>,
    account: AccountId,
    txid: String,
    action: sessions_core::BumpAction,
    fee: FeePriority,
) -> Result<sessions_core::SendQuote> {
    wallet(&state)
        .await?
        .prepare_bump(&account, &txid, action, fee)
        .await
}

/// Send a standalone quote (e.g. from `prepare_bump`) from an account that
/// signs on this device.
#[tauri::command]
pub async fn confirm_quote(
    state: State<'_, AppState>,
    quote: sessions_core::SendQuote,
) -> Result<Payment> {
    wallet(&state).await?.confirm_quote(quote).await
}

/// Quick check for a payment to the request on screen (one server request for
/// an on-chain address). The Receive screen calls this every couple of seconds
/// so a payment shows the moment it reaches the mempool. `true` if new.
#[tauri::command]
pub async fn check_incoming(
    state: State<'_, AppState>,
    account: AccountId,
    watch_id: String,
) -> Result<bool> {
    let w = wallet(&state).await?;
    match tokio::time::timeout(
        std::time::Duration::from_secs(8),
        w.check_incoming(&account, &watch_id),
    )
    .await
    {
        Ok(r) => r,
        // Slow server: the next poll tries again.
        Err(_) => Ok(false),
    }
}

/// The Receive screen shows `address` of `account`: watch it for payments
/// pushed by the chain server from now on (Electrum subscriptions, or a
/// mempool server's websocket; a no-op for plain Esplora).
/// `check_incoming` polling stays as the fallback.
/// Errors if the address isn't one of the account's.
#[tauri::command]
pub async fn watch_address(
    state: State<'_, AppState>,
    account: AccountId,
    address: String,
) -> Result<()> {
    let address = address
        .trim()
        .trim_start_matches("bitcoin:")
        .split('?')
        .next()
        .unwrap_or("")
        .to_string();
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    let Some(a) = u.onchain.get(&account) else {
        // Not on-chain (e.g. Lightning): nothing to watch.
        return Ok(());
    };
    if !a.owns_address(&address).await {
        return Err(Error::Invalid(
            "That address doesn't belong to this account".into(),
        ));
    }
    if let Some(m) = &u.monitor {
        m.watch(account, address);
    }
    Ok(())
}

/// Sync one account now.
#[tauri::command]
pub async fn sync_account(state: State<'_, AppState>, id: AccountId) -> Result<()> {
    let rail = wallet(&state).await?.account(&id).await?;
    match tokio::time::timeout(std::time::Duration::from_secs(15), rail.sync()).await {
        Ok(r) => r,
        // Slow server: the next poll tries again.
        Err(_) => Ok(()),
    }
}

/// Unspent coins of an on-chain account, newest first (coin control).
#[tauri::command]
pub async fn list_utxos(
    state: State<'_, AppState>,
    account: AccountId,
) -> Result<Vec<sessions_core::Utxo>> {
    wallet(&state).await?.list_utxos(&account).await
}

/// Label an on-chain address, transaction or coin. `kind` is `"address"`,
/// `"tx"` or `"output"`; a `null` or empty label removes it.
#[tauri::command]
pub async fn set_label(
    state: State<'_, AppState>,
    account: AccountId,
    kind: String,
    reference: String,
    label: Option<String>,
) -> Result<()> {
    let kind = match kind.as_str() {
        "address" | "addr" => sessions_core::LabelKind::Address,
        "tx" => sessions_core::LabelKind::Tx,
        "output" => sessions_core::LabelKind::Output,
        other => return Err(Error::Invalid(format!("Unknown label type: {other}"))),
    };
    // A payment of an account that isn't on-chain (Spending, ecash): the
    // label is kept by the app, by the payment's id (see `paylabels`).
    let by_id = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        u.config.accounts.iter().any(|a| {
            a.id() == &account && matches!(a, AccountSpec::Spending { .. } | AccountSpec::Ecash { .. })
        })
    };
    if by_id {
        if kind != sessions_core::LabelKind::Tx {
            return Err(Error::Unsupported("label that on this kind of account".into()));
        }
        crate::paylabels::PayLabels::load(state.paths.labels(&account))?.set(&reference, label)?;
        state.backup.touch();
        return Ok(());
    }
    wallet(&state)
        .await?
        .set_label(&account, kind, &reference, label)
        .await?;
    state.backup.touch();
    Ok(())
}

/// Label the next payment into `account`: typed on the Receive screen
/// beside a request that isn't an on-chain address (those label the
/// address itself). Only this device ever sees it; nothing is added to the
/// request. `null` or empty clears the one waiting. `amount_sat`: the
/// amount the request asks for, if it names one.
#[tauri::command]
pub async fn label_next(
    state: State<'_, AppState>,
    account: AccountId,
    label: Option<String>,
    amount_sat: Option<u64>,
) -> Result<()> {
    {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        if !u.config.accounts.iter().any(|a| a.id() == &account) {
            return Err(Error::Invalid("That account isn't in this wallet".into()));
        }
    }
    crate::paylabels::wait_for(
        &state.paths.pending_labels(),
        &account,
        label,
        amount_sat,
        crate::backup::now_secs(),
    )
}

/// The on-chain transaction behind a Spending payment that went to, or
/// came from, the chain. `null` when it has none or it isn't known yet.
#[tauri::command]
pub async fn payment_txid(state: State<'_, AppState>, account: AccountId, payment: String) -> Result<Option<String>> {
    wallet(&state).await?.chain_txid(&account, &payment).await
}

/// Freeze (never spend automatically) or unfreeze an on-chain coin.
#[tauri::command]
pub async fn set_frozen(
    state: State<'_, AppState>,
    account: AccountId,
    outpoint: String,
    frozen: bool,
) -> Result<()> {
    wallet(&state)
        .await?
        .set_frozen(&account, &outpoint, frozen)
        .await?;
    state.backup.touch();
    Ok(())
}

/// How the wallet is backed up, and how the last state backup went.
#[tauri::command]
pub async fn backup_status(state: State<'_, AppState>) -> Result<BackupStatus> {
    Ok(state.backup.status())
}

/// Back up the wallet's state now and wait for the result.
#[tauri::command]
pub async fn backup_now(state: State<'_, AppState>) -> Result<BackupStatus> {
    backup::backup_now(&state).await
}

/// The user confirmed they wrote the recovery phrase down (or took it back).
#[tauri::command]
pub async fn set_phrase_backed_up(state: State<'_, AppState>, done: bool) -> Result<BackupStatus> {
    {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.config.backup.phrase = done;
        state.save_config(&u.config)?;
    }
    Ok(state.backup.status())
}

/// The devices linked to this wallet, and when this one last synced.
#[tauri::command]
pub async fn sync_status(state: State<'_, AppState>) -> Result<backup::SyncStatus> {
    Ok(backup::sync_status(&state))
}

/// Take a gone device (reset, replaced, reinstalled) off the linked list.
#[tauri::command]
pub async fn remove_linked_device(state: State<'_, AppState>, id: String) -> Result<backup::SyncStatus> {
    backup::remove_device(&state, &id)?;
    Ok(backup::sync_status(&state))
}

/// Sync with the other linked devices now (`both`), or replace one side's
/// setup with the other's (`sendMine`, `takeTheirs`).
#[tauri::command]
pub async fn sync_now(state: State<'_, AppState>, direction: backup::SyncDirection) -> Result<backup::SyncStatus> {
    backup::sync_now(&state, direction).await
}

/// Look for this wallet's state backup and apply it (call right after
/// `restore_wallet`). Never fails; the result says what happened.
#[tauri::command]
pub async fn restore_state(state: State<'_, AppState>) -> Result<RestoreResult> {
    Ok(backup::restore_state(&state).await)
}

/// The UI's preferences (theme, currencies, unit…), backed up with the wallet.
#[tauri::command]
pub async fn prefs(state: State<'_, AppState>) -> Result<serde_json::Value> {
    let guard = state.inner.lock().await;
    let u = guard.as_ref().ok_or(Error::Locked)?;
    Ok(match &u.config.prefs {
        serde_json::Value::Null => serde_json::json!({}),
        p => p.clone(),
    })
}

#[tauri::command]
pub async fn save_prefs(app: tauri::AppHandle, state: State<'_, AppState>, prefs: serde_json::Value) -> Result<()> {
    if !prefs.is_object() {
        return Err(Error::Invalid("Preferences must be an object".into()));
    }
    if prefs.to_string().len() > MAX_PREFS_BYTES {
        return Err(Error::Invalid("Preferences are too large".into()));
    }
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    if u.config.prefs == prefs {
        return Ok(());
    }
    let tor_on = |p: &serde_json::Value| p.pointer("/privacy/tor").and_then(|v| v.as_bool()).unwrap_or(false);
    let tor_changed = tor_on(&u.config.prefs) != tor_on(&prefs);
    u.config.prefs = prefs;
    state
        .alerts
        .apply(crate::alerts::Settings::from_prefs(&u.config.prefs), true);
    state.apply_ecash_prefs(u).await;
    state.save_config(&u.config)?;
    if tor_changed {
        // Tor on or off: reopen every account now, so Tor starts (or stops)
        // and every connection is made again the new way. Locking can't be
        // relied on for this: with payment alerts watching in the background
        // a lock only locks the screen, and the wallet stays open.
        let seed = guard.take().map(|u| u.seed).ok_or(Error::Locked)?;
        drop(guard);
        state.unlock_with(seed).await?;
        // Group messaging can't change route while it runs: stop it rather
        // than leave it connected the old way.
        crate::group::tor_changed(&app).await;
    }
    Ok(())
}

/// Payment alerts: what the phone allows, and whether the watch service runs.
/// The device's own UTC offset in minutes, where the system can be asked
/// (Android). The app formats every time with it when it differs from the
/// web view's idea of local time.
#[tauri::command]
pub fn device_utc_offset() -> Option<i32> {
    tauri_plugin_alerts::utc_offset_minutes()
}

#[tauri::command]
pub async fn alerts_status(app: AppHandle) -> Result<tauri_plugin_alerts::Status> {
    Ok(app
        .state::<tauri_plugin_alerts::Alerts<tauri::Wry>>()
        .status()
        .await)
}

/// Ask for the notification permission (or open its settings).
#[tauri::command]
pub async fn alerts_request_notifications(app: AppHandle) -> Result<tauri_plugin_alerts::Status> {
    Ok(app
        .state::<tauri_plugin_alerts::Alerts<tauri::Wry>>()
        .request_notifications()
        .await)
}

/// Ask to keep the network while the phone dozes.
#[tauri::command]
pub async fn alerts_request_unrestricted(app: AppHandle) -> Result<tauri_plugin_alerts::Status> {
    Ok(app
        .state::<tauri_plugin_alerts::Alerts<tauri::Wry>>()
        .request_unrestricted()
        .await)
}

/// Recent wallet log lines (Android), for support. Contains no keys.
#[tauri::command]
pub async fn diagnostic_log() -> Result<String> {
    #[cfg(target_os = "android")]
    return Ok(crate::logcat::recent());
    #[cfg(not(target_os = "android"))]
    Ok(String::new())
}
