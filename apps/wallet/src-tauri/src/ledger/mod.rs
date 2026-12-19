//! Ledger hardware wallets (Flex, Nano Gen5, and the others with the
//! Bitcoin app 2.1+), over USB or Bluetooth, on computers and phones.
//!
//! The Bitcoin app speaks "wallet policies": a single-sig account is a
//! standard policy (`wpkh(@0/**)` or `tr(@0/**)` with the account's key)
//! that needs no registration. The app checks change outputs and shows
//! addresses itself; `ledger_bitcoin_client` drives the protocol and checks
//! every address the device returns against its own derivation.
//!
//! Before anything else the Bitcoin app has to be open: from the dashboard
//! it's opened for the person (they confirm on the Ledger); another app is
//! closed first. A locked Ledger is waited for while the screen says so.
//!
//! Progress goes to the UI as `ledger://status` with `{ state }`:
//! "connecting", "bluetooth", "pairing", "unlock", "open-app", "confirm".

mod frame;
mod link;

use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bitcoin::bip32::{ChildNumber, DerivationPath, Fingerprint};
use bitcoin::Psbt;
use ledger_bitcoin_client::apdu::{APDUCommand, StatusWord};
use ledger_bitcoin_client::async_client::{BitcoinClient, Transport};
use ledger_bitcoin_client::error::BitcoinClientError;
use ledger_bitcoin_client::wallet::{AddressType, Version};
use ledger_bitcoin_client::{PartialSignature, SignPsbtYieldedObject, WalletPolicy, WalletPubKey};
use rail_onchain::bitbox::{self as helpers, ScriptKind};
use rail_onchain::descriptors;
use rail_onchain::multisig::{MultisigConfig, Policy, ScriptType};
use serde::Serialize;
use sessions_core::{AccountId, Error, Network, Result};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::config::AccountSpec;
use crate::state::AppState;
use link::{Fail, Link};

const HARDENED: u32 = 0x8000_0000;
/// Most an operation waits on the person (confirming on the device).
const CONFIRM_WAIT: Duration = Duration::from_secs(300);
/// A request that needs nobody.
const QUICK: Duration = Duration::from_secs(15);
/// Waiting for the person to unlock the Ledger or open the app.
const PERSON_WAIT: Duration = Duration::from_secs(180);

pub struct LedgerState {
    link: Mutex<Option<Arc<dyn Link>>>,
    cancels: AtomicU64,
}

impl LedgerState {
    pub fn new() -> Self {
        LedgerState {
            link: Mutex::new(None),
            cancels: AtomicU64::new(0),
        }
    }
}

#[derive(Clone, Serialize)]
struct Status {
    state: &'static str,
}

fn status(app: &AppHandle, state: &'static str) {
    let _ = app.emit("ledger://status", Status { state });
}

fn cancelled() -> Error {
    Error::Invalid("Cancelled".into())
}

// --- the APDU transport the client uses -----------------------------------------

struct Apdu {
    link: Arc<dyn Link>,
    wait: Duration,
}

#[async_trait]
impl Transport for Apdu {
    type Error = Fail;

    async fn exchange(&self, command: &APDUCommand) -> std::result::Result<(StatusWord, Vec<u8>), Fail> {
        let resp = self.link.exchange(&command.encode(), self.wait).await?;
        let (sw, data) = frame::split_status(&resp).ok_or_else(|| Fail::Link("empty response".into()))?;
        match StatusWord::try_from(sw) {
            Ok(s) => Ok((s, data.to_vec())),
            Err(_) => Err(Fail::App(status_error(sw))),
        }
    }
}

/// Status words outside the Bitcoin app's own, in plain words.
fn status_error(sw: u16) -> Error {
    match sw {
        0x5515 | 0x6b0c | 0x6982 => Error::Invalid("Unlock your Ledger with its PIN, then try again".into()),
        0x5501 | 0x6985 => Error::Invalid("Cancelled on the Ledger".into()),
        0x6e00 | 0x6e01 | 0x6d00 | 0x6511 | 0x6d02 => {
            Error::Invalid("Open the Bitcoin app on your Ledger, then try again".into())
        }
        0x6807 => Error::Invalid(
            "The Bitcoin app isn't installed on this Ledger. Install it with Ledger Live, then try again".into(),
        ),
        other => Error::Invalid(format!("The Ledger answered with an error ({other:04x})")),
    }
}

