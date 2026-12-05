import { create } from "zustand";
import { api } from "../api";
import type { BitcoinWellEdit, BitcoinWellView, InstalledModule } from "../api/types";
import { useSpend } from "./spend";
import { useWallet } from "./store";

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
export const TRADE_MODULES: { id: string; name: string; blurb: string; sizes: InstalledModule["size"][] }[] = [
  { id: "bitcoinwell", name: "Bitcoin Well", blurb: "Buy and sell by Interac e-Transfer (Canada).", sizes: ["medium", "small"] },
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
  saveWell(edit: BitcoinWellEdit): Promise<BitcoinWellView>;
  forgetWell(): Promise<void>;
  /** Sell: the normal pay sheet on the sell address, from Spending. */
  sell(): void;
  /** Buy: the e-Transfer details, or the set-up form when there's no welltag yet. */
  buy(): void;
  /** The wallet locked: nothing stays in memory here. */
  clear(): void;
}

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
  async saveWell(edit) {
    const well = await (await api()).bitcoinwellSave(edit);
    set({ well });
    return well;
  },
  async forgetWell() {
    set({ well: await (await api()).bitcoinwellForget() });
  },
  sell() {
    const wallet = useWallet.getState();
    const address = get().well?.sellAddress;
    if (!address) {
      wallet.open({ name: "bitcoinwell", page: "setup" });
      return;
    }
    wallet.open({ name: "pay", prefill: address, from: wallet.accounts.find((a) => a.rail === "spark")?.id });
  },
  buy() {
    // Not set up yet: the sheet shows the form first, then carries on to the details.
    useWallet.getState().open({ name: "bitcoinwell", page: "buy" });
  },

  clear() {
    set({ well: null });
  },
}));
