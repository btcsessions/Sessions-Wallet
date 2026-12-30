// Mirrors crates/sessions-core/src/types.rs (serde camelCase).

export type RailKind = "onchain" | "spark" | "ecash" | "liquid";

export type Method =
  | "bitcoinAddress"
  | "bolt11"
  | "bolt12"
  | "lightningAddress"
  | "lnurl"
  | "sparkAddress"
  | "liquidAddress"
  | "cashuToken"
  | "silentPayment";

export type Custody =
  | { type: "hot" }
  | { type: "hardware"; device: string; fingerprint: string }
  | { type: "multisig"; threshold: number; total: number; localSigners: number }
  | { type: "watchOnly" }
  | { type: "mint"; url: string };

export interface Balance {
  confirmed: number;
  pendingIn: number;
  pendingOut: number;
}

export interface AccountInfo {
  id: string;
  name: string;
  rail: RailKind;
  custody: Custody;
  balance: Balance;
  receives: Method[];
  pays: Method[];
  /** Accounts in the same wallet: "hot" (this seed) or "hw:<fingerprint>". */
  group?: string | null;
  /** Account number inside its wallet (BIP44 account level). */
  accountIndex?: number | null;
  /** History still loading: an on-chain account's first full scan hasn't finished (balance/activity may be incomplete). */
  scanning?: boolean;
  /** Why loading the history failed, while it retries on its own. */
  scanError?: string | null;
  /** What loading the history is doing right now, in plain words. */
  scanStatus?: string | null;
}

/** An account with history found while scanning a wallet. */
export interface FoundAccount {
  index: number;
  balanceSat: number;
  txCount: number;
  descriptor: string;
}

export type PaymentRequest =
  | { type: "bitcoinAddress"; address: string; amountSat?: number | null; label?: string | null }
  | { type: "bolt11"; invoice: string }
  | { type: "bolt12"; offer: string }
  | { type: "lightningAddress"; address: string }
  | { type: "lnurl"; lnurl: string }
  | { type: "sparkAddress"; address: string }
  | { type: "liquidAddress"; address: string; amountSat?: number | null }
  | { type: "cashuToken"; token: string }
  | { type: "silentPayment"; address: string }
  | { type: "unified"; options: PaymentRequest[] };

/** A decoded request plus the amount it asks for, if any. */
export interface Parsed {
  request: PaymentRequest;
  amountSat: number | null;
}

export type Leg =
  | { type: "toAccount"; from: string; to: string; method: Method }
  | { type: "toExternal"; from: string; request: PaymentRequest }
  | { type: "viaSwap"; from: string; provider: string; payMethod: Method; request: PaymentRequest }
  /** Between two of our own accounts, through a swap (Liquid and Lightning). */
  | { type: "swapToAccount"; from: string; to: string; provider: string; payMethod: Method; method: Method };

/** What a swap between two accounts costs, before anything is made. */
export interface SwapEstimate {
  /** Who does the swap, e.g. "Indra". */
  provider: string;
  /** The least and most the paying account can hand over in one swap. */
  minSat: number;
  maxSat: number;
  feePercent: number;
  /** For the amount given: the swap's fee, and what arrives. */
  feeSat: number | null;
  deliverSat: number | null;
}

/** Liquid in this wallet: the account, and which accounts have "Liquid swaps" on. */
export interface LiquidView {
  /** The Liquid account's id, when it has been added. */
  account: string | null;
  /** Accounts with "Liquid swaps" on. */
  swaps: string[];
  /** Accounts the switch can be shown for (they pay over Lightning). */
  canSwitch: string[];
  /** Who does the swaps. */
  provider: string;
}

export interface Plan {
  legs: Leg[];
  amountSat: number;
}

export interface ConnectionTest {
  ok: boolean;
  /** The full address that worked (e.g. tcp://umbrel.local:50001): save this one. */
  url?: string | null;
  height?: number | null;
  encrypted: boolean;
  millis: number;
  error?: string | null;
}

/** A node saved under a name. `id` is its address in full (tcp://umbrel.local:50001). */
export interface SavedNode {
  id: string;
  name: string;
}

/** Point of sale: something for sale. `price` in cents (the currency's smallest unit). */
export interface PosItem {
  id: string;
  name: string;
  price: number;
  /** One of the till's six colours (state/pos.ts `POS_COLORS`); none: tinted by its place in the list. */
  color?: string | null;
}

/** One way to pay at the till, and the account it goes to (null: Spending for Lightning; none yet on-chain). */
export interface PosRail {
  on: boolean;
  account: string | null;
}

/** Point of sale settings, shared by linked devices. `currency` "": the wallet's own. */
export interface PosSettings {
  enabled: boolean;
  currency: string;
  items: PosItem[];
  lightning: PosRail;
  onchain: PosRail;
}

/** The saved nodes (shared with linked devices) and the one this device uses. */
export interface NodeList {
  saved: SavedNode[];
  /** null: the public servers. */
  current: string | null;
}

export interface ChainStatus {
  /** Your own server, not the public defaults. */
  custom: boolean;
  server: string;
  /** The name your server is saved under. */
  name?: string | null;
  connected: boolean;
  height?: number | null;
  error?: string | null;
  /** Android 17+: the app isn't allowed on the home network yet (show Allow). */
  needsPermission?: boolean;
}

export interface PrivateQuote {
  id: string;
  amountSat: number;
  /** The most it can cost; unused mint fee reserve stays in ecash. */
  maxFeeSat: number;
  from: string;
  hub: string;
}

export interface ReceiveTarget {
  method: Method;
  request: string;
  amountSat?: number | null;
  feeSat?: number | null;
  expiresAt?: number | null;
  watchId?: string | null;
  /** An ecash wallet whose main mint couldn't be reached: the mint (host) that took this one instead. */
  via?: string | null;
}

export type FeePriority = "fast" | "normal" | "slow" | number;

export interface SendQuote {
  account: string;
  method: Method;
  amountSat: number;
  feeSat: number;
  handle: string;
  needsSignature?: { psbtBase64: string; signaturesNeeded: number } | null;
  /** Built as a private (fake coinjoin) transaction. */
  private?: boolean;
  /** Will try payjoin first, with this transaction as the fallback. */
  payjoin?: boolean;
  notes?: string[];
  /** An ecash wallet paying from more than one mint: who pays how much. */
  parts?: { source: string; amountSat: number; feeSat: number }[];
}

export interface Prepared {
  quote: SendQuote;
  leg: Leg;
  remaining: Leg[];
  hopsAfter: number;
  amountSat: number;
  swapFeeSat: number;
}

export interface Payment {
  id: string;
  account: string;
  direction: "incoming" | "outgoing" | "internal";
  amountSat: number;
  feeSat: number;
  status: "pending" | "complete" | "failed";
  method: Method;
  timestamp: number;
  description?: string | null;
  token?: string | null;
  /** The user's own label (accounts that aren't on-chain; on-chain ones keep it in `description`). */
  label?: string | null;
}

