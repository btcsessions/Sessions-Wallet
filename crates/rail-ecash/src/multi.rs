//! One ecash wallet over several mints.
//!
//! An [`EcashWallet`] is what the rest of the app sees as an ecash account:
//! one balance, one activity list. Underneath it is an ordered list of
//! [`EcashAccount`]s, one per mint. The first is the **main mint** (new sats
//! arrive there); the rest are **fallbacks**, used in order when the main
//! mint can't be reached.
//!
//! * **Receive:** the main mint makes the invoice. If it can't be reached,
//!   the next mint that can does, and the target says so (`via`).
//! * **Send:** one mint pays when one holds enough (main first). Otherwise
//!   the mints that can share a payment (NUT-15, "multinut") each pay a part
//!   of the same invoice, and Lightning settles all the parts or none.
//! * **Tokens** are one mint's: redeemed into the mint they came from, made
//!   from a mint that holds enough.
//!
//! Each mint keeps its own database, counters and websocket exactly as a
//! single-mint account does; this type only decides which mint does what.

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use sessions_core::QuotePart;

use super::*;

/// Transaction metadata key: the parts of one shared payment carry the same
/// value, so the activity list shows them as one line.
const META_SHARED: &str = "sessions_shared_payment";

/// What a quote's `handle` holds: which mint pays which quote.
#[derive(Debug, Serialize, Deserialize)]
struct Handle {
    parts: Vec<HandlePart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HandlePart {
    /// The paying mint's account id.
    mint: String,
    /// Its melt quote.
    quote: String,
    amount: Sats,
    fee: Sats,
}

/// How long a mint that didn't answer last time gets when a payment is to
/// be received, before the next mint is asked.
const RETRY_DOWN_FOR: std::time::Duration = std::time::Duration::from_secs(4);

/// How long a payment waits for the mint's final answer before it's
/// reported as pending.
#[cfg(not(test))]
const CONFIRM_FOR: std::time::Duration = std::time::Duration::from_secs(90);
#[cfg(test)]
const CONFIRM_FOR: std::time::Duration = std::time::Duration::from_secs(2);

/// A first guess at what a mint keeps back for Lightning fees, so the first
/// part asked of it fits (the mint's own figure replaces it).
fn reserve_guess(held: Sats) -> Sats {
    (held / 50).max(4)
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split('/').next().unwrap_or(rest).to_string()
}

impl EcashAccount {
    /// Does this device hold mint quote `id`? Read from the device.
    async fn knows_mint_quote(&self, id: &str) -> bool {
        matches!(self.wallet.localstore.get_mint_quote(id).await, Ok(Some(_)))
    }

    /// Can this mint pay part of an invoice alongside other mints (NUT-15)?
    /// From the mint's info, which CDK caches (a request only when it has
    /// none yet or it's stale).
    pub async fn splits_payments(&self) -> Result<bool> {
        let info = self.wallet.load_mint_info().await.map_err(rail_err)?;
        Ok(info
            .nuts
            .nut15
            .methods
            .iter()
            .any(|m| m.method == PaymentMethod::BOLT11 && m.unit == CurrencyUnit::Sat))
    }

    /// The same, from what this device already has saved about the mint:
    /// no request. `None` when it has never fetched the mint's info.
    pub async fn splits_payments_known(&self) -> Option<bool> {
        let info = self
            .wallet
            .localstore
            .get_mint(self.wallet.mint_url.clone())
            .await
            .ok()??;
        Some(
            info.nuts
                .nut15
                .methods
                .iter()
                .any(|m| m.method == PaymentMethod::BOLT11 && m.unit == CurrencyUnit::Sat),
        )
    }

    /// Price paying `part_sat` of `invoice` from this mint (NUT-15).
    async fn part_quote(&self, invoice: &str, part_sat: Sats) -> Result<HandlePart> {
        let options = MeltOptions::new_mpp(Amount::from(part_sat.saturating_mul(1000)));
        let q = self
            .wallet
            .melt_quote(PaymentMethod::BOLT11, invoice, Some(options), None)
            .await
            .map_err(rail_err);
        self.note_contact(&q);
        let q = q?;
        Ok(HandlePart {
            mint: self.id.0.clone(),
            quote: q.id,
            amount: q.amount.to_u64(),
            fee: q.fee_reserve.to_u64(),
        })
    }

