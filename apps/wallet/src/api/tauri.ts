import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { WalletApi } from "./index";
import type { LedgerState, Arrival, BackupStatus, BackupTest, BackupTestErrorCode, BackupTestMethod, BiometricErrorCode, JadeState, RestoreResult } from "./types";
import { BackupTestError, BiometricError } from "./types";

const BIOMETRIC_CODES: readonly string[] = [
  "unavailable", "not_enabled", "cancelled", "lockout", "invalidated", "stale",
  "wrong_passcode", "too_many_attempts", "busy", "failed",
];

/** Biometric commands reject with `{ code, message }`; turn that into a `BiometricError`. */
async function biometric<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    if (e && typeof e === "object" && "code" in e && "message" in e) {
      const { code, message } = e as { code: unknown; message: unknown };
      const known = typeof code === "string" && BIOMETRIC_CODES.includes(code);
      throw new BiometricError(known ? (code as BiometricErrorCode) : "failed", String(message));
    }
    throw new BiometricError("failed", typeof e === "string" ? e : "Something went wrong");
  }
}

const BACKUP_TEST_CODES: readonly string[] = ["cancelled", "no_passkey", "unsupported", "invalid_phrase", "locked", "failed"];

/** `test_backup` rejects with `{ code, message }`; turn that into a `BackupTestError`. */
async function testBackup(method: BackupTestMethod, phrase?: string): Promise<BackupTest> {
  try {
    return await invoke<BackupTest>("test_backup", { method, phrase: phrase ?? null });
  } catch (e) {
    if (e && typeof e === "object" && "code" in e && "message" in e) {
      const { code, message } = e as { code: unknown; message: unknown };
      const known = typeof code === "string" && BACKUP_TEST_CODES.includes(code);
      throw new BackupTestError(known ? (code as BackupTestErrorCode) : "failed", String(message));
    }
    throw new BackupTestError("failed", typeof e === "string" ? e : "Something went wrong");
  }
}

