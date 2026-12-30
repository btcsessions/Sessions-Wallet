// Browser-only stand-in for the Rust core so the UI can be designed and
// reviewed without a native build. Never ships in the Tauri app.

import type { WalletApi } from "./index";
import { BackupTestError, BiometricError } from "./types";
import type { AlertsStatus, Arrival, BiometricStatus, KeySource, NwcConnection, Proposal, VaultKey } from "./types";
import type { GiftCard, GiftDetails, GiftProduct, SpendOrder } from "./types";
import type { NodeList, PosSettings } from "./types";
import type { HodlOffer, HodlTrade, HodlTrader, HodlView } from "./types";
import type { WellBillPayment, WellSaved } from "./types";
import type { RoboBrief, RoboChatMessage, RoboOffer, RoboOfferForm, RoboOrder, RoboTrade } from "./types";
import type { BitcoinWellView, BtcKind, BtcMapStatus, BtcPlace, BtcPlaceDetails, FreedomiaView } from "./types";
import type { AccountInfo, BackupStatus, BackupTest, BitboxEvent, ClaimResult, Deposit, JadeEvent, RecoveryQuote, SpendingHealth, Layout, Leg, LightningAddress, Method, Payment, PaymentRequest, Plan, Prefs, RestoreResult, Settings } from "./types";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const bitboxListeners = new Set<(e: BitboxEvent) => void>();
let bitboxPaired = false;
/** Stand-in for a real unsigned PSBT, about the size of a one-input payment. */
const MOCK_PSBT = "cHNidP8LMFV6n8TpDjNYfaLH7BE2W4Clyu8UOV6DqM3yFzxhhqvQ9Ro/ZImu0/gdQmeMsdb7IEVqj7TZ/iNIbZK33AEmS3CVut8EKU5zmL3iByxRdpvA5QovVHmew+gNMld8ocbrEDVaf6TJ7hM4XYKnzPEWO2CFqs/0GT5jiK3S9xxBZouw1fofRGmOs9j9IkdskbbbACVKb5S53gMoTXKXvOEGK1B1mr/kCS5TeJ3C5wwxVnugxeoPNFl+o8jtEjdcgabL8BU6X4SpzvMYPWKHrNH2G0Bliq/U+R5DaI2y1/whRmuQtdr/JEluk7jdAidMcZa74AUqT3SZvuMILVJ3nMHmCzBVep/E6Q4zWH2ix+wRNluApcrvFDleg6jN8hc8YYar0PUaP2SJrtP4HUJnjLHW+yBFao+02f4jSG2St9wBJktwlbrfBClOc5i94gcsUXabwOUKL1R5nsPoDTJXfKHG6xA1Wn+kye4TOF2Cp8zxFjtgharP9Bk+Y4it0vccQWaLsNX6H0RpjrPY/SJHbJG22wAlSm+Uud4DKE1yl7zhBitQdZq/5AkuU3idwucMMVZ7oMXqDzRZfqPI7RI3XIGmy/AVOl+Eqc7zGD1ih6zR9htAZYqv1PkeQ2iNstf8IUZrkLXa/yRJbpO43QInTHGWu+AFKk90mb7jCC1Sd5zB5gswVXqfxOkOM1h9osfsETZbgKXK7xQ5XoOozfIXPGGGq9D1Gj9kia7T+B1CZ4yx1g==";
const mockBitbox = (e: BitboxEvent) => bitboxListeners.forEach((cb) => cb(e));
const jadeListeners = new Set<(e: JadeEvent) => void>();
const mockJade = (e: JadeEvent) => jadeListeners.forEach((cb) => cb(e));
let jadeConnected = false;
/** Like the real thing: scan, connect and unlock once, then reuse the connection. */
async function mockJadeConnect() {
  if (jadeConnected) return;
  mockJade({ kind: "status", state: "scanning" });
  await sleep(900);
  mockJade({ kind: "status", state: "connecting" });
  await sleep(700);
  mockJade({ kind: "status", state: "unlock" });
  await sleep(2000);
  jadeConnected = true;
  mockJade({ kind: "connected" });
}
const now = () => Math.floor(Date.now() / 1000);

const DEMO_PHRASE =
  "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/** The preview inheritance vault's hardware wallet: a Ledger, or a Sessions Signer with `?hw=signer`. */
const DEMO_HW = typeof location !== "undefined" && new URLSearchParams(location.search).get("hw") === "signer" ? "Sessions Signer" : "Ledger";

let status: "empty" | "locked" | "unlocked" = "empty";
/** Like the real thing: what `unlock` does once the passcode is right. */
function markUnlocked() {
  status = "unlocked";
  const on = !!(mockPrefs as { privacy?: { tor?: boolean } } | null)?.privacy?.tor;
  mockTor.since = on ? (mockTor.since ?? Date.now()) : null;
}

let mockBiometric = false;
const alerts: AlertsStatus = { supported: true, notifications: "prompt", watching: false, unrestricted: false };
const paymentListeners = new Set<(a: Arrival) => void>();
let nwc: { c: NwcConnection; uri: string }[] = [];
const ME = "a".repeat(64);
const MOM = "b".repeat(64);
const DAN = "c".repeat(64);
const GONE_VAULT = typeof location !== "undefined" && /[?&]gonevault\b/.test(location.search);

interface MockGroup {
  vault: import("./types").GroupVault;
  members: string[];
  code: import("./types").GroupCode | null;
  setup: import("./types").GroupSetupState | null;
  waiting: import("./types").GroupJoiner[];
}
const groups = new Map<string, MockGroup>();
const groupSpends = new Map<string, import("./types").GroupSpend[]>();
const groupChats = new Map<string, { items: import("./types").GroupChatItem[]; unread: number }>();
const groupListeners = new Set<(s: import("./types").GroupSummary) => void>();
function groupSummaryNow(): import("./types").GroupSummary {
  const all = [...groups.values()];
  return {
    setups: all
      .filter((g) => !g.vault.account)
      .map((g) => ({
        groupId: g.vault.groupId,
        name: g.vault.name,
        creator: g.vault.creator,
        stage: GONE_VAULT && !g.vault.creator ? ("abandoned" as const) : g.setup ? ("keys" as const) : ("inviting" as const),
        people: g.members.length,
        keysIn: g.setup ? g.setup.slots.filter((x) => x.key).length : 0,
        total: g.vault.timer && !g.setup ? 2 : g.vault.total,
        needsMe: !!g.setup && (g.setup.proposal.timer ? g.setup.slots[1].holder === ME && !g.setup.slots[1].key : g.setup.slots.some((x) => x.holder === ME && !x.key)),
      })),
    vaults: all
      .filter((g) => g.vault.account)
      .map((g) => ({
        account: g.vault.account!,
        groupId: g.vault.groupId,
        needsMe: (groupSpends.get(g.vault.account!) ?? []).filter((x) => x.needsMe).length,
        unread: groupChats.get(g.vault.groupId)?.unread ?? 0,
      })),
  };
}
function groupChanged() {
  const s = groupSummaryNow();
  groupListeners.forEach((cb) => cb(s));
}
function mockSpend(account: string, id: string, from: "Mia" | "You", amountSat: number, note: string): import("./types").GroupSpend {
  const mine = from === "You";
  return {
    id,
    account,
    mine,
    proposer: from,
    note,
    createdAt: now(),
    amountSat,
    feeSat: 564,
    to: "bc1q7m4k2e0z9xw5c8a3v6n1p0d7s4f2h9j6l3x4k9",
    psbt: "cHNidP8BAHECAAAAAbmock",
    signers: [
      { pubkey: ME, name: "You", me: true, state: mine ? "signed" : "waiting", note: "" },
      { pubkey: MOM, name: "Mia", me: false, state: mine ? "waiting" : "signed", note: "" },
      { pubkey: DAN, name: "Dan", me: false, state: "waiting", note: "" },
    ],
    signed: 1,
    needed: 2,
    ready: false,
    cancelled: false,
    txid: null,
    needsMe: !mine,
    stuck: false,
    execution: {
      payments: [],
      awaitingSignature: { account, method: "bitcoinAddress", amountSat, feeSat: 564, handle: "psbt", needsSignature: { psbtBase64: "cHNidP8BAHECAAAAAbmock", signaturesNeeded: 1 }, private: false, payjoin: false },
      remaining: [],
      amountSat,
    } as unknown as import("./types").Execution,
  };
}
function mockEvent(text: string, tone: import("./types").GroupChatItem["tone"], spend: string | null = null): import("./types").GroupChatItem {
  return { id: `e${Math.random()}`, at: now(), kind: "event", from: ME, name: "You", mine: true, text, spend, tone };
}
/** Everyone is in: one key slot each, ours first. */
function mockAutoPropose(g: MockGroup) {
  const timer = g.vault.timer ?? null;
  if (g.setup || g.members.length !== (timer ? 2 : g.vault.total)) return;
  // An inheritance vault: the owner's phone, the owner's Ledger, the heir.
  const [owner, heir] = g.members;
  const name = (p: string) => g.vault.names[p] ?? "Someone";
  const slots = timer
    ? [
        { holder: owner, label: `${name(owner)}'s phone` },
        { holder: owner, label: `${name(owner)}'s Ledger` },
        { holder: heir, label: name(heir) },
      ]
    : g.members.map((p) => ({ holder: p, label: name(p) }));
  g.vault.proposal = "p1";
  g.code = null;
  g.setup = {
    proposal: { id: "p1", name: g.vault.name, threshold: g.vault.threshold, slots, network: "bitcoin", timer },
    proposer: owner,
    slots: slots.map((x) => ({ ...x, key: null, fingerprint: null, device: null, confirmed: false })),
    descriptor: null, hash: null, firstAddress: null, finalized: false, ready: false, problems: [],
  };
  if (timer) {
    // This phone's key goes in by itself, and so does the other person's.
    const mine = owner === ME ? 0 : 2;
    setTimeout(() => {
      const st = g.setup!;
      Object.assign(st.slots[mine], { key: fakeKey("73c5da0a"), fingerprint: "73c5da0a", device: "This phone" });
      if (owner !== ME) {
        Object.assign(st.slots[0], { key: fakeKey("0f056943"), fingerprint: "0f056943", device: "This phone" });
        Object.assign(st.slots[1], { key: fakeKey("5c9e228d"), fingerprint: "5c9e228d", device: DEMO_HW });
        void mockInheritFinish(g);
      }
      groupChanged();
    }, 1500);
  }
}
/** Every key is in: the inheritance vault becomes an account. */
async function mockInheritFinish(g: MockGroup) {
  const st = g.setup!;
  if (!st.slots.every((x) => x.key) || g.vault.account) return;
  st.descriptor = `wsh(or_d(multi(2,…),and_v(v:pkh(…),older(${st.proposal.timer}))))#mock`;
  st.hash = "9a1c44e2" + "0".repeat(56);
  st.firstAddress = "bc1qf7k0n5mrr6h2sy0c6l8vewx6d9e5k0u2j8qg3w4s5r7t9y0p2a4qd8xk2m";
  st.finalized = true;
  st.ready = true;
  st.slots.forEach((x) => { x.confirmed = true; });
  const owner = g.members[0] === ME;
  const a = await mockApi.vaultCreate({
    name: g.vault.name,
    threshold: 2,
    timer: st.proposal.timer,
    keys: st.slots.map((x, i) => ({
      key: x.key!,
      label: x.label,
      source: owner ? (i === 0 ? { type: "phone", account: 0 } : i === 1 ? { type: "device", device: DEMO_HW } : { type: "external" }) : i === 2 ? { type: "phone", account: 0 } : { type: "external" },
    })),
  } as Parameters<typeof mockApi.vaultCreate>[0]);
  a.balance = { confirmed: owner ? 0 : 2_500_000, pendingIn: 0, pendingOut: 0 };
  g.vault.account = a.id;
  if (owner) g.vault.myDevice = DEMO_HW;
  const names = { owner: g.vault.names[g.members[0]] ?? "The owner", heir: g.vault.names[g.members[1]] ?? "Your heir" };
  mockInherit.set(a.id, { role: owner ? "owner" : "heir", blocks: st.proposal.timer!, left: owner ? null : st.proposal.timer! - 400, lastChecked: now(), headsUp: false, groupId: g.vault.groupId, ...names });
  groupSpends.set(a.id, []);
  groupChats.get(g.vault.groupId)?.items.push(mockEvent("Inheritance vault ready · 2 of 3", "good"));
  groupChanged();
}
interface MockInherit {
  role: "owner" | "heir";
  blocks: number;
  /** Blocks left on the first coin; null: nothing confirmed in it yet. */
  left: number | null;
  lastChecked: number | null;
  headsUp: boolean;
  groupId: string | null;
  owner: string;
  heir: string;
  /** The heir has asked for a check since the last one (a reset). */
  due?: boolean;
}
const mockInherit = new Map<string, MockInherit>();
/** Reminders and questions the preview has shown. */
const mockSeen = new Set<string>();
function mockInheritView(account: string): import("./types").InheritView {
  const m = mockInherit.get(account);
  if (!m) throw "That isn't an inheritance vault";
  const a = accounts.find((x) => x.id === account);
  const total = a ? a.balance.confirmed + a.balance.pendingIn : 0;
  const tip = 928_400;
  const left = total > 0 ? m.left : null;
  const unlock = left === null ? null : tip + 1 + left;
  const coins = total > 0 ? [{ outpoint: `${"7f".repeat(32)}:0`, sats: Math.round(total * 0.6), confirmedAt: unlock! - m.blocks, unlocksAt: unlock }, { outpoint: `${"3a".repeat(32)}:1`, sats: total - Math.round(total * 0.6), confirmedAt: tip - 900, unlocksAt: tip - 900 + m.blocks }] : [];
  const first = Math.min(90 * 144, Math.floor(m.blocks / 2));
  const due = coins.filter((c) => c.unlocksAt! - tip - 1 <= first);
  return {
    account,
    role: m.role,
    blocks: m.blocks,
    testing: [6, 144, 1008].includes(m.blocks),
    timer: { blocks: m.blocks, tip, coins, earliestUnlock: unlock, blocksLeft: left, unlockedSat: left === 0 ? coins[0].sats : 0, totalSat: total },
    unlocksAbout: left === null ? null : now() + left * 600,
    ownerName: m.owner,
    heirName: m.heir,
    groupId: m.groupId,
    lastChecked: m.lastChecked,
    checkDue: m.role === "heir" && (m.due === true || m.lastChecked === null || now() - m.lastChecked > 90 * 86400),
    resetCoins: due.length,
    resetSat: due.reduce((s, c) => s + c.sats, 0),
    reminders: [first, Math.min(30 * 144, Math.floor(m.blocks / 4)), Math.min(7 * 144, Math.floor(m.blocks / 10))],
    headsUpBlocks: Math.min(30 * 144, Math.floor(m.blocks / 4)),
    headsUp: m.headsUp,
  };
}
/** `?inherit=owner|soon|heir|unlocked|check` in the address: preview an inheritance vault in that state. */
export function inheritPreview(): string | null {
  const m = typeof location !== "undefined" ? /[?&]inherit=(owner|soon|heir|unlocked|check)/.exec(location.search) : null;
  return m ? m[1] : null;
}
function seedInherit(kind: string) {
  const heir = kind === "heir" || kind === "unlocked" || kind === "check";
  const blocks = 52_560;
  const groupId = "g-inherit";
  const [first, second] = heir ? [MOM, ME] : [ME, MOM];
  const names = heir ? { [MOM]: "Ben", [ME]: "Sam" } : { [ME]: "Ben", [MOM]: "Sam" };
  const key = (fp: string, label: string, source: KeySource) => mkKey(fakeKey(fp), label, source);
  const id = "vault-inherit";
  accounts.push({
    balance: { confirmed: 25_000_000, pendingIn: 0, pendingOut: 0 }, id, name: "Family vault", rail: "onchain",
    custody: { type: "multisig", threshold: 2, total: 3, localSigners: 1 },
    receives: ["bitcoinAddress"], pays: ["bitcoinAddress"],
  });
  vaults.set(id, {
    threshold: 2,
    timer: blocks,
    keys: heir
      ? [key("0f056943", "Ben's phone", { type: "external" }), key("5c9e228d", "Ben's Ledger", { type: "external" }), key("73c5da0a", "Sam", { type: "phone", account: 0 })]
      : [key("73c5da0a", "Ben's phone", { type: "phone", account: 0 }), key("5c9e228d", `Ben's ${DEMO_HW}`, { type: "device", device: DEMO_HW }), key("0f056943", "Sam", { type: "external" })],
  });
  groups.set(groupId, {
    vault: { groupId, name: "Family vault", threshold: 2, total: 3, creator: !heir, proposal: "p1", account: id, names, created: now(), myDevice: heir ? null : DEMO_HW, timer: blocks },
    members: [first, second],
    code: null,
    setup: null,
    waiting: [],
  });
  groupChats.set(groupId, { items: [mockEvent("Inheritance vault ready · 2 of 3", "good")], unread: 0 });
  groupSpends.set(id, []);
  mockInherit.set(id, {
    role: heir ? "heir" : "owner",
    blocks,
    left: kind === "unlocked" ? 0 : kind === "soon" ? 3_900 : blocks - 6_100,
    lastChecked: kind === "check" ? now() - 95 * 86400 : now() - 14 * 86400,
    headsUp: false,
    groupId,
    owner: "Ben",
    heir: "Sam",
  });
  if (!layout.modules.some((m) => m.id === `vault:${id}`)) layout = { ...layout, advanced: true, modules: [...layout.modules, { id: `vault:${id}`, size: "small" }] };
}
function group(id: string): MockGroup {
  const g = groups.get(id);
  if (!g) throw "That group vault isn't on this phone";
  return g;
}
function groupView(g: MockGroup): import("./types").GroupView {
  const npub = (p: string) => `npub1${p.slice(0, 1).repeat(58)}`;
  return {
    vault: { ...g.vault, names: { ...g.vault.names } },
    me: ME,
    members: g.members.map((p) => ({ pubkey: p, npub: npub(p), name: g.vault.names[p] ?? "Someone", admin: p === ME })),
    code: g.code,
    setup: g.setup ? JSON.parse(JSON.stringify(g.setup)) : null,
    mySlots: g.setup ? g.setup.slots.flatMap((x, i) => (x.holder === ME ? [i] : [])) : [],
    shortCode: g.setup?.hash ? "4821 0937 5560 1284" : null,
    abandoned: GONE_VAULT && !g.vault.account && !g.vault.creator,
  };
}
let nostrId: import("./types").NostrIdentity = {
  npub: "npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg",
  pubkey: "7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e",
  index: 0,
  socialNpub: null,
  invites: "follows",
  discoverable: false,
};

// ---- Multisig (mock) ----
const MOCK_XPUB = "xpub661MyMwAqRbcFtXgS5sYJABqqG9YLmC4Q1Rdap9gSE8NqtwybGhePY2gZ29ESFjqJoCu1Rupje8YtGqsefD265TMg7usUDFdp6W1EGMcet8";
function fakeKey(fp: string, account = 0): string {
  return `[${fp}/48h/0h/${account}h/2h]${MOCK_XPUB}`;
}
function mkKey(key: string, label: string, source: KeySource): VaultKey {
  const fp = key.slice(1, 9);
  return { fingerprint: fp, path: "m/48'/0'/0'/2'", xpub: key.split("]")[1], key, label, source, ours: source.type === "phone" };
}
const vaults = new Map<string, { keys: VaultKey[]; threshold: number; timer?: number | null }>();
let proposalsMock: Proposal[] = [];
const randFp = () => Math.floor(Math.random() * 0xffffffff).toString(16).padStart(8, "0");

let lastReceive: { account: string; method: Method; amountSat: number | null } | null = null;

/** Design preview / tests: pretend a payment to the last Receive request just arrived. */
function mockArrive(amountSat?: number) {
  if (!lastReceive) return;
  const a = find(lastReceive.account);
  const sat = amountSat ?? lastReceive.amountSat ?? 21_000;
  const deposit = a.rail === "spark" && lastReceive.method === "bitcoinAddress";
  const onchain = lastReceive.method === "bitcoinAddress";
  const id = `m${Date.now()}`;
  if (!deposit) {
    activity.unshift(p(id, a.id, "incoming", sat, 0, lastReceive.method, now(), null, onchain ? "pending" : "complete"));
    if (onchain) a.balance.pendingIn += sat;
    else a.balance.confirmed += sat;
  }
  const arrival: Arrival = { account: a.id, accountName: a.name, id, amountSat: sat, kind: deposit ? "deposit" : onchain ? "incoming" : "received", onchain };
  paymentListeners.forEach((cb) => cb(arrival));
}
if (typeof window !== "undefined") (window as unknown as { __mockArrive?: typeof mockArrive }).__mockArrive = mockArrive;

function biometricStatus(): BiometricStatus {
  return { available: true, enabled: mockBiometric && status !== "empty", invalidated: false, kind: "biometric", reason: null };
}

// Backup: succeeds after a short delay, like a good connection to the relays.
const MOCK_RELAYS = ["wss://relay.damus.io", "wss://nos.lol", "wss://relay.primal.net", "wss://nostr.mom", "wss://relay.snort.social", "wss://nostr-pub.wellorder.net"];
let backup: BackupStatus = { passkey: false, phrase: false, seedOrigin: "phrase", lastBackupAt: null, lastError: null, pending: false, relays: [], lastTestedAt: null };
const backupListeners = new Set<(s: BackupStatus) => void>();
let mockPrefs: Prefs = {};
function setBackup(patch: Partial<BackupStatus>) {
  backup = { ...backup, ...patch };
  backupListeners.forEach((cb) => cb({ ...backup }));
}
/** A change to the wallet: back up a moment later. */
function mockBackupSoon() {
  if (status !== "unlocked") return;
  setBackup({ pending: true });
  setTimeout(() => setBackup({ pending: false, lastBackupAt: now(), lastError: null, relays: MOCK_RELAYS }), 1500);
}
const MOCK_RESTORED: RestoreResult = { found: true, version: 1_761_000_000, backedUpAt: now() - 3 * 86_400, accounts: 4, labels: 12, error: null };

let accounts: AccountInfo[] = [];
/** Private accounts, by PIN; and the PIN that's open. */
const privateSets = new Map<string, AccountInfo[]>();
const privateModules = new Map<string, import("./types").InstalledModule[]>();
let privatePin: string | null = null;
const privateSet = () => (privatePin === null ? [] : (privateSets.get(privatePin) ?? []));
let activity: Payment[] = [];
const mockUtxos = new Map<string, import("./types").Utxo[]>();

