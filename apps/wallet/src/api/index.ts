import type {
  InheritView,
  InheritRole,
  ClaimQuote,
  InstalledModule,
  PrivateView,
  LinkOffer,
  LinkStatus,
  SyncStatus,
  PrivateQuote,
  LedgerState,
  ConnectionTest,
  NodeList,
  PosSettings,
  SilentView,
  LiquidView,
  SwapEstimate,
  ChainStatus,
  SyncDirection,
  AccountInfo,
  BitboxEvent,
  JadeEvent,
  BumpAction,
  ConnectInfo,
  DescriptorPreview,
  SendQuote,
  FoundAccount,
  Utxo,
  LabelKind,
  SpendOptions,
  TxDetails,
  DetailRow,
  ReceiveQuote,
  Execution,
  FeeRates,
  FeePriority,
  Layout,
  LightningAddress,
  Deposit,
  SpendingHealth,
  MintContact,
  EcashMint,
  RecoveryQuote,
  ClaimResult,
  Method,
  NewAccount,
  Parsed,
  Payment,
  Plan,
  Prepared,
  ReceiveTarget,
  Settings,
  SpendStyle,
  WalletStatus,
  BackupStatus,
  BackupTest,
  BackupTestMethod,
  RestoreResult,
  Prefs,
  BiometricStatus,
  AlertsStatus,
  Arrival,
  NostrIdentity,
  GroupJoinFound,
  GroupView,
  GroupJoiner,
  GroupList,
  GroupSummary,
  GroupSpend,
  GroupChat,
  InviteFilter,
  NwcConnection,
  NwcNew,
  SpendView,
  BtcKind,
  BtcMapStatus,
  FreedomiaView,
  BitcoinWellView,
  WellBillPayment,
  HodlMessage,
  HodlOffer,
  HodlMyInstruction,
  HodlLock,
  HodlPayout,
  HodlTrade,
  HodlView,
  RoboChat,
  RoboHold,
  RoboOfferForm,
  RoboOffers,
  RoboQuote,
  RoboTor,
  RoboTrade,
  RoboView,
  PhoneApp,
  BtcNearby,
  BtcPlaceDetails,
  SpendOrder,
  GiftSearch,
  GiftSearchQuery,
  GiftDetails,
  GiftCard, PastOrder,
  GiftCardEdit,
  OrderCheck,
  VaultKey,
  NewVault,
  VaultImportPreview,
  VaultImport,
  VaultDetails,
  VaultExportFormat,
  ExportFile,
  VaultSignatures,
  Proposal,
} from "./types";

/**
 * Everything the UI can ask of the wallet. In the native app this is backed
 * by Tauri commands into the Rust core; in a plain browser (design preview)
 * it falls back to an in-memory mock with fake sats.
 */
export interface WalletApi {
  readonly isMock: boolean;
  status(): Promise<WalletStatus>;
  createWallet(passcode: string, words: 12 | 24): Promise<string>;
  restoreWallet(phrase: string, passcode: string): Promise<void>;
  unlock(passcode: string): Promise<void>;
  lock(): Promise<void>;
  /** Also works for passkey wallets (their phrase is derived from the passkey). */
  revealPhrase(passcode: string): Promise<string>;

  /** Fingerprint / face unlock: sensor, enrolment and whether it's on. Never prompts, never rejects. */
  biometricStatus(): Promise<BiometricStatus>;
  /**
   * Turn on fingerprint / face unlock: checks the passcode (wallet stays as it is), then shows the
   * "Turn on … unlock" prompt and saves the passcode behind it. Rejects with a `BiometricError`.
   */
  enableBiometric(passcode: string): Promise<BiometricStatus>;
  /** Turn it off: deletes the saved passcode and its key (also clears `invalidated`). */
  disableBiometric(): Promise<BiometricStatus>;
  /**
   * Lock screen: shows the "Unlock Sessions Wallet" prompt ("Use passcode" to back out) and unlocks like
   * `unlock(passcode)`. Rejects with a `BiometricError`; see `BiometricErrorCode` for what to do with each.
   */
  unlockBiometric(): Promise<void>;

  /** Whether this device can make passkeys (Android 9+). Desktop and iOS: false for now. */
  passkeySupported(): Promise<boolean>;
  /**
   * Basic setup: make a passkey and a wallet whose seed comes from it (no phrase to write down). The passcode
   * still unlocks the app day to day. Rejects with a plain message if the passkey manager can't do it
   * ("Your passkey manager doesn't support passkey wallets yet; use a recovery phrase"), or the user cancels.
   */
  createPasskeyWallet(passcode: string): Promise<void>;
  /**
   * Sign in with a passkey on a new phone: brings back its wallet (a passkey wallet, or a phrase backed up with
   * that passkey) and the wallet's state. Rejects if the backup servers can't be reached (nothing is created).
   */
  restoreWithPasskey(passcode: string): Promise<RestoreResult>;
  /** Call right after `restoreWallet`: finds the wallet's state backup and applies it (accounts, labels, layout…). Never rejects. */
  restoreState(): Promise<RestoreResult>;
  /** Back up this phrase wallet's recovery phrase with a new passkey too (Advanced "both", or later in Settings). */
  enablePasskeyBackup(): Promise<BackupStatus>;
  /**
   * 0.1.110 only: make a new passkey, at the app's current passkey address, for the wallet as it is (any wallet
   * whose `BackupStatus.passkeyRenew` is true, passkey wallets included). Nothing else about the wallet changes.
   */
  renewPasskeyBackup(): Promise<BackupStatus>;
  /** Stop backing up the phrase with a passkey (phrase wallets only). Replace = this, then enablePasskeyBackup. */
  disablePasskeyBackup(): Promise<BackupStatus>;
  backupStatus(): Promise<BackupStatus>;
  /** Back up the state now and wait for the result. */
  backupNow(): Promise<BackupStatus>;
  /** The user confirmed they wrote the recovery phrase down. */
  setPhraseBackedUp(done: boolean): Promise<BackupStatus>;
  /**
   * "Test my backup": checks, changing nothing, that the passkey / typed phrase / online backup would restore this
   * wallet (see `BackupTestMethod`). Unlocked only. Resolves even when the test fails (`ok: false`, `message` says
   * why); rejects with a `BackupTestError` when it couldn't run (`cancelled` passkey prompt: say nothing).
   * A pass updates `BackupStatus.lastTestedAt` (and emits `backup://status`).
   */
  testBackup(method: BackupTestMethod, phrase?: string): Promise<BackupTest>;
  /** `backup://status` events. Returns an unsubscribe. */
  onBackupStatus(cb: (s: BackupStatus) => void): Promise<() => void>;
  /** `backup://restored`: the app restored the wallet's state on its own (a retry after being offline). Reload everything. */
  onStateRestored(cb: (r: RestoreResult) => void): Promise<() => void>;
  /** UI preferences, kept with the wallet (and in its backup) instead of localStorage. Unlocked only. */
  prefs(): Promise<Prefs>;
  savePrefs(prefs: Prefs): Promise<void>;

