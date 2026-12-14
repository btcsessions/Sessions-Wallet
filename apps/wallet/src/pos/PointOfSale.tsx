import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { AccountInfo, Arrival, PosItem, ReceiveTarget } from "../api/types";
import { Icon } from "../components/Icon";
import { SuccessCheck } from "../components/SuccessCheck";
import { QR } from "../components/ui";
import { errorText, formatSats } from "../format";
import { ItemDialog, MAX_ITEMS } from "./ItemEditor";
import { colorHex, currencyDigits, itemTint, money, monogram, posCurrency, posRoutes, usePos } from "../state/pos";
import { useWallet } from "../state/store";
import { LeaveTill } from "./LeaveTill";

/**
 * The till: ring up items (or type an amount), check the order, show one QR
 * code, and see it paid. Nothing here shows a balance or opens the wallet;
 * leaving asks for the passcode or a fingerprint (`LeaveTill`).
 *
 * Items and Keypad share one bar at the bottom: the order on the left (it
 * slides up as a sheet over whichever of the two is showing) and Charge on
 * the right.
 */

/** How long a price in bitcoin holds before it's worked out again. */
const HOLD_SECS = 10 * 60;

type Line = { id: string; name: string; price: number; qty: number; custom?: boolean; tint: string };
type View = "sell" | "checkout" | "paid";
export type Paid = { via: "lightning" | "onchain"; account: AccountInfo; sats: number; expected: number; total: number; confirmed: boolean };
/** An amount on the keypad that isn't on the order yet. */
type Typed = { minor: number; note: string };

const NOTHING_TYPED: Typed = { minor: 0, note: "" };
const CUSTOM_TINT = "var(--label-2)";

const itemsText = (n: number) => (n === 1 ? "1 item" : `${n} items`);

/** What a sale is labelled in Activity: "Sale $25.00: 2 Coffee, Sourdough loaf". */
function saleLabel(lines: Line[], totalText: string): string {
  const parts = lines.filter((l) => l.qty > 0).map((l) => (l.qty > 1 ? `${l.qty} ${l.name}` : l.name));
  const full = `Sale ${totalText}${parts.length ? `: ${parts.join(", ")}` : ""}`;
  return full.length > 80 ? `${full.slice(0, 79)}…` : full;
}

