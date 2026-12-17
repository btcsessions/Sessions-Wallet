//! Spending from a group vault, and the group's chat.
//!
//! A payment is proposed by sending the PSBT to the group; each key holder
//! signs (or declines) on their own phone and sends their signature back.
//! What every phone shows comes from replaying the group's messages through
//! `sessions_group::spend::reduce`, and a signature only counts once it
//! verifies against the transaction: never on a member's say-so.
//!
//! Whoever's signature completes the quorum sends the transaction and tells
//! the group. A cancel asks every phone to drop the payment; it can't erase
//! signatures already given, and the screen says so.

use std::collections::BTreeMap;
use std::str::FromStr;

use bitcoin::Psbt;
use rail_onchain::multisig::{self, MultisigConfig};
use serde::Serialize;
use sessions_core::wallet::Execution;
use sessions_core::{AccountId, Error, Method, Result, SendQuote, UnsignedPsbt};
use sessions_group::msg::{self, Broadcast, Cancel, Decline, Msg, Signature, Spend, WalletMsg};
use sessions_group::spend::{self, SpendState};
use tauri::{AppHandle, State};

use crate::group::{self, GroupVault};
use crate::state::AppState;

/// Marmot's own chat message kind.
const KIND_CHAT: u16 = 9;
const CHAT_MAX: usize = 1000;

struct Ctx {
    vault: GroupVault,
    account: AccountId,
    me: String,
    config: MultisigConfig,
    /// Who holds each of the vault's keys (wallet public key, hex), in the
    /// order of `config.cosigners`. `None`: a key with no holder recorded.
    holders: Vec<Option<String>>,
    names: BTreeMap<String, String>,
    network: sessions_core::Network,
    hash: String,
}

async fn ctx(app: &AppHandle, state: &AppState, account: &str) -> Result<Ctx> {
    let vault = group::vault_for_account(state, account)
        .ok_or_else(|| Error::Invalid("That isn't a group vault on this phone".into()))?;
    let v = group::view(app, state, &vault.group_id).await?;
    let id = AccountId(account.to_string());
    let (config, keys, network) = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let spec = crate::vault::find(&u.config, &id)?;
        let (config, keys) = crate::vault::vault_keys(spec, u.config.network, &crate::vault::our_fingerprint(u)?)?;
        (config, keys, u.config.network)
    };
    let holders = config
        .cosigners
        .iter()
        .map(|c| {
            keys.iter()
                .find(|k| k.xpub == c.xpub)
                .and_then(|k| k.holder.as_ref())
                .and_then(|h| crate::nostr_id::parse_pubkey(&h.npub).ok())
        })
        .collect();
    let hash = match &vault.hash {
        Some(h) => h.clone(),
        None => sessions_group::setup::descriptor_hash(&config.descriptor_with_checksum()?),
    };
    Ok(Ctx {
        names: v.members.iter().map(|m| (m.pubkey.clone(), m.name.clone())).collect(),
        me: v.me,
        vault,
        account: id,
        config,
        holders,
        network,
        hash,
    })
}

impl Ctx {
    fn people(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for h in self.holders.iter().flatten() {
            if !out.contains(h) {
                out.push(h.clone());
            }
        }
        out
    }

