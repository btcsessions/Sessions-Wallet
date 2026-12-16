use serde::{Deserialize, Serialize};

/// Amount in satoshis. Everything inside the core is integer sats.
pub type Sats = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Bitcoin,
    Testnet,
    Signet,
    Regtest,
}

impl Network {
    pub fn to_bitcoin(self) -> bitcoin::Network {
        match self {
            Network::Bitcoin => bitcoin::Network::Bitcoin,
            Network::Testnet => bitcoin::Network::Testnet,
            Network::Signet => bitcoin::Network::Signet,
            Network::Regtest => bitcoin::Network::Regtest,
        }
    }
}

/// Which technology an account runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RailKind {
    /// Plain bitcoin on the base chain (BDK).
    Onchain,
    /// Spark L2 with Lightning interop (Breez SDK – Spark).
    Spark,
    /// Cashu ecash held against a mint (CDK).
    Ecash,
    /// L-BTC on the Liquid sidechain (LWK).
    Liquid,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(transparent)]
pub struct AccountId(pub String);

impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AccountId {
    fn from(s: &str) -> Self {
        AccountId(s.to_string())
    }
}

/// How an account holds its keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Custody {
    /// Keys derived from the app's recovery phrase and held on this device.
    Hot,
    /// Keys live on a hardware signer; we only hold the xpub/descriptor.
    Hardware { device: String, fingerprint: String },
    /// M-of-N multisig. `local_signers` is how many keys this device holds.
    Multisig {
        threshold: u8,
        total: u8,
        local_signers: u8,
    },
    /// Descriptor or xpub only, no signing at all.
    WatchOnly,
    /// Funds held by a third party under bearer tokens (ecash).
    Mint { url: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    /// Spendable now.
    pub confirmed: Sats,
    /// Incoming, not yet spendable.
    pub pending_in: Sats,
    /// Outgoing, not yet final.
    pub pending_out: Sats,
}

impl Balance {
    pub fn total(&self) -> Sats {
        self.confirmed + self.pending_in
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    pub id: AccountId,
    pub name: String,
    pub rail: RailKind,
    pub custody: Custody,
    pub balance: Balance,
    /// Methods this account can be paid with.
    pub receives: Vec<Method>,
    /// Methods this account can pay out to.
    pub pays: Vec<Method>,
    /// The on-chain wallet this account belongs to, when several accounts
    /// share one set of keys: `"hot"` for accounts from the app's recovery
    /// phrase, `"hw:<fingerprint>"` for one hardware wallet. `None` otherwise.
    #[serde(default)]
    pub group: Option<String>,
    /// BIP44-style account number within its wallet (`m/84'/0'/3'` → 3).
    #[serde(default)]
    pub account_index: Option<u32>,
    /// The account's history is still loading: an on-chain account's first
    /// full scan hasn't finished yet, so its balance and activity may be
    /// incomplete. Always `false` for other rails.
    #[serde(default)]
    pub scanning: bool,
    /// Why the last attempt to load the history failed, while it's being
    /// retried. `None` when there's no problem.
    #[serde(default)]
    pub scan_error: Option<String>,
    /// What loading the history is doing right now, in plain words (while
    /// `scanning`).
    #[serde(default)]
    pub scan_status: Option<String>,
}

/// A way of moving sats. The planner matches these up between accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    BitcoinAddress,
    Bolt11,
    Bolt12,
    LightningAddress,
    Lnurl,
    SparkAddress,
    LiquidAddress,
    CashuToken,
    /// BIP-352 silent payment address (`sp1q…`): a fresh on-chain address per
    /// payment, worked out by the sender.
    SilentPayment,
}

/// A decoded thing the user pasted or scanned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PaymentRequest {
    BitcoinAddress {
        address: String,
        amount_sat: Option<Sats>,
        label: Option<String>,
        /// The full BIP21 URI when it offers payjoin (`pj=`), for the sender.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payjoin: Option<String>,
    },
    Bolt11 {
        invoice: String,
    },
    Bolt12 {
        offer: String,
    },
    LightningAddress {
        address: String,
    },
    Lnurl {
        lnurl: String,
    },
    SparkAddress {
        address: String,
    },
    LiquidAddress {
        address: String,
        amount_sat: Option<Sats>,
    },
    CashuToken {
        token: String,
    },
    /// BIP-352 silent payment address. Paid on-chain from Spending.
    SilentPayment {
        address: String,
    },
    /// BIP21 with several options; the planner picks the best one.
    Unified {
        options: Vec<PaymentRequest>,
    },
}