export function PointOfSale() {
  const settings = usePos((s) => s.settings);
  const walletCurrency = useWallet((s) => s.currency);
  const accounts = useWallet((s) => s.accounts);
  const verified = useWallet((s) => s.synced.verified);
  const currency = posCurrency(settings, walletCurrency);
  const digits = currencyDigits(currency);
  const routes = posRoutes(settings, accounts, verified);
  const canTake = !!(routes.lightning || routes.onchain);
  const items = settings.items;

  const [view, setView] = useState<View>("sell");
  const [tab, setTab] = useState<"items" | "keypad">(items.length ? "items" : "keypad");
  const [qty, setQty] = useState<Record<string, number>>({});
  const [custom, setCustom] = useState<Line[]>([]);
  const [paid, setPaid] = useState<Paid | null>(null);
  const [leaving, setLeaving] = useState(false);
  /** The order sheet is up (over Items or Keypad, whichever was showing). */
  const [orderOpen, setOrderOpen] = useState(false);
  /** What's on the keypad and not yet on the order. */
  const [typed, setTyped] = useState<Typed>(NOTHING_TYPED);
  /** Goes up each time the keypad should start afresh. */
  const [padReset, setPadReset] = useState(0);
  /** The item being added (`"new"`) or changed, from the till itself. */
  const [editing, setEditing] = useState<PosItem | "new" | null>(null);

  // Items removed in settings drop out of the order.
  const lines: Line[] = useMemo(
    () => [
      ...items
        .map((i, n) => ({ id: i.id, name: i.name, price: i.price, qty: qty[i.id] ?? 0, tint: itemTint(i.color, n) }))
        .filter((l) => l.qty > 0),
      ...custom,
    ],
    [items, qty, custom],
  );
  const total = lines.reduce((n, l) => n + l.price * l.qty, 0);
  const count = lines.reduce((n, l) => n + l.qty, 0);
  const fmt = (minor: number) => money(minor, currency);
  // Only the keypad's own amount counts as typed, and only while it's showing.
  const pending = view === "sell" && tab === "keypad" ? typed.minor : 0;

  const add = (i: PosItem) => setQty((q) => ({ ...q, [i.id]: (q[i.id] ?? 0) + 1 }));
  /** Puts what's typed on the order, and clears the keypad. */
  const commitTyped = () => {
    if (pending <= 0) return;
    setCustom((c) => [...c, { id: `custom-${Date.now()}`, name: typed.note.trim() || "Custom amount", price: pending, qty: 1, custom: true, tint: CUSTOM_TINT }]);
    setTyped(NOTHING_TYPED);
    setPadReset((n) => n + 1);
  };
  const clear = () => {
    setQty({});
    setCustom([]);
  };
  const newSale = () => {
    clear();
    setTyped(NOTHING_TYPED);
    setPadReset((n) => n + 1);
    setPaid(null);
    setOrderOpen(false);
    setView("sell");
  };
  // An amount still typed goes on the order first, so what's charged (and
  // what the order shows) is always the whole of it.
  const charge = () => {
    commitTyped();
    setOrderOpen(false);
    setView("checkout");
  };
  const viewOrder = () => {
    commitTyped();
    setOrderOpen(true);
  };

  return (
    <main className="pos" data-view={view}>
      {view === "checkout" ? (
        <header className="pos-head pos-head-checkout">
          <button className="text-button with-icon pos-back" onClick={() => (setView("sell"), setOrderOpen(true))}>
            <Icon name="back" size={20} stroke={2.4} /> Edit order
          </button>
          <span className="pos-currency" aria-label={`Prices in ${currency}`}>
            {currency}
          </span>
        </header>
      ) : (
        <header className="pos-head">
          <span className="pos-mark" aria-hidden>
            <Icon name="lock" size={17} stroke={2.2} />
          </span>
          <h1 className="pos-title">Point of sale</h1>
          <span className="pos-currency" aria-label={`Prices in ${currency}`}>
            {currency}
          </span>
          <button className="icon-button" aria-label="Leave point of sale" onClick={() => setLeaving(true)}>
            <Icon name="close" size={20} stroke={2} />
          </button>
        </header>
      )}

      {view === "sell" && (
        <>
          <Sell
            items={items}
            qty={qty}
            tab={tab}
            setTab={setTab}
            onAdd={add}
            digits={digits}
            currency={currency}
            fmt={fmt}
            canTake={canTake}
            padReset={padReset}
            onTyped={setTyped}
            onAddTyped={commitTyped}
            onSettings={() => setLeaving(true)}
            onNewItem={() => setEditing("new")}
            onEditItem={setEditing}
          />
          <OrderBar count={count} total={total} pending={pending} tab={tab} fmt={fmt} canTake={canTake} onView={viewOrder} onCharge={charge} />
        </>
      )}
      {editing && <ItemDialog item={editing === "new" ? null : editing} currency={currency} onClose={() => setEditing(null)} />}

      {view === "sell" && orderOpen && (
        <OrderSheet
          lines={lines}
          fmt={fmt}
          total={total}
          count={count}
          canTake={canTake}
          onClose={() => setOrderOpen(false)}
          onKeypad={() => (setTab("keypad"), setOrderOpen(false))}
          onClear={() => (clear(), setOrderOpen(false))}
          onQty={(line, n) => {
            if (line.custom) setCustom((c) => (n > 0 ? c.map((x) => (x.id === line.id ? { ...x, qty: n } : x)) : c.filter((x) => x.id !== line.id)));
            else setQty((q) => ({ ...q, [line.id]: Math.max(0, n) }));
          }}
          onCharge={charge}
        />
      )}

      {view === "checkout" && total > 0 && (
        <Checkout
          total={total}
          count={count}
          currency={currency}
          label={saleLabel(lines, fmt(total))}
          lightning={routes.lightning}
          onchain={routes.onchain}
          onCancel={() => setView("sell")}
          onPaid={(p) => {
            usePos.getState().recordSale({ at: Date.now(), total, currency, sats: p.sats, via: p.via });
            setPaid(p);
            setView("paid");
          }}
        />
      )}

      {view === "paid" && paid && <PaidView paid={paid} fmt={fmt} onNext={newSale} />}

      {leaving && <LeaveTill onStay={() => setLeaving(false)} />}
    </main>
  );
}

