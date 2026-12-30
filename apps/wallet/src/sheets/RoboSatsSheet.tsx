import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { RoboChat, RoboOffer, RoboOffers, RoboOfferForm, RoboQuote, RoboTor, RoboTrade } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { SwitchCell } from "../components/settingsUi";
import { Sheet, useBusy, useSecureScreen } from "../components/ui";
import { local } from "../clock";
import { errorText, formatSats, held } from "../format";
import { premiumText } from "../modules/HodlHodlModule";
import { RobotArt } from "../modules/RoboSatsModule";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";

type View =
  | { kind: "offers"; selling: boolean }
  | { kind: "offer"; offer: RoboOffer; selling: boolean }
  | { kind: "post"; selling: boolean }
  | { kind: "trade"; key: string; back?: "bond" | "escrow" }
  | { kind: "chat"; key: string }
  | { kind: "held"; key: string }
  | { kind: "trades" };

/** RoboSats' currencies (its own list and order). */
const CURRENCIES =
  "USD EUR JPY GBP AUD CAD CHF CNY HKD NZD SEK KRW SGD NOK MXN BYN RUB ZAR TRY BRL CLP CZK DKK HRK HUF INR ISK PLN RON ARS VES COP PEN UYU PYG BOB IDR ANG CRC CUP DOP GHS GTQ ILS JMD KES KZT MYR NAD NGN AZN PAB PHP PKR QAR SAR THB TTD VND XOF TWD TZS XAF UAH EGP LKR MAD AED TND ETB GEL UGX RSD IRT BDT ALL DZD UZS".split(
    " ",
  );
/** A trade on screen asks again this often; the wallet itself asks the coordinator no more than every few seconds. */
const TRADE_EVERY = 8000;
/** Right after the person does something: the wallet itself asks a coordinator no more than every 2 seconds, and only for a short while. */
const TRADE_QUICK = 2000;
const CHAT_EVERY = 15_000;
/** Background checks that may be missed before anything is said, and before it is said more plainly. One missed check over Tor is ordinary. */
const QUIET_MISSES = 3;
const LOUD_MISSES = 8;
/** Give Tor this long before saying it didn't get through. */
const TOR_PATIENCE = 120_000;

// A trade's status, as coordinators number them.
const S = { bond: 0, up: 1, paused: 2, taking: 3, cancelled: 4, expired: 5, both: 6, escrow: 7, invoice: 8, chat: 9, sent: 10, dispute: 11, called: 12, paying: 13, done: 14, failed: 15, judged: 16, makerLost: 17, takerLost: 18 };

function money(amount: number, currency: string, digits = 2): string {
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency, minimumFractionDigits: digits, maximumFractionDigits: digits }).format(amount);
  } catch {
    return `${amount.toFixed(digits)} ${currency}`;
  }
}

function currencyName(code: string): string {
  try {
    return new Intl.DisplayNames(undefined, { type: "currency" }).of(code) ?? code;
  } catch {
    return code;
  }
}

function clock(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}

/** "11 h 42 min", "42 min". */
function span(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (h > 0 && m === 0) return h === 1 ? "1 hour" : `${h} hours`;
  return h > 0 ? `${h} h ${m} min` : `${Math.max(1, m)} min`;
}

/** Seconds until a time the coordinator gave (null when it gave none). */
function useLeft(iso: string | undefined): number | null {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const at = iso ? Date.parse(iso) : NaN;
  return Number.isNaN(at) ? null : Math.max(0, Math.floor((at - Date.now()) / 1000));
}

async function copy(text: string, what: string) {
  const { notify } = useWallet.getState();
  try {
    await navigator.clipboard.writeText(text);
    notify("ok", `${what} copied`);
  } catch {
    notify("error", "Couldn't copy");
  }
}

function Avatar({ nick, size = 44 }: { nick: string; size?: number }) {
  const tones = ["a", "b", "c", "d", "e"];
  let sum = 0;
  for (const ch of nick) sum += ch.charCodeAt(0);
  return (
    <span className={`hh-avatar ${tones[sum % tones.length]}`} style={{ width: size, height: size, fontSize: Math.round(size * 0.5) }} aria-hidden>
      {(nick[0] ?? "?").toUpperCase()}
    </span>
  );
}

function Private() {
  return (
    <span className="rs-private">
      <Icon name="shield" size={12} stroke={2.4} />
      Private
    </span>
  );
}

/** Sats for an amount of money at an offer's price. */
const satsFor = (fiat: number, price: number) => (price > 0 ? Math.round((fiat / price) * 1e8) : 0);

// ── connecting privately ────────────────────────────────────────────────────

/**
 * Everything that talks to RoboSats sits inside this: Tor is started for
 * RoboSats alone, the steps are shown while it connects, and if it can't,
 * the person is told in plain words instead of being shown an empty list.
 */
function Connected({ children, what }: { children: React.ReactNode; what: string }) {
  const close = useWallet((s) => s.close);
  const robo = useTrade((s) => s.robo);
  const [tor, setTor] = useState<RoboTor | null>(null);
  const [since, setSince] = useState(Date.now());
  const [, tick] = useState(0);
  const [code, setCode] = useState<string | null>(null);
  const [busy, run] = useBusy();
  useSecureScreen(code !== null);

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async (first: boolean) => {
      try {
        const a = await api();
        const t = first ? await a.roboConnect() : await a.roboTor();
        if (!alive) return;
        setTor(t);
        if (t.state === "starting" || t.state === "off") timer = setTimeout(() => void look(t.state === "off"), 1000);
      } catch (e) {
        if (alive) setTor({ state: "failed", progress: 0, error: errorText(e) });
      }
    };
    void look(true);
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => {
      alive = false;
      clearTimeout(timer);
      clearInterval(t);
    };
  }, [since]);

  if (tor?.state === "ready") return <>{children}</>;

  const waited = Date.now() - since;
  const failed = tor?.state === "failed" || waited > TOR_PATIENCE;
  const openTrade = robo?.trades.find((t) => t.open);

  if (failed) {
    return (
      <Sheet
        title="RoboSats"
        right={
          <button className="text-button" onClick={close}>
            Done
          </button>
        }
      >
        <div className="rs-hero">
          <span className="rs-hero-mark bad" aria-hidden>
            <Icon name="shield" size={40} />
          </span>
          <h2>Couldn't connect privately</h2>
          <p>RoboSats only works over Tor, and Tor didn't get through on this network. Nothing was sent and your sats haven't moved.</p>
        </div>
        <div className="group-label">Things to try</div>
        <div className="group">
          {["Switch between Wi-Fi and mobile data", "Turn off a VPN if one is running", "Some work and school networks block Tor"].map((line) => (
            <div className="cell" key={line}>
              <span className="grow">{line}</span>
            </div>
          ))}
        </div>
        <div className="hh-actions">
          <button className="btn primary block" onClick={() => setSince(Date.now())}>
            Try again
          </button>
        </div>
        {openTrade && (
          <>
            <div className="notice">
              <b>You have a trade open.</b> If this phone can't get back in, finish it in RoboSats' own app with this trade's robot code.
            </div>
            {code ? (
              <div className="group">
                <button className="cell" onClick={() => void copy(code, "Robot code")}>
                  <span className="grow value num rs-code">{code}</span>
                  <Icon name="copy" size={16} />
                </button>
              </div>
            ) : (
              <button className="btn block" disabled={busy} onClick={() => run(async () => setCode(await (await api()).roboRobotCode(openTrade.key)))}>
                Show robot code
              </button>
            )}
            {code && <p className="group-note">Whoever has this code controls the trade. Paste it only into RoboSats' own app.</p>}
          </>
        )}
        <div className="hh-actions">
          <button className="text-button" onClick={() => void copy(`RoboSats over Tor: ${tor?.state ?? "no answer"}, ${tor?.progress ?? 0}%, ${tor?.error ?? "no error given"}, waited ${Math.round(waited / 1000)} s`, "Details")}>
            Copy details for support
          </button>
        </div>
      </Sheet>
    );
  }

  const started = !!tor && tor.state === "starting";
  const step = started && tor.progress >= 5 ? 2 : 1;
  const steps = ["Starting Tor", "Building a private route", what];
  return (
    <Sheet
      title="RoboSats"
      right={
        <button className="text-button" onClick={close}>
          Cancel
        </button>
      }
    >
      <div className="rs-hero">
        <span className="rs-hero-mark" aria-hidden>
          <Icon name="shield" size={40} />
        </span>
        <h2>Connecting privately</h2>
        <p>RoboSats is reached over Tor, so nobody sees where you are. The wallet is turning it on for you.</p>
      </div>
      <div className="rs-progress" role="status">
        <div className="rs-progress-line">
          <span>
            Step {step} of 3 · {steps[step - 1]}
          </span>
          <span className="num">{clock(Math.floor(waited / 1000))}</span>
        </div>
        <div className="rs-bar" aria-hidden>
          <i style={{ width: `${Math.max(6, Math.min(96, tor?.progress ?? 4))}%` }} />
        </div>
      </div>
      <ol className="hh-steps">
        {steps.map((s, i) => (
          <Step key={s} state={i + 1 < step ? "done" : i + 1 === step ? "now" : "todo"} title={s} />
        ))}
      </ol>
      <p className="fr-note" style={{ textAlign: "center" }}>
        Usually 10 to 30 seconds. The rest of your wallet stays as fast as it was.
      </p>
    </Sheet>
  );
}

