//! Passkey wallets and passkey backup of a recovery phrase.
//!
//! * Basic (default) wallet: the seed is derived from the passkey's PRF
//!   output, so signing in with the passkey on a new phone recreates it.
//! * A phrase wallet can also be backed up with a passkey: the phrase is
//!   sealed under a PRF-derived key and published to relays (the envelope).
//! * Restoring with a passkey: an envelope found → that phrase; none (and
//!   enough relays answered) → the passkey-derived seed.
//!
//! The passcode still unlocks the wallet day to day; the passkey is only for
//! backup and restore. See `sessions_backup::keys` for the derivations.

use sessions_backup::keys::{prf_salt, PasskeyKeys};
use sessions_backup::nostr::Event;
use sessions_backup::{envelope, KIND_APP_DATA};
use sessions_core::keystore::Seed;
use sessions_core::{Error, Result};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_passkey::{b64url, CreateRequest, GetRequest, PasskeyError, Passkeys, PrfResult};

use crate::backup::{self, now_secs, BackupStatus, RestoreResult, MIN_ANSWERS};
use crate::commands::check_passcode;
use crate::config::{BackupFlags, SeedOrigin};
use crate::state::AppState;

/// The relying party passkeys are made for. The site must serve
/// `/.well-known/assetlinks.json` (see `passkey/assetlinks.json`) naming the
/// app and its signing key, or Android refuses. Changing it orphans every
/// passkey made before: never change it after release.
///
/// 0.1.110 moved it here from `btcsessions.github.io` (a test address, with
/// Ben the only user), with no fallback: the app never signs in to the old
/// address again. A wallet whose passkey was made there is told to renew
/// (`renew_passkey_backup`, `BackupFlags::passkey_stale`). The address
/// holds only the one file and must never serve a page or a
/// `/.well-known/webauthn` file (doc 50).
pub const PASSKEY_RP_ID: &str = "id.sessionswallet.com";
const PASSKEY_RP_NAME: &str = "Sessions Wallet";

fn err(e: PasskeyError) -> Error {
    Error::Invalid(e.to_string())
}

fn passkeys(app: &AppHandle) -> Result<State<'_, Passkeys<tauri::Wry>>> {
    app.try_state::<Passkeys<tauri::Wry>>()
        .ok_or_else(|| Error::Invalid(PasskeyError::NotSupported.to_string()))
}