function seedDemo() {
  accounts = [
    {
      id: "spending",
      name: "Spending",
      rail: "spark",
      custody: { type: "hot" },
      balance: { confirmed: 184_210, pendingIn: 0, pendingOut: 0 },
      receives: ["sparkAddress", "bolt11", "bitcoinAddress"],
      pays: ["sparkAddress", "bolt11", "bolt12", "lightningAddress", "lnurl", "bitcoinAddress"],
    },
    {
      id: "hw-1",
      name: "Cold storage",
      rail: "onchain",
      custody: { type: "hardware", device: DEMO_HW === "Sessions Signer" ? DEMO_HW : "SeedSigner", fingerprint: "a1b2c3d4" },
      balance: { confirmed: 4_250_000, pendingIn: 120_000, pendingOut: 0 },
      receives: ["bitcoinAddress"],
      pays: ["bitcoinAddress"],
      group: "hw:a1b2c3d4",
      accountIndex: 0,
    },
    {
      id: "hw-2",
      name: "Kids' savings",
      rail: "onchain",
      custody: { type: "hardware", device: DEMO_HW === "Sessions Signer" ? DEMO_HW : "SeedSigner", fingerprint: "a1b2c3d4" },
      balance: { confirmed: 610_000, pendingIn: 0, pendingOut: 0 },
      receives: ["bitcoinAddress"],
      pays: ["bitcoinAddress"],
      group: "hw:a1b2c3d4",
      accountIndex: 1,
    },
  ];
  // Preview (?mintdown=1): an ecash account whose mint can't be reached.
  if (typeof location !== "undefined" && /[?&]mintdown=1/.test(location.search)) {
    accounts.push({ ...accounts[0], id: "ecash", name: "Ecash", rail: "ecash", custody: { type: "mint", url: "https://mint.minibits.cash/Bitcoin" }, receives: ["bolt11"], pays: ["bolt11"] });
  }
  // Preview (?liquid=1): a Liquid account with some L-BTC. ?liquid=swaps:
  // no account, "Liquid swaps" on for Spending. ?liquid=empty: a new one.
  if (liquidPreview() && liquidPreview() !== "swaps") {
    accounts.push(mockLiquidAccount(liquidPreview() === "empty" ? 0 : 412_500));
    mockLiquid.account = true;
    if (!layout.modules.some((m) => m.id === "liquid:liquid")) layout = { ...layout, advanced: true, modules: [...layout.modules, { id: "liquid:liquid", size: "small" }] };
  }
  if (liquidPreview() === "swaps") mockLiquid.swaps = ["spending"];
  // Preview (?watch=1|other|vault|group): a watch-only account to connect a
  // device to. other: the device turns out to hold a different wallet.
  // vault: a watched vault (never offered). group: the device already has a card.
  if (watchPreview()) {
    if (watchPreview() !== "group") accounts = accounts.filter((x) => !x.id.startsWith("hw-"));
    accounts.push({ id: "watch-1", name: "Trezor savings", rail: "onchain", custody: { type: "watchOnly" }, balance: { confirmed: 2_450_000, pendingIn: 0, pendingOut: 0 }, receives: ["bitcoinAddress"], pays: [] });
    layout = { ...layout, modules: [...layout.modules.filter((m) => watchPreview() === "group" || !m.id.startsWith("hardware:")), { id: "watch:watch-1", size: "small" }] };
  }
  // Preview (?hwsuggest=1): a Basic wallet as a new one starts, with over a
  // million sats in Spending and no hardware wallet. ?hwsuggest=new: the same, nearly empty.
  const hw = typeof location !== "undefined" ? /[?&]hwsuggest=(1|new)/.exec(location.search) : null;
  if (hw) {
    accounts = accounts.filter((x) => x.id === "spending");
    accounts[0].balance.confirmed = hw[1] === "new" ? 21_000 : 1_240_000;
    layout = { ...layout, advanced: false, modules: [{ id: "balance", size: "large" }, { id: "spending", size: "medium" }, { id: "pay-receive", size: "medium" }, { id: "activity", size: "large" }] };
  }
  // Preview (?inherit=…): an inheritance vault, as its owner or its heir.
  if (inheritPreview()) seedInherit(inheritPreview()!);
  // Preview (?gonevault): an heir's phone, all keys in, whose organizer has deleted the vault.
  if (GONE_VAULT) {
    const slots = [
      { holder: MOM, label: "Sam's phone" },
      { holder: MOM, label: "Sam's Ledger" },
      { holder: ME, label: "Ben" },
    ];
    const filled = (fp: string, device: string) => ({ key: fakeKey(fp), fingerprint: fp, device, confirmed: false });
    groups.set("g-gone", {
      vault: { groupId: "g-gone", name: "Sam's vault", threshold: 2, total: 3, creator: false, proposal: "p1", account: null, names: { [ME]: "Ben", [MOM]: "Sam" }, created: now(), myDevice: null, timer: 52_560 },
      members: [ME],
      code: null,
      setup: { proposal: { id: "p1", name: "Sam's vault", threshold: 2, slots, network: "bitcoin", timer: 52_560 }, proposer: MOM, slots: [{ ...slots[0], ...filled("5c9e228d", "This phone") }, { ...slots[1], ...filled("a1b2c3d4", "Ledger") }, { ...slots[2], ...filled("0f056943", "This phone") }], descriptor: null, hash: null, firstAddress: null, finalized: false, ready: false, problems: [] },
      waiting: [],
    });
  }
  // Preview (?slowkey): an inheritance vault mid set-up, where this phone's own key hasn't reached the group yet.
  if (typeof location !== "undefined" && /[?&]slowkey\b/.test(location.search)) {
    const slots = [
      { holder: ME, label: "Ben's phone" },
      { holder: ME, label: "Ben's Ledger" },
      { holder: MOM, label: "Sam" },
    ];
    const filled = (fp: string, device: string) => ({ key: fakeKey(fp), fingerprint: fp, device, confirmed: false });
    groups.set("g-slowkey", {
      vault: { groupId: "g-slowkey", name: "Family vault", threshold: 2, total: 3, creator: true, proposal: "p1", account: null, names: { [ME]: "Ben", [MOM]: "Sam" }, created: now(), myDevice: "Ledger", timer: 52_560 },
      members: [ME, MOM],
      code: null,
      setup: {
        proposal: { id: "p1", name: "Family vault", threshold: 2, slots, network: "bitcoin", timer: 52_560 },
        proposer: ME,
        // With &stuck: every key is in and the vault never finishes (the other phone deleted it).
        slots: [/[?&]stuck\b/.test(location.search) ? { ...slots[0], ...filled("a1b2c3d4", "This phone") } : { ...slots[0], key: null, fingerprint: null, device: null, confirmed: false }, { ...slots[1], ...filled("5c9e228d", "Ledger") }, { ...slots[2], ...filled("0f056943", "This phone") }],
        descriptor: null, hash: null, firstAddress: null, finalized: false, ready: false, problems: [],
      },
      waiting: [],
    });
    layout = { ...layout, advanced: true };
  }
  const t = now();
  // Preview (?silent=on|off|scan|error): a hot on-chain account, with
  // silent payments in that state.
  if (silentPreview()) {
    accounts.splice(1, 0, {
      id: "savings",
      name: "Savings",
      rail: "onchain",
      custody: { type: "hot" },
      balance: { confirmed: 1_264_500, pendingIn: 0, pendingOut: 0 },
      receives: ["bitcoinAddress"],
      pays: ["bitcoinAddress"],
      accountIndex: 0,
    });
    mockSilent.on = silentPreview() !== "off";
    mockSilent.account = "savings";
    mockSilent.since = silentPreview() === "scan" ? Date.now() : 0;
  }
  activity = [
    ...(silentPreview() && silentPreview() !== "off"
      ? [
          p("s1", "savings", "incoming", 50_000, 0, "silentPayment", t - 7_200, "Donation"),
          p("s2", "savings", "incoming", 900_000, 0, "bitcoinAddress", t - 86_400, "From Kraken"),
          p("s3", "savings", "incoming", 14_500, 0, "silentPayment", t - 3 * 86_400, "Tip jar"),
          p("s4", "savings", "outgoing", 200_000, 310, "bitcoinAddress", t - 7 * 86_400, "To cold storage"),
        ]
      : []),
    ...(liquidPreview() === "1"
      ? [
          p("l1", "liquid", "internal", 100_000, 26, "liquidAddress", t - 5_400, "Swapped to Spending"),
          p("l2", "liquid", "incoming", 250_000, 0, "liquidAddress", t - 86_400, null),
          p("l3", "liquid", "incoming", 262_500, 0, "liquidAddress", t - 4 * 86_400, "Swapped from Spending"),
        ]
      : []),
    p("a1", "spending", "outgoing", 4_800, 0, "bolt11", t - 3_600, "Coffee at Analog"),
    p("a2", "hw-1", "incoming", 120_000, 0, "bitcoinAddress", t - 7_200, null, "pending"),
    p("a3", "spending", "incoming", 21_000, 0, "lightningAddress", t - 86_400, "Zap from Bitcast listener"),
    p("a4", "hw-1", "internal", 150_000, 412, "bitcoinAddress", t - 3 * 86_400, "Transferred to Spending"),
    p("a5", "spending", "outgoing", 63_000, 12, "bolt11", t - 6 * 86_400, "Sat Market vendor"),
  ];
}

function p(
  id: string,
  account: string,
  direction: Payment["direction"],
  amountSat: number,
  feeSat: number,
  method: Method,
  timestamp: number,
  description: string | null,
  status: Payment["status"] = "complete",
): Payment {
  return { id, account, direction, amountSat, feeSat, method, timestamp, description, status };
}

let mockLnAddress: LightningAddress | null = null;
/** One deposit stuck over the automatic claim-fee limit, so the UI can be built. */
/** Preview: funds that left Spending for the chain (?recoverable=1). */
let mockRecoverable = typeof location !== "undefined" && /[?&]recoverable=1/.test(location.search) ? 41_250 : 0;

let mockDeposits: Deposit[] = [
  {
    txid: "5e3b7c1f0a9d2e4b6c8a1f3e5d7b9c0a2e4f6a8c0e2d4b6a8c0e2f4a6c8e0d2b",
    vout: 1,
    amountSat: 85_000,
    confirmations: 4,
    confirmationsNeeded: 3,
    status: "needsApproval",
    claimFeeSat: 1_200,
    instantFeeSat: null,
    instantConfirmations: null,
    error: "Claiming it costs 1200 sats in network fees right now, more than the automatic limit. Approve the fee to claim it, or wait for fees to drop.",
    refundTxid: null,
  },
];
/** Pretend Tor: takes four seconds to connect. Like the real one, it follows the setting when the wallet is unlocked. */
const mockTor: { since: number | null } = { since: null };
const mockPayjoin = new Set<string>();

const mockElectrumDefaults = [
  "ssl://electrum.blockstream.info:50002",
  "ssl://fulcrum.bullbitcoin.com:50002",
  "ssl://electrum2.bluewallet.io:443",
  "ssl://electrum.acinq.co:50002",
];
let mockNodes: NodeList = { saved: [], current: null };
/** `?liquid=1|empty|swaps` in the address: preview a Liquid account, or the switch on Spending. */
function liquidPreview(): "1" | "empty" | "swaps" | null {
  const m = typeof location !== "undefined" ? /[?&]liquid=(1|empty|swaps)/.exec(location.search) : null;
  return (m?.[1] as "1" | "empty" | "swaps" | undefined) ?? null;
}
const mockLiquid: { account: boolean; swaps: string[] } = { account: false, swaps: [] };
function mockLiquidAccount(sats: number): AccountInfo {
  return { id: "liquid", name: "Liquid", rail: "liquid", custody: { type: "hot" }, balance: { confirmed: sats, pendingIn: 0, pendingOut: 0 }, receives: ["liquidAddress"], pays: ["liquidAddress"] };
}
/** Indra's terms on 16 Dec 2026: 0.25% + 21 sats, 1,000 to 1,000,000 per swap. */
function mockSwapEstimate(payMethod: Method, amountSat: number | null): import("./types").SwapEstimate {
  const fixed = payMethod === "liquidAddress" ? 21 : 60;
  const lock = (a: number) => a + Math.ceil(a * 0.0025) + fixed;
  let deliver: number | null = null;
  if (amountSat) {
    if (payMethod === "liquidAddress") {
      let a = Math.floor((amountSat - fixed) / 1.0025);
      while (a > 0 && lock(a) > amountSat) a -= 1;
      while (lock(a + 1) <= amountSat) a += 1;
      deliver = a > 0 ? a : null;
    } else {
      const d = amountSat - Math.ceil(amountSat * 0.0025) - fixed;
      deliver = d > 0 ? d : null;
    }
  }
  const [minSat, maxSat] = payMethod === "liquidAddress" ? [lock(1_000), 1_000_000] : [1_000, 1_000_000];
  return { provider: "Indra", minSat, maxSat, feePercent: 0.25, feeSat: amountSat && deliver ? amountSat - deliver : null, deliverSat: deliver };
}

/** `?silent=on|off|scan|error` in the address: preview silent payments in that state. */
function silentPreview(): "on" | "off" | "scan" | "error" | null {
  const m = typeof location !== "undefined" ? /[?&]silent=(on|off|scan|error)/.exec(location.search) : null;
  return m ? (m[1] as "on" | "off" | "scan" | "error") : null;
}
const MOCK_SP = "sp1qqgste7k9hx0qftg6qmwlkqtwuy6cycyavzmzj85c6qdfhjdpdjtdgqjuexzk6murw56suy3e0rd2cgqvycxttddwsvgxe2usfpxumr70xc9pkqwv";
const mockSilent: { on: boolean; account: string | null; ownServer: string | null; since: number } = { on: false, account: null, ownServer: null, since: 0 };
function mockSilentView(): import("./types").SilentView {
  const hot = accounts.filter((a) => a.rail === "onchain" && a.custody.type === "hot").map((a) => ({ id: a.id, name: a.name }));
  const account = hot.find((a) => a.id === mockSilent.account)?.id ?? hot[0]?.id ?? null;
  // Switched on a moment ago: a scan that takes six seconds.
  const scanning = mockSilent.on && mockSilent.since > 0 ? Math.min(100, Math.floor((Date.now() - mockSilent.since) / 60)) : 100;
  const failed = mockSilent.on && (silentPreview() === "error" || /nowhere/.test(mockSilent.ownServer ?? ""));
  return {
    on: mockSilent.on,
    account,
    accounts: hot,
    ownServer: mockSilent.ownServer,
    publicServer: "frigate.2140.dev",
    status: account
      ? {
          on: mockSilent.on,
          address: MOCK_SP,
          server: mockSilent.ownServer ?? "ssl://frigate.2140.dev:50002",
          phase: !mockSilent.on ? "off" : failed ? "error" : scanning < 100 ? "scanning" : "ready",
          percent: mockSilent.on && !failed && scanning < 100 ? scanning : null,
          error: failed ? "timed out connecting" : null,
          startHeight: 980_200,
          scannedTo: 980_206,
          coins: mockSilent.on ? 2 : 0,
          balanceSat: mockSilent.on ? 64_500 : 0,
        }
      : null,
  };
}

let mockPos: PosSettings = {
  enabled: false,
  currency: "",
  items: [],
  lightning: { on: true, account: null },
  onchain: { on: true, account: null },
};

let mockSettings: Settings = {
  esploraUrl: null,
  electrumUrl: null,
  chainServer: mockElectrumDefaults[0],
  defaultElectrumServers: mockElectrumDefaults,
  hasBreezKey: true,
};

let layout: Layout = {
  version: 1,
  advanced: false,
  modules: [
    { id: "balance", size: "large" },
    { id: "pay-receive", size: "medium" },
    { id: "activity", size: "large" },
    { id: "hardware:hw-1", size: "small" },
    { id: "spending", size: "medium" },
  ],
};

function parseMock(input: string): PaymentRequest {
  const s = input.trim();
  const l = s.toLowerCase();
  if (l.startsWith("bitcoin:")) {
    const [addr, q = ""] = s.slice(8).split("?");
    const params = new URLSearchParams(q);
    const amount = params.get("amount");
    const opts: PaymentRequest[] = [];
    const ln = params.get("lightning");
    if (ln) opts.push({ type: "bolt11", invoice: ln.toLowerCase() });
    if (addr) opts.push({ type: "bitcoinAddress", address: addr, amountSat: amount ? Math.round(parseFloat(amount) * 1e8) : null });
    if (opts.length === 1) return opts[0];
    if (opts.length > 1) return { type: "unified", options: opts };
  }
  if (l.startsWith("lightning:")) return parseMock(s.slice(10));
  if (/^cashu[ab]/.test(l)) return { type: "cashuToken", token: s };
  if (/^ln(bc|tb|tbs|bcrt)/.test(l)) return { type: "bolt11", invoice: l };
  if (l.startsWith("lno1")) return { type: "bolt12", offer: l };
  if (l.startsWith("lnurl1")) return { type: "lnurl", lnurl: l };
  if (/^(sp|spt|sprt)1/.test(l)) return { type: "sparkAddress", address: l };
  if (/^(lq1|ex1|vjl)/.test(l)) return { type: "liquidAddress", address: s };
  if (/^(bc1|[13])[a-z0-9]{20,}/i.test(s)) return { type: "bitcoinAddress", address: s };
  if (/^[^@\s]+@[^@\s]+\.[a-z]{2,}$/.test(l)) return { type: "lightningAddress", address: l };
  throw "Couldn't recognise that payment request";
}

function method(r: PaymentRequest): Method | null {
  return r.type === "unified" ? null : r.type;
}

const RANK: Method[] = ["sparkAddress", "bolt11", "bolt12", "lightningAddress", "lnurl", "cashuToken", "liquidAddress", "bitcoinAddress"];

function planPayment(from: AccountInfo, req: PaymentRequest, amount: number): Plan | null {
  const options = req.type === "unified" ? req.options : [req];
  const sorted = [...options].sort((a, b) => RANK.indexOf(method(a)!) - RANK.indexOf(method(b)!));
  for (const o of sorted) {
    const m = method(o);
    if (m && from.pays.includes(m)) return { legs: [{ type: "toExternal", from: from.id, request: o }], amountSat: amount };
  }
  for (const o of sorted) {
    // A Liquid address, from an account with "Liquid swaps" on.
    if (o.type === "liquidAddress" && from.pays.includes("bolt11") && mockLiquid.swaps.includes(from.id)) {
      return { legs: [{ type: "viaSwap", from: from.id, provider: "Indra", payMethod: "bolt11", request: o }], amountSat: amount };
    }
    // A Lightning invoice, from the Liquid account.
    if (o.type === "bolt11" && from.rail === "liquid") {
      return { legs: [{ type: "viaSwap", from: from.id, provider: "Indra", payMethod: "liquidAddress", request: o }], amountSat: amount };
    }
  }
  return null;
}

function bolt11Amount(inv: string): number | null {
  const m = /^ln(?:bcrt|tbs|tb|bc)(\d+)([munp]?)1/.exec(inv);
  if (!m) return null;
  const n = Number(m[1]);
  const mult = { "": 1e8, m: 1e5, u: 100, n: 0.1, p: 0.0001 }[m[2] as "" | "m" | "u" | "n" | "p"];
  return Math.floor(n * mult);
}

function requestAmount(r: PaymentRequest): number | null {
  if (r.type === "bitcoinAddress" || r.type === "liquidAddress") return r.amountSat ?? null;
  if (r.type === "bolt11") return bolt11Amount(r.invoice);
  if (r.type === "unified") return r.options.map(requestAmount).find((a) => a != null) ?? null;
  return null;
}

function legFrom(l: Leg) {
  return l.from;
}

function settle(first: Leg, rest: Leg[], paid: number, fee: number, amount: number) {
  const from = find(first.from);
  from.balance.confirmed -= paid + fee;
  const last = rest.length ? rest[rest.length - 1] : first;
  if (last.type === "toAccount" || last.type === "swapToAccount") find(last.to).balance.confirmed += amount;
  const pay = p(
    `x${Date.now()}`,
    from.id,
    last.type === "toAccount" || last.type === "swapToAccount" ? "internal" : "outgoing",
    amount,
    fee,
    first.type === "toAccount" ? first.method : first.type === "viaSwap" ? "liquidAddress" : first.type === "swapToAccount" ? first.payMethod : (method(first.request) ?? "bolt11"),
    now(),
    // A private account is never named in a payment's record (the wallet itself records none).
    last.type === "toAccount" ? (privateSet().some((x) => x.id === last.to) ? null : `Transferred to ${find(last.to).name}`) : last.type === "swapToAccount" ? `Swapped to ${find(last.to).name}` : null,
    from.rail === "onchain" ? "pending" : "complete",
  );
  activity.unshift(pay);
  return { payments: [pay], awaitingSignature: null, remaining: [], amountSat: amount };
}

function watchPreview(): "1" | "other" | "vault" | "group" | null {
  const m = typeof location !== "undefined" ? /[?&]watch=(1|other|vault|group)/.exec(location.search) : null;
  return (m?.[1] as "1" | "other" | "vault" | "group" | undefined) ?? null;
}
function find(id: string) {
  const a = accounts.find((x) => x.id === id) ?? privateSet().find((x) => x.id === id);
  if (!a) throw `Account not found: ${id}`;
  return a;
}

let linkStarted = 0;
const ledgerListeners = new Set<(s: import("./types").LedgerState) => void>();
let mockPrivate: import("./types").PrivateQuote | null = null;
let mockDevices: import("./types").LinkedDevice[] = [{ id: "me", name: "Android phone", kind: "phone", seenAt: Math.floor(Date.now() / 1000), thisDevice: true }];


// --- Spend (pretend shop, pretend cards) -------------------------------------
const spendListeners = new Set<(r: { ok: boolean; error: string | null }) => void>();
// BTC Map, pretend: a handful of made-up places around downtown Calgary.
let btcmapSynced = 0;
const BTC_PLACES: { id: number; name: string; icon: string; kind: BtcKind; lat: number; lon: number; verified: string | null }[] = [
  { id: 1, name: "Brew Lane Coffee", icon: "local_cafe", kind: "food", lat: 51.0469, lon: -114.0688, verified: "2026-11-12" },
  { id: 2, name: "Night Market Tacos", icon: "restaurant", kind: "food", lat: 51.0431, lon: -114.0792, verified: "2026-10-02" },
  { id: 3, name: "Corner Barber", icon: "content_cut", kind: "services", lat: 51.0372, lon: -114.0629, verified: "2026-07-01" },
  { id: 4, name: "Harbour Hardware", icon: "hardware", kind: "shops", lat: 51.0551, lon: -114.0851, verified: "2024-03-19" },
  { id: 5, name: "Riverside Bitcoin ATM", icon: "local_atm", kind: "atm", lat: 51.0452, lon: -114.0468, verified: "2026-11-01" },
  { id: 6, name: "Sunday Makers Market", icon: "storefront", kind: "shops", lat: 51.0331, lon: -114.0905, verified: "2026-11-27" },
  { id: 7, name: "Foothills Bitcoin ATM", icon: "local_atm", kind: "atm", lat: 51.0808, lon: -114.1302, verified: null },
  { id: 8, name: "Bow Valley Guesthouse", icon: "hotel", kind: "stay", lat: 51.1784, lon: -115.5708, verified: "2026-05-20" },
];

function btcNear(lat: number, lon: number): BtcPlace[] {
  const rad = (d: number) => (d * Math.PI) / 180;
  return BTC_PLACES.map((p) => {
    const dp = rad(p.lat - lat);
    const dl = rad(p.lon - lon);
    const a = Math.sin(dp / 2) ** 2 + Math.cos(rad(lat)) * Math.cos(rad(p.lat)) * Math.sin(dl / 2) ** 2;
    const distanceM = Math.round(2 * 6_371_008.8 * Math.asin(Math.min(1, Math.sqrt(a))));
    const y = Math.sin(dl) * Math.cos(rad(p.lat));
    const x = Math.cos(rad(lat)) * Math.sin(rad(p.lat)) - Math.sin(rad(lat)) * Math.cos(rad(p.lat)) * Math.cos(dl);
    const bearing = Math.round(((Math.atan2(y, x) * 180) / Math.PI + 360) % 360) % 360;
    const fresh = !!p.verified && Date.now() - Date.parse(p.verified) < 365 * 86_400_000;
    return { ...p, distanceM, bearing, fresh };
  }).sort((a, b) => a.distanceM - b.distanceM);
}