fn client_error(e: BitcoinClientError<Fail>) -> Fail {
    match e {
        BitcoinClientError::Transport(f) => f,
        BitcoinClientError::Device { status: StatusWord::Deny, .. } => {
            Fail::App(Error::Invalid("Cancelled on the Ledger".into()))
        }
        BitcoinClientError::Device { status, .. } => {
            Fail::App(Error::Invalid(format!("The Ledger refused the request ({status:?})")))
        }
        BitcoinClientError::UnsupportedAppVersion => Fail::App(update_app()),
        BitcoinClientError::InvalidPsbt => {
            Fail::App(Error::Invalid("The Ledger can't read this transaction".into()))
        }
        BitcoinClientError::InvalidResponse(m) => {
            tracing::warn!("ledger: invalid response: {m}");
            Fail::App(Error::Invalid(
                "The Ledger returned something this wallet didn't expect. Don't use this address or transaction"
                    .into(),
            ))
        }
        other => {
            tracing::warn!("ledger: {other:?}");
            Fail::App(Error::Invalid("The Ledger couldn't do that. Try again".into()))
        }
    }
}

fn update_app() -> Error {
    Error::Invalid("Update the Bitcoin app on your Ledger (needs 2.1 or newer) in Ledger Live, then try again".into())
}

// --- connecting and getting to the Bitcoin app --------------------------------------

/// The open link, or a new one.
async fn connect(app: &AppHandle, st: &LedgerState) -> Result<Arc<dyn Link>> {
    if let Some(l) = st.link.lock().await.clone() {
        return Ok(l);
    }
    status(app, "connecting");
    let a1 = app.clone();
    let a2 = app.clone();
    let link: Arc<dyn Link> = Arc::from(
        link::open(app, move || status(&a1, "bluetooth"), move || status(&a2, "pairing")).await?,
    );
    tracing::info!("ledger: connected over {:?}", link.via());
    *st.link.lock().await = Some(link.clone());
    Ok(link)
}

async fn drop_link(st: &LedgerState) {
    if let Some(l) = st.link.lock().await.take() {
        l.close().await;
    }
}

/// The running app's name and version (`B0 01`), or the status word.
async fn running_app(link: &Arc<dyn Link>) -> std::result::Result<std::result::Result<(String, String), u16>, Fail> {
    let resp = link.exchange(&[0xb0, 0x01, 0x00, 0x00, 0x00], QUICK).await?;
    let (sw, data) = frame::split_status(&resp).ok_or_else(|| Fail::Link("empty response".into()))?;
    if sw != 0x9000 {
        return Ok(Err(sw));
    }
    let field = |at: usize| -> Option<(String, usize)> {
        let len = *data.get(at)? as usize;
        let s = data.get(at + 1..at + 1 + len)?;
        Some((String::from_utf8_lossy(s).into_owned(), at + 1 + len))
    };
    let (name, next) = field(1).ok_or_else(|| Fail::Link("bad app info".into()))?;
    let (version, _) = field(next).unwrap_or_default();
    Ok(Ok((name, version)))
}

fn app_name(network: Network) -> &'static str {
    if network == Network::Bitcoin {
        "Bitcoin"
    } else {
        "Bitcoin Test"
    }
}

/// Version `a.b.c` at least 2.1.0 (wallet policies).
fn new_enough(version: &str) -> bool {
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major, minor) >= (2, 1)
}