export interface Execution {
  payments: Payment[];
  awaitingSignature?: SendQuote | null;
  remaining: Leg[];
  amountSat: number;
}

export interface InstalledModule {
  id: string;
  size: "small" | "medium" | "large";
  config?: unknown;
}

export type SpendStyle = "efficient" | "private";

export interface Layout {
  version: number;
  advanced: boolean;
  modules: InstalledModule[];
  /** Default for on-chain sends. */
  spendStyle?: SpendStyle;
}

export type WalletStatus = "empty" | "locked" | "unlocked";

export interface NewAccount {
  kind: "savings" | "multisig" | "hardware" | "watchOnly" | "ecash";
  /** savings: add at this exact account number (from discovery). */
  accountIndex?: number;
  name: string;
  /** multisig: threshold + cosigner key expressions; hardware/watchOnly: descriptor; ecash: mint url */
  threshold?: number;
  cosigners?: string[];
  descriptor?: string;
  device?: string;
  mintUrl?: string;
  /** hardware/watchOnly: add it to the open private accounts instead. */
  private?: boolean;
}

/** Private accounts: what a PIN opened (nothing, for a PIN that protects none). */
export interface PrivateView {
  /** A PIN has been entered. */
  open: boolean;
  accounts: AccountInfo[];
  /** The modules on their screen, once customised (kept sealed with them). */
  modules?: InstalledModule[] | null;
}

/** sat/vB for each confirmation target. */
export interface FeeRates {
  fast: number;
  normal: number;
  slow: number;
}

export interface Settings {
  esploraUrl: string | null;
  /**
   * Your own Electrum server: `ssl://host:50002`, `tcp://host:50001`, or
   * `host:port` (TLS). Wins over `esploraUrl`; null = the public servers.
   * On save: leave out to keep it as is, null or "" to clear. Saved in its
   * full form (e.g. `ssl://host:50002`). Onion addresses need Tor on (Settings, Privacy).
   */
  electrumUrl?: string | null;
  /** Read only: the server in use now (`ssl://host:port`, or an Esplora URL); null before the first connection. */
  chainServer?: string | null;
  /** Read only: the public Electrum servers used when none is set. */
  defaultElectrumServers?: string[];
  hasBreezKey: boolean;
  /** Write-only. */
  breezApiKey?: string | null;
}

export interface LightningAddress {
  address: string;
  username: string;
  lnurl: string;
}

/**
 * Where an on-chain deposit to a Spending account stands:
 * - `waiting`: fewer than `confirmationsNeeded` confirmations; claimed on its
 *   own once it has them (or now, for `instantFeeSat`, if offered).
 * - `claiming`: being claimed, or will be on the next sync (about a minute).
 * - `needsApproval`: claiming costs `claimFeeSat`, over the automatic limit.
 * - `failed`: the last claim failed (`error`); retried on every sync.
 * - `refunding`: being sent back on-chain (`refundTxid`).
 */
export type DepositStatus = "waiting" | "claiming" | "needsApproval" | "failed" | "refunding";

/** An on-chain deposit to a Spending account that isn't in its balance yet. */
/** Whether this device can reach an ecash mint (from its last requests). */
export interface MintContact {
  lastOkAt: number | null;
  error: string | null;
}

/** One mint of an ecash wallet (switched-off ones included). */
export interface EcashMint {
  id: string;
  name: string;
  mintUrl: string;
  /** The ecash wallet it's part of (that wallet's account id). */
  wallet: string;
  walletName: string;
  /** New sats arrive here: the first of the wallet's mints. */
  main: boolean;
  /** Can share one payment with other mints (multinut). null: not known yet. */
  splits: boolean | null;
  /** In the wallet and talking to its mint; false while ecash is off or this mint is paused. */
  active: boolean;
  /** What it holds, as this device last knew. */
  balanceSat: number;
}

export interface SpendingHealth {
  /** Unix seconds of the last sync. */
  lastSyncedAt: number | null;
  syncError: string | null;
  recoverableSat: number;
}

export interface RecoveryQuote {
  valueSat: number;
  feeSat: number;
  arrivesSat: number;
  leftOutSat: number;
  needsExit: boolean;
}

export interface Deposit {
  txid: string;
  vout: number;
  amountSat: number;
  /** Null when the chain couldn't be read just now. */
  confirmations: number | null;
  /** 3 on mainnet. */
  confirmationsNeeded: number;
  status: DepositStatus;
  /** Network fee to claim it now (taken from the deposit), when known. */
  claimFeeSat: number | null;
  /** Fee to claim it early (before `confirmationsNeeded`), when offered. */
  instantFeeSat: number | null;
  /** Depth the early claim is offered at (often 0 or 1). */
  instantConfirmations: number | null;
  /** Why it's stuck, in plain English. */
  error: string | null;
  refundTxid: string | null;
}

/**
 * - `claimed`: in the balance now (`payment`).
 * - `submitted`: claimed early (or already being claimed); arrives in a moment.
 * - `deferred`: nothing claimed (`message`); `requiredFeeSat` when it cost
 *   more than allowed. It still claims itself later.
 */
export interface ClaimResult {
  status: "claimed" | "submitted" | "deferred";
  payment: Payment | null;
  message: string | null;
  requiredFeeSat: number | null;
}

export interface DescriptorPreview {
  descriptor: string;
  fingerprint: string;
  scriptType: string;
  firstAddress: string;
  /** This account is already in the wallet as watch-only: offer "Connect to spend". */
  watched?: { id: string; name: string } | null;
}

/** What "Connect to spend" knows about a watch-only account before asking a device for it. */
export interface ConnectInfo {
  name: string;
  /** "Native SegWit", "Taproot", "Nested SegWit", "Legacy". */
  scriptType: string;
  /** How a directly connected device is asked for it; null for the older address types. */
  script: "wpkh" | "tr" | null;
  /** Its account number on the device (0 = the first), when known. */
  account: number | null;
  /** Why it can't be connected at all (a watched vault). */
  refused: string | null;
}

/** On-chain details for one transaction. */
export interface TxDetails {
  txid: string;
  confirmations: number;
  blockHeight: number | null;
  blockTime: number | null;
  feeSat: number | null;
  /** sat/vB */
  feeRate: number | null;
  vsize: number;
  canSpeedUp: boolean;
  canCancel: boolean;
  speedUpKind: "rbf" | "cpfp" | null;
}

/** Per-send extras (advanced): a label only you see, and coin control. */
export interface SpendOptions {
  label?: string | null;
  /** Outpoints ("txid:vout") to spend, exactly these. */
  coins?: string[] | null;
  /** Send everything (chosen coins or the whole account), fee taken from the amount. On-chain only. */
  sendMax?: boolean;
}

/** One coin (UTXO) in an on-chain account. */
export interface Utxo {
  outpoint: string;
  txid: string;
  vout: number;
  amountSat: number;
  address: string;
  label: string | null;
  confirmations: number;
  frozen: boolean;
  change: boolean;
  /** Received at the account's reusable (silent payment) address. */
  silent?: boolean;
}