// Command names match apps/wallet/src-tauri/src/commands.rs.
export const tauriApi: WalletApi = {
  isMock: false,
  status: () => invoke("status"),
  createWallet: (passcode, words) => invoke("create_wallet", { passcode, words }),
  restoreWallet: (phrase, passcode) => invoke("restore_wallet", { phrase, passcode }),
  unlock: (passcode) => invoke("unlock", { passcode }),
  lock: () => invoke("lock"),
  revealPhrase: (passcode) => invoke("reveal_phrase", { passcode }),

  biometricStatus: () => invoke("biometric_status"),
  enableBiometric: (passcode) => biometric("enable_biometric", { passcode }),
  disableBiometric: () => biometric("disable_biometric"),
  unlockBiometric: () => biometric("unlock_biometric"),

  passkeySupported: () => invoke("passkey_supported"),
  createPasskeyWallet: (passcode) => invoke("create_passkey_wallet", { passcode }),
  restoreWithPasskey: (passcode) => invoke("restore_with_passkey", { passcode }),
  restoreState: () => invoke("restore_state"),
  enablePasskeyBackup: () => invoke("enable_passkey_backup"),
  disablePasskeyBackup: () => invoke("disable_passkey_backup"),
  backupStatus: () => invoke("backup_status"),
  backupNow: () => invoke("backup_now"),
  setPhraseBackedUp: (done) => invoke("set_phrase_backed_up", { done }),
  testBackup,
  onBackupStatus: (cb) => listen<BackupStatus>("backup://status", (e) => cb(e.payload)),
  onStateRestored: (cb) => listen<RestoreResult>("backup://restored", (e) => cb(e.payload)),
  prefs: () => invoke("prefs"),
  savePrefs: (prefs) => invoke("save_prefs", { prefs }),

  accounts: () => invoke("accounts"),
  privateOpen: (pin) => invoke("private_open", { pin }),
  privateClose: () => invoke("private_close"),
  privateView: () => invoke("private_view"),
  privateConfirm: (pin) => invoke("private_confirm", { pin }),
  privateActivity: (limit) => invoke("private_activity", { limit }),
  privateSaveModules: (modules) => invoke("private_save_modules", { modules }),
  makeAccountPrivate: (id) => invoke("make_account_private", { id }),
  makeAccountPublic: (id) => invoke("make_account_public", { id }),
  addAccount: (spec) => invoke("add_account", { spec }),
  removeAccount: (id) => invoke("remove_account", { id }),
  payjoinReceive: (account) => invoke("payjoin_receive", { account }),
  setPayjoinReceive: (account, enabled) => invoke("set_payjoin_receive", { account, enabled }),
  cosignerKey: () => invoke("cosigner_key"),
  sync: () => invoke("sync"),
  activity: (limit) => invoke("activity", { limit }),

  parse: (input) => invoke("parse", { input }),
  planPayment: (input, amountSat, from) => invoke("plan_payment", { input, amountSat, from }),
  planMove: (from, to, amountSat) => invoke("plan_move", { from, to, amountSat }),
  prepare: (plan, fee, style, spend) => invoke("prepare", { plan, fee, style: style ?? null, spend: spend ?? null }),
  confirm: (prepared, fee) => invoke("confirm", { prepared, fee }),
  resume: (paused, signedPsbt, fee) => invoke("resume", { paused, signedPsbt, fee }),

  receive: (into, method, amountSat, description) => invoke("receive", { into, method, amountSat, description }),
  redeem: (token, into) => invoke("redeem", { token, into }),
  createToken: (from, amountSat, memo) => invoke("create_token", { from, amountSat, memo }),

  layout: () => invoke("layout"),
  saveLayout: (layout) => invoke("save_layout", { layout }),
  btcPrice: (currency) => invoke("btc_price", { currency }),
  feeRates: () => invoke("fee_rates"),
  settings: () => invoke("settings"),
  saveSettings: (settings) => invoke("save_settings", { settings }),
  unavailableAccounts: () => invoke("unavailable_accounts"),
  lightningAddress: (account) => invoke("lightning_address", { account }),
  lightningAddressAvailable: (account, username) => invoke("lightning_address_available", { account, username }),
  registerLightningAddress: (account, username) => invoke("register_lightning_address", { account, username }),
  spendingDeposits: (account) => invoke("spending_deposits", { account }),
  claimDeposit: (account, txid, vout, maxFeeSat, instant) =>
    invoke("claim_deposit", { account, txid, vout, maxFeeSat, instant: instant ?? false }),
  refundDeposit: (account, txid, vout, address, feeRateSatVb) =>
    invoke("refund_deposit", { account, txid, vout, address, feeRateSatVb }),
  spendingHealth: (account) => invoke("spending_health", { account }),
  claimEcashQuote: (account, quoteId) => invoke("claim_ecash_quote", { account, quoteId }),
  checkEcashMint: (account) => invoke("check_ecash_mint", { account }),
  ecashContact: () => invoke("ecash_contact"),
  ecashMints: () => invoke("ecash_mints"),
  ecashAddMint: (wallet, mintUrl) => invoke("ecash_add_mint", { wallet, mintUrl }),
  ecashRemoveMint: (mint) => invoke("ecash_remove_mint", { mint }),
  ecashMoveToMain: (mint) => invoke("ecash_move_to_main", { mint }),
  prepareSpendingRecovery: (account, address, feeRateSatVb) => invoke("prepare_spending_recovery", { account, address, feeRateSatVb }),
  recoverSpending: (account) => invoke("recover_spending", { account }),
  listUtxos: (account) => invoke("list_utxos", { account }),
  setLabel: (account, kind, reference, label) => invoke("set_label", { account, kind, reference, label }),
  setFrozen: (account, outpoint, frozen) => invoke("set_frozen", { account, outpoint, frozen }),
  renameAccount: (id, name) => invoke("rename_account", { id, name }),
  discoverHotAccounts: () => invoke("discover_hot_accounts"),
  scanDescriptors: (descriptors) => invoke("scan_descriptors", { descriptors }),
  jadeQrPin: async (request) => new Uint8Array(await invoke<number[]>("jade_qr_pin", { request: Array.from(request) })),
  syncAccount: (id) => invoke("sync_account", { id }),
  checkIncoming: (account, watchId) => invoke("check_incoming", { account, watchId }),
  watchAddress: (account, address) => invoke("watch_address", { account, address }),
  txDetails: (account, txid) => invoke("tx_details", { account, txid }),
  prepareBump: (account, txid, action, fee) => invoke("prepare_bump", { account, txid, action, fee }),
  confirmQuote: (quote) => invoke("confirm_quote", { quote }),
  accountDetails: (id) => invoke("account_details", { id }),
  receiveQuote: (into, method, amountSat) => invoke("receive_quote", { into, method, amountSat }),
  inspectDescriptor: (descriptor) => invoke("inspect_descriptor", { descriptor }),
  trezorSignRequest: (psbt) => invoke("trezor_sign_request", { psbt }),
  trezorMerge: (psbt, signedTx) => invoke("trezor_merge", { psbt, signedTx }),
  bitboxDescriptors: (script, accounts) => invoke("bitbox_descriptors", { script, accounts }),
  bitboxSign: (psbt, account) => invoke("bitbox_sign", { psbt, account: account ?? null }),
  bitboxShowAddress: (account, index) => invoke("bitbox_show_address", { account, index }),
  hardwareAddressIndex: (account, address) => invoke("hardware_address_index", { account, address }),
  ledgerDescriptors: (script, accounts) => invoke("ledger_descriptors", { script, accounts }),
  ledgerSign: (psbt, account) => invoke("ledger_sign", { psbt, account: account ?? null }),
  ledgerShowAddress: (account, index) => invoke("ledger_show_address", { account, index }),
  ledgerCancel: () => invoke("ledger_cancel"),
  onLedger: async (cb) => listen<{ state: LedgerState }>("ledger://status", (e) => cb(e.payload.state)),
  onBitbox: async (cb) => {
    const offs = await Promise.all([
      listen<{ state: "connecting" | "unlock" | "confirm" }>("bitbox://status", (e) => cb({ kind: "status", state: e.payload.state })),
      listen<{ code: string }>("bitbox://pairing", (e) => cb({ kind: "pairing", code: e.payload.code })),
      listen("bitbox://paired", () => cb({ kind: "paired" })),
    ]);
    return () => offs.forEach((off) => off());
  },
  jadeDescriptors: (script, accounts) => invoke("jade_descriptors", { script, accounts }),
  jadeSign: (psbt, account) => invoke("jade_sign", { psbt, account: account ?? null }),
  jadeShowAddress: (account, index) => invoke("jade_show_address", { account, index }),
  onJade: async (cb) => {
    const offs = await Promise.all([
      listen<{ state: JadeState }>("jade://status", (e) => cb({ kind: "status", state: e.payload.state })),
      listen("jade://connected", () => cb({ kind: "connected" })),
    ]);
    return () => offs.forEach((off) => off());
  },
  vaultPhoneKey: () => invoke("vault_phone_key"),
  vaultReadKey: (text) => invoke("vault_read_key", { text }),
  bitboxMultisigKey: (account) => invoke("bitbox_multisig_key", { account }),
  bitboxCancel: () => invoke("bitbox_cancel"),
  jadeCancel: () => invoke("jade_cancel"),
  diagnosticLog: () => invoke("diagnostic_log"),
  jadeMultisigKey: (account) => invoke("jade_multisig_key", { account }),
  bitboxRegisterMultisig: (account) => invoke("bitbox_register_multisig", { account }),
  jadeRegisterMultisig: (account) => invoke("jade_register_multisig", { account }),
  bitboxShowMultisigAddress: (account, index) => invoke("bitbox_show_multisig_address", { account, index }),
  jadeShowMultisigAddress: (account, index) => invoke("jade_show_multisig_address", { account, index }),
  vaultCreate: (vault) => invoke("vault_create", { vault }),
  vaultImportPreview: (text) => invoke("vault_import_preview", { text }),
  vaultImport: (vault) => invoke("vault_import", { vault }),
  vaultDetails: (account) => invoke("vault_details", { account }),
  vaultSetKeyLabel: (account, xpub, label) => invoke("vault_set_key_label", { account, xpub, label }),
  vaultExport: (account, format) => invoke("vault_export", { account, format }),
  vaultSignatures: (account, psbt) => invoke("vault_signatures", { account, psbt }),
  vaultCombine: (account, psbt, other) => invoke("vault_combine", { account, psbt, other }),
  proposals: (account) => invoke("proposals", { account: account ?? null }),
  proposalSave: (proposal) => invoke("proposal_save", { proposal }),
  proposalDelete: (id) => invoke("proposal_delete", { id }),
  fileExport: (file, share) => invoke("file_export", { ...file, share }),
  groupCreate: (req) => invoke("group_create", { req }),
  groupView: (groupId) => invoke("group_view", { groupId }),
  groupCode: (groupId) => invoke("group_code", { groupId }),
  groupRequests: (groupId) => invoke("group_requests", { groupId }),
  groupApprove: (groupId, joiner) => invoke("group_approve", { groupId, joiner }),
  groupIgnore: (groupId, pubkey) => invoke("group_ignore", { groupId, pubkey }),
  groupList: () => invoke("group_list"),
  groupAccounts: () => invoke("group_accounts"),
  groupDelete: (groupId) => invoke("group_delete", { groupId }),
  linkOffer: () => invoke("link_offer"),
  linkPoll: () => invoke("link_poll"),
  linkFinish: (passcode) => invoke("link_finish", { passcode }),
  linkCancel: () => invoke("link_cancel"),
  linkScan: (qr) => invoke("link_scan", { qr }),
  linkSend: (passcode) => invoke("link_send", { passcode }),
  syncStatus: () => invoke("sync_status"),
  removeLinkedDevice: (id) => invoke("remove_linked_device", { id }),
  setSecureScreen: (on) => invoke("set_secure_screen", { on }),
  syncNow: (direction) => invoke("sync_now", { direction }),
  testConnection: (url) => invoke("test_connection", { url }),
  chainStatus: () => invoke("chain_status"),
  allowLocalNetwork: () => invoke("allow_local_network"),
  privatePayPrepare: (input, amountSat, from, hub) => invoke("private_pay_prepare", { input, amountSat, from, hub }),
  privatePay: (id) => invoke("private_pay", { id }),
  privateReceiveQuote: (into, amountSat) => invoke("private_receive_quote", { into, amountSat }),
  privateReceive: (into, hub, amountSat, description) => invoke("private_receive", { into, hub, amountSat, description }),
  groupRespond: (groupId, accept) => invoke("group_respond", { groupId, accept }),
  groupSetName: (name) => invoke("group_set_name", { name }),
  groupPropose: (groupId, slots) => invoke("group_propose", { groupId, slots }),
  groupSubmitKey: (groupId, slot, key, device) => invoke("group_submit_key", { groupId, slot, key, device }),
  groupFinalize: (groupId) => invoke("group_finalize", { groupId }),
  groupConfirm: (groupId) => invoke("group_confirm", { groupId }),
  groupJoinLookup: (code) => invoke("group_join_lookup", { code }),
  groupJoinSend: (code, name) => invoke("group_join_send", { code, name }),
  groupDiagnostics: () => invoke("group_diagnostics"),
  nostrIdentity: () => invoke("nostr_identity"),
  nostrUpdate: (update) => invoke("nostr_update", { update }),
  nwcList: () => invoke("nwc_list"),
  nwcCreate: (req) => invoke("nwc_create", { req }),
  nwcUpdate: (id, patch) => invoke("nwc_update", { id, patch }),
  nwcDelete: (id) => invoke("nwc_delete", { id }),
  nwcUri: (id) => invoke("nwc_uri", { id }),
  alertsStatus: () => invoke("alerts_status"),
  alertsRequestNotifications: () => invoke("alerts_request_notifications"),
  alertsRequestUnrestricted: () => invoke("alerts_request_unrestricted"),
  onPayment: (cb) => listen<Arrival>("wallet://payment", (e) => cb(e.payload)),
  onChange: (cb) => listen("wallet-changed", () => cb()),
  onWalletChanged: (cb) => listen<{ account: string }>("wallet://changed", (e) => cb(e.payload.account)),

  spendState: () => invoke("spend_state"),
  bitrefillSignIn: () => invoke("bitrefill_sign_in"),
  bitrefillFinishSignIn: (url) => invoke("bitrefill_finish_sign_in", { url }),
  bitrefillSignOut: () => invoke("bitrefill_sign_out"),
  bitrefillSearch: (query) => invoke("bitrefill_search", { query }),
  bitrefillProduct: (id) => invoke("bitrefill_product", { id }),
  bitrefillBuy: (productId, value) => invoke("bitrefill_buy", { productId, value }),
  bitrefillCheck: (invoiceId) => invoke("bitrefill_check", { invoiceId }),
  bitrefillDismiss: (invoiceId) => invoke("bitrefill_dismiss", { invoiceId }),
  bitrefillOrders: (cursor) => invoke("bitrefill_orders", { cursor: cursor ?? null }),
  bitrefillImportOrder: (invoiceId) => invoke("bitrefill_import_order", { invoiceId }),
  bitrefillSync: () => invoke("bitrefill_sync"),
  cards: () => invoke("cards"),
  cardSave: (card) => invoke("card_save", { card }),
  cardArchive: (id, archived) => invoke("card_archive", { id, archived }),
  cardDelete: (id) => invoke("card_delete", { id }),
  cardReadBarcode: (width, height, luma) => invoke("card_read_barcode", { width, height, luma }),
  cardSetBarcode: (id, barcode) => invoke("card_set_barcode", { id, kind: barcode?.kind ?? null, text: barcode?.text ?? null }),
  cardOpenLink: (id, detail) => invoke("card_open_link", { id, detail: detail ?? null }),
  spendDiagnostics: () => invoke("spend_diagnostics"),
  onSpendSignedIn: (cb) => listen<{ ok: boolean; error: string | null }>("spend://signed-in", (e) => cb(e.payload)),
  btcmapStatus: () => invoke("btcmap_status"),
  btcmapSync: (force) => invoke("btcmap_sync", { force }),
  btcmapNear: (q) => invoke("btcmap_near", { lat: q.lat, lon: q.lon, radiusKm: q.radiusKm, kind: q.kind, limit: q.limit ?? null }),
  btcmapPlace: (id) => invoke("btcmap_place", { id }),
  btcmapOpen: (id, what) => invoke("btcmap_open", { id, what }),
  btcmapForget: () => invoke("btcmap_forget"),
  freedomiaState: () => invoke("freedomia_state"),
  freedomiaOpen: (page) => invoke("freedomia_open", { page }),
  freedomiaRefresh: () => invoke("freedomia_refresh"),
  freedomiaSignOut: () => invoke("freedomia_sign_out"),
  onFreedomiaClosed: (cb) => listen<{ reached: boolean }>("freedomia://closed", (e) => cb(e.payload)),
  bitcoinwellState: () => invoke("bitcoinwell_state"),
  bitcoinwellSave: (edit) => invoke("bitcoinwell_save", { edit }),
  bitcoinwellForget: () => invoke("bitcoinwell_forget"),
  bitcoinwellOpenBank: () => invoke("bitcoinwell_open_bank"),
  bitcoinwellOpenSite: () => invoke("bitcoinwell_open_site"),
  hodlState: () => invoke("hodlhodl_state"),
  hodlConnect: (form) => invoke("hodlhodl_connect", { form }),
  hodlDisconnect: () => invoke("hodlhodl_disconnect"),
  hodlSetPrefs: (account, currency) => invoke("hodlhodl_set_prefs", { account, currency }),
  hodlOffers: (search) => invoke("hodlhodl_offers", { search }),
  hodlOffer: (id) => invoke("hodlhodl_offer", { id }),
  hodlStart: (offerId, instructionId, valueCents) => invoke("hodlhodl_start", { offerId, instructionId, valueCents }),
  hodlTrade: (id) => invoke("hodlhodl_trade", { id }),
  hodlTrades: () => invoke("hodlhodl_trades"),
  hodlPaid: (id) => invoke("hodlhodl_paid", { id }),
  hodlCancel: (id) => invoke("hodlhodl_cancel", { id }),
  hodlChat: (id) => invoke("hodlhodl_chat", { id }),
  hodlOpen: (url) => invoke("hodlhodl_open", { url }),
};