impl PaymentRequest {
    pub fn method(&self) -> Option<Method> {
        Some(match self {
            PaymentRequest::BitcoinAddress { .. } => Method::BitcoinAddress,
            PaymentRequest::Bolt11 { .. } => Method::Bolt11,
            PaymentRequest::Bolt12 { .. } => Method::Bolt12,
            PaymentRequest::LightningAddress { .. } => Method::LightningAddress,
            PaymentRequest::Lnurl { .. } => Method::Lnurl,
            PaymentRequest::SparkAddress { .. } => Method::SparkAddress,
            PaymentRequest::LiquidAddress { .. } => Method::LiquidAddress,
            PaymentRequest::CashuToken { .. } => Method::CashuToken,
            PaymentRequest::SilentPayment { .. } => Method::SilentPayment,
            PaymentRequest::Unified { .. } => return None,
        })
    }

    /// Every concrete option this request offers, most preferred first.
    pub fn options(&self) -> Vec<PaymentRequest> {
        match self {
            PaymentRequest::Unified { options } => options.clone(),
            other => vec![other.clone()],
        }
    }

    pub fn amount_sat(&self) -> Option<Sats> {
        match self {
            PaymentRequest::BitcoinAddress { amount_sat, .. } => *amount_sat,
            PaymentRequest::LiquidAddress { amount_sat, .. } => *amount_sat,
            PaymentRequest::Bolt11 { invoice } => crate::parse::bolt11_amount_sat(invoice),
            PaymentRequest::Unified { options } => options.iter().find_map(|o| o.amount_sat()),
            _ => None,
        }
    }
}

/// What an account hands out so someone can pay it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveTarget {
    pub method: Method,
    /// The string to show as text / QR.
    pub request: String,
    pub amount_sat: Option<Sats>,
    /// Fee the receiver will pay to claim it, if known.
    pub fee_sat: Option<Sats>,
    /// Unix seconds.
    pub expires_at: Option<u64>,
    /// Rail-specific id used to watch for settlement.
    pub watch_id: Option<String>,
    /// Set when it will arrive somewhere other than the usual place: an
    /// ecash wallet whose main mint couldn't be reached names the mint that
    /// took it instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// What it costs to receive into an account through a swap, before anything
/// is created. Every amount is in sats and refers to the amount the user
/// enters in [`crate::Wallet::receive`] for that method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveQuote {
    /// Who does the swap, e.g. "Boltz".
    pub provider: String,
    pub min_sat: Sats,
    pub max_sat: Sats,
    /// The provider's percentage fee, e.g. `0.25` for 0.25 %.
    pub fee_percent: f64,
    /// Fixed network fees: the provider's miner fees plus our estimated
    /// claim transaction fee.
    pub network_fee_sat: Sats,
    /// Total fee for the requested amount, when one was given.
    pub total_fee_sat: Option<Sats>,
    /// What arrives in the account for the requested amount, when one was given.
    pub receive_sat: Option<Sats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveRequest {
    pub method: Method,
    pub amount_sat: Option<Sats>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeePriority {
    Fast,
    #[default]
    Normal,
    Slow,
    /// Explicit sat/vB for on-chain.
    #[serde(untagged)]
    Custom(u64),
}

/// How an on-chain account builds a send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpendStyle {
    /// Fewest inputs and outputs, lowest fee.
    #[default]
    Efficient,
    /// Looks like a two-person coinjoin (STONEWALL pattern): the payment and
    /// one change output share the same amount. Costs more in fees.
    Private,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    pub destination: PaymentRequest,
    /// `None` means "use the amount in the request" or "send everything" when `send_max`.
    pub amount_sat: Option<Sats>,
    #[serde(default)]
    pub send_max: bool,
    #[serde(default)]
    pub fee: FeePriority,
    pub note: Option<String>,
    /// Ignored by accounts that aren't on-chain.
    #[serde(default)]
    pub style: SpendStyle,
    /// Coin control (on-chain only): spend exactly these coins
    /// (`"txid:vout"`), even frozen ones. `None` lets the wallet choose.
    #[serde(default)]
    pub coins: Option<Vec<String>>,
}

