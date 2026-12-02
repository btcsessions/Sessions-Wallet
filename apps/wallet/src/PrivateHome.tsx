import { useEffect, useState } from "react";
import { api } from "./api";
import { Icon } from "./components/Icon";
import { pinPrompt } from "./components/PinPrompt";
import { ActivityRow } from "./modules/ActivityModule";
import { accountColor, accountKind, amountParts, errorText, held } from "./format";
import { useWallet } from "./state/store";

/** Private accounts go back out of sight after this long in the background. */
const CLOSE_AFTER_HIDDEN_MS = 2 * 60_000;

/**
 * Private accounts: what the private PIN opened, on a screen of its own.
 * While it's up the wallet's ordinary accounts are out of the picture (and
 * the other way round), so the two never share a total, a picker or a list.
 * A PIN that protects nothing lands here too, on the same empty screen a
 * wallet without private accounts shows.
 */
export function PrivateHome() {
  const { accounts, activity, unit, price, currency, open, leavePrivate, sync, syncing, notify, isMock } = useWallet();
  // A new PIN is typed a second time before its first account goes under it.
  const [confirmed, setConfirmed] = useState(false);
  const [checking, setChecking] = useState(false);
  const total = accounts.reduce((s, a) => s + held(a), 0);
  const fmt = (sats: number) => {
    const p = amountParts(sats, unit, price, currency);
    return p.suffix ? `${p.value} ${p.suffix}` : p.value;
  };

  useEffect(() => {
    const t = setInterval(() => void sync(), 60_000);
    return () => clearInterval(t);
  }, [sync]);
  const loading = accounts.some((a) => a.scanning);
  useEffect(() => {
    if (!loading) return;
    const t = setInterval(() => void useWallet.getState().refresh(), 5_000);
    return () => clearInterval(t);
  }, [loading]);

  // Left in the background: close.
  useEffect(() => {
    let hiddenAt = 0;
    const onVis = () => {
      if (document.hidden) hiddenAt = Date.now();
      else if (hiddenAt && Date.now() - hiddenAt > CLOSE_AFTER_HIDDEN_MS) void leavePrivate();
    };
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, [leavePrivate]);

  const add = async (kind: "hardware" | "watchOnly") => {
    if (!accounts.length && !confirmed) {
      const again = await pinPrompt("Enter the PIN again", "These accounts will only ever open with this PIN. There's no way to reset it: if you forget it, add them again from the device.", "Continue");
      if (again === null) return;
      setChecking(true);
      try {
        if (!(await (await api()).privateConfirm(again))) return notify("error", "That's not the PIN you just entered. Close and start again.");
        setConfirmed(true);
      } catch (e) {
        return notify("error", errorText(e));
      } finally {
        setChecking(false);
      }
    }
    open({ name: "add-account", kind });
  };

  return (
    <main className="app private-home">
      {isMock && <p className="mock-banner">Design preview with pretend sats. Real funds only move in the app.</p>}
      <div className="topbar">
        <button className="text-button strong" onClick={() => void leavePrivate()}>
          Close
        </button>
        <div className="topbar-actions">
          <button className="icon-button" aria-label="Refresh" onClick={() => void sync(true)} disabled={syncing}>
            <span style={{ display: "grid", animation: syncing ? "spin 0.9s linear infinite" : undefined }}>
              <Icon name="refresh" size={20} stroke={1.8} />
            </span>
          </button>
        </div>
      </div>
      <h1 className="large-title">Private accounts</h1>

      {accounts.length === 0 ? (
        <>
          <p className="empty" style={{ margin: "28px 0 18px" }}>
            No private accounts set up yet.
          </p>
          <p className="notice">
            A private account stays out of your balance, your activity and every list in the wallet. It only shows here, after its PIN. Hardware and watch-only accounts can be private, so a forgotten PIN never costs you bitcoin.
          </p>
        </>
      ) : (
        <>
          <div className="group" style={{ marginTop: 8 }}>
            <div className="cell" style={{ display: "block" }}>
              <div className="row-sub">Total</div>
              <div className="big-stat num" style={{ fontSize: 34 }}>
                {fmt(total)}
              </div>
            </div>
          </div>
          <div className="group">
            {accounts.map((a) => (
              <button className="cell" key={a.id} onClick={() => open({ name: "account", id: a.id })} style={{ width: "100%", textAlign: "left", gap: 12 }}>
                <span className="nav-dot" style={{ background: accountColor(a), flex: "none" }} />
                <span className="grow">
                  <div>{a.name}</div>
                  <div className="row-sub">{a.scanning ? "Loading its history…" : accountKind(a)}</div>
                </span>
                <span className="num">{fmt(held(a))}</span>
                <Icon name="chevron" size={16} />
              </button>
            ))}
          </div>
        </>
      )}

      <p className="group-label">Add a private account</p>
      <div className="group">
        <button className="cell" disabled={checking} onClick={() => void add("hardware")} style={{ width: "100%", textAlign: "left", gap: 12 }}>
          <Icon name="device" size={18} />
          <span className="grow">Hardware wallet</span>
          <Icon name="chevron" size={16} />
        </button>
        <button className="cell" disabled={checking} onClick={() => void add("watchOnly")} style={{ width: "100%", textAlign: "left", gap: 12 }}>
          <Icon name="eye" size={18} />
          <span className="grow">Watch-only</span>
          <Icon name="chevron" size={16} />
        </button>
      </div>
      <p className="group-note">To make an account you already have private, open it and choose Make private under Wallet details.</p>

      {activity.length > 0 && (
        <>
          <p className="group-label">Activity</p>
          <ul className="list">
            {activity.slice(0, 20).map((p) => (
              <ActivityRow key={p.id} p={p} />
            ))}
          </ul>
        </>
      )}
      <style>{"@keyframes spin { to { transform: rotate(360deg); } }"}</style>
    </main>
  );
}