    /// Pay a melt quote this account made. `(status, amount, fee paid)`.
    pub(crate) async fn pay_quote(
        &self,
        quote_id: &str,
        needed: Sats,
        metadata: HashMap<String, String>,
    ) -> Result<(PaymentStatus, Sats, Sats)> {
        let prepared = match self.wallet.prepare_melt(quote_id, metadata).await {
            Ok(p) => p,
            Err(e) => return Err(self.spend_err(e, needed).await),
        };
        // CDK waits for a final answer, asking the mint again every second
        // while it has none (a mint that dropped out mid-payment). Past this
        // long, stop asking and report it as still out: the saved operation
        // is finished or rolled back by the next syncs.
        let finalized = match tokio::time::timeout(CONFIRM_FOR, prepared.confirm()).await {
            Ok(r) => r.map_err(rail_err)?,
            Err(_) => {
                tracing::warn!(account = %self.id, quote = quote_id, "ecash: no final answer from the mint yet");
                return Ok((PaymentStatus::Pending, needed, 0));
            }
        };
        let status = match finalized.state() {
            MeltQuoteState::Paid => PaymentStatus::Complete,
            // Unknown is treated as in-flight: the funds are not known to be back.
            MeltQuoteState::Pending | MeltQuoteState::Unknown => PaymentStatus::Pending,
            s @ (MeltQuoteState::Unpaid | MeltQuoteState::Failed) => {
                return Err(Error::rail(
                    RAIL,
                    format!("Lightning payment failed (quote state {s})"),
                ));
            }
        };
        Ok((
            status,
            finalized.amount().to_u64(),
            finalized.fee_paid().to_u64(),
        ))
    }
}

/// An ecash balance held across one or more mints, shown as one account.
pub struct EcashWallet {
    id: AccountId,
    name: std::sync::RwLock<String>,
    /// The main mint first, then the fallbacks in order. Never empty.
    mints: Vec<Arc<EcashAccount>>,
}

impl std::fmt::Debug for EcashWallet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EcashWallet")
            .field("id", &self.id)
            .field("mints", &self.mints.iter().map(|m| m.mint_url()).collect::<Vec<_>>())
            .finish()
    }
}

impl EcashWallet {
    /// `mints`: the main mint first, then the fallbacks. Must not be empty.
    pub fn new(id: AccountId, name: String, mints: Vec<Arc<EcashAccount>>) -> Result<Self> {
        if mints.is_empty() {
            return Err(Error::rail(RAIL, "an ecash wallet needs at least one mint"));
        }
        Ok(Self {
            id,
            name: std::sync::RwLock::new(name),
            mints,
        })
    }

    /// The mints, main first.
    pub fn mints(&self) -> &[Arc<EcashAccount>] {
        &self.mints
    }

    fn mint(&self, id: &str) -> Result<&Arc<EcashAccount>> {
        self.mints
            .iter()
            .find(|m| m.id.0 == id)
            .ok_or_else(|| Error::rail(RAIL, "that mint is no longer part of this wallet"))
    }