function Sell({
  items,
  qty,
  tab,
  setTab,
  onAdd,
  digits,
  currency,
  fmt,
  canTake,
  padReset,
  onTyped,
  onAddTyped,
  onSettings,
  onNewItem,
  onEditItem,
}: {
  items: PosItem[];
  qty: Record<string, number>;
  tab: "items" | "keypad";
  setTab: (t: "items" | "keypad") => void;
  onAdd: (i: PosItem) => void;
  digits: number;
  currency: string;
  fmt: (minor: number) => string;
  canTake: boolean;
  padReset: number;
  onTyped: (t: Typed) => void;
  onAddTyped: () => void;
  onSettings: () => void;
  onNewItem: () => void;
  onEditItem: (i: PosItem) => void;
}) {
  // Holding an item changes it; a tap adds it to the order. The tap that
  // ends a hold is swallowed.
  const hold = useRef<{ timer: number; fired: boolean; x: number; y: number } | null>(null);
  const holdStart = (i: PosItem, e: React.PointerEvent) => {
    window.clearTimeout(hold.current?.timer);
    const h = { timer: 0, fired: false, x: e.clientX, y: e.clientY };
    h.timer = window.setTimeout(() => {
      h.fired = true;
      navigator.vibrate?.(12);
      onEditItem(i);
    }, 550);
    hold.current = h;
  };
  const holdMove = (e: React.PointerEvent) => {
    const h = hold.current;
    // A scroll is not a hold.
    if (h && !h.fired && Math.hypot(e.clientX - h.x, e.clientY - h.y) > 10) window.clearTimeout(h.timer);
  };
  const holdEnd = () => window.clearTimeout(hold.current?.timer);
  const tap = (i: PosItem) => {
    if (hold.current?.fired) return void (hold.current = null);
    onAdd(i);
  };

  return (
    <>
      <div className="segmented pos-tabs" role="radiogroup" aria-label="Ring up by">
        <button role="radio" aria-checked={tab === "items"} aria-pressed={tab === "items"} onClick={() => setTab("items")}>
          Items
        </button>
        <button role="radio" aria-checked={tab === "keypad"} aria-pressed={tab === "keypad"} onClick={() => setTab("keypad")}>
          Keypad
        </button>
      </div>

      {!canTake && (
        <p className="notice pos-notice">
          Choose where payments go first.{" "}
          <button className="text-button" onClick={onSettings}>
            Open settings
          </button>
        </p>
      )}

      {tab === "items" ? (
        items.length ? (
          <>
            <div className="pos-items">
              {items.map((i, n) => {
                const q = qty[i.id] ?? 0;
                return (
                  <button
                    key={i.id}
                    className={`pos-item${q ? " in" : ""}${colorHex(i.color) ? " tinted" : ""}`}
                    style={{ "--tint": itemTint(i.color, n) } as React.CSSProperties}
                    onClick={() => tap(i)}
                    onPointerDown={(e) => holdStart(i, e)}
                    onPointerMove={holdMove}
                    onPointerUp={holdEnd}
                    onPointerLeave={holdEnd}
                    onPointerCancel={holdEnd}
                    onContextMenu={(e) => e.preventDefault()}
                    aria-label={`Add ${i.name}, ${fmt(i.price)}${q ? `. ${q} in the order` : ""}`}
                  >
                    <span className="pos-mono" aria-hidden>
                      {monogram(i.name)}
                    </span>
                    <span className="pos-item-text">
                      <span className="pos-item-name">{i.name}</span>
                      <span className="pos-item-price num">{fmt(i.price)}</span>
                    </span>
                    {q > 0 && (
                      <span className="pos-qty num" aria-hidden>
                        {q}
                      </span>
                    )}
                  </button>
                );
              })}
              {items.length < MAX_ITEMS && (
                <button className="pos-item pos-item-add" onClick={onNewItem}>
                  <Icon name="plus" size={22} stroke={2.2} />
                  Add item
                </button>
              )}
            </div>
            <p className="pos-hold-hint">Hold an item to change it</p>
          </>
        ) : (
          <div className="pos-empty">
            <p>No items yet. Add what you sell often, or use the keypad for anything.</p>
            <button className="btn small primary" onClick={onNewItem}>
              <Icon name="plus" size={16} /> Add an item
            </button>
            <button className="btn small" onClick={() => setTab("keypad")}>
              Use the keypad
            </button>
          </div>
        )
      ) : (
        <AmountPad digits={digits} currency={currency} fmt={fmt} reset={padReset} onTyped={onTyped} onAdd={onAddTyped} />
      )}
    </>
  );
}

