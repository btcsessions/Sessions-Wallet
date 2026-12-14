import { useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "../api";
import type { BitcoinWellView, LightningAddress, PhoneApp } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { isMobile } from "../hw/trezor";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";

const SELL_HOST = "sell.btcw.app";

/** One numbered step: a dot (a number, or a tick once done), a line down to the next, and what it holds. */
function Step({ n, state, title, action, last, children }: { n: number; state: "done" | "on" | "off"; title: string; action?: ReactNode; last?: boolean; children?: ReactNode }) {
  return (
    <li className={`bw-step ${state}${last ? " last" : ""}`}>
      <span className="bw-step-rail" aria-hidden>
        <span className="bw-step-dot num">{state === "done" ? <Icon name="check" size={16} stroke={2.6} /> : n}</span>
        {!last && <span className="bw-step-line" />}
      </span>
      <div className="bw-step-body">
        <div className="bw-step-head">
          <h3 className="bw-step-title">
            <span className="visually-hidden">Step {n}: </span>
            {title}
          </h3>
          {action}
        </div>
        {children}
      </div>
    </li>
  );
}

/**
 * Buy: three steps. (1) Once: tell Bitcoin Well to send e-Transfer buys to
 * this wallet's Lightning address. The wallet can't see Bitcoin Well's side,
 * so the tick is the user's word. (2) Read the e-Transfer instructions on
 * Bitcoin Well's own buy page. (3) Send the e-Transfer from the bank's app
 * (phones only).
 */
function Buy({ well, onPickBank }: { well: BitcoinWellView; onPickBank: () => void }) {
  const { accounts, open, notify } = useWallet();
  const { setBuysTo, openBank } = useTrade();
  const [busy, run] = useBusy();
  const spending = accounts.find((a) => a.rail === "spark");
  // The address Bitcoin Well must have on file for the sats to land here.
  const [address, setAddress] = useState<LightningAddress | null | undefined>(undefined);
  useEffect(() => {
    if (!spending) {
      setAddress(null);
      return;
    }
    let alive = true;
    api()
      .then((a) => a.lightningAddress(spending.id))
      .then((a) => alive && setAddress(a))
      .catch(() => alive && setAddress(null));
    return () => {
      alive = false;
    };
  }, [spending?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const mine = address?.address.toLowerCase() ?? null;
  const done = !!mine && well.buysTo === mine;
  // Ticked before, for an address that isn't this wallet's any more.
  const stale = !!mine && !!well.buysTo && well.buysTo !== mine ? well.buysTo : null;
  const phone = isMobile();
  const spendingName = spending?.name ?? "Spending";

  const copy = async () => {
    if (!mine) return;
    try {
      await navigator.clipboard.writeText(mine);
      notify("ok", "Lightning address copied");
    } catch {
      notify("error", "Couldn't copy. Press and hold the address to select it.");
    }
  };
  const site = (page: "buy" | "wallets") => run(async () => (await api()).bitcoinwellOpenSite(page));

  return (
    <>
      <ol className="bw-steps3">
        {done ? (
          <Step
            n={1}
            state="done"
            title={`Buys arrive in ${spendingName}`}
            action={
              <button className="text-button bw-step-action" disabled={busy} onClick={() => run(() => setBuysTo(null))}>
                Change
              </button>
            }
          >
            <p className="bw-step-sub num">{mine}</p>
          </Step>
        ) : (
          <Step n={1} state="on" title="Send your buys to this wallet">
            {address === undefined ? (
              <p className="bw-step-sub">Looking up your Lightning address…</p>
            ) : !mine ? (
              <>
                <p className="bw-step-sub">Once only. First, give {spendingName} an address.</p>
                <div className="bw-box bw-box-pad">
                  <span className="bw-box-title">No Lightning address yet</span>
                  <span className="bw-step-sub">{spending ? `${spendingName} needs one for buys to land here.` : "Add a Spending account first: buys land there."}</span>
                  {spending && (
                    <button className="btn primary bw-step-btn" onClick={() => open({ name: "account", id: spending.id })}>
                      Claim your address
                    </button>
                  )}
                </div>
              </>
            ) : (
              <>
                <p className="bw-step-sub">{stale ? `Your Lightning address has changed. Bitcoin Well still has ${stale}: give it the new one.` : "Once only. Tell Bitcoin Well where e-Transfer buys should land."}</p>
                <div className="bw-box">
                  <div className="bw-address">
                    <span className="bw-address-text">
                      <span className="bw-address-label">Your Lightning address</span>
                      <span className="bw-address-value num">{mine}</span>
                    </span>
                    <button className="icon-button" aria-label="Copy your Lightning address" onClick={() => void copy()}>
                      <Icon name="copy" size={19} />
                    </button>
                  </div>
                  <ol className="bw-how">
                    <li>
                      <span>Copy the address above.</span>
                    </li>
                    <li>
                      <span>
                        In Bitcoin Well, open Wallets, tap <strong>Add wallet</strong>, paste it, and name it Sessions Wallet.
                      </span>
                    </li>
                    <li>
                      <span>
                        At the top, switch <strong>Primary</strong> to <strong>e-Transfer</strong>.
                      </span>
                    </li>
                    <li>
                      <span>
                        Set its <strong>Lightning</strong> wallet to Sessions Wallet.
                      </span>
                    </li>
                  </ol>
                </div>
                <div className="bw-step-row">
                  <button className="btn bw-step-btn" disabled={busy} onClick={() => site("wallets")}>
                    Open Wallets
                    <Icon name="external" size={14} />
                  </button>
                  <button className="btn primary bw-step-btn" disabled={busy} onClick={() => run(() => setBuysTo(mine))}>
                    Done
                    <Icon name="check" size={15} stroke={2.6} />
                  </button>
                </div>
              </>
            )}
          </Step>
        )}

        <Step n={2} state={done ? "on" : "off"} title="Get your e-Transfer instructions" last={false}>
          {done && (
            <>
              <p className="bw-step-sub">Bitcoin Well shows who to send to, the question and the answer.</p>
              <button className="btn primary block bw-step-main" disabled={busy} onClick={() => site("buy")}>
                Open Bitcoin Well
                <Icon name="external" size={16} />
              </button>
            </>
          )}
        </Step>

        <Step n={3} state={done ? "on" : "off"} title="Send the e-Transfer" last>
          {done && (
            <>
              <p className="bw-step-sub">From your bank, using those details.</p>
              {phone &&
                (well.bankApp ? (
                  <>
                    <button className="btn block bw-step-main bw-bank" disabled={busy} onClick={() => run(() => openBank())}>
                      <span className="bw-app-mono num" aria-hidden>
                        {well.bankApp.trim().charAt(0).toUpperCase()}
                      </span>
                      <span className="bw-bank-name">Open {well.bankApp}</span>
                    </button>
                    <button className="text-button bw-other-app" onClick={onPickBank}>
                      Use a different app
                    </button>
                  </>
                ) : (
                  <button className="btn block bw-step-main" onClick={onPickBank}>
                    <Icon name="bank" size={18} />
                    Choose your banking app
                  </button>
                ))}
            </>
          )}
        </Step>
      </ol>

      <p className="fr-note bw-foot">
        {done
          ? `Sats land in ${spendingName} a few minutes after the e-Transfer is accepted.`
          : mine
            ? "The wallet can't see your Bitcoin Well settings, so it takes your word for step 1."
            : "If your address changes later, this step opens again: Bitcoin Well would still be sending to the old one."}
      </p>
    </>
  );
}

/** Pick the app you bank with, from the apps on this phone. Once: the wallet remembers it. */
function BankPicker({ onDone }: { onDone: () => void }) {
  const { setBankApp } = useTrade();
  const [apps, setApps] = useState<PhoneApp[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [find, setFind] = useState("");
  const [busy, run] = useBusy();
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.bitcoinwellApps())
      .then((list) => alive && setApps(list))
      .catch((e) => alive && setFailed(e instanceof Error ? e.message : String(e)));
    return () => {
      alive = false;
    };
  }, []);
  const shown = useMemo(() => {
    const q = find.trim().toLowerCase();
    return (apps ?? []).filter((a) => !q || a.label.toLowerCase().includes(q));
  }, [apps, find]);

  return (
    <Sheet
      title="Banking app"
      onClose={onDone}
      left={
        <button className="text-button" onClick={onDone}>
          Cancel
        </button>
      }
      right={<></>}
    >
      <p className="fr-note bw-lede">Pick the app you bank with. The wallet remembers it for next time.</p>
      <label className="bw-search">
        <Icon name="search" size={18} />
        <span className="visually-hidden">Search your apps</span>
        <input value={find} placeholder="Search your apps" autoComplete="off" autoCorrect="off" spellCheck={false} onChange={(e) => setFind(e.target.value)} />
      </label>
      {failed ? (
        <p className="empty" role="alert">
          {failed}
        </p>
      ) : apps === null ? (
        <p className="empty">Reading your apps…</p>
      ) : shown.length === 0 ? (
        <p className="empty">{apps.length ? "No app by that name." : "No apps found on this device."}</p>
      ) : (
        <div className="group bw-apps">
          {shown.map((a) => (
            <button
              className="cell"
              key={a.package}
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await setBankApp(a);
                  onDone();
                })
              }
            >
              <span className="bw-app-mono num" aria-hidden>
                {a.label.trim().charAt(0).toUpperCase()}
              </span>
              <span className="grow bw-app-name">{a.label}</span>
            </button>
          ))}
        </div>
      )}
      <p className="fr-note bw-foot">The list of your apps stays on this phone.</p>
    </Sheet>
  );
}