/// Advanced send options for the first leg of a plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SpendOptions {
    /// Label for the transaction (on-chain) or note for the payment.
    pub label: Option<String>,
    /// Coin control: the exact coins (`"txid:vout"`) to spend.
    pub coins: Option<Vec<String>>,
    /// Send everything (the chosen coins, or the whole account) with the
    /// fee taken from the amount. On-chain first legs only; ignored otherwise.
    pub send_max: bool,
}

/// What a label is attached to (BIP329 record types).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelKind {
    #[serde(alias = "addr")]
    Address,
    Tx,
    Output,
}

/// One unspent on-chain coin, for coin control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Utxo {
    /// `"txid:vout"`.
    pub outpoint: String,
    pub txid: String,
    pub vout: u32,
    pub amount_sat: Sats,
    pub address: String,
    /// Its own label, else its transaction's, else its address's.
    pub label: Option<String>,
    /// 0 while unconfirmed.
    pub confirmations: u32,
    /// Never picked automatically; can still be chosen by hand.
    pub frozen: bool,
    /// Sits on one of our change addresses.
    pub change: bool,
    /// Received at the account's reusable (silent payment) address.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
}

/// A priced, ready-to-confirm payment. Opaque `handle` is rail-specific.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendQuote {
    pub account: AccountId,
    pub method: Method,
    pub amount_sat: Sats,
    pub fee_sat: Sats,
    pub handle: String,
    /// For hardware / multisig accounts: a PSBT that needs external signatures.
    pub needs_signature: Option<UnsignedPsbt>,
    /// The quote uses the private (fake coinjoin) layout.
    #[serde(default)]
    pub private: bool,
    /// The send will try payjoin first and fall back to this transaction.
    #[serde(default)]
    pub payjoin: bool,
    /// Plain-language caveats to show before confirming.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// When the payment is shared between several sources (an ecash wallet
    /// paying from more than one mint): who pays how much.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<QuotePart>,
}

/// One source's share of a payment (see [`SendQuote::parts`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotePart {
    /// Where it comes from, e.g. a mint's address.
    pub source: String,
    pub amount_sat: Sats,
    pub fee_sat: Sats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnsignedPsbt {
    pub psbt_base64: String,
    /// Signatures still missing (1 for a hardware single-sig).
    pub signatures_needed: u8,
}

/// How a stuck on-chain transaction can be sped up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeedUpKind {
    /// Replace-by-fee: a new version of the same payment with a higher fee.
    Rbf,
    /// Child-pays-for-parent: spend our output of it with a high-fee child.
    Cpfp,
}

/// What to do with an unconfirmed on-chain transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BumpAction {
    /// Get it confirmed sooner by paying a higher fee.
    SpeedUp,
    /// Replace it with one that pays everything back to this account.
    Cancel,
}

/// Chain details of one on-chain transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TxDetails {
    pub txid: String,
    /// 0 while unconfirmed.
    pub confirmations: u32,
    pub block_height: Option<u32>,
    /// Unix seconds.
    pub block_time: Option<u64>,
    /// `None` when some input values are unknown (e.g. a payment from
    /// someone else whose source coins the chain server didn't report).
    pub fee_sat: Option<Sats>,
    /// sat/vB.
    pub fee_rate: Option<f32>,
    pub vsize: u64,
    pub can_speed_up: bool,
    pub can_cancel: bool,
    pub speed_up_kind: Option<SpeedUpKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Incoming,
    Outgoing,
    /// Internal move between two of the user's own accounts.
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaymentStatus {
    Pending,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub id: String,
    pub account: AccountId,
    pub direction: Direction,
    pub amount_sat: Sats,
    pub fee_sat: Sats,
    pub status: PaymentStatus,
    pub method: Method,
    /// Unix seconds.
    pub timestamp: u64,
    pub description: Option<String>,
    /// Bearer token produced by this payment (e.g. a Cashu token to hand over).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}
