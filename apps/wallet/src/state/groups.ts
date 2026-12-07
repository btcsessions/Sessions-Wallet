// Group vaults: what the home screen needs to know without opening one.
// The native side works it out every few seconds while the wallet is open
// (and tells us through `group://changed`): vaults still being set up get a
// card with a "Finish setup" badge, finished ones get badges for payments
// waiting on us and unread chat.

import { create } from "zustand";
import { api } from "../api";
import type { GroupSummary } from "../api/types";
import { useWallet } from "./store";

const CARDED = "sessions.groupCarded";

function carded(): string[] {
  try {
    return JSON.parse(localStorage.getItem(CARDED) ?? "[]") as string[];
  } catch {
    return [];
  }
}

/** A finished group vault gets a home card once (removing it later sticks). */
async function ensureCards(s: GroupSummary) {
  const done = carded();
  const fresh = s.vaults.filter((v) => !done.includes(v.account));
  if (!fresh.length) return;
  const w = useWallet.getState();
  await w.refresh();
  for (const v of fresh) {
    const now = useWallet.getState();
    if (!now.accounts.some((a) => a.id === v.account)) continue;
    const id = `vault:${v.account}`;
    if (!now.layout?.modules.some((m) => m.id === id)) await now.addModule({ id, size: "small" });
    done.push(v.account);
  }
  try {
    localStorage.setItem(CARDED, JSON.stringify(done.slice(-50)));
  } catch {
    /* it only means a card could be offered twice */
  }
}

interface GroupsState {
  summary: GroupSummary;
  started: boolean;
  /** Listen for changes and load once (after unlock). */
  start(): Promise<void>;
  load(): Promise<void>;
  reset(): void;
}

const EMPTY: GroupSummary = { setups: [], vaults: [] };
let stop: (() => void) | undefined;

/**
 * What changed since the last look: a payment that newly needs us gets a line on screen (the system
 * notification only shows while the wallet is in the background), and a payment the group sent reloads balances.
 */
function react(before: GroupSummary, now: GroupSummary, first: boolean) {
  if (first) return;
  const w = useWallet.getState();
  let reload = false;
  for (const v of now.vaults) {
    const was = before.vaults.find((x) => x.account === v.account);
    if (!was) continue;
    if (v.needsMe > was.needsMe) {
      const name = w.accounts.find((a) => a.id === v.account)?.name ?? "A vault";
      w.notify("ok", `${name}: a payment needs your signature`);
    }
    if ((v.sent ?? 0) > (was.sent ?? 0)) reload = true;
  }
  if (reload) void w.refresh();
}

export const useGroups = create<GroupsState>((set, get) => ({
  summary: EMPTY,
  started: false,
  async start() {
    if (get().started) return;
    set({ started: true });
    const a = await api();
    stop = await a.onGroupChanged((s) => {
      react(get().summary, s, false);
      set({ summary: s });
      void ensureCards(s);
    });
    await get().load();
  },
  async load() {
    try {
      const s = await (await api()).groupSummary();
      set({ summary: s });
      void ensureCards(s);
    } catch {
      /* group messaging isn't in this build, or the wallet just locked */
    }
  },
  reset() {
    stop?.();
    stop = undefined;
    set({ summary: EMPTY, started: false });
  },
}));

/** Things across all group vaults that are waiting on this person. */
export function groupNeedsMe(s: GroupSummary): number {
  return s.setups.filter((x) => x.needsMe).length + s.vaults.reduce((n, v) => n + v.needsMe, 0);
}

/** Initials and a colour slot for a person, steady for the same key. */
export function person(pubkey: string, name: string, order: string[]) {
  const i = Math.max(0, order.indexOf(pubkey));
  return { letter: (name.trim()[0] ?? "?").toUpperCase(), tone: ["a", "b", "c", "d", "e"][i % 5] };
}
