import { create } from "zustand";
import { api } from "../api";
import type { AccountInfo, LiquidView } from "../api/types";

/**
 * Liquid in this wallet: whether the Liquid account has been added, and
 * which other accounts have "Liquid swaps" on (they pay, and are paid at,
 * Liquid addresses through a swap, holding no L-BTC). The setting lives in
 * the wallet (shared by linked devices, in the backup); this is the
 * screens' copy of it, read when first needed.
 */
interface LiquidState {
  view: LiquidView | null;
  load: () => Promise<LiquidView | null>;
  setSwaps: (account: string, on: boolean) => Promise<void>;
}

export const useLiquid = create<LiquidState>((set, get) => ({
  view: null,
  load: async () => {
    try {
      const view = await (await api()).liquidView();
      set({ view });
      return view;
    } catch {
      // Locked, or an older core: nothing to show.
      return null;
    }
  },
  setSwaps: async (account, on) => {
    await (await api()).liquidSetSwaps(account, on);
    await get().load();
  },
}));

/** Does this account take Liquid payments through a swap ("Liquid swaps" is on)? */
export function liquidSwapsOn(view: LiquidView | null, account: string | undefined): boolean {
  return !!account && !!view?.swaps.includes(account);
}

/**
 * The account a two-step swap goes through between Liquid and on-chain:
 * one that both swaps with Liquid over Lightning and reaches the chain.
 * Spending, whatever it runs on.
 */
export function swapHub(accounts: AccountInfo[], not: string[]): AccountInfo | undefined {
  const fits = accounts.filter((a) => !not.includes(a.id) && a.rail !== "liquid" && a.pays.includes("bolt11") && a.receives.includes("bolt11") && a.pays.includes("bitcoinAddress"));
  return fits.find((a) => a.id === "spending") ?? fits[0];
}