/** How an account's silent payments stand. */
export interface SilentStatus {
  on: boolean;
  /** The reusable address (`sp1…`). */
  address: string;
  server: string;
  phase: "off" | "connecting" | "scanning" | "ready" | "error";
  /** While scanning: percent done. */
  percent: number | null;
  error: string | null;
  startHeight: number;
  scannedTo: number;
  coins: number;
  balanceSat: number;
}

/** Silent payments receiving: the setting, and the receiving account's state. */
export interface SilentView {
  on: boolean;
  /** The account that receives them (chosen, or the one that would be). */
  account: string | null;
  /** The accounts that can: on-chain ones kept on this device. */
  accounts: { id: string; name: string }[];
  /** Your own scanning server, when one is set. */
  ownServer: string | null;
  /** The public server's name; none on test networks. */
  publicServer: string | null;
  status: SilentStatus | null;
}

export type LabelKind = "address" | "tx" | "output";

export type BumpAction = "speedUp" | "cancel";

export interface DetailRow {
  label: string;
  value: string;
  /** Copyable data, shown in monospace. */
  mono: boolean;
}

/** What it costs to receive into an account through a swap. */
export interface ReceiveQuote {
  /** Who does the swap, e.g. "Indra". */
  provider: string;
  minSat: number;
  maxSat: number;
  /** Percentage fee, e.g. 0.25 for 0.25%. */
  feePercent: number;
  /** Network fees the swap pays (lockup + claim), in sats. */
  networkFeeSat: number;
  /** Total fee for the requested amount, when one was given. */
  totalFeeSat: number | null;
  /** What arrives for the requested amount, when one was given. */
  receiveSat: number | null;
}

/** Progress from a Ledger (Tauri event `ledger://status`). */
export type LedgerState = "connecting" | "bluetooth" | "pairing" | "unlock" | "open-app" | "confirm";

/** Progress from a BitBox02 over USB (Tauri events `bitbox://status`, `bitbox://pairing`, `bitbox://paired`). */
export type BitboxEvent =
  /** "connecting": opening the USB device; "unlock": enter the password on the BitBox02; "confirm": check and confirm on its screen. */
  | { kind: "status"; state: "connecting" | "unlock" | "confirm" }
  /** First connection to this BitBox02: show the code; the user confirms on the device if it matches. */
  | { kind: "pairing"; code: string }
  /** Connected, unlocked and paired. */
  | { kind: "paired" };

/** What Jade is doing, in `jade://status` events. */
export type JadeState = "scanning" | "reconnecting" | "connecting" | "pairing" | "unlock" | "confirm";

/** Progress from a Blockstream Jade over Bluetooth (Tauri events `jade://status`, `jade://connected`). */
export type JadeEvent =
  /**
   * "scanning": looking for Jade nearby; "reconnecting": the Bluetooth link dropped since the last use (Jade
   * turned off or out of range), finding it again (no new pairing needed); "connecting": found it, connecting;
   * "pairing": the phone asks to pair (first time, or again because the old pairing went stale): confirm the
   * same number on Jade and the phone; "unlock": enter the PIN on Jade (the PIN server is contacted
   * automatically); "confirm": check and confirm on Jade's screen.
   */
  | { kind: "status"; state: JadeState }
  /** Connected and unlocked. */
  | { kind: "connected" };

/** Where the wallet's seed came from: a random recovery phrase, or derived from a passkey. */
export type SeedOrigin = "phrase" | "passkey";

/**
 * How the wallet is backed up (`backup_status`, and Tauri event `backup://status` whenever it changes).
 * The wallet's state (accounts, hardware wallets, vaults, labels, frozen coins, layout, settings, prefs) is
 * backed up encrypted to Nostr relays in every case; `passkey`/`phrase` say what brings the seed back.
 */
export interface BackupStatus {
  /** A passkey restores this wallet (a passkey wallet, or the phrase sealed under a passkey). */
  passkey: boolean;
  /** The user confirmed writing the recovery phrase down (or restored from it). */
  phrase: boolean;
  seedOrigin: SeedOrigin;
  /**
   * 0.1.110: the passkey was made for the address used before (btcsessions.github.io) and can't restore or be
   * tested until renewed (`renewPasskeyBackup`). Absent from older shells: treat as false.
   */
  passkeyRenew?: boolean;
  /** Unix seconds of the last state backup that reached a relay; null = never. */
  lastBackupAt: number | null;
  /** Why the last backup failed, or a note (e.g. labels left out for size); null when fine. */
  lastError: string | null;
  /** Changes not backed up yet (also true while a restored wallet still looks for its old backup). */
  pending: boolean;
  /** Relays that took the last backup. */
  relays: string[];
  /** Unix seconds of the last `testBackup` that passed on this device; null = never. Nudge a re-test now and then. */
  lastTestedAt: number | null;
}

/**
 * What to test (`testBackup`):
 * - `passkey`: the passkey sign-in prompt (the user picks a passkey); checks it restores this wallet.
 * - `phrase`: checks a recovery phrase the user typed (any spacing/case, 12 or 24 words) is this wallet's.
 * - `state`: no prompt; checks the online backup of accounts, labels and settings is readable and current.
 */
export type BackupTestMethod = "passkey" | "phrase" | "state";

/**
 * `testBackup`'s answer. Nothing is changed by a test (no wallet made, nothing restored or uploaded); a pass
 * only updates `BackupStatus.lastTestedAt`. Show `message`; the rest is for detail rows.
 */
export interface BackupTest {
  /** The backup would restore this wallet with its latest accounts, labels and settings. */
  ok: boolean;
  /** The passkey/phrase restores this wallet's keys. null for `state` (or when the servers couldn't be reached). */
  seedMatches: boolean | null;
  /** The online backup of accounts, labels and settings was found and decrypted. */
  stateFound: boolean;
  stateVersion: number | null;
  /** Version this device last backed up (or restored); null = never. */
  localVersion: number | null;
  /** The servers have this device's latest backup (or a newer one from another device). */
  upToDate: boolean;
  /** Unix seconds when the backup found was made. */
  backedUpAt: number | null;
  /** Backup servers that each hold a full copy of the newest backup, of `relaysTotal`. */
  relaysWithLatest: number;
  relaysAnswered: number;
  relaysTotal: number;
  /** In the backup found (accounts include hardware wallets and Spending). */
  accounts: number;
  hardwareWallets: number;
  labels: number;
  /**
   * One plain-English summary, e.g. "Your passkey restores this wallet, with 5 accounts, 2 hardware wallets and
   * 143 labels. 5 of 6 backup servers have the latest copy." / "That passkey belongs to a different wallet." /
   * "Couldn't reach the backup servers. Check your connection and try again."
   */
  message: string;
}