/**
 * Type a one-off amount (cents first, like a card terminal). The unit
 * under the number is a button: the till's currency, sats, then BTC. An
 * amount keyed in sats or BTC goes on the order at today's price in the
 * till's currency, so the order and the day's takings stay in one currency.
 *
 * What's typed is told to the till as it changes: Charge (in the bar below)
 * takes it along, and "Add … to order" puts it on the order to type another.
 */
function AmountPad({
  digits,
  currency,
  fmt,
  reset,
  onTyped,
  onAdd,
}: {
  digits: number;
  currency: string;
  fmt: (minor: number) => string;
  reset: number;
  onTyped: (t: Typed) => void;
  onAdd: () => void;
}) {
  // What was keyed: the currency's smallest unit, or sats.
  const [keyed, setKeyed] = useState(0);
  const [unit, setUnit] = useState<"fiat" | "sats" | "btc">("fiat");
  const [price, setPrice] = useState<number | null>(null);
  const [note, setNote] = useState("");
  const fail = useWallet((s) => s.fail);
  const MAX = unit === "fiat" ? 100_000_000 : 2_100_000_000;
  const press = (d: string) => setKeyed((m) => Math.min(MAX, m * (d === "00" ? 100 : 10) + (d === "00" ? 0 : Number(d))));
  // In the till's currency, whatever it was keyed in.
  const minor = unit === "fiat" ? keyed : price ? Math.round((keyed / 1e8) * price * 10 ** digits) : 0;

  useEffect(() => {
    onTyped({ minor, note });
  }, [minor, note]); // eslint-disable-line react-hooks/exhaustive-deps
  // Leaving the keypad leaves nothing typed behind.
  useEffect(() => () => onTyped(NOTHING_TYPED), []); // eslint-disable-line react-hooks/exhaustive-deps
  // The till took what was typed (added or charged): start afresh, same unit.
  const seen = useRef(reset);
  useEffect(() => {
    if (seen.current === reset) return;
    seen.current = reset;
    setKeyed(0);
    setNote("");
  }, [reset]);

  const cycle = async () => {
    const next = unit === "fiat" ? "sats" : unit === "sats" ? "btc" : "fiat";
    if (next !== "fiat" && !price) {
      try {
        const p = await (await api()).btcPrice(currency);
        if (!p) throw new Error("Couldn't get the bitcoin price. Check the connection and try again.");
        setPrice(p);
      } catch (e) {
        return fail(e);
      }
    }
    // Sats and BTC are the same number keyed; the currency starts afresh.
    if (next === "fiat" || unit === "fiat") setKeyed(0);
    setUnit(next);
  };
  const keys = ["1", "2", "3", "4", "5", "6", "7", "8", "9", digits || unit !== "fiat" ? "00" : "", "0"];
  const big = unit === "fiat" ? fmt(keyed) : unit === "sats" ? formatSats(keyed) : (keyed / 1e8).toFixed(8);
  return (
    <>
      <div className="pos-amount">
        <div className="pos-amount-big num" aria-live="polite" style={unit === "btc" ? { fontSize: "clamp(40px, 13vw, 56px)" } : undefined}>
          {big}
        </div>
        <button type="button" className="pos-unit" onClick={() => void cycle()} aria-label={`Keying in ${unit === "fiat" ? currency : unit === "sats" ? "sats" : "BTC"}. Tap to change unit.`}>
          {unit === "fiat" ? currency : unit === "sats" ? "sats" : "BTC"}
          <Icon name="swap" size={14} stroke={2.2} />
        </button>
        {unit !== "fiat" && <div className="row-sub num">{keyed ? `${fmt(minor)} at today's rate` : `Goes on the order in ${currency}`}</div>}
      </div>
      <label className="pos-note">
        <Icon name="tag" size={18} />
        <span className="visually-hidden">What it's for</span>
        <input value={note} maxLength={40} placeholder="What's it for? (optional)" onChange={(e) => setNote(e.target.value)} />
      </label>
      <div className="pos-keys">
        {keys.map((k, i) =>
          k ? (
            <button key={i} className="num" onClick={() => press(k)}>
              {k}
            </button>
          ) : (
            <span key={i} />
          ),
        )}
        <button aria-label="Delete" onClick={() => setKeyed((m) => Math.floor(m / 10))}>
          <Icon name="back" size={22} />
        </button>
      </div>
      <button className="btn block pos-outline pos-add-typed" disabled={!minor} onClick={onAdd}>
        <Icon name="plus" size={18} stroke={2.2} />
        {minor ? `Add ${fmt(minor)} to order` : "Add to order"}
      </button>
    </>
  );
}