  accounts(): Promise<AccountInfo[]>;
  /**
   * Private accounts (hardware and watch-only, behind a PIN of their own).
   * Entering a PIN never fails for being "wrong": a PIN that protects
   * nothing opens an empty set, as in a wallet without private accounts.
   */
  privateOpen(pin: string): Promise<PrivateView>;
  privateClose(): Promise<void>;
  privateView(): Promise<PrivateView>;
  /** Is this the PIN that's open? (Typed again before a new PIN's first account.) */
  privateConfirm(pin: string): Promise<boolean>;
  privateActivity(limit: number): Promise<Payment[]>;
  /** Save the layout of the private accounts' screen. */
  privateSaveModules(modules: InstalledModule[]): Promise<void>;
  /** Move a hardware or watch-only account into the open private accounts. Returns its new id. */
  makeAccountPrivate(id: string): Promise<string>;
  /** Make a private account an ordinary one again. Returns its new id. */
  makeAccountPublic(id: string): Promise<string>;
  addAccount(spec: NewAccount): Promise<AccountInfo>;
  /** Only empty accounts can be removed. */
  removeAccount(id: string): Promise<void>;
  /** Hot on-chain accounts only. */
  payjoinReceive(account: string): Promise<boolean>;
  setPayjoinReceive(account: string, enabled: boolean): Promise<void>;
  /** Where Tor stands on this device. It is started and stopped at unlock, from the wallet's setting. */
  torStatus(): Promise<import("./types").TorStatus>;
  /** Ask the Tor Project's check page, through the wallet's own route, whether traffic arrives through Tor. */
  torCheck(): Promise<import("./types").TorCheck>;
  /** Group vaults are stopped until the app restarts, because Tor was switched after they started. */
  groupTorRestart(): Promise<boolean>;
  /** The public servers that can be picked by name (pass one's `url` to `useNode`). */
  publicServers(): Promise<import("./types").PublicServer[]>;
  /** Coins in an on-chain account (advanced: coin control). */
  listUtxos(account: string): Promise<Utxo[]>;
  /** Label an address, transaction or coin; null removes it. */
  setLabel(account: string, kind: LabelKind, reference: string, label: string | null): Promise<void>;
  /** Label the next payment into an account (typed beside a request that isn't an on-chain address). Only this device sees it; null clears it. */
  labelNext(account: string, label: string | null, amountSat: number | null): Promise<void>;
  /** The on-chain transaction behind a Spending payment that went to or came from the chain; null when there is none (yet). */
  paymentTxid(account: string, payment: string): Promise<string | null>;
  /** Frozen coins are never picked automatically. */
  setFrozen(account: string, outpoint: string, frozen: boolean): Promise<void>;
  /** Rename (label) an account. */
  renameAccount(id: string, name: string): Promise<AccountInfo>;
  /** Hot on-chain accounts from this seed that have history but aren't added. */
  discoverHotAccounts(): Promise<FoundAccount[]>;
  /** Which of these descriptors (e.g. accounts 1…n from a hardware wallet) have history. */
  scanDescriptors(descriptors: string[]): Promise<FoundAccount[]>;
  /** Jade QR unlock: CBOR of Jade's `jade-pin` QR in, CBOR of the reply QR out (relayed via Jade's PIN server). */
  jadeQrPin(request: Uint8Array): Promise<Uint8Array>;
  /** Sessions Signer: the unlock code for signer number `signer` (0 is the first), as the text of the QR it scans. */
  signerUnlockCode(signer: number): Promise<string>;
  /** Sync one account now (the Receive screen polls this while it waits). */
  syncAccount(id: string): Promise<void>;
  /** Quick check for a payment to a receive target (its `watchId`); true when something new arrived. */
  checkIncoming(account: string, watchId: string): Promise<boolean>;
  /** The Receive screen shows this on-chain address: watch it for payments (pushed over the chain server's websocket when it's a mempool server; no-op otherwise). Rejects if the address isn't the account's. */
  watchAddress(account: string, address: string): Promise<void>;
  /** On-chain transaction details; null for other rails. */
  txDetails(account: string, txid: string): Promise<TxDetails | null>;
  /** Speed up (RBF or CPFP) or cancel (RBF back to ourselves) an unconfirmed transaction. */
  prepareBump(account: string, txid: string, action: BumpAction, fee: FeePriority): Promise<SendQuote>;
  /** Send a prepared quote from an account that signs on this device. */
  confirmQuote(quote: SendQuote): Promise<Payment>;
  /** Technical details (descriptor, xpub, fingerprint…) for an account. */
  accountDetails(id: string): Promise<DetailRow[]>;
  /** Limits and fees when receiving with `method` needs a swap into this account; null when it doesn't. */
  receiveQuote(into: string, method: Method, amountSat: number | null): Promise<ReceiveQuote | null>;
  /** Check a hardware wallet export before adding it. */
  inspectDescriptor(descriptor: string): Promise<DescriptorPreview>;
  /** "Connect to spend": what to ask a device for, for this watch-only account. */
  connectInfo(id: string): Promise<ConnectInfo>;
  /** Is the device's export this watch-only account? false: a different wallet. Changes nothing. */
  connectCheck(id: string, descriptor: string, device: string): Promise<boolean>;
  /** Turn the watch-only account into a hardware account of this device, in place. */
  connectHardware(id: string, descriptor: string, device: string): Promise<AccountInfo>;
  /** Trezor Connect signTransaction params for an unsigned PSBT. */
  trezorSignRequest(psbt: string): Promise<Record<string, unknown>>;
  /** Fold a Trezor-signed raw transaction back into the PSBT. */
  trezorMerge(psbt: string, signedTx: string): Promise<string>;
  /** BitBox02 over USB: one descriptor per account number, `wpkh([fp/84h/0h/{n}h]xpub…/<0;1>/*)` (`tr`/86h for Taproot). Unlocks and pairs first if needed. */
  bitboxDescriptors(script: "wpkh" | "tr", accounts: number[]): Promise<string[]>;
  /** Sign an unsigned PSBT (base64) on a BitBox02 over USB; returns the signed PSBT for `resume`. */
  /** `account`: a multisig vault (registers it on the device first if needed; partial signing is fine). */
  bitboxSign(psbt: string, account?: string): Promise<string>;
  /** Show receive address `index` of a BitBox02 account on the device (checked against ours); returns it. */
  bitboxShowAddress(account: string, index: number): Promise<string>;
  /** Which receive index `address` is, for a single-sig hardware account (to show it on the device). */
  hardwareAddressIndex(account: string, address: string): Promise<number>;
  /** BitBox02 progress (status, pairing code, paired). Returns an unsubscribe. */
  onBitbox(cb: (e: BitboxEvent) => void): Promise<() => void>;
  /** Ledger (USB or Bluetooth): descriptors for these account numbers. */
  ledgerDescriptors(script: "wpkh" | "tr", accounts: number[]): Promise<string[]>;
  /** Sign on the Ledger; returns the PSBT with its signatures. */
  ledgerSign(psbt: string, account?: string): Promise<string>;
  /** Show receive address `index` on the Ledger (checked against the wallet's). */
  ledgerShowAddress(account: string, index: number): Promise<string>;
  ledgerCancel(): Promise<void>;
  onLedger(cb: (state: LedgerState) => void): Promise<() => void>;
  /** Jade over Bluetooth: one descriptor per account number, `wpkh([fp/84h/0h/{n}h]xpub…/<0;1>/*)` (`tr`/86h for Taproot, firmware 1.0.34+). Connects and unlocks first if needed. */
  jadeDescriptors(script: "wpkh" | "tr", accounts: number[]): Promise<string[]>;
  /** Sign an unsigned PSBT (base64) on Jade over Bluetooth; returns the signed PSBT for `resume`. */
  jadeSign(psbt: string, account?: string): Promise<string>;
  /** Show receive address `index` of a hardware account on Jade over Bluetooth (checked against ours); returns it. */
  jadeShowAddress(account: string, index: number): Promise<string>;
  /** Jade Bluetooth progress (scanning, connecting, unlock, confirm, connected). Returns an unsubscribe. */
  onJade(cb: (e: JadeEvent) => void): Promise<() => void>;
  /** Our own cosigner key to share when setting up a multisig. */
  cosignerKey(): Promise<string>;
  /** `full`: the person asked, so on-chain accounts check everything now. */
  sync(full?: boolean): Promise<void>;
  activity(limit: number): Promise<Payment[]>;

