// Basic mode: once the phone's own wallets hold more than 1,000,000 sats,
// suggest a hardware wallet (since 0.1.100).
//
// A pop-up once, on opening the wallet. After "Not now" a small row stays
// on the home screen until a hardware wallet is added or the row is closed.
// Only what this phone's own keys hold counts: Spending, a hot on-chain
// wallet, ecash, Liquid. Hardware wallets, vaults and watch-only never do.
// Nothing is sent as a phone notification.

import { useEffect, useState } from "react";
import type { AccountInfo } from "../api/types";
import { held } from "../format";
import { useWallet } from "../state/store";
import { Icon } from "./Icon";
import { FactRow } from "./settingsUi";
import { Sheet } from "./ui";

/** The line, in sats. Fixed for now. */
export const HARDWARE_SUGGEST_SAT = 1_000_000;

/** What this phone's own keys hold. */
export function hotBalance(accounts: AccountInfo[]): number {
  return accounts.filter((a) => a.custody.type === "hot" || a.custody.type === "mint").reduce((s, a) => s + held(a), 0);
}

// On this device only: a nudge, nothing depends on it.
const KEY = "sw.hardwareSuggest";
type Seen = "" | "asked" | "closed";
function read(): Seen {
  try {
    const v = localStorage.getItem(KEY);
    return v === "asked" || v === "closed" ? v : "";
  } catch {
    return "";
  }
}
const listeners = new Set<() => void>();
function write(v: Seen) {
  try {
    localStorage.setItem(KEY, v);
  } catch {
    /* storage unavailable: it is simply asked again */
  }
  listeners.forEach((f) => f());
}

/** Whether the suggestion applies right now, and how far it has got. */
function useSuggest(): { due: boolean; seen: Seen } {
  const accounts = useWallet((s) => s.accounts);
  const basic = useWallet((s) => s.layout !== null && !s.layout.advanced);
  const inPrivate = useWallet((s) => s.privateOpen);
  const [seen, setSeen] = useState<Seen>(read);
  useEffect(() => {
    const f = () => setSeen(read());
    listeners.add(f);
    return () => void listeners.delete(f);
  }, []);
  const hasHardware = accounts.some((a) => a.custody.type === "hardware");
  return { due: basic && !inPrivate && !hasHardware && hotBalance(accounts) > HARDWARE_SUGGEST_SAT, seen };
}

/** The pop-up, once, when the wallet is open on the home screen. */
export function HardwareSuggestPopup() {
  const { due, seen } = useSuggest();
  const sheet = useWallet((s) => s.sheet);
  const open = useWallet((s) => s.open);
  if (!due || seen !== "" || sheet) return null;
  const later = () => write("asked");
  return (
    <>
      <div className="sheet-scrim confirm-scrim" onClick={later} />
      <div className="inh-pop" role="alertdialog" aria-modal="true" aria-label="Time for a hardware wallet?">
        <div className="gv-hero inh-pop-hero hardware" aria-hidden>
          <Icon name="device" size={36} />
        </div>
        <h2 className="fr-heading gv-center">Time for a hardware wallet?</h2>
        <p className="gv-sub gv-center">You now hold over 1,000,000 sats on this phone. A hardware wallet keeps larger amounts safer.</p>
        <div className="inh-pop-actions">
          <button className="btn primary block" onClick={() => (later(), open({ name: "add-account", kind: "hardware" }))}>
            Add a hardware wallet
          </button>
          <button className="btn block" onClick={() => (later(), open({ name: "why-hardware" }))}>
            <Icon name="info" size={18} /> Why?
          </button>
          <button className="btn block" onClick={() => (later(), open({ name: "hw-compare" }))}>
            <Icon name="list" size={18} /> Compare hardware wallets
          </button>
          <button className="text-button inh-pop-quiet" onClick={later}>
            Not now
          </button>
        </div>
      </div>
    </>
  );
}

/** After "Not now": a quiet row on home, until hardware is added or it is closed. */
export function HardwareSuggestRow() {
  const { due, seen } = useSuggest();
  const open = useWallet((s) => s.open);
  if (!due || seen !== "asked") return null;
  return (
    <div className="hw-suggest" role="status">
      <span className="hw-suggest-icon" aria-hidden>
        <Icon name="shield" size={17} />
      </span>
      <button className="hw-suggest-main" onClick={() => open({ name: "why-hardware" })}>
        <span className="grow">
          <b>Protect larger amounts</b>
          <small>Add a hardware wallet</small>
        </span>
        <Icon name="chevron" size={18} />
      </button>
      <button className="hw-suggest-close" aria-label="Dismiss" onClick={() => write("closed")}>
        <Icon name="close" size={16} />
      </button>
    </div>
  );
}

/** "Why?": a hot wallet for spending money, a hardware wallet for savings. */
export function WhyHardwareSheet() {
  const { open, close } = useWallet();
  return (
    <Sheet title="Why a hardware wallet?">
      <div className="gv">
        <div className="group">
          <FactRow icon="phone" tint="var(--accent)" title="This phone: a hot wallet" sub="Great for day-to-day spending money. Its keys live on a phone that is online." />
          <FactRow icon="device" tint="var(--rail-hardware)" title="For savings: a hardware wallet" sub="A small device that keeps your keys offline. Built for larger amounts." />
        </div>
        <p className="hw-why-line">More than you would carry as cash in your pocket? Keep it on a hardware wallet.</p>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={() => open({ name: "add-account", kind: "hardware" })}>
            Add a hardware wallet
          </button>
          <button className="btn block" onClick={() => open({ name: "hw-compare" })}>
            <Icon name="list" size={18} /> Don't have one? Compare them
          </button>
          <button className="btn block" onClick={close}>
            Not now
          </button>
        </div>
      </div>
    </Sheet>
  );
}