/// "Sessions Wallet 2026-10-22": tells several passkeys apart in the list.
fn user_name() -> String {
    let days = (now_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{PASSKEY_RP_NAME} {y:04}-{m:02}-{d:02}")
}

async fn create_passkey(app: &AppHandle) -> Result<PrfResult> {
    use rand::RngCore;
    let mut user_id = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut user_id);
    passkeys(app)?
        .create(CreateRequest {
            rp_id: PASSKEY_RP_ID.into(),
            rp_name: PASSKEY_RP_NAME.into(),
            user_id: b64url(&user_id),
            user_name: user_name(),
            prf_salt: prf_salt().to_vec(),
        })
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn passkey_supported(app: AppHandle) -> Result<bool> {
    Ok(match app.try_state::<Passkeys<tauri::Wry>>() {
        Some(p) => p.is_supported().await,
        None => false,
    })
}

/// Basic setup: a new passkey, and a wallet whose seed comes from it.
#[tauri::command]
pub async fn create_passkey_wallet(
    app: AppHandle,
    state: State<'_, AppState>,
    passcode: String,
) -> Result<()> {
    check_passcode(&passcode)?;
    if state.has_vault() {
        return Err(Error::Invalid(
            "A wallet already exists on this device".into(),
        ));
    }
    let made = create_passkey(&app).await?;
    let keys = PasskeyKeys::from_prf(&made.prf)?;
    let seed = Seed::from_entropy(&keys.seed_entropy[..])?;
    state
        .create_with(
            seed,
            &passcode,
            BackupFlags {
                passkey: true,
                phrase: false,
                seed_origin: SeedOrigin::Passkey,
                credential_id: Some(made.credential_id),
                passkey_rp: Some(PASSKEY_RP_ID.into()),
                last_tested_at: None,
            },
            false,
        )
        .await?;
    crate::biometric::forget(&app).await;
    // Unlocking a wallet that was never backed up schedules its first backup
    // at once, in the background; `backup://status` reports how it went.
    Ok(())
}

/// The passkey sign-in (the user picks one of this app's passkeys), with
/// the PRF evaluated on the wallet's salt.
/// `allow` names the passkey to use when we know it (this phone made it);
/// empty lets the user pick any of this app's passkeys (a new phone).
/// Some passkey managers only answer when the passkey is named.
pub(crate) async fn sign_in(
    app: &AppHandle,
    allow: Vec<String>,
) -> std::result::Result<PrfResult, PasskeyError> {
    app.try_state::<Passkeys<tauri::Wry>>()
        .ok_or(PasskeyError::NotSupported)?
        .get(GetRequest {
            rp_id: PASSKEY_RP_ID.into(),
            prf_salt: prf_salt().to_vec(),
            allow_credentials: allow,
        })
        .await
}

/// The seed a passkey brings back.
pub(crate) enum PasskeySeed {
    /// A phrase backed up with the passkey (and the envelope it came in).
    Envelope { seed: Seed, event: Option<Event> },
    /// No envelope: the passkey wallet's own seed.
    Derived(Seed),
    /// No envelope found, and too few relays answered to rule one out.
    Unreachable,
}

pub(crate) struct PasskeyLookup {
    pub found: PasskeySeed,
    /// Relays that answered, of those asked.
    pub answered: u32,
    pub total: u32,
}

/// Is this passkey backing up a phrase (an envelope), or is it the seed?
/// Looked up on the default relays: all a new phone knows about.
pub(crate) async fn passkey_seed(state: &AppState, keys: &PasskeyKeys) -> Result<PasskeyLookup> {
    let urls = sessions_backup::default_relays();
    let answers = state
        .backup
        .relays()
        .fetch(&urls, &keys.nostr.public_hex(), KIND_APP_DATA)
        .await;
    let reached = answers.iter().filter(|(_, r)| r.is_ok()).count();
    let events: Vec<_> = answers
        .into_iter()
        .filter_map(|(_, r)| r.ok())
        .flatten()
        .collect();
    let found = match envelope::open(keys, &events) {
        Some(phrase) => {
            let event = events
                .iter()
                .filter(|e| e.d() == Some(sessions_backup::ENVELOPE_D))
                .max_by_key(|e| e.created_at)
                .cloned();
            PasskeySeed::Envelope {
                seed: Seed::from_phrase(&phrase)?,
                event,
            }
        }
        None if reached >= MIN_ANSWERS => {
            PasskeySeed::Derived(Seed::from_entropy(&keys.seed_entropy[..])?)
        }
        None => PasskeySeed::Unreachable,
    };
    Ok(PasskeyLookup {
        found,
        answered: reached as u32,
        total: urls.len() as u32,
    })
}

/// Sign in with a passkey and bring its wallet back, with its state.
#[tauri::command]
pub async fn restore_with_passkey(
    app: AppHandle,
    state: State<'_, AppState>,
    passcode: String,
) -> Result<RestoreResult> {
    check_passcode(&passcode)?;
    if state.has_vault() {
        return Err(Error::Invalid(
            "A wallet already exists on this device".into(),
        ));
    }
    let got = sign_in(&app, vec![]).await.map_err(err)?;
    let keys = PasskeyKeys::from_prf(&got.prf)?;
    let (seed, origin, envelope_event) = match passkey_seed(&state, &keys).await?.found {
        PasskeySeed::Envelope { seed, event } => (seed, SeedOrigin::Phrase, event),
        PasskeySeed::Derived(seed) => (seed, SeedOrigin::Passkey, None),
        PasskeySeed::Unreachable => {
            return Err(Error::Invalid(
                "Couldn't reach the backup servers to look up your wallet. Check your connection and try again"
                    .into(),
            ))
        }
    };
    state
        .create_with(
            seed,
            &passcode,
            BackupFlags {
                passkey: true,
                phrase: false,
                seed_origin: origin,
                credential_id: Some(got.credential_id),
                passkey_rp: Some(PASSKEY_RP_ID.into()),
                last_tested_at: None,
            },
            true,
        )
        .await?;
    crate::biometric::forget(&app).await;
    if let Some(e) = envelope_event {
        state.backup.set_envelope(e);
    }
    Ok(backup::restore_state(&state).await)
}

/// Stop backing up the recovery phrase with a passkey (e.g. to replace a
/// passkey whose manager can't sign back in). The wallet and its phrase are
/// untouched; the old encrypted copy is no longer re-published. Not for
/// passkey wallets, whose seed comes from the passkey itself.
#[tauri::command]
pub async fn disable_passkey_backup(app: AppHandle, state: State<'_, AppState>) -> Result<BackupStatus> {
    let (credential, stale) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        if u.config.backup.seed_origin == SeedOrigin::Passkey {
            return Err(Error::Invalid(
                "This wallet was made with its passkey, so the passkey can't be removed. Show your recovery phrase and write it down if you want a second backup"
                    .into(),
            ));
        }
        (u.config.backup.credential_id.clone(), u.config.backup.passkey_stale())
    };
    if stale {
        // The passkey was made for the old address, which the app no longer
        // signs in to, so its sealed phrase can't be erased from the relays
        // (that takes the passkey's signature). It stays there encrypted
        // under that passkey; this device stops refreshing it.
        return forget_passkey(&state).await;
    }
    // Erase the sealed phrase from the relays, not just stop refreshing it:
    // that takes the passkey (it signs for the envelope's address).
    let got = sign_in(&app, credential.into_iter().collect()).await.map_err(err)?;
    let keys = PasskeyKeys::from_prf(&got.prf)?;
    let now = crate::backup::now_secs();
    let me = keys.nostr.public_hex();
    let blank = Event::sign(
        &keys.nostr,
        now,
        sessions_backup::KIND_APP_DATA,
        vec![vec!["d".into(), sessions_backup::ENVELOPE_D.into()]],
        String::new(),
    );
    let delete = Event::sign(
        &keys.nostr,
        now,
        5,
        vec![vec![
            "a".into(),
            format!("{}:{me}:{}", sessions_backup::KIND_APP_DATA, sessions_backup::ENVELOPE_D),
        ]],
        "Passkey backup turned off".into(),
    );
    let (write, read) = state.backup.urls();
    let mut urls = write;
    urls.extend(read);
    urls.sort();
    urls.dedup();
    let _ = state.backup.relays().publish(&urls, &[blank, delete]).await;
    forget_passkey(&state).await
}