    /// Positions of the mints to try, in order: the ones that answered
    /// lately first (main, then fallbacks), then the ones that didn't.
    fn reachable_first(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.mints.len()).collect();
        order.sort_by_key(|&i| (self.mints[i].mint_contact().error.is_some(), i));
        order
    }

    /// Move what mint `from` holds to mint `to` (both in this wallet), over
    /// Lightning: `to` makes an invoice, `from` pays it. The Lightning fee
    /// comes out of what's moved. Returns the sats sent.
    pub async fn move_between(&self, from: &AccountId, to: &AccountId) -> Result<Sats> {
        let from = self.mint(&from.0)?.clone();
        let to = self.mint(&to.0)?.clone();
        if from.id == to.id {
            return Ok(0);
        }
        let held = from.spendable().await?;
        let mut amount = held.saturating_sub(reserve_guess(held));
        for _ in 0..3 {
            if amount == 0 {
                return Err(Error::rail(
                    RAIL,
                    "There's too little to move: the Lightning fee would take it all",
                ));
            }
            let target = sessions_core::Rail::receive(
                to.as_ref(),
                ReceiveRequest {
                    method: Method::Bolt11,
                    amount_sat: Some(amount),
                    description: None,
                },
            )
            .await;
            to.note_contact(&target);
            let target = target?;
            let req = SendRequest {
                destination: PaymentRequest::Bolt11 {
                    invoice: target.request.clone(),
                },
                amount_sat: None,
                send_max: false,
                fee: Default::default(),
                note: None,
                style: Default::default(),
                coins: None,
            };
            match sessions_core::Rail::prepare_send(from.as_ref(), req).await {
                Ok(q) => {
                    sessions_core::Rail::send(from.as_ref(), q, None).await?;
                    // Collect it now if the mint already says it's paid; the
                    // websocket and the next sync do otherwise.
                    if let Some(w) = target.watch_id.as_deref() {
                        if let Err(e) = sessions_core::Rail::check_incoming(to.as_ref(), w).await {
                            tracing::debug!(account = %to.id, "ecash: moved sats not collected yet: {e}");
                        }
                    }
                    return Ok(amount);
                }
                // The mint wants a bigger reserve than guessed: move less.
                Err(Error::InsufficientFunds { needed, available }) => {
                    amount = amount.saturating_sub(needed.saturating_sub(available).max(1));
                }
                Err(e) => return Err(e),
            }
        }
        Err(Error::rail(
            RAIL,
            "Couldn't fit the Lightning fee. Try again in a moment",
        ))
    }

    /// Share `amount` of `invoice` between the mints that can (NUT-15).
    async fn shared_quote(
        &self,
        invoice: &str,
        amount: Sats,
        held: &[Sats],
    ) -> Result<Vec<HandlePart>> {
        // Who can take part: holds something, and its mint shares payments.
        let mut able = Vec::new();
        for i in self.reachable_first() {
            if held[i] == 0 {
                continue;
            }
            match self.mints[i].splits_payments().await {
                Ok(true) => able.push(i),
                Ok(false) => {}
                Err(e) => tracing::debug!(account = %self.mints[i].id, "ecash: mint info: {e}"),
            }
        }
        let total: Sats = held.iter().sum();
        if able.len() < 2 {
            return Err(Error::rail(
                RAIL,
                "No one mint holds enough for this, and your mints can't share a payment between them",
            ));
        }
        // The fullest mints first: fewest parts.
        able.sort_by_key(|&i| std::cmp::Reverse(held[i]));

        let mut parts: Vec<(usize, HandlePart)> = Vec::new();
        let mut remaining = amount;
        let mut last_err = None;
        for &i in &able {
            if remaining == 0 {
                break;
            }
            let cap = held[i];
            let mut want = remaining.min(cap.saturating_sub(reserve_guess(cap)));
            if want == 0 {
                continue;
            }
            let mut part = match self.mints[i].part_quote(invoice, want).await {
                Ok(p) => p,
                Err(e) => {
                    last_err = Some(e);
                    continue;
                }
            };
            // The mint keeps back more than guessed: ask for what fits.
            if part.amount + part.fee > cap {
                want = cap.saturating_sub(part.fee).min(remaining);
                if want == 0 {
                    continue;
                }
                part = match self.mints[i].part_quote(invoice, want).await {
                    Ok(p) if p.amount + p.fee <= cap => p,
                    Ok(_) => continue,
                    Err(e) => {
                        last_err = Some(e);
                        continue;
                    }
                };
            }
            remaining = remaining.saturating_sub(part.amount);
            parts.push((i, part));
        }
        // Still short: the guesses left room in some mints. Ask those for more.
        if remaining > 0 {
            for (i, part) in parts.iter_mut() {
                if remaining == 0 {
                    break;
                }
                let cap = held[*i];
                let room = cap.saturating_sub(part.amount + part.fee);
                if room == 0 {
                    continue;
                }
                let want = part.amount + room.min(remaining);
                if let Ok(bigger) = self.mints[*i].part_quote(invoice, want).await {
                    if bigger.amount + bigger.fee <= cap && bigger.amount > part.amount {
                        remaining = remaining.saturating_sub(bigger.amount - part.amount);
                        *part = bigger;
                    }
                }
            }
        }
        if remaining > 0 {
            if let Some(e) = last_err {
                return Err(e);
            }
            let fees: Sats = parts.iter().map(|(_, p)| p.fee).sum();
            return Err(Error::InsufficientFunds {
                needed: amount + fees,
                available: total,
            });
        }
        Ok(parts.into_iter().map(|(_, p)| p).collect())
    }
}

#[async_trait]
impl sessions_core::Rail for EcashWallet {
    fn id(&self) -> &AccountId {
        &self.id
    }