let spendSignedIn = false;
// Freedomia, pretend: two made-up cards once "signed in".
let freedomia: FreedomiaView = { signedIn: false, cards: [], total: null, updatedAt: 0 };
const freedomiaListeners = new Set<(r: { reached: boolean }) => void>();
// Bitcoin Well, pretend: whatever the form saved, checked roughly the way the app checks it.
const NO_WELL: BitcoinWellView = { setUp: false, welltag: "", sellAddress: null, buysTo: null, bankApp: null, buysAddress: null, sell: null, payees: [] };
// Bill payees in the preview. `?bills=1`: three payees and some history. `?bills=changed`: the first one's
// address is not the one confirmed here. `?bills=new`: the first one arrived from a linked device.
const billsFlag = typeof location !== "undefined" ? new URLSearchParams(location.search).get("bills") : null;
const WELL_DAY = 86_400;
const wellNow = () => Math.floor(Date.now() / 1000);
const wellSaved = (id: string, name: string, biller: string, address: string, lastPaid: number | null, payments: number): WellSaved => ({
  id, name, biller, address, standing: "confirmed", confirmed: { address, at: wellNow() - 24 * WELL_DAY }, changedAt: wellNow() - 24 * WELL_DAY, lastPaid, payments,
});
const MOCK_PAYEES: WellSaved[] = [
  wellSaved("p1", "Power", "Prairie Power", "3Fq9LmR2vXc8dW5hGs1pN4kTz81Wd", wellNow() - 14 * WELL_DAY, 3),
  wellSaved("p2", "Credit card", "Maple Rewards card", "3LkP7xQ2mNc5bT8vR1wZ4hY9aVd2Q", wellNow() - 23 * WELL_DAY, 1),
  wellSaved("p3", "Phone", "Northline Mobile", "bc1q9h7c4m2xk8w5t3r6n0p1s4d7f2g5j8l3z6v9bq", null, 0),
];
const wellHistory: WellBillPayment[] = [
  { payee: "p1", address: MOCK_PAYEES[0].address, at: wellNow() - 14 * WELL_DAY, sats: 173_180, fiatCents: 12_000, currency: "CAD", account: "spending", accountName: "Spending", payment: "9f2c41d7a8e05b63c1f4072d9ab35e88416c0d2fb7a913e5c6048d17f2ab9e34" },
  { payee: "p1", address: MOCK_PAYEES[0].address, at: wellNow() - 42 * WELL_DAY, sats: 168_400, fiatCents: 18_460, currency: "USD", account: "spending", accountName: "Spending", payment: "4b1e0c97d2a3f5e86170b9c4d3e2f1a05968c7b4a3d2e1f0c9b8a7d6e5f4c3b2" },
  { payee: "p1", address: MOCK_PAYEES[0].address, at: wellNow() - 72 * WELL_DAY, sats: 181_950, fiatCents: 19_940, currency: "USD", account: "spending", accountName: "Spending", payment: null },
  { payee: "p2", address: MOCK_PAYEES[1].address, at: wellNow() - 23 * WELL_DAY, sats: 412_000, fiatCents: 28_900, currency: "CAD", account: "spending", accountName: "Spending", payment: null },
];
const mockAddress = (typed: string): string => {
  const a = typed.trim().replace(/^bitcoin:/i, "").split("?")[0];
  if (!/^(bc1[a-z0-9]{20,70}|[13][a-zA-Z0-9]{24,34})$/.test(a)) throw new Error("That isn't a bitcoin address. Copy it again from Bitcoin Well");
  return a;
};
/** Pretend apps on a pretend phone (a computer has none; the preview shows them on a phone-sized screen). */
const MOCK_APPS = [
  { package: "ca.example.alpinecu", label: "Alpine Credit Union" },
  { package: "com.example.calendar", label: "Calendar" },
  { package: "com.example.camera", label: "Camera" },
  { package: "com.example.maps", label: "Maps" },
  { package: "ca.example.northerntrust", label: "Northern Trust Mobile" },
  { package: "com.example.photos", label: "Photos" },
  { package: "ca.example.prairiebank", label: "Prairie Bank" },
  { package: "org.example.signal", label: "Signal" },
];
let bitcoinwell: BitcoinWellView = billsFlag ? { ...NO_WELL, payees: structuredClone(MOCK_PAYEES), sell: wellSaved("sell", "", "", "3Jw7HcP5nYt2aL8mVx0bK9sQe46Ra", null, 0) } : NO_WELL;
if (billsFlag === "changed") bitcoinwell.payees[0] = { ...bitcoinwell.payees[0], address: "3Jw7HcP5nYt2aL8mVx0bK9sQe46Ra", standing: "changed", changedAt: wellNow() - 3600 };
if (billsFlag === "new") bitcoinwell.payees[0] = { ...bitcoinwell.payees[0], standing: "new", confirmed: null };
/** Change one saved address (a payee's or the sell address) in the pretend state. */
function wellPatch(id: string, f: (s: WellSaved) => WellSaved): BitcoinWellView {
  if (id === "sell") bitcoinwell = { ...bitcoinwell, sell: bitcoinwell.sell ? f(bitcoinwell.sell) : null };
  else bitcoinwell = { ...bitcoinwell, payees: bitcoinwell.payees.map((p) => (p.id === id ? f(p) : p)) };
  return bitcoinwell;
}

// Hodl Hodl in the preview: a few sellers and a trade that moves along by itself.
const HODL_SITE = { keysPage: "https://accounts.hodlhodl.com/accounts/edit", site: "https://hodlhodl.com" };
let hodl: HodlView = { connected: false, login: null, hasSignatureKey: false, account: null, currency: null, backupOk: true, ...HODL_SITE };
const hodlTrader = (login: string, rating: number | null, trades: number, more: Partial<HodlTrader> = {}): HodlTrader => ({
  login, rating, trades, online: "online", verified: false, strongHodler: false, averagePaymentMinutes: 9, averageReleaseMinutes: 12, daysSinceLastTrade: 1, blockedBy: 0, country: "Canada", url: null, ...more,
});
const hodlOffer = (id: string, trader: HodlTrader, premiumPercent: number, min: number, max: number, methods: string[], more: Partial<HodlOffer> = {}): HodlOffer => ({
  id, version: "1", currency: "CAD", price: Math.round(126_400 * (1 + premiumPercent / 100)), premiumPercent, rateSource: "Kraken", min, max, firstTradeLimit: null,
  title: "Fast release, weekdays and evenings", description: "Send from an account in your own name. No third-party payments. I release as soon as the transfer lands, usually within minutes.",
  paymentWindowMinutes: 90, confirmations: 1, workingNow: true, experiencedOnly: false, country: "Canada", feeRate: null,
  side: "sell", methods: [],
  instructions: methods.map((method, i) => ({ id: `${id}-${i}`, version: "1", methodId: String(125 + i), method, kind: "Bank wire" })), trader, ...more,
});
/** People buying: they pay under the market, by a kind of payment (no instructions of their own). */
const hodlBuyer = (id: string, trader: HodlTrader, premiumPercent: number, min: number, max: number, methods: string[]): HodlOffer =>
  hodlOffer(id, trader, premiumPercent, min, max, [], { side: "buy", methods: methods.map((name) => ({ id: name === "Interac e-Transfer" ? "125" : "126", name, kind: "Online payment system" })), title: "Buying daily", description: "I pay by e-Transfer within the hour. Release once it lands, please." });
const HODL_BUYERS: HodlOffer[] = [
  hodlBuyer("mockS1", hodlTrader("maple_stack", 1, 87, { verified: true, averagePaymentMinutes: 14 }), -1.2, 100, 2500, ["Interac e-Transfer"]),
  hodlBuyer("mockS2", hodlTrader("yyc_hodler", 1, 12), -2.0, 200, 1000, ["Interac e-Transfer"]),
  hodlBuyer("mockS3", hodlTrader("prairiecoin", 0.96, 431, { verified: true }), -3.5, 500, 20000, ["Interac e-Transfer", "Wise"]),
  hodlBuyer("mockS4", hodlTrader("satsquatch", 0.94, 39, { online: "recently_online" }), -4.0, 2000, 100000, ["Wise"]),
];
/** One that isn't in any list: only its link finds it. */
const HODL_UNLISTED = hodlOffer("fMME76tlxVrnMSTZ", hodlTrader("northpine", 1, 431, { verified: true }), 5.5, 400, 3000, ["Interac e-Transfer"]);
const HODL_MY_INSTRUCTIONS = [
  { id: "213", version: "8tf9y0", methodId: "125", name: "My e-Transfer", details: "Send to ben@example.ca. Auto-deposit is on: no question needed." },
  { id: "214", version: "8upiao", methodId: "125", name: "Business e-Transfer", details: "Send to pay@example.ca." },
];
const HODL_OFFERS: HodlOffer[] = [
  hodlOffer("mockA1", hodlTrader("northern_stack", 0.99, 412, { verified: true, averageReleaseMinutes: 6 }), 1.8, 100, 3000, ["Interac e-Transfer"]),
  hodlOffer("mockB2", hodlTrader("prairie_sats", 1, 96, { online: "recently_online" }), 2.4, 50, 1500, ["Interac e-Transfer", "Wise"]),
  hodlOffer("mockC3", hodlTrader("maple_hodl", 0.97, 1280, { verified: true, blockedBy: 3 }), 2.9, 200, 10000, ["Interac e-Transfer", "Bank wire", "Cash deposit"]),
  hodlOffer("mockD4", hodlTrader("quiet_miner", null, 0, { online: "offline", averageReleaseMinutes: null }), 3.5, 20, 400, ["Wise"], { title: null, description: null }),
];
type MockTrade = { trade: HodlTrade; at: number; paidAt: number | null; lockedAt?: number | null };
const hodlTrades: MockTrade[] = [];
// ── RoboSats (preview only: a made-up coordinator that moves a trade along by the clock) ──
// `?robo=notor`: Tor never connects. `?robo=slow`: Tor takes 12 seconds.
// `?robo=trade`: a sell already in the chat. `?robo=offer`: an offer already up.
const roboFlag = typeof location !== "undefined" ? new URLSearchParams(location.search).get("robo") : null;
const roboBorn = Date.now();
const ROBO_PRICE = 140_550;
const roboTorAt = { since: null as number | null };
interface MockRobo {
  brief: RoboBrief;
  order: RoboOrder;
  bondAt: number | null;
  escrowAt: number | null;
  alert: boolean;
  /** When the current step began (ms): the made-up other side moves a few seconds later. */
  stepAt: number;
  chat: RoboChatMessage[];
  invoiced: boolean;
}
const roboTrades: MockRobo[] = [];
const delay = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const roboNow = () => Math.floor(Date.now() / 1000);
function roboOrder(over: Partial<RoboOrder>): RoboOrder {
  return {
    id: 0, status: 0, kind: 0, currency: 6, amount: null, hasRange: false, minAmount: null, maxAmount: null, paymentMethod: "Interac e-Transfer", premium: 2.1, priceNow: ROBO_PRICE,
    satoshisNow: 0, expiresAt: new Date(Date.now() + 3 * 3600_000).toISOString(), escrowDuration: 10800, bondSize: 3, isMaker: false, isTaker: false, isBuyer: false, isSeller: false,
    makerNick: "", takerNick: "", statusMessage: "", makerLocked: false, takerLocked: false, escrowLocked: false, isFiatSent: false, pendingCancel: false, askedForCancel: false,
    statementSubmitted: false, tradeSatoshis: 0, bondInvoice: "", bondSatoshis: 0, escrowInvoice: "", escrowSatoshis: 0, invoiceAmount: 0, failureReason: "", expiryMessage: "",
    tradeFeePercent: 0.175, numSatoshis: 0, sentSatoshis: 0, ...over,
  };
}
const ROBO_BOOK: RoboOffer[] = [
  { nick: "QuietHeron482", kind: 0, amount: null, min: 100, max: 400, premium: 2.1, bond: 3, c: ["temple", "Temple of Sats"] },
  { nick: "BrassLantern019", kind: 0, amount: 250, min: null, max: null, premium: 1.6, bond: 3, c: ["lake", "TheBigLake"] },
  { nick: "MellowComet770", kind: 0, amount: null, min: 50, max: 1000, premium: 0.8, bond: 5, c: ["temple", "Temple of Sats"] },
  { nick: "PaperFalcon305", kind: 0, amount: 600, min: null, max: null, premium: 0, bond: 3, c: ["bazaar", "LibreBazaar"] },
  { nick: "AmberOtter118", kind: 1, amount: null, min: 100, max: 400, premium: 1.2, bond: 3, c: ["temple", "Temple of Sats"] },
  { nick: "SilverWren640", kind: 1, amount: 150, min: null, max: null, premium: 2.4, bond: 3, c: ["lake", "TheBigLake"] },
  { nick: "CedarMoth233", kind: 1, amount: null, min: 200, max: 900, premium: 3.5, bond: 5, c: ["bazaar", "LibreBazaar"] },
].map((o, i) => ({
  alias: o.c[0], coordinator: o.c[1], takerFee: 0.00175, id: 9100 + i, kind: o.kind, currency: 6, amount: o.amount, hasRange: o.amount === null, minAmount: o.min, maxAmount: o.max,
  paymentMethod: "Interac e-Transfer", premium: o.premium, price: Math.round(ROBO_PRICE * (1 + o.premium / 100)), satoshisNow: 0, makerNick: o.nick, makerStatus: "Active", bondSize: o.bond,
  escrowDuration: 10800, expiresAt: new Date(Date.now() + 9 * 3600_000).toISOString(),
}));
const roboSats = (fiat: number, premium: number) => Math.round((fiat / (ROBO_PRICE * (1 + premium / 100))) * 1e8);
const roboInvoice = (sats: number) => `lnbc${sats * 10}n1mockrobosats${sats}hold`;
/** Move a made-up trade along: the other side acts a few seconds after each of the person's steps. */
function roboStep(m: MockRobo) {
  const o = m.order;
  const waited = Date.now() - m.stepAt;
  const next = (status: number, more: Partial<RoboOrder> = {}) => {
    Object.assign(o, more, { status });
    m.brief.status = status;
    m.stepAt = Date.now();
  };
  const mine = o.isMaker ? "makerLocked" : "takerLocked";
  if (!o[mine] && m.bondAt && waited > 2500) {
    if (o.isMaker) next(1, { makerLocked: true, bondInvoice: "" });
    else next(o.isSeller ? 6 : 8, { takerLocked: true, makerLocked: true, bondInvoice: "", escrowInvoice: o.isSeller ? roboInvoice(o.escrowSatoshis) : "" });
  } else if (o.status === 1 && o.isMaker && waited > 9000) {
    const amount = o.amount ?? Math.round(((o.minAmount ?? 0) + (o.maxAmount ?? 0)) / 2);
    const sats = roboSats(amount, o.premium);
    m.brief.amount = amount;
    m.brief.sats = sats;
    m.brief.peer = "QuietHeron482";
    next(o.isSeller ? 6 : 8, { amount, hasRange: false, tradeSatoshis: sats, takerNick: "QuietHeron482", takerLocked: true, escrowSatoshis: sats + 270, escrowInvoice: o.isSeller ? roboInvoice(sats + 270) : "", invoiceAmount: o.isSeller ? 0 : sats - 250, expiresAt: new Date(Date.now() + 3 * 3600_000).toISOString() });
  } else if ((o.status === 6 || o.status === 7) && o.isSeller && m.escrowAt && waited > 2500) {
    // The buyer still has to say where their sats go.
    next(8, { escrowLocked: true, escrowInvoice: "" });
  } else if (o.status === 8 && o.isSeller && waited > 6000) {
    next(9);
    m.chat.push({ id: "c1", at: roboNow(), mine: false, text: "Hi! Where should I send the e-Transfer?" });
  } else if (o.status === 8 && o.isBuyer && m.invoiced) {
    // The seller still has to hold the sats.
    next(7);
  } else if (o.status === 7 && o.isBuyer && waited > 6000) {
    next(9, { escrowLocked: true });
    m.chat.push({ id: "c1", at: roboNow(), mine: false, text: "Send it to quiet.heron@example.com and tell me when it's done." });
  } else if (o.status === 9 && o.isSeller && waited > 7000) {
    next(10, { isFiatSent: true });
    m.chat.push({ id: "c9", at: roboNow(), mine: false, text: "Sent. Thanks!" });
  } else if (o.status === 10 && o.isBuyer && waited > 6000) {
    next(13, { numSatoshis: o.invoiceAmount });
  } else if (o.status === 13 && waited > 3500) {
    next(14);
    m.brief.open = false;
    m.brief.ended = roboNow();
  }
}
function roboView(m: MockRobo): RoboTrade {
  roboStep(m);
  return { brief: { ...m.brief }, alias: m.brief.key.split("/")[0], order: { ...m.order }, bondAt: m.bondAt, escrowAt: m.escrowAt, payoutSats: Math.floor(m.order.invoiceAmount * 0.999), routingPpm: 1000, alert: m.alert, retired: !m.brief.open, checkedAt: roboNow() - (roboFlag === "quiet" ? 40 : 0), quick: Date.now() - m.stepAt >= 0 && Date.now() - m.stepAt < 4000 };
}
function roboFind(key: string): MockRobo {
  const m = roboTrades.find((t) => t.brief.key === key);
  if (!m) throw "That trade isn't on this phone";
  return m;
}
function roboStart(alias: string, coordinator: string, id: number, maker: boolean, selling: boolean, amount: number | null, low: number | null, high: number | null, premium: number, bond: number, peer: string, alert: boolean, method: string): MockRobo {
  const top = amount ?? high ?? 0;
  const sats = roboSats(top, premium);
  const bondSats = Math.round((sats * bond) / 100);
  const m: MockRobo = {
    brief: { key: `${alias}/${id}`, coordinator, maker, selling, currency: "CAD", amount, low, high, sats: amount ? sats : 0, peer, status: maker ? 0 : 3, started: roboNow(), ended: null, open: true },
    order: roboOrder({
      id, status: maker ? 0 : 3, kind: maker ? (selling ? 1 : 0) : selling ? 0 : 1, amount, hasRange: amount === null, minAmount: low, maxAmount: high, premium, bondSize: bond, paymentMethod: method,
      isMaker: maker, isTaker: !maker, isSeller: selling, isBuyer: !selling, makerNick: maker ? "BoldKestrel507" : peer, takerNick: maker ? "" : "BoldKestrel507",
      tradeSatoshis: amount ? sats : 0, bondSatoshis: bondSats, bondInvoice: roboInvoice(bondSats), escrowSatoshis: sats + 270, invoiceAmount: selling ? 0 : sats - 250,
      expiresAt: new Date(Date.now() + (maker ? 12 * 3600_000 : 3 * 60_000)).toISOString(),
    }),
    bondAt: null, escrowAt: null, alert, stepAt: Date.now(), chat: [], invoiced: false,
  };
  roboTrades.unshift(m);
  return m;
}
if (roboFlag === "trade" || roboFlag === "flaky" || roboFlag === "quiet") {
  const m = roboStart("temple", "Temple of Sats", 9100, false, true, 200, null, null, 2.1, 3, "QuietHeron482", true, "Interac e-Transfer");
  Object.assign(m.order, { status: 10, takerLocked: true, makerLocked: true, escrowLocked: true, bondInvoice: "", isFiatSent: true });
  m.brief.status = 10;
  m.bondAt = roboNow() - 900;
  m.escrowAt = roboNow() - 800;
  m.chat.push({ id: "a", at: roboNow() - 700, mine: false, text: "Hi! Where should I send the e-Transfer?" }, { id: "b", at: roboNow() - 640, mine: true, text: "ben@example.com, thanks" }, { id: "c", at: roboNow() - 120, mine: false, text: "Sent. Thanks!" });
}
if (roboFlag === "offer") {
  const m = roboStart("temple", "Temple of Sats", 9200, true, true, null, 100, 400, 2, 3, "", true, "Interac e-Transfer");
  Object.assign(m.order, { status: 1, makerLocked: true, bondInvoice: "" });
  m.brief.status = 1;
  m.bondAt = roboNow() - 1100;
  m.stepAt = Date.now() + 3600_000;
}
function roboTorNow() {
  if (roboFlag === "notor") return { state: "failed" as const, progress: 10, error: "Tor couldn't reach the network (preview)" };
  if (roboTorAt.since === null) return { state: "off" as const, progress: 0, error: null };
  const took = Date.now() - roboTorAt.since;
  const need = roboFlag === "slow" ? 12_000 : 3200;
  return took >= need ? { state: "ready" as const, progress: 100, error: null } : { state: "starting" as const, progress: Math.round((took / need) * 100), error: null };
}

/** Moves a trade along with the clock: escrow opens, coins lock, and after "I've paid" the seller releases. */
function hodlTick(m: MockTrade): HodlTrade {
  const t = m.trade;
  const age = (Date.now() - m.at) / 1000;
  if (t.role === "seller") {
    // Selling: the escrow opens, the seller locks (the pretend lock is `hodlLock`), the buyer pays, the seller releases.
    if (t.status === "pending" && age > 4) {
      t.escrow = { ...t.escrow, address: "3MockEscrow1111111111111111111111", witnessScript: "52", index: 66, youConfirmed: true, counterpartyConfirmed: true };
      t.escrowOk = true;
      t.keyOurs = true;
      t.status = "depositing";
    }
    if (t.status === "depositing" && m.lockedAt && Date.now() - m.lockedAt > 5000) {
      t.escrow = { ...t.escrow, confirmations: 1, depositedSat: t.volumeSat, depositTxid: "mock" };
      t.status = "in_progress";
      t.depositSecondsLeft = null;
      t.paymentSecondsLeft = 90 * 60;
    }
    if (t.status === "in_progress" && m.lockedAt && Date.now() - m.lockedAt > 12_000) {
      t.status = "paid";
      t.canBeCanceled = false;
    }
    return { ...t, escrow: { ...t.escrow } };
  }
  if (t.status === "pending" && age > 4) {
    t.escrow = { ...t.escrow, address: "bc1qmockescrow0000000000000000000000000000000000000000000000q", witnessScript: "52", youConfirmed: true, counterpartyConfirmed: true };
    t.escrowOk = true;
    t.status = "depositing";
  }
  if (t.status === "depositing" && age > 12) {
    t.escrow = { ...t.escrow, confirmations: 1, depositedSat: t.volumeSat, depositTxid: "mock" };
    t.status = "in_progress";
    t.paymentSecondsLeft = 90 * 60;
    t.depositSecondsLeft = null;
  }
  if (t.status === "in_progress") t.paymentSecondsLeft = Math.max(0, 90 * 60 - Math.floor(age - 12));
  if (t.status === "paid" && m.paidAt && Date.now() - m.paidAt > 10_000) {
    t.status = "completed";
    t.canBeCanceled = false;
    t.escrow = { ...t.escrow, releasedSat: t.volumeSat, releaseTxid: "mock" };
  }
  return { ...t, escrow: { ...t.escrow } };
}
function hodlFind(id: string): MockTrade {
  const m = hodlTrades.find((x) => x.trade.id === id);
  if (!m) throw new Error("Hodl Hodl doesn't know that trade");
  return m;
}

let spendOrders: SpendOrder[] = [];
const spendChecks = new Map<string, number>();
const SHOP: (GiftProduct & { min: number; max: number; packages: number[]; note: string })[] = [
  { id: "northside-grocer-ca", name: "Northside Grocer", currency: "CAD", inStock: true, categories: ["groceries"], min: 10, max: 500, packages: [10, 25, 50, 100, 200], note: "Groceries in store and online." },
  { id: "brew-lane-coffee-ca", name: "Brew Lane Coffee", currency: "CAD", inStock: true, categories: ["food", "restaurants"], min: 0, max: 0, packages: [5, 10, 25, 50], note: "Coffee and snacks at every Brew Lane." },
  { id: "fuel-and-go-ca", name: "Fuel & Go", currency: "CAD", inStock: true, categories: ["gasoline"], min: 25, max: 250, packages: [25, 50, 100], note: "Fuel, car washes and snacks." },
  { id: "streambox-ca", name: "StreamBox", currency: "CAD", inStock: true, categories: ["streaming"], min: 0, max: 0, packages: [15, 30, 60], note: "Films and series, any device." },
  { id: "harbour-hardware-ca", name: "Harbour Hardware", currency: "CAD", inStock: false, categories: ["home"], min: 0, max: 0, packages: [25, 50, 100], note: "Tools, paint and garden." },
  { id: "skyway-air-ca", name: "Skyway Air", currency: "CAD", inStock: true, categories: ["travel", "flights"], min: 50, max: 1000, packages: [50, 100, 250, 500], note: "Flights across Canada and beyond." },
];
let giftCards: GiftCard[] = [
  { id: "bf-demo-1", source: "bitrefill", orderId: "demo-1", productId: "northside-grocer-ca", name: "Northside Grocer", value: "50", currency: "CAD", code: "6034 9281 5520 7716", pin: "4821", instructions: "Show the code at the till, or enter it at checkout online.", addedAt: now() - 3600, archived: false },
  { id: "bf-demo-2", source: "bitrefill", orderId: "demo-2", productId: "fuel-and-go-ca", name: "Fuel & Go", value: "20", currency: "CAD", link: "https://example.com/card/demo-2", extra: { fallback_link: "https://gift.example.com/giftcards/preview/v3/key_05b77022-c482-4b22-a10a-02bccac6f788" }, instructions: "Open the card's page and show the barcode at the till.", addedAt: now() - 12 * 86_400, archived: false },
  { id: "m-demo-3", source: "manual", name: "Brew Lane Coffee", value: "25", currency: "CAD", code: "9906 1147 3320 5582", addedAt: now() - 19 * 86_400, archived: false },
  { id: "bf-demo-4", source: "bitrefill", orderId: "demo-4", name: "Skyway Air", value: "100", currency: "CAD", code: "SKY-88H2-KQ0P", addedAt: now() - 40 * 86_400, archived: true },
];
function shopItem(id: string) {
  const p = SHOP.find((x) => x.id === id);
  if (!p) throw "That product isn't recognised";
  return p;
}