/**
 * Why `testBackup` couldn't run (a result with `ok: false` is a test that ran and failed). `message` is user-facing.
 * - `cancelled`: the user backed out of the passkey prompt. Say nothing.
 * - `no_passkey`: no Sessions Wallet passkey on the phone or in the account.
 * - `unsupported`: no passkeys on this device, the passkey manager lacks PRF, or the domain isn't set up for the app.
 * - `invalid_phrase`: `phrase` missing or not a valid recovery phrase (a typo in a word, wrong length).
 * - `locked`: unlock first. `failed`: anything else.
 */
export type BackupTestErrorCode = "cancelled" | "no_passkey" | "unsupported" | "invalid_phrase" | "locked" | "failed";

/** What `testBackup` rejects with. */
export class BackupTestError extends Error {
  readonly code: BackupTestErrorCode;
  constructor(code: BackupTestErrorCode, message: string) {
    super(message);
    this.name = "BackupTestError";
    this.code = code;
  }
}

export function isBackupTestError(e: unknown, code?: BackupTestErrorCode): e is BackupTestError {
  return e instanceof BackupTestError && (code === undefined || e.code === code);
}

/** What restoring the wallet's state found (`restore_state`, `restore_with_passkey`, event `backup://restored`). */
export interface RestoreResult {
  /** A backup was found (and applied unless `error`). */
  found: boolean;
  version: number | null;
  /** Unix seconds when that backup was made. */
  backedUpAt: number | null;
  /** Accounts restored (including Spending). */
  accounts: number;
  /** Labels restored (addresses, transactions, coins). */
  labels: number;
  /** e.g. "Couldn't reach the backup servers" (the app keeps trying in the background). */
  error: string | null;
}

/** The UI's own preferences (theme, currencies, unit…). Stored with the wallet so they're backed up. */
export type Prefs = Record<string, unknown>;

/** Payment alerts (`alerts_status`). Android only for now: elsewhere `supported: false`. */
export interface AlertsStatus {
  supported: boolean;
  /** "prompt": asking shows the system prompt; "denied": only system settings can turn them on. */
  notifications: "granted" | "prompt" | "denied";
  /** The "Watching for payments" service is running (keeps the wallet connected with the app closed). */
  watching: boolean;
  /** The phone lets the app use the network while dozing (instant alerts with the screen off). */
  unrestricted: boolean;
}

export type NwcPermission = "pay" | "receive" | "balance" | "history" | "notifications";
export type NwcBudgetPeriod = "daily" | "weekly" | "monthly" | "yearly" | "total";

/** A Nostr Wallet Connect connection (an app allowed to use Spending). */
export interface NwcConnection {
  id: string;
  name: string;
  createdAt: number;
  lastUsedAt: number | null;
  enabled: boolean;
  permissions: NwcPermission[];
  /** Spending limit per `budgetPeriod`; null = no limit. */
  budgetSat: number | null;
  budgetPeriod: NwcBudgetPeriod;
  maxPerPaymentSat: number | null;
  /** Spent this period, fees included. */
  spentSat: number;
  relay: string;
}

export interface NwcNew {
  name: string;
  budgetSat: number | null;
  budgetPeriod: NwcBudgetPeriod;
  maxPerPaymentSat: number | null;
  permissions: NwcPermission[];
}

/** `wallet://payment`: a payment just arrived. */
export interface Arrival {
  account: string;
  accountName: string;
  /** Payment id (txid on-chain), or `txid:vout` for a deposit into Spending. */
  id: string;
  amountSat: number;
  /** received: spendable now; incoming: seen on-chain, unconfirmed; confirmed: an incoming one confirmed; deposit: paid to Spending's bitcoin address, added after confirmations. */
  kind: "received" | "incoming" | "confirmed" | "deposit";
  onchain: boolean;
}

/** Which biometric the phone most likely uses (a guess from its sensors): word the UI ("Unlock with fingerprint"). */
export type BiometricKind = "fingerprint" | "face" | "biometric";

/** Fingerprint / face unlock (`biometric_status`). Android only for now; desktop/iOS: `available: false`. */
export interface BiometricStatus {
  /** A strong (Class 3) fingerprint or face is set up on the phone. Weak (camera-only) face unlock doesn't count. */
  available: boolean;
  /** Biometric unlock is on: show the button on the lock screen when `available && enabled`. */
  enabled: boolean;
  /**
   * It was switched off because the phone's fingerprints or face changed. Show the `invalidated` message once,
   * then call `disableBiometric()` to clear it (turning it on again clears it too).
   */
  invalidated: boolean;
  kind: BiometricKind;
  /** Why it's unavailable, in plain English ("Add a fingerprint in your phone's Settings first."); null when available. */
  reason: string | null;
}

/**
 * Why a biometric call failed. `message` is always user-facing.
 * - `cancelled`: "Use passcode" / "Cancel" / back / timed out / app backgrounded. Show the passcode field quietly.
 * - `lockout`: too many failed fingerprint/face tries (message says for how long). Use the passcode.
 * - `invalidated`: fingerprints or face changed; it's been turned off. Show the message, ask for the passcode.
 * - `stale`: the saved passcode no longer opens the wallet; it's been turned off. Show the message.
 * - `not_enabled`: nothing saved. `unavailable`: no strong biometric here (message says why).
 * - `wrong_passcode` / `too_many_attempts`: from `enableBiometric`'s passcode check (`too_many_attempts` also from
 *   `unlockBiometric` when the passcode rate limit is active).
 * - `busy`: a prompt is already up. `failed`: anything else.
 */
export type BiometricErrorCode =
  | "unavailable"
  | "not_enabled"
  | "cancelled"
  | "lockout"
  | "invalidated"
  | "stale"
  | "wrong_passcode"
  | "too_many_attempts"
  | "busy"
  | "failed";

/** What `enableBiometric`, `disableBiometric` and `unlockBiometric` reject with. */
export class BiometricError extends Error {
  readonly code: BiometricErrorCode;
  constructor(code: BiometricErrorCode, message: string) {
    super(message);
    this.name = "BiometricError";
    this.code = code;
  }
}

export function isBiometricError(e: unknown, code?: BiometricErrorCode): e is BiometricError {
  return e instanceof BiometricError && (code === undefined || e.code === code);
}

// ---- Multisig vaults ----------------------------------------------------

/** Where a vault key lives. */
export type KeySource = { type: "phone"; account: number } | { type: "device"; device: string } | { type: "external" };

/** A vault key (or one just read, before it's in a vault). */
export interface VaultKey {
  fingerprint: string;
  /** `m/48'/0'/0'/2'` style. */
  path: string;
  xpub: string;
  /** `[fp/48h/0h/0h/2h]xpub`. */
  key: string;
  label: string;
  source: KeySource;
  /** This phone can sign with it. */
  ours: boolean;
}

export interface NewVault {
  name: string;
  threshold: number;
  keys: { key: string; label: string; source: KeySource }[];
}

export interface VaultImportPreview {
  name: string;
  threshold: number;
  total: number;
  script: string;
  keys: VaultKey[];
  notes: string[];
  /** Pass back to `vaultImport` as is. */
  descriptor: string;
}