    fn kind(&self) -> RailKind {
        RailKind::Ecash
    }

    fn set_name(&self, name: &str) -> Result<()> {
        *self.name.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
        Ok(())
    }

    async fn info(&self) -> Result<AccountInfo> {
        let mut balance = Balance {
            confirmed: 0,
            pending_in: 0,
            pending_out: 0,
        };
        for m in &self.mints {
            let b = sessions_core::Rail::info(m.as_ref()).await?.balance;
            balance.confirmed += b.confirmed;
            balance.pending_in += b.pending_in;
            balance.pending_out += b.pending_out;
        }
        Ok(AccountInfo {
            id: self.id.clone(),
            name: self.name.read().unwrap_or_else(|e| e.into_inner()).clone(),
            rail: RailKind::Ecash,
            custody: Custody::Mint {
                url: self.mints[0].mint_url(),
            },
            balance,
            receives: vec![Method::Bolt11],
            pays: vec![Method::Bolt11],
            group: None,
            account_index: None,
            scanning: false,
            scan_error: None,
            scan_status: None,
        })
    }

    /// Every mint syncs. One that can't be reached doesn't hold the others
    /// up; it's an error only when none of them could.
    async fn sync(&self) -> Result<()> {
        let results = join_all(
            self.mints
                .iter()
                .map(|m| sessions_core::Rail::sync(m.as_ref())),
        )
        .await;
        let mut first_err = None;
        let mut any_ok = false;
        for (m, r) in self.mints.iter().zip(results) {
            match r {
                Ok(()) => any_ok = true,
                Err(e) => {
                    tracing::warn!(account = %m.id, "ecash: sync: {e}");
                    first_err.get_or_insert(e);
                }
            }
        }
        match first_err {
            Some(e) if !any_ok => Err(e),
            _ => Ok(()),
        }
    }

    async fn check_incoming(&self, watch_id: &str) -> Result<bool> {
        for m in &self.mints {
            if m.knows_mint_quote(watch_id).await {
                return sessions_core::Rail::check_incoming(m.as_ref(), watch_id).await;
            }
        }
        Ok(false)
    }

