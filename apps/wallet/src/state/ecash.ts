import { moduleAccount, moduleType } from "../modules/catalog";
import { flushPrefs, useWallet } from "./store";
import type { Synced } from "./synced";

/** Is ecash switched off (on every linked device)? */
export function useEcashOff(): boolean {
  return useWallet((s) => !!s.synced.privacy.ecashOff);
}

/**
 * Should Private be offered for Lightning? Not while ecash is off, and not
 * while every mint the wallet has is paused. With no mint at all it is: the
 * first use picks one.
 */
export function usePrivateOffered(): boolean {
  const off = useEcashOff();
  const mints = useWallet((s) => s.ecashMints);
  return !off && (mints.length === 0 || mints.some((m) => m.active));
}

/**
 * Home-screen cards to leave out: ecash cards while ecash is off, and the
 * card of a paused mint. They stay in the layout, so they're back in their
 * place when it's switched on again.
 */
export function useHiddenModule(): (moduleId: string) => boolean {
  const off = useEcashOff();
  const mints = useWallet((s) => s.ecashMints);
  const paused = new Set(mints.filter((m) => !m.active).map((m) => m.id));
  return (moduleId) => {
    if (moduleType(moduleId) !== "ecash") return false;
    const account = moduleAccount({ id: moduleId, size: "small" });
    return off || (!!account && paused.has(account));
  };
}

/**
 * Change the ecash switches and have the wallet act on it straight away
 * (accounts leave or rejoin, their mints are no longer contacted, or are).
 */
export async function setEcash(change: Partial<Pick<Synced["privacy"], "ecashOff" | "pausedMints" | "hub">>): Promise<void> {
  const { synced, setSynced, refresh } = useWallet.getState();
  setSynced("privacy", { ...synced.privacy, ...change });
  await flushPrefs();
  await refresh();
}
