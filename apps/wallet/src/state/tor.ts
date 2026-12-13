import { useEffect, useState } from "react";
import { api } from "../api";
import type { TorStatus } from "../api/types";
import { flushPrefs, useWallet } from "./store";

/**
 * Tor is one setting for the whole wallet (`synced.privacy.tor`), so every
 * linked device follows it; each device runs its own Tor. The wallet reads
 * the setting when it is unlocked and starts Tor before anything connects,
 * so a change takes effect at the next unlock, here and on each device.
 */
export async function setTor(on: boolean): Promise<void> {
  const { synced, setSynced } = useWallet.getState();
  setSynced("privacy", { ...synced.privacy, tor: on });
  // On disk now: the next unlock reads it from there.
  await flushPrefs();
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

/** The setting was changed and the wallet hasn't been unlocked since. */
export function torPending(on: boolean, s: TorStatus | null): boolean {
  return !!s && s.available && s.inUse !== on;
}

/** One line on where Tor stands, for the switch's row. */
export function torLine(on: boolean, s: TorStatus | null): string {
  if (s && !s.available) return on ? "On, but Tor isn't in this build of the app: connections are blocked" : "Not in this build of the app";
  if (torPending(on, s)) return on ? "Starts when you next unlock" : "Stops when you next unlock";
  if (!on) return "Off";
  if (!s || s.state === "off") return "Starting…";
  if (s.state === "starting") return s.error ? `Connecting… ${s.error}` : `Connecting… ${s.progress}%`;
  if (s.state === "failed") return s.error ? `Couldn't connect: ${s.error}` : "Couldn't connect";
  return "Connected";
}