export interface VaultImport {
  name: string;
  descriptor: string;
  keys: { xpub: string; label: string; source: KeySource }[];
}

export interface VaultDetails {
  name: string;
  threshold: number;
  total: number;
  script: string;
  keys: VaultKey[];
  /** Solo today; group wallets later. */
  coordination: { type: "solo" } | { type: "group"; group_id: string };
  descriptor: string;
  firstAddress: string;
  /** sortedmulti (BIP67); false for an imported fixed-order `multi` vault. */
  sorted: boolean;
  /** An inheritance vault's timer in blocks. */
  timer?: number | null;
}

/** One coin in an inheritance vault and where its timer stands. */
export interface TimedCoin {
  outpoint: string;
  sats: number;
  confirmedAt: number | null;
  unlocksAt: number | null;
}

/** Where an inheritance vault's timer stands, from the chain as this device has read it. */
export interface TimerStatus {
  blocks: number;
  tip: number;
  coins: TimedCoin[];
  earliestUnlock: number | null;
  blocksLeft: number | null;
  /** What the heir's key alone can move right now. */
  unlockedSat: number;
  totalSat: number;
}

export type InheritRoleName = "owner" | "heir";

/** An inheritance vault as its screen shows it. */
export interface InheritView {
  account: string;
  role: InheritRoleName;
  blocks: number;
  /** One of the short timers meant for testing. */
  testing: boolean;
  timer: TimerStatus;
  /** Estimated Unix time of the first unlock. */
  unlocksAbout: number | null;
  ownerName: string;
  heirName: string;
  groupId: string | null;
  /** When the heir's key was last checked, as far as this device knows. */
  lastChecked: number | null;
  /** Heir: a key check is due. */
  checkDue: boolean;
  /** Owner: what a reset would move now. */
  resetCoins: number;
  resetSat: number;
  /** Owner: blocks left at which this device reminds, largest first. */
  reminders: number[];
  /** Heir: the optional heads-up. */
  headsUpBlocks: number;
  headsUp: boolean;
}

/** Our part in an inheritance vault, for the home screen. */
export interface InheritRole {
  account: string;
  role: InheritRoleName;
  unlockedSat: number;
  ownerName: string;
  heirName: string;
  totalSat: number;
  /** The timer's length, what is left on the first coin, and its unlock block. */
  blocks: number;
  blocksLeft: number | null;
  earliestUnlock: number | null;
  /** Owner: 0 plenty of time, 1 inside the first reminder, 2 inside the last (or unlocked). */
  level: 0 | 1 | 2;
  /** Owner: the hardware wallet that hasn't been shown this vault yet. */
  needsDevice: string | null;
  /** A reminder that has come due and hasn't been shown: the app shows it, then calls `inheritSeen`. */
  notice: { key: string; title: string; body: string } | null;
  /** Heir: the owner has left the vault's group. */
  ownerLeft: boolean;
  /** Owner: the heir has left the vault's group, so their app no longer has the vault. */
  heirLeft?: boolean;
}

export interface ClaimQuote {
  quote: SendQuote;
  address: string;
}

/**
 * Wallet file formats: `descriptor` (Sparrow, Nunchuk, BlueWallet, Specter, Bitcoin Core), `coldcard` (the
 * Name/Policy/Derivation text file: Keystone, Passport, Jade, BlueWallet, Nunchuk, Sparrow), `bsms` (BIP-129:
 * Nunchuk, Sparrow), `caravan` (Caravan JSON), `specter` (Specter JSON backup).
 */
export type VaultExportFormat = "descriptor" | "coldcard" | "bsms" | "caravan" | "specter";

export interface ExportFile {
  filename: string;
  mime: string;
  content: string;
}

export interface VaultSignatures {
  keys: { fingerprint: string; label: string; source: KeySource; signed: boolean }[];
  signed: number;
  needed: number;
  ready: boolean;
  /** Where the money goes (not the vault's change). */
  destinations: { address: string; amountSat: number }[];
}

/** A vault spend waiting for signatures (finish it later; shared with a group's members later on). */
export interface Proposal {
  id: string;
  account: string;
  createdAt: number;
  updatedAt: number;
  psbt: string;
  execution: Execution;
  fee: FeePriority;
  amountSat: number;
  feeSat: number;
  to: string;
  note: string | null;
}

/** Who may send a vault invite without a code or link. */
export type InviteFilter = "follows" | "mutual" | "codeOnly";

/** The wallet's own Nostr identity for group vaults (from the seed, BIP85). */
export interface NostrIdentity {
  npub: string;
  pubkey: string;
  index: number;
  /** The user's social npub, linked so we can read who they follow. */
  socialNpub: string | null;
  invites: InviteFilter;
  discoverable: boolean;
}

/** What a join code is for. */
export interface GroupJoinFound {
  name: string;
  host: string;
  hostNpub: string;
  /** An inheritance vault's timer in blocks: we're asked to be its heir. */
  timer?: number | null;
}

/** A group vault this wallet takes part in. */
export interface GroupVault {
  groupId: string;
  name: string;
  threshold: number;
  total: number;
  creator: boolean;
  proposal: string | null;
  account: string | null;
  names: Record<string, string>;
  created: number;
  /** The hardware wallet our own key is on, when it isn't this phone's. */
  myDevice?: string | null;
  /** An inheritance vault's timer in blocks. Its creator is the owner, the one other member the heir. */
  timer?: number | null;
}

export interface GroupSlotState {
  holder: string;
  label: string;
  key: string | null;
  fingerprint: string | null;
  device: string | null;
  confirmed: boolean;
}

export interface GroupSetupState {
  proposal: { id: string; name: string; threshold: number; slots: { holder: string; label: string }[]; network: string; timer?: number | null };
  proposer: string;
  slots: GroupSlotState[];
  descriptor: string | null;
  hash: string | null;
  firstAddress: string | null;
  finalized: boolean;
  ready: boolean;
  problems: string[];
}

export interface GroupMember {
  pubkey: string;
  npub: string;
  name: string;
  admin: boolean;
}

export interface GroupCode {
  /** K7QM-2XPA-9TRD */
  code: string;
  /** sessionswallet://join/… for the QR and texting */
  link: string;
  expires: number;
}

export interface GroupView {
  vault: GroupVault;
  me: string;
  members: GroupMember[];
  code: GroupCode | null;
  setup: GroupSetupState | null;
  mySlots: number[];
  shortCode: string | null;
  /** Still being set up, and everyone else has left: it can't be finished (0.1.111). */
  abandoned?: boolean;
}

export interface GroupJoiner {
  pubkey: string;
  name: string;
  at: number;
}

export interface GroupList {
  vaults: GroupVault[];
  invites: { groupId: string; name: string; fromNpub: string | null }[];
  /** Group ids whose account is no longer on this device: leftovers to clear. */
  gone: string[];
}