function Step({ state, title, sub, info, children }: { state: "done" | "now" | "todo"; title: string; sub?: string | null; info?: () => void; children?: React.ReactNode }) {
  return (
    <li className={`hh-step ${state}`}>
      <span className="hh-step-rail" aria-hidden>
        <i>{state === "done" && <Icon name="check" size={15} stroke={3} />}</i>
      </span>
      <span className="hh-step-body">
        <span className="hh-step-title">{title}</span>
        {sub && (
          <span className="row-sub">
            {sub}
            {info && (
              <button className="rs-info" onClick={info} aria-label="What held means">
                <Icon name="info" size={16} />
              </button>
            )}
          </span>
        )}
        {children}
      </span>
    </li>
  );
}

/** Under a waiting step: the person isn't supposed to be doing anything. */
function Idle({ more, also }: { more?: boolean; also?: string }) {
  return (
    <span className="rs-idle">
      <b>{more ? "Nothing more for you to do." : "Nothing for you to do."}</b> {also ?? "This screen moves on by itself."}
    </span>
  );
}

/** The step after the one on screen, so a wait doesn't look like the end. */
function Next({ title, sub }: { title: string; sub?: string }) {
  return (
    <div className="rs-next">
      <span className="rs-next-label">Next</span>
      <span className="rs-next-title">{title}</span>
      {sub && <span className="row-sub">{sub}</span>}
    </div>
  );
}

/** The other side's time to act, and what happens if they don't. */
function TheirClock({ left, note }: { left: number | null; note: string }) {
  if (left === null) return null;
  return (
    <div className="rs-clock">
      <span className="rs-clock-line">
        <span>They have</span>
        <span className="num">{clock(left)}</span>
      </span>
      <span className="row-sub">{note}</span>
    </div>
  );
}

/** When the coordinator was last heard, or that the wallet is looking often right now. */
function Checked({ at, quick, misses }: { at?: number | null; quick?: boolean; misses: number }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  if (misses >= QUIET_MISSES) return <p className="rs-calm">{misses >= LOUD_MISSES ? "Can't reach RoboSats right now. Your trade is safe; trying again." : "Reconnecting… your trade is safe."}</p>;
  if (quick) return <p className="rs-checked">Checking every couple of seconds</p>;
  if (!at) return null;
  const ago = Math.max(0, Math.floor(Date.now() / 1000 - at));
  return <p className="rs-checked">Checked {ago < 2 ? "just now" : ago < 60 ? `${ago} seconds ago` : ago < 120 ? "a minute ago" : `${Math.floor(ago / 60)} minutes ago`}</p>;
}

// ── offers ──────────────────────────────────────────────────────────────────

function CurrencyPicker({ current, onPick, onBack }: { current: string; onPick: (code: string) => void; onBack: () => void }) {
  const mine = useWallet((s) => s.currency);
  const [q, setQ] = useState("");
  const list = useMemo(() => {
    const want = q.trim().toLowerCase();
    return CURRENCIES.filter((c) => c !== mine && (!want || c.toLowerCase().includes(want) || currencyName(c).toLowerCase().includes(want)));
  }, [q, mine]);
  const row = (c: string) => (
    <button className="cell" key={c} onClick={() => onPick(c)}>
      <span className="rs-code-chip num">{c}</span>
      <span className="grow">{currencyName(c)}</span>
      {c === current && <Icon name="check" size={18} stroke={2.6} />}
    </button>
  );
  return (
    <Sheet
      title="Currency"
      left={
        <button className="text-button" onClick={onBack}>
          Back
        </button>
      }
    >
      <input className="pos-field rs-plain" placeholder="Search" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search currencies" />
      {CURRENCIES.includes(mine) && !q && (
        <>
          <div className="group-label">Your wallet's currency</div>
          <div className="group">{row(mine)}</div>
        </>
      )}
      <div className="group-label">All currencies</div>
      <div className="group">{list.length ? list.map(row) : <p className="hh-empty">No currency by that name.</p>}</div>
      <p className="group-note">The list comes from RoboSats. Picking one also filters the offers you see.</p>
    </Sheet>
  );
}

function amountText(o: { amount: number | null; minAmount: number | null; maxAmount: number | null }, code: string): string {
  return o.amount !== null ? money(o.amount, code, 0) : `${money(o.minAmount ?? 0, code, 0)} to ${money(o.maxAmount ?? 0, code, 0)}`;
}