    fn name(&self, who: &str) -> String {
        if who == self.me {
            "You".into()
        } else {
            self.names.get(who).cloned().unwrap_or_else(|| "Someone".into())
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignerView {
    pub pubkey: String,
    pub name: String,
    pub me: bool,
    /// "signed", "declined" or "waiting".
    pub state: String,
    /// What they said when declining.
    pub note: String,
}

/// One payment as this phone sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendView {
    pub id: String,
    pub account: String,
    pub mine: bool,
    pub proposer: String,
    pub note: String,
    pub created_at: u64,
    pub amount_sat: u64,
    pub fee_sat: u64,
    /// Where it goes: the address, or "3 recipients".
    pub to: String,
    /// Every verified signature so far, combined.
    pub psbt: String,
    pub signers: Vec<SignerView>,
    pub signed: u8,
    pub needed: u8,
    /// Enough signatures to send.
    pub ready: bool,
    pub cancelled: bool,
    pub txid: Option<String>,
    /// Waiting on us: open, not enough signatures, and we haven't answered.
    pub needs_me: bool,
    /// We hold another key that hasn't signed yet (an inheritance vault's
    /// owner: this phone has signed, the hardware wallet hasn't).
    pub can_sign_more: bool,
    /// Enough people have declined that it can no longer reach its quorum.
    pub stuck: bool,
    /// The payment as a paused plan, for the signing and sending screens.
    pub execution: Execution,
}

fn view_of(c: &Ctx, s: &SpendState) -> Option<SpendView> {
    let original = Psbt::from_str(s.psbt.trim()).ok()?;
    // The transaction must be this vault's: otherwise it isn't ours to show.
    multisig::signers(&c.config, &original).ok()?;
    // Start from no signatures and take only ones that verify: what a PSBT
    // claims to carry (the proposer's included) is never taken on trust.
    let mut psbt = original.clone();
    for i in psbt.inputs.iter_mut() {
        i.partial_sigs.clear();
        i.final_script_sig = None;
        i.final_script_witness = None;
    }
    let _ = multisig::combine_verified(&c.config, &mut psbt, &original);
    for g in &s.signatures {
        if let Ok(theirs) = Psbt::from_str(g.psbt.trim()) {
            let _ = multisig::combine_verified(&c.config, &mut psbt, &theirs);
        }
    }
    let signed_keys = multisig::signers(&c.config, &psbt).ok()?;
    let signed = signed_keys.iter().filter(|b| **b).count() as u8;
    let needed = c.config.threshold();
    let people = c.people();
    let signers: Vec<SignerView> = people
        .iter()
        .map(|p| {
            let has_signed = c
                .holders
                .iter()
                .zip(&signed_keys)
                .any(|(h, s)| *s && h.as_deref() == Some(p.as_str()));
            let declined = s.declined.iter().find(|d| d.by == *p);
            SignerView {
                pubkey: p.clone(),
                name: c.name(p),
                me: *p == c.me,
                state: if has_signed {
                    "signed"
                } else if declined.is_some() {
                    "declined"
                } else {
                    "waiting"
                }
                .into(),
                note: declined.filter(|_| !has_signed).map(|d| d.note.clone()).unwrap_or_default(),
            }
        })
        .collect();
    let destinations = multisig::destinations(&c.config, &psbt, c.network).ok()?;
    let amount_sat: u64 = destinations.iter().map(|d| d.1).sum();
    let fee_sat = psbt.fee().map(|f| f.to_sat()).unwrap_or(0);
    let to = match destinations.as_slice() {
        [one] => one.0.clone(),
        [] => "This vault".into(),
        many => format!("{} recipients", many.len()),
    };
    let ready = signed >= needed;
    let mine_unsigned = c
        .holders
        .iter()
        .zip(&signed_keys)
        .any(|(h, s)| !*s && h.as_deref() == Some(c.me.as_str()));
    let mine_state = signers.iter().find(|x| x.me).map(|x| x.state.clone());
    // Keys that can still sign: one whose holder hasn't said no. (One each
    // in an ordinary vault; an inheritance vault's owner holds two.)
    let can_still = c
        .holders
        .iter()
        .flatten()
        .filter(|h| signers.iter().any(|x| x.pubkey == **h && x.state != "declined"))
        .count() as u8;
    Some(SpendView {
        id: s.id.clone(),
        account: c.account.0.clone(),
        mine: s.proposer == c.me,
        proposer: c.name(&s.proposer),
        note: s.note.clone(),
        created_at: s.created_at,
        amount_sat,
        fee_sat,
        to,
        needs_me: s.open() && !ready && mine_state.as_deref() == Some("waiting"),
        can_sign_more: s.open() && !ready && mine_unsigned && mine_state.as_deref() == Some("signed"),
        stuck: s.open() && !ready && can_still < needed,
        execution: Execution {
            payments: Vec::new(),
            awaiting_signature: Some(SendQuote {
                account: c.account.clone(),
                method: Method::BitcoinAddress,
                amount_sat,
                fee_sat,
                handle: original.to_string(),
                needs_signature: Some(UnsignedPsbt {
                    psbt_base64: psbt.to_string(),
                    signatures_needed: needed.saturating_sub(signed),
                }),
                private: false,
                payjoin: false,
                notes: Vec::new(),
                parts: Vec::new(),
            }),
            remaining: Vec::new(),
            amount_sat,
            label: Some(s.note.clone()).filter(|n| !n.is_empty()),
        },
        psbt: psbt.to_string(),
        signers,
        signed,
        needed,
        ready,
        cancelled: s.cancelled,
        txid: s.broadcast.clone(),
    })
}

fn views(c: &Ctx, msgs: &[Msg]) -> Vec<SpendView> {
    spend::reduce(msgs, &c.hash, &c.people())
        .iter()
        .filter_map(|s| view_of(c, s))
        .collect()
}

fn now() -> u64 {
    crate::group_join::now()
}

/// The group's messages plus one we've just sent, so the answer shows it
/// even before group messaging hands it back (a duplicate changes nothing).
async fn msgs_with(app: &AppHandle, c: &Ctx, sent: Option<&WalletMsg>) -> Result<Vec<Msg>> {
    let mut msgs = group::wallet_msgs(app, &c.vault.group_id).await?;
    if let Some(w) = sent {
        msgs.push(Msg {
            id: format!("local-{}", msg::new_id()),
            sender: c.me.clone(),
            kind: w.kind(),
            content: w.content(),
            created_at: now(),
        });
    }
    Ok(msgs)
}

fn pick(list: Vec<SpendView>, id: &str) -> Result<SpendView> {
    list.into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| Error::Invalid("That payment isn't in this vault any more".into()))
}

/// A group vault's payments, newest first: the open ones, and the last few
/// that were sent or cancelled.
#[tauri::command]
pub async fn group_spends(app: AppHandle, state: State<'_, AppState>, account: String) -> Result<Vec<SpendView>> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let mut list = views(&c, &msgs_with(&app, &c, None).await?);
    list.reverse();
    let mut closed = 0;
    list.retain(|s| {
        if s.txid.is_none() && !s.cancelled {
            return true;
        }
        closed += 1;
        closed <= 5
    });
    Ok(list)
}

/// Ask the group to sign a payment. `psbt` is the vault's own transaction,
/// with our signature on it when our key is on this phone.
#[tauri::command]
pub async fn group_spend_propose(
    app: AppHandle,
    state: State<'_, AppState>,
    account: String,
    psbt: String,
    note: Option<String>,
) -> Result<SpendView> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let parsed = Psbt::from_str(psbt.trim()).map_err(|_| Error::Invalid("That isn't a PSBT".into()))?;
    multisig::signers(&c.config, &parsed)?;
    let id = msg::new_id();
    let w = WalletMsg::Spend(Spend {
        id: id.clone(),
        vault: c.hash.clone(),
        psbt: parsed.to_string(),
        note: note.unwrap_or_default().trim().chars().take(140).collect(),
    });
    group::noted("asking the group to sign", group::send(&app, &c.vault.group_id, &w).await)?;
    // Our own proposal never needs announcing to us.
    let _ = group::first_notice(&state, &format!("spend:{id}"));
    pick(views(&c, &msgs_with(&app, &c, Some(&w)).await?), &id)
}