/** A vault still being set up, for its card on the home screen. */
export interface GroupSetupTile {
  groupId: string;
  name: string;
  creator: boolean;
  stage: "inviting" | "keys" | "abandoned";
  people: number;
  keysIn: number;
  total: number;
  /** Our key isn't in yet. */
  needsMe: boolean;
}

/** What a finished group vault is waiting on, for its badges. */
export interface GroupVaultBadge {
  account: string;
  groupId: string;
  /** Payments waiting for our signature. */
  needsMe: number;
  /** Chat messages not read here yet. */
  unread: number;
  /** Payments the group has sent so far. */
  sent?: number;
}

export interface GroupSummary {
  setups: GroupSetupTile[];
  vaults: GroupVaultBadge[];
}

export interface GroupSigner {
  pubkey: string;
  name: string;
  me: boolean;
  state: "signed" | "declined" | "waiting";
  /** What they said when declining. */
  note: string;
}

/** A payment from a group vault, as this phone sees it. */
export interface GroupSpend {
  id: string;
  account: string;
  mine: boolean;
  proposer: string;
  note: string;
  createdAt: number;
  amountSat: number;
  feeSat: number;
  to: string;
  /** Every verified signature so far, combined. */
  psbt: string;
  signers: GroupSigner[];
  signed: number;
  needed: number;
  ready: boolean;
  cancelled: boolean;
  txid: string | null;
  needsMe: boolean;
  /** We hold another key that hasn't signed (an inheritance vault's owner: phone signed, hardware wallet not). */
  canSignMore?: boolean;
  /** Enough people declined that it can't reach its quorum. */
  stuck: boolean;
  /** The payment as a paused plan, for sending once it's signed. */
  execution: Execution;
}

export interface GroupChatItem {
  id: string;
  at: number;
  kind: "text" | "event";
  from: string;
  name: string;
  mine: boolean;
  text: string;
  spend: string | null;
  tone: "plain" | "good" | "warn" | "sent";
}

export interface GroupChat {
  groupId: string;
  name: string;
  account: string | null;
  people: { pubkey: string; name: string; me: boolean }[];
  items: GroupChatItem[];
}

/** Linking a new device: the QR it shows. */
export interface LinkOffer {
  qr: string;
  expiresAt: number;
}

/** New device, while linking. */
export type LinkStatus =
  | { state: "waiting" }
  | { state: "code"; code: string; from: string }
  | { state: "ready"; from: string }
  | { state: "expired" };

/** A phone or computer linked to this wallet. */
export interface LinkedDevice {
  id: string;
  name: string;
  kind: "phone" | "desktop" | string;
  seenAt: number | null;
  thisDevice: boolean;
  /** Its Tor when it last synced. Missing: a version that doesn't say (before 0.1.90). */
  tor?: "on" | "off" | "failed" | null;
}

export interface SyncStatus {
  devices: LinkedDevice[];
  lastSyncAt: number | null;
}

/** `both`: merge; `sendMine`: this device's setup replaces the others'; `takeTheirs`: the reverse. */
export type SyncDirection = "both" | "sendMine" | "takeTheirs";

// --- Spend: Bitrefill and saved gift cards ---------------------------------

/** A past purchase in the Bitrefill account: what and when, not the card itself. */
export interface PastOrder {
  invoiceId: string;
  name: string;
  value?: string | null;
  currency?: string | null;
  /** Unix seconds; 0 when unknown. */
  at: number;
  /** How many cards it held. */
  cards: number;
  /** Its cards are already in My cards. */
  here: boolean;
}

/** A gift card order that's been asked for and isn't a card yet. */
export interface SpendOrder {
  invoiceId: string;
  productId: string;
  name: string;
  value: string;
  currency: string;
  /** The Lightning invoice that pays for it. */
  bolt11: string;
  createdAt: number;
  /** Unix seconds the price lock runs out. */
  expiresAt: number;
  state: "waiting" | "paid" | "onHold" | "failed";
}

export interface SpendView {
  /** Signed in to Bitrefill on this device. */
  signedIn: boolean;
  orders: SpendOrder[];
}

export interface GiftProduct {
  id: string;
  name: string;
  currency: string;
  inStock: boolean;
  categories: string[];
}

export interface GiftSearch {
  products: GiftProduct[];
  categories: { id: string; count: number }[];
  found: number;
  page: number;
  perPage: number;
}

export interface GiftSearchQuery {
  query: string;
  /** Two letters, e.g. `CA`. */
  country: string;
  category?: string | null;
  page?: number | null;
}

export interface GiftPackage {
  value: string;
  currency: string;
  priceSat: number | null;
}

export interface GiftDetails {
  id: string;
  name: string;
  currency: string;
  country: string;
  inStock: boolean;
  subtitle: string;
  packages: GiftPackage[];
  /** Any amount in this range can be bought, not only the packages. */
  range: { min: number; max: number; step: number } | null;
  instructions: string;
  terms: string;
  buyable: boolean;
  /** Why it can't be bought in the wallet, when it can't. */
  blocked: string | null;
}

/** A saved gift card. */
export interface GiftCard {
  id: string;
  source: "bitrefill" | "manual";
  orderId?: string;
  invoiceId?: string;
  productId?: string;
  name: string;
  value?: string;
  currency?: string;
  code?: string;
  pin?: string;
  link?: string;
  instructions?: string;
  /** The barcode read from the shop's page, when one has been added. */
  barcode?: { kind: string; text: string } | null;
  extra?: Record<string, string>;
  addedAt: number;
  archived: boolean;
}

export interface GiftCardEdit {
  /** Leave out for a new card typed in by hand. */
  id?: string;
  name: string;
  value?: string;
  currency?: string;
  code?: string;
  pin?: string;
  link?: string;
}

export interface OrderCheck {
  /** The order, while it's still under way. */
  order: SpendOrder | null;
  /** Cards it turned into, now saved. */
  cards: GiftCard[];
  progress: "waiting" | "paid" | "delivered" | "onHold" | "failed";
}

// Freedomia: a reloadable Visa card topped up with bitcoin (Spend screen).

/** One card, as kept on this device. Never more of its number than the last four digits. */
export interface FreedomiaCard {
  id: string;
  last4?: string | null;
  /** The name it was given on Freedomia, if any. */
  alias?: string | null;
  /** Its Lightning address: paying it tops the card up. */
  address?: string | null;
  active: boolean;
  /** US dollars, as of the last refresh. */
  balance?: number | null;
}

export interface FreedomiaView {
  /** Freedomia accepted the sign-in the last time it was asked. */
  signedIn: boolean;
  cards: FreedomiaCard[];
  /** Every card's balance added up, in US dollars. */
  total: number | null;
  /** When the balances were last read (Unix seconds; 0: never). */
  updatedAt: number;
}

// Bitcoin Well: buying and selling by Interac e-Transfer (Buy/Sell screen).