function Offers({ selling: initial, go }: { selling: boolean; go: (v: View) => void }) {
  const close = useWallet((s) => s.close);
  const walletCurrency = useWallet((s) => s.currency);
  const robo = useTrade((s) => s.robo);
  const [selling, setSelling] = useState(initial);
  const [currency, setCurrency] = useState(robo?.currency ?? (CURRENCIES.includes(walletCurrency) ? walletCurrency : "USD"));
  const [method, setMethod] = useState("");
  const [book, setBook] = useState<RoboOffers | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);

  const load = useCallback(() => {
    setBook(null);
    setError(null);
    let alive = true;
    api()
      .then((a) => a.roboOffers(currency, selling))
      .then((b) => alive && setBook(b))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [currency, selling]);
  useEffect(() => load(), [load]);

  const methods = useMemo(() => [...new Set((book?.offers ?? []).map((o) => o.paymentMethod))].sort(), [book]);
  const shown = (book?.offers ?? []).filter((o) => !method || o.paymentMethod === method);

  if (picking) {
    return (
      <CurrencyPicker
        current={currency}
        onBack={() => setPicking(false)}
        onPick={(c) => {
          setCurrency(c);
          setMethod("");
          setPicking(false);
        }}
      />
    );
  }

  return (
    <Sheet
      title="RoboSats"
      left={<Private />}
      right={
        <button className="text-button" onClick={close}>
          Done
        </button>
      }
    >
      <div className="segmented hh-sides" role="radiogroup">
        <button role="radio" aria-checked={!selling} aria-pressed={!selling} onClick={() => setSelling(false)}>
          Buy
        </button>
        <button role="radio" aria-checked={selling} aria-pressed={selling} onClick={() => setSelling(true)}>
          Sell
        </button>
      </div>
      <div className="hh-filters">
        <button className="hh-chip on rs-chip" onClick={() => setPicking(true)}>
          {currency}
          <span className="hh-caret" aria-hidden>
            <Icon name="chevron" size={13} stroke={2.4} />
          </span>
        </button>
        <label className={`hh-chip ${method ? "on" : ""}`}>
          <span className="visually-hidden">Payment</span>
          <select value={method} onChange={(e) => setMethod(e.target.value)}>
            <option value="">Any payment</option>
            {methods.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
          </select>
          <span className="hh-caret" aria-hidden>
            <Icon name="chevron" size={13} stroke={2.4} />
          </span>
        </label>
      </div>

      {error ? (
        <>
          <p className="hh-empty">{error}</p>
          <div className="hh-actions">
            <button className="btn block" onClick={load}>
              Try again
            </button>
          </div>
        </>
      ) : book === null ? (
        <p className="hh-empty">Fetching offers over Tor…</p>
      ) : (
        <>
          <div className="hh-list-head">
            <span>{selling ? "People buying" : "People selling"} · best price first</span>
            <span>
              {shown.length} {shown.length === 1 ? "offer" : "offers"}
            </span>
          </div>
          {shown.length === 0 ? (
            <p className="hh-empty">
              Nobody is {selling ? "buying" : "selling"} in {currency}
              {method ? ` by ${method}` : ""} right now. You can post your own offer and wait for someone to take it.
            </p>
          ) : (
            <div className="group hh-offers">
              {shown.map((o, i) => (
                <button className="cell hh-offer" key={`${o.alias}/${o.id}`} onClick={() => go({ kind: "offer", offer: o, selling })}>
                  <Avatar nick={o.makerNick} />
                  <span className="grow hh-trader-text">
                    <span className="hh-login">{o.makerNick}</span>
                    <span className="row-sub one-line">{amountText(o, currency)}</span>
                    <span className="row-sub one-line">
                      {o.paymentMethod} · {o.bondSize}% bond
                    </span>
                  </span>
                  <span className="hh-price">
                    <span className={`hh-premium ${i === 0 ? "best" : ""}`}>{premiumText(o.premium)}</span>
                    <span className="row-sub">{o.coordinator}</span>
                  </span>
                </button>
              ))}
            </div>
          )}
          {book.silent.length > 0 && <p className="group-note">Didn't answer just now: {book.silent.join(", ")}.</p>}
        </>
      )}

      <div className="hh-actions">
        <button className="btn block" onClick={() => go({ kind: "post", selling })}>
          <Icon name="plus" size={16} stroke={2.4} />
          Post your own offer
        </button>
        {(robo?.trades.length ?? 0) > 0 && (
          <button className="text-button" onClick={() => go({ kind: "trades" })}>
            Your trades{robo && robo.open > 0 ? ` (${robo.open} open)` : ""}
          </button>
        )}
      </div>
      <p className="fr-note" style={{ textAlign: "center" }}>
        The percentage is over the market price. The name on the right is the coordinator hosting the offer.
      </p>
    </Sheet>
  );
}

// ── one offer ───────────────────────────────────────────────────────────────

function AmountBox({ value, set, code, valid, label }: { value: string; set: (v: string) => void; code: string; valid: boolean; label: string }) {
  return (
    <div className="hh-amount">
      <label>
        <span className="visually-hidden">{label}</span>
        <input inputMode="decimal" maxLength={10} value={value} onChange={(e) => set(e.target.value.replace(/[^0-9.]/g, ""))} aria-invalid={!valid} />
        <span className="hh-amount-code">{code}</span>
      </label>
    </div>
  );
}

function OfferPage({ offer: o, selling, go }: { offer: RoboOffer; selling: boolean; go: (v: View) => void }) {
  const spending = useWallet((s) => s.accounts.find((a) => a.rail === "spark"));
  const code = CURRENCIES[o.currency - 1] ?? "";
  const low = o.minAmount ?? o.amount ?? 0;
  const high = o.maxAmount ?? o.amount ?? 0;
  const [amount, setAmount] = useState(String(o.amount ?? low));
  const [busy, run] = useBusy();
  const fiat = Number(amount);
  const valid = Number.isFinite(fiat) && fiat >= low && fiat <= high && fiat > 0;
  const sats = valid ? satsFor(fiat, o.price) : 0;
  const bond = Math.round((sats * o.bondSize) / 100);
  const fee = Math.round(sats * o.takerFee);
  const chips = o.hasRange ? [...new Set([low, Math.round((low + (high - low) / 3) / 10) * 10, Math.round((low + ((high - low) * 2) / 3) / 10) * 10, high])].filter((c) => c >= low && c <= high) : [];
  const need = selling ? bond + sats + fee : bond;
  const short = !!spending && valid && need > held(spending);

  const start = () =>
    run(async () => {
      const ok = await confirmDialog(
        selling
          ? `Start selling to ${o.makerNick}? Your bond of ${formatSats(bond)} sats is held from Spending. Walk away mid-trade and you lose it.`
          : `Start buying from ${o.makerNick}? Your bond of ${formatSats(bond)} sats is held from Spending. Walk away mid-trade and you lose it.`,
        { ok: "Start trade" },
      );
      if (!ok) return;
      // So this phone can say when the trade moves.
      await (await api()).alertsRequestNotifications().catch(() => {});
      const trade = await (await api()).roboTake(o.alias, o.id, o.hasRange ? fiat : null, selling, true);
      await useTrade.getState().loadRobo().catch(() => {});
      go({ kind: "trade", key: trade.brief.key });
    });

  return (
    <Sheet
      title={selling ? `Sell to ${o.makerNick}` : `Buy from ${o.makerNick}`}
      left={
        <button className="text-button" onClick={() => go({ kind: "offers", selling })}>
          Offers
        </button>
      }
    >
      <div className="group-label">{selling ? "You get" : "You pay"}</div>
      {o.hasRange ? (
        <>
          <AmountBox value={amount} set={setAmount} code={code} valid={valid} label={`Amount in ${code}`} />
          <input
            className="rs-slider"
            type="range"
            min={low}
            max={high}
            step={Math.max(1, Math.round((high - low) / 100))}
            value={valid ? fiat : low}
            onChange={(e) => setAmount(e.target.value)}
            aria-label={`Amount, ${money(low, code, 0)} to ${money(high, code, 0)}`}
          />
          <div className="rs-ends">
            <span>{money(low, code, 0)} smallest</span>
            <span>{money(high, code, 0)} largest</span>
          </div>
          <div className="hh-chips" role="group" aria-label="Amount">
            {chips.map((c, i) => (
              <button key={c} className={`hh-chip ${fiat === c ? "on" : ""}`} onClick={() => setAmount(String(c))}>
                {i === 0 ? "Smallest" : i === chips.length - 1 ? "Largest" : money(c, code, 0)}
              </button>
            ))}
          </div>
        </>
      ) : (
        <div className="rs-fixed num">{money(o.amount ?? 0, code)}</div>
      )}
      <p className="hh-facts">
        {valid ? `${selling ? "for" : "about"} ${formatSats(sats)} sats` : `Between ${money(low, code, 0)} and ${money(high, code, 0)}`} · by {o.paymentMethod}
      </p>

      <div className="group-label">Held from Spending</div>
      <div className="group">
        <div className="cell">
          <span className="grow rs-two">
            Bond
            <span className="row-sub">Comes back when the trade is done</span>
          </span>
          <span className="value num">{valid ? `${formatSats(bond)} sats` : "…"}</span>
        </div>
        {selling && (
          <div className="cell">
            <span className="grow rs-two">
              Sats you're selling
              <span className="row-sub">Held until you say you got paid</span>
            </span>
            <span className="value num">{valid ? `${formatSats(sats)} sats` : "…"}</span>
          </div>
        )}
      </div>
      <div className="group">
        <div className="cell">
          <span className="grow">Price</span>
          <span className="value">{o.premium === 0 ? "At the market price" : `${Math.abs(o.premium).toFixed(1)}% ${o.premium > 0 ? "over" : "under"} market`}</span>
        </div>
        <div className="cell">
          <span className="grow">Fee</span>
          <span className="value num">{o.takerFee > 0 ? (valid ? `${formatSats(fee)} sats` : "…") : "Set by the coordinator"}</span>
        </div>
        <div className="cell">
          <span className="grow">Time to finish</span>
          <span className="value">{span(o.escrowDuration)}</span>
        </div>
        <div className="cell">
          <span className="grow">Hosted by</span>
          <span className="value">{o.coordinator}</span>
        </div>
      </div>
      <div className="notice">
        {selling ? "Both are " : "Your bond is "}
        <b>held, not sent</b>. Walk away mid-trade and you lose the bond. {o.coordinator} decides a dispute.
      </div>
      {short && <p className="field-error">Spending has {formatSats(held(spending))} sats, and this needs about {formatSats(need)}.</p>}
      {!spending && <p className="field-error">RoboSats holds bonds from Spending, and this wallet has no Spending account.</p>}
      <div className="hh-actions">
        <button className="btn primary block" disabled={busy || !valid || !spending || short} onClick={start}>
          {busy ? "Starting…" : selling ? "Lock and start trade" : "Hold bond and start trade"}
        </button>
      </div>
    </Sheet>
  );
}

// ── post your own offer ─────────────────────────────────────────────────────

function Post({ selling: initial, go }: { selling: boolean; go: (v: View) => void }) {
  const walletCurrency = useWallet((s) => s.currency);
  const spending = useWallet((s) => s.accounts.find((a) => a.rail === "spark"));
  const robo = useTrade((s) => s.robo);
  const [selling, setSelling] = useState(initial);
  const [currency, setCurrency] = useState(robo?.currency ?? (CURRENCIES.includes(walletCurrency) ? walletCurrency : "USD"));
  const [ranged, setRanged] = useState(true);
  const [from, setFrom] = useState("100");
  const [upTo, setUpTo] = useState("400");
  const [method, setMethod] = useState(currency === "CAD" ? "Interac e-Transfer" : "");
  const [premium, setPremium] = useState(2);
  const [hours, setHours] = useState(12);
  const [alert, setAlert] = useState(true);
  const [picking, setPicking] = useState(false);
  const [quote, setQuote] = useState<RoboQuote | null>(null);
  const [quoteError, setQuoteError] = useState<string | null>(null);
  const [busy, run] = useBusy();

  const low = Number(from);
  const high = ranged ? Number(upTo) : low;
  const amountsOk = Number.isFinite(low) && Number.isFinite(high) && low > 0 && high >= low;
  const form: RoboOfferForm = useMemo(() => ({ selling, currency, low, high, method: method.trim(), premium, hours, alert }), [selling, currency, low, high, method, premium, hours, alert]);

  // What it would mean, a moment after the person stops typing (one question to a coordinator, kept ten minutes).
  useEffect(() => {
    setQuote(null);
    setQuoteError(null);
    if (!amountsOk) return;
    let alive = true;
    const t = setTimeout(() => {
      api()
        .then((a) => a.roboQuote({ ...form, method: form.method || "any" }))
        .then((q) => alive && setQuote(q))
        .catch((e) => alive && setQuoteError(errorText(e)));
    }, 600);
    return () => {
      alive = false;
      clearTimeout(t);
    };
    // The method and the alert switch don't change the numbers.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selling, currency, low, high, premium, amountsOk]);

  const need = quote ? quote.bondSats : 0;
  const short = !!spending && !!quote && need > held(spending);

  const post = () =>
    run(async () => {
      if (!quote) return;
      if (alert) await (await api()).alertsRequestNotifications().catch(() => {});
      const ok = await confirmDialog(
        `Post this offer on ${quote.coordinator}? A bond of about ${formatSats(quote.bondSats)} sats is held from Spending while it is up. Once someone takes it you have ${quote.escrowHours} hours${selling ? " to hold the sats you're selling" : ""}; miss that and you lose the bond.`,
        { ok: "Post offer" },
      );
      if (!ok) return;
      const trade = await (await api()).roboMake(form);
      await useTrade.getState().loadRobo().catch(() => {});
      go({ kind: "trade", key: trade.brief.key });
    });

  if (picking) {
    return (
      <CurrencyPicker
        current={currency}
        onBack={() => setPicking(false)}
        onPick={(c) => {
          setCurrency(c);
          setPicking(false);
        }}
      />
    );
  }

  return (
    <Sheet
      title="Post an offer"
      left={
        <button className="text-button" onClick={() => go({ kind: "offers", selling })}>
          Offers
        </button>
      }
    >
      <div className="segmented hh-sides" role="radiogroup">
        <button role="radio" aria-checked={!selling} aria-pressed={!selling} onClick={() => setSelling(false)}>
          I want to buy
        </button>
        <button role="radio" aria-checked={selling} aria-pressed={selling} onClick={() => setSelling(true)}>
          I want to sell
        </button>
      </div>

      <div className="group-label">Amount</div>
      <div className="segmented rs-kind" role="radiogroup">
        <button role="radio" aria-checked={!ranged} aria-pressed={!ranged} onClick={() => setRanged(false)}>
          One amount
        </button>
        <button role="radio" aria-checked={ranged} aria-pressed={ranged} onClick={() => setRanged(true)}>
          A range
        </button>
      </div>
      <div className="rs-amounts">
        <label className="rs-field">
          <span className="pos-field-label">{ranged ? "From" : selling ? "You're selling for" : "You're buying for"}</span>
          <input className="pos-field num" inputMode="decimal" maxLength={10} value={from} onChange={(e) => setFrom(e.target.value.replace(/[^0-9.]/g, ""))} />
        </label>
        {ranged && (
          <label className="rs-field">
            <span className="pos-field-label">Up to</span>
            <input className="pos-field num" inputMode="decimal" maxLength={10} value={upTo} onChange={(e) => setUpTo(e.target.value.replace(/[^0-9.]/g, ""))} aria-invalid={!amountsOk} />
          </label>
        )}
        <button className="hh-chip on rs-chip rs-currency" onClick={() => setPicking(true)} aria-label={`Currency: ${currency}`}>
          {currency}
          <span className="hh-caret" aria-hidden>
            <Icon name="chevron" size={13} stroke={2.4} />
          </span>
        </button>
      </div>
      <p className="group-note">
        {quoteError
          ? quoteError
          : quote
            ? ranged
              ? `About ${formatSats(quote.satsLow)} to ${formatSats(quote.satsHigh)} sats at today's price. With a range, the ${selling ? "buyer" : "seller"} picks how much, and your bond covers the largest amount.`
              : `About ${formatSats(quote.satsHigh)} sats at today's price.`
            : amountsOk
              ? "Asking a coordinator for today's price…"
              : ranged
                ? "Set the smallest and the largest amount."
                : "Set the amount."}
      </p>

      <div className="group-label">{selling ? "Paid by" : "You'll pay by"}</div>
      <input className="pos-field rs-plain" maxLength={70} placeholder="Interac e-Transfer, Revolut, cash…" value={method} onChange={(e) => setMethod(e.target.value)} aria-label="Payment method" />

      <div className="group-label">Your price</div>
      <div className="rs-stepper">
        <button className="icon-button" aria-label="Lower price" disabled={premium <= -10} onClick={() => setPremium((p) => Math.round((p - 0.5) * 10) / 10)}>
          <Icon name="minus" size={18} stroke={2.6} />
        </button>
        <span className="num">{premium === 0 ? "At the market price" : `${Math.abs(premium).toFixed(1)}% ${premium > 0 ? "over" : "under"} market`}</span>
        <button className="icon-button" aria-label="Raise price" disabled={premium >= 10} onClick={() => setPremium((p) => Math.round((p + 0.5) * 10) / 10)}>
          <Icon name="plus" size={18} stroke={2.6} />
        </button>
      </div>

      <div className="group-label">Keep it up for</div>
      <div className="hh-chips" role="group" aria-label="How long the offer stays up">
        {[3, 6, 12, 24].map((h) => (
          <button key={h} className={`hh-chip ${hours === h ? "on" : ""}`} onClick={() => setHours(h)}>
            {h} h
          </button>
        ))}
      </div>

      <div className="group">
        <div className="cell">
          <span className="grow rs-two">
            Bond, held from Spending
            <span className="row-sub">While the offer is up. Take it down and it comes back.</span>
          </span>
          <span className="value num">{quote ? `${formatSats(quote.bondSats)} sats` : "…"}</span>
        </div>
        {quote && (
          <div className="cell">
            <span className="grow rs-two">
              Hosted by
              <span className="row-sub">The longest-standing coordinator that takes this offer. It decides a dispute.</span>
            </span>
            <span className="value">{quote.coordinator}</span>
          </div>
        )}
      </div>
      <div className="group">
        <SwitchCell
          icon="bell"
          title="Alert me when it's taken"
          sub="Once someone takes your offer you're on a clock. For alerts to reach you with the wallet closed, it keeps watching in the background and stays connected over Tor. That uses a little more battery. On an iPhone, alerts only come while the wallet is open."
          checked={alert}
          onChange={setAlert}
        />
      </div>
      {short && <p className="field-error">Spending has {formatSats(held(spending))} sats, and the bond is about {formatSats(need)}.</p>}
      <div className="hh-actions">
        <button className="btn primary block" disabled={busy || !quote || !method.trim() || !spending || short} onClick={post}>
          {busy ? "Posting…" : "Hold bond and post"}
        </button>
        {!method.trim() && amountsOk && <p className="fr-note" style={{ textAlign: "center" }}>Say how the money moves before posting.</p>}
      </div>
    </Sheet>
  );
}

// ── a trade ─────────────────────────────────────────────────────────────────

function TradePage({ id, go, back }: { id: string; go: (v: View) => void; back?: "bond" | "escrow" }) {
  const { open, close } = useWallet();
  const spending = useWallet((s) => s.accounts.find((a) => a.rail === "spark"));
  const [trade, setTrade] = useState<RoboTrade | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [code, setCode] = useState<string | null>(null);
  const [statement, setStatement] = useState("");
  const [busy, run] = useBusy();
  const alive = useRef(true);
  // Background checks that got no answer, in a row. One is ordinary over Tor: nothing is said.
  const [misses, setMisses] = useState(0);
  // What the person just confirmed, and the status it was confirmed at: the
  // button stays down and the step says what is happening until the trade moves.
  const [doing, setDoing] = useState<{ action: string; status: number; at: number } | null>(null);
  useSecureScreen(code !== null);

  const took = useCallback((t: RoboTrade) => {
    if (!alive.current) return;
    setTrade(t);
    setError(null);
    setMisses(0);
    const s = useTrade.getState();
    if (s.robo?.trades.find((x) => x.key === t.brief.key)?.status !== t.brief.status) void s.loadRobo().catch(() => {});
  }, []);
  const load = useCallback(
    () =>
      api()
        .then((a) => a.roboTrade(id))
        .then(took)
        .catch((e) => {
          if (!alive.current) return;
          setMisses((n) => n + 1);
          // Before the trade has ever shown, there is nothing else to look at: say why.
          setError((was) => was ?? errorText(e));
        }),
    [id, took],
  );
  // "You're back in your trade" is said on arriving from the pay screen, not for the rest of the trade.
  const [fresh, setFresh] = useState(!!back);
  useEffect(() => {
    if (!back) return;
    const t = setTimeout(() => setFresh(false), 20_000);
    return () => clearTimeout(t);
  }, [back]);
  const quick = !!trade?.quick || doing !== null;
  useEffect(() => {
    alive.current = true;
    void load();
    const t = setInterval(() => void load(), quick ? TRADE_QUICK : TRADE_EVERY);
    return () => {
      alive.current = false;
      clearInterval(t);
    };
  }, [load, quick]);
  // The trade moved (or a minute and a half went by): the confirm is over.
  const status = trade?.order.status;
  useEffect(() => {
    if (!doing) return;
    if (status !== undefined && status !== doing.status) return setDoing(null);
    const t = setTimeout(() => setDoing(null), Math.max(0, doing.at + 90_000 - Date.now()));
    return () => clearTimeout(t);
  }, [doing, status]);

  const o = trade?.order;
  const left = useLeft(o?.expiresAt);

  if (!trade || !o) {
    return (
      <Sheet
        title="RoboSats"
        right={
          <button className="text-button" onClick={close}>
            Done
          </button>
        }
      >
        <p className="hh-empty">{error ?? "Asking the coordinator…"}</p>
        {error && (
          <div className="hh-actions">
            <button className="btn block" onClick={() => void load()}>
              Try again
            </button>
          </div>
        )}
      </Sheet>
    );
  }

  const b = trade.brief;
  const selling = b.selling;
  const peer = b.peer || "the other person";
  const value = b.amount !== null ? money(b.amount, b.currency) : `${money(b.low ?? 0, b.currency, 0)} to ${money(b.high ?? 0, b.currency, 0)}`;
  const sats = o.tradeSatoshis || b.sats;
  const myBondHeld = b.maker ? o.makerLocked : o.takerLocked;
  const act = (action: Parameters<Awaited<ReturnType<typeof api>>["roboAct"]>[1], ask?: string, ok?: string, danger?: boolean) =>
    run(async () => {
      if (ask && !(await confirmDialog(ask, { ok, danger }))) return;
      // Said at once: the request goes out over Tor and can take a few seconds.
      if (action === "confirm") setDoing({ action, status: o.status, at: Date.now() });
      try {
        took(await (await api()).roboAct(id, action));
      } catch (e) {
        setDoing(null);
        throw e;
      }
    });
  /** Hand an invoice to the wallet's own pay sheet: same checks, same confirmation. Then straight back here. */
  const pay = (invoice: string, escrow: boolean) =>
    run(async () => {
      if (!spending) throw "RoboSats holds sats from Spending, and this wallet has no Spending account";
      await (await api()).roboHanded(id, escrow);
      open({ name: "pay", prefill: invoice, from: spending.id, returnTo: { done: { name: "robosats", trade: id, back: escrow ? "escrow" : "bond" }, cancel: { name: "robosats", trade: id } } });
    });
  const heldInfo = () => go({ kind: "held", key: id });
  const bondSub = `${formatSats(o.bondSatoshis || 0)} sats · set aside, still yours`;
  const confirming = doing?.action === "confirm" && doing.status === o.status;

  const ended = !b.open;
  const title = ended ? "RoboSats" : b.maker && o.status <= S.taking ? "Your offer" : `${selling ? "Selling" : "Buying"} ${formatSats(sats)} sats`;

  // What the person does next, by where the trade stands.
  let body: React.ReactNode;
  // The other side's clock is shown beside the wait itself, so not twice.
  let theirTurn = false;
  if (o.status === S.done) {
    body = (
      <>
        <div className="hh-done">
          <span className="hh-done-mark" aria-hidden>
            <Icon name="check" size={52} stroke={2.2} />
          </span>
          <h2>{selling ? `Sold for ${value}` : `Bought for ${value}`}</h2>
          <p>
            {formatSats(sats)} sats {selling ? `to ${peer}` : `from ${peer}, now in Spending`}
          </p>
        </div>
        <div className="group">
          <div className="cell">
            <span className="grow rs-two">
              {selling ? "Sats sold" : "Sats bought"}
              <span className="row-sub num">{formatSats(selling ? o.sentSatoshis || sats : o.numSatoshis || trade.payoutSats || sats)} sats</span>
            </span>
            <span className="rs-tag">{selling ? "Sent" : "Received"}</span>
          </div>
          <div className="cell">
            <span className="grow rs-two">
              Bond
              <span className="row-sub num">{formatSats(o.bondSatoshis || 0)} sats, back in Spending</span>
            </span>
            <span className="rs-tag ok">Returned</span>
          </div>
        </div>
        <div className="notice">Your bond was only held, never spent. This trade's robot is retired. The next trade gets a new one.</div>
      </>
    );
  } else if ([S.cancelled, S.expired, S.called].includes(o.status)) {
    body = (
      <>
        <div className="rs-hero">
          <RobotArt size={96} awake={false} />
          <h2>{o.status === S.expired ? (b.maker && !b.peer ? "Nobody took your offer" : "This trade ran out of time") : b.maker && !b.peer ? "Your offer was taken down" : "This trade was cancelled"}</h2>
          <p>{o.expiryMessage || (o.status === S.cancelled && b.maker && !b.peer && trade.bondAt ? "Nobody had taken it. Your bond was only held, and comes back to Spending by itself." : trade.bondAt ? "A bond that was only held comes back to Spending by itself. If one was lost, the history shows it as sent." : "Nothing was held, so nothing moved.")}</p>
        </div>
      </>
    );
  } else if (!b.maker && !o.isTaker && !o.isMaker && ended) {
    body = (
      <div className="rs-hero">
        <RobotArt size={96} awake={false} />
        <h2>This offer went to someone else</h2>
        <p>The time to hold the bond ran out, or another person got there first. {trade.bondAt ? "If your bond was held, it comes back to Spending by itself." : "Nothing was held, so nothing moved."}</p>
      </div>
    );
  } else if ([S.makerLost, S.takerLost].includes(o.status)) {
    const lost = (o.status === S.makerLost) === b.maker;
    body = (
      <div className="rs-hero">
        <RobotArt size={96} awake={false} />
        <h2>{lost ? "The dispute went against you" : "The dispute went your way"}</h2>
        <p>
          {b.coordinator} decided it.{" "}
          {lost ? "Your bond was kept." : "Anything owed to you is claimed with this trade's robot in RoboSats' own app: use Show robot code below."}
        </p>
      </div>
    );
  } else if ([S.dispute, S.judged].includes(o.status)) {
    body = (
      <>
        <div className="notice">
          <b>This trade is in dispute.</b> {b.coordinator} reads both sides and decides who gets the sats and the bonds. Nothing moves until then.
        </div>
        {o.statementSubmitted || o.status === S.judged ? (
          <p className="hh-empty">Your side is in. {b.coordinator} is deciding. This can take a few days.</p>
        ) : (
          <>
            <div className="group-label">Your side</div>
            <textarea className="pos-field rs-text rs-statement" rows={6} maxLength={5000} placeholder="What happened, and what proof you have (a bank reference, the time, the amount). At least 100 letters." value={statement} onChange={(e) => setStatement(e.target.value)} />
            <div className="hh-actions">
              <button className="btn primary block" disabled={busy || statement.trim().length < 100} onClick={() => run(async () => took(await (await api()).roboStatement(id, statement)))}>
                Send my side
              </button>
            </div>
          </>
        )}
      </>
    );
  } else if (!myBondHeld && o.bondInvoice) {
    body = (
      <>
        <ol className="hh-steps">
          <Step state="now" title={`Hold your bond: ${formatSats(o.bondSatoshis)} sats`} sub="From Spending. It is held, not sent, and comes back when the trade is done.">
            {trade.bondAt && <span className="row-sub">Handed to the pay screen. Waiting for it to show as held…</span>}
          </Step>
        </ol>
        <Next title={b.maker ? "Your offer goes up" : selling ? "Hold the sats you're selling" : "Say where your sats go"} sub={b.maker ? "Anyone on RoboSats can take it." : selling ? "Also held, not sent, until you say you've been paid." : "The wallet makes the invoice: one tap."} />
        <div className="hh-actions">
          <button className="btn primary block" disabled={busy} onClick={() => pay(o.bondInvoice, false)}>
            {trade.bondAt ? "Open the pay screen again" : "Hold the bond"}
          </button>
        </div>
        {left !== null && <p className="fr-note" style={{ textAlign: "center" }}>{clock(left)} left to hold it, or this {b.maker ? "offer" : "trade"} is dropped.</p>}
      </>
    );
  } else if (o.status === S.up || o.status === S.paused || o.status === S.taking) {
    body = (
      <>
        <div className="rs-hero">
          <RobotArt size={96} awake={o.status !== S.paused} />
          <h2>{o.status === S.paused ? "Paused" : o.status === S.taking ? "Someone is taking it" : "Up and visible"}</h2>
          <p>
            {selling ? "Selling" : "Buying"} {value} · {o.premium === 0 ? "at the market price" : `${Math.abs(o.premium).toFixed(1)}% ${o.premium > 0 ? "over" : "under"} market`} · {o.paymentMethod}
          </p>
        </div>
        <div className="group">
          {left !== null && (
            <div className="cell">
              <span className="grow">Comes down by itself in</span>
              <span className="value num">{span(left)}</span>
            </div>
          )}
          <div className="cell">
            <span className="grow">Hosted by</span>
            <span className="value">{b.coordinator}</span>
          </div>
        </div>
        <ol className="hh-steps">
          <Step state="done" title={o.status === S.paused ? "Bond held" : "Bond held, offer is up"} sub={bondSub} info={heldInfo} />
          <Step
            state="now"
            title={o.status === S.taking ? "Someone is taking it" : o.status === S.paused ? "Paused" : "Waiting for someone to take it"}
            sub={o.status === S.taking ? "They are locking their bond." : o.status === S.paused ? "Nobody can take it while it's paused. Put it back up when you're ready." : null}
          >
            {o.status !== S.paused && <Idle also={o.status === S.taking ? "Stay close: this screen moves on by itself." : trade.alert ? "You can close the wallet: you'll get an alert." : "This screen moves on by itself. Turn on the alert below to hear when it's taken."} />}
          </Step>
        </ol>
        <Next title={selling ? `The buyer locks their bond, then you hold ${sats ? `the ${formatSats(sats)} sats` : "the sats"}` : "The seller locks their bond, then you say where your sats go"} />
        <Checked at={trade.checkedAt} quick={quick} misses={misses} />
        <div className="notice">
          When it's taken you have <b>{span(o.escrowDuration)}</b> {selling ? "to hold the sats you're selling" : "to say where your sats go"}. Miss that and you lose the bond.
        </div>
        <div className="hh-actions rs-pair">
          <button className="btn" disabled={busy || o.status === S.taking} onClick={() => act("pause")}>
            {o.status === S.paused ? "Put it back up" : "Pause"}
          </button>
          <button className="btn" disabled={busy || o.status === S.taking} onClick={() => act("cancel", "Take this offer down? Your bond comes back to Spending.", "Take it down")}>
            Take it down
          </button>
        </div>
        <p className="fr-note" style={{ textAlign: "center" }}>
          Taking it down before anyone takes it returns your bond.
        </p>
      </>
    );
  } else if ([S.both, S.escrow, S.invoice].includes(o.status)) {
    const needEscrow = selling && !o.escrowLocked && !!o.escrowInvoice;
    const needInvoice = !selling && o.status !== S.escrow;
    const waitingOnThem = !needEscrow && !needInvoice;
    theirTurn = waitingOnThem;
    body = (
      <>
        {b.maker && (
          <div className="rs-took">
            <Avatar nick={peer} />
            <span className="grow">
              <b>
                {peer} {selling ? "wants" : "is selling you"} {value}
              </b>
              <span className="row-sub">
                {formatSats(sats)} sats · {o.paymentMethod} · their bond is held
              </span>
            </span>
          </div>
        )}
        <ol className="hh-steps">
          <Step state="done" title="Bond held" sub={bondSub} info={selling ? undefined : heldInfo} />
          {selling ? (
            needEscrow ? (
              <Step state="now" title={`Hold ${formatSats(o.escrowSatoshis || sats)} sats from Spending`} sub={`Set aside, still yours. Not released until you say the ${value} arrived.`} info={heldInfo}>
                {trade.escrowAt && <span className="row-sub">Handed to the pay screen. Waiting for it to show as held…</span>}
              </Step>
            ) : (
              <Step state="done" title="Sats held" sub={`${formatSats(o.escrowSatoshis || sats)} sats · set aside, still yours. Not released until you say you've been paid.`} info={heldInfo} />
            )
          ) : (
            <Step state={needInvoice ? "now" : "done"} title="Say where your sats go" sub={needInvoice ? `${formatSats(trade.payoutSats)} sats into Spending, after the coordinator's fee and routing allowance.` : "Into Spending."} />
          )}
          {waitingOnThem && (
            <Step state="now" title={`Waiting for ${peer}`} sub={selling ? "They're telling RoboSats where their sats should go." : "They're holding the sats they're selling you."}>
              <Idle />
            </Step>
          )}
        </ol>
        {waitingOnThem ? (
          <>
            <Next
              title={selling ? "Tell the buyer how to pay you" : `Send ${value} to ${peer}`}
              sub={selling ? `A chat opens here for your ${o.paymentMethod || "payment"} details.` : `A chat opens here and says where. Then you tap "I've sent it".`}
            />
            <TheirClock left={left} note="If they don't, the trade ends and everything held comes back to you." />
          </>
        ) : (
          <Next
            title={selling ? `${peer} says where their sats go` : `${peer} holds the sats`}
            sub={selling ? "Then a chat opens for your payment details." : "Then a chat opens and says where to send the money."}
          />
        )}
        <Checked at={trade.checkedAt} quick={quick} misses={misses} />
        <div className="hh-actions">
          {needEscrow && (
            <button className="btn primary block" disabled={busy} onClick={() => pay(o.escrowInvoice, true)}>
              {trade.escrowAt ? "Open the pay screen again" : "Hold the sats"}
            </button>
          )}
          {needInvoice && (
            <button className="btn primary block" disabled={busy} onClick={() => run(async () => took(await (await api()).roboPayout(id, false)))}>
              {busy ? "Making the invoice…" : "Receive into Spending"}
            </button>
          )}
        </div>
      </>
    );
  } else if (o.status === S.chat || o.status === S.sent) {
    const sent = o.status === S.sent;
    const heldSub = `${formatSats(o.escrowSatoshis || sats)} sats · set aside, still yours. Not released until you say you've been paid.`;
    // Selling, the answer "Yes, I got it" is out: say so at once, and don't let it be tapped twice.
    const releasing = selling && sent && (confirming || (busy && doing?.action === "confirm"));
    // Buying, "I've sent it" is out.
    const telling = !selling && !sent && (confirming || (busy && doing?.action === "confirm"));
    theirTurn = !selling && sent;
    body = (
      <>
        <ol className="hh-steps">
          <Step state="done" title="Bond held" sub={bondSub} info={selling ? undefined : heldInfo} />
          {selling && !releasing && <Step state="done" title="Sats held" sub={heldSub} info={heldInfo} />}
          {selling ? (
            releasing ? (
              <>
                <Step state="done" title={`You got the ${value}`} sub="Confirmed just now" />
                <Step state="now" title={`Releasing ${formatSats(sats)} sats to ${peer}`} sub="Telling the coordinator over Tor. This takes a few seconds.">
                  <Idle more also="" />
                </Step>
              </>
            ) : (
              <Step
                state="now"
                title={sent ? `Check your bank for ${value}` : `Tell ${peer} where to send ${value}`}
                sub={sent ? `${peer} says the money is sent. Look for it in your banking app before you confirm.` : `Use the chat. Then wait for ${peer} to send it and say so: this screen moves on when they do.`}
              />
            )
          ) : sent ? (
            <>
              <Step state="done" title={`${peer} is holding the sats`} />
              <Step state="done" title={`You said you sent ${value}`} />
              <Step state="now" title={`Waiting for ${peer} to confirm`} sub="They check their bank, then release your sats.">
                <Idle also="Keep your payment receipt handy. This screen moves on by itself." />
              </Step>
            </>
          ) : (
            <>
              <Step state="done" title={`${peer} is holding the sats`} sub="Set aside for you. Released when they see your money." />
              <Step state="now" title={telling ? `Telling ${peer} you've sent it` : `Send ${value} to ${peer}`} sub={telling ? "Over Tor. This takes a few seconds." : `By ${o.paymentMethod}. The chat says where. Then say you've sent it.`} />
            </>
          )}
        </ol>
        <Next
          title={selling ? (releasing ? "Your bond comes back" : sent ? "Sats go to the buyer, bond comes back" : `Check your bank, then confirm`) : sent ? `${formatSats(trade.payoutSats || sats)} sats arrive in Spending` : `${peer} confirms`}
          sub={selling ? (releasing ? `${formatSats(o.bondSatoshis || 0)} sats return to Spending, and the trade is done.` : sent ? "Once you say the money is there." : "Confirm only once the money is really there.") : sent ? "And your bond comes back." : "Then your sats arrive in Spending and your bond comes back."}
        />
        {!selling && sent && <TheirClock left={left} note="If they don't, you can open a dispute and the coordinator decides." />}
        <Checked at={trade.checkedAt} quick={quick} misses={misses} />
        <div className="hh-actions">
          <button className="btn block" onClick={() => go({ kind: "chat", key: id })}>
            <Icon name="chat" size={16} />
            Chat with {peer}
          </button>
          {selling && !sent ? null : selling ? (
            <>
              <button
                className="btn primary block"
                disabled={busy || releasing}
                onClick={() => act("confirm", `Is the ${value} really in your account? Confirming sends ${formatSats(sats)} sats to ${peer}. It can't be undone.`, "Yes, I got it")}
              >
                {releasing ? "Confirming…" : `I got the ${value}`}
              </button>
              {releasing ? (
                <p className="fr-note" style={{ textAlign: "center" }}>
                  You only need to confirm once. If the connection drops, the wallet checks again by itself.
                </p>
              ) : (
                <button
                  className="text-button hh-cancel"
                  disabled={busy}
                  onClick={() => act("dispute", `Open a dispute? ${b.coordinator} will ask both of you what happened and decide. Do this only if the money hasn't come and the chat hasn't sorted it out.`, "Open dispute", true)}
                >
                  The money hasn't come
                </button>
              )}
            </>
          ) : sent ? (
            <>
              <button className="text-button" disabled={busy} onClick={() => act("undo_confirm", "Take back \"I've sent it\"? Do this only if you tapped it by mistake.", "Take it back")}>
                I tapped that by mistake
              </button>
              <button className="text-button hh-cancel" disabled={busy} onClick={() => act("dispute", `Open a dispute? ${b.coordinator} will ask both of you what happened and decide.`, "Open dispute", true)}>
                They won't confirm
              </button>
            </>
          ) : (
            <button className="btn primary block" disabled={busy || telling} onClick={() => act("confirm", `Have you sent the ${value}? Say so only once it has really left your account.`, "Yes, I've sent it")}>
              {telling ? "Telling them…" : `I've sent the ${value}`}
            </button>
          )}
        </div>
      </>
    );
  } else if (o.status === S.paying) {
    body = (
      <>
        <ol className="hh-steps">
          <Step state="done" title="Bond held" sub={bondSub} />
          <Step state="done" title={selling ? `You got the ${value}` : `${peer} confirmed your ${value}`} />
          <Step state="now" title={selling ? `Releasing ${formatSats(sats)} sats to ${peer}` : "Your sats are on their way to Spending"} sub="The coordinator is sending them over Lightning.">
            <Idle more />
          </Step>
        </ol>
        <Next title="Your bond comes back" sub={`${formatSats(o.bondSatoshis || 0)} sats return to Spending, and the trade is done.`} />
        <Checked at={trade.checkedAt} quick={quick} misses={misses} />
      </>
    );
  } else if (o.status === S.failed) {
    body = selling ? (
      <p className="hh-empty">The buyer's wallet couldn't be paid. They are giving the coordinator a new invoice. Nothing more for you to do.</p>
    ) : (
      <>
        <div className="notice">
          <b>Your sats couldn't be delivered.</b> {o.failureReason || "The coordinator couldn't find a route to Spending."} They are safe with {b.coordinator}. Give it a new invoice, with a little more allowed for routing.
        </div>
        <div className="hh-actions">
          <button className="btn primary block" disabled={busy} onClick={() => run(async () => took(await (await api()).roboPayout(id, true)))}>
            Try again
          </button>
        </div>
      </>
    );
  } else {
    body = <p className="hh-empty">{o.statusMessage || "Waiting for the coordinator…"}</p>;
  }

  // A taker still locking their bond sees the offer as public: they can walk away from it.
  const taking = !b.maker && !myBondHeld && [S.up, S.taking].includes(o.status);
  const canBackOut = b.open && (taking || [S.bond, S.both, S.escrow, S.invoice].includes(o.status));
  const canAskCancel = b.open && o.status === S.chat;
  const bondAtRisk = myBondHeld && o.status !== S.bond;

  return (
    <Sheet
      title={title}
      left={b.open ? <Private /> : undefined}
      right={
        <button className="text-button" onClick={close}>
          Done
        </button>
      }
    >
      {b.open && left !== null && o.status >= S.both && o.status <= S.sent && (
        <div className="hh-trade-head">
          <RobotArt size={56} />
          <span className="grow hh-trader-text">
            <span className="hh-sats">{value}</span>
            <span className="row-sub">
              with {peer} · {b.coordinator}
            </span>
          </span>
          {!theirTurn && (
            <span className="hh-timer">
              <span className="num">
                <Icon name="clock" size={14} stroke={2.2} />
                {clock(left)}
              </span>
              <span className="row-sub">left</span>
            </span>
          )}
        </div>
      )}
      {back && fresh && b.open && (
        <p className="rs-back" role="status">
          <Icon name="check" size={15} stroke={2.6} />
          {(back === "escrow" ? o.escrowLocked : myBondHeld)
            ? `${back === "escrow" ? "Sats" : "Bond"} held. You're back in your trade.`
            : `You're back in your trade. The ${back === "escrow" ? "sats show" : "bond shows"} as held in a moment.`}
        </p>
      )}
      {o.pendingCancel && <div className="notice">{o.askedForCancel ? `You asked to cancel. Waiting for ${peer} to agree.` : `${peer} asked to cancel. Tap "Cancel together" to agree: both bonds come back.`}</div>}
      {body}

      {b.open && (
        <>
          {(canBackOut || canAskCancel) && (
            <div className="hh-actions">
              <button
                className="text-button hh-cancel"
                disabled={busy}
                onClick={() =>
                  act(
                    "cancel",
                    canAskCancel
                      ? o.pendingCancel && !o.askedForCancel
                        ? "Cancel this trade together? Both bonds come back."
                        : `Ask ${peer} to cancel? If they agree, both bonds come back. Until they do, the trade carries on.`
                      : bondAtRisk
                        ? "Back out now? You lose your bond."
                        : "Back out? Nothing is held yet, so nothing is lost.",
                    canAskCancel ? "Cancel together" : "Back out",
                    bondAtRisk && !canAskCancel,
                  )
                }
              >
                {canAskCancel ? (o.pendingCancel && !o.askedForCancel ? "Cancel together" : "Ask to cancel") : bondAtRisk ? "Back out (you lose the bond)" : "Back out"}
              </button>
            </div>
          )}
          <div className="group">
            <SwitchCell
              icon="bell"
              title="Alert me when this moves"
              sub="Needs the wallet watching in the background on this phone. On an iPhone, only while the wallet is open."
              checked={trade.alert}
              onChange={(on) =>
                run(async () => {
                  const a = await api();
                  if (on) await a.alertsRequestNotifications().catch(() => {});
                  await a.roboAlert(id, on);
                  setTrade({ ...trade, alert: on });
                })
              }
            />
          </div>
          <p className="fr-note" style={{ textAlign: "center" }}>
            This trade is saved on this phone. Close the wallet if you like. It will be here when you come back.
          </p>
        </>
      )}

      <div className="hh-actions">
        {code ? (
          <>
            <div className="group">
              <button className="cell" onClick={() => void copy(code, "Robot code")}>
                <span className="grow value num rs-code">{code}</span>
                <Icon name="copy" size={16} />
              </button>
            </div>
            <p className="group-note">Whoever has this code controls the trade. Paste it only into RoboSats' own app, to finish or claim there.</p>
          </>
        ) : (
          <button className="text-button" disabled={busy} onClick={() => run(async () => setCode(await (await api()).roboRobotCode(id)))}>
            Show robot code
          </button>
        )}
        {ended && (
          <button className="btn block" onClick={() => go({ kind: "offers", selling })}>
            {selling ? "Sell again" : "Buy again"}
          </button>
        )}
      </div>
    </Sheet>
  );
}

/** What "held" means, in four short points (the "i" beside a held amount). */
function HeldInfo({ onBack }: { onBack: () => void }) {
  const points: [string, string][] = [
    ["They are still yours", "They sit in a Lightning payment that hasn't gone through. You can't spend them while they're held."],
    ["Only you release them", "Sats you're selling go to the buyer when you tap \"I got it\", once the money is in your bank."],
    ["If the trade falls through", "Cancelled or out of time, the hold ends and they're back in Spending."],
    ["If you two disagree", "The coordinator hosting the trade looks at both sides and decides who gets them."],
  ];
  return (
    <Sheet
      title="About held sats"
      left={
        <button className="text-button" onClick={onBack}>
          Back
        </button>
      }
      right={<span />}
    >
      <div className="rs-hero">
        <span className="rs-hero-mark" aria-hidden>
          <Icon name="lock" size={36} />
        </span>
        <h2>Held means set aside, not sent</h2>
        <p>Your sats are locked for this trade. Nobody has them yet.</p>
      </div>
      <div className="group">
        {points.map(([title, text]) => (
          <div className="cell" key={title}>
            <span className="grow rs-two">
              {title}
              <span className="row-sub">{text}</span>
            </span>
          </div>
        ))}
      </div>
      <p className="group-note">In Spending these payments read "Held", then "Sent" or "Returned".</p>
      <div className="hh-actions">
        <button className="btn primary block" onClick={onBack}>
          Got it
        </button>
      </div>
    </Sheet>
  );
}

// ── chat ────────────────────────────────────────────────────────────────────

/** The line the chat shows when the trade has moved on and there is something to do or know back on the trade screen. */
function chatNotice(t: RoboTrade, first: number | null): { title: string; sub: string; tone: "act" | "ok" | "plain" } | null {
  const o = t.order;
  const peer = t.brief.peer || "The other person";
  const selling = t.brief.selling;
  const value = t.brief.amount !== null ? money(t.brief.amount, t.brief.currency) : "the money";
  if (o.pendingCancel && !o.askedForCancel) return { title: `${peer} asked to cancel`, sub: "Tap here to answer.", tone: "act" };
  if (o.status === S.sent) return selling ? { title: `${peer} says the money is sent`, sub: "Check your bank, then tap here to finish the trade.", tone: "act" } : first !== null && first !== S.sent ? { title: `You said you sent ${value}`, sub: `Waiting for ${peer} to confirm. Tap here to see the trade.`, tone: "plain" } : null;
  if (o.status === S.paying) return { title: selling ? "The sats are being released" : `${peer} confirmed. Your sats are on their way`, sub: "Tap here to see the trade.", tone: "ok" };
  if (o.status === S.done) return { title: "The trade is done", sub: "Tap here to see it.", tone: "ok" };
  if (o.status === S.failed) return { title: selling ? "The buyer's wallet couldn't be paid" : "Your sats couldn't be delivered", sub: selling ? "Nothing for you to do. Tap here to see the trade." : "Tap here to try again.", tone: selling ? "plain" : "act" };
  if ([S.dispute, S.judged].includes(o.status)) return { title: "This trade is in dispute", sub: "Tap here to give your side.", tone: "act" };
  if ([S.makerLost, S.takerLost].includes(o.status)) return { title: "The dispute is decided", sub: "Tap here to see how.", tone: "plain" };
  if (!t.brief.open) return { title: "This trade has ended", sub: "Tap here to see what happened.", tone: "plain" };
  return null;
}

function Chat({ id, go }: { id: string; go: (v: View) => void }) {
  const [chat, setChat] = useState<RoboChat | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [busy, run] = useBusy();
  const end = useRef<HTMLDivElement>(null);
  // Where the trade stands, so the chat can say when it has moved on.
  const [trade, setTrade] = useState<RoboTrade | null>(null);
  const first = useRef<number | null>(null);
  // Background fetches that got no answer, in a row. One is ordinary over Tor: nothing is said.
  const [misses, setMisses] = useState(0);
  const got = useRef(false);
  const load = useCallback(async () => {
    try {
      const a = await api();
      // The trade first (the wallet asks its coordinator at most every few
      // seconds, however often this runs). Once it is over its robot is
      // retired and there is no more chat to fetch: what's on screen stays.
      const t = await a.roboTrade(id);
      setTrade(t);
      if (first.current === null) first.current = t.order.status;
      if (t.brief.open || !got.current) {
        const c = await a.roboChat(id).catch((e) => {
          if (t.brief.open) throw e;
          return null;
        });
        if (c) {
          got.current = true;
          setChat(c);
        }
      }
      setError(null);
      setMisses(0);
    } catch (e) {
      setMisses((n) => n + 1);
      setError((was) => was ?? errorText(e));
    }
  }, [id]);
  useEffect(() => {
    void load();
    const t = setInterval(() => void load(), CHAT_EVERY);
    return () => clearInterval(t);
  }, [load]);
  const count = chat?.messages.length ?? 0;
  // What the trade moving on means here, if it is worth saying: tapped, it goes back to the trade.
  const moved = trade ? chatNotice(trade, first.current) : null;
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [count, moved?.title]);
  const time = (at: number) => local(new Date(at * 1000)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  const send = () =>
    run(async () => {
      const mine = text.trim();
      if (!mine) return;
      setChat(await (await api()).roboChatSend(id, mine));
      setText("");
    });

  return (
    <Sheet
      title={chat?.peer ? `Chat with ${chat.peer}` : "Chat"}
      left={
        <button className="text-button" onClick={() => go({ kind: "trade", key: id })}>
          Back
        </button>
      }
      right={
        <button className="text-button" disabled={busy} onClick={() => void load()}>
          Refresh
        </button>
      }
    >
      {error && !chat && misses > 0 ? (
        <p className="hh-empty">{misses >= QUIET_MISSES ? error : "Fetching the chat over Tor…"}</p>
      ) : chat === null ? (
        <p className="hh-empty">Fetching the chat over Tor…</p>
      ) : chat.messages.length === 0 ? (
        <p className="hh-empty">Nothing said yet. Say hello, and agree where the money goes.</p>
      ) : (
        <ul className="hh-chat">
          {chat.messages.map((m) => (
            <li key={m.id} className={m.mine ? "mine" : "theirs"}>
              <span className="hh-bubble">{m.text}</span>
              <span className="row-sub">
                {m.mine ? "You" : chat.peer} · {time(m.at)}
              </span>
            </li>
          ))}
        </ul>
      )}
      {moved && (
        <button className={`rs-moved ${moved.tone}`} onClick={() => go({ kind: "trade", key: id })}>
          <span className="rs-moved-mark" aria-hidden>
            <Icon name={moved.tone === "ok" ? "check" : "bell"} size={18} stroke={2.4} />
          </span>
          <span className="grow rs-two">
            <b>{moved.title}</b>
            <span className="row-sub">{moved.sub}</span>
          </span>
          <Icon name="chevron" size={16} />
        </button>
      )}
      {chat && misses >= QUIET_MISSES && <p className="rs-calm">{misses >= LOUD_MISSES ? "Can't reach RoboSats right now. Your trade is safe; trying again." : "Reconnecting… your trade is safe."}</p>}
      <div ref={end} />
      <div className="rs-compose">
        <textarea className="pos-field rs-text" rows={2} maxLength={2000} placeholder="Message" value={text} onChange={(e) => setText(e.target.value)} aria-label="Message" />
        <button className="btn primary" disabled={busy || !text.trim() || trade?.brief.open === false} onClick={send} aria-label="Send message">
          {busy ? "…" : "Send"}
        </button>
      </div>
      <p className="fr-note" style={{ textAlign: "center" }}>
        Only the two of you can read this. Never pay or confirm because of a message from anyone else. New messages show within a quarter of a minute.
      </p>
    </Sheet>
  );
}

// ── the list of trades ──────────────────────────────────────────────────────

function statusWords(status: number, maker: boolean): string {
  switch (status) {
    case S.bond:
      return "Bond not held yet";
    case S.up:
      return "Up, waiting to be taken";
    case S.paused:
      return "Paused";
    case S.taking:
      return maker ? "Being taken" : "Bond not held yet";
    case S.cancelled:
    case S.called:
      return "Cancelled";
    case S.expired:
      return "Ran out of time";
    case S.both:
    case S.escrow:
    case S.invoice:
      return "Getting ready";
    case S.chat:
      return "Under way";
    case S.sent:
      return "Money sent, waiting to confirm";
    case S.dispute:
    case S.judged:
      return "In dispute";
    case S.paying:
      return "Paying out";
    case S.done:
      return "Finished";
    case S.failed:
      return "Payout needs a new invoice";
    default:
      return "Dispute decided";
  }
}

function Trades({ go }: { go: (v: View) => void }) {
  const close = useWallet((s) => s.close);
  const robo = useTrade((s) => s.robo);
  const [busy, run] = useBusy();
  const trades = robo?.trades ?? [];
  const row = (t: (typeof trades)[number]) => (
    <button className="cell hh-offer" key={t.key} onClick={() => go({ kind: "trade", key: t.key })}>
      <Avatar nick={t.peer || t.coordinator} />
      <span className="grow hh-trader-text">
        <span className="hh-login">
          {t.maker && !t.peer ? "Your offer" : `${t.open ? (t.selling ? "Selling to" : "Buying from") : t.status === S.done ? (t.selling ? "Sold to" : "Bought from") : "With"} ${t.peer || "…"}`}
        </span>
        <span className="row-sub one-line">{statusWords(t.status, t.maker)}</span>
        <span className="row-sub one-line">
          {local(new Date(t.started * 1000)).toLocaleDateString(undefined, { month: "short", day: "numeric" })} · {t.coordinator}
        </span>
      </span>
      <span className="hh-price">
        <span className="hh-premium">{t.amount !== null ? money(t.amount, t.currency, 0) : `${money(t.low ?? 0, t.currency, 0)}–${money(t.high ?? 0, t.currency, 0)}`}</span>
        {t.sats > 0 && <span className="row-sub num">{formatSats(t.sats)} sats</span>}
      </span>
    </button>
  );
  const open = trades.filter((t) => t.open);
  const past = trades.filter((t) => !t.open);
  return (
    <Sheet
      title="Your trades"
      left={
        <button className="text-button" onClick={() => go({ kind: "offers", selling: false })}>
          Offers
        </button>
      }
      right={
        <button className="text-button" onClick={close}>
          Done
        </button>
      }
    >
      {trades.length === 0 && <p className="hh-empty">No trades yet.</p>}
      {open.length > 0 && (
        <>
          <div className="group-label">Open</div>
          <div className="group hh-offers">{open.map(row)}</div>
        </>
      )}
      {past.length > 0 && (
        <>
          <div className="group-label">Finished</div>
          <div className="group hh-offers">{past.map(row)}</div>
          <div className="hh-actions">
            <button
              className="text-button"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  if (!(await confirmDialog("Clear the finished trades from this list? Open ones stay."))) return;
                  const a = await api();
                  let view = robo;
                  for (const t of past) view = await a.roboForget(t.key);
                  if (view) useTrade.getState().setRobo(view);
                })
              }
            >
              Clear finished trades
            </button>
          </div>
        </>
      )}
      <p className="fr-note" style={{ textAlign: "center" }}>
        Trades are kept on this phone only. They aren't in your backup and don't follow you to another device.
      </p>
    </Sheet>
  );
}

// ── the sheet ───────────────────────────────────────────────────────────────

export function RoboSatsSheet({ side, page, trade, back }: { side?: "buy" | "sell"; page?: "trades" | "post"; trade?: string; back?: "bond" | "escrow" }) {
  const first: View = trade ? { kind: "trade", key: trade, back } : page === "trades" ? { kind: "trades" } : page === "post" ? { kind: "post", selling: side === "sell" } : { kind: "offers", selling: side === "sell" };
  const [view, go] = useState<View>(first);
  useEffect(() => {
    void useTrade.getState().loadRobo().catch(() => {});
    // Closing the screen lets Tor stop, unless a trade is open.
    return () => {
      void api()
        .then((a) => a.roboLeave())
        .catch(() => {});
      void useTrade.getState().loadRobo().catch(() => {});
    };
  }, []);

  if (view.kind === "trades") return <Trades go={go} />;
  // One gate for every screen that talks to RoboSats, so moving between them doesn't reconnect.
  const what = view.kind === "post" ? "Fetching today's price" : view.kind === "trade" ? "Fetching your trade" : view.kind === "chat" ? "Fetching the chat" : "Fetching offers";
  return (
    <Connected what={what}>
      {view.kind === "offer" ? (
        <OfferPage key={`${view.offer.alias}/${view.offer.id}`} offer={view.offer} selling={view.selling} go={go} />
      ) : view.kind === "post" ? (
        <Post selling={view.selling} go={go} />
      ) : view.kind === "trade" ? (
        <TradePage key={view.key} id={view.key} go={go} back={view.back} />
      ) : view.kind === "held" ? (
        <HeldInfo onBack={() => go({ kind: "trade", key: view.key })} />
      ) : view.kind === "chat" ? (
        <Chat key={view.key} id={view.key} go={go} />
      ) : (
        <Offers key={String(view.selling)} selling={view.selling} go={go} />
      )}
    </Connected>
  );
}
