import { create } from "zustand";
import type { EcashMint } from "../api/types";
import { moduleAccount, moduleType } from "../modules/catalog";
import { MINTS } from "./mints";
import { flushPrefs, useWallet } from "./store";
import type { Synced } from "./synced";

/** Is ecash switched off (on every linked device)? */
export function useEcashOff(): boolean {
  return useWallet((s) => !!s.synced.privacy.ecashOff);
}

export function mintHost(url: string): string {
  return url.replace(/^\w+:\/\//, "").replace(/\/.*$/, "");
}

/** What a mint is called on screen: its known name, else its address. */
export function mintLabel(m: { mintUrl: string }): string {
  const key = m.mintUrl.replace(/\/+$/, "").toLowerCase();
  return MINTS.find((x) => x.value.toLowerCase() === key)?.label ?? mintHost(m.mintUrl).replace(/^mint\./, "");
}

/** One ecash wallet: its mints in order (main first). */
export interface EcashWalletView {
  id: string;
  name: string;
  mints: EcashMint[];
  /** At least one of its mints is switched on. */
  active: boolean;
  balanceSat: number;
}

export function groupWallets(mints: EcashMint[]): EcashWalletView[] {
  const out: EcashWalletView[] = [];
  for (const m of mints) {
    let w = out.find((x) => x.id === m.wallet);
    if (!w) out.push((w = { id: m.wallet, name: m.walletName, mints: [], active: false, balanceSat: 0 }));
    w.mints.push(m);
    w.active ||= m.active;
    w.balanceSat += m.balanceSat;
  }
  return out;
}

/** Every ecash wallet, switched-off ones included. */
export function useEcashWallets(): EcashWalletView[] {
  const mints = useWallet((s) => s.ecashMints);
  return groupWallets(mints);
}

/** The mints of one ecash wallet (main first). Empty until loaded. */
export function useWalletMints(wallet: string): EcashMint[] {
  const mints = useWallet((s) => s.ecashMints);
  return mints.filter((m) => m.wallet === wallet);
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
 * Home-screen cards to leave out: ecash cards while ecash is off, the card
 * of a wallet whose mints are all paused, and a card left pointing at a mint
 * that has since joined another wallet (or been removed). They stay in the
 * layout, so they're back in their place if that changes.
 */
export function useHiddenModule(): (moduleId: string) => boolean {
  const off = useEcashOff();
  const wallets = useEcashWallets();
  const loaded = useWallet((s) => s.ecashMints.length > 0);
  return (moduleId) => {
    if (moduleType(moduleId) !== "ecash") return false;
    if (off) return true;
    const account = moduleAccount({ id: moduleId, size: "small" });
    if (!account || !loaded) return false;
    const w = wallets.find((x) => x.id === account);
    return !w || !w.active;
  };
}

type EcashChange = Partial<Pick<Synced["privacy"], "ecashOff" | "pausedMints" | "hub" | "wallets" | "lightningPrivate">>;

/**
 * Change the ecash settings and have the wallet act on it straight away
 * (accounts leave or rejoin, mints regroup, their mints are contacted or not).
 */
export async function setEcash(change: EcashChange): Promise<void> {
  const { synced, setSynced, refresh } = useWallet.getState();
  setSynced("privacy", { ...synced.privacy, ...change });
  await flushPrefs();
  await refresh();
}

/** The grouping to save: only wallets of more than one mint are listed. */
export function walletsPref(wallets: EcashWalletView[]): { id: string; mints: string[] }[] {
  return wallets.filter((w) => w.mints.length > 1).map((w) => ({ id: w.id, mints: w.mints.map((m) => m.id) }));
}

/**
 * The wallet changed the ecash settings itself (a mint added or removed):
 * take its copy, so this screen and the next save agree with it.
 */
export async function ecashChanged(): Promise<void> {
  await useWallet.getState().loadPrefs();
  await useWallet.getState().refresh();
}

/** Open an account's screen on one of its option views (its mints). */
export const useAccountIntent = create<{ intent: { id: string; view: "mints" | "add-mint" } | null; clear: () => void }>((set) => ({
  intent: null,
  clear: () => set({ intent: null }),
}));

export function openMints(wallet: string, view: "mints" | "add-mint" = "mints") {
  useAccountIntent.setState({ intent: { id: wallet, view } });
  useWallet.getState().open({ name: "account", id: wallet });
}