/** What's kept on this device for Bitcoin Well. Nothing here comes from Bitcoin Well itself. */
export interface BitcoinWellView {
  /** A welltag has been saved: selling is set up. (Buying needs no set-up.) */
  setUp: boolean;
  welltag: string;
  /** The Lightning address that sells whatever is paid to it. */
  sellAddress: string | null;
  /** The Lightning address the user said Bitcoin Well sends e-Transfer buys to. Their word: the wallet can't check it. */
  buysTo: string | null;
  /** The name of the banking app picked on this phone. */
  bankApp: string | null;
  /** The bitcoin address the user said Bitcoin Well sends buys to, and the account it belongs to. */
  buysAddress: { address: string; account: string } | null;
  /** The on-chain sell address. */
  sell: WellSaved | null;
  /** Bill payees, in the order they were added. */
  payees: WellSaved[];
}

/**
 * A saved Bitcoin Well address: a bill payee's, or the sell address (id `sell`).
 * `standing`: "confirmed" is the address this device last confirmed and can be
 * paid; "new" arrived from a linked device and must be confirmed here first;
 * "changed" is not the one confirmed here, and paying stops.
 */
export interface WellSaved {
  id: string;
  name: string;
  biller: string;
  address: string;
  standing: "confirmed" | "new" | "changed";
  confirmed: { address: string; at: number } | null;
  changedAt: number;
  lastPaid: number | null;
  payments: number;
}

/** A payment this device sent to a payee. */
export interface WellBillPayment {
  payee: string;
  address: string;
  at: number;
  sats: number;
  /** In hundredths, at the wallet's own price when sent. */
  fiatCents: number | null;
  currency: string;
  account: string;
  accountName: string;
  /** The wallet's id for the payment, when known. */
  payment: string | null;
  /** In hundredths, in every currency the wallet priced when it was sent, by code. */
  fiat?: Record<string, number>;
  /** The same for a currency not recorded then: from the price at that time, looked up later. Shown as "about". */
  fiatAbout?: Record<string, number>;
}

/** An app on the phone that can be opened (for picking the banking app). */
export interface PhoneApp {
  package: string;
  label: string;
}

// Hodl Hodl: buying from another person, coins held in escrow (Buy/Sell screen).

/** What's kept on this device for Hodl Hodl. */
export interface HodlView {
  connected: boolean;
  login: string | null;
  /** A fresh address can be sent with each trade. */
  hasSignatureKey: boolean;
  /** The account bought coins go to. */
  account: string | null;
  /** The currency last looked at. */
  currency: string | null;
  /** A passkey or a confirmed recovery phrase restores this wallet. */
  backupOk: boolean;
  /** Where the keys are made, and Hodl Hodl's own site. */
  keysPage: string;
  site: string;
}

export interface HodlTrader {
  login: string;
  online: "online" | "recently_online" | "offline" | string;
  /** A share of 1 (0.99 is 99%); null before a first rating. */
  rating: number | null;
  trades: number;
  verified: boolean;
  strongHodler: boolean;
  averagePaymentMinutes: number | null;
  averageReleaseMinutes: number | null;
  daysSinceLastTrade: number | null;
  /** How many traders have blocked them. */
  blockedBy: number;
  country: string | null;
  /** Their page on Hodl Hodl. */
  url: string | null;
}

/** One way a seller takes payment. The instruction's text only comes with a trade. */
export interface HodlInstruction {
  id: string;
  version: string;
  methodId: string;
  method: string;
  kind: string;
}

/** A kind of payment a buyer pays by (on a buyer's offer). */
export interface HodlMethod {
  id: string;
  name: string;
  kind: string;
}

/** One of the user's own saved payment details on Hodl Hodl: what a buyer is shown to pay them by. */
export interface HodlMyInstruction {
  id: string;
  version: string;
  methodId: string;
  name: string;
  details: string;
}

/** What a seller sends to lock the coins: the escrow's address and how much is still due. */
export interface HodlLock {
  address: string;
  sats: number;
  /** `bitcoin:<address>?amount=<btc>`, for the pay sheet. */
  request: string;
}

/** A payout out of the escrow, checked, as shown before the payment password is asked for. */
export interface HodlPayout {
  /** To the buyer, or back to the seller. */
  kind: "release" | "refund";
  address: string;
  sats: number;
  /** Hodl Hodl's fee, and the miners'. */
  otherSat: number;
  feeSat: number;
  totalSat: number;
}

/** An offer: someone selling bitcoin (`side` "sell": you can buy) or buying it (`side` "buy": you can sell to them). */
export interface HodlOffer {
  id: string;
  side: "sell" | "buy";
  version: string;
  currency: string;
  /** The currency's price for one bitcoin. */
  price: number;
  /** Over (or under) the market, in percent, when the offer follows an exchange. */
  premiumPercent: number | null;
  rateSource: string | null;
  min: number;
  max: number;
  firstTradeLimit: number | null;
  title: string | null;
  description: string | null;
  paymentWindowMinutes: number;
  confirmations: number;
  workingNow: boolean;
  experiencedOnly: boolean;
  country: string | null;
  /** Hodl Hodl's fee for this user, as a share; only on one offer read while connected. */
  feeRate: number | null;
  /** A seller's ways to be paid (sell offers). */
  instructions: HodlInstruction[];
  /** The kinds of payment a buyer pays by (buy offers). */
  methods: HodlMethod[];
  trader: HodlTrader;
}

/** A trade, with what the wallet checked about it. */
export interface HodlTrade {
  id: string;
  role: "buyer" | "seller" | string;
  status: "pending" | "depositing" | "in_progress" | "paid" | "completed" | "canceled" | "disputed" | "resolved" | string;
  canceledStatus: string | null;
  disputeStatus: string | null;
  signerMode: string | null;
  pendingRelease: string | null;
  canBeCanceled: boolean;
  /** The money, as Hodl Hodl writes it ("500.00"). */
  value: string;
  currency: string;
  price: number | null;
  volumeSat: number;
  /** What reaches the buyer after fees. */
  toBuyerSat: number | null;
  exchangeFeeSat: number | null;
  networkFeeSat: number | null;
  /** Where the coins go when released. */
  releaseAddress: string | null;
  confirmationsNeeded: number;
  paymentWindowMinutes: number;
  paymentSecondsLeft: number | null;
  depositSecondsLeft: number | null;
  paymentMethod: string | null;
  /** The seller's own words on how to pay. */
  paymentDetails: string | null;
  createdAt: string | null;
  counterparty: HodlTrader;
  escrow: {
    address: string | null;
    witnessScript: string | null;
    index: number | null;
    youConfirmed: boolean;
    counterpartyConfirmed: boolean;
    confirmations: number;
    depositedSat: number;
    releasedSat: number;
    depositTxid: string | null;
    releaseTxid: string | null;
  };
  /** true: a 2-of-3 whose address is its script's. false: it isn't (see `escrowNote`). null: no escrow yet. */
  escrowOk: boolean | null;
  escrowNote: string | null;
  /** true: the coins go to the address this wallet gave. false: Hodl Hodl shows another. null: none was given. */
  addressOurs: boolean | null;
  /** The account that address belongs to. */
  account: string | null;
  /** true: one of the escrow's three keys is this account's own. false: none is. null: can't tell yet. A seller only locks coins on true. */
  keyOurs: boolean | null;
}

