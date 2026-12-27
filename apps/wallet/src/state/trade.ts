import { create } from "zustand";
import { api } from "../api";
import type { BitcoinWellView, HodlView, InstalledModule, PhoneApp, RoboView, WellBillPayment } from "../api/types";
import { useSpend, type ScreenModule } from "./spend";
import { useWallet } from "./store";
import { useRoboHolds } from "./roboHolds";

/**
 * The Buy/Sell screen: ways to turn dollars into bitcoin and back, as
 * modules. The first is Bitcoin Well (Canada, by Interac e-Transfer).
 *
 * A tab of its own like Spend, on unless removed (this device only): in
 * edit mode the tab has a remove button, "Add a module" lists it under
 * Tabs, and Settings has a switch.
 *
 * Bitcoin Well has no public API and nothing here asks anything of it. The
 * user copies their welltag and e-Transfer details out of their own Bitcoin
 * Well account once; they are kept sealed on this device (not in the
 * backup, not synced). Selling is the normal pay sheet on the welltag's
 * sell address.
 */

function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* preferences are best-effort */
  }
}

/** The Buy/Sell screen's modules, and the sizes each comes in (first is the default). */
export const TRADE_MODULES: ScreenModule[] = [
  { id: "bitcoinwell", name: "Bitcoin Well", blurb: "Buy and sell by Interac e-Transfer (Canada).", icon: "bank", tint: "#30B0C7", sizes: ["medium", "small"] },
  { id: "hodlhodl", name: "Hodl Hodl", blurb: "Buy from another person, with the coins held in escrow.", icon: "people", tint: "#FF9500", sizes: ["medium", "small"] },
  { id: "robosats", name: "RoboSats", blurb: "Buy and sell with another person over Lightning. No account.", icon: "bolt", tint: "#8B5CF6", sizes: ["medium", "small"] },
];

/** This device's Buy/Sell layout: what was saved, minus anything unknown. A
 * module added in a later version shows up at the end the first time. */
function loadLayout(): InstalledModule[] {
  const saved = load<{ seen: string[]; modules: InstalledModule[] } | null>("tradeLayout", null);
  const fresh = TRADE_MODULES.map((m) => ({ id: m.id, size: m.sizes[0] }));
  if (!saved || !Array.isArray(saved.modules) || !Array.isArray(saved.seen)) return fresh;
  const kept = saved.modules.flatMap((m) => {
    const def = TRADE_MODULES.find((d) => d.id === m?.id);
    return def ? [{ id: def.id, size: def.sizes.includes(m.size) ? m.size : def.sizes[0] }] : [];
  });
  const unique = kept.filter((m, i) => kept.findIndex((x) => x.id === m.id) === i);
  return [...unique, ...fresh.filter((m) => !saved.seen.includes(m.id) && !unique.some((x) => x.id === m.id))];
}

function saveLayout(modules: InstalledModule[]) {
  save("tradeLayout", { seen: TRADE_MODULES.map((m) => m.id), modules });
}

interface TradeState {
  /** The Buy/Sell tab is switched on. */
  enabled: boolean;
  setEnabled(v: boolean): void;
  /** The modules on this device's Buy/Sell screen, in order. */
  layout: InstalledModule[];
  addModule(id: string): void;
  removeModule(id: string): void;
  resizeModule(id: string): void;
  reorder(ids: string[]): void;

  /** Bitcoin Well, as kept on this device (`null`: not read yet). */
  well: BitcoinWellView | null;
  /** Read what's kept on this device. */
  load(): Promise<void>;
  /** Keep the welltag: selling is set up. */
  saveWell(welltag: string): Promise<BitcoinWellView>;
  /** Forget the welltag on this device. */
  forgetWell(): Promise<void>;
  /** The user says Bitcoin Well sends buys to this address now (null: do that step again). */
  setBuysTo(address: string | null): Promise<void>;
  /** The banking app picked (null: pick another). */
  setBankApp(app: PhoneApp | null): Promise<void>;
  /** Open the banking app. If it's gone from the phone, what's kept is read again and this throws. */
  openBank(): Promise<void>;
  /** Sell: the normal pay sheet on the sell address, from Spending; the welltag form when there's none yet. */
  sell(): void;
  setWell(v: BitcoinWellView): void;
  /** Note a bill payment the pay sheet has just sent. */
  billPaid(payment: Omit<WellBillPayment, "address" | "at">): Promise<void>;
  /** Buy: the three steps. Needs no set-up. */
  buy(): void;

  /** Hodl Hodl, as kept on this device (`null`: not read yet). */
  hodl: HodlView | null;
  /** What the tile shows: how many offers there are in the currency last looked at, and the best price. */
  hodlOffers: { currency: string; count: number; bestPremium: number | null; at: number } | null;
  /** Trades of this account that aren't over. */
  hodlOpen: number;
  setHodl(v: HodlView): void;
  /** Hodl Hodl was opened on this device: from now on its tile may show live numbers. */
  hodlUsed(): void;
  /** Read what's kept, then (at most every ten minutes) the offer count, and open trades when connected. */
  loadHodl(force?: boolean): Promise<void>;
  /** RoboSats: this wallet's trades and offers (`null`: not read yet). */
  robo: RoboView | null;
  setRobo(v: RoboView): void;
  /** Read what's kept. `resume`: after unlocking, also reconnect if a trade is open. Otherwise nothing connects. */
  loadRobo(resume?: boolean): Promise<void>;
  /** The wallet locked: nothing stays in memory here. */
  clear(): void;
}

/** The tile asks Hodl Hodl for its numbers no more often than this. */
const HODL_TILE_EVERY = 10 * 60_000;
/** The currency offers are shown in until one is picked. */
export const HODL_CURRENCY = "CAD";

