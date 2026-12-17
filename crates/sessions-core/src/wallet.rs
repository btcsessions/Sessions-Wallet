//! The one object the app talks to.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::planner::{self, Bridges, Leg, Plan};
use crate::rail::{Rail, SwapEstimate, SwapProvider, SwapStatus};
use crate::types::*;
use crate::{parse, Error, Result};

/// Per-account limit for one sync round.
pub const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Default)]
pub struct Wallet {
    accounts: RwLock<BTreeMap<AccountId, Arc<dyn Rail>>>,
    swaps: RwLock<Vec<Arc<dyn SwapProvider>>>,
    /// Accounts with "Liquid swaps" on (see [`Wallet::set_liquid_swaps`]).
    liquid_for: RwLock<Vec<AccountId>>,
}

/// The first leg of a plan, priced and ready to confirm.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub quote: SendQuote,
    pub leg: Leg,
    pub remaining: Vec<Leg>,
    /// Extra hops after this one (each may add a small fee).
    pub hops_after: usize,
    pub amount_sat: Sats,
    /// Swap service fee already included in `quote.amount_sat`.
    pub swap_fee_sat: Sats,
    /// Label / note carried to the later legs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Result of running a plan. Hardware and multisig accounts pause the plan
/// until the user signs on their device.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    pub payments: Vec<Payment>,
    /// Set when the next leg needs an external signature.
    pub awaiting_signature: Option<SendQuote>,
    /// Legs still to run after the signature is provided.
    pub remaining: Vec<Leg>,
    pub amount_sat: Sats,
    /// Label / note carried to the remaining legs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Wallet {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn add_account(&self, rail: Arc<dyn Rail>) {
        self.accounts.write().await.insert(rail.id().clone(), rail);
    }

    pub async fn remove_account(&self, id: &AccountId) -> Option<Arc<dyn Rail>> {
        self.accounts.write().await.remove(id)
    }

    pub async fn add_swap_provider(&self, p: Arc<dyn SwapProvider>) {
        self.swaps.write().await.push(p);
    }

    /// Which accounts have their "Liquid swaps" switch on: they may pay
    /// Liquid addresses, and be paid at one, through a swap. A Liquid
    /// account needs no switch.
    pub async fn set_liquid_swaps(&self, accounts: Vec<AccountId>) {
        *self.liquid_for.write().await = accounts;
    }

    /// The accounts with "Liquid swaps" on.
    pub async fn liquid_swaps(&self) -> Vec<AccountId> {
        self.liquid_for.read().await.clone()
    }

    /// What swapping `budget_sat` out of `from` into `to` costs and
    /// delivers, when the two are joined by a swap. `None`: they aren't.
    pub async fn swap_estimate(
        &self,
        from: &AccountId,
        to: &AccountId,
        budget_sat: Option<Sats>,
    ) -> Result<Option<SwapEstimate>> {
        let plan = match self.plan_move(from, to, budget_sat.unwrap_or(1)).await {
            Ok(p) => p,
            Err(Error::NoRoute) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(Leg::SwapToAccount { provider, pay_method, method, .. }) = plan.legs.first() else {
            return Ok(None);
        };
        self.swap(provider)
            .await?
            .pay_estimate(*method, *pay_method, budget_sat)
            .await
    }

    /// Quick check for a payment to a receive target on screen. See
    /// [`Rail::check_incoming`].
    pub async fn check_incoming(&self, id: &AccountId, watch_id: &str) -> Result<bool> {
        self.account(id).await?.check_incoming(watch_id).await
    }

    pub async fn account(&self, id: &AccountId) -> Result<Arc<dyn Rail>> {
        self.accounts
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| Error::AccountNotFound(id.0.clone()))
    }

    pub async fn accounts(&self) -> Result<Vec<AccountInfo>> {
        let rails: Vec<_> = self.accounts.read().await.values().cloned().collect();
        let mut out = Vec::with_capacity(rails.len());
        for r in rails {
            out.push(r.info().await?);
        }
        Ok(out)
    }

    /// Sync every account at once, each with its own time limit, so one
    /// slow server can't hold up the rest; one failing account doesn't stop
    /// the others. Rails keep long work (an on-chain account's first scan)
    /// in the background, so hitting the limit loses nothing. Swaps are
    /// driven separately by [`Wallet::tick_swaps`].
    pub async fn sync_all(&self) -> Vec<(AccountId, Result<()>)> {
        self.sync_all_within(SYNC_TIMEOUT).await
    }

    pub async fn sync_all_within(
        &self,
        limit: std::time::Duration,
    ) -> Vec<(AccountId, Result<()>)> {
        let rails: Vec<_> = self.accounts.read().await.values().cloned().collect();
        let mut set = tokio::task::JoinSet::new();
        for r in rails {
            set.spawn(async move {
                let id = r.id().clone();
                let res = match tokio::time::timeout(limit, r.sync()).await {
                    Ok(res) => res,
                    Err(_) => Err(Error::Rail {
                        rail: id.0.clone(),
                        message: format!("sync took longer than {} s", limit.as_secs()),
                    }),
                };
                (id, res)
            });
        }
        let mut out = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok(pair) = joined {
                out.push(pair);
            }
        }
        out
    }

    /// Drive pending swaps (claims, refunds). Cheap; run every few seconds
    /// while unlocked so hold invoices settle promptly.
    pub async fn tick_swaps(&self) -> Vec<SwapStatus> {
        let mut out = Vec::new();
        for s in self.swaps.read().await.iter() {
            match s.tick().await {
                Ok(v) => out.extend(v),
                Err(e) => tracing::warn!(provider = s.name(), "swap tick failed: {e}"),
            }
        }
        // What the swaps just sent on Liquid (a claim, a refund) goes
        // straight to the Liquid accounts: it shows as incoming at once,
        // not when a server gets round to listing it.
        let mut sent = Vec::new();
        for s in self.swaps.read().await.iter() {
            sent.extend(s.drain_sent().await);
        }
        if !sent.is_empty() {
            let rails: Vec<_> = self.accounts.read().await.values().cloned().collect();
            for rail in rails.iter().filter(|r| r.kind() == RailKind::Liquid) {
                for hex in &sent {
                    if let Err(e) = rail.take_transaction(hex).await {
                        tracing::warn!(account = %rail.id(), "couldn't take in a swap's transaction: {e}");
                    }
                }
            }
        }
        out
    }

    /// A swap is in flight: tick again in a few seconds.
    pub async fn swaps_busy(&self) -> bool {
        for s in self.swaps.read().await.iter() {
            if s.busy().await {
                return true;
            }
        }
        false
    }

    pub async fn total_balance(&self) -> Result<Balance> {
        let mut total = Balance::default();
        for a in self.accounts().await? {
            total.confirmed += a.balance.confirmed;
            total.pending_in += a.balance.pending_in;
            total.pending_out += a.balance.pending_out;
        }
        Ok(total)
    }

    pub async fn activity(&self, limit: usize) -> Result<Vec<Payment>> {
        let rails: Vec<_> = self.accounts.read().await.values().cloned().collect();
        let mut all = Vec::new();
        for r in rails {
            all.extend(r.payments(limit).await?);
        }
        all.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        all.truncate(limit);
        Ok(all)
    }

    async fn bridges(&self) -> Vec<Bridges> {
        let liquid_for = self.liquid_for.read().await.clone();
        self.swaps
            .read()
            .await
            .iter()
            .map(|s| Bridges {
                provider: s.name().to_string(),
                pay: s.pay_bridges(),
                liquid_for: liquid_for.clone(),
            })
            .collect()
    }

    async fn swap(&self, name: &str) -> Result<Arc<dyn SwapProvider>> {
        self.swaps
            .read()
            .await
            .iter()
            .find(|s| s.name() == name)
            .cloned()
            .ok_or_else(|| Error::Unsupported(format!("use swap provider {name}")))
    }

    /// Plan an outside payment. `from = None` lets the wallet choose the account.
    pub async fn plan_payment(
        &self,
        input: &str,
        amount_sat: Option<Sats>,
        from: Option<AccountId>,
    ) -> Result<Plan> {
        let request = parse::parse(input)?;
        let amount = amount_sat
            .or(request.amount_sat())
            .ok_or(Error::AmountRequired)?;
        let accounts = self.accounts().await?;
        let bridges = self.bridges().await;
        match from {
            Some(id) => planner::plan_payment(&accounts, &bridges, &id, &request, amount),
            None => planner::choose_payer(&accounts, &bridges, &request, amount),
        }
    }

    pub async fn plan_move(
        &self,
        from: &AccountId,
        to: &AccountId,
        amount_sat: Sats,
    ) -> Result<Plan> {
        planner::plan_move(
            &self.accounts().await?,
            &self.bridges().await,
            from,
            to,
            amount_sat,
        )
    }

    /// Price the first leg of a plan so the user sees the real fee before
    /// confirming. Nothing moves until [`Wallet::confirm`].
    pub async fn prepare(&self, plan: Plan, fee: FeePriority) -> Result<Prepared> {
        self.prepare_styled(plan, fee, SpendStyle::Efficient, None)
            .await
    }

    /// Like [`Wallet::prepare`], choosing how an on-chain first leg is built.
    /// `spend` adds a label (every leg) and coin control (first leg only).
    pub async fn prepare_styled(
        &self,
        plan: Plan,
        fee: FeePriority,
        style: SpendStyle,
        spend: Option<SpendOptions>,
    ) -> Result<Prepared> {
        let SpendOptions {
            label,
            coins,
            send_max,
        } = spend.unwrap_or_default();
        let label = label
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty());
        let mut legs = plan.legs.into_iter();
        let leg = legs.next().ok_or(Error::NoRoute)?;
        let remaining: Vec<Leg> = legs.collect();
        // Draining works when this leg pays straight to an address (not
        // through a swap). With legs after it (an on-chain account paying
        // something only Spending can pay), the first leg still empties the
        // account, and the later legs pay on what it sent after its fee
        // (`amount_sat` below). Until 0.1.93 a second leg switched this off,
        // and the account was asked for its whole balance plus the fee.
        let send_max =
            send_max && !matches!(leg, Leg::ViaSwap { .. } | Leg::SwapToAccount { .. });
        let (quote, swap_fee_sat) = self
            .prepare_leg(
                &leg,
                plan.amount_sat,
                fee,
                style,
                label.clone(),
                coins,
                send_max,
            )
            .await?;
        // Sending everything: the amount is whatever is left after the fee.
        let amount_sat = if send_max {
            quote.amount_sat
        } else {
            plan.amount_sat
        };
        Ok(Prepared {
            quote,
            leg,
            hops_after: remaining.len(),
            remaining,
            amount_sat,
            swap_fee_sat,
            label,
        })
    }

    /// Send a prepared plan. Pauses (returns `awaiting_signature`) when a
    /// hardware wallet or cosigner has to sign.
    pub async fn confirm(&self, prepared: Prepared, fee: FeePriority) -> Result<Execution> {
        if prepared.quote.needs_signature.is_some() {
            // The paused leg is resumed from its quote; only later legs remain.
            return Ok(Execution {
                payments: vec![],
                awaiting_signature: Some(prepared.quote),
                remaining: prepared.remaining,
                amount_sat: prepared.amount_sat,
                label: prepared.label,
            });
        }
        let from = self.account(prepared.leg.from()).await?;
        let mut p = from.send(prepared.quote, None).await?;
        if matches!(prepared.leg, Leg::ToAccount { .. } | Leg::SwapToAccount { .. }) {
            p.direction = Direction::Internal;
        }
        self.run_legs(
            prepared.remaining,
            prepared.amount_sat,
            fee,
            prepared.label,
            vec![p],
        )
        .await
    }

    /// Prepare and confirm in one go (no fee preview). Used by automations.
    pub async fn execute(&self, plan: Plan, fee: FeePriority) -> Result<Execution> {
        let prepared = self.prepare(plan, fee).await?;
        self.confirm(prepared, fee).await
    }

    /// Continue a paused plan with a PSBT signed on a hardware wallet / co-signers.
    pub async fn resume(
        &self,
        paused: Execution,
        signed_psbt: String,
        fee: FeePriority,
    ) -> Result<Execution> {
        let quote = paused
            .awaiting_signature
            .ok_or(Error::Unsupported("resume a plan that isn't paused".into()))?;
        let rail = self.account(&quote.account).await?;
        let mut payments = paused.payments;
        payments.push(rail.send(quote, Some(signed_psbt)).await?);
        self.run_legs(
            paused.remaining,
            paused.amount_sat,
            fee,
            paused.label,
            payments,
        )
        .await
    }

    /// The on-chain transaction behind a payment of an account that isn't
    /// on-chain (see [`Rail::chain_txid`]).
    pub async fn chain_txid(&self, account: &AccountId, payment: &str) -> Result<Option<String>> {
        self.account(account).await?.chain_txid(payment).await
    }

    /// Chain details for an on-chain transaction. `None` when the account
    /// isn't on-chain.
    pub async fn tx_details(&self, account: &AccountId, txid: &str) -> Result<Option<TxDetails>> {
        let rail = self.account(account).await?;
        if rail.kind() != RailKind::Onchain {
            return Ok(None);
        }
        rail.tx_details(txid).await.map(Some)
    }

    /// Price speeding up or cancelling an unconfirmed on-chain transaction.
    /// Send the quote with [`Wallet::confirm_quote`], or, when it
    /// `needs_signature`, with [`Wallet::resume`] on an [`Execution`] whose
    /// `awaiting_signature` is the quote.
    pub async fn prepare_bump(
        &self,
        account: &AccountId,
        txid: &str,
        action: BumpAction,
        fee: FeePriority,
    ) -> Result<SendQuote> {
        self.account(account)
            .await?
            .prepare_bump(txid, action, fee)
            .await
    }

    /// Unspent coins of an on-chain account, newest first.
    pub async fn list_utxos(&self, account: &AccountId) -> Result<Vec<Utxo>> {
        self.account(account).await?.list_utxos().await
    }

    /// Label an address, transaction or coin of an on-chain account.
    /// `None` or an empty label removes it.
    pub async fn set_label(
        &self,
        account: &AccountId,
        kind: LabelKind,
        reference: &str,
        label: Option<String>,
    ) -> Result<()> {
        self.account(account)
            .await?
            .set_label(kind, reference, label)
            .await
    }

    /// Freeze (never pick automatically) or unfreeze a coin.
    pub async fn set_frozen(
        &self,
        account: &AccountId,
        outpoint: &str,
        frozen: bool,
    ) -> Result<()> {
        self.account(account)
            .await?
            .set_frozen(outpoint, frozen)
            .await
    }

    /// Send a standalone quote from an account that signs on this device.
    pub async fn confirm_quote(&self, quote: SendQuote) -> Result<Payment> {
        if quote.needs_signature.is_some() {
            return Err(Error::Invalid(
                "This needs a signature from your hardware wallet or cosigners first".into(),
            ));
        }
        self.account(&quote.account).await?.send(quote, None).await
    }

    /// Returns the quote for one leg plus any swap fee on top of it.
    #[allow(clippy::too_many_arguments)]
    async fn prepare_leg(
        &self,
        leg: &Leg,
        amount: Sats,
        fee: FeePriority,
        style: SpendStyle,
        note: Option<String>,
        coins: Option<Vec<String>>,
        send_max: bool,
    ) -> Result<(SendQuote, Sats)> {
        let from = self.account(leg.from()).await?;
        let (request, pay_amount, swap_fee) = match leg {
            Leg::ToExternal { request, .. } => (request.clone(), amount, 0),
            Leg::ToAccount { to, method, .. } => {
                let target = self
                    .account(to)
                    .await?
                    .receive(ReceiveRequest {
                        method: *method,
                        amount_sat: Some(amount),
                        description: Some("Sessions Wallet transfer".into()),
                    })
                    .await?;
                (parse::parse(&target.request)?, amount, 0)
            }
            Leg::ViaSwap {
                provider,
                pay_method,
                request,
                ..
            } => {
                let refund = self.refund_address(&from, *pay_method).await?;
                let bridged = self
                    .swap(provider)
                    .await?
                    .bridge_payment(request.clone(), amount, *pay_method, refund)
                    .await?;
                // The account pays the swap's amount (target + swap fees), not the target amount.
                (bridged.pay, bridged.amount_sat, bridged.swap_fee_sat)
            }
            Leg::SwapToAccount {
                to,
                provider,
                pay_method,
                method,
                ..
            } => {
                // `amount` is what arrives: the other account asks for it,
                // the provider delivers it, and this account pays the
                // provider that plus the swap's fee.
                let target = self
                    .account(to)
                    .await?
                    .receive(ReceiveRequest {
                        method: *method,
                        amount_sat: Some(amount),
                        description: Some("Sessions Wallet transfer".into()),
                    })
                    .await?;
                let refund = self.refund_address(&from, *pay_method).await?;
                let bridged = self
                    .swap(provider)
                    .await?
                    .bridge_payment(parse::parse(&target.request)?, amount, *pay_method, refund)
                    .await?;
                (bridged.pay, bridged.amount_sat, bridged.swap_fee_sat)
            }
        };
        let quote = from
            .prepare_send(SendRequest {
                destination: request,
                amount_sat: Some(pay_amount),
                send_max,
                fee,
                note,
                style,
                coins,
            })
            .await?;
        Ok((quote, swap_fee))
    }

    /// Where a swap returns `from`'s money if it fails: an address of the
    /// account itself, when it pays the swap on a chain (bitcoin or Liquid).
    /// Lightning payments simply don't complete.
    async fn refund_address(&self, from: &Arc<dyn Rail>, pay_method: Method) -> Result<Option<String>> {
        if !matches!(pay_method, Method::BitcoinAddress | Method::LiquidAddress) {
            return Ok(None);
        }
        let target = from
            .receive(ReceiveRequest {
                method: pay_method,
                amount_sat: None,
                description: None,
            })
            .await?;
        Ok(Some(target.request))
    }

    async fn run_legs(
        &self,
        legs: Vec<Leg>,
        amount: Sats,
        fee: FeePriority,
        label: Option<String>,
        mut payments: Vec<Payment>,
    ) -> Result<Execution> {
        let mut legs = legs.into_iter();
        while let Some(leg) = legs.next() {
            // Later legs leave hub accounts (e.g. Spending), so style and
            // coin control don't apply; the label does.
            let (quote, _) = self
                .prepare_leg(
                    &leg,
                    amount,
                    fee,
                    SpendStyle::Efficient,
                    label.clone(),
                    None,
                    false,
                )
                .await?;
            if quote.needs_signature.is_some() {
                return Ok(Execution {
                    payments,
                    awaiting_signature: Some(quote),
                    remaining: legs.collect(),
                    amount_sat: amount,
                    label,
                });
            }
            let mut p = self.account(leg.from()).await?.send(quote, None).await?;
            if matches!(leg, Leg::ToAccount { .. } | Leg::SwapToAccount { .. }) {
                p.direction = Direction::Internal;
            }
            payments.push(p);
        }
        Ok(Execution {
            payments,
            awaiting_signature: None,
            remaining: vec![],
            amount_sat: amount,
            label,
        })
    }

    /// Receive from outside, optionally through a swap (e.g. "give me a Liquid address").
    pub async fn receive(
        &self,
        into: &AccountId,
        method: Method,
        amount_sat: Option<Sats>,
        description: Option<String>,
    ) -> Result<ReceiveTarget> {
        let rail = self.account(into).await?;
        let info = rail.info().await?;
        if info.receives.contains(&method) {
            return rail
                .receive(ReceiveRequest {
                    method,
                    amount_sat,
                    description,
                })
                .await;
        }
        let (swap, ours) = self
            .receive_bridge(&info, method)
            .await
            .ok_or_else(|| Error::Unsupported(format!("receive via {method:?}")))?;
        let inner = if ours == Method::BitcoinAddress {
            // The swap claims to a plain address of this account. Ask for it
            // without an amount: what lands is the payer's amount minus swap
            // fees, and an amount would only start a pointless payjoin session.
            let mut t = rail
                .receive(ReceiveRequest {
                    method: ours,
                    amount_sat: None,
                    description,
                })
                .await?;
            t.amount_sat = amount_sat;
            t
        } else {
            // Liquid into an account that takes Lightning: the amount is
            // what the sender pays. The invoice is for what is left after
            // the swap's fee, when the provider can say what that is.
            let invoice_sat = match (method, ours, amount_sat) {
                (Method::LiquidAddress, Method::Bolt11, Some(pays)) => {
                    match swap.pay_estimate(ours, method, Some(pays)).await? {
                        Some(e) => Some(e.deliver_sat.ok_or_else(|| {
                            Error::Invalid(format!(
                                "That's too small to swap. Ask for at least {} sats",
                                e.min_sat
                            ))
                        })?),
                        None => amount_sat,
                    }
                }
                _ => amount_sat,
            };
            rail.receive(ReceiveRequest {
                method: ours,
                amount_sat: invoice_sat,
                description,
            })
            .await?
        };
        swap.bridge_receive(inner, method).await
    }

    /// Limits and fees for receiving `method` into `into` through a swap.
    /// `None` when the account receives `method` natively (no swap needed)
    /// or the provider can't quote it.
    pub async fn receive_quote(
        &self,
        into: &AccountId,
        method: Method,
        amount_sat: Option<Sats>,
    ) -> Result<Option<ReceiveQuote>> {
        let info = self.account(into).await?.info().await?;
        if info.receives.contains(&method) {
            return Ok(None);
        }
        let (swap, ours) = self
            .receive_bridge(&info, method)
            .await
            .ok_or_else(|| Error::Unsupported(format!("receive via {method:?}")))?;
        swap.receive_quote(method, ours, amount_sat).await
    }

    /// The swap bridge `receive` uses for `method` into this account. Prefers
    /// bridges into an instant method (e.g. Liquid → our Lightning invoice)
    /// over bridges into an on-chain address, then provider order.
    async fn receive_bridge(
        &self,
        info: &AccountInfo,
        method: Method,
    ) -> Option<(Arc<dyn SwapProvider>, Method)> {
        // Being paid at a Liquid address through a swap is the account's
        // "Liquid swaps" switch.
        if method == Method::LiquidAddress
            && info.rail != RailKind::Liquid
            && !self.liquid_for.read().await.contains(&info.id)
        {
            return None;
        }
        let swaps = self.swaps.read().await;
        let candidates = swaps.iter().flat_map(|s| {
            s.receive_bridges()
                .into_iter()
                .filter(|(outside, ours)| *outside == method && info.receives.contains(ours))
                .map(move |(_, ours)| (s.clone(), ours))
        });
        // `min_by_key` keeps the first of equal keys, so provider order breaks ties.
        candidates.min_by_key(|(_, ours)| *ours == Method::BitcoinAddress)
    }

    /// Redeem a bearer token (Cashu). Tries the chosen account, or every ecash
    /// account until one accepts it (each account only accepts its own mint).
    pub async fn redeem(&self, input: &str, into: Option<AccountId>) -> Result<Payment> {
        let request = parse::parse(input)?;
        if let Some(id) = into {
            return self.account(&id).await?.redeem(request).await;
        }
        let rails: Vec<_> = self.accounts.read().await.values().cloned().collect();
        let mut last = Error::NoRoute;
        for r in rails.into_iter().filter(|r| r.kind() == RailKind::Ecash) {
            match r.redeem(request.clone()).await {
                Ok(p) => return Ok(p),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Create a bearer token from an ecash account.
    pub async fn create_token(
        &self,
        from: &AccountId,
        amount_sat: Sats,
        memo: Option<String>,
    ) -> Result<Payment> {
        self.account(from)
            .await?
            .create_token(amount_sat, memo)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::BridgedPayment;
    use async_trait::async_trait;
    use std::sync::Mutex;

    /// In-memory account that "pays" by moving numbers between mocks.
    struct MockRail {
        id: AccountId,
        kind: RailKind,
        custody: Custody,
        balance: Mutex<Sats>,
        receives: Vec<Method>,
        pays: Vec<Method>,
        fee: Sats,
        /// request string -> receiving account balance cell
        sent: Mutex<Vec<(String, Sats)>>,
    }

    impl MockRail {
        fn new(
            id: &str,
            kind: RailKind,
            bal: Sats,
            receives: &[Method],
            pays: &[Method],
            fee: Sats,
        ) -> Arc<Self> {
            Arc::new(Self {
                id: id.into(),
                kind,
                custody: Custody::Hot,
                balance: Mutex::new(bal),
                receives: receives.to_vec(),
                pays: pays.to_vec(),
                fee,
                sent: Mutex::new(vec![]),
            })
        }
    }

    #[async_trait]
    impl Rail for MockRail {
        fn id(&self) -> &AccountId {
            &self.id
        }
        fn kind(&self) -> RailKind {
            self.kind
        }
        async fn info(&self) -> Result<AccountInfo> {
            Ok(AccountInfo {
                id: self.id.clone(),
                name: self.id.0.clone(),
                rail: self.kind,
                custody: self.custody.clone(),
                balance: Balance {
                    confirmed: *self.balance.lock().unwrap(),
                    ..Default::default()
                },
                receives: self.receives.clone(),
                pays: self.pays.clone(),
                group: None,
                account_index: None,
                scanning: false,
                scan_error: None,
                scan_status: None,
            })
        }
        async fn sync(&self) -> Result<()> {
            Ok(())
        }
        async fn receive(&self, req: ReceiveRequest) -> Result<ReceiveTarget> {
            let request = match req.method {
                Method::BitcoinAddress => "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".to_string(),
                Method::Bolt11 => format!("lnbc1{}xxxxxxxxxxxxxxxxxxxxxxxx", self.id),
                Method::SparkAddress => {
                    format!("sp1{}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", self.id)
                }
                Method::LiquidAddress => "lq1qqexampleliquidaddress".to_string(),
                m => return Err(Error::Unsupported(format!("{m:?}"))),
            };
            Ok(ReceiveTarget {
                method: req.method,
                request,
                amount_sat: req.amount_sat,
                fee_sat: None,
                expires_at: None,
                watch_id: None,
                via: None,
            })
        }
        async fn prepare_send(&self, req: SendRequest) -> Result<SendQuote> {
            let have = *self.balance.lock().unwrap();
            let amount = if req.send_max {
                have.saturating_sub(self.fee)
            } else {
                req.amount_sat.ok_or(Error::AmountRequired)?
            };
            if have < amount + self.fee {
                return Err(Error::InsufficientFunds {
                    needed: amount + self.fee,
                    available: have,
                });
            }
            let method = req.destination.method().unwrap();
            if !self.pays.contains(&method) {
                return Err(Error::Unsupported(format!("pay {method:?}")));
            }
            Ok(SendQuote {
                account: self.id.clone(),
                method,
                amount_sat: amount,
                fee_sat: self.fee,
                handle: serde_json::to_string(&req.destination).unwrap(),
                needs_signature: None,
                private: false,
                payjoin: false,
                notes: vec![],
                parts: vec![],
            })
        }
        async fn send(&self, q: SendQuote, _signed: Option<String>) -> Result<Payment> {
            *self.balance.lock().unwrap() -= q.amount_sat + q.fee_sat;
            self.sent
                .lock()
                .unwrap()
                .push((q.handle.clone(), q.amount_sat));
            Ok(Payment {
                id: format!("p{}", q.amount_sat),
                account: self.id.clone(),
                direction: Direction::Outgoing,
                amount_sat: q.amount_sat,
                fee_sat: q.fee_sat,
                status: PaymentStatus::Complete,
                method: q.method,
                timestamp: 0,
                description: None,
                token: None,
            })
        }
        async fn payments(&self, _limit: usize) -> Result<Vec<Payment>> {
            Ok(vec![])
        }
    }

    struct MockBoltz;

    #[async_trait]
    impl SwapProvider for MockBoltz {
        fn name(&self) -> &str {
            "boltz"
        }
        fn pay_bridges(&self) -> Vec<(Method, Method)> {
            vec![(Method::LiquidAddress, Method::Bolt11)]
        }
        fn receive_bridges(&self) -> Vec<(Method, Method)> {
            // On-chain bridges listed first on purpose: selection must not
            // depend on this order.
            vec![
                (Method::Bolt11, Method::BitcoinAddress),
                (Method::LiquidAddress, Method::BitcoinAddress),
                (Method::LiquidAddress, Method::Bolt11),
            ]
        }
        async fn bridge_payment(
            &self,
            _t: PaymentRequest,
            amount: Sats,
            _m: Method,
            _r: Option<String>,
        ) -> Result<BridgedPayment> {
            Ok(BridgedPayment {
                swap_id: "s1".into(),
                pay: PaymentRequest::Bolt11 {
                    invoice: "lnbc1boltzxxxxxxxxxxxxxxxxxxxx".into(),
                },
                amount_sat: amount + 150,
                swap_fee_sat: 150,
            })
        }
        async fn bridge_receive(
            &self,
            ours: ReceiveTarget,
            outside: Method,
        ) -> Result<ReceiveTarget> {
            let prefix = match outside {
                Method::LiquidAddress => "lq1lockup",
                Method::Bolt11 => "lnbc1hold",
                m => return Err(Error::Unsupported(format!("{m:?}"))),
            };
            Ok(ReceiveTarget {
                method: outside,
                request: format!("{prefix}-for-{:?}-{}", ours.method, ours.request),
                ..ours
            })
        }
        async fn receive_quote(
            &self,
            outside: Method,
            ours: Method,
            amount_sat: Option<Sats>,
        ) -> Result<Option<ReceiveQuote>> {
            Ok(Some(ReceiveQuote {
                provider: format!("{outside:?}->{ours:?}"),
                min_sat: 25_000,
                max_sat: 25_000_000,
                fee_percent: 0.5,
                network_fee_sat: 500,
                total_fee_sat: amount_sat.map(|a| a / 200 + 500),
                receive_sat: amount_sat.map(|a| a - a / 200 - 500),
            }))
        }
        async fn tick(&self) -> Result<Vec<SwapStatus>> {
            Ok(vec![])
        }
    }

    async fn wallet() -> (Wallet, Arc<MockRail>, Arc<MockRail>) {
        use Method::*;
        let w = Wallet::new();
        let savings = MockRail::new(
            "savings",
            RailKind::Onchain,
            1_000_000,
            &[BitcoinAddress],
            &[BitcoinAddress],
            300,
        );
        let spending = MockRail::new(
            "spending",
            RailKind::Spark,
            50_000,
            &[SparkAddress, Bolt11, BitcoinAddress],
            &[SparkAddress, Bolt11, BitcoinAddress],
            2,
        );
        w.add_account(savings.clone()).await;
        w.add_account(spending.clone()).await;
        w.add_swap_provider(Arc::new(MockBoltz)).await;
        // "Liquid swaps" on for both, as these tests were written before
        // the switch existed.
        w.set_liquid_swaps(vec!["savings".into(), "spending".into()]).await;
        (w, savings, spending)
    }

    #[tokio::test]
    async fn prepare_shows_fee_without_moving_funds() {
        let (w, savings, spending) = wallet().await;
        let plan = w
            .plan_move(&"savings".into(), &"spending".into(), 100_000)
            .await
            .unwrap();
        let prepared = w.prepare(plan, FeePriority::Normal).await.unwrap();
        assert_eq!(prepared.quote.fee_sat, 300);
        assert_eq!(*savings.balance.lock().unwrap(), 1_000_000);

        let ex = w.confirm(prepared, FeePriority::Normal).await.unwrap();
        assert_eq!(ex.payments[0].direction, Direction::Internal);
        assert_eq!(*savings.balance.lock().unwrap(), 1_000_000 - 100_300);
        assert!(spending.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn send_all_takes_fee_from_amount() {
        let (w, savings, _) = wallet().await;
        let plan = w
            .plan_payment(
                "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
                Some(1_000_000),
                Some("savings".into()),
            )
            .await
            .unwrap();
        let spend = SpendOptions {
            send_max: true,
            ..Default::default()
        };
        let prepared = w
            .prepare_styled(
                plan,
                FeePriority::Normal,
                SpendStyle::Efficient,
                Some(spend),
            )
            .await
            .unwrap();
        assert_eq!(prepared.amount_sat, 1_000_000 - 300);
        assert_eq!(
            prepared.quote.amount_sat + prepared.quote.fee_sat,
            1_000_000
        );
        w.confirm(prepared, FeePriority::Normal).await.unwrap();
        assert_eq!(*savings.balance.lock().unwrap(), 0);
    }

    /// An on-chain account paying something only Spending can pay.
    async fn two_leg_wallet() -> (Wallet, Arc<MockRail>, Arc<MockRail>) {
        use Method::*;
        let w = Wallet::new();
        let savings = MockRail::new("savings", RailKind::Onchain, 44_037, &[BitcoinAddress], &[BitcoinAddress], 300);
        let spending = MockRail::new("spending", RailKind::Spark, 50_000, &[SparkAddress, Bolt11, BitcoinAddress], &[SparkAddress, Bolt11, BitcoinAddress, SilentPayment], 2);
        w.add_account(savings.clone()).await;
        w.add_account(spending.clone()).await;
        (w, savings, spending)
    }
    const SP: &str = "sp1qqgste7k9hx0qftg6qmwlkqtwuy6cycyavzmzj85c6qdfhjdpdjtdgqjuexzk6murw56suy3e0rd2cgqvycxttddwsvgxe2usfpxumr70xc9pkqwv";

    #[tokio::test]
    async fn send_all_through_another_account_empties_the_first() {
        let (w, savings, spending) = two_leg_wallet().await;
        let plan = w.plan_payment(SP, Some(44_037), Some("savings".into())).await.unwrap();
        assert_eq!(plan.legs.len(), 2);
        let spend = SpendOptions { send_max: true, ..Default::default() };
        let prepared = w
            .prepare_styled(plan, FeePriority::Normal, SpendStyle::Efficient, Some(spend))
            .await
            .unwrap();
        assert_eq!((prepared.amount_sat, prepared.quote.fee_sat, prepared.hops_after), (44_037 - 300, 300, 1));
        let ex = w.confirm(prepared, FeePriority::Normal).await.unwrap();
        assert_eq!(*savings.balance.lock().unwrap(), 0);
        // The recipient is paid what the first leg sent after its fee.
        assert_eq!(ex.payments.len(), 2);
        assert_eq!(spending.sent.lock().unwrap().last().unwrap().1, 44_037 - 300);
    }

    #[tokio::test]
    async fn a_two_leg_payment_of_the_whole_balance_is_still_short_without_send_all() {
        let (w, savings, _) = two_leg_wallet().await;
        let plan = w.plan_payment(SP, Some(44_037), Some("savings".into())).await.unwrap();
        let e = w.prepare(plan, FeePriority::Normal).await.unwrap_err();
        assert!(matches!(e, Error::InsufficientFunds { .. }), "{e:?}");
        assert_eq!(*savings.balance.lock().unwrap(), 44_037);
    }

    #[tokio::test]
    async fn liquid_through_a_swap_needs_the_accounts_switch() {
        let (w, _, _) = wallet().await;
        w.set_liquid_swaps(vec![]).await;
        // Off: Spending neither pays a Liquid address nor offers one.
        let e = w
            .plan_payment("lq1qqexampleliquidaddress", Some(20_000), Some("spending".into()))
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NoRoute), "{e:?}");
        assert!(w.receive(&"spending".into(), Method::LiquidAddress, Some(30_000), None).await.is_err());
        // Everything else is untouched.
        assert!(w.receive(&"spending".into(), Method::Bolt11, Some(30_000), None).await.is_ok());
        // On for Spending only.
        w.set_liquid_swaps(vec!["spending".into()]).await;
        assert!(w.plan_payment("lq1qqexampleliquidaddress", Some(20_000), Some("spending".into())).await.is_ok());
        assert!(w.receive(&"spending".into(), Method::LiquidAddress, Some(30_000), None).await.is_ok());
        assert!(w.receive(&"savings".into(), Method::LiquidAddress, Some(30_000), None).await.is_err());
    }

    /// A Liquid account and Spending, joined by a provider that swaps both
    /// ways for 0.25% + 21.
    async fn liquid_wallet() -> (Wallet, Arc<MockRail>, Arc<MockRail>) {
        use Method::*;
        struct Indra;
        #[async_trait]
        impl SwapProvider for Indra {
            fn name(&self) -> &str {
                "Indra"
            }
            fn pay_bridges(&self) -> Vec<(Method, Method)> {
                vec![(LiquidAddress, Bolt11), (Bolt11, LiquidAddress)]
            }
            fn receive_bridges(&self) -> Vec<(Method, Method)> {
                vec![(LiquidAddress, Bolt11)]
            }
            async fn bridge_payment(
                &self,
                target: PaymentRequest,
                amount: Sats,
                payer: Method,
                _r: Option<String>,
            ) -> Result<BridgedPayment> {
                let fee = amount / 400 + 21;
                let pay = match (target.method(), payer) {
                    (Some(Bolt11), LiquidAddress) => PaymentRequest::LiquidAddress {
                        address: "lq1qqlockup".into(),
                        amount_sat: Some(amount + fee),
                    },
                    (Some(LiquidAddress), Bolt11) => PaymentRequest::Bolt11 { invoice: "lnbc1hold".into() },
                    other => return Err(Error::Unsupported(format!("{other:?}"))),
                };
                Ok(BridgedPayment { swap_id: "s".into(), pay, amount_sat: amount + fee, swap_fee_sat: fee })
            }
            async fn bridge_receive(&self, ours: ReceiveTarget, _o: Method) -> Result<ReceiveTarget> {
                Ok(ours)
            }
            async fn pay_estimate(&self, _t: Method, _p: Method, budget: Option<Sats>) -> Result<Option<SwapEstimate>> {
                Ok(Some(SwapEstimate {
                    provider: "Indra".into(),
                    min_sat: 1_000,
                    max_sat: 1_000_000,
                    fee_percent: 0.25,
                    fee_sat: budget.map(|b| b / 400 + 21),
                    deliver_sat: budget.map(|b| b - b / 400 - 21),
                }))
            }
            async fn tick(&self) -> Result<Vec<SwapStatus>> {
                Ok(vec![])
            }
        }
        let w = Wallet::new();
        let liquid = MockRail::new("liquid", RailKind::Liquid, 400_000, &[LiquidAddress], &[LiquidAddress], 26);
        let spending = MockRail::new("spending", RailKind::Spark, 50_000, &[SparkAddress, Bolt11, BitcoinAddress], &[SparkAddress, Bolt11, BitcoinAddress], 2);
        let savings = MockRail::new("savings", RailKind::Onchain, 0, &[BitcoinAddress], &[BitcoinAddress], 300);
        w.add_account(liquid.clone()).await;
        w.add_account(spending.clone()).await;
        w.add_account(savings).await;
        w.add_swap_provider(Arc::new(Indra)).await;
        (w, liquid, spending)
    }

    #[tokio::test]
    async fn a_liquid_account_swaps_to_spending_and_back() {
        let (w, liquid, spending) = liquid_wallet().await;
        // No switch anywhere: the Liquid account swaps by itself.
        let plan = w.plan_move(&"liquid".into(), &"spending".into(), 100_000).await.unwrap();
        let p = w.prepare(plan, FeePriority::Normal).await.unwrap();
        // 100,000 arrives; the account pays that plus the swap's fee, plus
        // its own network fee.
        assert_eq!((p.amount_sat, p.swap_fee_sat, p.quote.amount_sat, p.quote.fee_sat), (100_000, 271, 100_271, 26));
        assert_eq!(p.quote.method, Method::LiquidAddress);
        let done = w.confirm(p, FeePriority::Normal).await.unwrap();
        assert_eq!(done.payments[0].direction, Direction::Internal);
        assert_eq!(*liquid.balance.lock().unwrap(), 400_000 - 100_271 - 26);

        let plan = w.plan_move(&"spending".into(), &"liquid".into(), 20_000).await.unwrap();
        let p = w.prepare(plan, FeePriority::Normal).await.unwrap();
        assert_eq!((p.swap_fee_sat, p.quote.amount_sat, p.quote.method), (71, 20_071, Method::Bolt11));
        w.confirm(p, FeePriority::Normal).await.unwrap();
        assert_eq!(*spending.balance.lock().unwrap(), 50_000 - 20_071 - 2);

        // "Send everything" isn't passed into a swap (its amount is fixed).
        let plan = w.plan_move(&"liquid".into(), &"spending".into(), 100_000).await.unwrap();
        let spend = SpendOptions { send_max: true, ..Default::default() };
        let p = w.prepare_styled(plan, FeePriority::Normal, SpendStyle::Efficient, Some(spend)).await.unwrap();
        assert_eq!(p.quote.amount_sat, 100_271);
    }

    #[tokio::test]
    async fn swap_estimates_are_only_for_pairs_joined_by_a_swap() {
        let (w, _, _) = liquid_wallet().await;
        let e = w.swap_estimate(&"liquid".into(), &"spending".into(), Some(250_000)).await.unwrap().unwrap();
        assert_eq!((e.min_sat, e.max_sat, e.fee_sat, e.deliver_sat), (1_000, 1_000_000, Some(646), Some(249_354)));
        assert!(w.swap_estimate(&"spending".into(), &"liquid".into(), None).await.unwrap().is_some());
        // Liquid and on-chain: no single swap.
        assert!(w.swap_estimate(&"liquid".into(), &"savings".into(), Some(250_000)).await.unwrap().is_none());
        // Spending to on-chain is a plain send, not a swap.
        assert!(w.swap_estimate(&"spending".into(), &"savings".into(), Some(250_000)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn liquid_payment_pays_swap_amount_including_fee() {
        let (w, _, spending) = wallet().await;
        let plan = w
            .plan_payment(
                "lq1qqexampleliquidaddress",
                Some(20_000),
                Some("spending".into()),
            )
            .await
            .unwrap();
        let prepared = w.prepare(plan, FeePriority::Normal).await.unwrap();
        assert_eq!(prepared.swap_fee_sat, 150);
        assert_eq!(prepared.quote.amount_sat, 20_150);
        w.confirm(prepared, FeePriority::Normal).await.unwrap();
        assert_eq!(*spending.balance.lock().unwrap(), 50_000 - 20_150 - 2);
    }

    #[tokio::test]
    async fn slow_account_does_not_block_sync() {
        struct Slow;
        #[async_trait]
        impl Rail for Slow {
            fn id(&self) -> &AccountId {
                static ID: std::sync::OnceLock<AccountId> = std::sync::OnceLock::new();
                ID.get_or_init(|| "slow".into())
            }
            fn kind(&self) -> RailKind {
                RailKind::Onchain
            }
            async fn info(&self) -> Result<AccountInfo> {
                unreachable!()
            }
            async fn sync(&self) -> Result<()> {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                Ok(())
            }
            async fn receive(&self, _: ReceiveRequest) -> Result<ReceiveTarget> {
                unreachable!()
            }
            async fn prepare_send(&self, _: SendRequest) -> Result<SendQuote> {
                unreachable!()
            }
            async fn send(&self, _: SendQuote, _: Option<String>) -> Result<Payment> {
                unreachable!()
            }
            async fn payments(&self, _: usize) -> Result<Vec<Payment>> {
                Ok(vec![])
            }
        }
        let (w, _, _) = wallet().await;
        w.add_account(Arc::new(Slow)).await;
        let started = std::time::Instant::now();
        let results = w
            .sync_all_within(std::time::Duration::from_millis(200))
            .await;
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(results.len(), 3);
        assert!(results.iter().any(|(id, r)| id.0 == "slow" && r.is_err()));
        assert!(results.iter().filter(|(_, r)| r.is_ok()).count() == 2);
    }

    #[tokio::test]
    async fn receive_liquid_is_bridged_to_lightning() {
        let (w, _, _) = wallet().await;
        let t = w
            .receive(&"spending".into(), Method::LiquidAddress, Some(5_000), None)
            .await
            .unwrap();
        assert_eq!(t.method, Method::LiquidAddress);
        assert!(
            t.request.starts_with("lq1lockup-for-Bolt11-lnbc1spending"),
            "{}",
            t.request
        );
    }

    #[tokio::test]
    async fn onchain_account_receives_lightning_and_liquid_via_its_address() {
        let (w, _, _) = wallet().await;
        for (method, prefix) in [
            (Method::Bolt11, "lnbc1hold"),
            (Method::LiquidAddress, "lq1lockup"),
        ] {
            let t = w
                .receive(&"savings".into(), method, Some(50_000), None)
                .await
                .unwrap();
            assert_eq!(t.method, method);
            assert_eq!(
                t.request,
                format!("{prefix}-for-BitcoinAddress-bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq")
            );
            // The payer's amount reaches the provider even though the address
            // itself was requested without one.
            assert_eq!(t.amount_sat, Some(50_000));
        }
        // Native methods are never bridged.
        let t = w
            .receive(&"savings".into(), Method::BitcoinAddress, None, None)
            .await
            .unwrap();
        assert_eq!(t.request, "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq");
        // Nothing bridges into an on-chain account from Spark.
        assert!(matches!(
            w.receive(&"savings".into(), Method::SparkAddress, Some(1), None)
                .await,
            Err(Error::Unsupported(_))
        ));
    }

    #[tokio::test]
    async fn receive_quote_follows_the_receive_bridge() {
        let (w, _, _) = wallet().await;
        // Native: no swap, no quote.
        assert_eq!(
            w.receive_quote(&"spending".into(), Method::Bolt11, Some(1))
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            w.receive_quote(&"savings".into(), Method::BitcoinAddress, None)
                .await
                .unwrap(),
            None
        );
        // Spark keeps Liquid → Lightning.
        let q = w
            .receive_quote(&"spending".into(), Method::LiquidAddress, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.provider, "LiquidAddress->Bolt11");
        assert_eq!(q.receive_sat, None);
        // On-chain accounts bridge via their address.
        let q = w
            .receive_quote(&"savings".into(), Method::Bolt11, Some(100_000))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.provider, "Bolt11->BitcoinAddress");
        assert_eq!(q.total_fee_sat, Some(1_000));
        assert_eq!(q.receive_sat, Some(99_000));
        let q = w
            .receive_quote(&"savings".into(), Method::LiquidAddress, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.provider, "LiquidAddress->BitcoinAddress");
        assert!(matches!(
            w.receive_quote(&"savings".into(), Method::CashuToken, None)
                .await,
            Err(Error::Unsupported(_))
        ));
        let json = serde_json::to_value(&q).unwrap();
        for k in [
            "provider",
            "minSat",
            "maxSat",
            "feePercent",
            "networkFeeSat",
            "totalFeeSat",
            "receiveSat",
        ] {
            assert!(json.get(k).is_some(), "{k} missing in {json}");
        }
    }

    /// The app's line-up since Boltz paused (Aug 2026): the Spending forwarder
    /// (Lightning → on-chain) first, then Boltz advertising Liquid → Lightning only.
    #[tokio::test]
    async fn lightning_into_onchain_uses_the_spending_forwarder() {
        struct Named(&'static str, Vec<(Method, Method)>);
        #[async_trait]
        impl SwapProvider for Named {
            fn name(&self) -> &str {
                self.0
            }
            fn pay_bridges(&self) -> Vec<(Method, Method)> {
                vec![]
            }
            fn receive_bridges(&self) -> Vec<(Method, Method)> {
                self.1.clone()
            }
            async fn bridge_payment(
                &self,
                _: PaymentRequest,
                _: Sats,
                _: Method,
                _: Option<String>,
            ) -> Result<BridgedPayment> {
                Err(Error::Unsupported("pay".into()))
            }
            async fn bridge_receive(
                &self,
                ours: ReceiveTarget,
                outside: Method,
            ) -> Result<ReceiveTarget> {
                Ok(ReceiveTarget {
                    method: outside,
                    request: format!("{}:{:?}:{}", self.0, ours.method, ours.request),
                    ..ours
                })
            }
            async fn receive_quote(
                &self,
                _: Method,
                _: Method,
                _: Option<Sats>,
            ) -> Result<Option<ReceiveQuote>> {
                Ok(Some(ReceiveQuote {
                    provider: self.0.into(),
                    min_sat: 0,
                    max_sat: 0,
                    fee_percent: 0.0,
                    network_fee_sat: 0,
                    total_fee_sat: None,
                    receive_sat: None,
                }))
            }
            async fn tick(&self) -> Result<Vec<SwapStatus>> {
                Ok(vec![])
            }
        }
        use Method::*;
        let w = Wallet::new();
        w.add_account(MockRail::new(
            "savings",
            RailKind::Onchain,
            0,
            &[BitcoinAddress],
            &[BitcoinAddress],
            0,
        ))
        .await;
        w.add_account(MockRail::new(
            "spending",
            RailKind::Spark,
            0,
            &[SparkAddress, Bolt11, BitcoinAddress],
            &[Bolt11],
            0,
        ))
        .await;
        w.add_swap_provider(Arc::new(Named("Spending", vec![(Bolt11, BitcoinAddress)])))
            .await;
        w.add_swap_provider(Arc::new(Named("boltz", vec![(LiquidAddress, Bolt11)])))
            .await;
        w.set_liquid_swaps(vec!["savings".into(), "spending".into()]).await;

        let t = w
            .receive(&"savings".into(), Bolt11, Some(50_000), None)
            .await
            .unwrap();
        assert_eq!(
            t.request,
            "Spending:BitcoinAddress:bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq"
        );
        assert_eq!(t.amount_sat, Some(50_000));
        let q = w
            .receive_quote(&"savings".into(), Bolt11, Some(50_000))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.provider, "Spending");

        // Spending still takes Liquid through Boltz, and Lightning natively.
        let t = w
            .receive(&"spending".into(), LiquidAddress, Some(5_000), None)
            .await
            .unwrap();
        assert!(
            t.request.starts_with("boltz:Bolt11:lnbc1spending"),
            "{}",
            t.request
        );
        assert_eq!(
            w.receive_quote(&"spending".into(), Bolt11, None)
                .await
                .unwrap(),
            None
        );
        // With Boltz paused there is no Liquid route into an on-chain account.
        assert!(matches!(
            w.receive(&"savings".into(), LiquidAddress, Some(50_000), None)
                .await,
            Err(Error::Unsupported(_))
        ));
    }

    #[tokio::test]
    async fn auto_payer_skips_accounts_that_cannot_afford_it() {
        let (w, _, _) = wallet().await;
        let plan = w
            .plan_payment(
                "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
                Some(200_000),
                None,
            )
            .await
            .unwrap();
        assert_eq!(plan.legs[0].from(), &AccountId::from("savings"));
    }

    #[tokio::test]
    async fn insufficient_funds_surfaces_at_prepare() {
        let (w, _, _) = wallet().await;
        let plan = w
            .plan_move(&"spending".into(), &"savings".into(), 60_000)
            .await
            .unwrap();
        assert!(matches!(
            w.prepare(plan, FeePriority::Normal).await,
            Err(Error::InsufficientFunds { .. })
        ));
    }

    #[tokio::test]
    async fn bump_quotes_go_through_confirm_quote_and_resume() {
        let (w, savings, _) = wallet().await;
        // Not on-chain: no details. On-chain rails without support say so.
        assert!(w
            .tx_details(&"spending".into(), "ab")
            .await
            .unwrap()
            .is_none());
        assert!(matches!(
            w.tx_details(&"savings".into(), "ab").await,
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            w.prepare_bump(
                &"savings".into(),
                "ab",
                BumpAction::Cancel,
                FeePriority::Fast
            )
            .await,
            Err(Error::Unsupported(_))
        ));

        let bump = SendQuote {
            account: "savings".into(),
            method: Method::BitcoinAddress,
            amount_sat: 0,
            fee_sat: 700,
            handle: "replacement".into(),
            needs_signature: None,
            private: false,
            payjoin: false,
            notes: vec![],
            parts: vec![],
        };
        let p = w.confirm_quote(bump.clone()).await.unwrap();
        assert_eq!((p.amount_sat, p.fee_sat), (0, 700));
        assert_eq!(*savings.balance.lock().unwrap(), 1_000_000 - 700);

        // Hardware / multisig: refused here, resumed with the signed PSBT.
        let mut signed = bump;
        signed.needs_signature = Some(UnsignedPsbt {
            psbt_base64: "cHNidP8=".into(),
            signatures_needed: 1,
        });
        assert!(w.confirm_quote(signed.clone()).await.is_err());
        let done = w
            .resume(
                Execution {
                    payments: vec![],
                    awaiting_signature: Some(signed),
                    remaining: vec![],
                    amount_sat: 0,
                    label: None,
                },
                "signed".into(),
                FeePriority::Normal,
            )
            .await
            .unwrap();
        assert!(done.awaiting_signature.is_none());
        assert_eq!(done.payments.len(), 1);
        assert_eq!(*savings.balance.lock().unwrap(), 1_000_000 - 1_400);
    }
}