/// Add our signature: `psbt` carries it (from this phone's key or a
/// hardware wallet). It must verify against the payment.
#[tauri::command]
pub async fn group_spend_sign(
    app: AppHandle,
    state: State<'_, AppState>,
    account: String,
    id: String,
    psbt: String,
) -> Result<SpendView> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let current = pick(views(&c, &msgs_with(&app, &c, None).await?), &id)?;
    if current.cancelled || current.txid.is_some() {
        return Err(Error::Invalid("This payment was already sent or cancelled".into()));
    }
    let mut ours = Psbt::from_str(&current.psbt).map_err(|_| Error::Invalid("That isn't a PSBT".into()))?;
    let theirs = Psbt::from_str(psbt.trim()).map_err(|_| Error::Invalid("That isn't a signed transaction (PSBT)".into()))?;
    if multisig::combine_verified(&c.config, &mut ours, &theirs)? == 0 {
        return Err(Error::Invalid(
            "No new signature in that. Make sure it's this payment, signed by a key that hasn't signed yet".into(),
        ));
    }
    let w = WalletMsg::Signature(Signature { spend: id.clone(), psbt: theirs.to_string() });
    group::noted("sending the signature", group::send(&app, &c.vault.group_id, &w).await)?;
    pick(views(&c, &msgs_with(&app, &c, Some(&w)).await?), &id)
}

/// Sign with this phone's own key (when our key in the vault is the
/// phone's): the person has seen the amount and where it goes, and tapped Sign.
#[tauri::command]
pub async fn group_spend_sign_phone(
    app: AppHandle,
    state: State<'_, AppState>,
    account: String,
    id: String,
) -> Result<SpendView> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let current = pick(views(&c, &msgs_with(&app, &c, None).await?), &id)?;
    let signed = {
        let guard = state.inner.lock().await;
        let u = guard.as_ref().ok_or(Error::Locked)?;
        let a = u
            .onchain
            .get(&c.account)
            .ok_or_else(|| Error::Invalid("That vault isn't open on this phone".into()))?;
        a.sign_own(&current.psbt)?
    };
    group_spend_sign(app, state, account, id, signed).await.map_err(|e| match e {
        Error::Invalid(m) if m.starts_with("No new signature") => {
            Error::Invalid("This phone doesn't hold a key that still needs to sign this payment".into())
        }
        e => e,
    })
}

#[tauri::command]
pub async fn group_spend_decline(
    app: AppHandle,
    state: State<'_, AppState>,
    account: String,
    id: String,
    note: Option<String>,
) -> Result<SpendView> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let w = WalletMsg::Decline(Decline {
        spend: id.clone(),
        note: note.unwrap_or_default().trim().chars().take(140).collect(),
    });
    group::noted("declining", group::send(&app, &c.vault.group_id, &w).await)?;
    pick(views(&c, &msgs_with(&app, &c, Some(&w)).await?), &id)
}