  parse(input: string): Promise<Parsed>;
  planPayment(input: string, amountSat: number | null, from: string | null): Promise<Plan>;
  planMove(from: string, to: string, amountSat: number): Promise<Plan>;
  /** Price the first step; nothing moves yet. */
  prepare(plan: Plan, fee: FeePriority, style?: SpendStyle, spend?: SpendOptions): Promise<Prepared>;
  confirm(prepared: Prepared, fee: FeePriority): Promise<Execution>;
  resume(paused: Execution, signedPsbt: string, fee: FeePriority): Promise<Execution>;

  receive(into: string, method: Method, amountSat: number | null, description: string | null): Promise<ReceiveTarget>;
  redeem(token: string, into: string | null): Promise<Payment>;
  createToken(from: string, amountSat: number, memo: string | null): Promise<Payment>;

  layout(): Promise<Layout>;
  saveLayout(layout: Layout): Promise<void>;
  btcPrice(currency: string): Promise<number | null>;
  /** What a bitcoin cost at a past moment (unix seconds), or null when that can't be had. One request: keep the answer. */
  btcPriceAt(currency: string, at: number): Promise<number | null>;
  feeRates(): Promise<FeeRates>;
  settings(): Promise<Settings>;
  /** Applied the next time the wallet unlocks. */
  saveSettings(s: Settings): Promise<void>;
  /** Accounts that couldn't open at unlock, with the reason. */
  unavailableAccounts(): Promise<{ id: string; name?: string | null; reason: string }[]>;