type MockPrivacy = { hub?: string | null; ecashOff?: boolean; pausedMints?: string[]; wallets?: { id: string; mints: string[] }[] };
function mockPrivacy(): MockPrivacy {
  return (mockPrefs as { privacy?: MockPrivacy }).privacy ?? {};
}

/** As `config::ecash_in_use`: is this ecash account switched on? */
function mockEcashInUse(id: string): boolean {
  const p = mockPrivacy();
  return !p.ecashOff && !(p.pausedMints ?? []).includes(id);
}

/** As `config::ecash_groups`: the ecash accounts (one per mint) as wallets. */
function mockEcashGroups(): { id: string; mints: string[] }[] {
  const all = accounts.filter((a) => a.rail === "ecash").map((a) => a.id);
  const taken = new Set<string>();
  const groups: { id: string; mints: string[] }[] = [];
  for (const w of mockPrivacy().wallets ?? []) {
    const mints = [...new Set(w.mints)].filter((m) => all.includes(m) && !taken.has(m));
    if (!mints.length) continue;
    mints.forEach((m) => taken.add(m));
    groups.push({ id: mints.includes(w.id) ? w.id : mints[0], mints });
  }
  for (const id of all) if (!taken.has(id)) groups.push({ id, mints: [id] });
  return groups.sort((a, b) => all.indexOf(a.id) - all.indexOf(b.id));
}

function mockSetGroups(groups: { id: string; mints: string[] }[]) {
  const privacy = { hub: null, ...mockPrivacy() } as MockPrivacy;
  const wallets = groups.filter((g) => g.mints.length > 1);
  if (wallets.length) privacy.wallets = wallets;
  else delete privacy.wallets;
  mockPrefs = { ...mockPrefs, privacy };
}

/** What the app sees: one account per ecash wallet, its mints added up. */
function mockShownAccounts(): AccountInfo[] {
  const out = accounts.filter((a) => a.rail !== "ecash");
  for (const g of mockEcashGroups()) {
    const live = g.mints.filter(mockEcashInUse).map((m) => accounts.find((a) => a.id === m)!);
    if (!live.length) continue;
    const anchor = accounts.find((a) => a.id === g.id)!;
    out.push({
      ...live[0],
      id: g.id,
      name: anchor.name,
      balance: {
        confirmed: live.reduce((n, a) => n + a.balance.confirmed, 0),
        pendingIn: live.reduce((n, a) => n + a.balance.pendingIn, 0),
        pendingOut: live.reduce((n, a) => n + a.balance.pendingOut, 0),
      },
    });
  }
  return out;
}

