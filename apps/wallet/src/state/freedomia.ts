import { create } from "zustand";
import { api } from "../api";
import type { FreedomiaCard, FreedomiaView } from "../api/types";
import { errorText, relativeTime } from "../format";
import { useWallet } from "./store";

/**
 * Freedomia on the Spend screen: a reloadable Visa card topped up with
 * bitcoin.
 *
 * The user signs in on Freedomia's own page, in a view of its own. The
 * wallet then asks Freedomia for the cards and balances, and only when the
 * user taps (once after signing in, then the refresh button). The cards and
 * the sign-in stay on this device, sealed: not in the backup, not synced.
 */

/** A sign-in finished while the wallet was locked: look once it's open again. */
const PENDING = "freedomiaPending";

function pending(): boolean {
  try {
    return localStorage.getItem(PENDING) === "1";
  } catch {
    return false;
  }
}

function setPending(on: boolean) {
  try {
    if (on) localStorage.setItem(PENDING, "1");
    else localStorage.removeItem(PENDING);
  } catch {
    /* best-effort */
  }
}

/** "$182.40". Freedomia's balances are in US dollars. */
export function usd(n: number): string {
  return `$${n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

/** What to call a card: its name on Freedomia, or its last four digits. */
export function cardLabel(card: FreedomiaCard, n: number): string {
  if (card.alias) return card.alias;
  return card.last4 ? `Card ending ${card.last4}` : `Card ${n + 1}`;
}

/** "Updated 2 h ago", or nothing when the balances haven't been read. */
export function updatedLabel(view: FreedomiaView | null, busy: boolean): string {
  if (busy) return "Checking…";
  if (!view?.updatedAt) return "";
  return `Updated ${relativeTime(view.updatedAt).replace(/^Just now$/, "just now")}`;
}

interface FreedomiaState {
  view: FreedomiaView | null;
  /** Asking Freedomia for the balances. */
  busy: boolean;
  /** Freedomia's page is open in its view: which one. */
  showing: "signin" | "dashboard" | null;

  /** Read what's kept on this device. Asks nothing of Freedomia. */
  load(): Promise<void>;
  /** Open Freedomia's sign-in page in its view. */
  signIn(): Promise<void>;
  /** Open Freedomia's own dashboard in its view (card number, settings). */
  openSite(): Promise<void>;
  /** The view closed. */
  closed(reached: boolean): Promise<void>;
  /** Ask Freedomia for the cards and balances now. */
  refresh(opts?: { after?: "signin" }): Promise<void>;
  /** Pay a card's Lightning address from Spending (the normal pay sheet). */
  topUp(cardId: string): Promise<void>;
  signOut(): Promise<void>;
  /** The wallet locked: nothing stays in memory here. */
  clear(): void;
}

export const useFreedomia = create<FreedomiaState>((set, get) => ({
  view: null,
  busy: false,
  showing: null,

  async load() {
    set({ view: await (await api()).freedomiaState() });
    if (pending()) {
      setPending(false);
      await get().refresh({ after: "signin" });
    }
  },

  async signIn() {
    if (get().showing) return;
    set({ showing: "signin" });
    try {
      const r = await (await api()).freedomiaOpen("signin");
      // Phones answer when the view closes; computers say so with an event.
      if (r.closed) await get().closed(r.reached);
    } catch (e) {
      set({ showing: null });
      throw e;
    }
  },

  async openSite() {
    if (get().showing) return;
    set({ showing: "dashboard" });
    try {
      const r = await (await api()).freedomiaOpen("dashboard");
      if (r.closed) await get().closed(r.reached);
    } catch (e) {
      set({ showing: null });
      throw e;
    }
  },

  async closed() {
    const was = get().showing;
    set({ showing: null });
    if (was !== "signin") return;
    // The wallet locked while Freedomia's page was open: look after unlocking.
    if (useWallet.getState().status !== "unlocked") {
      setPending(true);
      return;
    }
    await get().refresh({ after: "signin" });
  },

  async refresh(opts) {
    if (get().busy) return;
    const wallet = useWallet.getState();
    const before = get().view;
    set({ busy: true });
    try {
      const view = await (await api()).freedomiaRefresh();
      set({ view });
      if (opts?.after === "signin") {
        if (view.signedIn) wallet.notify("ok", "Signed in to Freedomia");
        // Closed without signing in: say nothing.
      } else if (!view.signedIn && before?.signedIn) {
        wallet.notify("error", "Freedomia signed you out. Sign in again to see your balance.");
      }
    } catch (e) {
      wallet.notify("error", errorText(e));
    } finally {
      set({ busy: false });
    }
  },

  async topUp(cardId) {
    const wallet = useWallet.getState();
    const find = () => get().view?.cards.find((c) => c.id === cardId);
    let card = find();
    // A card saved before its address was read (0.1.66): ask once, now.
    if (card && !card.address && get().view?.signedIn) {
      await get().refresh();
      card = find();
    }
    if (!card?.address) {
      wallet.notify("error", get().view?.signedIn ? "Freedomia didn't give this card a Lightning address." : "Sign in to Freedomia once so the wallet can read this card's Lightning address.");
      return;
    }
    wallet.open({ name: "pay", prefill: card.address, from: wallet.accounts.find((a) => a.rail === "spark")?.id });
  },

  async signOut() {
    set({ view: await (await api()).freedomiaSignOut(), showing: null });
    setPending(false);
  },

  clear() {
    set({ view: null, busy: false, showing: null });
  },
}));
