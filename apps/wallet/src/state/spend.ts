import { create } from "zustand";
import { api } from "../api";
import type { GiftCard, InstalledModule, SpendOrder, SpendView } from "../api/types";
import { errorText } from "../format";
import { useWallet } from "./store";

/**
 * The Spend screen: gift cards through Bitrefill, and the saved cards.
 *
 * Off until switched on in Settings (this device only), so an update changes
 * nothing for anyone who hasn't asked for it.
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

/** The Spend screen's modules, and the sizes each comes in (first is the default). */
export const SPEND_MODULES: { id: string; name: string; blurb: string; sizes: InstalledModule["size"][] }[] = [
  { id: "cards", name: "My cards", blurb: "Your saved gift cards.", sizes: ["large", "small"] },
  { id: "bitrefill", name: "Bitrefill", blurb: "Buy gift cards with bitcoin.", sizes: ["medium", "small"] },
];

/** This device's Spend layout: what was saved, minus anything unknown. A
 * module added in a later version shows up at the end the first time. */
function loadLayout(): InstalledModule[] {
  const saved = load<{ seen: string[]; modules: InstalledModule[] } | null>("spendLayout", null);
  const fresh = SPEND_MODULES.map((m) => ({ id: m.id, size: m.sizes[0] }));
  if (!saved || !Array.isArray(saved.modules) || !Array.isArray(saved.seen)) return fresh;
  const kept = saved.modules.flatMap((m) => {
    const def = SPEND_MODULES.find((d) => d.id === m?.id);
    return def ? [{ id: def.id, size: def.sizes.includes(m.size) ? m.size : def.sizes[0] }] : [];
  });
  const unique = kept.filter((m, i) => kept.findIndex((x) => x.id === m.id) === i);
  return [...unique, ...fresh.filter((m) => !saved.seen.includes(m.id) && !unique.some((x) => x.id === m.id))];
}

function saveLayout(modules: InstalledModule[]) {
  save("spendLayout", { seen: SPEND_MODULES.map((m) => m.id), modules });
}

/** How often the account is looked at for new or archived cards without being asked. */
const SYNC_EVERY_MS = 30 * 60_000;

/** Countries offered in the shop (Bitrefill sells per country). */
export const COUNTRIES: { code: string; name: string }[] = [
  { code: "CA", name: "Canada" },
  { code: "US", name: "United States" },
  { code: "GB", name: "United Kingdom" },
  { code: "AU", name: "Australia" },
  { code: "NZ", name: "New Zealand" },
  { code: "IE", name: "Ireland" },
  { code: "DE", name: "Germany" },
  { code: "FR", name: "France" },
  { code: "ES", name: "Spain" },
  { code: "PT", name: "Portugal" },
  { code: "IT", name: "Italy" },
  { code: "NL", name: "Netherlands" },
  { code: "CH", name: "Switzerland" },
  { code: "MX", name: "Mexico" },
  { code: "CR", name: "Costa Rica" },
  { code: "BR", name: "Brazil" },
  { code: "AR", name: "Argentina" },
  { code: "JP", name: "Japan" },
  { code: "IN", name: "India" },
  { code: "ZA", name: "South Africa" },
];

const BY_CURRENCY: Record<string, string> = { CAD: "CA", USD: "US", GBP: "GB", AUD: "AU", EUR: "DE", CHF: "CH", JPY: "JP" };

/** A link the browser came back through while the wallet was locked (phones). */
let waitingLink: string | null = null;

/** Each link is good once: the app can be handed the same one again when it restarts. */
function firstTime(url: string): boolean {
  try {
    const seen: string[] = JSON.parse(sessionStorage.getItem("spendLinks") ?? "[]");
    if (seen.includes(url)) return false;
    sessionStorage.setItem("spendLinks", JSON.stringify([...seen.slice(-4), url]));
  } catch {
    /* no session storage: handle it */
  }
  return true;
}

interface SpendState {
  /** The Spend tab is switched on (Settings). */
  enabled: boolean;
  setEnabled(v: boolean): void;
  /** Phones: which tab is showing. */
  tab: "wallet" | "spend";
  setTab(t: "wallet" | "spend"): void;
  /** The modules on this device's Spend screen, in order. */
  layout: InstalledModule[];
  addModule(id: string): void;
  removeModule(id: string): void;
  resizeModule(id: string): void;
  reorder(ids: string[]): void;
  view: SpendView | null;
  cards: GiftCard[];
  /** The browser is open on Bitrefill's sign-in page. */
  signingIn: boolean;
  /** Why the last look at an order under way failed, if it did. */
  orderProblem: string | null;
  /** The shop's country (two letters). */
  country: string;
  setCountry(code: string): void;

  /** Read the sign-in state, orders under way and saved cards. */
  refresh(): Promise<void>;
  signIn(): Promise<void>;
  cancelSignIn(): void;
  /** The browser came back (phones: through the app's link). */
  cameBack(url: string): Promise<void>;
  /** Computers: the wallet caught the browser coming back. */
  signedIn(result: { ok: boolean; error: string | null }): Promise<void>;
  signOut(): Promise<void>;
  /** Bring in the account's past orders. `quiet`: say nothing unless cards were added. */
  importCards(quiet?: boolean): Promise<void>;
  /** The same, quietly, and no more than every half hour (opening the Spend screen). */
  syncCards(): void;
  /** Look at each order under way once; returns the cards that just arrived. */
  checkOrders(): Promise<GiftCard[]>;
  dismissOrder(invoiceId: string): Promise<void>;
  /** The wallet locked: nothing of it stays in memory here. */
  clear(): void;
}