/// A link to the Ledger with the Bitcoin app open and unlocked.
async fn ready(app: &AppHandle, st: &LedgerState, network: Network) -> Result<Arc<dyn Link>> {
    let cancels = st.cancels.load(Ordering::SeqCst);
    let started = std::time::Instant::now();
    let mut reconnects = 0;
    let want = app_name(network);
    loop {
        if st.cancels.load(Ordering::SeqCst) != cancels {
            return Err(cancelled());
        }
        if started.elapsed() > PERSON_WAIT {
            return Err(Error::Invalid(
                "The Ledger didn't get ready in time. Unlock it, open the Bitcoin app, then try again".into(),
            ));
        }
        let link = connect(app, st).await?;
        match running_app(&link).await {
            Err(Fail::App(e)) => return Err(e),
            Err(Fail::Link(why)) => {
                // Opening an app restarts the USB connection; Bluetooth may drop.
                tracing::info!("ledger: link dropped ({why}); reconnecting");
                drop_link(st).await;
                reconnects += 1;
                if reconnects > 8 {
                    return Err(link::lost_connection());
                }
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
            Ok(Err(0x5515 | 0x6b0c | 0x6982)) => {
                status(app, "unlock");
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            Ok(Err(sw)) => return Err(status_error(sw)),
            Ok(Ok((name, version))) if name == want => {
                if !new_enough(&version) {
                    return Err(update_app());
                }
                return Ok(link);
            }
            Ok(Ok((name, _))) if name == "BOLOS" => {
                status(app, "open-app");
                let mut apdu = vec![0xe0, 0xd8, 0x00, 0x00, want.len() as u8];
                apdu.extend_from_slice(want.as_bytes());
                match link.exchange(&apdu, PERSON_WAIT).await {
                    Ok(resp) => match frame::split_status(&resp).map(|(sw, _)| sw) {
                        Some(0x9000) => {}
                        Some(0x5501) | Some(0x6985) => {
                            return Err(Error::Invalid("Opening the Bitcoin app was declined on the Ledger".into()))
                        }
                        Some(sw) => return Err(status_error(sw)),
                        None => {}
                    },
                    Err(Fail::App(e)) => return Err(e),
                    Err(Fail::Link(_)) => drop_link(st).await,
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
            Ok(Ok((name, _))) => {
                // Another app (or the old Bitcoin Legacy app): close it first.
                tracing::info!("ledger: {name} is open; closing it");
                status(app, "open-app");
                let _ = link.exchange(&[0xb0, 0xa7, 0x00, 0x00, 0x00], QUICK).await;
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
        }
    }
}

/// Run `op` with the Bitcoin app ready. A dropped link is reconnected once.
async fn with_client<T, F, Fut>(app: &AppHandle, st: &LedgerState, network: Network, wait: Duration, op: F) -> Result<T>
where
    F: Fn(BitcoinClient<Apdu>) -> Fut,
    Fut: std::future::Future<Output = std::result::Result<T, Fail>>,
{
    for attempt in 0..2 {
        let link = ready(app, st, network).await?;
        let client = BitcoinClient::new(Apdu { link, wait });
        match op(client).await {
            Ok(v) => return Ok(v),
            Err(Fail::App(e)) => return Err(e),
            Err(Fail::Link(why)) => {
                tracing::warn!("ledger: lost the link ({why})");
                drop_link(st).await;
                if attempt == 1 {
                    return Err(link::lost_connection());
                }
            }
        }
    }
    Err(link::lost_connection())
}

async fn network(state: &AppState) -> Network {
    state.network().await.unwrap_or(crate::state::NETWORK)
}

fn path(numbers: &[u32]) -> DerivationPath {
    numbers.iter().map(|n| ChildNumber::from(*n)).collect::<Vec<_>>().into()
}

fn coin(network: Network) -> u32 {
    if network == Network::Bitcoin {
        0
    } else {
        1
    }
}

/// The standard single-sig policy for an account key.
fn policy(script: ScriptKind, fp: Fingerprint, account_path: DerivationPath, xpub: bitcoin::bip32::Xpub) -> WalletPolicy {
    let template = match script {
        ScriptKind::Wpkh => "wpkh(@0/**)",
        ScriptKind::Tr => "tr(@0/**)",
    };
    WalletPolicy::new(
        String::new(),
        Version::V2,
        template.to_string(),
        vec![WalletPubKey::from(((fp, account_path), xpub))],
    )
}

// --- commands ---------------------------------------------------------------------

/// Stop whatever is being asked of the Ledger (the screen was closed).
#[tauri::command]
pub async fn ledger_cancel(ledger: State<'_, LedgerState>) -> Result<()> {
    ledger.cancels.fetch_add(1, Ordering::SeqCst);
    drop_link(&ledger).await;
    Ok(())
}

/// One descriptor per account number:
/// `wpkh([fp/84h/0h/{n}h]xpub…/<0;1>/*)` (`tr`, `86h` for Taproot).
#[tauri::command]
pub async fn ledger_descriptors(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    script: String,
    accounts: Vec<u32>,
) -> Result<Vec<String>> {
    let script = ScriptKind::parse(&script)?;
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    if accounts.len() > 20 || accounts.iter().any(|n| *n >= 100) {
        return Err(Error::Invalid("Ask for accounts 0 to 99, at most 20 at a time".into()));
    }
    let network = network(&state).await;
    let accounts = Arc::new(accounts);
    with_client(&app, &ledger, network, QUICK, |client| {
        let accounts = accounts.clone();
        async move {
            let fp = client.get_master_fingerprint().await.map_err(client_error)?;
            let mut out = Vec::with_capacity(accounts.len());
            for n in accounts.iter() {
                let p = path(&[script.purpose() | HARDENED, coin(network) | HARDENED, n | HARDENED]);
                let xpub = client.get_extended_pubkey(&p, false).await.map_err(client_error)?;
                out.push(
                    helpers::descriptor_on(&helpers::LEDGER, script, network, &fp.to_string(), *n, &xpub.to_string())
                        .map_err(Fail::App)?,
                );
            }
            Ok(out)
        }
    })
    .await
}

/// The account (script, account path) the PSBT's inputs spend from, by the
/// Ledger's fingerprint `fp`.
fn spending_account(psbt: &Psbt, fp: Fingerprint) -> Result<(ScriptKind, DerivationPath)> {
    let mut found: Option<(ScriptKind, DerivationPath)> = None;
    for input in &psbt.inputs {
        let origin = input
            .tap_key_origins
            .values()
            .find(|(leaves, (f, _))| *f == fp && leaves.is_empty())
            .map(|(_, (_, p))| (ScriptKind::Tr, p.clone()))
            .or_else(|| {
                input
                    .bip32_derivation
                    .values()
                    .find(|(f, _)| *f == fp)
                    .map(|(_, p)| (ScriptKind::Wpkh, p.clone()))
            });
        let Some((script, full)) = origin else {
            return Err(Error::Invalid(
                "This Ledger doesn't hold the keys for this account. Connect the Ledger you added it with".into(),
            ));
        };
        let numbers: Vec<u32> = full.into_iter().map(|c| u32::from(*c)).collect();
        if numbers.len() != 5 || numbers[0] != (script.purpose() | HARDENED) {
            return Err(Error::Unsupported("sign this kind of coin on a Ledger".into()));
        }
        let account = path(&numbers[..3]);
        match &found {
            None => found = Some((script, account)),
            Some((s, a)) if *s == script && *a == account => {}
            Some(_) => {
                return Err(Error::Unsupported("sign coins from two accounts at once on a Ledger".into()))
            }
        }
    }
    found.ok_or_else(|| Error::Invalid("There's nothing to sign".into()))
}

/// Put the Ledger's signatures into the PSBT.
fn apply(psbt: &mut Psbt, sigs: Vec<(usize, SignPsbtYieldedObject)>) -> Result<()> {
    for (i, obj) in sigs {
        let input = psbt
            .inputs
            .get_mut(i)
            .ok_or_else(|| Error::Invalid("The Ledger signed an input that isn't there".into()))?;
        match obj {
            SignPsbtYieldedObject::Partial(PartialSignature::Sig(pk, sig)) => {
                input.partial_sigs.insert(pk, sig);
            }
            SignPsbtYieldedObject::Partial(PartialSignature::TapScriptSig(_, None, sig)) => {
                input.tap_key_sig = Some(sig);
            }
            SignPsbtYieldedObject::Partial(PartialSignature::TapScriptSig(key, Some(leaf), sig)) => {
                input.tap_script_sigs.insert((key, leaf), sig);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Sign an unsigned PSBT (base64) on the Ledger. Returns it with the
/// Ledger's signatures, ready for `resume`.
#[tauri::command]
pub async fn ledger_sign(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    psbt: String,
    account: Option<AccountId>,
) -> Result<String> {
    let unsigned = Psbt::from_str(psbt.trim())
        .map_err(|_| Error::Invalid("That isn't a transaction the Ledger can sign".into()))?;
    if let Some(id) = &account {
        if let Some(vault) = crate::bitbox::find_vault(&state, id).await? {
            return sign_vault(&app, &state, &ledger, vault, unsigned).await;
        }
    }
    let network = network(&state).await;
    let ui = app.clone();
    let unsigned = Arc::new(unsigned);
    with_client(&app, &ledger, network, CONFIRM_WAIT, |client| {
        let unsigned = unsigned.clone();
        let ui = ui.clone();
        async move {
            let fp = client.get_master_fingerprint().await.map_err(client_error)?;
            helpers::check_psbt_on(&helpers::LEDGER, &unsigned, fp).map_err(Fail::App)?;
            let (script, account_path) = spending_account(&unsigned, fp).map_err(Fail::App)?;
            let xpub = client.get_extended_pubkey(&account_path, false).await.map_err(client_error)?;
            let wallet = policy(script, fp, account_path, xpub);
            status(&ui, "confirm");
            let sigs = client.sign_psbt(&unsigned, &wallet, None).await.map_err(client_error)?;
            let mut psbt = (*unsigned).clone();
            apply(&mut psbt, sigs).map_err(Fail::App)?;
            if !helpers::fully_signed(&psbt) {
                return Err(Fail::App(Error::Invalid("The Ledger didn't sign every input".into())));
            }
            Ok(psbt.to_string())
        }
    })
    .await
}

/// Show receive address `index` of a Ledger account on the device, after
/// checking it matches the address this wallet derives. Returns the address.
#[tauri::command]
pub async fn ledger_show_address(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    account: AccountId,
    index: u32,
) -> Result<String> {
    let (pair, network) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let spec = u
            .config
            .accounts
            .iter()
            .find(|a| a.id() == &account)
            .ok_or_else(|| Error::AccountNotFound(account.0.clone()))?;
        match spec {
            AccountSpec::Hardware { descriptors, .. } => (descriptors.clone(), u.config.network),
            _ => return Err(Error::Unsupported("show its addresses on a Ledger".into())),
        }
    };
    let at = helpers::receive_path(&pair.external, index)?;
    let expected = descriptors::address_at(&pair, network, index)?;
    let ui = app.clone();
    with_client(&app, &ledger, network, CONFIRM_WAIT, |client| {
        let ui = ui.clone();
        let expected = expected.clone();
        let at = at.clone();
        async move {
            let fp = client.get_master_fingerprint().await.map_err(client_error)?;
            if fp != at.fingerprint {
                return Err(Fail::App(Error::Invalid(
                    "This Ledger doesn't hold this account's keys. Connect the Ledger you added it with".into(),
                )));
            }
            let account_path = path(&at.keypath[..3]);
            let xpub = client.get_extended_pubkey(&account_path, false).await.map_err(client_error)?;
            let wallet = policy(at.script, fp, account_path, xpub);
            status(&ui, "confirm");
            let shown = client
                .get_wallet_address(&wallet, None, false, index, true)
                .await
                .map_err(client_error)?
                .assume_checked()
                .to_string();
            if shown != expected {
                return Err(Fail::App(Error::Invalid(
                    "The Ledger showed a different address than this wallet. Don't use it".into(),
                )));
            }
            Ok(shown)
        }
    })
    .await
}

// --- multisig vaults --------------------------------------------------------------
//
// A vault is a wallet policy the Ledger has to be shown once ("registered"):
// the person checks the vault's name and every key on the device, and the
// Ledger answers with a proof (an HMAC) that it agreed. Signing and showing
// addresses need that proof each time. It's only useful to the Ledger that
// made it, so it's kept on this device alone (never in backups or synced):
// on another phone the vault is simply registered again.

/// What the Ledger agreed to: the name it was shown and its proof.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Registered {
    name: String,
    hmac: String,
}

type Registry = std::collections::BTreeMap<String, Registered>;

fn registry_path(state: &AppState) -> std::path::PathBuf {
    state.paths.root.join("ledger-vaults.json")
}

fn registry(state: &AppState) -> Registry {
    std::fs::read(registry_path(state))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn remember(state: &AppState, key: &str, entry: Registered) -> Result<()> {
    let mut all = registry(state);
    all.insert(key.to_string(), entry);
    let bytes = serde_json::to_vec(&all).map_err(|e| Error::Storage(e.to_string()))?;
    std::fs::write(registry_path(state), bytes).map_err(|e| Error::Storage(e.to_string()))
}

/// Which registration: this Ledger, this vault.
fn registry_key(fp: Fingerprint, external: &str) -> String {
    use bitcoin::hashes::{sha256, Hash};
    format!("{fp}:{}", sha256::Hash::hash(external.as_bytes()))
}

/// Whether a Ledger has been shown this vault from this device (any Ledger:
/// the vault's own, since only a key holder can register it).
pub(crate) fn vault_registered(state: &AppState, external: &str) -> bool {
    use bitcoin::hashes::{sha256, Hash};
    let tail = format!(":{}", sha256::Hash::hash(external.as_bytes()));
    registry(state).keys().any(|k| k.ends_with(&tail))
}

/// A name the Ledger can show: plain letters, at most 32 of them.
fn policy_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect();
    let clean: String = clean.trim().chars().take(32).collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() {
        "Vault".into()
    } else {
        clean
    }
}

/// The vault as a Ledger wallet policy, keys in the vault's own order.
fn vault_policy(name: &str, config: &MultisigConfig) -> Result<WalletPolicy> {
    let (threshold, sorted) = match config.policy {
        Policy::Multi { threshold, sorted } => (threshold, sorted),
        // An inheritance vault: the general wallet policy, with the heir's
        // key (the last) named twice on its two pairs of branches.
        Policy::Decaying { blocks } => {
            let bad = || Error::Invalid("This vault has a key the Ledger can't read".into());
            let mut keys = Vec::with_capacity(3);
            for c in &config.cosigners {
                let fp = Fingerprint::from_str(&c.fingerprint).map_err(|_| bad())?;
                let at = DerivationPath::from_str(&c.path).map_err(|_| bad())?;
                let xpub = bitcoin::bip32::Xpub::from_str(&c.xpub).map_err(|_| bad())?;
                keys.push(WalletPubKey::from(((fp, at), xpub)));
            }
            if keys.len() != 3 {
                return Err(bad());
            }
            return Ok(WalletPolicy::new(
                name.to_string(),
                Version::V2,
                format!("wsh(or_d(multi(2,@0/<0;1>/*,@1/<0;1>/*,@2/<0;1>/*),and_v(v:pkh(@2/<2;3>/*),older({blocks}))))"),
                keys,
            ));
        }
    };
    let kind = match config.script {
        ScriptType::P2wsh => AddressType::NativeSegwit,
        ScriptType::P2shP2wsh => AddressType::NestedSegwit,
        ScriptType::P2sh => AddressType::Legacy,
    };
    let bad = || Error::Invalid("This vault has a key the Ledger can't read".into());
    let mut keys = Vec::with_capacity(config.cosigners.len());
    for c in &config.cosigners {
        let fp = Fingerprint::from_str(&c.fingerprint).map_err(|_| bad())?;
        let at = DerivationPath::from_str(&c.path).map_err(|_| bad())?;
        let xpub = bitcoin::bip32::Xpub::from_str(&c.xpub).map_err(|_| bad())?;
        keys.push(WalletPubKey::from(((fp, at), xpub)));
    }
    WalletPolicy::new_multisig(name.to_string(), Version::V2, kind, threshold as usize, keys, sorted)
        .map_err(|_| Error::Unsupported("use this kind of vault on a Ledger".into()))
}

fn holds_key(config: &MultisigConfig, fp: Fingerprint) -> bool {
    config.cosigners.iter().any(|c| c.fingerprint.eq_ignore_ascii_case(&fp.to_string()))
}

fn not_this_ledger() -> Fail {
    Fail::App(Error::Invalid(
        "This Ledger doesn't hold a key in this vault. Connect the Ledger you added it with".into(),
    ))
}

fn hmac_of(entry: &Registered) -> Option<[u8; 32]> {
    use bitcoin::hex::FromHex;
    <[u8; 32]>::from_hex(&entry.hmac).ok()
}

/// The vault's policy and the Ledger's proof for it, registering the vault on
/// the Ledger first when this device has no proof yet (`again` asks anyway).
/// Returns whether the person just registered it.
async fn ensure_registered(
    client: &BitcoinClient<Apdu>,
    state: &AppState,
    ui: &AppHandle,
    vault: &crate::bitbox::Vault,
    again: bool,
) -> std::result::Result<(WalletPolicy, [u8; 32], bool), Fail> {
    let fp = client.get_master_fingerprint().await.map_err(client_error)?;
    if !holds_key(&vault.config, fp) {
        return Err(not_this_ledger());
    }
    let key = registry_key(fp, &vault.descriptors.external);
    if !again {
        if let Some(entry) = registry(state).get(&key) {
            if let Some(hmac) = hmac_of(entry) {
                let policy = vault_policy(&entry.name, &vault.config).map_err(Fail::App)?;
                return Ok((policy, hmac, false));
            }
        }
    }
    let name = policy_name(&vault.name);
    let policy = vault_policy(&name, &vault.config).map_err(Fail::App)?;
    status(ui, "confirm");
    let (_, hmac) = client.register_wallet(&policy).await.map_err(client_error)?;
    remember(state, &key, Registered { name, hmac: { use bitcoin::hex::DisplayHex; hmac.to_lower_hex_string() } }).map_err(Fail::App)?;
    Ok((policy, hmac, true))
}

async fn sign_vault(
    app: &AppHandle,
    state: &State<'_, AppState>,
    ledger: &State<'_, LedgerState>,
    vault: crate::bitbox::Vault,
    unsigned: Psbt,
) -> Result<String> {
    let network = vault.network;
    let vault = Arc::new(vault);
    let unsigned = Arc::new(unsigned);
    let ui = app.clone();
    let st: &AppState = state;
    with_client(app, ledger, network, CONFIRM_WAIT, |client| {
        let (vault, unsigned, ui) = (vault.clone(), unsigned.clone(), ui.clone());
        async move {
            let fp = client.get_master_fingerprint().await.map_err(client_error)?;
            helpers::check_multisig_psbt(&helpers::LEDGER, &unsigned, fp).map_err(Fail::App)?;
            let (policy, hmac, _) = ensure_registered(&client, st, &ui, &vault, false).await?;
            status(&ui, "confirm");
            let sigs = client.sign_psbt(&unsigned, &policy, Some(&hmac)).await.map_err(client_error)?;
            let mut psbt = (*unsigned).clone();
            apply(&mut psbt, sigs).map_err(Fail::App)?;
            if !helpers::signed_own_inputs(&psbt, fp) {
                return Err(Fail::App(Error::Invalid("The Ledger didn't sign this vault's inputs".into())));
            }
            Ok(psbt.to_string())
        }
    })
    .await
}

/// This Ledger's key for a multisig vault (BIP48 native SegWit):
/// `[fingerprint/48h/0h/{account}h/2h]xpub…`.
#[tauri::command]
pub async fn ledger_multisig_key(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    account: u32,
) -> Result<String> {
    let network = network(&state).await;
    let at = path(&helpers::multisig_account_keypath(network, account)?);
    with_client(&app, &ledger, network, QUICK, |client| {
        let at = at.clone();
        async move {
            let fp = client.get_master_fingerprint().await.map_err(client_error)?;
            let xpub = client.get_extended_pubkey(&at, false).await.map_err(client_error)?;
            helpers::multisig_key_on(&helpers::LEDGER, network, &fp.to_string(), account, &xpub.to_string())
                .map_err(Fail::App)
        }
    })
    .await
}

/// Register multisig vault `account` on the Ledger, unless this device
/// already has its proof (`again` registers regardless). Returns whether the
/// person registered it now.
#[tauri::command]
pub async fn ledger_register_multisig(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    account: AccountId,
    again: Option<bool>,
) -> Result<bool> {
    let vault = crate::bitbox::find_vault(&state, &account)
        .await?
        .ok_or_else(|| Error::Invalid("That account isn't a vault".into()))?;
    let network = vault.network;
    let vault = Arc::new(vault);
    let ui = app.clone();
    let st: &AppState = &state;
    let again = again.unwrap_or(false);
    with_client(&app, &ledger, network, CONFIRM_WAIT, |client| {
        let (vault, ui) = (vault.clone(), ui.clone());
        async move {
            let (_, _, now) = ensure_registered(&client, st, &ui, &vault, again).await?;
            Ok(now)
        }
    })
    .await
}

/// Show receive address `index` of multisig vault `account` on the Ledger
/// (registering the vault first if needed), after checking it matches the
/// address this wallet derives. Returns the address.
#[tauri::command]
pub async fn ledger_show_multisig_address(
    app: AppHandle,
    state: State<'_, AppState>,
    ledger: State<'_, LedgerState>,
    account: AccountId,
    index: u32,
) -> Result<String> {
    if index >= HARDENED {
        return Err(Error::Invalid("That address number is too large".into()));
    }
    let vault = crate::bitbox::find_vault(&state, &account)
        .await?
        .ok_or_else(|| Error::Invalid("That account isn't a vault".into()))?;
    let network = vault.network;
    let expected = descriptors::address_at(&vault.descriptors, network, index)?;
    let vault = Arc::new(vault);
    let ui = app.clone();
    let st: &AppState = &state;
    with_client(&app, &ledger, network, CONFIRM_WAIT, |client| {
        let (vault, ui, expected) = (vault.clone(), ui.clone(), expected.clone());
        async move {
            let (policy, hmac, _) = ensure_registered(&client, st, &ui, &vault, false).await?;
            status(&ui, "confirm");
            let shown = client
                .get_wallet_address(&policy, Some(&hmac), false, index, true)
                .await
                .map_err(client_error)?
                .assume_checked()
                .to_string();
            if shown != expected {
                return Err(Fail::App(Error::Invalid(
                    "The Ledger showed a different address than this wallet. Don't use it".into(),
                )));
            }
            Ok(shown)
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_versions() {
        assert!(new_enough("2.1.0"));
        assert!(new_enough("2.4.1"));
        assert!(!new_enough("2.0.6"));
        assert!(!new_enough("1.6.6"));
        assert_eq!(app_name(Network::Bitcoin), "Bitcoin");
    }

    #[test]
    fn plain_errors_for_device_states() {
        assert!(status_error(0x5515).to_string().contains("Unlock"));
        assert!(status_error(0x6807).to_string().contains("isn't installed"));
        assert!(status_error(0x6e01).to_string().contains("Open the Bitcoin app"));
    }

    #[test]
    fn vault_policy_matches_the_wallets_addresses() {
        use rail_onchain::multisig::Cosigner;
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let cosigners: Vec<Cosigner> = (1u8..=3)
            .map(|i| {
                let master = bitcoin::bip32::Xpriv::new_master(bitcoin::Network::Bitcoin, &[i; 32]).unwrap();
                let at = DerivationPath::from_str("m/48'/0'/0'/2'").unwrap();
                let xpub = bitcoin::bip32::Xpub::from_priv(&secp, &master.derive_priv(&secp, &at).unwrap());
                Cosigner {
                    fingerprint: master.fingerprint(&secp).to_string(),
                    path: "m/48'/0'/0'/2'".into(),
                    xpub: xpub.to_string(),
                    label: None,
                }
            })
            .collect();
        let config = MultisigConfig::sorted_p2wsh(2, cosigners.clone());
        let policy = vault_policy("Family", &config).unwrap();
        assert_eq!(policy.descriptor_template, "wsh(sortedmulti(2,@0/**,@1/**,@2/**))");
        assert_eq!(policy.keys.len(), 3);
        // What the Ledger will derive is what this wallet derives.
        let ledger = policy.get_descriptor(false).unwrap();
        let ours = config.descriptors().unwrap();
        let strip = |d: &str| d.split('#').next().unwrap().replace('\'', "h");
        assert_eq!(strip(&ledger), strip(&ours.external));
        let fp = Fingerprint::from_str(&cosigners[1].fingerprint).unwrap();
        assert!(holds_key(&config, fp));
        assert!(!holds_key(&config, Fingerprint::from_str("00000000").unwrap()));
    }

    /// The inheritance vault as the Ledger is told about it: what the
    /// Ledger derives from the policy is exactly what this wallet derives,
    /// for receive and for change.
    #[test]
    fn inheritance_policy_matches_the_wallets_addresses() {
        use rail_onchain::multisig::Cosigner;
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let cosigners: Vec<Cosigner> = (1u8..=3)
            .map(|i| {
                let master = bitcoin::bip32::Xpriv::new_master(bitcoin::Network::Bitcoin, &[i; 32]).unwrap();
                let at = DerivationPath::from_str("m/48'/0'/0'/2'").unwrap();
                let xpub = bitcoin::bip32::Xpub::from_priv(&secp, &master.derive_priv(&secp, &at).unwrap());
                Cosigner { fingerprint: master.fingerprint(&secp).to_string(), path: "m/48'/0'/0'/2'".into(), xpub: xpub.to_string(), label: None }
            })
            .collect();
        let config = MultisigConfig::decaying(52_560, cosigners);
        let policy = vault_policy("Family", &config).unwrap();
        assert_eq!(
            policy.descriptor_template,
            "wsh(or_d(multi(2,@0/<0;1>/*,@1/<0;1>/*,@2/<0;1>/*),and_v(v:pkh(@2/<2;3>/*),older(52560))))"
        );
        assert_eq!(policy.keys.len(), 3);
        let ours = config.descriptors().unwrap();
        let strip = |d: &str| d.split('#').next().unwrap().replace('\'', "h");
        assert_eq!(strip(&policy.get_descriptor(false).unwrap()), strip(&ours.external));
        assert_eq!(strip(&policy.get_descriptor(true).unwrap()), strip(&ours.internal));
    }

    #[test]
    fn names_the_ledger_can_show() {
        assert_eq!(policy_name("  Family vault 🔐 "), "Family vault");
        assert_eq!(policy_name("🔐"), "Vault");
        assert_eq!(policy_name(&"a".repeat(80)).len(), 32);
        let a = registry_key(Fingerprint::from_str("aabbccdd").unwrap(), "wsh(x)");
        let b = registry_key(Fingerprint::from_str("aabbccdd").unwrap(), "wsh(y)");
        assert_ne!(a, b);
        let e = Registered { name: "V".into(), hmac: "07".repeat(32) };
        assert_eq!(hmac_of(&e), Some([7u8; 32]));
        assert_eq!(hmac_of(&Registered { name: "V".into(), hmac: "zz".into() }), None);
    }
}
