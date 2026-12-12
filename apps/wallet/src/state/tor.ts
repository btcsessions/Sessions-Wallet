import { useEffect, useState } from "react";
import { api } from "../api";
import type { TorStatus } from "../api/types";
import { useWallet } from "./store";

/**
 * Tor is one setting for the whole wallet (`synced.privacy.tor`), so every
 * linked device follows it; each device runs its own Tor. This keeps this
 * device's Tor in step with the setting: on unlock, when the switch is
 * flipped here, and when another device flips it.
 */
export function watchTor(): () => void {
  let applied: boolean | null = null;
  const apply = () => {
    const { status, synced } = useWallet.getState();
    if (status !== "unlocked") {
      applied = null;
      return;
    }
    const want = !!synced.privacy.tor;
    if (want === applied) return;
    // Never started and not wanted: leave the Tor library unloaded.
    if (!want && applied === null) {
      applied = false;
      return;
    }
    applied = want;
    void api()
      .then((a) => a.torSet(want))
      .catch(() => {
        applied = null;
      });
  };
  apply();
  return useWallet.subscribe(apply);
}

/** Turn Tor on or off for the wallet (all linked devices). */
export function setTor(on: boolean): void {
  const { synced, setSynced } = useWallet.getState();
  setSynced("privacy", { ...synced.privacy, tor: on });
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

/** One line on where Tor stands, for the switch's row. */
export function torLine(on: boolean, s: TorStatus | null): string {
  if (s && !s.available) return "Not in this build of the app";
  if (!on) return "Off";
  if (!s || s.state === "off") return "Starting…";
  if (s.state === "starting") return s.error ? `Connecting… ${s.error}` : `Connecting… ${s.progress}%`;
  if (s.state === "failed") return s.error ? `Couldn't connect: ${s.error}` : "Couldn't connect";
  return "Connected";
}
