import { useState } from "react";
import { api } from "../api";
import { relativeTime } from "../format";
import type { EcashMint } from "../api/types";
import { mintLabel, openMints } from "../state/ecash";
import { useWallet } from "../state/store";
import { Icon } from "./Icon";

/** Checked with the chain status, every minute while unlocked. Costs the mint nothing. */
export async function refreshEcashContact() {
  try {
    useWallet.setState({ ecashContact: await (await api()).ecashContact() });
  } catch {
    /* locked: keep the last one */
  }
}

/** The mints in use that this device can't reach right now (main mints first). */
function useUnreachable(wallet?: string): EcashMint[] {
  const contact = useWallet((s) => s.ecashContact);
  const mints = useWallet((s) => s.ecashMints);
  return mints.filter((m) => m.active && contact[m.id]?.error && (!wallet || m.wallet === wallet)).sort((a, b) => Number(b.main) - Number(a.main));
}

function since(lastOkAt: number | null | undefined): string {
  if (!lastOkAt) return "";
  const r = relativeTime(lastOkAt);
  return ` Last reached ${r === "Just now" ? "just now" : /ago$/.test(r) ? r : `on ${r}`}.`;
}

const DISMISSED = "ecashWarningDismissed";

/** Account id → unix seconds its warning was dismissed on this device. */
function loadDismissed(): Record<string, number> {
  try {
    const v = JSON.parse(localStorage.getItem(DISMISSED) ?? "{}");
    return v && typeof v === "object" && !Array.isArray(v) ? v : {};
  } catch {
    return {};
  }
}

/**
 * Home: an ecash balance may be out of date because its mint can't be reached.
 * Dismissing it holds for that outage: it's shown again only if the mint is
 * reached and then lost again. The account's own screen keeps its mint marked offline.
 */
export function EcashWarning() {
  const down = useUnreachable();
  const contact = useWallet((s) => s.ecashContact);
  const open = useWallet((s) => s.open);
  const mints = useWallet((s) => s.ecashMints);
  const [dismissed, setDismissed] = useState(loadDismissed);
  const m = down.find((x) => !(dismissed[x.id] && (contact[x.id]?.lastOkAt ?? 0) <= dismissed[x.id]));
  if (!m) return null;
  const several = mints.filter((x) => x.wallet === m.wallet && x.active).length > 1;
  const dismiss = () => {
    const now = Math.floor(Date.now() / 1000);
    // Every mint that's down now: one tap clears the screen.
    const next = { ...dismissed, ...Object.fromEntries(down.map((x) => [x.id, now])) };
    try {
      localStorage.setItem(DISMISSED, JSON.stringify(next));
    } catch {
      /* it still goes for now */
    }
    setDismissed(next);
  };
  return (
    <div className="notice" role="alert">
      <strong>Can't reach {mintLabel(m)}.</strong>{" "}
      {several
        ? `${m.walletName} carries on with its other mints. What ${mintLabel(m)} holds may be out of date until it's back.`
        : `${m.walletName}'s balance may be out of date: spending on another device won't show here until it can.`}
      {since(contact[m.id]?.lastOkAt)}
      <div className="notice-actions">
        <button className="btn small" onClick={() => open({ name: "account", id: m.wallet })}>
          Details
        </button>
        <button className="btn small" onClick={dismiss}>
          Dismiss
        </button>
      </div>
    </div>
  );
}

/** One of the wallet's mints can't be reached from this device right now. Shown on its screen whether or not the warning was dismissed. */
export function useEcashDown(account: string): boolean {
  return useUnreachable(account).length > 0;
}

/**
 * Ecash account screen: one line while a mint can't be reached. Details
 * holds the rest. Dismissing is the same dismissal as the home screen's (for
 * this outage); the account's mint pill keeps saying it's offline.
 */
export function EcashContactNotice({ account }: { account: string }) {
  const down = useUnreachable(account);
  const contact = useWallet((s) => s.ecashContact);
  const several = useWallet((s) => s.ecashMints.filter((m) => m.wallet === account && m.active).length > 1);
  const [more, setMore] = useState(false);
  const [dismissed, setDismissed] = useState(loadDismissed);
  const m = down.find((x) => !(dismissed[x.id] && (contact[x.id]?.lastOkAt ?? 0) <= dismissed[x.id]));
  if (!m) return null;
  const c = contact[m.id];
  const dismiss = () => {
    const now = Math.floor(Date.now() / 1000);
    const next = { ...loadDismissed(), ...Object.fromEntries(down.map((x) => [x.id, now])) };
    try {
      localStorage.setItem(DISMISSED, JSON.stringify(next));
    } catch {
      /* it still goes for now */
    }
    setDismissed(next);
  };
  return (
    <div className="acct-alert" role="status">
      <div className="acct-alert-line">
        <Icon name="warn" size={18} />
        <strong>{several ? `Can't reach ${mintLabel(m)}` : "Can't reach the mint"}</strong>
        <button className="text-button strong" aria-expanded={more} onClick={() => setMore(!more)}>
          {more ? "Less" : "Details"}
        </button>
        <button className="icon-button" aria-label="Dismiss" onClick={dismiss}>
          <Icon name="close" size={16} />
        </button>
      </div>
      {more && (
        <div className="acct-alert-more">
          {several
            ? "Your other mints carry on: new sats arrive at the next one, and payments use what they hold. What this mint holds may be out of date until it's back."
            : "The balance may be out of date until it can."}{" "}
          If it works on another connection (like mobile data), the mint may be blocking this one.
          {since(c?.lastOkAt)}
          <small className="muted">{c?.error}</small>
          <button className="text-button strong" onClick={() => openMints(account)}>
            {several ? "Pause it or change the main mint" : "Pause this mint or add another"}
          </button>
        </div>
      )}
    </div>
  );
}