/** How often the preview was asked for a past price (the walk checks it is once per line). */
let mockPastPriceAsked = 0;
(globalThis as { __pastPriceAsked?: () => number }).__pastPriceAsked = () => mockPastPriceAsked;
export const mockApi: WalletApi = {
  isMock: true,
  async status() {
    return status;
  },
  async createWallet() {
    await sleep(400);
    seedDemo();
    // A new wallet starts with Spending only.
    accounts = accounts.filter((a) => a.rail === "spark" || (a.rail === "ecash" && /mintdown=1/.test(location.search)));
    accounts.forEach((a) => (a.balance = { confirmed: 0, pendingIn: 0, pendingOut: 0 }));
    activity = [];
    status = "unlocked";
    setBackup({ passkey: false, phrase: false, seedOrigin: "phrase", lastBackupAt: null, lastError: null, relays: [], lastTestedAt: null });
    mockBackupSoon();
    return DEMO_PHRASE;
  },
  async restoreWallet(phrase) {
    await sleep(600);
    if (phrase.trim().split(/\s+/).length < 12) throw "That recovery phrase is too short. It should be 12 or 24 words.";
    seedDemo();
    status = "unlocked";
    setBackup({ passkey: false, phrase: true, seedOrigin: "phrase", lastBackupAt: null, lastError: null, pending: true, relays: [], lastTestedAt: null });
  },
  async passkeySupported() {
    return true;
  },
  async createPasskeyWallet(passcode) {
    if (passcode.length < 6) throw "Use a passcode of at least 6 digits";
    await sleep(900);
    seedDemo();
    accounts = accounts.filter((a) => a.rail === "spark" || (a.rail === "ecash" && /mintdown=1/.test(location.search)));
    accounts.forEach((a) => (a.balance = { confirmed: 0, pendingIn: 0, pendingOut: 0 }));
    activity = [];
    status = "unlocked";
    setBackup({ passkey: true, phrase: false, seedOrigin: "passkey", lastBackupAt: null, lastError: null, relays: [], lastTestedAt: null });
    mockBackupSoon();
  },
  async restoreWithPasskey(passcode) {
    if (passcode.length < 6) throw "Use a passcode of at least 6 digits";
    await sleep(1200);
    seedDemo();
    status = "unlocked";
    setBackup({ passkey: true, phrase: false, seedOrigin: "passkey", lastBackupAt: MOCK_RESTORED.backedUpAt, lastError: null, pending: false, relays: MOCK_RELAYS, lastTestedAt: null });
    return { ...MOCK_RESTORED };
  },
  async restoreState() {
    await sleep(900);
    setBackup({ pending: false, lastBackupAt: MOCK_RESTORED.backedUpAt, relays: MOCK_RELAYS });
    return { ...MOCK_RESTORED };
  },
  async enablePasskeyBackup() {
    await sleep(900);
    setBackup({ passkey: true });
    return { ...backup };
  },
  async renewPasskeyBackup() {
    await sleep(900);
    setBackup({ passkey: true, passkeyRenew: false, lastTestedAt: null });
    return { ...backup };
  },
  async disablePasskeyBackup() {
    await sleep(300);
    setBackup({ passkey: false });
    return { ...backup };
  },
  async backupStatus() {
    return { ...backup };
  },
  async backupNow() {
    setBackup({ pending: true });
    await sleep(800);
    setBackup({ pending: false, lastBackupAt: now(), lastError: null, relays: MOCK_RELAYS });
    return { ...backup };
  },
  async testBackup(method, phrase) {
    if (status !== "unlocked") throw new BackupTestError("locked", "the wallet is locked");
    let seedMatches: boolean | null = null;
    if (method === "phrase") {
      const words = (phrase ?? "").trim().toLowerCase().split(/\s+/).filter(Boolean);
      if (words.length !== 12 && words.length !== 24) {
        throw new BackupTestError("invalid_phrase", "That isn't a valid recovery phrase. Check each word and try again");
      }
      await sleep(400);
      seedMatches = words.join(" ") === DEMO_PHRASE;
    } else if (method === "passkey") {
      await sleep(900);
      seedMatches = true;
    } else {
      await sleep(600);
    }
    const hardwareWallets = accounts.filter((a) => a.custody.type === "hardware").length;
    const base: BackupTest = {
      ok: false, seedMatches, stateFound: false, stateVersion: null, localVersion: MOCK_RESTORED.version, upToDate: false,
      backedUpAt: null, relaysWithLatest: 0, relaysAnswered: 0, relaysTotal: MOCK_RELAYS.length,
      accounts: 0, hardwareWallets: 0, labels: 0, message: "",
    };
    if (seedMatches === false) {
      return { ...base, message: "That recovery phrase is for a different wallet. Check each word against what you wrote down." };
    }
    const lead = method === "passkey" ? "Your passkey restores this wallet" : method === "phrase" ? "Your recovery phrase restores this wallet" : "Your online backup is up to date";
    const result: BackupTest = {
      ...base, ok: true, stateFound: true, stateVersion: MOCK_RESTORED.version, upToDate: true,
      backedUpAt: backup.lastBackupAt ?? MOCK_RESTORED.backedUpAt, relaysWithLatest: 5, relaysAnswered: 6,
      accounts: accounts.length, hardwareWallets, labels: 143,
      message: `${lead}, with ${accounts.length} accounts, ${hardwareWallets} hardware wallets and 143 labels. 5 of 6 backup servers have the latest copy.`,
    };
    setBackup({ lastTestedAt: now() });
    return result;
  },
  async setPhraseBackedUp(done) {
    setBackup({ phrase: done });
    mockBackupSoon();
    return { ...backup };
  },
  async onBackupStatus(cb) {
    backupListeners.add(cb);
    return () => backupListeners.delete(cb);
  },
  async onStateRestored() {
    return () => {};
  },
  async prefs() {
    return structuredClone(mockPrefs);
  },
  async savePrefs(p) {
    mockPrefs = structuredClone(p);
    // Like the real wallet: a change to the Tor setting takes effect at once.
    const on = !!(mockPrefs as { privacy?: { tor?: boolean } } | null)?.privacy?.tor;
    mockTor.since = on ? (mockTor.since ?? Date.now()) : null;
    mockBackupSoon();
  },
  async unlock(passcode) {
    await sleep(300);
    if (passcode.length < 6) throw "Wrong passcode";
    markUnlocked();
  },
  async biometricStatus() {
    return biometricStatus();
  },
  async enableBiometric(passcode) {
    await sleep(300);
    if (status === "empty") throw new BiometricError("failed", "There's no wallet on this device yet");
    if (passcode.length < 6) throw new BiometricError("wrong_passcode", "wrong passcode");
    await sleep(600);
    mockBiometric = true;
    return biometricStatus();
  },
  async disableBiometric() {
    mockBiometric = false;
    return biometricStatus();
  },
  async unlockBiometric() {
    if (!biometricStatus().enabled) throw new BiometricError("not_enabled", "Biometric unlock isn't turned on. Enter your passcode");
    await sleep(600);
    markUnlocked();
  },
  async lock() {
    status = "locked";
  },
  async revealPhrase() {
    return DEMO_PHRASE;
  },

  async accounts() {
    return structuredClone(mockShownAccounts());
  },
  async privateOpen(pin) {
    await sleep(500);
    if (pin.length < 6) throw "Use at least 6 digits";
    privatePin = pin;
    return this.privateView();
  },
  async privateClose() {
    privatePin = null;
  },
  async privateView() {
    return { open: privatePin !== null, accounts: structuredClone(privateSet()), modules: privatePin === null ? null : (privateModules.get(privatePin) ?? null) };
  },
  async privateSaveModules(modules) {
    if (privatePin !== null && privateSet().length) privateModules.set(privatePin, structuredClone(modules));
  },
  async privateConfirm(pin) {
    await sleep(300);
    return pin === privatePin;
  },
  async privateActivity() {
    return [];
  },
  async makeAccountPrivate(id) {
    if (privatePin === null) throw "Enter your private PIN first";
    const a = find(id);
    if (a.custody.type !== "hardware" && a.custody.type !== "watchOnly") throw "Only hardware and watch-only accounts can be private";
    await this.removeAccount(id);
    const moved = { ...a, id: `${id}-p` };
    privateSets.set(privatePin, [...privateSet(), moved]);
    return moved.id;
  },
  async makeAccountPublic(id) {
    const a = privateSet().find((x) => x.id === id);
    if (!a || privatePin === null) throw "No such private account";
    privateSets.set(privatePin, privateSet().filter((x) => x.id !== id));
    const back = { ...a, id: id.replace(/-p$/, "") };
    accounts.push(back);
    return back.id;
  },
  async addAccount(spec) {
    mockBackupSoon();
    await sleep(500);
    const base = { balance: { confirmed: 0, pendingIn: 0, pendingOut: 0 } };
    let a: AccountInfo;
    const id = `${spec.kind}-${accounts.length + 1}`;
    switch (spec.kind) {
      case "ecash":
        a = { ...base, id, name: spec.name, rail: "ecash", custody: { type: "mint", url: spec.mintUrl ?? "" }, receives: ["bolt11"], pays: ["bolt11"] };
        break;
      case "multisig":
        a = {
          ...base, id, name: spec.name, rail: "onchain",
          custody: { type: "multisig", threshold: spec.threshold ?? 2, total: (spec.cosigners?.length ?? 2) + 1, localSigners: 1 },
          receives: ["bitcoinAddress"], pays: ["bitcoinAddress"],
        };
        break;
      case "hardware":
        a = { ...base, id, name: spec.name, rail: "onchain", custody: { type: "hardware", device: spec.device ?? "Hardware wallet", fingerprint: "a1b2c3d4" }, receives: ["bitcoinAddress"], pays: ["bitcoinAddress"], group: "hw:a1b2c3d4", accountIndex: accounts.filter((x) => x.group === "hw:a1b2c3d4").length };
        break;
      case "watchOnly":
        a = { ...base, id, name: spec.name, rail: "onchain", custody: { type: "watchOnly" }, receives: ["bitcoinAddress"], pays: [] };
        break;
      default:
        a = { ...base, id, name: spec.name, rail: "onchain", custody: { type: "hot" }, receives: ["bitcoinAddress"], pays: ["bitcoinAddress"], group: "hot", accountIndex: spec.accountIndex ?? accounts.filter((x) => x.group === "hot").length };
    }
    if (spec.private && privatePin !== null) {
      a.id = `${a.id}-p`;
      a.balance = { confirmed: 2_150_000, pendingIn: 0, pendingOut: 0 };
      privateSets.set(privatePin, [...privateSet(), a]);
    } else accounts.push(a);
    return a;
  },
  async syncAccount() {},
  async checkIncoming() {
    await sleep(150);
    return false;
  },
  async watchAddress() {},
  async renameAccount(id, name) {
    mockBackupSoon();
    const a = privateSet().find((x) => x.id === id) ?? find(id);
    a.name = name.trim();
    return a;
  },
  async discoverHotAccounts() {
    await sleep(1200);
    const have = new Set(accounts.filter((a) => a.group === "hot").map((a) => a.accountIndex));
    return [
      { index: 0, balanceSat: 312_000, txCount: 4, descriptor: "wpkh([73c5da0a/84h/0h/0h]xpub…/<0;1>/*)" },
      { index: 1, balanceSat: 0, txCount: 2, descriptor: "wpkh([73c5da0a/84h/0h/1h]xpub…/<0;1>/*)" },
    ].filter((f) => !have.has(f.index));
  },
  async jadeQrPin(request) {
    await sleep(700);
    return request.slice(0, 16);
  },
  async signerUnlockCode(signer) {
    // Same shape as the real thing (a pretend key, a real check), so the QR looks right.
    const key = Array.from({ length: 32 }, (_, i) => ((i * 37 + signer * 11 + 5) & 0xff).toString(16).padStart(2, "0")).join("").toUpperCase();
    const body = `SESSIONS-UNLOCK:1:${signer}:${key}`;
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(body)));
    const check = Array.from(hash.slice(0, 4), (b) => b.toString(16).padStart(2, "0")).join("").toUpperCase();
    return `${body}:${check}`;
  },
  async scanDescriptors(descriptors) {
    await sleep(800);
    return descriptors.slice(0, 1).map((descriptor, i) => ({ index: i + 1, balanceSat: 50_000, txCount: 1, descriptor }));
  },
  async listUtxos(account) {
    const a = accounts.find((x) => x.id === account);
    if (a?.rail !== "onchain") return [];
    if (!mockUtxos.has(account)) {
      const t = (n: number) => n.toString(16).padStart(2, "0").repeat(32);
      mockUtxos.set(account, [
        { outpoint: `${t(1)}:0`, txid: t(1), vout: 0, amountSat: 2_500_000, address: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu", label: "Kraken withdrawal", confirmations: 812, frozen: false, change: false },
        { outpoint: `${t(2)}:1`, txid: t(2), vout: 1, amountSat: 1_250_000, address: "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g", label: "Sat Market sales", confirmations: 140, frozen: false, change: false },
        { outpoint: `${t(3)}:0`, txid: t(3), vout: 0, amountSat: 500_000, address: "bc1qp59yckz4ae5c4efgw2s5wfyvrz0ala7rgvuz8z", label: null, confirmations: 31, frozen: true, change: true },
        { outpoint: `${t(4)}:0`, txid: t(4), vout: 0, amountSat: 120_000, address: "bc1qgl5vlg0zdl7yvprgxj9fevsc6q6x5dmcyk3cn3", label: null, confirmations: 0, frozen: false, change: false },
        ...(account === "savings" && mockSilent.on
          ? [
              { outpoint: `${t(5)}:1`, txid: t(5), vout: 1, amountSat: 50_000, address: "bc1p5d7rjq7g6rdk2yhzks9smlaqtedr4dekq08ge8ztwac72sfr9rusxg3297", label: "Donation", confirmations: 12, frozen: false, change: false, silent: true },
              { outpoint: `${t(6)}:0`, txid: t(6), vout: 0, amountSat: 14_500, address: "bc1pmfr3p9j00pfxjh0zmgp99y8zftmd3s5pmedqhyptwy6lm87hf5sspknck9", label: "Tip jar", confirmations: 431, frozen: false, change: false, silent: true },
            ]
          : []),
      ]);
    }
    return mockUtxos.get(account)!;
  },
  async setLabel(account, kind, reference, label) {
    mockBackupSoon();
    if (kind === "tx") {
      const p = activity.find((x) => x.id === reference || x.account === account && x.id === reference);
      const onchain = accounts.find((x) => x.id === account)?.rail === "onchain";
      if (p && onchain) p.description = label;
      else if (p) p.label = label;
      return;
    }
    if (kind !== "output") return;
    const u = mockUtxos.get(account)?.find((x) => x.outpoint === reference);
    if (u) u.label = label;
  },
  async labelNext() {
    await sleep(100);
  },
  async paymentTxid(account, payment) {
    const p = activity.find((x) => x.id === payment && x.account === account);
    return p && p.method === "bitcoinAddress" ? "4f3a9c0e71b2d85a6c1e09f7b3d2a4c8e5f60718293a4b5c6d7e8f9012ab7f9c" : null;
  },
  async setFrozen(account, outpoint, frozen) {
    mockBackupSoon();
    const u = mockUtxos.get(account)?.find((x) => x.outpoint === outpoint);
    if (u) u.frozen = frozen;
  },
  async txDetails(account, txid) {
    const a = accounts.find((x) => x.id === account);
    const p = activity.find((x) => x.id === txid);
    if (a?.rail !== "onchain" || !p) return null;
    const pending = p.status === "pending";
    return {
      txid: "4f3c2a91e7b05d68c1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8",
      confirmations: pending ? 0 : 42,
      blockHeight: pending ? null : 921_384,
      blockTime: pending ? null : p.timestamp,
      feeSat: p.feeSat || 412,
      feeRate: 2.9,
      vsize: 141,
      canSpeedUp: pending,
      canCancel: pending && p.direction !== "incoming",
      speedUpKind: pending ? (p.direction === "incoming" ? "cpfp" : "rbf") : null,
    };
  },
  async prepareBump(account, _txid, action) {
    await sleep(300);
    const a = find(account);
    return { account, method: "bitcoinAddress", amountSat: 0, feeSat: action === "cancel" ? 1_240 : 860, handle: "mock-bump", needsSignature: a.custody.type === "hot" ? null : { psbtBase64: "cHNidP8BAHECAAAAAQ==", signaturesNeeded: 1 }, notes: action === "cancel" ? [] : ["This replaces your earlier transaction with a faster one."] };
  },
  async confirmQuote(quote) {
    await sleep(300);
    return { id: "mock-bump-tx", account: quote.account, direction: "internal", amountSat: 0, feeSat: quote.feeSat, status: "pending", method: "bitcoinAddress", timestamp: now() };
  },
  async accountDetails(id) {
    const a = accounts.find((x) => x.id === id);
    const onchain = a?.rail === "onchain";
    return [
      ...(a?.custody.type === "hardware" ? [{ label: "Device", value: a.custody.device, mono: false }] : []),
      ...(onchain
        ? [
            { label: "Address type", value: "Native SegWit", mono: false },
            { label: "Fingerprint", value: a?.custody.type === "hardware" ? a.custody.fingerprint : "73c5da0a", mono: true },
            { label: "Derivation path", value: "m/84h/0h/0h", mono: true },
            { label: "Extended public key", value: "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V", mono: true },
            { label: "Descriptor", value: "wpkh([73c5da0a/84h/0h/0h]xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)", mono: true },
          ]
        : [{ label: "Network", value: "Lightning and Spark", mono: false }]),
      { label: "Receives with", value: (a?.receives ?? []).join(", "), mono: false },
      { label: "Account id", value: id, mono: true },
    ];
  },
  async receiveQuote(into, method, amountSat) {
    const a = accounts.find((x) => x.id === into);
    // Liquid into an account with "Liquid swaps" on: the amount is what the sender pays.
    if (a && method === "liquidAddress" && a.receives.includes("bolt11")) {
      const e = mockSwapEstimate("liquidAddress", amountSat);
      return { provider: e.provider, minSat: e.minSat, maxSat: e.maxSat, feePercent: e.feePercent, networkFeeSat: 21, totalFeeSat: e.feeSat, receiveSat: e.deliverSat };
    }
    if (a?.rail !== "onchain" || method === "bitcoinAddress") return null;
    const pct = method === "bolt11" ? 0.5 : 0.25;
    const network = method === "bolt11" ? 530 : 1_090;
    const fee = amountSat ? Math.ceil((amountSat * pct) / 100) + network : null;
    return { provider: "Spending", minSat: 25_000, maxSat: 25_000_000, feePercent: pct, networkFeeSat: network, totalFeeSat: fee, receiveSat: amountSat && fee ? amountSat - fee : null };
  },
  async inspectDescriptor(descriptor) {
    const d = descriptor.trim();
    if (d.length < 20) throw new Error("That doesn't look like a wallet export");
    const fp = /\[([0-9a-f]{8})/i.exec(d)?.[1] ?? "73c5da0a";
    return {
      descriptor: d.startsWith("[") ? `wpkh(${d}/0/*)` : d,
      fingerprint: fp.toLowerCase(),
      scriptType: d.startsWith("tr(") ? "Taproot" : "Native SegWit",
      firstAddress: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu",
      watched: (() => {
        const w = watchPreview() && watchPreview() !== "other" && watchPreview() !== "vault" ? [...accounts, ...(privatePin !== null ? privateSet() : [])].find((a) => a.custody.type === "watchOnly") : null;
        return w ? { id: w.id, name: w.name } : null;
      })(),
    };
  },
  async connectInfo(id) {
    const a = [...accounts, ...(privatePin !== null ? privateSet() : [])].find((x) => x.id === id);
    if (!a || a.custody.type !== "watchOnly") throw "Only a watch-only account can be connected to a device";
    return { name: a.name, scriptType: "Native SegWit", script: "wpkh", account: 0, refused: watchPreview() === "vault" ? "This watches a vault, which several keys sign for. Add the vault itself to spend from it." : null };
  },
  async connectCheck(id) {
    await this.connectInfo(id);
    await sleep(300);
    return watchPreview() !== "other";
  },
  async connectHardware(id, _descriptor, device) {
    if (!(await this.connectCheck(id, _descriptor, device))) throw "This device holds a different wallet";
    const list = accounts.some((x) => x.id === id) ? accounts : privateSet();
    const a = list.find((x) => x.id === id)!;
    Object.assign(a, { custody: { type: "hardware", device, fingerprint: "a1b2c3d4" }, pays: ["bitcoinAddress"], group: "hw:a1b2c3d4", accountIndex: list.filter((x) => x.group === "hw:a1b2c3d4").length });
    return { ...a };
  },
  async trezorSignRequest() {
    return { coin: "btc", inputs: [], outputs: [] };
  },
  async trezorMerge(psbt) {
    return psbt;
  },
  async bitboxDescriptors(script, accounts) {
    mockBitbox({ kind: "status", state: "connecting" });
    await sleep(400);
    mockBitbox({ kind: "status", state: "unlock" });
    await sleep(800);
    if (!bitboxPaired) {
      bitboxPaired = true;
      mockBitbox({ kind: "pairing", code: "XKQ7M 2RT9P\nHB4WD 8NJ3C" });
      await sleep(2500);
    }
    mockBitbox({ kind: "paired" });
    // BIP84 test vector key (abandon … about); fake for other accounts and Taproot.
    const purpose = script === "tr" ? 86 : 84;
    return accounts.map(
      (n) => `${script}([73c5da0a/${purpose}h/0h/${n}h]xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)`,
    );
  },
  async bitboxSign(psbt) {
    mockBitbox({ kind: "status", state: "confirm" });
    await sleep(1500);
    return psbt;
  },
  async hardwareAddressIndex() {
    return 0;
  },
  async bitboxShowAddress() {
    mockBitbox({ kind: "status", state: "confirm" });
    await sleep(1200);
    return "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
  },
  async ledgerDescriptors(script, accounts) {
    for (const s of ["connecting", "unlock", "open-app"] as const) {
      ledgerListeners.forEach((l) => l(s));
      await sleep(700);
    }
    const purpose = script === "tr" ? 86 : 84;
    return accounts.map(
      (n) => `${script}([73c5da0a/${purpose}h/0h/${n}h]xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)`,
    );
  },
  async ledgerSign(psbt) {
    ledgerListeners.forEach((l) => l("confirm"));
    await sleep(1500);
    return psbt;
  },
  async ledgerShowAddress() {
    ledgerListeners.forEach((l) => l("confirm"));
    await sleep(1200);
    return "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
  },
  async ledgerCancel() {},
  async onLedger(cb) {
    ledgerListeners.add(cb);
    return () => ledgerListeners.delete(cb);
  },
  async onBitbox(cb) {
    bitboxListeners.add(cb);
    return () => bitboxListeners.delete(cb);
  },
  async jadeDescriptors(script, accounts) {
    await mockJadeConnect();
    // BIP84 test vector key (abandon … about); fake for other accounts and Taproot.
    const purpose = script === "tr" ? 86 : 84;
    return accounts.map(
      (n) => `${script}([73c5da0a/${purpose}h/0h/${n}h]xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)`,
    );
  },
  async jadeSign(psbt) {
    await mockJadeConnect();
    mockJade({ kind: "status", state: "confirm" });
    await sleep(1500);
    return psbt;
  },
  async jadeShowAddress() {
    await mockJadeConnect();
    mockJade({ kind: "status", state: "confirm" });
    await sleep(1200);
    return "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
  },
  async onJade(cb) {
    jadeListeners.add(cb);
    return () => jadeListeners.delete(cb);
  },
  async payjoinReceive(account) {
    return mockPayjoin.has(account);
  },
  async setPayjoinReceive(account, enabled) {
    if (enabled) mockPayjoin.add(account);
    else mockPayjoin.delete(account);
  },
  async torStatus() {
    if (mockTor.since === null) return { available: true, state: "off", progress: 0, port: null, error: null, inUse: false };
    const progress = Math.min(100, Math.floor((Date.now() - mockTor.since) / 40));
    return { available: true, state: progress >= 100 ? "ready" : "starting", progress, port: 19050, error: null, inUse: true };
  },
  async torCheck() {
    await sleep(900);
    const st = await this.torStatus();
    if (st.inUse && st.state !== "ready") throw "No answer in time";
    return st.inUse ? { isTor: true, ip: "185.220.101.44" } : { isTor: false, ip: "203.0.113.7" };
  },
  async groupTorRestart() {
    return new URLSearchParams(location.search).has("grouprestart") && mockTor.since !== null;
  },
  async publicServers() {
    return [
      { name: "Blockstream", url: "ssl://electrum.blockstream.info:50002", tor: true, onion: false },
      { name: "Bull Bitcoin", url: "ssl://fulcrum.bullbitcoin.com:50002", tor: true, onion: false },
      { name: "BlueWallet", url: "ssl://electrum2.bluewallet.io:443", tor: true, onion: false },
      { name: "ACINQ", url: "ssl://electrum.acinq.co:50002", tor: false, onion: false },
      { name: "Bitaroo", url: "ssl://electrum.bitaroo.net:50002", tor: true, onion: false },
      { name: "lu.ke", url: "ssl://bitcoin.lu.ke:50002", tor: true, onion: false },
      { name: "Blockstream (onion)", url: "tcp://explorerzydxu5ecjrkwceayqybizmpjjznk5izmitf2modhcusuqlid.onion:110", tor: true, onion: true },
    ];
  },
  async removeAccount(id) {
    if (privatePin !== null && privateSet().some((a) => a.id === id)) {
      privateSets.set(privatePin, privateSet().filter((a) => a.id !== id));
      return;
    }
    mockBackupSoon();
    const whole = mockEcashGroups().find((g) => g.id === id)?.mints ?? [];
    accounts = accounts.filter((a) => a.id !== id && !whole.includes(a.id));
    if (id === "liquid") mockLiquid.account = false;
    mockSetGroups(mockEcashGroups());
    layout = { ...layout, modules: layout.modules.filter((m) => !m.id.endsWith(`:${id}`)) };
  },
  async cosignerKey() {
    const account = 0;
    return `[73c5da0a/48'/0'/${account}'/2']xpub6DkFAXWQ2dHxq2vatrt9qyA3bXYU4ToWQwCHbf5XB2mSTexcHZCeKS1VZYcPoBd5X8yVcbXFHJR9R8UCVpt82VX1VhR28mCyxUFL4r6KFrf`;
  },
  async sync() {
    await sleep(900);
  },
  async activity(limit) {
    return activity.slice(0, limit);
  },

  async parse(input) {
    const request = parseMock(input);
    return { request, amountSat: requestAmount(request) };
  },
  async planPayment(input, amountSat, from) {
    const req = parseMock(input);
    const amount = amountSat ?? requestAmount(req);
    if (!amount) throw "Amount required";
    const candidates = from ? [find(from)] : [...accounts].filter((a) => a.balance.confirmed >= amount);
    for (const a of candidates) {
      const plan = planPayment(a, req, amount);
      if (plan) return plan;
    }
    throw "None of your accounts can pay that";
  },
  async planMove(from, to, amountSat) {
    const a = find(from);
    const b = find(to);
    const shared = RANK.find((m) => a.pays.includes(m) && b.receives.includes(m));
    if (shared) return { legs: [{ type: "toAccount", from, to, method: shared }], amountSat };
    // A Liquid account and one that speaks Lightning: one swap.
    if (a.rail === "liquid" && b.receives.includes("bolt11")) return { legs: [{ type: "swapToAccount", from, to, provider: "Indra", payMethod: "liquidAddress", method: "bolt11" }], amountSat };
    if (b.rail === "liquid" && a.pays.includes("bolt11")) return { legs: [{ type: "swapToAccount", from, to, provider: "Indra", payMethod: "bolt11", method: "liquidAddress" }], amountSat };
    if (a.rail === "liquid" || b.rail === "liquid") throw "No route between these accounts";
    const hub = accounts.find((h) => h.id !== from && h.id !== to && h.rail === "spark");
    if (hub) {
      const m1 = RANK.find((m) => a.pays.includes(m) && hub.receives.includes(m));
      const m2 = RANK.find((m) => hub.pays.includes(m) && b.receives.includes(m));
      if (m1 && m2)
        return { legs: [{ type: "toAccount", from, to: hub.id, method: m1 }, { type: "toAccount", from: hub.id, to, method: m2 }], amountSat };
    }
    throw "No route between these accounts";
  },
  async prepare(plan, fee, style, spend) {
    await sleep(500);
    const first = find(legFrom(plan.legs[0]));
    const leg = plan.legs[0];
    const onchain = (leg.type === "toAccount" && leg.method === "bitcoinAddress") || (leg.type === "toExternal" && leg.request.type === "bitcoinAddress") || (leg.type === "viaSwap" && leg.payMethod === "bitcoinAddress");
    const rate = typeof fee === "number" ? fee : fee === "fast" ? 6 : fee === "slow" ? 2 : 4;
    const swapFee = leg.type === "viaSwap" || leg.type === "swapToAccount" ? Math.ceil(plan.amountSat * 0.0025) + (leg.payMethod === "liquidAddress" ? 21 : 60) : 0;
    if (swapFee && (plan.amountSat < 1_000 || plan.amountSat > 1_000_000)) throw `Indra error: A swap allows ${plan.amountSat < 1_000 ? "at least 1,000" : "at most 1,000,000"} sats; this one is ${plan.amountSat.toLocaleString()} sats`;
    const isPrivate = onchain && style === "private" && first.rail === "onchain";
    if (isPrivate && first.custody.type === "hardware") throw "Private send needs coins at two or more different addresses. Use Efficient for this one";
    const feeSat = onchain ? rate * (isPrivate ? 340 : 141) : first.rail === "liquid" ? 26 : 3;
    // An ecash wallet pays from all its mints: one alone, or several sharing it.
    const mints = first.rail === "ecash" ? (mockEcashGroups().find((g) => g.id === first.id)?.mints ?? []).filter(mockEcashInUse).map(find) : [];
    const have = mints.length ? mints.reduce((n, a) => n + a.balance.confirmed, 0) : first.balance.confirmed + first.balance.pendingIn;
    let parts: { source: string; amountSat: number; feeSat: number }[] = [];
    if (mints.length > 1 && !mints.some((a) => a.balance.confirmed >= plan.amountSat + 3)) {
      let left = plan.amountSat;
      for (const a of [...mints].sort((x, y) => y.balance.confirmed - x.balance.confirmed)) {
        const part = Math.min(left, Math.max(0, a.balance.confirmed - 3));
        if (part <= 0) continue;
        parts.push({ source: a.custody.type === "mint" ? a.custody.url.replace(/^https:\/\//, "").replace(/\/.*$/, "") : a.name, amountSat: part, feeSat: 3 });
        left -= part;
      }
      if (left > 0) parts = [];
    }
    const drain = !!spend?.sendMax && onchain && first.rail === "onchain" && plan.legs.length === 1 && leg.type !== "viaSwap";
    if (drain && have <= feeSat) throw `This account's ${have.toLocaleString()} sats don't cover the network fee`;
    const amountSat = drain ? have - feeSat : plan.amountSat + swapFee;
    if (have < amountSat + feeSat) throw `Not enough funds: need ${(amountSat + feeSat).toLocaleString()} sats, have ${have.toLocaleString()} sats`;
    const hw = first.custody.type === "hardware" || first.custody.type === "multisig";
    return {
      quote: {
        account: first.id,
        method: onchain ? "bitcoinAddress" : "bolt11",
        amountSat,
        feeSat,
        handle: "mock",
        needsSignature: hw ? { psbtBase64: MOCK_PSBT, signaturesNeeded: 1 } : null,
        private: isPrivate,
        payjoin: false,
        notes: isPrivate ? [] : [],
        ...(parts.length > 1 ? { parts, feeSat: parts.length * 3 } : {}),
      },
      leg,
      remaining: plan.legs.slice(1),
      hopsAfter: plan.legs.length - 1,
      amountSat: drain ? amountSat : plan.amountSat,
      swapFeeSat: swapFee,
    };
  },
  async confirm(prepared) {
    await sleep(900);
    const q = prepared.quote;
    if (q.needsSignature) return { payments: [], awaitingSignature: q, remaining: prepared.remaining, amountSat: prepared.amountSat };
    return settle(prepared.leg, prepared.remaining, q.amountSat, q.feeSat, prepared.amountSat);
  },
  async resume(paused) {
    await sleep(900);
    const q = paused.awaitingSignature!;
    const leg: Leg = paused.remaining[0] ?? { type: "toExternal", from: q.account, request: { type: "bitcoinAddress", address: "" } };
    return settle({ ...leg, from: q.account } as Leg, paused.remaining, q.amountSat, q.feeSat, paused.amountSat);
  },

  async receive(into, method, amountSat) {
    await sleep(250);
    const a = find(into);
    const examples: Partial<Record<Method, string>> = {
      bitcoinAddress: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu",
      bolt11:
        "lnbc210u1pjexamplepp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpusp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygs9qrsgq",
      sparkAddress: "sp1pgss8xn2ujhyth4gljnkcq0g7kd3sd5gw4enmvla9dd9x5v4h5jfvlxzyqyk4",
      liquidAddress: "lq1qqvp9g33gw9y05xava3dvcpq8pnkv82yj3tdnzp547eyp9yrztz2lkyxrhscd55ev4p7lj2n72jtkn5u4xnj4v577c42jhf3ww",
    };
    const req = examples[method];
    lastReceive = { account: into, method, amountSat };
    const swapped = a.rail === "onchain" && method === "bolt11";
    const liquidIn = method === "liquidAddress" && a.receives.includes("bolt11") && mockLiquid.swaps.includes(a.id);
    if (!req || (!a.receives.includes(method) && !liquidIn && !swapped)) throw `This account can't receive via ${method}`;
    return {
      method,
      request: amountSat && method === "bitcoinAddress" ? `bitcoin:${req.toUpperCase()}?amount=${amountSat / 1e8}` : amountSat && method === "liquidAddress" ? `liquidnetwork:${req}?amount=${amountSat / 1e8}&assetid=6f0279e9ed041c3d710a9f57d0c02928416460c4b722ae3457a11eec381c526d` : req,
      amountSat,
      feeSat: swapped && amountSat ? Math.ceil(amountSat * 0.005) + 530 : liquidIn ? mockSwapEstimate("liquidAddress", amountSat).feeSat : null,
      expiresAt: method === "bolt11" || liquidIn ? now() + 3600 : null,
      // Preview with ?mintdown=1: the main mint is down, a fallback takes it.
      via: (() => {
        if (a.rail !== "ecash" || typeof location === "undefined" || !/[?&]mintdown=1/.test(location.search)) return null;
        const next = (mockEcashGroups().find((g) => g.id === a.id)?.mints ?? []).filter(mockEcashInUse).map(find)[1];
        return next && next.custody.type === "mint" ? next.custody.url.replace(/^https:\/\//, "").replace(/\/.*$/, "") : null;
      })(),
    };
  },
  async redeem(_token, into) {
    await sleep(600);
    const a = accounts.find((x) => x.rail === "ecash" && (!into || x.id === into));
    if (!a) throw "Add an ecash module for this mint first";
    const pay = p(`r${Date.now()}`, a.id, "incoming", 2_100, 0, "cashuToken", now(), "Ecash received");
    a.balance.confirmed += 2_100;
    activity.unshift(pay);
    return pay;
  },
  async createToken(from, amountSat, memo) {
    await sleep(500);
    const a = find(from);
    a.balance.confirmed -= amountSat;
    const pay = { ...p(`t${Date.now()}`, from, "outgoing", amountSat, 0, "cashuToken", now(), memo), token: "cashuBo2FteCJodHRwczovL21pbnQubWluaWJpdHMuY2FzaC9CaXRjb2luYXVjc2F0YXSBomFpSABQBVDwSUFGYXCD" };
    activity.unshift(pay);
    return pay;
  },

  async layout() {
    return structuredClone(layout);
  },
  async saveLayout(l) {
    mockBackupSoon();
    layout = structuredClone(l);
  },
  async settings() {
    return { ...mockSettings };
  },
  async saveSettings(s) {
    mockBackupSoon();
    let electrumUrl = mockSettings.electrumUrl ?? null;
    if (s.electrumUrl !== undefined) {
      const e = s.electrumUrl?.trim() ?? "";
      if (e && !/^((ssl|tcp|tls):\/\/)?[^\s/@]+(:\d+)?$/i.test(e)) throw new Error("That Electrum server address isn't valid");
      electrumUrl = e ? (e.includes("://") ? e.replace(/^tls:/i, "ssl:") : `ssl://${e}`) : null;
    }
    mockSettings = {
      ...mockSettings,
      esploraUrl: s.esploraUrl,
      electrumUrl,
      chainServer: electrumUrl ?? s.esploraUrl ?? mockElectrumDefaults[0],
      hasBreezKey: mockSettings.hasBreezKey || !!s.breezApiKey,
    };
  },
  async lightningAddress(account) {
    return account === "spending" ? mockLnAddress : null;
  },
  async lightningAddressAvailable(_account, username) {
    await sleep(300);
    return !["ben", "satoshi", "admin"].includes(username.toLowerCase());
  },
  async registerLightningAddress(_account, username) {
    await sleep(500);
    mockLnAddress = { address: `${username.toLowerCase()}@breez.tips`, username: username.toLowerCase(), lnurl: "lnurl1dp68gurn8ghj7ctsdyhxgetkd9h8vmmfvdjjuer9wchxvef0wejk" };
    return mockLnAddress;
  },
  async ecashMints() {
    const out = [];
    for (const g of mockEcashGroups()) {
      const anchor = accounts.find((a) => a.id === g.id)!;
      for (const [i, m] of g.mints.entries()) {
        const a = accounts.find((x) => x.id === m)!;
        const mintUrl = a.custody.type === "mint" ? a.custody.url : "";
        out.push({
          id: a.id,
          name: a.name,
          mintUrl,
          wallet: g.id,
          walletName: anchor.name,
          main: i === 0,
          active: mockEcashInUse(a.id),
          balanceSat: a.balance.confirmed + a.balance.pendingIn + a.balance.pendingOut,
          splits: !/cashu\.chat/.test(mintUrl),
        });
      }
    }
    return out;
  },
  async ecashAddMint(wallet, mintUrl) {
    await sleep(700);
    const url = mintUrl.trim().replace(/\/+$/, "");
    if (!url.startsWith("https://")) throw "Mint addresses must start with https://";
    if (accounts.some((a) => a.custody.type === "mint" && a.custody.url.replace(/\/+$/, "").toLowerCase() === url.toLowerCase())) throw "That mint is already in your wallet";
    if (/unreachable/.test(url)) throw "Couldn't reach a mint at that address. Check it and try again";
    const base = accounts.find((a) => a.id === wallet || a.rail === "ecash");
    if (!base) throw "Account not found";
    const id = `ecash-${Math.floor(Math.random() * 1e6)}`;
    accounts.push({ ...base, id, name: url.replace(/^https:\/\/(mint\.)?/, "").replace(/\/.*$/, ""), custody: { type: "mint", url }, balance: { confirmed: 0, pendingIn: 0, pendingOut: 0 } });
    const groups = mockEcashGroups();
    const g = groups.find((x) => x.id === wallet);
    if (g) {
      g.mints.push(id);
      groups.splice(groups.findIndex((x) => x.id === id), 1);
    }
    mockSetGroups(groups);
    return id;
  },
  async ecashRemoveMint(mint) {
    await sleep(300);
    const groups = mockEcashGroups();
    const g = groups.find((x) => x.mints.includes(mint));
    if (!g) throw "Account not found";
    if (g.mints.length < 2) throw "It's this wallet's only mint. Remove the wallet instead, from its options";
    const a = accounts.find((x) => x.id === mint)!;
    if (a.balance.confirmed > 0) throw "It still holds sats. Move them out first: only an empty mint can be removed";
    g.mints = g.mints.filter((m) => m !== mint);
    if (g.id === mint) {
      const next = accounts.find((x) => x.id === g.mints[0])!;
      next.name = a.name;
      g.id = next.id;
      layout = { ...layout, modules: layout.modules.map((m) => (m.id.endsWith(`:${mint}`) ? { ...m, id: m.id.replace(`:${mint}`, `:${next.id}`) } : m)) };
      if (mockPrivacy().hub === mint) mockPrefs = { ...mockPrefs, privacy: { ...mockPrivacy(), hub: next.id } };
    }
    accounts.splice(accounts.indexOf(a), 1);
    mockSetGroups(groups);
  },
  async ecashMoveToMain(mint) {
    await sleep(1200);
    const g = mockEcashGroups().find((x) => x.mints.includes(mint));
    const from = accounts.find((x) => x.id === mint);
    const to = accounts.find((x) => x.id === g?.mints[0]);
    if (!g || !from || !to || from === to) throw "That's already the main mint";
    const moved = Math.max(0, from.balance.confirmed - 6);
    if (!moved) throw "There's too little to move: the Lightning fee would take it all";
    from.balance.confirmed -= moved + 1;
    to.balance.confirmed += moved;
    return moved;
  },
  async ecashContact() {
    const down = typeof location !== "undefined" && /[?&]mintdown=1/.test(location.search);
    const now = Math.floor(Date.now() / 1000);
    return Object.fromEntries(
      accounts
        .filter((a) => a.rail === "ecash")
        .map((a) => [a.id, { lastOkAt: now - 3600, error: down && mockEcashGroups().some((g) => g.mints[0] === a.id) ? "No route to host (os error 65)" : null }]),
    );
  },
  async checkEcashMint() {
    await sleep(1200);
    return 0;
  },
  async claimEcashQuote(_account, quoteId) {
    await sleep(800);
    if (!quoteId) throw new Error("Paste the quote ID");
    return 500;
  },
  async spendingHealth(account): Promise<SpendingHealth> {
    await sleep(100);
    if (account !== "spending") throw new Error("Not a Spending account");
    return { lastSyncedAt: Math.floor(Date.now() / 1000) - 40, syncError: null, recoverableSat: mockRecoverable };
  },
  async prepareSpendingRecovery(_account, address, feeRateSatVb): Promise<RecoveryQuote> {
    await sleep(500);
    if (!address) throw new Error("Pick where to send it");
    const fee = Math.round(feeRateSatVb * 160);
    return { valueSat: mockRecoverable, feeSat: fee, arrivesSat: Math.max(0, mockRecoverable - fee), leftOutSat: 0, needsExit: false };
  },
  async recoverSpending() {
    await sleep(900);
    mockRecoverable = 0;
    return ["b7c1e0f2a9d34e5f8a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f6071"];
  },
  async spendingDeposits(account) {
    await sleep(200);
    return account === "spending" ? mockDeposits.map((d) => ({ ...d })) : [];
  },
  async claimDeposit(account, txid, vout, maxFeeSat, instant): Promise<ClaimResult> {
    await sleep(600);
    const d = account === "spending" ? mockDeposits.find((x) => x.txid === txid && x.vout === vout) : undefined;
    if (!d) throw new Error("That deposit can't be found on the bitcoin network");
    const mature = (d.confirmations ?? 0) >= d.confirmationsNeeded;
    if (!mature && !instant) throw new Error(`This deposit has ${d.confirmations ?? 0} of the ${d.confirmationsNeeded} confirmations it needs. Wait for them, or claim it instantly`);
    const fee = mature ? (d.claimFeeSat ?? 0) : (d.instantFeeSat ?? 0);
    if (fee > maxFeeSat) {
      return { status: "deferred", payment: null, message: `Claiming it costs ${fee} sats right now, more than the ${maxFeeSat} sats allowed.`, requiredFeeSat: fee };
    }
    mockDeposits = mockDeposits.filter((x) => x !== d);
    const payment: Payment = {
      id: `claim-${txid.slice(0, 8)}`,
      account: "spending",
      direction: "incoming",
      amountSat: d.amountSat - fee,
      feeSat: fee,
      status: mature ? "complete" : "pending",
      method: "bitcoinAddress",
      timestamp: Math.floor(Date.now() / 1000),
      description: null,
    };
    return mature
      ? { status: "claimed", payment, message: null, requiredFeeSat: null }
      : { status: "submitted", payment: null, message: "Claimed early. It reaches your balance in a moment.", requiredFeeSat: null };
  },
  async refundDeposit(account, txid, vout, address, feeRateSatVb) {
    await sleep(600);
    const d = account === "spending" ? mockDeposits.find((x) => x.txid === txid && x.vout === vout) : undefined;
    if (!d) throw new Error("That deposit can't be found on the bitcoin network");
    if (!address.trim()) throw new Error("Enter a bitcoin address");
    if (feeRateSatVb < 1) throw new Error("The fee rate must be at least 1 sat/vB");
    const refundTxid = "9c".repeat(32);
    d.status = "refunding";
    d.refundTxid = refundTxid;
    d.claimFeeSat = null;
    d.error = null;
    return refundTxid;
  },
  async vaultPhoneKey() {
    return mkKey(fakeKey("73c5da0a", vaults.size), "This phone", { type: "phone", account: vaults.size });
  },
  async vaultReadKey(text) {
    await sleep(200);
    const m = text.trim().match(/^\[([0-9a-fA-F]{8})\/48h?'?\/[01]h?'?\/\d+h?'?\/2h?'?\](\w+)/);
    if (!m) throw "That isn't a multisig key. On the device, export the multisig (BIP48) key.";
    return mkKey(text.trim(), "", { type: "external" });
  },
  async bitboxCancel() {},
  async jadeCancel() {},
  async diagnosticLog() {
    return "  12.0s INFO bitbox: opened BitBox02 over USB, asking for its info";
  },
  async bitboxMultisigKey(account) {
    await sleep(900);
    return fakeKey("b17b0a02", account);
  },
  async jadeMultisigKey(account) {
    await sleep(900);
    return fakeKey("9ade1234", account);
  },
  async ledgerMultisigKey(account) {
    ledgerListeners.forEach((l) => l("connecting"));
    await sleep(900);
    return fakeKey("1ed6e401", account);
  },
  async ledgerRegisterMultisig() {
    ledgerListeners.forEach((l) => l("confirm"));
    await sleep(900);
    return true;
  },
  async ledgerShowMultisigAddress() {
    ledgerListeners.forEach((l) => l("confirm"));
    await sleep(700);
    return "bc1qmockvaultaddress0000000000000000000000000000000000000000";
  },
  async bitboxRegisterMultisig() {
    await sleep(800);
    return true;
  },
  async jadeRegisterMultisig() {
    await sleep(800);
    return true;
  },
  async bitboxShowMultisigAddress() {
    await sleep(600);
    return "bc1qmockvaultaddress0000000000000000000000000000000000000000";
  },
  async jadeShowMultisigAddress() {
    await sleep(600);
    return "bc1qmockvaultaddress0000000000000000000000000000000000000000";
  },
  async vaultCreate(v) {
    await sleep(500);
    if (v.keys.length < 2) throw "A multisig wallet needs at least 2 keys";
    const fps = new Set(v.keys.map((k) => k.key.slice(1, 9)));
    if (fps.size !== v.keys.length) throw "Two keys come from the same seed. Each key needs its own device or seed, or one loss could cost you two keys";
    const id = `vault-${accounts.length + 1}`;
    const ours = v.keys.filter((k) => k.source.type === "phone").length;
    const a: AccountInfo = {
      balance: { confirmed: 1_250_000, pendingIn: 0, pendingOut: 0 }, id, name: v.name.trim() || "Vault", rail: "onchain",
      custody: { type: "multisig", threshold: v.threshold, total: v.keys.length, localSigners: ours },
      receives: ["bitcoinAddress"], pays: ["bitcoinAddress"],
    };
    accounts.push(a);
    vaults.set(id, { threshold: v.threshold, timer: (v as { timer?: number | null }).timer ?? null, keys: v.keys.map((k, i) => mkKey(k.key, k.label || `Key ${i + 1}`, k.source)) });
    return a;
  },
  async vaultImportPreview(text) {
    await sleep(300);
    if (!/multi|Policy:|BSMS|extendedPublicKeys/i.test(text)) throw "That file isn't a multisig wallet";
    const keys = [mkKey(fakeKey(randFp()), "Key 1", { type: "external" }), mkKey(fakeKey(randFp()), "Key 2", { type: "external" }), mkKey(fakeKey(randFp()), "Key 3", { type: "external" })];
    return { name: "Imported vault", threshold: 2, total: 3, script: "Native SegWit (P2WSH)", keys, notes: ["None of these keys is this phone's: you'll sign with your hardware wallets or other cosigners."], descriptor: "wsh(sortedmulti(2,…))" };
  },
  async vaultImport(v) {
    return this.vaultCreate({ name: v.name, threshold: 2, keys: v.keys.map((k, i) => ({ key: fakeKey(randFp() + String(i)), label: k.label, source: k.source })) });
  },
  async vaultDetails(account) {
    const v = vaults.get(account) ?? { threshold: 2, keys: [mkKey(fakeKey("73c5da0a"), "This phone", { type: "phone", account: 0 }), mkKey(fakeKey("b17b0a02"), "BitBox02", { type: "device", device: "BitBox02" }), mkKey(fakeKey("5eed5157"), "SeedSigner", { type: "device", device: "SeedSigner" })] };
    const a = find(account);
    const timer = (v as { timer?: number | null }).timer ?? null;
    return { name: a.name, threshold: v.threshold, total: v.keys.length, script: "Native SegWit (P2WSH)", keys: v.keys, coordination: { type: "solo" as const }, sorted: true, timer, descriptor: `wsh(sortedmulti(${v.threshold},${v.keys.map((k) => k.key + "/<0;1>/*").join(",")}))#mockcsum`, firstAddress: "bc1qmockvaultaddress0000000000000000000000000000000000000000" };
  },
  async vaultSetKeyLabel(account, xpub, label) {
    const v = vaults.get(account);
    const k = v?.keys.find((x) => x.xpub === xpub);
    if (k) k.label = label.trim();
  },
  async vaultExport(account, format) {
    const d = await this.vaultDetails(account);
    const name = d.name.replace(/[^A-Za-z0-9]+/g, "-");
    switch (format) {
      case "coldcard":
        return { filename: `${name}.txt`, mime: "text/plain", content: `# Sessions Wallet multisig setup file\nName: ${d.name}\nPolicy: ${d.threshold} of ${d.total}\nDerivation: m/48'/0'/0'/2'\nFormat: P2WSH\n\n${d.keys.map((k) => `${k.fingerprint.toUpperCase()}: ${k.xpub}`).join("\n")}\n` };
      case "bsms":
        return { filename: `${name}.bsms`, mime: "text/plain", content: `BSMS 1.0\n${d.descriptor}\n/0/*,/1/*\n${d.firstAddress}\n` };
      case "caravan":
        return { filename: `${name}.json`, mime: "application/json", content: JSON.stringify({ name: d.name, addressType: "P2WSH", network: "mainnet", quorum: { requiredSigners: d.threshold, totalSigners: d.total } }, null, 2) };
      case "specter":
        return { filename: `${name}-specter.json`, mime: "application/json", content: JSON.stringify({ label: d.name, blockheight: 0, descriptor: d.descriptor }) };
      default:
        return { filename: `${name}-descriptor.txt`, mime: "text/plain", content: d.descriptor + "\n" };
    }
  },
  async vaultSignatures(account, psbt) {
    const v = vaults.get(account);
    const n = (psbt.match(/\+sig/g) ?? []).length;
    const keys = (v?.keys ?? []).map((k, i) => ({ fingerprint: k.fingerprint, label: k.label, source: k.source, signed: k.ours || i < n }));
    const signed = keys.filter((k) => k.signed).length;
    const needed = v?.threshold ?? 2;
    // An inheritance vault's reset pays no one but the vault itself.
    const destinations = psbt.includes("reset") ? [] : [{ address: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", amountSat: 50_000 }];
    return { keys, signed, needed, ready: signed >= needed, destinations };
  },
  async vaultCombine(_account, psbt) {
    await sleep(200);
    return psbt + "+sig";
  },
  async proposals(account) {
    return proposalsMock.filter((p) => !account || p.account === account);
  },
  async proposalSave(p) {
    const saved = { ...p, id: p.id || `p${Date.now()}`, createdAt: p.createdAt || now(), updatedAt: now() };
    proposalsMock = [saved, ...proposalsMock.filter((x) => x.id !== saved.id)];
    return saved;
  },
  async proposalDelete(id) {
    proposalsMock = proposalsMock.filter((p) => p.id !== id);
  },
  async fileExport(file) {
    await sleep(200);
    try {
      const url = URL.createObjectURL(new Blob([file.content], { type: file.mime }));
      const a = document.createElement("a");
      a.href = url;
      a.download = file.filename;
      a.click();
      URL.revokeObjectURL(url);
    } catch {
      /* preview only */
    }
    return true;
  },
  async groupCreate(req) {
    await sleep(500);
    if (!req.myName.trim()) throw "Add your name (up to 40 characters)";
    const groupId = `g${Date.now().toString(36)}`;
    const g: MockGroup = {
      vault: { groupId, name: req.name.trim() || "Vault", threshold: req.timer ? 2 : req.threshold, total: req.timer ? 3 : req.total, creator: true, proposal: null, account: null, names: { [ME]: req.myName.trim() }, created: now(), timer: req.timer ?? null },
      members: [ME],
      code: { code: "K7QM-2XPA-9TRD", link: "sessionswallet://join/K7QM2XPA9TRD", expires: now() + 86400 },
      setup: null,
      waiting: req.timer ? [{ pubkey: MOM, name: "Sam", at: now() }] : [{ pubkey: MOM, name: "Mia", at: now() }, { pubkey: DAN, name: "Dan", at: now() }],
    };
    groups.set(groupId, g);
    groupChats.set(groupId, { items: [], unread: 0 });
    groupChanged();
    return groupView(g);
  },
  async groupView(groupId) {
    return groupView(group(groupId));
  },
  async inheritView(account) {
    await sleep(120);
    return mockInheritView(account);
  },
  async inheritRoles() {
    return [...mockInherit.keys()].map((account) => {
      const v = mockInheritView(account);
      const left = v.timer.blocksLeft;
      const level = v.role !== "owner" || left === null ? 0 : left === 0 || left <= v.reminders[2] ? 2 : left <= v.reminders[0] ? 1 : 0;
      const unlock = v.timer.earliestUnlock;
      const key = `inh:${account}:${unlock}:${v.role === "heir" ? "open" : left === 0 ? "now" : level}`;
      const due = (v.role === "owner" && level > 0) || (v.role === "heir" && v.timer.unlockedSat > 0);
      const name = accounts.find((a) => a.id === account)?.name ?? "Vault";
      const notice =
        due && !mockSeen.has(key)
          ? v.role === "heir"
            ? { key, title: `${name} has unlocked`, body: "Your key alone can now move it. Open the vault to secure the funds." }
            : { key, title: `${name}: reset the timer`, body: left === 0 ? `${v.heirName} can now move what has unlocked. Reset the timer to start the count again.` : `${v.heirName} can claim in about ${Math.max(1, Math.round((left ?? 0) / 144))} days. Reset the timer to start the count again.` }
          : null;
      return {
        account,
        role: v.role,
        unlockedSat: v.timer.unlockedSat,
        ownerName: v.ownerName,
        heirName: v.heirName,
        totalSat: v.timer.totalSat,
        blocks: v.blocks,
        blocksLeft: left,
        earliestUnlock: unlock,
        level: level as 0 | 1 | 2,
        needsDevice: v.role === "owner" && !mockSeen.has(`registered:${account}`) && new URLSearchParams(location.search).has("unregistered") ? DEMO_HW : null,
        notice,
        ownerLeft: new URLSearchParams(location.search).has("ownerleft") && v.role === "heir",
        heirLeft: new URLSearchParams(location.search).has("heirleft") && v.role === "owner",
      };
    });
  },
  async inheritSeen(key) {
    if (mockSeen.has(key)) return false;
    mockSeen.add(key);
    return true;
  },
  async groupSendPhoneKey(groupId) {
    await sleep(600);
    return this.groupView(groupId);
  },
  async deviceUtcOffset() {
    const q = new URLSearchParams(location.search).get("utc");
    return q === null ? null : Number(q);
  },
  async inheritReset(account) {
    await sleep(500);
    const v = mockInheritView(account);
    if (v.role !== "owner") throw "Only the vault's owner resets its timer";
    if (!v.resetCoins) throw "No coin in this vault needs its timer reset yet";
    const amountSat = v.resetSat - 420;
    return { account, method: "bitcoinAddress", amountSat, feeSat: 420, handle: "psbt-reset", needsSignature: { psbtBase64: "cHNidP8BAHECAAAAAbreset", signaturesNeeded: 1 }, private: false, payjoin: false } as unknown as import("./types").SendQuote;
  },
  async inheritClaimPrepare(account, to) {
    await sleep(500);
    const v = mockInheritView(account);
    if (!v.timer.unlockedSat) throw `Nothing in this vault has unlocked yet. The first coin unlocks in about ${v.timer.blocksLeft} blocks`;
    const address = to.address?.trim() || "bc1qhw8v0e3k5m7p9r2t4x6z8a0c2e4g6j8l0n2q4s";
    if (!/^(bc1|[13])[a-zA-HJ-NP-Z0-9]{20,}$/.test(address)) throw "That isn't a bitcoin address";
    return { address, quote: { account, method: "bitcoinAddress", amountSat: v.timer.unlockedSat - 610, feeSat: 610, handle: "psbt-claim", private: false, payjoin: false } as unknown as import("./types").SendQuote };
  },
  async inheritClaimSend(account, quote) {
    await sleep(900);
    const a = accounts.find((x) => x.id === account);
    if (a) a.balance.confirmed = Math.max(0, a.balance.confirmed - quote.amountSat - quote.feeSat);
    const m = mockInherit.get(account);
    if (m) m.left = m.blocks - 900;
    return { id: "c1a1m" + "0".repeat(59), account, direction: "outgoing", amountSat: quote.amountSat, feeSat: quote.feeSat, status: "pending", method: "bitcoinAddress", timestamp: now(), description: null, token: null } as unknown as import("./types").Payment;
  },
  async inheritReportCheck(account) {
    await sleep(300);
    const m = mockInherit.get(account);
    if (m) Object.assign(m, { lastChecked: now(), due: false });
    return mockInheritView(account);
  },
  async inheritSetHeadsUp(account, on) {
    const m = mockInherit.get(account);
    if (m) m.headsUp = on;
  },
  async inheritDeviceShown(account) {
    mockSeen.add(`registered:${account}`);
  },
  async groupCode(groupId) {
    const g = group(groupId);
    g.code = { code: "M3RT-9QPX-ZK2D", link: "sessionswallet://join/M3RT9QPXZK2D", expires: now() + 86400 };
    return groupView(g);
  },
  async groupRequests(groupId) {
    await sleep(400);
    return group(groupId).waiting.slice(0, 1);
  },
  async groupApprove(groupId, joiner) {
    await sleep(400);
    const g = group(groupId);
    g.waiting = g.waiting.filter((w) => w.pubkey !== joiner.pubkey);
    if (g.members.length >= (g.vault.timer ? 2 : g.vault.total)) throw `This vault has all ${g.vault.timer ? 2 : g.vault.total} of its people`;
    g.members.push(joiner.pubkey);
    g.vault.names[joiner.pubkey] = joiner.name;
    mockAutoPropose(g);
    groupChanged();
    return groupView(g);
  },
  async groupIgnore(groupId, pubkey) {
    const g = group(groupId);
    g.waiting = g.waiting.filter((w) => w.pubkey !== pubkey);
  },
  async groupList() {
    return { vaults: [...groups.values()].map((g) => ({ ...g.vault })), invites: [], gone: [] };
  },
  async groupRespond() {},
  async groupAccounts() {
    return [...groups.values()].flatMap((g) => (g.vault.account ? [g.vault.account] : []));
  },
  async linkOffer() {
    linkStarted = Date.now();
    return { qr: "sessionswallet://link/" + "ab".repeat(32) + "/" + "cd".repeat(16), expiresAt: Math.floor(Date.now() / 1000) + 900 };
  },
  async linkPoll() {
    const t = Date.now() - linkStarted;
    if (t < 4000) return { state: "waiting" as const };
    if (t < 9000) return { state: "code" as const, code: "482 913", from: "Android phone" };
    return { state: "ready" as const, from: "Android phone" };
  },
  async linkFinish(passcode) {
    await this.restoreWallet(DEMO_PHRASE, passcode);
  },
  async linkCancel() {},
  async linkScan(qr) {
    await sleep(700);
    if (!qr.startsWith("sessionswallet://link/")) throw "That isn't a Sessions Wallet link code";
    return { code: "482 913" };
  },
  async linkSend(passcode) {
    await sleep(900);
    if (passcode.length < 6) throw "Wrong passcode";
    mockDevices = [...mockDevices.filter((d) => d.id !== "mac1"), { id: "mac1", name: "Mac", kind: "desktop", seenAt: Math.floor(Date.now() / 1000), thisDevice: false }];
  },
  async setSecureScreen() {},
  async syncStatus() {
    if (new URLSearchParams(location.search).has("tordevices")) {
      const seenAt = Math.floor(Date.now() / 1000) - 3600;
      const mine = mockTor.since === null ? "off" : "on";
      return {
        devices: [
          { ...mockDevices[0], tor: mine },
          { id: "mac1", name: "MacBook Pro", kind: "desktop", seenAt, thisDevice: false, tor: "on" },
          { id: "pix7", name: "Pixel 7 Pro", kind: "phone", seenAt, thisDevice: false, tor: "failed" },
          { id: "old1", name: "Old tablet", kind: "phone", seenAt, thisDevice: false },
        ],
        lastSyncAt: seenAt,
      };
    }
    return { devices: mockDevices, lastSyncAt: Math.floor(Date.now() / 1000) - 60 };
  },
  async removeLinkedDevice(id) {
    await sleep(300);
    mockDevices = mockDevices.filter((d) => d.id !== id || d.thisDevice);
    return { devices: mockDevices, lastSyncAt: Math.floor(Date.now() / 1000) };
  },
  async syncNow() {
    await sleep(800);
    return { devices: mockDevices, lastSyncAt: Math.floor(Date.now() / 1000) };
  },
  async testConnection(url) {
    await sleep(700);
    if (/slow/i.test(url)) return { ok: false, encrypted: false, millis: 0, error: "umbrel.local is there, but took too long to answer. A home node can be slow while it's busy or still syncing: give it a moment and try again." };
    const t = url.trim();
    if (!t) throw "That Electrum server address is empty";
    if (/umbrel/i.test(t)) {
      const host = t.replace(/^\w+:\/\//, "").replace(/:\d+.*$/, "");
      return { ok: true, url: `tcp://${host}:50001`, height: 921345, encrypted: false, millis: 84 };
    }
    return { ok: false, encrypted: false, millis: 0, error: `Couldn't find ${t.replace(/:\d+$/, "")}. Check the address.` };
  },
  async allowLocalNetwork() {
    return true;
  },
  async chainStatus() {
    const n = mockNodes.saved.find((x) => x.id === mockNodes.current);
    const pub = (await this.publicServers()).find((x) => x.url === mockNodes.current);
    // `?chaindown=1`: a server picked by hand has stopped answering.
    const down = typeof location !== "undefined" && /[?&]chaindown=1/.test(location.search) && !!mockNodes.current;
    return mockNodes.current && (n || pub)
      ? { custom: true, server: mockNodes.current, name: n?.name ?? pub?.name, connected: !down, height: down ? null : 921345, error: down ? "It didn't answer in time" : null }
      : { custom: false, server: "public servers", connected: true, height: 921345 };
  },
  async posSettings() {
    return structuredClone(mockPos);
  },
  async liquidView() {
    const canSwitch = accounts.filter((a) => a.rail !== "liquid" && a.pays.includes("bolt11")).map((a) => a.id);
    return { account: mockLiquid.account ? "liquid" : null, swaps: mockLiquid.swaps.filter((id) => canSwitch.includes(id)), canSwitch, provider: "Indra" };
  },
  async liquidAdd(name) {
    await sleep(400);
    if (mockLiquid.account) throw "The Liquid account is already added";
    mockBackupSoon();
    accounts.push({ ...mockLiquidAccount(0), name: name?.trim() || "Liquid" });
    mockLiquid.account = true;
    if (!layout.modules.some((m) => m.id === "liquid:liquid")) layout = { ...layout, modules: [...layout.modules, { id: "liquid:liquid", size: "small" }] };
    return "liquid";
  },
  async liquidSetSwaps(account, on) {
    await sleep(150);
    mockBackupSoon();
    mockLiquid.swaps = mockLiquid.swaps.filter((id) => id !== account);
    if (on) mockLiquid.swaps.push(account);
  },
  async liquidSwapEstimate(from, to, amountSat) {
    await sleep(120);
    const [a, b] = [find(from), find(to)];
    if (a.rail === "liquid" && b.receives.includes("bolt11")) return mockSwapEstimate("liquidAddress", amountSat);
    if (b.rail === "liquid" && a.pays.includes("bolt11")) return mockSwapEstimate("bolt11", amountSat);
    return null;
  },
  async liquidRefresh() {
    await sleep(600);
  },
  async silentView() {
    return mockSilentView();
  },
  async silentSet(on, account, server) {
    await sleep(200);
    if (server && !/^(ssl|tcp):\/\/[^\s/:]+:\d+$/.test(server.trim())) throw "A server address looks like ssl://host:50002 or tcp://host:50001";
    if (on && (!mockSilent.on || mockSilent.account !== account || mockSilent.ownServer !== (server?.trim() || null))) mockSilent.since = Date.now();
    mockSilent.on = on;
    mockSilent.account = account;
    mockSilent.ownServer = server?.trim() || null;
    return mockSilentView();
  },
  async silentRescan() {
    await sleep(200);
    mockSilent.since = Date.now();
    return mockSilentView();
  },
  async savePosSettings(settings) {
    await sleep(150);
    for (const i of settings.items) {
      if (!i.name.trim()) throw "Give each item a name of 1 to 40 characters";
      if (!(i.price > 0)) throw `“${i.name}” needs a price`;
    }
    mockPos = structuredClone({ ...settings, currency: settings.currency.trim().toUpperCase(), items: settings.items.map((i) => ({ ...i, name: i.name.trim() })) });
    mockBackupSoon();
    return structuredClone(mockPos);
  },
  async nodes() {
    return structuredClone(mockNodes);
  },
  async saveNode(url, name, select) {
    await sleep(300);
    const t = url.trim();
    const id = t.includes("://") ? t : `tcp://${t}`;
    const label = name.trim() || id.replace(/^\w+:\/\//, "").replace(/:\d+$/, "");
    const had = mockNodes.saved.find((n) => n.id === id);
    if (had) had.name = label;
    else mockNodes.saved.push({ id, name: label });
    if (select) mockNodes.current = id;
    return structuredClone(mockNodes);
  },
  async useNode(url) {
    await sleep(400);
    mockNodes.current = url;
    return structuredClone(mockNodes);
  },
  async forgetNode(url) {
    mockNodes.saved = mockNodes.saved.filter((n) => n.id !== url);
    if (mockNodes.current === url) mockNodes.current = null;
    return structuredClone(mockNodes);
  },
  async nodeLog() {
    return "Sessions Wallet (preview)\n12:00:00 test: trying tcp://umbrel.local:50001\n12:00:00 umbrel.local: found at 192.168.1.20 (12 ms)";
  },
  async privatePayPrepare(input, amountSat, from, hub) {
    await sleep(700);
    const amount = amountSat ?? (input.startsWith("lnbc") ? 21000 : null);
    if (!amount) throw "Enter an amount";
    find(hub);
    const maxFeeSat = Math.max(Math.ceil(amount / 100), 2) + Math.max(Math.ceil(amount / 200), 2) + 3;
    const have = find(from).balance.confirmed;
    if (have < amount + maxFeeSat) throw `Not enough funds: need ${(amount + maxFeeSat).toLocaleString()} sats, have ${have.toLocaleString()} sats`;
    mockPrivate = { id: `pp${Date.now()}`, amountSat: amount, maxFeeSat, from, hub };
    return mockPrivate;
  },
  async privatePay(id) {
    await sleep(2200);
    const q = mockPrivate;
    if (!q || q.id !== id) throw "That payment expired. Review it again";
    mockPrivate = null;
    const fee = Math.ceil(q.maxFeeSat / 2);
    find(q.from).balance.confirmed -= q.amountSat + q.maxFeeSat;
    find(q.hub).balance.confirmed += q.maxFeeSat - fee;
    const pay = p(`x${Date.now()}`, q.from, "outgoing", q.amountSat, fee, "bolt11", now(), "Paid privately", "complete");
    activity.unshift(pay);
    return [pay];
  },
  async privateReceiveQuote(into, amountSat) {
    const q = await this.receiveQuote(into, "bolt11", amountSat === null ? null : amountSat - (Math.max(Math.floor(amountSat / 100), 2) + 2));
    if (!q) return null;
    const guess = (n: number) => Math.max(Math.floor(n / 100), 2) + 2;
    let min = q.minSat;
    while (min - guess(min) < q.minSat) min += 1;
    return { ...q, minSat: min, totalFeeSat: q.totalFeeSat != null && amountSat ? q.totalFeeSat + guess(amountSat) : q.totalFeeSat };
  },
  async privateReceive(into, hub, amountSat) {
    await sleep(400);
    find(into);
    find(hub);
    lastReceive = { account: into, method: "bolt11", amountSat };
    return { method: "bolt11", request: "lnbc210u1pjprivatexamplepp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpusp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygs9qrsgq", amountSat, feeSat: Math.max(Math.ceil(amountSat / 100), 2) + 2, expiresAt: now() + 3600 };
  },
  async groupDelete(groupId) {
    await sleep(300);
    groups.delete(groupId);
    groupChanged();
  },
  async groupLeave(account) {
    await sleep(400);
    for (const [id, g] of groups) if (g.vault.account === account) groups.delete(id);
    accounts = accounts.filter((a) => a.id !== account);
    groupSpends.delete(account);
    groupChanged();
  },
  async groupSummary() {
    return groupSummaryNow();
  },
  async onGroupChanged(cb) {
    groupListeners.add(cb);
    return () => groupListeners.delete(cb);
  },
  async groupSpends(account) {
    await sleep(200);
    return (groupSpends.get(account) ?? []).map((x) => JSON.parse(JSON.stringify(x)));
  },
  async groupSpendPropose(account, _psbt, note) {
    await sleep(500);
    const inh = mockInherit.get(account);
    if (inh) {
      // Two people, three keys: our phone has signed, our Ledger can still.
      const v = mockInheritView(account);
      const sp = mockSpend(account, `s${Date.now().toString(36)}`, "You", Math.max(0, v.resetSat - 420), note ?? "");
      const other = inh.role === "owner" ? inh.heir : inh.owner;
      Object.assign(sp, { to: "This vault", feeSat: 420, canSignMore: inh.role === "owner", signers: [sp.signers[0], { pubkey: MOM, name: other, me: false, state: "waiting", note: "" }] });
      groupSpends.set(account, [sp, ...(groupSpends.get(account) ?? [])]);
      groupChanged();
      return JSON.parse(JSON.stringify(sp));
    }
    const sp = mockSpend(account, `s${Date.now().toString(36)}`, "You", 250_000, note ?? "");
    groupSpends.set(account, [sp, ...(groupSpends.get(account) ?? [])]);
    const g = [...groups.values()].find((x) => x.vault.account === account);
    if (g) groupChats.get(g.vault.groupId)?.items.push(mockEvent("You proposed 250,000 sats", "warn", sp.id));
    // Mia answers a little later: a decline, so that screen can be seen.
    setTimeout(() => {
      const m = sp.signers.find((x) => x.name === "Mia")!;
      if (sp.cancelled || sp.txid) return;
      m.state = "declined";
      m.note = "Can we wait for the second quote?";
      groupChanged();
    }, 4000);
    groupChanged();
    return JSON.parse(JSON.stringify(sp));
  },
  async groupSpendSign(account, id) {
    return this.groupSpendSignPhone(account, id);
  },
  async groupSpendSignPhone(account, id) {
    await sleep(600);
    const sp = (groupSpends.get(account) ?? []).find((x) => x.id === id);
    if (!sp) throw "That payment isn't in this vault any more";
    const me = sp.signers.find((x) => x.me)!;
    if (me.state !== "signed") {
      me.state = "signed";
      me.note = "";
      sp.signed += 1;
    } else if (sp.canSignMore) {
      // Our second key (an inheritance vault's owner: the Ledger).
      sp.signed += 1;
      sp.canSignMore = false;
    }
    sp.ready = sp.signed >= sp.needed;
    sp.needsMe = false;
    const g = [...groups.values()].find((x) => x.vault.account === account);
    if (g) groupChats.get(g.vault.groupId)?.items.push(mockEvent(`You signed · ${sp.signed} of ${sp.needed}`, "good", sp.id));
    groupChanged();
    return JSON.parse(JSON.stringify(sp));
  },
  async groupSpendDecline(account, id, note) {
    await sleep(400);
    const sp = (groupSpends.get(account) ?? []).find((x) => x.id === id);
    if (!sp) throw "That payment isn't in this vault any more";
    const me = sp.signers.find((x) => x.me)!;
    me.state = "declined";
    me.note = note ?? "";
    sp.needsMe = false;
    groupChanged();
    return JSON.parse(JSON.stringify(sp));
  },
  async groupSpendCancel(account, id) {
    await sleep(400);
    const sp = (groupSpends.get(account) ?? []).find((x) => x.id === id);
    if (sp) sp.cancelled = true;
    groupChanged();
  },
  async groupSpendSent(account, id, txid) {
    const sp = (groupSpends.get(account) ?? []).find((x) => x.id === id);
    if (sp) sp.txid = txid;
    const g = [...groups.values()].find((x) => x.vault.account === account);
    if (g && sp) groupChats.get(g.vault.groupId)?.items.push(mockEvent(`Sent · ${sp.amountSat.toLocaleString("en-US")} sats`, "sent", sp.id));
    groupChanged();
  },
  async groupChat(groupId) {
    await sleep(200);
    const g = group(groupId);
    return {
      groupId,
      name: g.vault.name,
      account: g.vault.account,
      people: g.members.map((p) => ({ pubkey: p, name: p === ME ? "You" : (g.vault.names[p] ?? "Someone"), me: p === ME })),
      items: [...(groupChats.get(groupId)?.items ?? [])],
    };
  },
  async groupChatSend(groupId, text) {
    await sleep(150);
    groupChats.get(groupId)?.items.push({ id: `t${Math.random()}`, at: now(), kind: "text", from: ME, name: "You", mine: true, text, spend: null, tone: "plain" });
  },
  async groupChatRead(groupId) {
    const c = groupChats.get(groupId);
    if (c && c.unread) {
      c.unread = 0;
      groupChanged();
    }
  },
  async groupSetName() {},
  async groupPropose(groupId, slots) {
    await sleep(400);
    const g = group(groupId);
    if (slots.length !== g.vault.total) throw `Assign all ${g.vault.total} keys`;
    g.vault.proposal = "p1";
    g.code = null;
    g.setup = {
      proposal: { id: "p1", name: g.vault.name, threshold: g.vault.threshold, slots, network: "bitcoin" },
      proposer: ME,
      slots: slots.map((s) => ({ ...s, key: null, fingerprint: null, device: null, confirmed: false })),
      descriptor: null, hash: null, firstAddress: null, finalized: false, ready: false, problems: [],
    };
    return groupView(g);
  },
  async groupSubmitKey(groupId, slot, key, device, source) {
    await sleep(400);
    const g = group(groupId);
    const st = g.setup!;
    const fp = key.slice(1, 9);
    if (st.slots.some((x, i) => i !== slot && x.fingerprint === fp)) throw "That key is already in this vault. Each key needs its own device or seed";
    Object.assign(st.slots[slot], { key, fingerprint: fp, device });
    g.vault.myDevice = source === "device" ? device : null;
    groupChanged();
    if (st.proposal.timer) {
      // The heir's phone adds its key by itself a moment later.
      setTimeout(async () => {
        if (!groups.has(groupId)) return;
        if (!st.slots[2].key) Object.assign(st.slots[2], { key: fakeKey("0f056943"), fingerprint: "0f056943", device: "This phone" });
        await mockInheritFinish(g);
      }, 2500);
      return groupView(g);
    }
    // The others add theirs one by one; the last key finishes the vault.
    const others = st.slots.flatMap((x, i) => (!x.key && x.holder !== ME ? [i] : []));
    others.forEach((i, n) =>
      setTimeout(async () => {
        if (!groups.has(groupId) || st.slots[i].key) return;
        Object.assign(st.slots[i], { key: fakeKey(randFp() + i), fingerprint: randFp(), device: n ? "This phone" : "Jade" });
        if (st.slots.every((x) => x.key) && !g.vault.account) {
          st.descriptor = `wsh(sortedmulti(${st.proposal.threshold},…))#mock`;
          st.hash = "4d2c9a7e" + "0".repeat(56);
          st.firstAddress = "bc1q9d4ywgfnd8h43da5tpcxcn6ajv590cg6d3tg6axemvljvjp7xdtq3t3n5w";
          st.finalized = true;
          await mockApi.groupConfirm(groupId);
        }
        groupChanged();
      }, 2500 * (n + 1)),
    );
    return groupView(g);
  },
  async groupFinalize(groupId) {
    await sleep(400);
    const st = group(groupId).setup!;
    st.finalized = true;
    st.slots.forEach((x) => { if (x.holder !== ME) x.confirmed = true; });
    return groupView(group(groupId));
  },
  async groupConfirm(groupId) {
    await sleep(500);
    const g = group(groupId);
    const st = g.setup!;
    st.slots.forEach((x) => { x.confirmed = true; });
    st.ready = true;
    const a = await this.vaultCreate({ name: g.vault.name, threshold: st.proposal.threshold, keys: st.slots.map((x) => ({ key: x.key!, label: x.label, source: x.holder === ME && x.device === "This phone" ? { type: "phone", account: 0 } : { type: "external" } })) });
    g.vault.account = a.id;
    // A received payment waiting for us, and some conversation, to look at.
    groupSpends.set(a.id, [mockSpend(a.id, "s-roof", "Mia", 250_000, "Roof repair deposit")]);
    const chat = groupChats.get(groupId) ?? { items: [], unread: 0 };
    chat.items.push(
      mockEvent(`Vault ready · ${st.proposal.threshold} of ${st.slots.length}`, "good"),
      { id: "c1", at: now(), kind: "text", from: DAN, name: "Dan", mine: false, text: "Roofer wants a deposit by Friday.", spend: null, tone: "plain" },
      { id: "c2", at: now(), kind: "event", from: MOM, name: "Mia", mine: false, text: "Mia proposed 250,000 sats", spend: "s-roof", tone: "warn" },
      { id: "c3", at: now(), kind: "text", from: MOM, name: "Mia", mine: false, text: "Signed mine. Needs one more.", spend: null, tone: "plain" },
    );
    chat.unread = 2;
    groupChats.set(groupId, chat);
    groupChanged();
    return a;
  },
  async groupJoinLookup(code) {
    await sleep(500);
    const c = code.trim().replace(/^sessionswallet:\/\/join\//, "").replace(/[-\s]/g, "").toUpperCase();
    if (!/^[0-9A-HJKMNP-TV-Z]{12}$/.test(c)) throw "That isn't a join code (12 letters and numbers)";
    // Preview: a code starting with H is an invitation to be an heir.
    return { name: "Family vault", host: "b".repeat(64), hostNpub: "npub1h0ujkgtktmqw4xx7cxv2r6mevhqeekgxg9r5qumw7t4q5dfanx4qkwxe4w", timer: c.startsWith("H") ? 52_560 : null };
  },
  async groupJoinSend(code, name) {
    await sleep(500);
    if (!name.trim()) throw "Add your name (up to 40 characters) so they know it's you";
    if (code.trim().replace(/^sessionswallet:\/\/join\//, "").toUpperCase().startsWith("H")) {
      setTimeout(() => {
        const groupId = `j${Date.now().toString(36)}`;
        const g: MockGroup = {
          vault: { groupId, name: "Family vault", threshold: 2, total: 3, creator: false, proposal: null, account: null, names: { [MOM]: "Ben", [ME]: name.trim() }, created: now(), timer: 52_560 },
          members: [MOM, ME],
          code: null,
          setup: null,
          waiting: [],
        };
        groups.set(groupId, g);
        groupChats.set(groupId, { items: [], unread: 0 });
        mockAutoPropose(g);
        groupChanged();
      }, 2500);
      return;
    }
    // They approve a moment later: the vault shows up, waiting for our key.
    setTimeout(() => {
      const groupId = `j${Date.now().toString(36)}`;
      const g: MockGroup = {
        vault: { groupId, name: "Family vault", threshold: 2, total: 3, creator: false, proposal: null, account: null, names: { [MOM]: "Mia", [DAN]: "Dan", [ME]: name.trim() }, created: now() },
        members: [MOM, DAN, ME],
        code: null,
        setup: null,
        waiting: [],
      };
      mockAutoPropose(g);
      g.setup!.proposer = MOM;
      groups.set(groupId, g);
      groupChats.set(groupId, { items: [], unread: 0 });
      groupChanged();
    }, 3000);
  },
  async groupDiagnostics() {
    return "Sessions Wallet preview\nGroup messaging: pretend\nNo requests leave the preview.";
  },
  async nostrIdentity() {
    return { ...nostrId };
  },
  async nostrUpdate(update) {
    await sleep(200);
    if (update.socialNpub !== undefined) {
      const v = update.socialNpub.trim();
      if (v.startsWith("nsec")) throw "That's a secret key (nsec). Never share it: paste your npub instead";
      if (v && !/^(nostr:)?npub1[02-9ac-hj-np-z]{58}$/.test(v)) throw "That isn't an npub";
      nostrId.socialNpub = v ? v.replace(/^nostr:/, "") : null;
      if (!v) nostrId.discoverable = false;
    }
    if (update.invites) nostrId.invites = update.invites;
    if (update.discoverable !== undefined) {
      if (update.discoverable && !nostrId.socialNpub) throw "Link your npub first";
      nostrId.discoverable = update.discoverable;
    }
    return { ...nostrId };
  },
  async nwcList() {
    return nwc.map((n) => ({ ...n.c }));
  },
  async nwcCreate(req) {
    await sleep(300);
    if (!req.name.trim()) throw "Name the app (up to 40 characters)";
    const id = `n${Date.now().toString(36)}`;
    const c: NwcConnection = { id, name: req.name.trim(), createdAt: now(), lastUsedAt: null, enabled: true, permissions: req.permissions, budgetSat: req.budgetSat, budgetPeriod: req.budgetPeriod, maxPerPaymentSat: req.maxPerPaymentSat, spentSat: 0, relay: "wss://relay.primal.net" };
    const uri = `nostr+walletconnect://${"7e".repeat(32)}?relay=wss%3A%2F%2Frelay.primal.net&secret=${"5c".repeat(32)}`;
    nwc.push({ c, uri });
    return { connection: { ...c }, uri };
  },
  async nwcUpdate(id, patch) {
    const n = nwc.find((x) => x.c.id === id);
    if (!n) throw "That connection is gone";
    Object.assign(n.c, Object.fromEntries(Object.entries(patch).filter(([, v]) => v !== undefined)));
    return { ...n.c };
  },
  async nwcDelete(id) {
    nwc = nwc.filter((x) => x.c.id !== id);
  },
  async nwcUri(id) {
    const n = nwc.find((x) => x.c.id === id);
    if (!n) throw "That connection is gone";
    return n.uri;
  },
  async alertsStatus() {
    return { ...alerts };
  },
  async alertsRequestNotifications() {
    alerts.notifications = "granted";
    return { ...alerts };
  },
  async alertsRequestUnrestricted() {
    alerts.unrestricted = true;
    return { ...alerts };
  },
  async onPayment(cb) {
    paymentListeners.add(cb);
    return () => paymentListeners.delete(cb);
  },
  async onChange() {
    return () => {};
  },
  async onWalletChanged() {
    return () => {};
  },
  async unavailableAccounts() {
    return [];
  },
  async feeRates() {
    await sleep(300);
    return { fast: 6, normal: 4, slow: 2 };
  },
  async btcPrice(currency) {
    return currency === "CAD" ? 152_340 : 111_800;
  },
  async btcPriceAt(currency) {
    mockPastPriceAsked += 1;
    await sleep(250);
    // Preview (?bills=noprice): a server without price history.
    if (/[?&]bills=noprice/.test(location.search)) return null;
    return currency === "CAD" ? 149_900 : currency === "USD" ? 109_600 : currency === "EUR" ? 93_200 : null;
  },
  async spendState() {
    return { signedIn: spendSignedIn, orders: [...spendOrders] };
  },
  async bitrefillSignIn() {
    // Pretend the browser opened and came back.
    void sleep(1200).then(() => {
      spendSignedIn = true;
      spendListeners.forEach((cb) => cb({ ok: true, error: null }));
    });
  },
  async bitrefillFinishSignIn() {
    spendSignedIn = true;
    return { signedIn: true, orders: [...spendOrders] };
  },
  async bitrefillSignOut() {
    spendSignedIn = false;
    return { signedIn: false, orders: [...spendOrders] };
  },
  async bitrefillSearch(query) {
    if (!spendSignedIn) throw "Sign in to Bitrefill to continue";
    await sleep(350);
    const q = query.query.trim().toLowerCase();
    const all = SHOP.filter((p) => !q || p.name.toLowerCase().includes(q));
    const products = all.filter((p) => !query.category || p.categories.includes(query.category));
    const counts = new Map<string, number>();
    for (const p of all) for (const c of p.categories) counts.set(c, (counts.get(c) ?? 0) + 1);
    // Short pages here, so "Show more" can be tried in the preview.
    const perPage = 5;
    const page = Math.max(1, query.page ?? 1);
    return {
      products: products.slice((page - 1) * perPage, page * perPage).map(({ id, name, currency, inStock, categories }) => ({ id, name, currency, inStock, categories })),
      categories: [...counts].map(([id, count]) => ({ id, count })).sort((a, b) => b.count - a.count),
      found: products.length,
      page,
      perPage,
    };
  },
  async bitrefillProduct(id) {
    await sleep(300);
    const p = shopItem(id);
    const d: GiftDetails = {
      id: p.id,
      name: p.name,
      currency: p.currency,
      country: "CA",
      inStock: p.inStock,
      subtitle: p.note,
      // About what CAD costs in sats in the preview.
      packages: p.packages.map((v) => ({ value: String(v), currency: p.currency, priceSat: Math.round((v / 152_340) * 1e8) })),
      range: p.max ? { min: p.min, max: p.max, step: 0.01 } : null,
      instructions: "How to use your card:\n• In store: show the code at the till.\n• Online: enter the code at checkout.",
      terms: "Not redeemable for cash. Treat this card like cash: it can't be replaced if lost.",
      buyable: p.inStock,
      blocked: p.inStock ? null : "Out of stock right now. Try again later.",
    };
    return d;
  },
  async bitrefillBuy(productId, value) {
    await sleep(500);
    const p = shopItem(productId);
    const order: SpendOrder = {
      invoiceId: `demo-${Date.now()}`,
      productId,
      name: p.name,
      value,
      currency: p.currency,
      // A real (expired) invoice from the BOLT11 spec, so the Send screen can read it.
      bolt11:
        "lnbc2500u1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpu9qrsgquk0rl77nj30yxdy8j9vdx85fkpmdla2087ne0xh8nhedh8w27kyke0lp53ut353s06fv3qfegext0eh0ymjpf39tuven09sam30g4vgpfna3rh",
      createdAt: now(),
      expiresAt: now() + 900,
      state: "waiting",
    };
    spendOrders = [...spendOrders, order];
    return order;
  },
  async bitrefillCheck(invoiceId) {
    await sleep(300);
    const order = spendOrders.find((o) => o.invoiceId === invoiceId);
    if (!order) return { order: null, cards: [], progress: "waiting" as const };
    // Pretend it's paid on the second look and delivered on the third.
    const looks = (spendChecks.get(invoiceId) ?? 0) + 1;
    spendChecks.set(invoiceId, looks);
    if (looks < 2) return { order, cards: [], progress: "waiting" as const };
    if (looks < 3) {
      order.state = "paid";
      return { order, cards: [], progress: "paid" as const };
    }
    const card: GiftCard = {
      id: `bf-${invoiceId}`,
      source: "bitrefill",
      orderId: invoiceId,
      productId: order.productId,
      name: order.name,
      value: order.value,
      currency: order.currency,
      code: "7741 0093 6625 1840",
      pin: "0731",
      instructions: "Show the code at the till, or enter it at checkout online.",
      addedAt: now(),
      archived: false,
    };
    giftCards = [card, ...giftCards];
    spendOrders = spendOrders.filter((o) => o.invoiceId !== invoiceId);
    return { order: null, cards: [card], progress: "delivered" as const };
  },
  async bitrefillDismiss(invoiceId) {
    spendOrders = spendOrders.filter((o) => o.invoiceId !== invoiceId);
    return { signedIn: spendSignedIn, orders: [...spendOrders] };
  },
  async bitrefillOrders(cursor) {
    if (!spendSignedIn) throw "Sign in to Bitrefill to continue";
    await sleep(500);
    const shops = ["Northside Grocer", "Fuel & Go", "Brew Lane Coffee", "StreamBox", "Skyway Air", "Harbour Hardware"];
    const from = cursor ? Number(cursor) : 0;
    const orders = Array.from({ length: 5 }, (_, i) => {
      const n = from + i;
      const invoiceId = `past-${n}`;
      return { invoiceId, name: shops[n % shops.length], value: String(10 + (n % 4) * 15), currency: "CAD", at: now() - (n + 1) * 9 * 86_400, cards: 1, here: giftCards.some((c) => c.invoiceId === invoiceId) };
    });
    return { orders, next: from + 5 < 12 ? String(from + 5) : null };
  },
  async bitrefillImportOrder(invoiceId) {
    await sleep(700);
    const n = Number(invoiceId.replace("past-", ""));
    if (giftCards.some((c) => c.invoiceId === invoiceId)) return { found: 1, added: 0, changed: 0 };
    const shops = ["Northside Grocer", "Fuel & Go", "Brew Lane Coffee", "StreamBox", "Skyway Air", "Harbour Hardware"];
    giftCards = [{ id: `bf-${invoiceId}`, source: "bitrefill", orderId: invoiceId, invoiceId, name: shops[n % shops.length], value: String(10 + (n % 4) * 15), currency: "CAD", code: `PAST-${1000 + n}-DEMO`, addedAt: now() - (n + 1) * 9 * 86_400, archived: false }, ...giftCards];
    return { found: 1, added: 1, changed: 0 };
  },
  async bitrefillSync() {
    return { found: 0, added: 0, changed: 0 };
  },
  async cards() {
    return [...giftCards].sort((a, b) => b.addedAt - a.addedAt);
  },
  async cardSave(edit) {
    if (!edit.name.trim()) throw "Give the card a name";
    if (!edit.code?.trim() && !edit.pin?.trim() && !edit.link?.trim()) throw "Add the card's code or its link";
    if (edit.link?.trim() && !edit.link.trim().startsWith("https://")) throw "Links must start with https://";
    const clean = (v?: string) => v?.trim() || undefined;
    const old = giftCards.find((c) => c.id === edit.id);
    const card: GiftCard = {
      ...(old ?? { id: `m-${Date.now()}`, source: "manual" as const, addedAt: now(), archived: false }),
      name: edit.name.trim(),
      value: clean(edit.value),
      currency: clean(edit.currency)?.toUpperCase(),
      code: clean(edit.code),
      pin: clean(edit.pin),
      link: clean(edit.link),
    };
    giftCards = old ? giftCards.map((c) => (c.id === card.id ? card : c)) : [card, ...giftCards];
    return card;
  },
  async cardArchive(id, archived) {
    giftCards = giftCards.map((c) => (c.id === id ? { ...c, archived } : c));
    const card = giftCards.find((c) => c.id === id);
    return card?.source === "bitrefill" ? (spendSignedIn ? "bitrefill" : "later") : "here";
  },
  async cardDelete(id) {
    giftCards = giftCards.filter((c) => c.id !== id);
  },
  async cardReadBarcode(width, height) {
    await sleep(500);
    // The preview can't read pictures: a tiny one stands for "nothing found".
    return width * height < 100_000 ? null : { kind: "code128", text: "917993666311186034928155207716" };
  },
  async cardSetBarcode(id, barcode) {
    giftCards = giftCards.map((c) => (c.id === id ? { ...c, barcode } : c));
  },
  async cardOpenLink() {
    /* nowhere to go in the preview */
  },
  async spendDiagnostics() {
    return "Sessions Wallet preview\nBitrefill: pretend shop\nNo requests leave the preview.";
  },
  async onSpendSignedIn(cb) {
    spendListeners.add(cb);
    return () => spendListeners.delete(cb);
  },
  async btcmapStatus(): Promise<BtcMapStatus> {
    return { places: btcmapSynced ? BTC_PLACES.length : 0, syncedAt: btcmapSynced };
  },
  async btcmapSync() {
    if (!btcmapSynced) await sleep(900);
    btcmapSynced = btcmapSynced || now();
    return { places: BTC_PLACES.length, syncedAt: btcmapSynced };
  },
  async btcmapNear(q) {
    if (!btcmapSynced) return { total: 0, kinds: {}, places: [] };
    const within = btcNear(q.lat, q.lon).filter((p) => q.radiusKm === null || p.distanceM <= q.radiusKm * 1000);
    const kinds: Partial<Record<BtcKind, number>> = {};
    for (const p of within) kinds[p.kind] = (kinds[p.kind] ?? 0) + 1;
    const wanted = within.filter((p) => !q.kind || p.kind === q.kind);
    return { total: wanted.length, kinds, places: wanted.slice(0, q.limit ?? 60) };
  },
  async btcmapPlace(id): Promise<BtcPlaceDetails> {
    await sleep(350);
    const p = BTC_PLACES.find((x) => x.id === id);
    if (!p) throw "BTC Map no longer lists this place";
    const fresh = !!p.verified && Date.now() - Date.parse(p.verified) < 365 * 86_400_000;
    return {
      ...p,
      fresh,
      address: id === 7 ? null : "214 Brew Lane, Calgary",
      hours: id === 7 ? null : "Mo-Sa 07:00-18:00",
      phone: id % 2 ? "+1 403 555 0142" : null,
      website: id % 3 ? "https://example.com" : null,
      description: null,
      needsApp: null,
      lightning: p.kind !== "atm",
      onchain: id % 2 === 0,
      contactless: id === 1,
    };
  },
  async btcmapOpen() {
    await sleep(100);
  },
  async freedomiaState() {
    return freedomia;
  },
  async freedomiaOpen(page) {
    // The preview has no outside page: pretend the sign-in went through.
    await sleep(700);
    if (page === "signin") freedomia = { ...freedomia, signedIn: true };
    return { closed: true, reached: page === "signin" };
  },
  async freedomiaRefresh() {
    await sleep(900);
    if (!freedomia.signedIn) return freedomia;
    const cards = [
      { id: "preview-1", last4: "4417", alias: null, address: "satoshi@freedomia.io", active: true, balance: 182.4 },
      { id: "preview-2", last4: "9032", alias: null, address: "travel@freedomia.io", active: true, balance: 45 },
    ];
    freedomia = { signedIn: true, cards, total: 227.4, updatedAt: now() };
    return freedomia;
  },
  async freedomiaSignOut() {
    freedomia = { signedIn: false, cards: [], total: null, updatedAt: 0 };
    return freedomia;
  },
  async onFreedomiaClosed(cb) {
    freedomiaListeners.add(cb);
    return () => freedomiaListeners.delete(cb);
  },
  async bitcoinwellState() {
    return bitcoinwell;
  },
  async bitcoinwellSave(typedTag) {
    await sleep(200);
    const typed = typedTag.trim().replace(/^lightning:/i, "");
    const [name, host] = typed.split("@");
    if (host !== undefined && host.toLowerCase() !== "sell.btcw.app") throw new Error("That isn't a Bitcoin Well sell address. It ends in @sell.btcw.app");
    if (!name) throw new Error("Enter your welltag: the name before @sell.btcw.app in your Bitcoin Well sell address");
    if (!/^[a-z0-9._-]{1,64}$/i.test(name)) throw new Error("A welltag is letters, numbers, dots, dashes and underscores, with no spaces");
    const welltag = name.toLowerCase();
    bitcoinwell = { ...bitcoinwell, setUp: true, welltag, sellAddress: `${welltag}@sell.btcw.app` };
    return bitcoinwell;
  },
  async bitcoinwellForget() {
    bitcoinwell = { ...bitcoinwell, setUp: false, welltag: "", sellAddress: null };
    return bitcoinwell;
  },
  async bitcoinwellBuysTo(address) {
    await sleep(150);
    if (address !== null && !/^[^@\s]+@[^@\s]+\.[a-z]{2,}$/i.test(address.trim())) throw new Error("That isn't a Lightning address");
    bitcoinwell = { ...bitcoinwell, buysTo: address ? address.trim().toLowerCase() : null };
    return bitcoinwell;
  },
  async bitcoinwellApps() {
    await sleep(250);
    return typeof innerWidth !== "undefined" && innerWidth < 720 ? structuredClone(MOCK_APPS) : [];
  },
  async bitcoinwellBankApp(app) {
    bitcoinwell = { ...bitcoinwell, bankApp: app ? app.label : null };
    return bitcoinwell;
  },
  async bitcoinwellOpenSite(page) {
    const pages = { wallets: "https://app.bitcoinwell.com/account-settings/wallet-management", buy: "https://app.bitcoinwell.com/v2/buy", home: "https://app.bitcoinwell.com/", rates: "https://bitcoinwell.com/rates" };
    window.open(pages[page], "_blank", "noopener");
  },
  async bitcoinwellBuysAddress(address, account) {
    await sleep(150);
    bitcoinwell = { ...bitcoinwell, buysAddress: address && account ? { address: mockAddress(address), account } : null };
    return bitcoinwell;
  },
  async bitcoinwellPayeeAdd(name, biller, typed) {
    await sleep(200);
    const address = mockAddress(typed);
    if (!name.trim()) throw new Error("Give it a name");
    const twin = bitcoinwell.payees.find((p) => p.address === address);
    if (twin) throw new Error(`That address is already saved for ${twin.name}`);
    bitcoinwell = { ...bitcoinwell, payees: [...bitcoinwell.payees, { ...wellSaved(`p${Date.now()}`, name.trim(), biller.trim(), address, null, 0), confirmed: { address, at: wellNow() }, changedAt: wellNow() }] };
    return bitcoinwell;
  },
  async bitcoinwellPayeeEdit(id, name, biller) {
    if (!name.trim()) throw new Error("Give it a name");
    return wellPatch(id, (p) => ({ ...p, name: name.trim(), biller: biller.trim() }));
  },
  async bitcoinwellPayeeRemove(id) {
    bitcoinwell = { ...bitcoinwell, payees: bitcoinwell.payees.filter((p) => p.id !== id) };
    return bitcoinwell;
  },
  async bitcoinwellAddressReplace(id, typed) {
    await sleep(200);
    const address = mockAddress(typed);
    if (id === "sell" && !bitcoinwell.sell) {
      bitcoinwell = { ...bitcoinwell, sell: { ...wellSaved("sell", "", "", address, null, 0), confirmed: { address, at: wellNow() }, changedAt: wellNow() } };
      return bitcoinwell;
    }
    return wellPatch(id, (p) => ({ ...p, address, standing: "confirmed", confirmed: { address, at: wellNow() }, changedAt: wellNow() }));
  },
  async bitcoinwellAddressAccept(id, expected) {
    return wellPatch(id, (p) => {
      if (p.address !== expected) throw new Error("The address changed again while you were looking. Check it once more.");
      return { ...p, standing: "confirmed", confirmed: { address: p.address, at: wellNow() } };
    });
  },
  async bitcoinwellAddressKeep(id) {
    return wellPatch(id, (p) => (p.confirmed ? { ...p, address: p.confirmed.address, standing: "confirmed" } : p));
  },
  async bitcoinwellSellForget() {
    bitcoinwell = { ...bitcoinwell, sell: null };
    return bitcoinwell;
  },
  async bitcoinwellPayTarget(id) {
    const p = id === "sell" ? bitcoinwell.sell : bitcoinwell.payees.find((x) => x.id === id);
    if (!p) throw new Error("That isn't saved any more");
    if (p.standing !== "confirmed") throw new Error("This address has changed. It isn't the one you last confirmed on this phone. Nothing has been sent.");
    return p.address;
  },
  async bitcoinwellPaid(payment) {
    const p = bitcoinwell.payees.find((x) => x.id === payment.payee);
    if (!p) throw new Error("That payee isn't saved any more");
    wellHistory.unshift({ ...payment, address: p.address, at: wellNow() });
    return wellPatch(p.id, (x) => ({ ...x, lastPaid: wellNow(), payments: x.payments + 1 }));
  },
  async bitcoinwellHistory(id) {
    return wellHistory.filter((h) => h.payee === id);
  },
  async bitcoinwellNotePrice(id, at, sats, currency, cents) {
    const h = wellHistory.find((x) => x.payee === id && x.at === at && x.sats === sats);
    if (h && h.fiat?.[currency] === undefined && !(h.currency === currency && h.fiatCents !== null)) h.fiatAbout = { ...h.fiatAbout, [currency]: cents };
    return wellHistory.filter((x) => x.payee === id);
  },
  async bitcoinwellOpenBank() {
    if (!bitcoinwell.bankApp) throw new Error("Pick your banking app first");
    await sleep(150);
    return bitcoinwell;
  },
  async hodlState() {
    return hodl;
  },
  async hodlConnect(form) {
    await sleep(500);
    if (!form.understood) throw new Error("Tick the box first");
    if (form.apiKey.trim().length < 8) throw new Error("Hodl Hodl didn't accept that API key. Copy it again from the API access tab");
    hodl = { ...hodl, connected: true, login: "bensessions", hasSignatureKey: form.signatureKey.trim() !== "" };
    return hodl;
  },
  async hodlDisconnect() {
    hodl = { ...hodl, connected: false, login: null, hasSignatureKey: false, account: null };
    hodlTrades.length = 0;
    return hodl;
  },
  async hodlSetPrefs(account, currency) {
    hodl = { ...hodl, account: account ?? hodl.account, currency: currency ?? hodl.currency };
    return hodl;
  },
  async hodlOffers(search) {
    await sleep(350);
    if (search.currency !== "CAD") return [];
    return (search.side === "buy" ? HODL_BUYERS : HODL_OFFERS).filter((o) => search.amount === null || (search.amount >= o.min && search.amount <= o.max));
  },
  async hodlOffer(id) {
    await sleep(200);
    const o = [...HODL_OFFERS, ...HODL_BUYERS, HODL_UNLISTED].find((x) => x.id === id);
    if (!o) throw new Error("Hodl Hodl has no offer by that link. It may have been taken down");
    return o;
  },
  async hodlMyInstructions() {
    await sleep(250);
    if (!hodl.connected) throw new Error("Connect Hodl Hodl first");
    return structuredClone(HODL_MY_INSTRUCTIONS);
  },
  async hodlSellStart(offerId, instructionId, valueCents) {
    await sleep(600);
    if (!hodl.connected) throw new Error("Connect Hodl Hodl first");
    const o = HODL_BUYERS.find((x) => x.id === offerId);
    if (!o) throw new Error("That offer is gone");
    const mine = HODL_MY_INSTRUCTIONS.find((i) => i.id === instructionId);
    if (!mine) throw new Error("Those payment details aren't in your Hodl Hodl account any more. Pick again");
    const value = valueCents / 100;
    const volumeSat = Math.floor((value / o.price) * 100_000_000);
    const trade: HodlTrade = {
      id: `mock${hodlTrades.length + 1}`, role: "seller", status: "pending", canceledStatus: null, disputeStatus: null, signerMode: "server_seed", pendingRelease: null, canBeCanceled: true,
      value: value.toFixed(2), currency: o.currency, price: o.price, volumeSat, toBuyerSat: Math.floor(volumeSat * 0.995) - 412, exchangeFeeSat: Math.floor(volumeSat * 0.005), networkFeeSat: 412,
      releaseAddress: null, confirmationsNeeded: o.confirmations, paymentWindowMinutes: o.paymentWindowMinutes,
      paymentSecondsLeft: null, depositSecondsLeft: 3600, paymentMethod: o.methods.find((x) => x.id === mine.methodId)?.name ?? null,
      paymentDetails: mine.details, createdAt: new Date().toISOString(), counterparty: o.trader,
      escrow: { address: null, witnessScript: null, index: null, youConfirmed: false, counterpartyConfirmed: false, confirmations: 0, depositedSat: 0, releasedSat: 0, depositTxid: null, releaseTxid: null },
      escrowOk: null, escrowNote: null, addressOurs: null, account: null, keyOurs: null,
    };
    const m: MockTrade = { trade, at: Date.now(), paidAt: null, lockedAt: null };
    hodlTrades.unshift(m);
    return hodlTick(m);
  },
  async hodlLock(id) {
    await sleep(300);
    const m = hodlFind(id);
    const t = hodlTick(m);
    if (t.role !== "seller" || t.status !== "depositing" || !t.escrow.address) throw new Error("This trade isn't waiting for your coins. Don't send any");
    // The preview has no chain: asking how to lock stands in for the deposit being seen.
    m.lockedAt = Date.now();
    const btc = (t.volumeSat / 1e8).toFixed(8);
    return { address: t.escrow.address, sats: t.volumeSat, request: `bitcoin:${t.escrow.address}?amount=${btc}` };
  },
  async hodlPayout(id) {
    await sleep(400);
    const t = hodlTick(hodlFind(id));
    if (t.role !== "seller" || t.status !== "paid") throw new Error("This trade isn't waiting for your signature");
    const sats = t.toBuyerSat ?? t.volumeSat;
    return { kind: "release", address: "bc1q7k2mockbuyer000000000000000000000m4zd", sats, otherSat: t.exchangeFeeSat ?? 0, feeSat: 412, totalSat: t.volumeSat };
  },
  async hodlSignPayout(id, paymentPassword) {
    await sleep(900);
    const m = hodlFind(id);
    if (paymentPassword !== "correct horse") throw new Error("That isn't your Hodl Hodl payment password");
    m.trade.status = "completed";
    m.trade.escrow = { ...m.trade.escrow, releasedSat: m.trade.volumeSat, releaseTxid: "mock" };
    return hodlTick(m);
  },
  async hodlStart(offerId, instructionId, valueCents) {
    await sleep(600);
    if (!hodl.connected) throw new Error("Connect Hodl Hodl first");
    const o = HODL_OFFERS.find((x) => x.id === offerId);
    if (!o) throw new Error("That offer is gone");
    const value = valueCents / 100;
    const volumeSat = Math.floor((value / o.price) * 100_000_000);
    const trade: HodlTrade = {
      id: `mock${hodlTrades.length + 1}`, role: "buyer", status: "pending", canceledStatus: null, disputeStatus: null, signerMode: "server_seed", pendingRelease: null, canBeCanceled: true,
      value: value.toFixed(2), currency: o.currency, price: o.price, volumeSat, toBuyerSat: Math.floor(volumeSat * 0.995), exchangeFeeSat: Math.floor(volumeSat * 0.005), networkFeeSat: 0,
      releaseAddress: hodl.hasSignatureKey ? "bc1qmockfresh00000000000000000000000000q" : "bc1qmocksaved00000000000000000000000000q", confirmationsNeeded: o.confirmations, paymentWindowMinutes: o.paymentWindowMinutes,
      paymentSecondsLeft: null, depositSecondsLeft: 3600, paymentMethod: o.instructions.find((i) => i.id === instructionId)?.method ?? null,
      paymentDetails: "Send to pay@northernstack.example\nSecurity answer: orange\nNo memo, please.", createdAt: new Date().toISOString(), counterparty: o.trader,
      escrow: { address: null, witnessScript: null, index: null, youConfirmed: false, counterpartyConfirmed: false, confirmations: 0, depositedSat: 0, releasedSat: 0, depositTxid: null, releaseTxid: null },
      escrowOk: null, escrowNote: null, addressOurs: hodl.hasSignatureKey ? true : null, account: hodl.hasSignatureKey ? hodl.account : null, keyOurs: null,
    };
    const m = { trade, at: Date.now(), paidAt: null };
    hodlTrades.unshift(m);
    return hodlTick(m);
  },
  async hodlTrade(id) {
    await sleep(200);
    return hodlTick(hodlFind(id));
  },
  async hodlTrades() {
    await sleep(200);
    return hodlTrades.map(hodlTick);
  },
  async hodlPaid(id) {
    await sleep(400);
    const m = hodlFind(id);
    if (hodlTick(m).status !== "in_progress") throw new Error("The coins aren't locked in escrow yet. Don't pay until they are.");
    m.trade.status = "paid";
    m.trade.canBeCanceled = false;
    m.paidAt = Date.now();
    return hodlTick(m);
  },
  async hodlCancel(id) {
    await sleep(400);
    const m = hodlFind(id);
    m.trade.status = "canceled";
    m.trade.canBeCanceled = false;
    return hodlTick(m);
  },
  async hodlChat(id) {
    await sleep(200);
    const m = hodlFind(id);
    const at = new Date(m.at).toISOString();
    return [
      { text: "Contract created. Do not pay until the escrow is funded.", author: "Hodl Hodl", fromAdmin: true, sentAt: at },
      { text: "Hi! Funding the escrow now. Please send from an account in your own name.", author: m.trade.counterparty.login, fromAdmin: false, sentAt: at },
    ];
  },
  async hodlOpen(url) {
    window.open(url, "_blank", "noopener");
  },
  async roboState() {
    return { trades: roboTrades.map((m) => roboView(m).brief), open: roboTrades.filter((m) => m.brief.open).length, currency: "CAD", tor: roboTorNow() };
  },
  async roboResume() {
    if (roboTrades.some((m) => m.brief.open)) roboTorAt.since ??= Date.now() - 60_000;
    return this.roboState();
  },
  async roboConnect() {
    roboTorAt.since ??= Date.now();
    return roboTorNow();
  },
  async roboTor() {
    return roboTorNow();
  },
  async roboLeave() {
    if (!roboTrades.some((m) => m.brief.open)) roboTorAt.since = null;
  },
  async roboOffers(currency, selling) {
    await delay(500);
    const kind = selling ? 0 : 1;
    const offers = currency === "CAD" ? ROBO_BOOK.filter((o) => o.kind === kind).sort((a, b) => (selling ? b.premium - a.premium : a.premium - b.premium)) : [];
    return { offers, answered: ["Temple of Sats", "TheBigLake", "LibreBazaar", "FreePort"], silent: ["Ammanaya"] };
  },
  async roboTake(alias, orderId, amount, selling, alert) {
    await delay(900);
    const o = ROBO_BOOK.find((x) => x.id === orderId && x.alias === alias);
    if (!o) throw "That offer is gone";
    return roboView(roboStart(alias, o.coordinator, orderId, false, selling, amount ?? o.amount, null, null, o.premium, o.bondSize, o.makerNick, alert, o.paymentMethod));
  },
  async roboQuote(form: RoboOfferForm) {
    await delay(300);
    if (!(form.low > 0 && form.high >= form.low)) throw "Set the amount first";
    if (form.high > 1400) throw "No coordinator takes an offer of that size in that currency. Try a smaller amount.";
    const sats = (f: number) => roboSats(f, form.premium);
    return { alias: "temple", coordinator: "Temple of Sats", price: ROBO_PRICE, min: 28, max: 1400, bondPercent: 3, bondSats: Math.round(sats(form.high) * 0.03), satsLow: sats(form.low), satsHigh: sats(form.high), escrowHours: 3 };
  },
  async roboMake(form: RoboOfferForm) {
    await delay(900);
    const one = form.low === form.high;
    return roboView(roboStart("temple", "Temple of Sats", 9200 + roboTrades.length, true, form.selling, one ? form.low : null, one ? null : form.low, one ? null : form.high, form.premium, 3, "", form.alert, form.method));
  },
  async roboTrade(key) {
    // Preview (?robo=flaky): the coordinator stops answering a few seconds in, as Tor sometimes does.
    if (roboFlag === "flaky" && Date.now() - roboBorn > 7000) throw "Couldn't reach the coordinator just now. Your trade is safe.";
    return roboView(roboFind(key));
  },
  async roboAct(key, action) {
    await delay(500);
    const m = roboFind(key);
    const o = m.order;
    const end = (status: number) => {
      o.status = status;
      m.brief.status = status;
      m.brief.open = false;
      m.brief.ended = roboNow();
    };
    if (action === "cancel") end(4);
    else if (action === "pause") {
      o.status = o.status === 2 ? 1 : 2;
      m.brief.status = o.status;
      m.stepAt = Date.now() + (o.status === 2 ? 3600_000 : 0);
    } else if (action === "confirm") {
      if (o.isBuyer) {
        o.status = 10;
        o.isFiatSent = true;
        m.brief.status = 10;
        m.stepAt = Date.now();
      } else {
        // A real coordinator takes a few seconds over this, then pays the buyer.
        await delay(2200);
        o.sentSatoshis = o.escrowSatoshis;
        o.status = 13;
        m.brief.status = 13;
        m.stepAt = Date.now();
      }
    } else if (action === "dispute") {
      o.status = 11;
      m.brief.status = 11;
    } else if (action === "undo_confirm") {
      o.status = 9;
      o.isFiatSent = false;
      m.brief.status = 9;
      m.stepAt = Date.now() + 3600_000;
    }
    return roboView(m);
  },
  async roboStatement(key, text) {
    if (text.trim().length < 100) throw "Write at least 100 letters (and at most 5,000): what happened, and what proof you have";
    const m = roboFind(key);
    m.order.statementSubmitted = true;
    m.order.status = 16;
    m.brief.status = 16;
    return roboView(m);
  },
  async roboPayout(key) {
    await delay(700);
    const m = roboFind(key);
    m.invoiced = true;
    return roboView(m);
  },
  async roboHanded(key, escrow) {
    const m = roboFind(key);
    if (escrow) m.escrowAt = roboNow();
    else m.bondAt = roboNow();
    m.stepAt = Date.now();
  },
  async roboHolds() {
    return roboTrades.flatMap((m) =>
      ([["bond", m.order.bondSatoshis, m.bondAt], ["escrow", m.order.escrowSatoshis, m.escrowAt]] as const)
        .filter((h) => h[2] !== null)
        .map((h) => ({ kind: h[0], sats: h[1], from: (h[2] as number) - 120, until: (m.brief.ended ?? roboNow()) + 3600, open: m.brief.open })),
    );
  },
  async roboChat(key) {
    const m = roboFind(key);
    roboStep(m);
    return { messages: [...m.chat], peer: m.brief.peer, peerHere: true };
  },
  async roboChatSend(key, text) {
    await delay(400);
    const m = roboFind(key);
    m.chat.push({ id: `m${m.chat.length}`, at: roboNow(), mine: true, text: text.trim() });
    return { messages: [...m.chat], peer: m.brief.peer, peerHere: true };
  },
  async roboAlert(key, on) {
    roboFind(key).alert = on;
  },
  async roboRobotCode() {
    return "C2etfi7nPeUD7rCcwAOy4XoLvEAxbTRGSK6H";
  },
  async roboForget(key) {
    const i = roboTrades.findIndex((m) => m.brief.key === key && !m.brief.open);
    if (i >= 0) roboTrades.splice(i, 1);
    return this.roboState();
  },
  async onRoboChange() {
    return () => {};
  },
  async btcmapForget() {
    btcmapSynced = 0;
    return { places: 0, syncedAt: 0 };
  },
};