/** Selling: the welltag, typed in once. Buying needs nothing here. */
function SellSetup({ well, onSaved, onCancel }: { well: BitcoinWellView | null; onSaved: () => void; onCancel: () => void }) {
  const { saveWell, forgetWell } = useTrade();
  const { notify, close } = useWallet();
  const [welltag, setWelltag] = useState(well?.welltag ?? "");
  const [busy, run] = useBusy();

  // A whole sell address pasted in: keep the name.
  const typeTag = (v: string) => {
    const t = v.replace(/\s/g, "").replace(/^lightning:/i, "").toLowerCase();
    setWelltag(t.endsWith(`@${SELL_HOST}`) ? t.slice(0, -(SELL_HOST.length + 1)) : t);
  };
  const ready = welltag.trim() !== "";
  const save = () =>
    run(async () => {
      await saveWell(welltag);
      notify("ok", well?.setUp ? "Saved" : "Selling is set up");
      onSaved();
    });
  const remove = () =>
    run(async () => {
      if (!(await confirmDialog("Remove your sell address from this device? Your Bitcoin Well account isn't touched, and buying carries on as it is.", { ok: "Remove" }))) return;
      await forgetWell();
      notify("ok", "Sell address removed from this device");
      close();
    });

  return (
    <Sheet
      title="Sell"
      left={
        <button className="text-button" onClick={onCancel}>
          Cancel
        </button>
      }
      right={<></>}
    >
      <h2 className="fr-heading bw-heading">Your sell address</h2>
      <p className="fr-note bw-lede">Anything you send to it, Bitcoin Well sells and pays to your bank by e-Transfer.</p>

      <p className="group-label">Your welltag</p>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Welltag</span>
          <input value={welltag} onChange={(e) => typeTag(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ready && !busy && save()} placeholder="yourwelltag" autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} maxLength={90} />
          <span className="value">@{SELL_HOST}</span>
        </label>
      </div>
      <p className="group-note">It's the @name at the top of Bitcoin Well.</p>

      <button className="btn primary block" disabled={!ready || busy} onClick={save}>
        {well?.setUp ? "Save changes" : "Save"}
      </button>
      <p className="fr-note bw-foot">Buying needs no set-up here. This is only for selling.</p>
      {well?.setUp && (
        <button className="btn block bw-remove" disabled={busy} onClick={remove}>
          Remove your sell address from this device
        </button>
      )}
    </Sheet>
  );
}

/**
 * Bitcoin Well. `buy`: the three steps (and the banking app picker).
 * `setup`: the welltag, for selling; `then: "sell"` carries on to the pay
 * sheet once it's saved (the tile's Sell button, the first time).
 */
export function BitcoinWellSheet({ page, then }: { page?: "buy" | "setup"; then?: "sell" }) {
  const well = useTrade((s) => s.well);
  const loadWell = useTrade((s) => s.load);
  const close = useWallet((s) => s.close);
  const [picking, setPicking] = useState(false);
  useEffect(() => {
    if (!well) void loadWell().catch(() => {});
  }, [well, loadWell]);

  if (page === "setup") return <SellSetup well={well} onSaved={() => (then === "sell" ? useTrade.getState().sell() : close())} onCancel={close} />;
  if (picking) return <BankPicker onDone={() => setPicking(false)} />;
  return (
    <Sheet
      title="Buy"
      left={
        <button className="text-button" onClick={close}>
          Close
        </button>
      }
      right={<></>}
    >
      {well ? <Buy well={well} onPickBank={() => setPicking(true)} /> : <p className="empty">One moment…</p>}
    </Sheet>
  );
}
