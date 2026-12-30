import { useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "../api";
import type { AccountInfo, BitcoinWellView, PhoneApp, WellBillPayment, WellSaved } from "../api/types";
import { readClipboard } from "../clipboard";
import { local } from "../clock";
import { AuthGate } from "../components/AuthGate";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { Scanner } from "../components/Scanner";
import { AmountInput, HoldButton, Sheet, useBusy } from "../components/ui";
import { formatSats, held } from "../format";
import { isMobile } from "../hw/trezor";
import { activeAccounts } from "../modules/AccountModule";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";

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

/** The first and last six letters of an address: what a person can match by eye. */
function ends(address: string): [string, string] {
  return [address.slice(0, 6), address.slice(-6)];
}

function short(address: string): string {
  const [a, b] = ends(address);
  return `${a}…${b}`;
}

function day(at: number): string {
  return local(new Date(at * 1000)).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** An address with its two ends picked out, so the eye lands on what to match. */
function Ends({ address, whole }: { address: string; whole?: boolean }) {
  const [a, b] = ends(address);
  return (
    <span className="bw-ends num">
      <b>{a}</b>
      <span>{whole ? address.slice(6, -6) : "…"}</span>
      <b>{b}</b>
    </span>
  );
}

/** Accounts a Bitcoin Well buy can land in: the ones whose keys are on this device. Hardware and shared accounts would need their address checked on the device first. */
function useBuyAccounts(): AccountInfo[] {
  const accounts = useWallet((s) => s.accounts);
  const layout = useWallet((s) => s.layout);
  return useMemo(
    () => activeAccounts(accounts, layout).filter((a) => a.receives.includes("bitcoinAddress") && a.custody.type === "hot" && (a.rail === "spark" || a.rail === "onchain")),
    [accounts, layout],
  );
}

/**
 * Buy: three steps. (1) Once: give Bitcoin Well a bitcoin address of this
 * wallet for e-Transfer buys. The wallet can't see Bitcoin Well's side, so
 * the tick is the user's word. (2) Read the e-Transfer instructions on
 * Bitcoin Well's own buy page. (3) Send the e-Transfer from the bank's app
 * (phones only). On-chain since 0.1.114: Bitcoin Well has Lightning off.
 */
function Buy({ well, onPickBank }: { well: BitcoinWellView; onPickBank: () => void }) {
  const { accounts, notify } = useWallet();
  const { setWell, openBank } = useTrade();
  const [busy, run] = useBusy();
  const choices = useBuyAccounts();
  const [into, setInto] = useState<string | null>(null);
  const target = choices.find((a) => a.id === into) ?? choices.find((a) => a.rail === "spark") ?? choices[0] ?? null;
  // The address Bitcoin Well must have on file for the sats to land here.
  const [address, setAddress] = useState<string | null | undefined>(undefined);
  const saved = well.buysAddress;
  const savedAccount = saved ? accounts.find((a) => a.id === saved.account) : undefined;
  const done = !!saved && !!savedAccount;
  useEffect(() => {
    if (done || !target) {
      setAddress(target ? undefined : null);
      return;
    }
    let alive = true;
    setAddress(undefined);
    api()
      .then((a) => a.receive(target.id, "bitcoinAddress", null, null))
      .then((r) => alive && setAddress(r.request.replace(/^bitcoin:/i, "").split("?")[0]))
      .catch(() => alive && setAddress(null));
    return () => {
      alive = false;
    };
  }, [done, target?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const phone = isMobile();
  const copy = async () => {
    if (!address) return;
    try {
      await navigator.clipboard.writeText(address);
      notify("ok", "Address copied");
    } catch {
      notify("error", "Couldn't copy. Press and hold the address to select it.");
    }
  };
  const site = (page: "buy" | "wallets") => run(async () => (await api()).bitcoinwellOpenSite(page));
  const tick = (to: string | null) => run(async () => setWell(await (await api()).bitcoinwellBuysAddress(to, to && target ? target.id : null)));

  return (
    <>
      <ol className="bw-steps3">
        {done ? (
          <Step
            n={1}
            state="done"
            title={`Buys arrive in ${savedAccount.name}`}
            action={
              <button className="text-button bw-step-action" disabled={busy} onClick={() => tick(null)}>
                Change
              </button>
            }
          >
            <p className="bw-step-sub num">{short(saved.address)}</p>
          </Step>
        ) : (
          <Step n={1} state="on" title="Send your buys to this wallet">
            {!target ? (
              <p className="bw-step-sub">Add a Spending account first: buys land there.</p>
            ) : (
              <>
                <p className="bw-step-sub">Once only. Tell Bitcoin Well where e-Transfer buys should land.</p>
                {choices.length > 1 && (
                  <label className="bw-select">
                    <span className="bw-address-label">Buys land in</span>
                    <select value={target.id} onChange={(e) => setInto(e.target.value)}>
                      {choices.map((a) => (
                        <option key={a.id} value={a.id}>
                          {a.name}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <div className="bw-box">
                  <div className="bw-address">
                    <span className="bw-address-text">
                      <span className="bw-address-label">Your bitcoin address</span>
                      <span className="bw-address-value num">{address === undefined ? "Getting your address…" : (address ?? "Couldn't get an address. Try again in a moment.")}</span>
                    </span>
                    <button className="icon-button" aria-label="Copy your bitcoin address" disabled={!address} onClick={() => void copy()}>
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
                        Set it as the <strong>bitcoin</strong> wallet for <strong>e-Transfer</strong> buys.
                      </span>
                    </li>
                  </ol>
                </div>
                {target.rail === "spark" && <p className="bw-step-sub">Each buy lands in {target.name} after 3 confirmations, less a small network fee. Very small buys can cost more to bring in than they are worth.</p>}
                <div className="bw-step-row">
                  <button className="btn bw-step-btn" disabled={busy} onClick={() => site("wallets")}>
                    Open Wallets
                    <Icon name="external" size={14} />
                  </button>
                  <button className="btn primary bw-step-btn" disabled={busy || !address} onClick={() => tick(address ?? null)}>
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
          ? `Bitcoin arrives in ${savedAccount.name} on-chain, after Bitcoin Well accepts the e-Transfer and the network confirms it.`
          : "The wallet can't see your Bitcoin Well settings, so it takes your word for step 1. Bitcoin Well has Lightning switched off for now, so buys come on-chain."}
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

const TXID = /^[0-9a-f]{64}$/i;

async function openExplorer(txid: string) {
  const url = `https://mempool.space/tx/${txid}`;
  if ("__TAURI_INTERNALS__" in window) {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  } else {
    window.open(url, "_blank", "noopener");
  }
}

function fiatText(cents: number, currency: string): string {
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency }).format(cents / 100);
  } catch {
    return `${(cents / 100).toFixed(2)} ${currency}`;
  }
}

/** Open Bitcoin Well's signed-in app (the sell and bill pages are reached from its front page). */
function OpenWell({ primary }: { primary?: boolean }) {
  const [busy, run] = useBusy();
  return (
    <button className={`btn ${primary ? "primary" : ""} block bw-step-main`} disabled={busy} onClick={() => run(async () => (await api()).bitcoinwellOpenSite("home"))}>
      Open Bitcoin Well
      <Icon name="external" size={16} />
    </button>
  );
}

/**
 * Bring an address over from Bitcoin Well: paste or scan (never typed over a
 * saved one), then match its two ends against what Bitcoin Well shows.
 */
function AddressEntry({ value, onChange, label }: { value: string; onChange: (v: string) => void; label: string }) {
  const notify = useWallet((s) => s.notify);
  const [scanning, setScanning] = useState(false);
  const take = (text: string) => onChange(text.trim().replace(/^bitcoin:/i, "").split("?")[0].trim());
  const paste = async () => {
    try {
      const text = (await readClipboard()).trim();
      if (text) take(text);
      else notify("error", "There's nothing to paste");
    } catch {
      notify("error", "Couldn't read the clipboard. Copy the address in Bitcoin Well and try again.");
    }
  };
  if (scanning) {
    return (
      <Scanner
        title="Scan the address"
        hint="Point at the address's QR code in Bitcoin Well."
        onClose={() => setScanning(false)}
        onResult={(r) => {
          if (r.kind === "text") take(r.text);
          setScanning(false);
        }}
      />
    );
  }
  const filled = value.length >= 26;
  return (
    <div className="bw-entry">
      <div className="bw-box bw-box-pad">
        <span className="bw-address-label">{label}</span>
        {value ? <span className="bw-entry-value"><Ends address={value} whole /></span> : <span className="bw-step-sub">Nothing here yet.</span>}
        <div className="bw-step-row">
          <button className="btn bw-step-btn" onClick={() => void paste()}>
            <Icon name="paste" size={16} />
            Paste
          </button>
          <button className="btn bw-step-btn" onClick={() => setScanning(true)}>
            <Icon name="scan" size={16} />
            Scan
          </button>
        </div>
      </div>
      {filled && (
        <p className="bw-match">
          Check it against Bitcoin Well: starts <b className="num">{ends(value)[0]}</b>, ends <b className="num">{ends(value)[1]}</b>. Bitcoin sent to a wrong address can't be brought back.
        </p>
      )}
    </div>
  );
}

function MatchTick({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="bw-tick">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      <span>I've matched it with Bitcoin Well</span>
    </label>
  );
}

/**
 * The tripwire's screen. A saved address that isn't the one this device last
 * confirmed is never paid: it stops here, with both shown. Also the first
 * look at an address that arrived from a linked device.
 */
function AddressCheck({ saved, what, onResolved, onCancel }: { saved: WellSaved; what: string; onResolved: (well: BitcoinWellView) => void; onCancel: () => void }) {
  const [busy, run] = useBusy();
  const [matched, setMatched] = useState(false);
  const fresh = saved.standing === "new";
  const accept = () => run(async () => onResolved(await (await api()).bitcoinwellAddressAccept(saved.id, saved.address)));
  const keep = () => run(async () => onResolved(await (await api()).bitcoinwellAddressKeep(saved.id)));
  return (
    <Sheet
      title={what}
      left={
        <button className="text-button" onClick={onCancel}>
          Back
        </button>
      }
      right={<></>}
    >
      <div className={`notice ${fresh ? "" : "danger"}`}>
        <b>{fresh ? "Check this address first" : saved.id === "sell" ? "Your sell address has changed" : "This payee's address has changed"}</b>
        <br />
        {fresh ? "It came from a linked device and hasn't been checked on this phone yet." : "It isn't the one you last confirmed on this phone."} Nothing has been sent.
      </div>
      {!fresh && saved.confirmed && (
        <>
          <p className="group-label">Last confirmed here · {day(saved.confirmed.at)}</p>
          <div className="bw-box bw-box-pad">
            <Ends address={saved.confirmed.address} whole />
          </div>
        </>
      )}
      <p className="group-label">
        Now{saved.changedAt ? ` · ${fresh ? "saved" : "changed"} ${day(saved.changedAt)}` : ""} · not confirmed on this phone
      </p>
      <div className={`bw-box bw-box-pad ${fresh ? "" : "bw-box-warn"}`}>
        <Ends address={saved.address} whole />
      </div>
      <p className="group-note">Check which address Bitcoin Well shows {saved.id === "sell" ? "for selling" : "for this payee"} before going on.</p>
      <OpenWell />
      {fresh ? (
        <>
          <div className="bw-actions">
<MatchTick checked={matched} onChange={setMatched} />
          <button className="btn primary block" disabled={busy || !matched} onClick={accept}>
            It matches: use this address
          </button>
          <button className="text-button bw-quiet" onClick={onCancel}>
            Not now
          </button>
</div>
        </>
      ) : (
        <>
          <div className="bw-actions">
<button className="btn primary block" disabled={busy} onClick={keep}>
            Keep the old address
          </button>
          <div className="bw-hold-quiet">
            <HoldButton disabled={busy} onConfirm={accept}>
              Hold to use the new address
            </HoldButton>
          </div>
          <button className="text-button bw-quiet" onClick={onCancel}>
            {saved.id === "sell" ? "Don't sell now" : "Don't pay now"}
          </button>
</div>
        </>
      )}
    </Sheet>
  );
}

/** A saved address, shown locked: it changes only through Replace address. */
function Locked({ saved }: { saved: WellSaved }) {
  return (
    <div className="bw-box bw-box-pad bw-locked">
      <Ends address={saved.address} whole />
      <span className="bw-locked-line">
        <Icon name="lock" size={13} stroke={2.2} />
        Locked{saved.confirmed ? ` · confirmed on this phone ${day(saved.confirmed.at)}` : ""}
      </span>
    </div>
  );
}

/** Replace a saved address: passcode or fingerprint, then paste or scan and match, as when it was first saved. */
function Replace({ saved, name, onDone, onCancel }: { saved: WellSaved; name: string; onDone: (well: BitcoinWellView) => void; onCancel: () => void }) {
  const [address, setAddress] = useState("");
  const [matched, setMatched] = useState(false);
  const [busy, run] = useBusy();
  return (
    <AuthGate title="Replace address" why="An address is where your money goes. The wallet checks it's you before it can be changed." onCancel={onCancel}>
      <Sheet
        title="Replace address"
        left={
          <button className="text-button" onClick={onCancel}>
            Cancel
          </button>
        }
        right={<></>}
      >
        <p className="bw-unlocked">
          <Icon name="check" size={13} stroke={2.6} />
          Unlocked with your passcode
        </p>
        <p className="fr-note bw-lede">
          Only do this if Bitcoin Well now shows a different address for <b>{name}</b>.
        </p>
        <p className="group-label">Address now</p>
        <div className="bw-box bw-box-pad">
          <Ends address={saved.address} whole />
        </div>
        <OpenWell />
        <AddressEntry
          label="New address"
          value={address}
          onChange={(v) => {
            setAddress(v);
            setMatched(false);
          }}
        />
        <MatchTick checked={matched} onChange={setMatched} />
        <button className="btn primary block" disabled={busy || !matched || address.length < 26} onClick={() => run(async () => onDone(await (await api()).bitcoinwellAddressReplace(saved.id, address)))}>
          Replace address
        </button>
        <p className="fr-note bw-foot">{saved.id === "sell" ? "Syncs to your linked devices, where it is checked once before it is used." : "Past payments stay listed under the old address."}</p>
      </Sheet>
    </AuthGate>
  );
}

/**
 * Selling: Bitcoin Well's on-chain sell address, saved once. Anything sent
 * to it is sold and paid to the bank. With none saved: the steps to bring it
 * over. With one saved: it, locked, with Sell, Replace and Remove.
 */
function SellPage({ well, then }: { well: BitcoinWellView; then?: "sell" }) {
  const { setWell, sell } = useTrade();
  const { notify, close } = useWallet();
  const [address, setAddress] = useState("");
  const [matched, setMatched] = useState(false);
  const [replacing, setReplacing] = useState(false);
  const [busy, run] = useBusy();
  const saved = well.sell;
  const carryOn = (w: BitcoinWellView) => {
    setWell(w);
    if (then === "sell" && w.sell?.standing === "confirmed") sell();
  };

  if (saved && saved.standing !== "confirmed") return <AddressCheck saved={saved} what="Sell" onCancel={close} onResolved={carryOn} />;
  if (saved && replacing) {
    return (
      <Replace
        saved={saved}
        name="selling"
        onCancel={() => setReplacing(false)}
        onDone={(w) => {
          setWell(w);
          setReplacing(false);
          notify("ok", "Sell address replaced");
        }}
      />
    );
  }

  const remove = () =>
    run(async () => {
      if (!(await confirmDialog("Remove your sell address? It goes from your linked devices too. Your Bitcoin Well account isn't touched.", { ok: "Remove" }))) return;
      setWell(await (await api()).bitcoinwellSellForget());
      notify("ok", "Sell address removed");
      close();
    });

  return (
    <Sheet
      title="Sell"
      left={
        <button className="text-button" onClick={close}>
          {saved ? "Close" : "Cancel"}
        </button>
      }
      right={<></>}
    >
      <h2 className="fr-heading bw-heading">Your sell address</h2>
      <p className="fr-note bw-lede">Any bitcoin you send to it, Bitcoin Well sells and pays to your bank.</p>
      {saved ? (
        <>
          <Locked saved={saved} />
          <div className="bw-actions">
<button className="btn primary block" onClick={sell}>
            Sell bitcoin
          </button>
          <button className="btn block" onClick={() => setReplacing(true)}>
            Replace address
            <span className="bw-btn-sub">Asks for your passcode first</span>
          </button>
          <button className="btn block bw-remove" disabled={busy} onClick={remove}>
            Remove your sell address
          </button>
</div>
          <p className="fr-note bw-foot">Locked so nothing can change it quietly. Syncs to your linked devices, where it is checked once before it is used.</p>
        </>
      ) : (
        <>
          <ol className="bw-steps3">
            <Step n={1} state="on" title="Get it in Bitcoin Well">
              <p className="bw-step-sub">
                On Sell, choose bitcoin on-chain, then tap <strong>Save this address to sell bitcoin without logging in</strong>.
              </p>
              <OpenWell />
            </Step>
            <Step n={2} state="on" title="Bring it here">
              <AddressEntry
                label="Your sell address"
                value={address}
                onChange={(v) => {
                  setAddress(v);
                  setMatched(false);
                }}
              />
            </Step>
            <Step n={3} state={address.length >= 26 ? "on" : "off"} title="Save it" last>
              {address.length >= 26 && (
                <>
                  <MatchTick checked={matched} onChange={setMatched} />
                  <button className="btn primary block bw-step-main" disabled={busy || !matched} onClick={() => run(async () => carryOn(await (await api()).bitcoinwellAddressReplace("sell", address)))}>
                    Save sell address
                  </button>
                </>
              )}
            </Step>
          </ol>
          <p className="fr-note bw-foot">Bitcoin Well has Lightning selling switched off for now, so selling is on-chain. Syncs to your linked devices.</p>
        </>
      )}
    </Sheet>
  );
}

// ── pay bills ───────────────────────────────────────────────────────────────

type BillView = { kind: "list" } | { kind: "add" } | { kind: "why"; back: BillView } | { kind: "pay"; id: string } | { kind: "payee"; id: string } | { kind: "edit"; id: string } | { kind: "replace"; id: string };

/** "Why the bill gets a little less": the three reasons, and Bitcoin Well's own rates page. */
function Why({ onBack }: { onBack: () => void }) {
  const [busy, run] = useBusy();
  const rows: [string, string][] = [
    ["Bitcoin Well's fee", "They turn your bitcoin into dollars at their rate and keep a small part. It comes out of what you send."],
    ["The price can move", "The dollar amount is set when your bitcoin reaches them, not when you tap Send."],
    ["The network fee is extra", "It is added on top and shown before you confirm. It doesn't reduce the bill."],
  ];
  return (
    <Sheet
      title="Pay bills"
      left={
        <button className="text-button" onClick={onBack}>
          Back
        </button>
      }
      right={<></>}
    >
      <h2 className="fr-heading bw-heading">Why the bill gets a little less</h2>
      <div className="group">
        {rows.map(([title, text]) => (
          <div className="cell" key={title}>
            <span className="grow bw-why">
              <b>{title}</b>
              <span className="row-sub">{text}</span>
            </span>
          </div>
        ))}
      </div>
      <div className="notice">
        To cover a bill in full, send a little more than it says. Pay at least <b>3 business days</b> before it is due: the biller is paid by bank.
      </div>
      <div className="bw-actions">
<button className="btn block" disabled={busy} onClick={() => run(async () => (await api()).bitcoinwellOpenSite("rates"))}>
        See Bitcoin Well's rates
        <Icon name="external" size={15} />
      </button>
      <button className="btn primary block" onClick={onBack}>
        Got it
      </button>
</div>
    </Sheet>
  );
}

function payeeSub(p: WellSaved): string {
  // What this wallet sent, never whether the bill itself is paid: it can't know that.
  const paid = p.lastPaid ? `Last paid ${day(p.lastPaid)}` : "No payments yet";
  return p.biller ? `${p.biller} · ${paid}` : paid;
}

/** Your payees. The orange button pays; the rest of the row opens the payee and what was sent to it. */
function Payees({ well, go }: { well: BitcoinWellView; go: (v: BillView) => void }) {
  const close = useWallet((s) => s.close);
  return (
    <Sheet
      title="Pay bills"
      left={
        <button className="text-button" onClick={close}>
          Close
        </button>
      }
      right={<></>}
    >
      <p className="fr-note bw-lede">Send bitcoin to a payee and Bitcoin Well pays the bill in dollars. No sign-in needed.</p>
      {well.payees.length === 0 ? (
        <p className="empty">No payees yet. Add one for each bill you want to pay.</p>
      ) : (
        <div className="group bw-payees">
          {well.payees.map((p) => (
            <div className="cell bw-payee" key={p.id}>
              <button className="bw-payee-open grow" onClick={() => go({ kind: "payee", id: p.id })}>
                <span className="bw-payee-name">{p.name}</span>
                <span className="row-sub one-line">{payeeSub(p)}</span>
                {p.standing === "confirmed" ? <span className="row-sub num">{short(p.address)}</span> : <span className={`bw-flag ${p.standing}`}>{p.standing === "changed" ? "Address changed" : "Check address first"}</span>}
              </button>
              <button className="btn small primary bw-pay" aria-label={`Pay ${p.name}`} onClick={() => go({ kind: "pay", id: p.id })}>
                Pay
              </button>
            </div>
          ))}
        </div>
      )}
      <button className="btn block" onClick={() => go({ kind: "add" })}>
        <Icon name="plus" size={16} stroke={2.4} />
        Add a payee
      </button>
      <p className="fr-note bw-foot">
        The bill gets a little less than you send.{" "}
        <button className="text-button bw-inline" onClick={() => go({ kind: "why", back: { kind: "list" } })}>
          Why?
        </button>
      </p>
    </Sheet>
  );
}

function AddPayee({ go }: { go: (v: BillView) => void }) {
  const { setWell } = useTrade();
  const notify = useWallet((s) => s.notify);
  const [address, setAddress] = useState("");
  const [name, setName] = useState("");
  const [biller, setBiller] = useState("");
  const [busy, run] = useBusy();
  const ready = address.length >= 26 && name.trim() !== "";
  const save = () =>
    run(async () => {
      setWell(await (await api()).bitcoinwellPayeeAdd(name, biller, address));
      notify("ok", `${name.trim()} added`);
      go({ kind: "list" });
    });
  return (
    <Sheet
      title="Add a payee"
      left={
        <button className="text-button" onClick={() => go({ kind: "list" })}>
          Pay bills
        </button>
      }
      right={<></>}
    >
      <ol className="bw-steps3">
        <Step n={1} state="on" title="Add the payee in Bitcoin Well">
          <p className="bw-step-sub">Choose the biller and enter your account number there. Bitcoin Well gives that payee its own bitcoin address.</p>
          <OpenWell />
        </Step>
        <Step n={2} state="on" title="Bring its address here">
          <AddressEntry label="The payee's address" value={address} onChange={setAddress} />
        </Step>
        <Step n={3} state={address.length >= 26 ? "on" : "off"} title="Name it" last>
          {address.length >= 26 && (
            <>
              <div className="group">
                <label className="cell">
                  <span className="visually-hidden">Name</span>
                  <input value={name} maxLength={40} placeholder="Name: Power, Phone, Credit card…" onChange={(e) => setName(e.target.value)} autoComplete="off" />
                </label>
                <label className="cell">
                  <span className="visually-hidden">Biller (optional)</span>
                  <input value={biller} maxLength={40} placeholder="Biller (optional)" onChange={(e) => setBiller(e.target.value)} autoComplete="off" />
                </label>
              </div>
              <button className="btn primary block bw-step-main" disabled={busy || !ready} onClick={save}>
                Save payee
              </button>
            </>
          )}
        </Step>
      </ol>
      <p className="fr-note bw-foot">Syncs to your linked devices. Your Bitcoin Well account isn't touched.</p>
    </Sheet>
  );
}

/** How much, and from where. Then the wallet's normal review, with the address shown in full. */
function PayBill({ payee, go }: { payee: WellSaved; go: (v: BillView) => void }) {
  const { accounts, layout, price, currency, open } = useWallet();
  const prices = useWallet((s) => s.prices);
  const [amount, setAmount] = useState<number | null>(null);
  const payers = useMemo(() => activeAccounts(accounts, layout).filter((a) => a.pays.includes("bitcoinAddress")), [accounts, layout]);
  const [from, setFrom] = useState<string | null>(null);
  const payer = payers.find((a) => a.id === from) ?? payers.find((a) => a.rail === "spark") ?? payers[0] ?? null;
  const [busy, run] = useBusy();
  const cents = amount && price ? Math.round((amount / 1e8) * price * 100) : null;
  const over = !!payer && !!amount && amount > held(payer);

  const next = () =>
    run(async () => {
      if (!amount || !payer) return;
      // The address comes from the wallet's own check of what this phone confirmed, at this moment.
      const a = await api();
      const address = await a.bitcoinwellPayTarget(payee.id);
      // The payment is noted in every currency the wallet has a price for,
      // and in the bill's own (CAD), so its history can show any of them.
      const rates: Record<string, number> = {};
      for (const [c, p] of Object.entries(prices)) if (p) rates[c] = p;
      if (price) rates[currency] = price;
      if (!rates[BILL_CURRENCY]) {
        const cad = await a.btcPrice(BILL_CURRENCY).catch(() => null);
        if (cad) rates[BILL_CURRENCY] = cad;
      }
      open({ name: "pay", prefill: `bitcoin:${address}?amount=${(amount / 1e8).toFixed(8)}`, from: payer.id, bill: { payee: payee.id, name: payee.name, sats: amount, fiatCents: cents, currency, rates } });
    });

  return (
    <Sheet
      title={`Pay ${payee.name}`}
      left={
        <button className="text-button" onClick={() => go({ kind: "list" })}>
          Pay bills
        </button>
      }
      right={<></>}
    >
      <p className="bw-paying num">
        {payee.biller ? `${payee.biller} · ` : ""}
        {short(payee.address)}
      </p>
      <AmountInput value={amount} onChange={setAmount} autoFocus max={payer ? held(payer) : undefined} />
      {payers.length === 0 ? (
        <p className="field-error">No account here can pay a bitcoin address.</p>
      ) : (
        <label className="bw-select bw-from">
          <span className="bw-address-label">From</span>
          <select value={payer?.id ?? ""} onChange={(e) => setFrom(e.target.value)}>
            {payers.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name} · {formatSats(held(a))} sats
              </option>
            ))}
          </select>
        </label>
      )}
      {over && <p className="field-error">{payer.name} has {formatSats(held(payer))} sats.</p>}
      <p className="bw-less">
        The bill gets a little less than {cents !== null ? fiatText(cents, currency) : "you send"}. Allow 3 business days to reach the biller.{" "}
        <button className="text-button bw-inline" onClick={() => go({ kind: "why", back: { kind: "pay", id: payee.id } })}>
          Why?
        </button>
      </p>
      <button className="btn primary block" disabled={busy || !amount || !payer || over} onClick={next}>
        Continue
      </button>
    </Sheet>
  );
}

/** One payment this phone sent: its line, and on a tap where it came from, its fee and its transaction id. */
/** Every Bitcoin Well bill is a Canadian one, so that is the currency its history starts in. */
const BILL_CURRENCY = "CAD";
const UNIT_KEY = "sw.well.unit";

/** The currency a payee's history is shown in: CAD until the person taps to another, then remembered on this device. */
function useBillUnit(): [string, string[], () => void] {
  const currencies = useWallet((s) => s.currencies);
  const list = useMemo(() => [BILL_CURRENCY, ...currencies.filter((c) => c !== BILL_CURRENCY)], [currencies]);
  const [unit, setUnit] = useState(() => {
    try {
      return localStorage.getItem(UNIT_KEY) || BILL_CURRENCY;
    } catch {
      return BILL_CURRENCY;
    }
  });
  const shown = list.includes(unit) ? unit : BILL_CURRENCY;
  const next = () => {
    const to = list[(list.indexOf(shown) + 1) % list.length];
    setUnit(to);
    try {
      localStorage.setItem(UNIT_KEY, to);
    } catch {
      // Not kept this time: it still switches.
    }
  };
  return [shown, list, next];
}

/** A payment's figure in a currency: as recorded when sent, or looked up since ("about"). Null: not known. */
function figure(h: WellBillPayment, unit: string): { cents: number; about: boolean } | null {
  const recorded = h.fiat?.[unit] ?? (h.currency === unit ? h.fiatCents : null);
  if (recorded !== null && recorded !== undefined) return { cents: recorded, about: false };
  const about = h.fiatAbout?.[unit];
  return about !== undefined ? { cents: about, about: true } : null;
}

// Past prices are asked for one at a time, and each line and currency once.
let priceQueue: Promise<unknown> = Promise.resolve();
const priceAsked = new Set<string>();

function Sent({ h, unit, canSwitch, onSwitch, onPriced }: { h: WellBillPayment; unit: string; canSwitch: boolean; onSwitch: () => void; onPriced: (all: WellBillPayment[]) => void }) {
  const notify = useWallet((s) => s.notify);
  const [open, setOpen] = useState(false);
  const [found, setFound] = useState<{ status: string; fee: number | null; txid: string | null } | null>(null);
  const shown = figure(h, unit);
  const [looking, setLooking] = useState(false);
  useEffect(() => {
    // Not recorded in this currency: the price at that time, looked up once and kept.
    const key = `${h.payee}:${h.at}:${h.sats}:${unit}`;
    if (shown || priceAsked.has(key)) return;
    priceAsked.add(key);
    let alive = true;
    setLooking(true);
    priceQueue = priceQueue
      .then(async () => {
        const a = await api();
        const price = await a.btcPriceAt(unit, h.at).catch(() => null);
        if (price) onPriced(await a.bitcoinwellNotePrice(h.payee, h.at, h.sats, unit, Math.round((h.sats / 1e8) * price * 100)));
      })
      .catch(() => {})
      .finally(() => alive && setLooking(false));
    return () => {
      alive = false;
    };
  }, [unit, shown === null]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!open || found) return;
    let alive = true;
    (async () => {
      const a = await api();
      // The wallet's own record of the payment: by its id, or by its amount and time when the id wasn't known at once (a hardware signature).
      const all = await a.activity(200).catch(() => []);
      const p = all.find((x) => (h.payment ? x.id === h.payment : x.account === h.account && x.direction === "outgoing" && x.amountSat === h.sats && Math.abs(x.timestamp - h.at) < 1800));
      const id = p?.id ?? h.payment;
      let txid = id && TXID.test(id) ? id : null;
      if (!txid && id) txid = await a.paymentTxid(h.account, id).catch(() => null);
      if (alive) setFound({ status: p ? (p.status === "complete" ? "Confirmed" : p.status === "pending" ? "On its way" : "Failed") : "Sent", fee: p ? p.feeSat : null, txid });
    })();
    return () => {
      alive = false;
    };
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify("ok", "Transaction ID copied");
    } catch {
      notify("error", "Couldn't copy");
    }
  };
  const when = local(new Date(h.at * 1000));
  // The year only when it isn't this one: the row has the amount and the money figure to fit beside it.
  const date = when.toLocaleDateString(undefined, { month: "short", day: "numeric", ...(when.getFullYear() === local(new Date()).getFullYear() ? {} : { year: "numeric" }) });
  const money = shown ? `${shown.about ? "about " : ""}${fiatText(shown.cents, unit)} when sent` : looking ? `${unit}…` : `No ${unit} price kept`;
  return (
    <div className={`bw-sent ${open ? "open" : ""}`}>
      <div className="cell bw-sent-head">
        <button className="grow bw-why bw-sent-open" aria-expanded={open} aria-label={`${date}, ${formatSats(h.sats)} sats. ${open ? "Hide" : "Show"} details`} onClick={() => setOpen(!open)}>
          <span>{date}</span>
        </button>
        <span className="bw-sent-amount">
          <span className="value num">{formatSats(h.sats)} sats</span>
          {canSwitch ? (
            <button className="bw-fiat" onClick={onSwitch} aria-label={`${money}. Switch currency`}>
              {money}
              <Icon name="swap" size={12} />
            </button>
          ) : (
            <span className="bw-fiat plain">{money}</span>
          )}
        </span>
        <button className="bw-sent-chev" tabIndex={-1} aria-hidden onClick={() => setOpen(!open)}>
          <Icon name="chevron" size={16} />
        </button>
      </div>
      {open && (
        <div className="bw-sent-more">
          <div className="bw-sent-row">
            <span>Sent</span>
            <span>{when.toLocaleString(undefined, { month: "short", day: "numeric", year: "numeric", hour: "numeric", minute: "2-digit" })}</span>
          </div>
          <div className="bw-sent-row">
            <span>Status</span>
            <span>{found ? found.status : "…"}</span>
          </div>
          <div className="bw-sent-row">
            <span>From</span>
            <span>{h.accountName || "This wallet"}</span>
          </div>
          <div className="bw-sent-row">
            <span>Network fee</span>
            <span className="num">{found ? (found.fee !== null ? `${formatSats(found.fee)} sats` : "In the account's activity") : "…"}</span>
          </div>
          <div className="bw-sent-row">
            <span>Sent to</span>
            <span className="num">{short(h.address)}</span>
          </div>
          <p className="bw-address-label">Transaction ID</p>
          {found?.txid ? (
            <>
              <p className="bw-txid num">{found.txid}</p>
              <div className="bw-step-row">
                <button className="btn bw-step-btn" onClick={() => void copy(found.txid!)}>
                  <Icon name="copy" size={15} />
                  Copy ID
                </button>
                <button className="btn bw-step-btn" onClick={() => void openExplorer(found.txid!)}>
                  View on explorer
                  <Icon name="external" size={14} />
                </button>
              </div>
            </>
          ) : (
            <p className="bw-step-sub">{found ? `Not known yet. Look for this payment in ${h.accountName || "the account"}'s activity.` : "Looking it up…"}</p>
          )}
        </div>
      )}
    </div>
  );
}

function PayeePage({ payee, go }: { payee: WellSaved; go: (v: BillView) => void }) {
  const [history, setHistory] = useState<WellBillPayment[] | null>(null);
  const [unit, units, nextUnit] = useBillUnit();
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.bitcoinwellHistory(payee.id))
      .then((h) => alive && setHistory(h))
      .catch(() => alive && setHistory([]));
    return () => {
      alive = false;
    };
  }, [payee.id, payee.payments]);
  return (
    <Sheet
      title={payee.name}
      left={
        <button className="text-button" onClick={() => go({ kind: "list" })}>
          Pay bills
        </button>
      }
      right={
        <button className="text-button" onClick={() => go({ kind: "edit", id: payee.id })}>
          Edit
        </button>
      }
    >
      {payee.biller && <p className="bw-paying">{payee.biller}</p>}
      <Locked saved={payee} />
      <button className="btn primary block" onClick={() => go({ kind: "pay", id: payee.id })}>
        Pay this bill
      </button>
      <div className="hh-list-head">
        <span>Sent to this payee</span>
        <span>{history ? `${history.length} ${history.length === 1 ? "payment" : "payments"}` : ""}</span>
      </div>
      {history === null ? (
        <p className="empty">One moment…</p>
      ) : history.length === 0 ? (
        <p className="empty">Nothing sent from this phone yet.</p>
      ) : (
        <div className="group bw-history">
          {history.map((h) => (
            <Sent key={`${h.at}-${h.sats}`} h={h} unit={unit} canSwitch={units.length > 1} onSwitch={nextUnit} onPriced={setHistory} />
          ))}
        </div>
      )}
      {history !== null && history.length > 0 && units.length > 1 && <p className="group-note">Tap a money figure to switch currency. It is the wallet's own price when you sent, not what Bitcoin Well paid out.</p>}
      <p className="fr-note bw-foot">This is what left your wallet from this phone. Whether the bill was paid shows in your Bitcoin Well account. If something looks wrong, give them the transaction ID.</p>
    </Sheet>
  );
}

function EditPayee({ payee, go }: { payee: WellSaved; go: (v: BillView) => void }) {
  const { setWell } = useTrade();
  const notify = useWallet((s) => s.notify);
  const [name, setName] = useState(payee.name);
  const [biller, setBiller] = useState(payee.biller);
  const [busy, run] = useBusy();
  const back = () => go({ kind: "payee", id: payee.id });
  const save = () =>
    run(async () => {
      setWell(await (await api()).bitcoinwellPayeeEdit(payee.id, name, biller));
      notify("ok", "Saved");
      back();
    });
  const remove = () =>
    run(async () => {
      if (!(await confirmDialog(`Remove ${payee.name}? It goes from your linked devices too, and its payment list goes from this phone. The payments stay in your accounts' activity, and your Bitcoin Well account isn't touched.`, { ok: "Remove", danger: true }))) return;
      setWell(await (await api()).bitcoinwellPayeeRemove(payee.id));
      notify("ok", `${payee.name} removed`);
      go({ kind: "list" });
    });
  return (
    <Sheet
      title="Edit payee"
      left={
        <button className="text-button" onClick={back}>
          {payee.name}
        </button>
      }
      right={<></>}
    >
      <p className="group-label">Name</p>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Name</span>
          <input value={name} maxLength={40} onChange={(e) => setName(e.target.value)} autoComplete="off" />
        </label>
      </div>
      <p className="group-label">Biller (optional)</p>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Biller</span>
          <input value={biller} maxLength={40} onChange={(e) => setBiller(e.target.value)} autoComplete="off" />
        </label>
      </div>
      <p className="group-label">Address</p>
      <Locked saved={payee} />
      <p className="group-note">Locked so nothing can change it quietly. Bitcoin Well keeps one address per payee, so it should rarely need replacing.</p>
      <div className="bw-actions">
<button className="btn block" onClick={() => go({ kind: "replace", id: payee.id })}>
        Replace address
        <span className="bw-btn-sub">Asks for your passcode first</span>
      </button>
      <button className="btn primary block" disabled={busy || !name.trim() || (name === payee.name && biller === payee.biller)} onClick={save}>
        Save
      </button>
      <button className="btn block bw-remove" disabled={busy} onClick={remove}>
        Remove this payee
      </button>
</div>
      <p className="fr-note bw-foot">Changes sync to your linked devices.</p>
    </Sheet>
  );
}

/** Pay bills: the payees, adding one, paying one, one payee's history, and editing it. */
function Bills({ well, first }: { well: BitcoinWellView; first: BillView }) {
  const { setWell } = useTrade();
  const notify = useWallet((s) => s.notify);
  const [view, go] = useState<BillView>(first);
  if (view.kind === "list") return <Payees well={well} go={go} />;
  if (view.kind === "add") return <AddPayee go={go} />;
  if (view.kind === "why") return <Why onBack={() => go(view.back)} />;
  const payee = well.payees.find((p) => p.id === view.id);
  if (!payee) return <Payees well={well} go={go} />;
  if (view.kind === "replace") {
    return (
      <Replace
        saved={payee}
        name={payee.name}
        onCancel={() => go({ kind: "edit", id: payee.id })}
        onDone={(w) => {
          setWell(w);
          notify("ok", "Address replaced");
          go({ kind: "payee", id: payee.id });
        }}
      />
    );
  }
  // Nothing about a payee is paid or edited while its address isn't the one confirmed here.
  if (payee.standing !== "confirmed") return <AddressCheck saved={payee} what={view.kind === "pay" ? `Pay ${payee.name}` : payee.name} onCancel={() => go({ kind: "list" })} onResolved={setWell} />;
  if (view.kind === "pay") return <PayBill payee={payee} go={go} />;
  if (view.kind === "edit") return <EditPayee payee={payee} go={go} />;
  return <PayeePage payee={payee} go={go} />;
}

/**
 * Bitcoin Well. `buy`: the three steps (and the banking app picker).
 * `setup`: the sell address; `then: "sell"` carries on to the pay sheet once
 * it's saved (the tile's Sell button, the first time). `bills`, `pay` and
 * `payee`: paying bills.
 */
export function BitcoinWellSheet({ page, then, payee }: { page?: "buy" | "setup" | "bills" | "pay" | "payee"; then?: "sell"; payee?: string }) {
  const well = useTrade((s) => s.well);
  const loadWell = useTrade((s) => s.load);
  const close = useWallet((s) => s.close);
  const [picking, setPicking] = useState(false);
  // Read again each time: a linked device may have added or changed a payee.
  useEffect(() => {
    void loadWell().catch(() => {});
  }, [loadWell]);

  const waiting = (title: string) => (
    <Sheet
      title={title}
      left={
        <button className="text-button" onClick={close}>
          Close
        </button>
      }
      right={<></>}
    >
      <p className="empty">One moment…</p>
    </Sheet>
  );
  if (page === "setup") return well ? <SellPage well={well} then={then} /> : waiting("Sell");
  if (page === "bills" || page === "pay" || page === "payee") {
    if (!well) return waiting("Pay bills");
    return <Bills well={well} first={payee && page !== "bills" ? { kind: page, id: payee } : { kind: "list" }} />;
  }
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