  lightningAddress(account: string): Promise<LightningAddress | null>;
  lightningAddressAvailable(account: string, username: string): Promise<boolean>;
  registerLightningAddress(account: string, username: string): Promise<LightningAddress>;
  /** On-chain deposits to a Spending account not yet in its balance (usually none). */
  spendingDeposits(account: string): Promise<Deposit[]>;
  /** Spending: last sync, its error, funds waiting to be recovered. */
  spendingHealth(account: string): Promise<SpendingHealth>;
  /** Ecash: collect a paid quote by ID (made on another device or before a reinstall). Returns sats. */
  claimEcashQuote(account: string, quoteId: string): Promise<number>;
  /** Ecash: find ecash this phrase owns that this device doesn't show. Returns sats found. */
  checkEcashMint(account: string): Promise<number>;
  /** Ecash accounts and whether their mint answered lately (no requests made). */
  ecashContact(): Promise<Record<string, MintContact>>;
  /** Every ecash account, switched-off ones included. Reads this device only. */
  ecashMints(): Promise<EcashMint[]>;
  /** Add a mint to an ecash wallet, as its last fallback. Asks the mint for its info once. */
  ecashAddMint(wallet: string, mintUrl: string): Promise<string>;
  /** Take an empty mint out of its wallet. The synced preferences change: reload them after. */
  ecashRemoveMint(mint: string): Promise<void>;
  /** Move what a fallback mint holds to its wallet's main mint over Lightning. Sats sent. */
  ecashMoveToMain(mint: string): Promise<number>;
  /** Price recovering Spending's recoverable funds to an on-chain address. */
  prepareSpendingRecovery(account: string, address: string, feeRateSatVb: number): Promise<RecoveryQuote>;
  /** Recover what was priced; returns the txids. */
  recoverSpending(account: string): Promise<string[]>;
  /**
   * Claim a deposit, paying up to `maxFeeSat` from it. `instant`: claim before
   * it has its confirmations, for `instantFeeSat` (pass at least that); without
   * it a deposit short of confirmations is refused with an error.
   */
  claimDeposit(account: string, txid: string, vout: number, maxFeeSat: number, instant?: boolean): Promise<ClaimResult>;
  /** Send a deposit back to an on-chain address instead (needs its confirmations). Returns the refund txid. */
  refundDeposit(account: string, txid: string, vout: number, address: string, feeRateSatVb: number): Promise<string>;
  /** Called when an account changes (payment in or out). Returns an unsubscribe. */
  onChange(cb: () => void): Promise<() => void>;
  /** Multisig: this phone's key for a new vault (next unused BIP48 account). */
  vaultPhoneKey(): Promise<VaultKey>;
  /** A cosigner key from a scanned / pasted / opened export (`[fp/48h/0h/0h/2h]xpub`, a device's multisig file). */
  vaultReadKey(text: string): Promise<VaultKey>;
  /** BitBox02 / Jade over Bluetooth: the device's multisig key (`account`: BIP48 account, usually 0). */
  bitboxMultisigKey(account: number): Promise<string>;
  /** Stop a BitBox02 request in progress (the screen was closed, or it's stuck). */
  bitboxCancel(): Promise<void>;
  /** Stop a Jade request in progress. */
  jadeCancel(): Promise<void>;
  /** Recent wallet log lines for support (no keys; addresses and amounts taken out). */
  diagnosticLog(): Promise<string>;
  jadeMultisigKey(account: number): Promise<string>;
  /** This Ledger's key for a vault (BIP48). */
  ledgerMultisigKey(account: number): Promise<string>;
  /** Register the vault on the device if it isn't yet (the user confirms there). True when it registered now. */
  bitboxRegisterMultisig(account: string): Promise<boolean>;
  jadeRegisterMultisig(account: string): Promise<boolean>;
  /** Register the vault on the Ledger (once per phone or computer). `again` asks even if it's known. */
  ledgerRegisterMultisig(account: string, again?: boolean): Promise<boolean>;
  /** Show vault receive address `index` on the device (checked against ours). */
  bitboxShowMultisigAddress(account: string, index: number): Promise<string>;
  jadeShowMultisigAddress(account: string, index: number): Promise<string>;
  ledgerShowMultisigAddress(account: string, index: number): Promise<string>;
  vaultCreate(vault: NewVault): Promise<AccountInfo>;
  /** Read a multisig wallet file or QR (descriptor, Coldcard text, BSMS, Caravan / Specter JSON) for review. */
  vaultImportPreview(text: string): Promise<VaultImportPreview>;
  vaultImport(vault: VaultImport): Promise<AccountInfo>;
  vaultDetails(account: string): Promise<VaultDetails>;
  vaultSetKeyLabel(account: string, xpub: string, label: string): Promise<void>;
  vaultExport(account: string, format: VaultExportFormat): Promise<ExportFile>;
  /** Which keys have signed this PSBT. */
  vaultSignatures(account: string, psbt: string): Promise<VaultSignatures>;
  /** Add another signer's signatures (a PSBT of the same transaction) to `psbt`. */
  vaultCombine(account: string, psbt: string, other: string): Promise<string>;
  proposals(account?: string): Promise<Proposal[]>;
  /** Save or update (by id; empty id = new). */
  proposalSave(p: Proposal): Promise<Proposal>;
  proposalDelete(id: string): Promise<void>;
  /** Save (save-as screen; Downloads on desktop) or share a file. False if the user backed out. */
  fileExport(file: ExportFile, share: boolean): Promise<boolean>;
  /** Group vaults: make one (the group plus a join code). */
  groupCreate(req: { name: string; threshold: number; total: number; myName: string; timer?: number | null }): Promise<GroupView>;
  /** An inheritance vault's timer and what there is to do about it. */
  inheritView(account: string): Promise<InheritView>;
  /** Every inheritance vault here and our part in it. */
  inheritRoles(): Promise<InheritRole[]>;
  /** Owner: the reset, ready for its second signature. */
  inheritReset(account: string, all: boolean, fee: FeePriority): Promise<SendQuote>;
  /** Heir: everything unlocked, to an account here or an address. */
  inheritClaimPrepare(account: string, to: { account?: string; address?: string }, fee: FeePriority): Promise<ClaimQuote>;
  inheritClaimSend(account: string, quote: SendQuote): Promise<Payment>;
  /** Heir: the backup test just passed, so tell the owner. */
  inheritReportCheck(account: string): Promise<InheritView>;
  inheritSetHeadsUp(account: string, on: boolean): Promise<void>;
  /** The vault's hardware wallet has been shown the vault (it registered it or signed for it). Harmless for any other account. */
  inheritDeviceShown(account: string): Promise<void>;
  /** A vault reminder or question has been shown here. True the first time. */
  inheritSeen(key: string): Promise<boolean>;
  /** An inheritance vault being set up: send this phone's key now (the way out when it hasn't gone). */
  groupSendPhoneKey(groupId: string): Promise<GroupView>;
  /** The device's own UTC offset in minutes, where the system can be asked (Android). */
  deviceUtcOffset(): Promise<number | null>;
  groupView(groupId: string): Promise<GroupView>;
  /** Creator: a fresh join code. */
  groupCode(groupId: string): Promise<GroupView>;
  groupRequests(groupId: string): Promise<GroupJoiner[]>;
  groupApprove(groupId: string, joiner: GroupJoiner): Promise<GroupView>;
  groupIgnore(groupId: string, pubkey: string): Promise<void>;
  groupList(): Promise<GroupList>;
  /** Account ids of vaults run as group vaults. */
  groupAccounts(): Promise<string[]>;
  /** Abandon a group vault that isn't set up yet. */
  groupDelete(groupId: string): Promise<void>;