export const useTrade = create<TradeState>((set, get) => ({
  enabled: load("tradeTab", true),
  setEnabled(enabled) {
    save("tradeTab", enabled);
    set({ enabled });
    if (enabled) return;
    if (useSpend.getState().tab === "trade") useSpend.getState().setTab("wallet");
    if (useWallet.getState().page.kind === "trade") useWallet.getState().showPage({ kind: "home" });
  },
  layout: loadLayout(),
  addModule(id) {
    const def = TRADE_MODULES.find((m) => m.id === id);
    if (!def || get().layout.some((m) => m.id === id)) return;
    const layout = [...get().layout, { id, size: def.sizes[0] }];
    saveLayout(layout);
    set({ layout });
  },
  removeModule(id) {
    const layout = get().layout.filter((m) => m.id !== id);
    saveLayout(layout);
    set({ layout });
  },
  resizeModule(id) {
    const sizes = TRADE_MODULES.find((m) => m.id === id)?.sizes ?? [];
    if (sizes.length < 2) return;
    const layout = get().layout.map((m) => (m.id === id ? { ...m, size: sizes[(sizes.indexOf(m.size) + 1) % sizes.length] } : m));
    saveLayout(layout);
    set({ layout });
  },
  reorder(ids) {
    const byId = new Map(get().layout.map((m) => [m.id, m]));
    const layout = ids.flatMap((id) => (byId.has(id) ? [byId.get(id)!] : []));
    saveLayout(layout);
    set({ layout });
  },

  well: null,
  async load() {
    set({ well: await (await api()).bitcoinwellState() });
  },
  async saveWell(welltag) {
    const well = await (await api()).bitcoinwellSave(welltag);
    set({ well });
    return well;
  },
  async forgetWell() {
    set({ well: await (await api()).bitcoinwellForget() });
  },
  async setBuysTo(address) {
    set({ well: await (await api()).bitcoinwellBuysTo(address) });
  },
  async setBankApp(app) {
    set({ well: await (await api()).bitcoinwellBankApp(app) });
  },
  async openBank() {
    const a = await api();
    try {
      set({ well: await a.bitcoinwellOpenBank() });
    } catch (e) {
      // An app that's been uninstalled is forgotten by the wallet: show that.
      set({ well: await a.bitcoinwellState() });
      throw e;
    }
  },
  setWell(well) {
    set({ well });
  },
  async billPaid(payment) {
    set({ well: await (await api()).bitcoinwellPaid(payment) });
  },
  sell() {
    const wallet = useWallet.getState();
    const sell = get().well?.sell;
    // No address yet, or one this device hasn't confirmed (or that has
    // changed): the sell screen deals with it before anything can be paid.
    if (!sell || sell.standing !== "confirmed") {
      wallet.open({ name: "bitcoinwell", page: "setup", then: "sell" });
      return;
    }
    // The address comes from the wallet's own check, never from the screen's copy.
    void api()
      .then((a) => a.bitcoinwellPayTarget("sell"))
      .then((address) => wallet.open({ name: "pay", prefill: address, from: wallet.accounts.find((a) => a.rail === "spark")?.id }))
      .catch(() => wallet.open({ name: "bitcoinwell", page: "setup", then: "sell" }));
  },
  buy() {
    useWallet.getState().open({ name: "bitcoinwell", page: "buy" });
  },

  hodl: null,
  hodlOffers: null,
  hodlOpen: 0,
  hodlUsed() {
    if (load("hodlUsed", false)) return;
    save("hodlUsed", true);
    void get().loadHodl(true).catch(() => {});
  },
  setHodl(hodl) {
    set({ hodl });
  },
  async loadHodl(force) {
    const a = await api();
    const hodl = await a.hodlState();
    set({ hodl });
    // Only when the tile is on the screen: nothing is asked for a module that was removed.
    if (!get().layout.some((m) => m.id === "hodlhodl")) return;
    // And only once Hodl Hodl has been opened here: until then the wallet never contacts it.
    if (!hodl.connected && !load("hodlUsed", false)) return;
    const currency = hodl.currency ?? HODL_CURRENCY;
    const last = get().hodlOffers;
    if (!force && last && last.currency === currency && Date.now() - last.at < HODL_TILE_EVERY) return;
    // Stamp it first so two screens opening together ask once.
    set({ hodlOffers: { currency, count: last?.currency === currency ? last.count : 0, bestPremium: last?.currency === currency ? last.bestPremium : null, at: Date.now() } });
    try {
      const offers = await a.hodlOffers({ currency, amount: null });
      const premiums = offers.map((o) => o.premiumPercent).filter((p): p is number => p !== null);
      set({ hodlOffers: { currency, count: offers.length, bestPremium: premiums.length ? Math.min(...premiums) : null, at: Date.now() } });
    } catch {
      // The tile just shows no number; the sheet says what went wrong when opened.
      set({ hodlOffers: null });
    }
    if (hodl.connected) {
      try {
        const trades = await a.hodlTrades();
        set({ hodlOpen: trades.filter((t) => !["completed", "canceled", "resolved"].includes(t.status)).length });
      } catch {
        /* the sheet says why */
      }
    }
  },

  robo: null,
  setRobo(robo) {
    set({ robo });
  },
  async loadRobo(resume) {
    const a = await api();
    const robo = resume ? await a.roboResume() : await a.roboState();
    set({ robo });
    // Only a wallet that has traded has anything to label.
    if (robo.trades.length > 0) useRoboHolds.setState({ holds: await a.roboHolds().catch(() => []) });
  },

  clear() {
    set({ well: null, hodl: null, hodlOpen: 0, robo: null });
    useRoboHolds.setState({ holds: [] });
  },
}));