    async fn receive(&self, req: ReceiveRequest) -> Result<ReceiveTarget> {
        // The main mint first, always: that's how it's found to be back.
        // One that didn't answer last time gets a few seconds, not a full
        // connection timeout, before a fallback takes the payment.
        let mut first_err = None;
        for i in 0..self.mints.len() {
            let m = &self.mints[i];
            let attempt = sessions_core::Rail::receive(m.as_ref(), req.clone());
            let r = if m.mint_contact().error.is_some() && i + 1 < self.mints.len() {
                match tokio::time::timeout(RETRY_DOWN_FOR, attempt).await {
                    Ok(r) => r,
                    Err(_) => Err(Error::rail(RAIL, "timed out reaching the mint")),
                }
            } else {
                attempt.await
            };
            m.note_contact(&r);
            match r {
                Ok(mut target) => {
                    if i != 0 {
                        target.via = Some(host_of(&m.mint_url()));
                    }
                    return Ok(target);
                }
                // Not a mint's doing: the same for every mint.
                Err(e @ (Error::Unsupported(_) | Error::AmountRequired)) => return Err(e),
                Err(e) => {
                    tracing::warn!(account = %m.id, "ecash: receive: {e}");
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.unwrap_or_else(|| Error::rail(RAIL, "no mint to receive into")))
    }

    async fn prepare_send(&self, req: SendRequest) -> Result<SendQuote> {
        let invoice_str = bolt11_of(&req.destination)?;
        if req.send_max {
            return Err(Error::Unsupported("send max over Lightning".into()));
        }
        let invoice = Bolt11Invoice::from_str(invoice_str.trim())
            .map_err(|e| Error::rail(RAIL, format!("invalid BOLT11 invoice: {e}")))?;
        let invoice_sat = invoice.amount_milli_satoshis().map(|m| m.div_ceil(1000));
        let want = invoice_sat.or(req.amount_sat).unwrap_or(0);

        let mut held = Vec::with_capacity(self.mints.len());
        for m in &self.mints {
            held.push(m.spendable().await?);
        }
        let total: Sats = held.iter().sum();

        // One mint pays when one can: the main mint first, then the
        // fallbacks, leaving the ones that didn't answer lately for last.
        let mut first_err = None;
        // A mint that holds the amount but not its fee on top.
        let mut short = None;
        for i in self.reachable_first() {
            if held[i] < want.max(1) {
                continue;
            }
            match sessions_core::Rail::prepare_send(self.mints[i].as_ref(), req.clone()).await {
                Ok(q) => {
                    let part = HandlePart {
                        mint: self.mints[i].id.0.clone(),
                        quote: q.handle,
                        amount: q.amount_sat,
                        fee: q.fee_sat,
                    };
                    return Ok(SendQuote {
                        account: self.id.clone(),
                        method: Method::Bolt11,
                        amount_sat: part.amount,
                        fee_sat: part.fee,
                        handle: serde_json::to_string(&Handle { parts: vec![part] })
                            .map_err(rail_err)?,
                        needs_signature: None,
                        private: false,
                        payjoin: false,
                        notes: vec![],
                        parts: vec![],
                    });
                }
                // Holds the amount but not the fee on top: the next one.
                Err(e @ Error::InsufficientFunds { .. }) => {
                    short.get_or_insert(e);
                }
                Err(e @ Error::AmountRequired) => return Err(e),
                Err(e) => {
                    tracing::warn!(account = %self.mints[i].id, "ecash: quote: {e}");
                    first_err.get_or_insert(e);
                }
            }
        }

        // No one mint can. With only one mint that's the whole answer.
        if self.mints.len() == 1 || total < want {
            return Err(first_err.or(short).unwrap_or(Error::InsufficientFunds {
                needed: want,
                available: total,
            }));
        }
        let Some(amount) = invoice_sat else {
            return Err(Error::rail(
                RAIL,
                "No one mint holds enough, and an invoice without an amount can't be shared between mints. Ask for an invoice with the amount in it",
            ));
        };
        let parts = match self.shared_quote(invoice_str.trim(), amount, &held).await {
            Ok(p) => p,
            Err(e) => return Err(first_err.unwrap_or(e)),
        };
        let shown = parts
            .iter()
            .map(|p| {
                let url = self.mint(&p.mint).map(|m| m.mint_url()).unwrap_or_default();
                QuotePart {
                    source: host_of(&url),
                    amount_sat: p.amount,
                    fee_sat: p.fee,
                }
            })
            .collect();
        Ok(SendQuote {
            account: self.id.clone(),
            method: Method::Bolt11,
            amount_sat: parts.iter().map(|p| p.amount).sum(),
            fee_sat: parts.iter().map(|p| p.fee).sum(),
            handle: serde_json::to_string(&Handle { parts }).map_err(rail_err)?,
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: shown,
        })
    }

    async fn send(&self, quote: SendQuote, signed_psbt: Option<String>) -> Result<Payment> {
        if signed_psbt.is_some() {
            return Err(Error::Unsupported("use a PSBT".into()));
        }
        if quote.account != self.id {
            return Err(Error::rail(RAIL, "quote belongs to a different account"));
        }
        if quote.method != Method::Bolt11 {
            return Err(Error::Unsupported(format!("send via {:?}", quote.method)));
        }
        let handle: Handle = serde_json::from_str(&quote.handle)
            .map_err(|_| Error::rail(RAIL, "this quote is out of date. Start the payment again"))?;
        let payment = |id: String, amount_sat, fee_sat, status| Payment {
            id,
            account: self.id.clone(),
            direction: Direction::Outgoing,
            amount_sat,
            fee_sat,
            status,
            method: Method::Bolt11,
            timestamp: now(),
            description: None,
            token: None,
        };

        if let [one] = handle.parts.as_slice() {
            let (status, amount, fee) = self
                .mint(&one.mint)?
                .pay_quote(&one.quote, one.amount + one.fee, HashMap::new())
                .await?;
            return Ok(payment(one.quote.clone(), amount, fee, status));
        }
        let Some(first) = handle.parts.first() else {
            return Err(Error::rail(RAIL, "this quote is empty. Start the payment again"));
        };

        // Every mint sends its part at once. The recipient's node takes the
        // payment only when all the parts have arrived, so it's all or none.
        let shared = first.quote.clone();
        let mut jobs = Vec::new();
        for p in &handle.parts {
            let m = self.mint(&p.mint)?.clone();
            let meta = HashMap::from([(META_SHARED.to_string(), shared.clone())]);
            let p = p.clone();
            jobs.push(async move { m.pay_quote(&p.quote, p.amount + p.fee, meta).await });
        }
        let results = join_all(jobs).await;
        let (mut amount, mut fee, mut pending, mut paid) = (0, 0, false, 0);
        let mut failed = None;
        for (p, r) in handle.parts.iter().zip(results) {
            match r {
                Ok((status, a, f)) => {
                    amount += a;
                    fee += f;
                    if status == PaymentStatus::Complete {
                        paid += 1;
                    } else {
                        pending = true;
                    }
                }
                Err(e) => {
                    tracing::warn!(mint = %p.mint, "ecash: a part of a shared payment failed: {e}");
                    failed.get_or_insert(e);
                }
            }
        }
        match failed {
            // Nothing went through: the parts that were taken come back to
            // their mints' balances.
            Some(e) if paid == 0 && !pending => Err(e),
            // Some parts are out and one isn't: not settled either way yet.
            // The next syncs finish it or bring the sats back.
            Some(_) => Ok(payment(shared, quote.amount_sat, quote.fee_sat, PaymentStatus::Pending)),
            None if pending => Ok(payment(shared, amount, fee, PaymentStatus::Pending)),
            None => Ok(payment(shared, amount, fee, PaymentStatus::Complete)),
        }
    }

    async fn redeem(&self, request: PaymentRequest) -> Result<Payment> {
        let PaymentRequest::CashuToken { token: encoded } = &request else {
            return Err(Error::Unsupported(
                "redeem anything but Cashu tokens".into(),
            ));
        };
        let token = Token::from_str(encoded.trim()).map_err(|_| Error::UnrecognisedRequest)?;
        let token_mint = token
            .mint_url()
            .map_err(|_| Error::Unsupported("redeem multi-mint tokens".into()))?;
        let Some(m) = self.mints.iter().find(|m| m.wallet.mint_url == token_mint) else {
            return Err(Error::Unsupported(format!(
                "token is from another mint: {token_mint}"
            )));
        };
        let mut p = sessions_core::Rail::redeem(m.as_ref(), request).await?;
        p.account = self.id.clone();
        Ok(p)
    }

    async fn create_token(&self, amount_sat: Sats, memo: Option<String>) -> Result<Payment> {
        if amount_sat == 0 {
            return Err(Error::AmountRequired);
        }
        let mut most = 0;
        for m in &self.mints {
            let held = m.spendable().await?;
            most = most.max(held);
            if held < amount_sat {
                continue;
            }
            match sessions_core::Rail::create_token(m.as_ref(), amount_sat, memo.clone()).await {
                Ok(mut p) => {
                    p.account = self.id.clone();
                    return Ok(p);
                }
                // The fee on top doesn't fit here: the next mint.
                Err(Error::InsufficientFunds { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        if self.mints.len() > 1 && most > 0 {
            return Err(Error::rail(
                RAIL,
                format!("A token comes from one mint, and the most one of yours holds is {most} sats"),
            ));
        }
        Err(Error::InsufficientFunds {
            needed: amount_sat,
            available: most,
        })
    }

    async fn payments(&self, limit: usize) -> Result<Vec<Payment>> {
        let mut out: Vec<Payment> = Vec::new();
        let mut shared: HashMap<String, usize> = HashMap::new();
        for m in &self.mints {
            let txs = m.wallet.list_transactions(None).await.map_err(rail_err)?;
            for tx in &txs {
                let mut p = payment_from_tx(&self.id, tx);
                let Some(group) = tx.metadata.get(META_SHARED) else {
                    out.push(p);
                    continue;
                };
                // A part of a shared payment: one line for all the parts.
                match shared.get(group) {
                    Some(&at) => {
                        let whole = &mut out[at];
                        whole.amount_sat += p.amount_sat;
                        whole.fee_sat += p.fee_sat;
                        whole.timestamp = whole.timestamp.min(p.timestamp);
                        whole.status = match (whole.status, p.status) {
                            (PaymentStatus::Pending, _) | (_, PaymentStatus::Pending) => {
                                PaymentStatus::Pending
                            }
                            (PaymentStatus::Complete, PaymentStatus::Complete) => {
                                PaymentStatus::Complete
                            }
                            _ => PaymentStatus::Failed,
                        };
                    }
                    None => {
                        p.id = group.clone();
                        shared.insert(group.clone(), out.len());
                        out.push(p);
                    }
                }
            }
        }
        out.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        out.truncate(limit);
        Ok(out)
    }
}