  // Linked devices.
  /** New device (no wallet yet): the QR to scan from the wallet device. */
  linkOffer(): Promise<LinkOffer>;
  /** New device: has the wallet device scanned it / sent the wallet yet? */
  linkPoll(): Promise<LinkStatus>;
  /** New device: create the wallet that arrived, with this device's passcode. Call `restoreState` next. */
  linkFinish(passcode: string): Promise<void>;
  linkCancel(): Promise<void>;
  /** Wallet device: read the new device's QR; returns the check code both screens show. */
  linkScan(qr: string): Promise<{ code: string }>;
  /** Wallet device: codes match: send the wallet (checks the passcode). */
  linkSend(passcode: string): Promise<void>;
  syncStatus(): Promise<SyncStatus>;
  /** Take a gone device off the linked list (tidies the list; doesn't revoke access). */
  removeLinkedDevice(id: string): Promise<SyncStatus>;
  /** A secret is on screen: block screenshots, recording, previews and overlay taps. */
  setSecureScreen(on: boolean): Promise<void>;
  syncNow(direction: SyncDirection): Promise<SyncStatus>;
  /** Try an Electrum server address without saving it. */
  testConnection(url: string): Promise<ConnectionTest>;
  /** Can the wallet reach its chain server right now? */
  chainStatus(): Promise<ChainStatus>;
  /** Point of sale: on or off, currency, items, where payments go. */
  posSettings(): Promise<PosSettings>;
  /** Save them (checked: names, prices, accounts). Returns them tidied. */
  savePosSettings(settings: PosSettings): Promise<PosSettings>;
  /** Liquid: the account and the "Liquid swaps" switches. */
  liquidView(): Promise<LiquidView>;
  /** Add the Liquid account (one per wallet). Returns its id. */
  liquidAdd(name?: string): Promise<string>;
  /** Switch "Liquid swaps" on or off for an account that pays over Lightning. */
  liquidSetSwaps(account: string, on: boolean): Promise<void>;
  /** What swapping `amountSat` out of `from` into `to` costs and delivers. Null: no single swap joins them. */
  liquidSwapEstimate(from: string, to: string, amountSat: number | null): Promise<SwapEstimate | null>;
  /** Read the Liquid chain now (a person asked). */
  liquidRefresh(): Promise<void>;
  /** Silent payments receiving (Settings › Privacy). */
  silentView(): Promise<SilentView>;
  /** The whole setting each time. `server`: your own; null: the public one. */
  silentSet(on: boolean, account: string, server: string | null): Promise<SilentView>;
  /** Look again from the very beginning. */
  silentRescan(): Promise<SilentView>;
  /** The saved nodes and the one this device uses. */
  nodes(): Promise<NodeList>;
  /** Save a node under a name, or rename a saved one. `url` in any form the address box takes. `select`: use it on this device. */
  saveNode(url: string, name: string, select: boolean): Promise<NodeList>;
  /** Use a saved node on this device; null for the public servers. */
  useNode(url: string | null): Promise<NodeList>;
  /** Remove a saved node (on every linked device). */
  forgetNode(url: string): Promise<NodeList>;
  /** How connecting to the node went lately, for support: addresses and timings only. */
  nodeLog(): Promise<string>;
  /** Android 17+: ask to reach the home network ("Nearby devices"). */
  allowLocalNetwork(): Promise<boolean>;
  /** Private Lightning (Advanced): price paying `input` from `from` through the ecash account `hub`. */
  privatePayPrepare(input: string, amountSat: number | null, from: string, hub: string): Promise<PrivateQuote>;
  /** Run a payment priced by privatePayPrepare (single use, 10 minutes). */
  privatePay(id: string): Promise<Payment[]>;
  /** Limits and fees for a private receive into an on-chain account (null for accounts that take Lightning). */
  privateReceiveQuote(into: string, amountSat: number | null): Promise<ReceiveQuote | null>;
  /** Receive through the ecash account `hub`; the sats move on to `into` once paid. */
  privateReceive(into: string, hub: string, amountSat: number, description: string | null): Promise<ReceiveTarget>;
  groupRespond(groupId: string, accept: boolean): Promise<void>;
  groupSetName(name: string): Promise<void>;
  groupPropose(groupId: string, slots: { holder: string; label: string }[]): Promise<GroupView>;
  /** `source`: "phone", "device" (a hardware wallet of ours) or "external". */
  groupSubmitKey(groupId: string, slot: number, key: string, device: string | null, source?: "phone" | "device" | "external"): Promise<GroupView>;
  groupFinalize(groupId: string): Promise<GroupView>;
  /** Checked address #0 on my device: adds the vault here and tells the group. */
  groupConfirm(groupId: string): Promise<AccountInfo>;
  /** Group vaults: what a join code (or link) is for. */
  groupJoinLookup(code: string): Promise<GroupJoinFound>;
  /** Ask to join; the creator approves, then the invite arrives. */
  groupJoinSend(code: string, name: string): Promise<void>;
  /** Group vaults in outline and the last failure, with no keys, codes or names in it. */
  groupDiagnostics(): Promise<string>;
  /** Leave a finished group vault: it comes off this device, funds or not. */
  groupLeave(account: string): Promise<void>;
  /** Vaults being set up and what finished ones are waiting on (cards and badges). */
  groupSummary(): Promise<GroupSummary>;
  /** `group://changed`: the summary changed. Returns an unsubscribe. */
  onGroupChanged(cb: (s: GroupSummary) => void): Promise<() => void>;
  /** A group vault's payments, newest first. */
  groupSpends(account: string): Promise<GroupSpend[]>;
  /** Ask the group to sign a payment (the vault's PSBT, with our signature when the key is on this phone). */
  groupSpendPropose(account: string, psbt: string, note: string | null): Promise<GroupSpend>;
  /** Add a signature made on a hardware wallet (or anywhere else). */
  groupSpendSign(account: string, id: string, psbt: string): Promise<GroupSpend>;
  /** Sign with this phone's own key. */
  groupSpendSignPhone(account: string, id: string): Promise<GroupSpend>;
  groupSpendDecline(account: string, id: string, note: string | null): Promise<GroupSpend>;
  /** The proposer withdraws it: every phone drops it. */
  groupSpendCancel(account: string, id: string): Promise<void>;
  groupSpendSent(account: string, id: string, txid: string): Promise<void>;
  groupChat(groupId: string): Promise<GroupChat>;
  groupChatSend(groupId: string, text: string): Promise<void>;
  groupChatRead(groupId: string): Promise<void>;
  /** The wallet's Nostr identity for group vaults. */
  nostrIdentity(): Promise<NostrIdentity>;
  /** `socialNpub: ""` unlinks. */
  nostrUpdate(update: { socialNpub?: string; invites?: InviteFilter; discoverable?: boolean }): Promise<NostrIdentity>;
  /** Nostr Wallet Connect: apps allowed to use Spending within a budget. */
  nwcList(): Promise<NwcConnection[]>;
  /** Returns the connection link (nostr+walletconnect://…) to give the app. */
  nwcCreate(req: NwcNew): Promise<{ connection: NwcConnection; uri: string }>;
  /** `budgetSat: null` removes the limit. */
  nwcUpdate(id: string, patch: { name?: string; enabled?: boolean; budgetSat?: number | null; budgetPeriod?: NwcConnection["budgetPeriod"] }): Promise<NwcConnection>;
  nwcDelete(id: string): Promise<void>;
  nwcUri(id: string): Promise<string>;
  /** Payment alerts: what the phone allows, whether the watch service runs. Never rejects. */
  alertsStatus(): Promise<AlertsStatus>;
  /** The notification permission prompt (or its system settings page when refused before). */
  alertsRequestNotifications(): Promise<AlertsStatus>;
  /** Ask to use the network while the phone dozes (a system dialog). */
  alertsRequestUnrestricted(): Promise<AlertsStatus>;
  /** `wallet://payment`: a payment just arrived (the Receive screen's tick, toasts). Returns an unsubscribe. */
  onPayment(cb: (a: Arrival) => void): Promise<() => void>;
  /** Called with the account id when that account's balance or history changes (payment seen, confirmation, history finished loading). Returns an unsubscribe. */
  onWalletChanged(cb: (account: string) => void): Promise<() => void>;