/**
 * The bar under Items and Keypad: the order on the left, Charge on the
 * right. It's always there, so nothing jumps when the first item goes on.
 */
function OrderBar({
  count,
  total,
  pending,
  tab,
  fmt,
  canTake,
  onView,
  onCharge,
}: {
  count: number;
  total: number;
  /** Typed on the keypad, not on the order yet. */
  pending: number;
  tab: "items" | "keypad";
  fmt: (minor: number) => string;
  canTake: boolean;
  onView: () => void;
  onCharge: () => void;
}) {
  const empty = count === 0 && pending === 0;
  const sub = empty
    ? tab === "items"
      ? "Tap an item to add it"
      : "Type an amount"
    : pending
      ? count
        ? `${fmt(total)} + ${fmt(pending)} typed`
        : `+ ${fmt(pending)} typed`
      : `${itemsText(count)} · ${fmt(total)}`;
  const due = total + pending;
  return (
    <div className="pos-bar">
      <div className="pos-bar-inner">
        <button className="pos-bar-view" disabled={empty} onClick={onView} aria-label={empty ? "No items in the order yet" : `View the order: ${sub}`}>
          <span className="pos-bar-bag" aria-hidden>
            <Icon name="bag" size={20} />
            {count > 0 && <span className="pos-bar-badge num">{count}</span>}
          </span>
          <span className="pos-bar-text">
            <span className="pos-bar-title">{empty ? "No items yet" : "View order"}</span>
            <span className="pos-bar-sub num">{sub}</span>
          </span>
          {!empty && (
            <span className="pos-bar-up" aria-hidden>
              <Icon name="chevron" size={16} stroke={2.4} />
            </span>
          )}
        </button>
        <button className="pos-bar-charge" disabled={!due || !canTake} onClick={onCharge}>
          <span>Charge</span>
          <span className="pos-bar-amount num">{fmt(due)}</span>
        </button>
      </div>
    </div>
  );
}

/** The order, slid up over Items or Keypad. Closing it leaves that screen as it was. */
function OrderSheet({
  lines,
  fmt,
  total,
  count,
  canTake,
  onClose,
  onKeypad,
  onClear,
  onQty,
  onCharge,
}: {
  lines: Line[];
  fmt: (minor: number) => string;
  total: number;
  count: number;
  canTake: boolean;
  onClose: () => void;
  onKeypad: () => void;
  onClear: () => void;
  onQty: (line: Line, n: number) => void;
  onCharge: () => void;
}) {
  return (
    <>
      <div className="sheet-scrim pos-sheet-scrim" onClick={onClose} />
      <div className="sheet pos-sheet pos-order-sheet" role="dialog" aria-modal="true" aria-label="Order">
        <div className="sheet-grabber" />
        <div className="sheet-body">
          <div className="pos-order-head">
            <h2 className="pos-leave-title">Order</h2>
            <span className="pos-order-count">{itemsText(count)}</span>
            {count > 0 && (
              <button className="text-button pos-order-clear" onClick={onClear}>
                Clear order
              </button>
            )}
          </div>
          {lines.length > 0 ? (
            <div className="pos-order-lines">
              {lines.map((l) => (
                <div className="pos-order-line" key={l.id}>
                  <span className="pos-mono" style={{ "--tint": l.tint } as React.CSSProperties} aria-hidden>
                    {l.custom ? <Icon name="tag" size={16} /> : monogram(l.name)}
                  </span>
                  <span className="pos-order-name">
                    <span className="row-title">{l.name}</span>
                    <span className="row-sub num">{l.custom ? (l.name === "Custom amount" ? fmt(l.price) : "Custom amount") : `${fmt(l.price)} each`}</span>
                  </span>
                  <span className="pos-stepper">
                    <button aria-label={`One less ${l.name}`} onClick={() => onQty(l, l.qty - 1)}>
                      <Icon name="minus" size={16} stroke={2.4} />
                    </button>
                    <span className="num">{l.qty}</span>
                    <button aria-label={`One more ${l.name}`} onClick={() => onQty(l, l.qty + 1)}>
                      <Icon name="plus" size={16} stroke={2.4} />
                    </button>
                  </span>
                  <span className="num pos-line-total">{fmt(l.price * l.qty)}</span>
                </div>
              ))}
            </div>
          ) : (
            <p className="pos-order-empty">Nothing on the order.</p>
          )}
          <button className="pos-order-custom" onClick={onKeypad}>
            <Icon name="plus" size={18} stroke={2.2} />
            Add a custom amount
          </button>
          <div className="pos-order-total">
            <span className="pos-field-label">Total</span>
            <span className="pos-order-sum num">{fmt(total)}</span>
          </div>
          <div className="pos-sheet-actions">
            <button className="btn pos-outline" onClick={onClose}>
              Keep adding
            </button>
            <button className="btn primary" disabled={!total || !canTake} onClick={onCharge}>
              Charge {fmt(total)}
            </button>
          </div>
        </div>
      </div>
    </>
  );
}

