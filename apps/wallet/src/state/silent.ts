import { create } from "zustand";
import { api } from "../api";
import type { SilentView } from "../api/types";

/**
 * Silent payments receiving (BIP352): one hot on-chain account gets a
 * reusable `sp1…` address, and a scanning server finds the payments. The
 * setting lives in the wallet (shared by linked devices, in the backup);
 * this is the screens' copy of it, read when first needed.
 */
interface SilentState {
  view: SilentView | null;
  load: () => Promise<SilentView | null>;
  set: (on: boolean, account: string, server: string | null) => Promise<SilentView>;
  rescan: () => Promise<SilentView>;
}

export const useSilent = create<SilentState>((set) => ({
  view: null,
  load: async () => {
    try {
      const view = await (await api()).silentView();
      set({ view });
      return view;
    } catch {
      // Locked, or an older core: nothing to show.
      return null;
    }
  },
  set: async (on, account, server) => {
    const view = await (await api()).silentSet(on, account, server);
    set({ view });
    return view;
  },
  rescan: async () => {
    const view = await (await api()).silentRescan();
    set({ view });
    return view;
  },
}));

/** The reusable address of `account`, when silent payments are on for it. */
export function silentAddress(view: SilentView | null, account: string | undefined): string | null {
  return view?.on && !!account && view.account === account ? (view.status?.address ?? null) : null;
}

/** The dot and words for how the scan stands. */
export function silentLine(view: SilentView | null): { tone: "off" | "ok" | "busy" | "bad"; text: string } {
  const s = view?.status;
  if (!view?.on || !s) return { tone: "off", text: "Off" };
  switch (s.phase) {
    case "ready":
      return { tone: "ok", text: "Up to date" };
    case "scanning":
      return { tone: "busy", text: `Looking for payments${s.percent != null ? `, ${s.percent}%` : ""}` };
    case "error":
      return { tone: "bad", text: "Can't reach the server" };
    default:
      return { tone: "busy", text: "Connecting" };
  }
}