  // Spend: Bitrefill and saved gift cards.
  spendState(): Promise<SpendView>;
  /** Opens Bitrefill's sign-in page in the browser. On a computer `onSpendSignedIn` follows; on a phone the app's link does (`bitrefillFinishSignIn`). */
  bitrefillSignIn(): Promise<void>;
  /** The address the browser came back to (phones). */
  bitrefillFinishSignIn(url: string): Promise<SpendView>;
  bitrefillSignOut(): Promise<SpendView>;
  bitrefillSearch(query: GiftSearchQuery): Promise<GiftSearch>;
  bitrefillProduct(id: string): Promise<GiftDetails>;
  /** Asks for a Lightning invoice for one card; the order is tracked from here on. */
  bitrefillBuy(productId: string, value: string): Promise<SpendOrder>;
  /** Where an order has got to; a delivered one is saved as a card. */
  bitrefillCheck(invoiceId: string): Promise<OrderCheck>;
  bitrefillDismiss(invoiceId: string): Promise<SpendView>;
  /** Bring in the cards from the account's recent orders. */
  /** A page of the account's past purchases, newest first. `next` fetches the page before. */
  bitrefillOrders(cursor?: string | null): Promise<{ orders: PastOrder[]; next: string | null }>;
  /** Bring one past purchase's cards into My cards. */
  bitrefillImportOrder(invoiceId: string): Promise<{ found: number; added: number; changed: number }>;
  /** Bring "archived" into step with the Bitrefill account. */
  bitrefillSync(): Promise<{ found: number; added: number; changed: number }>;
  cards(): Promise<GiftCard[]>;
  cardSave(card: GiftCardEdit): Promise<GiftCard>;
  /** Where the change reached: Bitrefill too, Bitrefill later, or only here (a card typed in). */
  cardArchive(id: string, archived: boolean): Promise<"bitrefill" | "later" | "here">;
  cardDelete(id: string): Promise<void>;
  /** Find the barcode in a picture, given as brightness values (base64, one byte a pixel). On this device only. */
  cardReadBarcode(width: number, height: number, luma: string): Promise<{ kind: string; text: string } | null>;
  /** Keep the barcode read from the shop's page with a card; `null` forgets it. */
  cardSetBarcode(id: string, barcode: { kind: string; text: string } | null): Promise<void>;
  /** Open a saved card's own link in the browser: its main one, or the one under a named detail. */
  cardOpenLink(id: string, detail?: string): Promise<void>;
  /** The last requests to Bitrefill in outline, with no codes or links in it. */
  spendDiagnostics(): Promise<string>;
  /** `spend://signed-in`: the browser came back (computers). Returns an unsubscribe. */
  onSpendSignedIn(cb: (r: { ok: boolean; error: string | null }) => void): Promise<() => void>;

