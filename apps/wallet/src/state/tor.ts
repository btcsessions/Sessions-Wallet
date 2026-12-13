import { useEffect, useState } from "react";
import { api } from "../api";
import type { TorStatus } from "../api/types";
import type { IconName } from "../components/Icon";
import { flushPrefs, useWallet } from "./store";

/**
 * Tor is one setting for the whole wallet (`synced.privacy.tor`), so every
 * linked device follows it; each device runs its own Tor. Saving it makes
 * the wallet reopen its accounts at once: Tor starts (or stops) before any
 * of them connects again. That takes a few seconds.
 */
export async function setTor(on: boolean): Promise<void> {
  const { synced, setSynced } = useWallet.getState();
  setSynced("privacy", { ...synced.privacy, tor: on });
  await flushPrefs();
  await useWallet.getState().refresh();
}

/** This device's Tor, checked every second while a screen shows it. */
export function useTorStatus(): TorStatus | null {
  const [status, setStatus] = useState<TorStatus | null>(null);
  useEffect(() => {
    let alive = true;
    const read = () =>
      void api()
        .then((a) => a.torStatus())
        .then((s) => alive && setStatus(s))
        .catch(() => {});
    read();
    const t = setInterval(read, 1000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);
  return status;
}

/** The setting was changed and the wallet hasn't caught up yet (it reopens its accounts, which takes a few seconds). */
export function torPending(on: boolean, s: TorStatus | null): boolean {
  return !!s && s.available && s.inUse !== on;
}

/** One line on where Tor stands, for the switch's row. */
export function torLine(on: boolean, s: TorStatus | null): string {
  if (s && !s.available) return on ? "On, but Tor isn't in this build of the app: connections are blocked" : "Not in this build of the app";
  if (torPending(on, s)) return on ? "Turning on…" : "Turning off…";
  if (!on) return "Off";
  if (!s || s.state === "off") return "Starting…";
  if (s.state === "starting") return s.error ? `Connecting… ${s.error}` : `Connecting… ${s.progress}%`;
  if (s.state === "failed") return s.error ? `Couldn't connect: ${s.error}` : "Couldn't connect";
  return "Connected";
}

/**
 * The parts of the wallet that open connections, and whether each goes
 * through Tor when Tor is on. The one list behind the count on the Privacy
 * page and the "What uses Tor" screen: change it here when a part is wired.
 */
export const TOR_PARTS: { icon: IconName; label: string; tor: boolean }[] = [
  { icon: "link", label: "On-chain accounts", tor: true },
  { icon: "server", label: "Your bitcoin node", tor: true },
  { icon: "bolt", label: "Spending", tor: true },
  { icon: "coins", label: "Ecash", tor: true },
  { icon: "stack", label: "Backup and device sync", tor: true },
  { icon: "bell", label: "Payment alerts", tor: true },
  { icon: "plug", label: "Wallet Connect", tor: true },
  { icon: "bag", label: "Gift cards, BTC Map, offers", tor: true },
  { icon: "chart", label: "Prices", tor: true },
  { icon: "people", label: "Group vaults", tor: false },
  { icon: "user", label: "Sign-in pages", tor: false },
];