/// This wallet is no longer backed up with a passkey (the local half of
/// `disable_passkey_backup`).
async fn forget_passkey(state: &AppState) -> Result<BackupStatus> {
    {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.config.backup.passkey = false;
        u.config.backup.credential_id = None;
        u.config.backup.passkey_rp = None;
        state.save_config(&u.config)?;
    }
    state.backup.clear_envelope();
    Ok(state.backup.status())
}

/// Back up this wallet's recovery phrase with a new passkey (a phrase
/// wallet, Advanced "both", or turned on later in Settings).
#[tauri::command]
pub async fn enable_passkey_backup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BackupStatus> {
    let origin = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.backup.seed_origin
    };
    if origin == SeedOrigin::Passkey {
        // The passkey already is the backup.
        return Ok(state.backup.status());
    }
    seal_under_new_passkey(&app, &state).await
}

/// 0.1.110 only (to be removed in the release after; see `PASSKEY_RP_ID`):
/// a wallet whose passkey was made for the old address gets a new passkey
/// for the wallet it already is. Nothing about the wallet changes: its
/// phrase is sealed under the new passkey and kept on the relays, which is
/// how a phrase wallet's passkey backup has always worked. For a wallet
/// that was *made from* its old passkey this is the only way to a working
/// passkey, since a new passkey can't derive the old seed; such a wallet
/// then restores through the sealed phrase (as a phrase wallet backed up
/// with a passkey).
#[tauri::command]
pub async fn renew_passkey_backup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BackupStatus> {
    let stale = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.config.backup.passkey_stale()
    };
    if !stale {
        return Ok(state.backup.status());
    }
    seal_under_new_passkey(&app, &state).await?;
    // The last test that passed was of the old passkey.
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    u.config.backup.last_tested_at = None;
    u.config.save(&state.paths.config())?;
    state.backup.flags_changed(&u.config);
    Ok(state.backup.status())
}