  // BTC Map: places that take bitcoin. The list lives on the device.
  btcmapStatus(): Promise<BtcMapStatus>;
  /** Bring the list up to date if it's due (once a day); `force` asks now (at most every ten minutes). */
  btcmapSync(force: boolean): Promise<BtcMapStatus>;
  /** The places around a point, from the list on the device: nothing is sent anywhere. */
  btcmapNear(q: { lat: number; lon: number; radiusKm: number | null; kind: BtcKind | null; limit?: number }): Promise<BtcNearby>;
  /** One place's details, from BTC Map (it sees which place, not where the user is). */
  btcmapPlace(id: number): Promise<BtcPlaceDetails>;
  /** Open a place's directions, website, phone number, payment app or BTC Map page outside the wallet. */
  btcmapOpen(id: number, what: "directions" | "website" | "call" | "app" | "page"): Promise<void>;
  /** Remove the list from this device. */
  btcmapForget(): Promise<BtcMapStatus>;

  // Freedomia: a Visa card topped up with bitcoin. Signed in on Freedomia's own page.
  /** The cards and balances kept on this device. Asks nothing of Freedomia. */
  freedomiaState(): Promise<FreedomiaView>;
  /** Open Freedomia's own page in its view. Phones answer when it closes; computers at once (then `onFreedomiaClosed`). */
  freedomiaOpen(page: "signin" | "dashboard"): Promise<{ closed: boolean; reached: boolean }>;
  /** Ask Freedomia for the cards and each balance now. */
  freedomiaRefresh(): Promise<FreedomiaView>;
  /** Forget Freedomia on this device. */
  freedomiaSignOut(): Promise<FreedomiaView>;
  /** `freedomia://closed`: the Freedomia window closed (computers). Returns an unsubscribe. */
  onFreedomiaClosed(cb: (r: { reached: boolean }) => void): Promise<() => void>;

  // Bitcoin Well (Buy/Sell screen). Nothing here asks anything of Bitcoin Well.
  /** The welltag and e-Transfer details kept on this device. */
  bitcoinwellState(): Promise<BitcoinWellView>;
  /** Keep the welltag (selling). The whole sell address can be given. */
  bitcoinwellSave(welltag: string): Promise<BitcoinWellView>;
  /** Forget the welltag on this device. What's kept for buying stays. */
  bitcoinwellForget(): Promise<BitcoinWellView>;
  /** The user says Bitcoin Well now sends buys to this Lightning address (null: go through that step again). */
  bitcoinwellBuysTo(address: string | null): Promise<BitcoinWellView>;
  /** The apps on this phone that can be opened, by name. Empty on a computer. Never kept or sent anywhere. */
  bitcoinwellApps(): Promise<PhoneApp[]>;
  /** Remember the banking app (null: forget it). */
  bitcoinwellBankApp(app: PhoneApp | null): Promise<BitcoinWellView>;
  /** Open the banking app picked. If it's gone from the phone, it's forgotten and this fails saying so. */
  bitcoinwellOpenBank(): Promise<BitcoinWellView>;
  /** Open Bitcoin Well's buy page, or its Wallets page, in the browser. */
  bitcoinwellOpenSite(page: "buy" | "wallets" | "home" | "rates"): Promise<void>;
  /** The user says Bitcoin Well now sends buys to this bitcoin address of `account` (`null`: do that step again). */
  bitcoinwellBuysAddress(address: string | null, account: string | null): Promise<BitcoinWellView>;
  bitcoinwellPayeeAdd(name: string, biller: string, address: string): Promise<BitcoinWellView>;
  bitcoinwellPayeeEdit(id: string, name: string, biller: string): Promise<BitcoinWellView>;
  bitcoinwellPayeeRemove(id: string): Promise<BitcoinWellView>;
  /** A new address for a payee, or (id `sell`) saving or replacing the sell address. Confirms it on this device. */
  bitcoinwellAddressReplace(id: string, address: string): Promise<BitcoinWellView>;
  /** Confirm, on this device, the address now saved (it must still be `expected`). */
  bitcoinwellAddressAccept(id: string, expected: string): Promise<BitcoinWellView>;
  /** Put back the address this device confirmed. */
  bitcoinwellAddressKeep(id: string): Promise<BitcoinWellView>;
  bitcoinwellSellForget(): Promise<BitcoinWellView>;
  /** The address to pay: only ever the one this device confirmed. Fails otherwise. */
  bitcoinwellPayTarget(id: string): Promise<string>;
  bitcoinwellPaid(payment: Omit<WellBillPayment, "address" | "at">): Promise<BitcoinWellView>;
  bitcoinwellHistory(id: string): Promise<WellBillPayment[]>;
  /** Keep a looked-up figure for one line of a payee's history, so it is asked for once. */
  bitcoinwellNotePrice(id: string, at: number, sats: number, currency: string, cents: number): Promise<WellBillPayment[]>;