/// The proposer withdraws a payment: every phone drops it.
#[tauri::command]
pub async fn group_spend_cancel(app: AppHandle, state: State<'_, AppState>, account: String, id: String) -> Result<()> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let current = pick(views(&c, &msgs_with(&app, &c, None).await?), &id)?;
    if !current.mine {
        return Err(Error::Invalid("Only the person who proposed it can cancel it. You can decline instead".into()));
    }
    let w = WalletMsg::Cancel(Cancel { spend: id, replacement: None });
    group::noted("cancelling", group::send(&app, &c.vault.group_id, &w).await)
}

/// We sent it: tell the group.
#[tauri::command]
pub async fn group_spend_sent(
    app: AppHandle,
    state: State<'_, AppState>,
    account: String,
    id: String,
    txid: String,
) -> Result<()> {
    state.check_screen()?;
    let c = ctx(&app, &state, &account).await?;
    let w = WalletMsg::Broadcast(Broadcast { spend: id, txid });
    group::noted("telling the group it was sent", group::send(&app, &c.vault.group_id, &w).await)
}

// ---- Chat ------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatItem {
    pub id: String,
    pub at: u64,
    /// "text" (someone said it) or "event" (something happened in the vault).
    pub kind: String,
    pub from: String,
    pub name: String,
    pub mine: bool,
    pub text: String,
    /// The payment an event is about, to open it.
    pub spend: Option<String>,
    /// For events: "good", "warn", "sent" or "plain".
    pub tone: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatPerson {
    pub pubkey: String,
    pub name: String,
    pub me: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatView {
    pub group_id: String,
    pub name: String,
    pub account: Option<String>,
    pub people: Vec<ChatPerson>,
    pub items: Vec<ChatItem>,
}

async fn texts(app: &AppHandle, group: &str) -> Result<Vec<tauri_plugin_marmot::Message>> {
    group::marmot(app).messages(group, &[KIND_CHAT], 300).await.map_err(group::net)
}

/// The group's conversation with what happened in the vault in between.
#[tauri::command]
pub async fn group_chat(app: AppHandle, state: State<'_, AppState>, group_id: String) -> Result<ChatView> {
    state.check_screen()?;
    let v = group::view(&app, &state, &group_id).await?;
    let name_of = |who: &str| {
        if who == v.me {
            "You".to_string()
        } else {
            v.members.iter().find(|m| m.pubkey == who).map(|m| m.name.clone()).unwrap_or_else(|| "Someone".into())
        }
    };
    let mut items: Vec<ChatItem> = texts(&app, &group_id)
        .await?
        .into_iter()
        .map(|m| ChatItem {
            id: m.id,
            at: m.created_at,
            kind: "text".into(),
            name: name_of(&m.sender),
            mine: m.sender == v.me,
            from: m.sender,
            text: m.content.chars().take(CHAT_MAX).collect(),
            spend: None,
            tone: "plain".into(),
        })
        .collect();

    let wallet = group::wallet_msgs(&app, &group_id).await?;
    let spends: BTreeMap<String, SpendView> = match &v.vault.account {
        Some(a) => match ctx(&app, &state, a).await {
            Ok(c) => views(&c, &wallet).into_iter().map(|s| (s.id.clone(), s)).collect(),
            Err(_) => BTreeMap::new(),
        },
        None => BTreeMap::new(),
    };
    let mut seen_spend: Vec<String> = Vec::new();
    let mut finalized = false;
    for m in &wallet {
        let Ok(w) = WalletMsg::parse(m.kind, &m.content) else { continue };
        let who = name_of(&m.sender);
        let (text, spend, tone) = match w {
            WalletMsg::Key(_) => (format!("{who} added {} key", if m.sender == v.me { "your" } else { "their" }), None, "plain"),
            WalletMsg::Finalize(_) if !finalized => {
                finalized = true;
                match &v.setup {
                    Some(s) => (format!("Vault ready · {} of {}", s.proposal.threshold, s.slots.len()), None, "good"),
                    None => continue,
                }
            }
            WalletMsg::Spend(s) => {
                let Some(sv) = spends.get(&s.id).filter(|_| !seen_spend.contains(&s.id)) else { continue };
                seen_spend.push(s.id.clone());
                (format!("{who} proposed {} sats", crate::alerts::sats(sv.amount_sat)), Some(s.id), "warn")
            }
            WalletMsg::Signature(g) if spends.contains_key(&g.spend) => (format!("{who} signed"), Some(g.spend), "good"),
            WalletMsg::Decline(d) if spends.contains_key(&d.spend) => (format!("{who} declined"), Some(d.spend), "plain"),
            WalletMsg::Cancel(x) if spends.get(&x.spend).is_some_and(|s| s.cancelled) => {
                (format!("{who} cancelled the payment"), Some(x.spend), "plain")
            }
            WalletMsg::Broadcast(b) => {
                let Some(sv) = spends.get(&b.spend).filter(|s| s.txid.as_deref() == Some(b.txid.as_str())) else { continue };
                (format!("Sent · {} sats", crate::alerts::sats(sv.amount_sat)), Some(b.spend), "sent")
            }
            _ => continue,
        };
        items.push(ChatItem {
            id: m.id.clone(),
            at: m.created_at,
            kind: "event".into(),
            from: m.sender.clone(),
            name: who,
            mine: m.sender == v.me,
            text,
            spend,
            tone: tone.into(),
        });
    }
    items.sort_by_key(|i| i.at);
    Ok(ChatView {
        group_id,
        name: v.vault.name.clone(),
        account: v.vault.account.clone(),
        people: v
            .members
            .iter()
            .map(|m| ChatPerson { pubkey: m.pubkey.clone(), name: m.name.clone(), me: m.pubkey == v.me })
            .collect(),
        items,
    })
}

#[tauri::command]
pub async fn group_chat_send(app: AppHandle, state: State<'_, AppState>, group_id: String, text: String) -> Result<()> {
    state.check_screen()?;
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    if text.chars().count() > CHAT_MAX {
        return Err(Error::Invalid(format!("Keep a message under {CHAT_MAX} characters")));
    }
    group::ready(&app, &state).await?;
    group::noted("sending the message", group::marmot(&app).send_text(&group_id, text).await.map_err(group::net))
}

/// The chat is on screen: everything so far counts as read here.
#[tauri::command]
pub async fn group_chat_read(state: State<'_, AppState>, group_id: String) -> Result<()> {
    group::set_chat_read(&state, &group_id, now())
}

/// For the pump: payments waiting on us (announced once each) and unread
/// chat messages.
/// Payments waiting on us, unread chat, and payments sent so far. A payment
/// someone else just sent is looked up on the chain straight away, so this
/// device shows it without waiting for its next routine check.
pub(crate) async fn badges(app: &AppHandle, state: &AppState, v: &GroupVault, account: &str) -> Result<(u32, u32, u32)> {
    let c = ctx(app, state, account).await?;
    let list = views(&c, &group::wallet_msgs(app, &v.group_id).await?);
    let mut needs = 0;
    for s in list.iter().filter(|s| s.needs_me) {
        needs += 1;
        if !s.mine && group::first_notice(state, &format!("spend:{}", s.id)) && state.alerts.settings().notify {
            let title = format!("{} needs you", v.name);
            let body = if s.note.is_empty() {
                format!("{} proposed {} sats", s.proposer, crate::alerts::sats(s.amount_sat))
            } else {
                format!("{} proposed {} sats: {}", s.proposer, crate::alerts::sats(s.amount_sat), s.note)
            };
            tauri_plugin_alerts::post(&tauri_plugin_alerts::Notice {
                key: &format!("spend:{}", s.id),
                title: &title,
                body: &body,
                public_title: "A vault needs you",
            });
        }
    }
    let read = group::chat_read_at(state, &v.group_id);
    let unread = texts(app, &v.group_id)
        .await
        .map(|t| t.iter().filter(|m| m.sender != c.me && m.created_at > read).count() as u32)
        .unwrap_or(0);
    let sent = list.iter().filter(|s| s.txid.is_some()).count() as u32;
    let fresh = list
        .iter()
        .filter(|s| s.txid.is_some())
        .any(|s| group::first_notice(state, &format!("sent:{}", s.id)));
    if fresh {
        let wallet = state.inner.lock().await.as_ref().map(|u| u.wallet.clone());
        if let Some(w) = wallet {
            if let Ok(a) = w.account(&sessions_core::AccountId(account.to_string())).await {
                if let Err(e) = a.sync().await {
                    tracing::warn!("group: couldn't check the vault after a payment was sent: {e}");
                }
            }
        }
    }
    Ok((needs, unread, sent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::bip32::{ChildNumber, DerivationPath, Xpriv, Xpub};
    use bitcoin::secp256k1::{Message, Secp256k1};
    use bitcoin::sighash::{EcdsaSighashType, SighashCache};
    use bitcoin::{absolute, transaction, Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Witness};
    use rail_onchain::multisig::Cosigner;
    use sessions_core::Network;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    /// Account-level private keys of three members at m/48'/0'/0'/2'.
    fn accounts() -> Vec<(Xpriv, String)> {
        let secp = Secp256k1::new();
        (1u8..=3)
            .map(|i| {
                let m = Xpriv::new_master(bitcoin::NetworkKind::Main, &[i; 32]).unwrap();
                let fp = m.fingerprint(&secp);
                let p = DerivationPath::from_str("m/48'/0'/0'/2'").unwrap();
                let a = m.derive_priv(&secp, &p).unwrap();
                let x = Xpub::from_priv(&secp, &a);
                (a, format!("[{fp}/48h/0h/0h/2h]{x}"))
            })
            .collect()
    }

    fn ctx_for(me: &str) -> (Ctx, Vec<Xpriv>) {
        let accts = accounts();
        let cosigners: Vec<Cosigner> = accts.iter().map(|(_, k)| Cosigner::parse(k, Network::Bitcoin).unwrap()).collect();
        let config = MultisigConfig::sorted_p2wsh(2, cosigners);
        let by_key: Vec<(String, &str)> = accts
            .iter()
            .zip([A, B, C])
            .map(|((_, k), who)| (Cosigner::parse(k, Network::Bitcoin).unwrap().xpub, who))
            .collect();
        let holders = config
            .cosigners
            .iter()
            .map(|c| by_key.iter().find(|(x, _)| *x == c.xpub).map(|(_, w)| w.to_string()))
            .collect();
        let hash = sessions_group::setup::descriptor_hash(&config.descriptor_with_checksum().unwrap());
        let c = Ctx {
            vault: GroupVault {
                group_id: "g".into(),
                name: "Family vault".into(),
                threshold: 2,
                total: 3,
                creator: me == A,
                proposal: Some("p".into()),
                account: Some("vault-1".into()),
                names: BTreeMap::new(),
                created: 0,
                hash: Some(hash.clone()),
                my_device: None,
                timer: None,
            },
            account: AccountId("vault-1".into()),
            me: me.into(),
            config,
            holders,
            names: BTreeMap::from([(A.to_string(), "Ben".to_string()), (B.to_string(), "Mia".to_string()), (C.to_string(), "Dan".to_string())]),
            network: Network::Bitcoin,
            hash,
        };
        (c, accts.into_iter().map(|(a, _)| a).collect())
    }

    /// A payment of 250,000 sats from the vault's first address, unsigned.
    fn payment(c: &Ctx) -> Psbt {
        let secp = Secp256k1::new();
        let step = [ChildNumber::from_normal_idx(0).unwrap(), ChildNumber::from_normal_idx(0).unwrap()];
        let mut keys: Vec<bitcoin::PublicKey> = c
            .config
            .cosigners
            .iter()
            .map(|x| bitcoin::PublicKey::new(Xpub::from_str(&x.xpub).unwrap().derive_pub(&secp, &step).unwrap().public_key))
            .collect();
        keys.sort_by_key(|k| k.to_bytes());
        let mut b = bitcoin::blockdata::script::Builder::new().push_int(2);
        for k in &keys {
            b = b.push_key(k);
        }
        let witness_script = b.push_int(3).push_opcode(bitcoin::opcodes::all::OP_CHECKMULTISIG).into_script();
        let spk = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
        let first = bitcoin::Address::from_str(&c.config.first_address(Network::Bitcoin).unwrap()).unwrap().assume_checked();
        assert_eq!(first.script_pubkey(), spk, "the test's script is the vault's first address");
        let to = bitcoin::Address::from_str("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4").unwrap().assume_checked();
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint { txid: bitcoin::Txid::from_str(&"11".repeat(32)).unwrap(), vout: 0 },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                witness: Witness::new(),
            }],
            output: vec![TxOut { value: Amount::from_sat(250_000), script_pubkey: to.script_pubkey() }],
        };
        let mut psbt = Psbt::from_unsigned_tx(tx).unwrap();
        psbt.inputs[0].witness_utxo = Some(TxOut { value: Amount::from_sat(250_564), script_pubkey: spk });
        psbt.inputs[0].witness_script = Some(witness_script);
        for x in &c.config.cosigners {
            let xp = Xpub::from_str(&x.xpub).unwrap();
            let child = xp.derive_pub(&secp, &step).unwrap();
            let path = DerivationPath::from_str("m/48'/0'/0'/2'/0/0").unwrap();
            psbt.inputs[0].bip32_derivation.insert(child.public_key, (bitcoin::bip32::Fingerprint::from_str(&x.fingerprint).unwrap(), path));
        }
        psbt
    }

    fn signed_by(psbt: &Psbt, key: &Xpriv) -> Psbt {
        let secp = Secp256k1::new();
        let step = [ChildNumber::from_normal_idx(0).unwrap(), ChildNumber::from_normal_idx(0).unwrap()];
        let child = key.derive_priv(&secp, &step).unwrap();
        let mut out = psbt.clone();
        let ws = out.inputs[0].witness_script.clone().unwrap();
        let value = out.inputs[0].witness_utxo.clone().unwrap().value;
        let hash = SighashCache::new(&out.unsigned_tx).p2wsh_signature_hash(0, &ws, value, EcdsaSighashType::All).unwrap();
        let digest: [u8; 32] = *hash.as_ref();
        let sig = secp.sign_ecdsa(&Message::from_digest(digest), &child.private_key);
        out.inputs[0].partial_sigs.insert(
            bitcoin::PublicKey::new(child.private_key.public_key(&secp)),
            bitcoin::ecdsa::Signature { signature: sig, sighash_type: EcdsaSighashType::All },
        );
        out
    }

    fn msg(n: usize, sender: &str, w: WalletMsg) -> Msg {
        Msg { id: format!("m{n}"), sender: sender.into(), kind: w.kind(), content: w.content(), created_at: n as u64 }
    }

    #[test]
    fn a_payment_goes_from_proposed_to_ready_on_verified_signatures_only() {
        let (c, keys) = ctx_for(C);
        let unsigned = payment(&c);
        // Ben proposes with his own signature, and a made-up one for Dan.
        let mut proposed = signed_by(&unsigned, &keys[0]);
        let dans = signed_by(&unsigned, &keys[2]).inputs[0].partial_sigs.keys().next().copied().unwrap();
        let bens_sig = *proposed.inputs[0].partial_sigs.values().next().unwrap();
        proposed.inputs[0].partial_sigs.insert(dans, bens_sig);
        let spend = |p: &Psbt| WalletMsg::Spend(Spend { id: "s1".into(), vault: c.hash.clone(), psbt: p.to_string(), note: "Roof repair deposit".into() });
        let mut msgs = vec![msg(1, A, spend(&proposed))];

        let v = views(&c, &msgs);
        let s = &v[0];
        assert_eq!((s.amount_sat, s.fee_sat, s.to.as_str()), (250_000, 564, "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"));
        assert_eq!((s.signed, s.needed, s.ready), (1, 2, false), "the made-up signature doesn't count");
        assert_eq!(s.proposer, "Ben");
        assert!(!s.mine && s.needs_me);
        let state = |name: &str| s.signers.iter().find(|x| x.name == name).map(|x| x.state.clone()).unwrap();
        assert_eq!((state("Ben").as_str(), state("Mia").as_str(), state("You").as_str()), ("signed", "waiting", "waiting"));
        let quote = s.execution.awaiting_signature.as_ref().unwrap();
        assert_eq!(quote.needs_signature.as_ref().unwrap().signatures_needed, 1);
        assert_eq!(Psbt::from_str(&quote.handle).unwrap().unsigned_tx.compute_txid(), unsigned.unsigned_tx.compute_txid());

        // Mia declines, then signs after all: her signature completes it.
        msgs.push(msg(2, B, WalletMsg::Decline(Decline { spend: "s1".into(), note: "Second quote first?".into() })));
        let v = views(&c, &msgs);
        let mia = v[0].signers.iter().find(|x| x.name == "Mia").unwrap();
        assert_eq!((mia.state.as_str(), mia.note.as_str()), ("declined", "Second quote first?"));
        assert!(!v[0].stuck, "two of three can still sign");
        // A signature for some other transaction is ignored.
        let mut other = unsigned.clone();
        other.unsigned_tx.output[0].value = Amount::from_sat(1);
        msgs.push(msg(3, B, WalletMsg::Signature(Signature { spend: "s1".into(), psbt: signed_by(&other, &keys[1]).to_string() })));
        assert_eq!(views(&c, &msgs)[0].signed, 1);
        msgs.push(msg(4, B, WalletMsg::Signature(Signature { spend: "s1".into(), psbt: signed_by(&unsigned, &keys[1]).to_string() })));
        let v = views(&c, &msgs);
        assert_eq!((v[0].signed, v[0].ready, v[0].needs_me), (2, true, false));

        // Sent: closed for everyone.
        msgs.push(msg(5, B, WalletMsg::Broadcast(Broadcast { spend: "s1".into(), txid: "t1".into() })));
        let v = views(&c, &msgs);
        assert_eq!(v[0].txid.as_deref(), Some("t1"));
        assert!(!v[0].needs_me);
    }

    #[test]
    fn another_vaults_payment_is_not_shown_and_enough_declines_make_it_stuck() {
        let (c, keys) = ctx_for(A);
        let unsigned = payment(&c);
        let p = signed_by(&unsigned, &keys[0]);
        let mut msgs = vec![
            msg(1, A, WalletMsg::Spend(Spend { id: "x".into(), vault: "someone-elses".into(), psbt: p.to_string(), note: String::new() })),
            msg(2, A, WalletMsg::Spend(Spend { id: "s1".into(), vault: c.hash.clone(), psbt: p.to_string(), note: String::new() })),
            msg(3, B, WalletMsg::Decline(Decline { spend: "s1".into(), note: String::new() })),
        ];
        let v = views(&c, &msgs);
        assert_eq!(v.len(), 1);
        assert!(v[0].mine && !v[0].needs_me && !v[0].stuck);
        msgs.push(msg(4, C, WalletMsg::Decline(Decline { spend: "s1".into(), note: String::new() })));
        assert!(views(&c, &msgs)[0].stuck);
    }

    /// An inheritance vault: Ben holds the first two keys (phone and
    /// hardware wallet), Mia, the heir, the third.
    fn inherit_ctx(me: &str) -> (Ctx, Vec<Xpriv>) {
        let (mut c, keys) = ctx_for(me);
        c.config = MultisigConfig::decaying(52_560, c.config.cosigners.clone());
        c.holders = vec![Some(A.into()), Some(A.into()), Some(B.into())];
        c.hash = sessions_group::setup::descriptor_hash(&c.config.descriptor_with_checksum().unwrap());
        // `ctx_for` sorts nothing, so the private keys are in the same order
        // as the vault's keys.
        let secp = Secp256k1::new();
        for (k, x) in keys.iter().zip(&c.config.cosigners) {
            assert_eq!(Xpub::from_priv(&secp, k).to_string(), x.xpub);
        }
        (c, keys)
    }

    /// 250,000 sats from the inheritance vault's first address, unsigned,
    /// with the key paths a wallet puts in (the heir's own branch included).
    fn inherit_payment(c: &Ctx) -> Psbt {
        let secp = Secp256k1::new();
        let witness_script = multisig::inner_script(&c.config, 0, 0).unwrap();
        let spk = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
        let first = bitcoin::Address::from_str(&c.config.first_address(Network::Bitcoin).unwrap()).unwrap().assume_checked();
        assert_eq!(first.script_pubkey(), spk);
        let to = bitcoin::Address::from_str("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4").unwrap().assume_checked();
        let tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint { txid: bitcoin::Txid::from_str(&"11".repeat(32)).unwrap(), vout: 0 },
                script_sig: ScriptBuf::new(),
                sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                witness: Witness::new(),
            }],
            output: vec![TxOut { value: Amount::from_sat(250_000), script_pubkey: to.script_pubkey() }],
        };
        let mut psbt = Psbt::from_unsigned_tx(tx).unwrap();
        psbt.inputs[0].witness_utxo = Some(TxOut { value: Amount::from_sat(250_564), script_pubkey: spk });
        psbt.inputs[0].witness_script = Some(witness_script);
        let mut add = |x: &Cosigner, branch: u32| {
            let step = [ChildNumber::from_normal_idx(branch).unwrap(), ChildNumber::from_normal_idx(0).unwrap()];
            let child = Xpub::from_str(&x.xpub).unwrap().derive_pub(&secp, &step).unwrap();
            let path = DerivationPath::from_str(&format!("m/48'/0'/0'/2'/{branch}/0")).unwrap();
            psbt.inputs[0].bip32_derivation.insert(child.public_key, (bitcoin::bip32::Fingerprint::from_str(&x.fingerprint).unwrap(), path));
        };
        for x in &c.config.cosigners {
            add(x, 0);
        }
        add(&c.config.cosigners[2], 2);
        psbt
    }

    #[test]
    fn an_inheritance_vaults_owner_signs_twice_and_the_heir_cant_block_it() {
        let (owner, keys) = inherit_ctx(A);
        let (heir, _) = inherit_ctx(B);
        let unsigned = inherit_payment(&owner);
        let spend = WalletMsg::Spend(Spend { id: "s1".into(), vault: owner.hash.clone(), psbt: signed_by(&unsigned, &keys[0]).to_string(), note: "Reset the timer".into() });
        let mut msgs = vec![msg(1, A, spend)];

        // The owner's phone has signed; their hardware wallet can still.
        let v = views(&owner, &msgs);
        assert_eq!((v[0].amount_sat, v[0].signed, v[0].needed, v[0].ready), (250_000, 1, 2, false));
        assert_eq!(v[0].signers.len(), 2, "two people, three keys");
        assert!(v[0].can_sign_more && !v[0].needs_me);
        // The heir is asked, and can't sign more than once.
        let h = views(&heir, &msgs);
        assert!(h[0].needs_me && !h[0].can_sign_more);

        // The heir says no: the owner's second key still completes it.
        msgs.push(msg(2, B, WalletMsg::Decline(Decline { spend: "s1".into(), note: String::new() })));
        let v = views(&owner, &msgs);
        assert!(!v[0].stuck && v[0].can_sign_more);
        msgs.push(msg(3, A, WalletMsg::Signature(Signature { spend: "s1".into(), psbt: signed_by(&unsigned, &keys[1]).to_string() })));
        let v = views(&owner, &msgs);
        assert_eq!((v[0].signed, v[0].ready, v[0].can_sign_more), (2, true, false));

        // Or the heir signs instead of the hardware wallet.
        let mut msgs = vec![msgs.remove(0)];
        msgs.push(msg(2, B, WalletMsg::Signature(Signature { spend: "s1".into(), psbt: signed_by(&unsigned, &keys[2]).to_string() })));
        let v = views(&owner, &msgs);
        assert_eq!((v[0].signed, v[0].ready), (2, true));
        // An ordinary vault's member never has a second key to sign with.
        let (plain, pk) = ctx_for(A);
        let p = signed_by(&payment(&plain), &pk[0]);
        let m = vec![msg(1, A, WalletMsg::Spend(Spend { id: "s".into(), vault: plain.hash.clone(), psbt: p.to_string(), note: String::new() }))];
        assert!(!views(&plain, &m)[0].can_sign_more);
    }
}