/// A new passkey, this wallet's phrase sealed under it and published, and
/// the passkey recorded as the wallet's.
async fn seal_under_new_passkey(app: &AppHandle, state: &AppState) -> Result<BackupStatus> {
    let phrase = {
        let guard = state.inner.lock().await;
        guard.as_ref().ok_or(Error::Locked)?.seed.phrase()
    };
    let made = create_passkey(app).await?;
    let keys = PasskeyKeys::from_prf(&made.prf)?;
    let event = envelope::seal(&keys, &phrase, now_secs())?;
    drop(phrase);
    // Only call it backed up once a relay has it. The default relays are
    // asked too: they are where a new phone looks for it (`passkey_seed`).
    let urls = {
        let guard = state.inner.lock().await;
        let mut urls = guard
            .as_ref()
            .ok_or(Error::Locked)?
            .config
            .backup_relays
            .clone();
        urls.extend(sessions_backup::default_relays());
        urls.sort();
        urls.dedup();
        urls
    };
    let results = state
        .backup
        .relays()
        .publish(&urls, std::slice::from_ref(&event))
        .await;
    if !results.iter().any(|(_, r)| r.is_ok()) {
        return Err(Error::Invalid(
            "Couldn't reach the backup servers. Check your connection and try again".into(),
        ));
    }
    state.backup.set_envelope(event);
    {
        let mut guard = state.inner.lock().await;
        let u = guard.as_mut().ok_or(Error::Locked)?;
        u.config.backup.passkey = true;
        u.config.backup.credential_id = Some(made.credential_id);
        u.config.backup.passkey_rp = Some(PASSKEY_RP_ID.into());
        state.save_config(&u.config)?;
    }
    Ok(state.backup.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.1.110, "same wallet, same funds": a wallet made from its old
    /// passkey, renewed, comes back from the new passkey as the same seed
    /// (through the sealed phrase), and the new passkey without the sealed
    /// phrase is a different wallet, never mistaken for this one.
    #[test]
    fn a_renewed_passkey_restores_the_same_wallet() {
        let old = PasskeyKeys::from_prf(&[7u8; 32]).unwrap();
        let wallet = Seed::from_entropy(&old.seed_entropy[..]).unwrap();
        let new = PasskeyKeys::from_prf(&[9u8; 32]).unwrap();
        // What `seal_under_new_passkey` publishes.
        let event = envelope::seal(&new, &wallet.phrase(), 1_800_000_000).unwrap();
        assert!(event.verify());
        // What `passkey_seed` finds for the new passkey on a new phone.
        let phrase = envelope::open(&new, std::slice::from_ref(&event)).expect("the new passkey opens it");
        let restored = Seed::from_phrase(&phrase).unwrap();
        assert_eq!(*restored.phrase(), *wallet.phrase());
        // The old passkey's key can't open it, and the new passkey's own
        // seed is not this wallet.
        assert!(envelope::open(&old, std::slice::from_ref(&event)).is_none());
        let derived = Seed::from_entropy(&new.seed_entropy[..]).unwrap();
        assert_ne!(*derived.phrase(), *wallet.phrase());
    }

    #[test]
    fn user_name_has_todays_date() {
        let n = user_name();
        assert!(n.starts_with("Sessions Wallet 20"), "{n}");
        assert_eq!(n.len(), "Sessions Wallet 2026-10-22".len());
    }
}