type Mode = "both" | "lightning" | "onchain";

/** Bitcoin to show in a URI: no trailing zeros. */
function btc(sats: number): string {
  return (sats / 1e8).toFixed(8).replace(/\.?0+$/, "");
}

/** Show the QR, watch for the payment, say when it's in. */
function Checkout({
  total,
  count,
  currency,
  label,
  lightning,
  onchain,
  onCancel,
  onPaid,
}: {
  total: number;
  count: number;
  currency: string;
  label: string;
  lightning: AccountInfo | null;
  onchain: AccountInfo | null;
  onCancel: () => void;
  onPaid: (p: Paid) => void;
}) {
  const [startedAt] = useState(() => Math.floor(Date.now() / 1000) - 5);
  const [sats, setSats] = useState<number | null>(null);
  const [ln, setLn] = useState<ReceiveTarget | null>(null);
  const [chain, setChain] = useState<ReceiveTarget | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [holdUntil, setHoldUntil] = useState(0);
  const [now, setNow] = useState(() => Date.now() / 1000);
  const [mode, setMode] = useState<Mode>(lightning && onchain ? "both" : lightning ? "lightning" : "onchain");
  const [attempt, setAttempt] = useState(0);
  // Every amount asked for during this sale: an older QR paid late still counts.
  const issued = useRef(new Set<number>());
  const done = useRef(false);
  const activity = useWallet((s) => s.activity);

  // Work out the price in bitcoin and make the requests.
  useEffect(() => {
    let alive = true;
    setError(null);
    setLn(null);
    setChain(null);
    setSats(null);
    void (async () => {
      try {
        const a = await api();
        const price = await a.btcPrice(currency);
        if (!price) throw new Error("Couldn't get the bitcoin price. Check the connection and try again.");
        const want = Math.round((total / 10 ** currencyDigits(currency) / price) * 1e8);
        if (want < 1) throw new Error("That's too small an amount to charge.");
        const [l, c] = await Promise.allSettled([
          lightning ? a.receive(lightning.id, "bolt11", want, null) : Promise.resolve(null),
          onchain ? a.receive(onchain.id, "bitcoinAddress", want, label) : Promise.resolve(null),
        ]);
        if (!alive) return;
        const lt = l.status === "fulfilled" ? l.value : null;
        const ct = c.status === "fulfilled" ? c.value : null;
        if (!lt && !ct) throw (l.status === "rejected" ? l.reason : c.status === "rejected" ? c.reason : new Error("Couldn't make a payment request"));
        issued.current.add(want);
        setSats(want);
        setLn(lt);
        setChain(ct);
        setMode((m) => (m === "both" && lt && ct ? "both" : m === "onchain" && ct ? "onchain" : m === "lightning" && lt ? "lightning" : lt && ct ? "both" : lt ? "lightning" : "onchain"));
        const lnEnd = lt?.expiresAt ? lt.expiresAt - 30 : Infinity;
        setHoldUntil(Math.min(Date.now() / 1000 + HOLD_SECS, lnEnd));
        const addr = ct ? (ct.watchId ?? ct.request.replace(/^bitcoin:/i, "").split("?")[0]) : null;
        if (addr) void a.watchAddress(onchain!.id, addr).catch(() => {});
      } catch (e) {
        if (alive) setError(errorText(e));
      }
    })();
    return () => {
      alive = false;
    };
  }, [attempt]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(t);
  }, []);
  const left = Math.max(0, Math.floor(holdUntil - now));
  const expired = !!sats && left === 0;

  // The address itself (the request may be a full `bitcoin:` link).
  const address = chain ? (chain.watchId ?? chain.request.replace(/^bitcoin:/i, "").split("?")[0]) : null;

  // A Lightning payment of one of this sale's amounts. A few percent under
  // is allowed: some accounts take their receive fee out of what arrives.
  const lnMatch = (got: number) => [...issued.current].some((want) => got <= want && got >= Math.floor(want * 0.97));

  const finish = (via: "lightning" | "onchain", account: AccountInfo, got: number, paymentId: string | null, confirmed: boolean) => {
    if (done.current) return;
    done.current = true;
    if (paymentId) void api().then((a) => a.setLabel(account.id, "tx", paymentId, label)).catch(() => {});
    // Lightning's amount is exact by design (any shortfall is the account's own fee).
    onPaid({ via, account, sats: got, expected: via === "lightning" ? got : (sats ?? got), total, confirmed });
  };

  // Pushed the moment the wallet sees it.
  useEffect(() => {
    if (!sats) return;
    let off: (() => void) | undefined;
    let alive = true;
    void api()
      .then((a) =>
        a.onPayment((e: Arrival) => {
          if (lightning && e.account === lightning.id && !e.onchain && lnMatch(e.amountSat)) finish("lightning", lightning, e.amountSat, e.id, true);
          else if (onchain && e.account === onchain.id && e.onchain && (e.kind === "incoming" || e.kind === "received")) finish("onchain", onchain, e.amountSat, e.id, e.kind === "received");
        }),
      )
      .then((f) => (alive ? (off = f) : f()));
    return () => {
      alive = false;
      off?.();
    };
  }, [sats]); // eslint-disable-line react-hooks/exhaustive-deps

  // Or found in the activity list after a check.
  useEffect(() => {
    if (!sats || done.current) return;
    const hit = activity.find(
      (p) =>
        p.direction === "incoming" &&
        p.timestamp >= startedAt &&
        ((lightning && p.account === lightning.id && p.method !== "bitcoinAddress" && lnMatch(p.amountSat)) || (onchain && p.account === onchain.id)),
    );
    if (!hit) return;
    if (onchain && hit.account === onchain.id) finish("onchain", onchain, hit.amountSat, hit.id, hit.status === "complete");
    else if (lightning) finish("lightning", lightning, hit.amountSat, hit.id, true);
  }, [activity, sats]); // eslint-disable-line react-hooks/exhaustive-deps

  // Look for it: the on-chain address every 2 seconds (one cheap request),
  // Lightning every 4 (it's also pushed the moment it lands).
  useEffect(() => {
    if (!sats) return;
    let alive = true;
    let busy = false;
    let tick = 0;
    const t = setInterval(async () => {
      if (busy || done.current) return;
      busy = true;
      tick += 1;
      try {
        const a = await api();
        let changed = false;
        if (onchain && address) {
          changed = await a.checkIncoming(onchain.id, address);
          if (!changed && tick % 15 === 0) await a.syncAccount(onchain.id);
        }
        if (lightning && ln && tick % 2 === 0) {
          if (lightning.rail === "ecash" && ln.watchId) changed = (await a.checkIncoming(lightning.id, ln.watchId)) || changed;
          else {
            await a.syncAccount(lightning.id);
            changed = true;
          }
        }
        if (alive && (changed || tick % 15 === 0)) await useWallet.getState().refresh();
      } catch {
        /* the next tick tries again */
      } finally {
        busy = false;
      }
    }, 2000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [sats, ln, address]); // eslint-disable-line react-hooks/exhaustive-deps

  const qr = useMemo(() => {
    if (!sats) return null;
    const bolt = ln?.request.replace(/^lightning:/i, "");
    if (mode === "both" && bolt && address) return `bitcoin:${address.toUpperCase()}?amount=${btc(sats)}&lightning=${bolt.toUpperCase()}`;
    if (mode === "lightning" && bolt) return `LIGHTNING:${bolt.toUpperCase()}`;
    if (mode === "onchain" && address) return `bitcoin:${address.toUpperCase()}?amount=${btc(sats)}`;
    return null;
  }, [sats, ln, address, mode]);

  const modes: { id: Mode; label: string }[] = [
    ...(ln && chain ? [{ id: "both" as Mode, label: "Both" }] : []),
    ...(ln ? [{ id: "lightning" as Mode, label: "Lightning" }] : []),
    ...(chain ? [{ id: "onchain" as Mode, label: "On-chain" }] : []),
  ];

  return (
    <>
      <div className="pos-total pos-checkout-total">
        <span className="pos-field-label">
          {itemsText(count)} · Total
        </span>
        <span className="pos-amount-big num">{money(total, currency)}</span>
        <span className="row-sub num">{sats ? `${formatSats(sats)} sats` : " "}</span>
      </div>
      {modes.length > 1 && (
        <div className="segmented pos-tabs" role="radiogroup" aria-label="Pay with">
          {modes.map((m) => (
            <button key={m.id} role="radio" aria-checked={mode === m.id} aria-pressed={mode === m.id} onClick={() => setMode(m.id)}>
              {m.label}
            </button>
          ))}
        </div>
      )}
      {error ? (
        <div className="pos-empty">
          <p role="alert">{error}</p>
          <button className="btn small" onClick={() => setAttempt((n) => n + 1)}>
            Try again
          </button>
        </div>
      ) : expired ? (
        <div className="pos-empty">
          <p>The bitcoin price for this sale has run out.</p>
          <button className="btn small primary" onClick={() => setAttempt((n) => n + 1)}>
            Update the price
          </button>
        </div>
      ) : qr ? (
        <>
          <div className="qr-wrap pos-qr">
            <QR value={qr} />
          </div>
          <p className="group-note pos-hint">{mode === "lightning" ? "Scan with a Lightning wallet" : mode === "onchain" ? "Scan with any bitcoin wallet. On-chain" : "Scan with any bitcoin wallet"}</p>
        </>
      ) : (
        <p className="empty">Getting the price…</p>
      )}
      <div className="pos-foot">
        {qr && !expired && (
          <p className="pos-waiting" role="status">
            <span className="pos-dot" aria-hidden />
            Waiting for payment
            <span className="row-sub num">
              · price held {Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}
            </span>
          </p>
        )}
        <button className="btn block" onClick={onCancel}>
          Cancel sale
        </button>
      </div>
    </>
  );
}

function PaidView({ paid, fmt, onNext }: { paid: Paid; fmt: (minor: number) => string; onNext: () => void }) {
  const short = paid.sats < Math.floor(paid.expected * 0.99) ? paid.expected - paid.sats : 0;
  return (
    <>
      <div className="pos-paid">
        <SuccessCheck size={112} pending={short > 0} />
        <h2 className="pos-paid-title">{short ? "Paid less" : "Paid"}</h2>
        <span className="pos-amount-mid num">{fmt(paid.total)}</span>
      </div>
      {short > 0 && (
        <p className="notice" role="alert">
          {formatSats(paid.sats)} of {formatSats(paid.expected)} sats arrived: {formatSats(short)} short.
        </p>
      )}
      <div className="group">
        <div className="cell">
          <span className="grow">Paid with</span>
          <span className="value">{paid.via === "lightning" ? "Lightning" : "On-chain"}</span>
        </div>
        <div className="cell">
          <span className="grow">Went to</span>
          <span className="value">{paid.account.name}</span>
        </div>
        <div className="cell">
          <span className="grow">Status</span>
          <span className={`value ${paid.confirmed ? "pos-ok" : "pos-wait"}`}>{paid.via === "lightning" ? "Settled" : paid.confirmed ? "Confirmed" : "Seen · confirming"}</span>
        </div>
      </div>
      {paid.via === "onchain" && !paid.confirmed && <p className="group-note" style={{ textAlign: "center" }}>It confirms in about 10 to 60 minutes. You'll see it in Activity.</p>}
      <div className="pos-foot">
        <button className="btn primary block pos-charge" onClick={onNext}>
          New sale
        </button>
      </div>
    </>
  );
}