export const useSpend = create<SpendState>((set, get) => ({
  enabled: load("spendTab", false),
  setEnabled(enabled) {
    save("spendTab", enabled);
    set({ enabled, tab: enabled ? get().tab : "wallet" });
    if (!enabled && useWallet.getState().page.kind === "spend") useWallet.getState().showPage({ kind: "home" });
  },
  tab: "wallet",
  setTab(tab) {
    set({ tab });
    useWallet.getState().setEditing(false);
    window.scrollTo({ top: 0 });
  },
  layout: loadLayout(),
  addModule(id) {
    const def = SPEND_MODULES.find((m) => m.id === id);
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
    const sizes = SPEND_MODULES.find((m) => m.id === id)?.sizes ?? [];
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
  view: null,
  cards: [],
  signingIn: false,
  orderProblem: null,
  country: load("spendCountry", BY_CURRENCY[useWallet.getState().currency] ?? "US"),
  setCountry(country) {
    save("spendCountry", country);
    set({ country });
  },

  async refresh() {
    const a = await api();
    const [view, cards] = await Promise.all([a.spendState(), a.cards()]);
    set({ view, cards });
    // A sign-in that finished while the wallet was locked.
    if (waitingLink) {
      const url = waitingLink;
      waitingLink = null;
      await get().cameBack(url);
    }
  },

  async signIn() {
    set({ signingIn: true });
    try {
      await (await api()).bitrefillSignIn();
    } catch (e) {
      set({ signingIn: false });
      throw e;
    }
  },
  cancelSignIn() {
    set({ signingIn: false });
  },
  async cameBack(url) {
    const wallet = useWallet.getState();
    if (waitingLink !== url && !firstTime(url)) return;
    if (wallet.status !== "unlocked") {
      // Finished once the passcode is in (see `refresh`).
      waitingLink = url;
      return;
    }
    try {
      const view = await (await api()).bitrefillFinishSignIn(url);
      set({ view, signingIn: false });
      wallet.notify("ok", "Signed in to Bitrefill");
      void get().importCards(true);
    } catch (e) {
      set({ signingIn: false });
      wallet.notify("error", errorText(e));
    }
  },
  async signedIn(result) {
    const wallet = useWallet.getState();
    set({ signingIn: false });
    if (!result.ok) {
      wallet.notify("error", result.error ?? "Sign-in didn't finish. Try again.");
      return;
    }
    await get().refresh().catch(() => {});
    wallet.notify("ok", "Signed in to Bitrefill");
    void get().importCards(true);
  },
  async signOut() {
    const view = await (await api()).bitrefillSignOut();
    set({ view, signingIn: false });
  },

  async importCards(quiet = false) {
    const wallet = useWallet.getState();
    try {
      const a = await api();
      const r = await a.bitrefillImport();
      save("spendSynced", Date.now());
      if (r.added > 0 || r.changed > 0) set({ cards: await a.cards() });
      if (r.added > 0) {
        wallet.notify("ok", r.added === 1 ? "1 card added from your Bitrefill account" : `${r.added} cards added from your Bitrefill account`);
      } else if (!quiet) {
        wallet.notify("ok", r.found ? "Your Bitrefill cards are already here" : "No cards found in your recent Bitrefill orders");
      }
    } catch (e) {
      if (!quiet) wallet.notify("error", errorText(e));
    }
  },
  syncCards() {
    if (!get().view?.signedIn) return;
    if (Date.now() - load("spendSynced", 0) < SYNC_EVERY_MS) return;
    // Marked first: a failure waits for the next half hour too.
    save("spendSynced", Date.now());
    void get().importCards(true);
  },

  async checkOrders() {
    const orders: SpendOrder[] = get().view?.orders.filter((o) => o.state === "waiting" || o.state === "paid") ?? [];
    if (!orders.length) return [];
    const a = await api();
    const arrived: GiftCard[] = [];
    let orderProblem: string | null = null;
    for (const o of orders) {
      try {
        arrived.push(...(await a.bitrefillCheck(o.invoiceId)).cards);
      } catch (e) {
        // Offline, busy, or an answer this version can't read: say so, and
        // the next look tries again.
        orderProblem = errorText(e);
        break;
      }
    }
    const [view, cards] = await Promise.all([a.spendState(), a.cards()]);
    set({ view, cards, orderProblem });
    return arrived;
  },
  async dismissOrder(invoiceId) {
    set({ view: await (await api()).bitrefillDismiss(invoiceId), orderProblem: null });
  },

  clear() {
    set({ view: null, cards: [], signingIn: false, orderProblem: null, tab: "wallet" });
  },
}));

/** A steady colour for a shop's card, from its name. */
export function cardColor(name: string): string {
  const COLORS = ["#1f6f4a", "#3f3d9e", "#7a4a2b", "#0b5cad", "#8a2f5b", "#4a4f63", "#1c6f95", "#7a4405"];
  let h = 0;
  for (const c of name) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return COLORS[h % COLORS.length];
}

/** "$50 CAD"-style face value. */
export function cardValue(card: { value?: string; currency?: string }): string {
  if (!card.value) return "";
  const n = Number(card.value);
  const amount = Number.isFinite(n) ? n.toLocaleString("en-US", { minimumFractionDigits: Number.isInteger(n) ? 0 : 2, maximumFractionDigits: 2 }) : card.value;
  return card.currency ? `${amount} ${card.currency}` : amount;
}