export interface HodlMessage {
  text: string;
  author: string;
  fromAdmin: boolean;
  sentAt: string;
}


export type BtcKind = "food" | "groceries" | "shops" | "services" | "atm" | "stay";

export interface BtcMapStatus {
  /** How many places are saved on this device (0: not downloaded yet). */
  places: number;
  /** When the list was last brought up to date (Unix seconds). */
  syncedAt: number;
}

/** A place with how far it is, and in which direction, from the point asked about. */
export interface BtcPlace {
  id: number;
  name: string;
  icon: string;
  kind: BtcKind;
  lat: number;
  lon: number;
  distanceM: number;
  /** Degrees clockwise from north. */
  bearing: number;
  /** The day someone last confirmed it takes bitcoin (`2025-12-04`). */
  verified: string | null;
  /** Confirmed within the last year. */
  fresh: boolean;
}

export interface BtcNearby {
  /** How many of the kind asked for are within the distance. */
  total: number;
  /** How many of every kind are within the distance. */
  kinds: Partial<Record<BtcKind, number>>;
  /** The closest ones, closest first. */
  places: BtcPlace[];
}

export interface BtcPlaceDetails {
  id: number;
  name: string;
  icon: string;
  kind: BtcKind;
  lat: number;
  lon: number;
  address: string | null;
  /** Opening hours as OpenStreetMap writes them. */
  hours: string | null;
  phone: string | null;
  website: string | null;
  description: string | null;
  verified: string | null;
  fresh: boolean;
  /** The place needs its own app to pay. */
  needsApp: string | null;
  lightning: boolean;
  onchain: boolean;
  contactless: boolean;
}

/** Where Tor stands on this device. */
export interface TorStatus {
  /** Is Tor in this build of the app at all? */
  available: boolean;
  state: "off" | "starting" | "ready" | "failed";
  /** How far connecting has got, 0 to 100. */
  progress: number;
  port: number | null;
  error: string | null;
  /** Are the wallet's connections going through Tor right now? Decided at unlock, so it can lag the setting. */
  inUse: boolean;
}

/** What the Tor Project's own check says about a request sent the way the wallet's connections go. */
export interface TorCheck {
  isTor: boolean;
  /** The address it arrived from: a Tor exit when `isTor`, otherwise yours. */
  ip: string;
}

/** A public server that can be picked by name. */
export interface PublicServer {
  name: string;
  url: string;
  /** It answered through Tor when last checked. */
  tor: boolean;
  /** An onion address: only with Tor on. */
  onion: boolean;
}

// ── RoboSats ────────────────────────────────────────────────────────────────

/** Where RoboSats' private connection stands. */
export interface RoboTor {
  state: "off" | "starting" | "ready" | "failed";
  /** 0 to 100. */
  progress: number;
  error: string | null;
}

/** One trade or offer of this wallet's, for the tile and the list. */
export interface RoboBrief {
  key: string;
  coordinator: string;
  /** This wallet posted the offer. */
  maker: boolean;
  selling: boolean;
  currency: string;
  amount: number | null;
  low: number | null;
  high: number | null;
  sats: number;
  peer: string;
  status: number;
  started: number;
  ended: number | null;
  open: boolean;
}

export interface RoboView {
  trades: RoboBrief[];
  open: number;
  currency: string | null;
  tor: RoboTor;
}

/** Someone's public offer. `kind` 0: they are buying bitcoin; 1: selling. */
export interface RoboOffer {
  alias: string;
  coordinator: string;
  /** The taker's fee as a share of the trade (0.00175 is 0.175%). */
  takerFee: number;
  id: number;
  kind: number;
  currency: number;
  amount: number | null;
  hasRange: boolean;
  minAmount: number | null;
  maxAmount: number | null;
  paymentMethod: string;
  /** Percent over the market price. */
  premium: number;
  /** Fiat for one bitcoin. */
  price: number;
  satoshisNow: number;
  makerNick: string;
  makerStatus: string;
  /** Percent. */
  bondSize: number;
  /** Seconds to finish once taken. */
  escrowDuration: number;
  expiresAt: string;
}

export interface RoboOffers {
  offers: RoboOffer[];
  answered: string[];
  silent: string[];
}

/** A trade as its coordinator describes it. */
export interface RoboOrder {
  id: number;
  status: number;
  kind: number;
  currency: number;
  amount: number | null;
  hasRange: boolean;
  minAmount: number | null;
  maxAmount: number | null;
  paymentMethod: string;
  premium: number;
  priceNow: number | null;
  satoshisNow: number;
  expiresAt: string;
  escrowDuration: number;
  bondSize: number;
  isMaker: boolean;
  isTaker: boolean;
  isBuyer: boolean;
  isSeller: boolean;
  makerNick: string;
  takerNick: string;
  statusMessage: string;
  makerLocked: boolean;
  takerLocked: boolean;
  escrowLocked: boolean;
  isFiatSent: boolean;
  pendingCancel: boolean;
  askedForCancel: boolean;
  statementSubmitted: boolean;
  tradeSatoshis: number;
  bondInvoice: string;
  bondSatoshis: number;
  escrowInvoice: string;
  escrowSatoshis: number;
  invoiceAmount: number;
  failureReason: string;
  expiryMessage: string;
  tradeFeePercent: number;
  numSatoshis: number;
  sentSatoshis: number;
}

export interface RoboTrade {
  brief: RoboBrief;
  alias: string;
  order: RoboOrder;
  /** When the bond's invoice was handed to the pay sheet (unix seconds). */
  bondAt: number | null;
  escrowAt: number | null;
  /** Buying: what lands in Spending. */
  payoutSats: number;
  routingPpm: number;
  alert: boolean;
  /** Finished, and its robot is gone. */
  retired: boolean;
  /** When the coordinator was last heard about this trade (unix seconds). */
  checkedAt?: number | null;
  /** The wallet is looking more often for a moment, after something the person did. */
  quick?: boolean;
}

export interface RoboOfferForm {
  selling: boolean;
  currency: string;
  low: number;
  high: number;
  method: string;
  premium: number;
  hours: number;
  alert: boolean;
}

export interface RoboQuote {
  alias: string;
  coordinator: string;
  price: number;
  min: number;
  max: number;
  bondPercent: number;
  bondSats: number;
  satsLow: number;
  satsHigh: number;
  escrowHours: number;
}

export interface RoboChatMessage {
  id: string;
  at: number;
  mine: boolean;
  text: string;
}

export interface RoboChat {
  messages: RoboChatMessage[];
  peer: string;
  peerHere: boolean;
}

/** A payment from Spending that RoboSats only holds. */
export interface RoboHold {
  sats: number;
  from: number;
  until: number;
  kind: "bond" | "escrow";
  open: boolean;
}
