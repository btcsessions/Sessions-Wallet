import { create } from "zustand";
import { api } from "../api";
import type { AccountInfo, PosItem, PosSettings } from "../api/types";
import { errorText } from "../format";
import { setQuietPayments, useWallet } from "./store";

/**
 * Point of sale. Its settings (on or off, currency, items, where payments
 * go) are in the wallet and shared by linked devices. What's only this
 * device's: whether it opens straight to the till ("till mode"), and the
 * day's sales shown on the module.
 */

export const POS_DEFAULTS: PosSettings = {
  enabled: false,
  currency: "",
  items: [],
  lightning: { on: true, account: null },
  onchain: { on: true, account: null },
};

/** Currencies the price service quotes. */
export const POS_CURRENCIES = ["CAD", "USD", "EUR", "GBP", "AUD", "CHF", "JPY"];

const TILL_KEY = "posTill";
const SALES_KEY = "posSales";
/** Sales kept for the module's "today" (newest first). */
const KEEP_SALES = 200;

export interface Sale {
  /** Unix ms. */
  at: number;
  /** In the currency's smallest unit (cents). */
  total: number;
  currency: string;
  sats: number;
  via: "lightning" | "onchain";
}

function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

function store(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* best effort */
  }
}

interface PosState {
  settings: PosSettings;
  loaded: boolean;
  /** The till is on screen (stays set through an auto-lock, so unlocking comes back to it). */
  open: boolean;
  /** This device opens straight to the till after unlocking. */
  till: boolean;
  sales: Sale[];
  load(): Promise<void>;
  save(next: PosSettings): Promise<boolean>;
  setEnabled(on: boolean): Promise<void>;
  setTill(on: boolean): void;
  openTill(): void;
  closeTill(): void;
  recordSale(s: Sale): void;
  clear(): void;
}

export const usePos = create<PosState>((set, get) => ({
  settings: POS_DEFAULTS,
  loaded: false,
  open: false,
  till: load(TILL_KEY, false),
  sales: load<Sale[]>(SALES_KEY, []),

  async load() {
    try {
      const settings = await (await api()).posSettings();
      set({ settings, loaded: true });
    } catch {
      /* stays as it was */
    }
  },

  async save(next) {
    try {
      const settings = await (await api()).savePosSettings(next);
      set({ settings, loaded: true });
      return true;
    } catch (e) {
      useWallet.getState().notify("error", errorText(e));
      return false;
    }
  },

  async setEnabled(on) {
    await get().save({ ...get().settings, enabled: on });
    if (!on) {
      get().setTill(false);
      get().closeTill();
    }
  },

  setTill(on) {
    store(TILL_KEY, on);
    set({ till: on });
  },

  openTill() {
    useWallet.getState().close();
    useWallet.getState().setEditing(false);
    setQuietPayments(true);
    set({ open: true });
  },

  closeTill() {
    setQuietPayments(false);
    set({ open: false });
  },

  recordSale(s) {
    const sales = [s, ...get().sales].slice(0, KEEP_SALES);
    store(SALES_KEY, sales);
    set({ sales });
  },

  clear() {
    set({ settings: POS_DEFAULTS, loaded: false });
  },
}));

/** The till's currency: its own, else the wallet's. */
export function posCurrency(s: PosSettings, walletCurrency: string): string {
  return s.currency || walletCurrency || "CAD";
}

/** Money in a currency, from its smallest unit. */
export function money(minor: number, currency: string): string {
  const digits = currencyDigits(currency);
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency, currencyDisplay: "narrowSymbol", minimumFractionDigits: digits, maximumFractionDigits: digits }).format(minor / 10 ** digits);
  } catch {
    return `${(minor / 10 ** digits).toFixed(digits)} ${currency}`;
  }
}

/** Decimal places a currency uses (JPY none). */
export function currencyDigits(currency: string): number {
  try {
    return new Intl.NumberFormat("en", { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

/** Accounts Lightning sales can go to: Spending and ecash wallets. */
export function lightningTargets(accounts: AccountInfo[]): AccountInfo[] {
  return accounts.filter((a) => (a.rail === "spark" || a.rail === "ecash") && a.receives.includes("bolt11"));
}

/** Accounts on-chain sales can go to: on-chain wallets that take an address. */
export function onchainTargets(accounts: AccountInfo[]): AccountInfo[] {
  return accounts.filter((a) => a.rail === "onchain" && a.receives.includes("bitcoinAddress"));
}

/** Where each kind of payment goes right now (null: not offered). */
export function posRoutes(s: PosSettings, accounts: AccountInfo[], verified: Record<string, number>) {
  const ln = lightningTargets(accounts);
  const lightning = s.lightning.on ? (ln.find((a) => a.id === s.lightning.account) ?? (s.lightning.account ? null : ln.find((a) => a.rail === "spark"))) ?? null : null;
  const chain = s.onchain.on ? onchainTargets(accounts).find((a) => a.id === s.onchain.account) ?? null : null;
  // A hardware wallet's addresses are only used after one was checked on the device.
  const onchain = chain && chain.custody.type === "hardware" && !verified[chain.id] ? null : chain;
  return { lightning, onchain };
}

/** Today's sales in this currency. */
export function salesToday(sales: Sale[], currency: string): { count: number; total: number } {
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  const today = sales.filter((s) => s.at >= start.getTime() && s.currency === currency);
  return { count: today.length, total: today.reduce((n, s) => n + s.total, 0) };
}

export function newItemId(): string {
  return `item-${Date.now().toString(36)}-${Math.floor(Math.random() * 0xffff).toString(16)}`;
}

export type { PosItem };