  // Hodl Hodl (Buy/Sell screen): buying from another person through its API.
  hodlState(): Promise<HodlView>;
  /** Check the keys with Hodl Hodl and keep them (sealed, this device only). */
  hodlConnect(form: { apiKey: string; signatureKey: string; understood: boolean }): Promise<HodlView>;
  hodlDisconnect(): Promise<HodlView>;
  /** Which on-chain account bought coins go to, and the currency last looked at. */
  hodlSetPrefs(account: string | null, currency: string | null): Promise<HodlView>;
  /** Offers to sell bitcoin for a currency, cheapest first. Needs no key; kept a minute. */
  hodlOffers(search: { currency: string; amount: number | null; side?: "sell" | "buy" }): Promise<HodlOffer[]>;
  hodlOffer(id: string): Promise<HodlOffer>;
  /** Start a trade as the buyer. `valueCents`: the money in hundredths. */
  hodlStart(offerId: string, instructionId: string, valueCents: number): Promise<HodlTrade>;
  /** A trade as it stands (asked of Hodl Hodl at most every few seconds). Confirms a checked escrow. */
  hodlTrade(id: string): Promise<HodlTrade>;
  hodlTrades(): Promise<HodlTrade[]>;
  /** "I've paid": refused unless the coins are locked in a checked escrow. */
  hodlPaid(id: string): Promise<HodlTrade>;
  hodlCancel(id: string): Promise<HodlTrade>;
  /** The user's own saved payment details on Hodl Hodl (for selling). */
  hodlMyInstructions(): Promise<HodlMyInstruction[]>;
  /** Start a trade as the seller, to a buyer's offer, to be paid by one of the user's own payment details. */
  hodlSellStart(offerId: string, instructionId: string, valueCents: number): Promise<HodlTrade>;
  /** What to send to lock the coins, decided on a fresh answer. Refused unless the escrow checks out and holds the user's own key. */
  hodlLock(id: string): Promise<HodlLock>;
  /** The payout waiting for the user's signature, checked. */
  hodlPayout(id: string): Promise<HodlPayout>;
  /** Sign the payout shown (its address and amount) with the Hodl Hodl payment password, which is used once and never kept. */
  hodlSignPayout(id: string, paymentPassword: string, address: string, sats: number): Promise<HodlTrade>;
  /** A trade's chat. Reading only: Hodl Hodl's API can't send. */
  hodlChat(id: string): Promise<HodlMessage[]>;
  /** Open one of Hodl Hodl's own pages in the browser. */
  hodlOpen(url: string): Promise<void>;

  // RoboSats (person to person, over Lightning and Tor)
  /** This wallet's trades and offers. Connects nothing. */
  roboState(): Promise<RoboView>;
  /** After unlocking: with a trade open, connect and keep watching it. */
  roboResume(): Promise<RoboView>;
  /** Buy or Sell was tapped: start Tor for RoboSats alone. */
  roboConnect(): Promise<RoboTor>;
  roboTor(): Promise<RoboTor>;
  /** The RoboSats screen closed (Tor stays only while a trade is open). */
  roboLeave(): Promise<void>;
  roboOffers(currency: string, selling: boolean): Promise<RoboOffers>;
  roboTake(alias: string, orderId: number, amount: number | null, selling: boolean, alert: boolean): Promise<RoboTrade>;
  roboQuote(form: RoboOfferForm): Promise<RoboQuote>;
  roboMake(form: RoboOfferForm): Promise<RoboTrade>;
  roboTrade(key: string): Promise<RoboTrade>;
  roboAct(key: string, action: "cancel" | "pause" | "confirm" | "undo_confirm" | "dispute"): Promise<RoboTrade>;
  roboStatement(key: string, text: string): Promise<RoboTrade>;
  /** Buying: give the coordinator a Spending invoice for the payout. */
  roboPayout(key: string, bigger: boolean): Promise<RoboTrade>;
  /** A bond's or escrow's invoice was handed to the pay sheet. */
  roboHanded(key: string, escrow: boolean): Promise<void>;
  roboHolds(): Promise<RoboHold[]>;
  roboChat(key: string): Promise<RoboChat>;
  roboChatSend(key: string, text: string): Promise<RoboChat>;
  roboAlert(key: string, on: boolean): Promise<void>;
  roboRobotCode(key: string): Promise<string>;
  roboForget(key: string): Promise<RoboView>;
  /** A trade changed while being watched (its key). */
  onRoboChange(cb: (key: string) => void): Promise<() => void>;
}

declare const __APP_BUILD__: boolean;

function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

let instance: Promise<WalletApi> | null = null;

export function api(): Promise<WalletApi> {
  if (!instance) {
    // App builds (`tauri build` sets TAURI_ENV_PLATFORM) never include the
    // mock: the constant lets the bundler drop it.
    if (__APP_BUILD__) {
      instance = import("./tauri").then((m) => m.tauriApi);
    } else {
      instance = inTauri() ? import("./tauri").then((m) => m.tauriApi) : import("./mock").then((m) => m.mockApi);
    }
  }
  return instance;
}
