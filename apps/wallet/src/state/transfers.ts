// Transfers that take a minute to land (a swap into or out of Liquid): the
// "on its way" pop-up, and the green check when the funds are really there.
//
// Kept in memory only. A transfer is "received" only when the receiving
// account's own balance has grown by what was sent: never on a promise.

import { create } from "zustand";
import { held } from "../format";
import { useWallet } from "./store";

export interface Transfer {
  id: string;
  /** The receiving account, its name, and what it held when the transfer left. */
  to: string;
  toName: string;
  baseline: number;
  /** What should arrive. */
  amountSat: number;
  startedAt: number;
  stage: "on-its-way" | "arrived" | "failed";
  error?: string;
  /** The pop-up for the current stage has been closed. */
  closed: boolean;
}

/** Stop watching after this long: the account screen still shows the truth. */
const WATCH_MS = 30 * 60_000;
/** Swap fees can shave a few sats off what was quoted. */
const landed = (now: number, t: Transfer) => now - t.baseline >= Math.max(1, Math.floor(t.amountSat * 0.98));

interface TransfersState {
  list: Transfer[];
  /** A transfer has left: show "on its way" and start watching for it. */
  begin(t: { to: string; toName: string; baseline: number; amountSat: number }): string;
  fail(id: string, error: string): void;
  close(id: string): void;
  check(): void;
}

export const useTransfers = create<TransfersState>((set, get) => ({
  list: [],
  begin(t) {
    const id = `t${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
    set({ list: [...get().list, { ...t, id, startedAt: Date.now(), stage: "on-its-way", closed: false }] });
    return id;
  },
  fail(id, error) {
    // One that has already landed did not fail, whatever was reported after.
    set({ list: get().list.map((t) => (t.id === id && t.stage === "on-its-way" ? { ...t, stage: "failed", error, closed: false } : t)) });
  },
  close(id) {
    set({
      list: get()
        .list.map((t) => (t.id === id ? { ...t, closed: true } : t))
        // Nothing more to say about one that has finished and been closed.
        .filter((t) => !(t.closed && t.stage !== "on-its-way")),
    });
  },
  check() {
    const accounts = useWallet.getState().accounts;
    const now = Date.now();
    let changed = false;
    const list = get()
      .list.flatMap((t) => {
        if (t.stage !== "on-its-way") return [t];
        const a = accounts.find((x) => x.id === t.to);
        if (a && landed(held(a), t)) {
          changed = true;
          // The check shows even if "on its way" was closed.
          return [{ ...t, stage: "arrived" as const, closed: false }];
        }
        if (now - t.startedAt > WATCH_MS) {
          changed = true;
          return [];
        }
        return [t];
      });
    if (changed) set({ list });
  },
}));

// Balances change through the wallet's own refresh: look each time they do.
useWallet.subscribe((s, prev) => {
  if (s.accounts !== prev.accounts && useTransfers.getState().list.length) useTransfers.getState().check();
});
