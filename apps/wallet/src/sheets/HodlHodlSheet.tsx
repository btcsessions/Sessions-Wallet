import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { HodlMessage, HodlOffer, HodlTrade, HodlTrader } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { Sheet, useBusy, useSecureScreen } from "../components/ui";
import { errorText, formatSats } from "../format";
import { EscrowArt, premiumText } from "../modules/HodlHodlModule";
import { useWallet } from "../state/store";
import { HODL_CURRENCY, useTrade } from "../state/trade";

type View = { kind: "offers" } | { kind: "connect"; then?: View } | { kind: "offer"; id: string } | { kind: "trade"; id: string } | { kind: "trades" } | { kind: "chat"; id: string };

/** Currencies offered in the picker. Any other can be typed in. */
const CURRENCIES = ["CAD", "USD", "EUR", "GBP", "AUD", "CHF", "MXN", "BRL", "JPY"];
/** A trade on screen asks again this often (Hodl Hodl's own advice is every one to three minutes). */
const TRADE_EVERY = 60_000;

/** Money in a currency, with its sign where the phone knows one. */
function money(amount: number, currency: string, digits = 2): string {
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency, minimumFractionDigits: digits, maximumFractionDigits: digits }).format(amount);
  } catch {
    return `${amount.toFixed(digits)} ${currency}`;
  }
}

/** "98%" from a share of 1; a dash before a first rating. */
function ratingText(t: HodlTrader): string {
  return t.rating === null ? "New" : `${Math.round(t.rating * 100)}%`;
}

function Avatar({ trader, size = 44 }: { trader: HodlTrader; size?: number }) {
  const tones = ["a", "b", "c", "d", "e"];
  let sum = 0;
  for (const ch of trader.login) sum += ch.charCodeAt(0);
  return (
    <span className={`hh-avatar ${tones[sum % tones.length]}`} style={{ width: size, height: size, fontSize: Math.round(size * 0.5) }} aria-hidden>
      {(trader.login[0] ?? "?").toUpperCase()}
      {trader.online === "online" && <i />}
    </span>
  );
}

function Standing({ trader }: { trader: HodlTrader }) {
  return (
    <span className="hh-standing">
      <Icon name="star" size={12} />
      {ratingText(trader)} · {trader.trades} {trader.trades === 1 ? "trade" : "trades"}
      {trader.verified && (
        <span className="hh-verified">
          <Icon name="check" size={11} stroke={3} />
          Verified
        </span>
      )}
    </span>
  );
}

function TraderCard({ trader, right }: { trader: HodlTrader; right?: React.ReactNode }) {
  return (
    <div className="hh-trader">
      <Avatar trader={trader} />
      <span className="grow hh-trader-text">
        <span className="hh-login">{trader.login}</span>
        <Standing trader={trader} />
      </span>
      {right}
    </div>
  );
}

/** Left of the time allowed, counting down between answers. */
function useCountdown(seconds: number | null, since: number): number | null {
  const [, tick] = useState(0);
  useEffect(() => {
    if (seconds === null) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [seconds, since]);
  return seconds === null ? null : Math.max(0, seconds - Math.floor((Date.now() - since) / 1000));
}

function clock(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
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

// ── connect ─────────────────────────────────────────────────────────────────

function Connect({ onDone, onCancel }: { onDone: () => void; onCancel: () => void }) {
  const { hodl, setHodl } = useTrade();
  const { accounts, notify, open } = useWallet();
  const onchain = accounts.filter((a) => a.rail === "onchain");
  const [apiKey, setApiKey] = useState("");
  const [signatureKey, setSignatureKey] = useState("");
  const [account, setAccount] = useState(hodl?.account ?? onchain[0]?.id ?? "");
  const [understood, setUnderstood] = useState(false);
  const [busy, run] = useBusy();
  useSecureScreen(true);

  const ready = apiKey.trim() !== "" && understood && !!hodl?.backupOk && (signatureKey.trim() === "" || account !== "");
  const paste = async (set: (v: string) => void) => {
    try {
      set((await navigator.clipboard.readText()).trim());
    } catch {
      notify("error", "Couldn't read the clipboard. Tap the field and paste.");
    }
  };
  const connect = () =>
    run(async () => {
      const a = await api();
      let view = await a.hodlConnect({ apiKey, signatureKey, understood });
      if (signatureKey.trim() !== "" && account) view = await a.hodlSetPrefs(account, null);
      setHodl(view);
      notify("ok", view.login ? `Connected as ${view.login}` : "Connected");
      onDone();
    });
  const keysPage = () => run(async () => (await api()).hodlOpen(hodl?.keysPage ?? "https://accounts.hodlhodl.com/accounts/edit"));
  const field = { autoComplete: "off", autoCapitalize: "off", autoCorrect: "off", spellCheck: false };

  return (
    <Sheet
      title="Hodl Hodl"
      left={
        <button className="text-button" onClick={onCancel}>
          Cancel
        </button>
      }
    >
      <h2 className="fr-heading bw-heading">Connect once</h2>
      <p className="fr-note bw-lede">Signing in on Hodl Hodl's site doesn't connect the wallet. The wallet connects with a key you copy across.</p>
      <ol className="hh-how">
        <li>
          <span>
            Open your Hodl Hodl account settings and go to <strong>API access</strong>.
          </span>
          <button className="btn small" disabled={busy} onClick={keysPage}>
            Open
            <Icon name="external" size={14} />
          </button>
        </li>
        <li>
          <span>
            Copy the <strong>API key</strong> there.
          </span>
        </li>
        <li>
          <span>
            Come back and tap <strong>Paste</strong> below, then <strong>Connect</strong>.
          </span>
        </li>
      </ol>

      <div className="group">
        <label className="cell hh-key">
          <Icon name="key" size={18} />
          <input {...field} type="password" placeholder="Your API key" maxLength={256} value={apiKey} onChange={(e) => setApiKey(e.target.value.trim())} />
          <button type="button" className="btn small" onClick={() => void paste(setApiKey)}>
            Paste
          </button>
        </label>
        <label className="cell hh-key">
          <Icon name="shield" size={18} />
          <input {...field} type="password" placeholder="Signature key (optional)" maxLength={256} value={signatureKey} onChange={(e) => setSignatureKey(e.target.value.trim())} />
          <button type="button" className="btn small" onClick={() => void paste(setSignatureKey)}>
            Paste
          </button>
        </label>
        {signatureKey.trim() !== "" && (
          <label className="cell">
            <span className="grow">Receive in</span>
            <select className="hh-select" value={account} onChange={(e) => setAccount(e.target.value)}>
              {onchain.length === 0 && <option value="">No on-chain account</option>}
              {onchain.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>
      <p className="group-note">
        {signatureKey.trim() !== ""
          ? "With the signature key, every trade pays out to a new address of that account. That key is what names where a trade pays out, so it gives this app direct access to the coins you buy. It is sealed on this device."
          : "Without the signature key, coins you buy go to the one address saved in your Hodl Hodl account. Add it and every trade pays out to a new address of this wallet."}
      </p>

      <div className="fr-points">
        <div>
          <span className="fr-point a" aria-hidden>
            <Icon name="lock" size={24} stroke={1.9} />
          </span>
          <span>Keys sealed on this device</span>
        </div>
        <div>
          <span className="fr-point hh-green" aria-hidden>
            <Icon name="shield" size={24} stroke={1.9} />
          </span>
          <span>Coins wait in escrow</span>
        </div>
        <div>
          <span className="fr-point c" aria-hidden>
            <Icon name="check" size={24} stroke={2.2} />
          </span>
          <span>{hodl?.backupOk ? "Your backup is confirmed" : "Needs a backup first"}</span>
        </div>
      </div>

      {hodl && !hodl.backupOk ? (
        <div className="group">
          <button className="cell" onClick={() => open({ name: "settings", page: "backup" })}>
            <span className="grow">Back up this wallet first</span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
      ) : (
        <label className="hh-understood">
          <input type="checkbox" checked={understood} onChange={(e) => setUnderstood(e.target.checked)} />
          <span>If I lose my backup, I lose the coins in a trade.</span>
        </label>
      )}

      <button className="btn primary block" disabled={!ready || busy} onClick={connect}>
        Connect
      </button>
      <p className="fr-note" style={{ textAlign: "center" }}>
        The key expires after a year. Hodl Hodl isn't open to the US.
      </p>
    </Sheet>
  );
}

// ── offers ──────────────────────────────────────────────────────────────────

function Offers({ go }: { go: (v: View) => void }) {
  const { hodl, setHodl } = useTrade();
  const close = useWallet((s) => s.close);
  const [currency, setCurrency] = useState(hodl?.currency ?? HODL_CURRENCY);
  const [amount, setAmount] = useState("");
  const [asked, setAsked] = useState<number | null>(null);
  const [method, setMethod] = useState("");
  const [offers, setOffers] = useState<HodlOffer[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Typing an amount asks once the typing stops.
  useEffect(() => {
    const n = Number(amount);
    const t = setTimeout(() => setAsked(amount.trim() !== "" && Number.isFinite(n) && n > 0 ? n : null), 700);
    return () => clearTimeout(t);
  }, [amount]);

  useEffect(() => {
    let alive = true;
    setOffers(null);
    setError(null);
    api()
      .then((a) => a.hodlOffers({ currency, amount: asked }))
      .then((list) => alive && setOffers(list))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [currency, asked]);

  const pick = (code: string) => {
    setCurrency(code);
    setMethod("");
    // Remembered for the tile and for next time.
    api()
      .then((a) => a.hodlSetPrefs(null, code))
      .then(setHodl)
      .catch(() => {});
  };
  const methods = useMemo(() => Array.from(new Set((offers ?? []).flatMap((o) => o.instructions.map((i) => i.method)))).sort((a, b) => a.localeCompare(b)), [offers]);
  const shown = (offers ?? []).filter((o) => method === "" || o.instructions.some((i) => i.method === method));
  const codes = CURRENCIES.includes(currency) ? CURRENCIES : [currency, ...CURRENCIES];

  return (
    <Sheet
      title="Hodl Hodl"
      left={
        <button className="text-button" onClick={close}>
          Close
        </button>
      }
      right={
        hodl?.connected ? (
          <button className="text-button" onClick={() => go({ kind: "trades" })}>
            Trades
          </button>
        ) : (
          <button className="text-button" onClick={() => go({ kind: "connect", then: { kind: "offers" } })}>
            Connect
          </button>
        )
      }
    >
      <div className="hh-filters">
        <label className="hh-chip on">
          <span className="visually-hidden">Currency</span>
          <select value={currency} onChange={(e) => pick(e.target.value)}>
            {codes.map((c) => (
              <option key={c} value={c}>
                {c}
              </option>
            ))}
          </select>
          <span className="hh-caret" aria-hidden><Icon name="chevron" size={13} stroke={2.4} /></span>
        </label>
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
          <span className="hh-caret" aria-hidden><Icon name="chevron" size={13} stroke={2.4} /></span>
        </label>
        <label className={`hh-chip amount ${amount ? "on" : ""}`}>
          <span className="visually-hidden">Amount in {currency}</span>
          <input inputMode="decimal" placeholder="Amount" maxLength={10} value={amount} onChange={(e) => setAmount(e.target.value.replace(/[^0-9.]/g, ""))} />
        </label>
      </div>

      <div className="hh-list-head">
        <span className="group-label" style={{ margin: 0 }}>
          Selling bitcoin
        </span>
        <span className="row-sub">{offers ? `${shown.length} ${shown.length === 1 ? "offer" : "offers"}` : ""}</span>
      </div>

      {error ? (
        <p className="hh-empty">{error}</p>
      ) : offers === null ? (
        <p className="hh-empty">Asking Hodl Hodl…</p>
      ) : shown.length === 0 ? (
        <p className="hh-empty">No one is selling for {currency}{method ? ` by ${method}` : ""}{asked ? ` at that amount` : ""} right now.</p>
      ) : (
        <div className="group hh-offers">
          {shown.map((o, i) => (
            <button key={o.id} className="cell hh-offer" onClick={() => go({ kind: "offer", id: o.id })}>
              <Avatar trader={o.trader} />
              <span className="grow hh-trader-text">
                <span className="hh-login">{o.trader.login}</span>
                <Standing trader={o.trader} />
                <span className="row-sub one-line">{(method ? [method] : o.instructions.slice(0, 2).map((x) => x.method)).join(", ")}{!method && o.instructions.length > 2 ? ` +${o.instructions.length - 2}` : ""}</span>
              </span>
              <span className="hh-price">
                <span className={`hh-premium ${i === 0 && o.premiumPercent !== null ? "best" : ""}`}>{o.premiumPercent !== null ? premiumText(o.premiumPercent) : money(o.price, o.currency, 0)}</span>
                <span className="row-sub">
                  {money(o.min, o.currency, 0)} – {money(o.max, o.currency, 0)}
                </span>
              </span>
            </button>
          ))}
        </div>
      )}
      <p className="fr-note" style={{ textAlign: "center" }}>
        Offers from Hodl Hodl, cheapest first. Percentages are over the market price.
      </p>
    </Sheet>
  );
}

// ── one offer ───────────────────────────────────────────────────────────────

function OfferPage({ id, go }: { id: string; go: (v: View) => void }) {
  const { hodl, setHodl } = useTrade();
  const { accounts, notify } = useWallet();
  const onchain = accounts.filter((a) => a.rail === "onchain");
  const [offer, setOffer] = useState<HodlOffer | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [amount, setAmount] = useState("");
  const [instruction, setInstruction] = useState("");
  const [account, setAccount] = useState(hodl?.account ?? onchain[0]?.id ?? "");
  const [busy, run] = useBusy();

  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.hodlOffer(id))
      .then((o) => {
        if (!alive) return;
        setOffer(o);
        setInstruction(o.instructions[0]?.id ?? "");
        const start = [500, 250, 100].find((n) => n >= o.min && n <= o.max) ?? o.min;
        setAmount(String(start));
      })
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [id]);

  if (error || !offer) {
    return (
      <Sheet
        title="Buy"
        left={
          <button className="text-button" onClick={() => go({ kind: "offers" })}>
            Back
          </button>
        }
      >
        <p className="hh-empty">{error ?? "Asking Hodl Hodl…"}</p>
      </Sheet>
    );
  }

  const value = Number(amount);
  const valid = amount.trim() !== "" && Number.isFinite(value) && value >= offer.min && value <= offer.max;
  const sats = valid ? Math.floor((value / offer.price) * 100_000_000) : null;
  const chips = [100, 250, 500, 1000, 2500].filter((n) => n >= offer.min && n <= offer.max).slice(0, 4);
  const t = offer.trader;
  const facts = [
    t.online === "online" ? "Online now" : t.online === "recently_online" ? "Online lately" : "Offline",
    t.averageReleaseMinutes !== null ? `Releases in about ${Math.max(1, t.averageReleaseMinutes)} min` : null,
    t.blockedBy > 0 ? `Blocked by ${t.blockedBy}` : null,
  ].filter(Boolean);

  const start = () =>
    run(async () => {
      if (!hodl?.connected) {
        go({ kind: "connect", then: { kind: "offer", id } });
        return;
      }
      const a = await api();
      if (hodl.hasSignatureKey) {
        if (!account) throw new Error("Pick the account to receive into");
        if (account !== hodl.account) setHodl(await a.hodlSetPrefs(account, null));
      }
      const method = offer.instructions.find((i) => i.id === instruction)?.method ?? "the seller's way";
      const ok = await confirmDialog(`Start a trade to buy ${money(value, offer.currency)} of bitcoin from ${t.login}, paying by ${method}? The seller then locks the coins in escrow. Pay only when this wallet says they are locked.`, { ok: "Start trade" });
      if (!ok) return;
      const trade = await a.hodlStart(offer.id, instruction, Math.round(value * 100));
      notify("ok", "Trade started");
      void useTrade.getState().loadHodl(true).catch(() => {});
      go({ kind: "trade", id: trade.id });
    });

  return (
    <Sheet
      title="Buy"
      left={
        <button className="text-button" onClick={() => go({ kind: "offers" })}>
          Back
        </button>
      }
    >
      <TraderCard trader={t} right={<span className="hh-premium best">{offer.premiumPercent !== null ? premiumText(offer.premiumPercent) : ""}</span>} />
      <p className="hh-facts">{facts.join(" · ")}</p>

      <div className="hh-amount">
        <label>
          <span className="visually-hidden">Amount in {offer.currency}</span>
          <input inputMode="decimal" maxLength={10} value={amount} onChange={(e) => setAmount(e.target.value.replace(/[^0-9.]/g, ""))} aria-invalid={!valid} />
          <span className="hh-amount-code">{offer.currency}</span>
        </label>
        <div className="hh-amount-sats">
          {sats !== null ? (
            <>
              <Icon name="coins" size={14} />
              about {formatSats(sats)} sats, before fees
            </>
          ) : (
            `${money(offer.min, offer.currency, 0)} to ${money(offer.max, offer.currency, 0)}`
          )}
        </div>
      </div>
      {chips.length > 1 && (
        <div className="hh-chips" role="group" aria-label="Amount">
          {chips.map((n) => (
            <button key={n} className={`btn ${value === n ? "primary" : ""}`} aria-pressed={value === n} onClick={() => setAmount(String(n))}>
              {money(n, offer.currency, 0)}
            </button>
          ))}
        </div>
      )}

      <div className="group">
        <label className="cell">
          <span className="grow">Pay with</span>
          {offer.instructions.length > 1 ? (
            <select className="hh-select" value={instruction} onChange={(e) => setInstruction(e.target.value)}>
              {offer.instructions.map((i) => (
                <option key={i.id} value={i.id}>
                  {i.method}
                </option>
              ))}
            </select>
          ) : (
            <span className="value">{offer.instructions[0]?.method ?? "Not said"}</span>
          )}
        </label>
        <div className="cell">
          <span className="grow">Pay within</span>
          <span className="value">{offer.paymentWindowMinutes} minutes</span>
        </div>
        <div className="cell">
          <span className="grow">Price</span>
          <span className="value num">{money(offer.price, offer.currency, 0)}</span>
        </div>
        {hodl?.connected && hodl.hasSignatureKey ? (
          <label className="cell">
            <span className="grow">Receive in</span>
            <select className="hh-select" value={account} onChange={(e) => setAccount(e.target.value)}>
              {onchain.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name} · new address
                </option>
              ))}
            </select>
          </label>
        ) : (
          hodl?.connected && (
            <div className="cell">
              <span className="grow">Receive at</span>
              <span className="value">Your Hodl Hodl address</span>
            </div>
          )
        )}
      </div>
      {(offer.title || offer.description) && (
        <details className="hh-terms">
          <summary>
            The seller's terms
            <span className="hh-caret" aria-hidden><Icon name="chevron" size={14} stroke={2.4} /></span>
          </summary>
          {offer.title && <p className="hh-terms-title">{offer.title}</p>}
          {offer.description && <p>{offer.description}</p>}
        </details>
      )}

      <button className="btn primary block" disabled={!valid || !instruction || busy} onClick={start}>
        {hodl?.connected ? "Start trade" : "Connect to start"}
      </button>
      <p className="fr-note" style={{ textAlign: "center" }}>
        The seller's payment details appear once the trade starts. The coins count as locked after {offer.confirmations} {offer.confirmations === 1 ? "confirmation" : "confirmations"}.
      </p>
    </Sheet>
  );
}

// ── a trade ─────────────────────────────────────────────────────────────────

const STATUS: Record<string, string> = {
  pending: "Setting up",
  depositing: "Seller is locking the coins",
  in_progress: "Waiting for your payment",
  paid: "Waiting for the seller",
  completed: "Done",
  canceled: "Cancelled",
  disputed: "In dispute",
  resolved: "Dispute settled",
};

function Step({ state, title, sub, children }: { state: "done" | "now" | "todo"; title: string; sub?: string | null; children?: React.ReactNode }) {
  return (
    <li className={`hh-step ${state}`}>
      <span className="hh-step-rail" aria-hidden>
        <i>{state === "done" && <Icon name="check" size={15} stroke={3} />}</i>
      </span>
      <span className="hh-step-body">
        <span className="hh-step-title">{title}</span>
        {sub && <span className="row-sub">{sub}</span>}
        {children}
      </span>
    </li>
  );
}

function TradePage({ id, go }: { id: string; go: (v: View) => void }) {
  const { hodl } = useTrade();
  const { accounts, notify, close } = useWallet();
  const [trade, setTrade] = useState<HodlTrade | null>(null);
  const [since, setSince] = useState(Date.now());
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const alive = useRef(true);

  const took = useCallback((t: HodlTrade) => {
    if (!alive.current) return;
    setTrade((was) => {
      // Finished since last asked: the tile's count of open trades is out of date.
      if (was && was.status !== t.status && ["completed", "canceled", "resolved"].includes(t.status)) void useTrade.getState().loadHodl(true).catch(() => {});
      return t;
    });
    setSince(Date.now());
    setError(null);
  }, []);
  const refresh = useCallback(
    () =>
      api()
        .then((a) => a.hodlTrade(id))
        .then(took)
        .catch((e) => alive.current && setError(errorText(e))),
    [id, took],
  );
  const over = trade ? ["completed", "canceled", "resolved"].includes(trade.status) : false;
  useEffect(() => {
    alive.current = true;
    void refresh();
    return () => {
      alive.current = false;
    };
  }, [refresh]);
  useEffect(() => {
    if (over) return;
    const t = setInterval(() => void refresh(), TRADE_EVERY);
    return () => clearInterval(t);
  }, [refresh, over]);

  const payLeft = useCountdown(trade?.status === "in_progress" ? (trade.paymentSecondsLeft ?? null) : null, since);
  const depositLeft = useCountdown(trade && ["pending", "depositing"].includes(trade.status) ? (trade.depositSecondsLeft ?? null) : null, since);

  const back = (
    <button className="text-button" onClick={() => (hodl?.connected ? go({ kind: "trades" }) : close())}>
      Trades
    </button>
  );
  if (!trade) {
    return (
      <Sheet title="Trade" left={back}>
        <p className="hh-empty">{error ?? "Asking Hodl Hodl…"}</p>
      </Sheet>
    );
  }

  const them = trade.counterparty;
  const name = them.login || "The seller";
  const site = () => run(async () => (await api()).hodlOpen(hodl?.site ?? "https://hodlhodl.com"));
  const sats = trade.toBuyerSat ?? trade.volumeSat;
  const into = accounts.find((a) => a.id === trade.account)?.name;
  const where = into ?? (trade.addressOurs === null && trade.releaseAddress ? "your Hodl Hodl address" : "your wallet");
  const value = `${trade.value} ${trade.currency}`;

  if (trade.role !== "buyer") {
    return (
      <Sheet title="Trade" left={back}>
        <TraderCard trader={them} right={<span className="hh-state">{STATUS[trade.status] ?? trade.status}</span>} />
        <p className="hh-empty">You're selling in this trade. Selling isn't in the wallet yet: finish it on Hodl Hodl.</p>
        <button className="btn primary block" disabled={busy} onClick={site}>
          Open Hodl Hodl
          <Icon name="external" size={16} />
        </button>
      </Sheet>
    );
  }

  const stage = { pending: 0, depositing: 1, in_progress: 2, paid: 3, completed: 4 }[trade.status as "pending"] ?? -1;
  const at = (n: number): "done" | "now" | "todo" => (stage > n ? "done" : stage === n ? "now" : "todo");
  const locked = trade.escrow.depositedSat >= trade.volumeSat && trade.volumeSat > 0;
  const danger = trade.escrowOk === false ? trade.escrowNote : trade.addressOurs === false ? "Hodl Hodl shows a different address for the coins than the one this wallet gave. Don't pay. Cancel the trade and check your Hodl Hodl account." : null;

  const paid = () =>
    run(async () => {
      if (!(await confirmDialog(`Have you sent ${value} to ${name}? Only say so once the money has left your bank: this can't be taken back.`, { ok: "Yes, I've paid" }))) return;
      took(await (await api()).hodlPaid(id));
      notify("ok", `${name} has been told`);
    });
  const cancel = () =>
    run(async () => {
      if (!(await confirmDialog(stage >= 2 ? "Cancel this trade? Only cancel if you have NOT sent any money." : "Cancel this trade?", { ok: "Cancel trade", danger: true }))) return;
      took(await (await api()).hodlCancel(id));
      notify("ok", "Trade cancelled");
      void useTrade.getState().loadHodl(true).catch(() => {});
    });

  const head =
    trade.status === "completed" ? (
      <div className="hh-done">
        <span className="hh-done-mark" aria-hidden>
          <Icon name="check" size={52} stroke={2.2} />
        </span>
        <h2>Bought</h2>
        <p>
          {formatSats(sats)} sats {trade.escrow.releaseTxid ? "are on their way to" : "were released to"} {where}.
        </p>
      </div>
    ) : (
      <div className="hh-trade-head">
        <EscrowArt size={60} lit={[true, true, true]} />
        <span className="grow hh-trader-text">
          <span className="hh-sats">{formatSats(sats)} sats</span>
          <span className={`hh-lock-line ${locked && stage >= 2 ? "ok" : ""}`}>{["canceled", "disputed", "resolved"].includes(trade.status) ? STATUS[trade.status] : locked && stage >= 2 ? "Locked in escrow" : "Not locked yet"}</span>
        </span>
        {payLeft !== null && (
          <span className="hh-timer">
            <span className="num">
              <Icon name="clock" size={14} stroke={2.2} />
              {clock(payLeft)}
            </span>
            <span className="row-sub">left to pay</span>
          </span>
        )}
      </div>
    );

  return (
    <Sheet
      title={`Buying ${value}`}
      left={back}
      right={
        !over ? (
          <button className="text-button" disabled={busy} onClick={() => run(async () => void (await refresh()))}>
            Refresh
          </button>
        ) : undefined
      }
    >
      {head}
      {danger && (
        <p className="hh-danger" role="alert">
          {danger}
        </p>
      )}
      {error && <p className="hh-empty">{error}</p>}

      {trade.status === "canceled" || trade.status === "disputed" || trade.status === "resolved" ? (
        <>
          <TraderCard trader={them} right={<span className="hh-state">{STATUS[trade.status]}</span>} />
          <p className="hh-empty">
            {trade.status === "canceled"
              ? "This trade was cancelled. Nothing more happens to it."
              : trade.status === "disputed"
                ? "This trade is in dispute. Hodl Hodl settles disputes on its own site: answer there."
                : "Hodl Hodl settled this trade's dispute. See its site for how."}
          </p>
        </>
      ) : trade.status === "completed" ? (
        <>
          <TraderCard
            trader={them}
            right={
              <button className="btn small" disabled={busy} onClick={site}>
                <Icon name="star" size={14} />
                Rate
              </button>
            }
          />
          <div className="group">
            <div className="cell">
              <span className="grow">Paid</span>
              <span className="value">{value}</span>
            </div>
            {trade.paymentMethod && (
              <div className="cell">
                <span className="grow">By</span>
                <span className="value">{trade.paymentMethod}</span>
              </div>
            )}
          </div>
        </>
      ) : (
        <ol className="hh-steps">
          <Step
            state={at(0)}
            title="Escrow checked"
            sub={stage > 0 ? "A 2-of-3, and its address matches" : trade.escrowOk === null ? `Waiting for ${name} to open it` : trade.escrowOk ? (trade.escrow.youConfirmed ? `Waiting for ${name}` : "Checked. Telling Hodl Hodl…") : "It didn't pass"}
          />
          <Step
            state={at(1)}
            title={stage > 1 ? `Coins locked by ${name}` : `${name} locks the coins`}
            sub={stage === 1 ? `${trade.escrow.confirmations} of ${trade.confirmationsNeeded} ${trade.confirmationsNeeded === 1 ? "confirmation" : "confirmations"}${depositLeft !== null ? ` · ${clock(depositLeft)} left` : ""}` : stage > 1 ? `${trade.escrow.confirmations} ${trade.escrow.confirmations === 1 ? "confirmation" : "confirmations"}` : null}
          />
          <Step state={at(2)} title={stage > 2 ? "Payment sent" : `Send ${value}${trade.paymentMethod ? ` by ${trade.paymentMethod}` : ""}`} sub={stage < 2 ? "Not yet: wait for the coins to be locked" : null}>
            {stage === 2 && (
              <span className="hh-pay">
                <span className="hh-pay-row">
                  <span className="hh-pay-text">
                    <span className="row-sub">Send</span>
                    <span className="hh-pay-value">{value}</span>
                  </span>
                  <button className="icon-button" aria-label="Copy the amount" onClick={() => void copy(trade.value, "Amount")}>
                    <Icon name="copy" size={18} />
                  </button>
                </span>
                <span className="hh-pay-row">
                  <span className="hh-pay-text">
                    <span className="row-sub">{name}'s instructions</span>
                    <span className="hh-pay-details">{trade.paymentDetails ?? "None given. Ask in the chat."}</span>
                  </span>
                  {trade.paymentDetails && (
                    <button className="icon-button" aria-label="Copy the instructions" onClick={() => void copy(trade.paymentDetails ?? "", "Instructions")}>
                      <Icon name="copy" size={18} />
                    </button>
                  )}
                </span>
              </span>
            )}
          </Step>
          <Step state={at(3)} title={`${name} confirms your payment`} sub={stage === 3 ? (them.averageReleaseMinutes !== null ? `Usually within ${Math.max(1, them.averageReleaseMinutes)} minutes` : "Then releases the coins") : null} />
          <Step state={at(4)} title={`Coins arrive in ${where}`} sub={trade.addressOurs === null && trade.releaseAddress ? `${trade.releaseAddress.slice(0, 10)}…${trade.releaseAddress.slice(-6)}` : null} />
        </ol>
      )}

      <div className="hh-actions">
        {stage === 2 && (
          <button className="btn primary block" disabled={busy || !!danger || !locked} onClick={paid}>
            I've paid
          </button>
        )}
        {trade.status === "completed" && (
          <button className="btn primary block" onClick={close}>
            Done
          </button>
        )}
        {!["completed", "canceled"].includes(trade.status) && (
          <button className="btn block" onClick={() => go({ kind: "chat", id })}>
            <Icon name="chat" size={17} />
            Chat with {name}
          </button>
        )}
        {(stage === 3 || trade.status === "disputed" || trade.status === "resolved") && (
          <button className="btn block" disabled={busy} onClick={site}>
            Open Hodl Hodl
            <Icon name="external" size={16} />
          </button>
        )}
        {trade.canBeCanceled && !over && (
          <button className="text-button hh-cancel" disabled={busy} onClick={cancel}>
            Cancel trade
          </button>
        )}
      </div>
    </Sheet>
  );
}

// ── the chat ────────────────────────────────────────────────────────────────

function Chat({ id, go }: { id: string; go: (v: View) => void }) {
  const hodl = useTrade((s) => s.hodl);
  const [lines, setLines] = useState<HodlMessage[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const load = useCallback(
    () =>
      api()
        .then((a) => a.hodlChat(id))
        .then((l) => {
          setLines(l);
          setError(null);
        })
        .catch((e) => setError(errorText(e))),
    [id],
  );
  useEffect(() => {
    void load();
    const t = setInterval(() => void load(), TRADE_EVERY);
    return () => clearInterval(t);
  }, [load]);
  const time = (iso: string) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? "" : d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  };

  return (
    <Sheet
      title="Chat"
      left={
        <button className="text-button" onClick={() => go({ kind: "trade", id })}>
          Back
        </button>
      }
      right={
        <button className="text-button" disabled={busy} onClick={() => run(async () => void (await load()))}>
          Refresh
        </button>
      }
    >
      {error ? (
        <p className="hh-empty">{error}</p>
      ) : lines === null ? (
        <p className="hh-empty">Asking Hodl Hodl…</p>
      ) : lines.length === 0 ? (
        <p className="hh-empty">Nothing said yet.</p>
      ) : (
        <ul className="hh-chat">
          {lines.map((m, i) => {
            const mine = !!hodl?.login && m.author === hodl.login;
            return (
              <li key={i} className={m.fromAdmin ? "admin" : mine ? "mine" : "theirs"}>
                <span className="hh-bubble">{m.text}</span>
                <span className="row-sub">
                  {m.fromAdmin ? "Hodl Hodl" : mine ? "You" : m.author} · {time(m.sentAt)}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      <div className="hh-actions">
        <button className="btn primary block" disabled={busy} onClick={() => run(async () => (await api()).hodlOpen(hodl?.site ?? "https://hodlhodl.com"))}>
          Reply on Hodl Hodl
          <Icon name="external" size={16} />
        </button>
        <p className="fr-note" style={{ textAlign: "center" }}>
          The wallet can read the chat. Writing is done on Hodl Hodl's own site.
        </p>
      </div>
    </Sheet>
  );
}

// ── the list of trades ──────────────────────────────────────────────────────

function Trades({ go }: { go: (v: View) => void }) {
  const [trades, setTrades] = useState<HodlTrade[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.hodlTrades())
      .then((t) => alive && setTrades(t))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, []);
  const open = (trades ?? []).filter((t) => !["completed", "canceled", "resolved"].includes(t.status));
  const past = (trades ?? []).filter((t) => ["completed", "canceled", "resolved"].includes(t.status));
  const row = (t: HodlTrade) => (
    <button key={t.id} className="cell hh-offer" onClick={() => go({ kind: "trade", id: t.id })}>
      <Avatar trader={t.counterparty} />
      <span className="grow hh-trader-text">
        <span className="hh-login">
          {t.role === "buyer" ? "Buying" : "Selling"} {t.value} {t.currency}
        </span>
        <span className="row-sub one-line">
          {t.counterparty.login} · {STATUS[t.status] ?? t.status}
        </span>
      </span>
      <Icon name="chevron" size={16} />
    </button>
  );
  return (
    <Sheet
      title="Trades"
      left={
        <button className="text-button" onClick={() => go({ kind: "offers" })}>
          Offers
        </button>
      }
    >
      {error ? (
        <p className="hh-empty">{error}</p>
      ) : trades === null ? (
        <p className="hh-empty">Asking Hodl Hodl…</p>
      ) : trades.length === 0 ? (
        <p className="hh-empty">No trades yet.</p>
      ) : (
        <>
          {open.length > 0 && (
            <>
              <p className="group-label">Open</p>
              <div className="group hh-offers">{open.map(row)}</div>
            </>
          )}
          {past.length > 0 && (
            <>
              <p className="group-label">Finished</p>
              <div className="group hh-offers">{past.map(row)}</div>
            </>
          )}
        </>
      )}
    </Sheet>
  );
}

/** Hodl Hodl: offers, connecting, one offer, a trade and its chat. */
export function HodlHodlSheet({ page, offer, trade }: { page?: "offers" | "connect" | "trades"; offer?: string; trade?: string }) {
  const close = useWallet((s) => s.close);
  const first: View = trade ? { kind: "trade", id: trade } : offer ? { kind: "offer", id: offer } : page === "connect" ? { kind: "connect" } : page === "trades" ? { kind: "trades" } : { kind: "offers" };
  const [view, go] = useState<View>(first);
  // What's kept may not have been read yet when the sheet is the first thing opened.
  useEffect(() => {
    void useTrade.getState().loadHodl().catch(() => {});
    useTrade.getState().hodlUsed();
  }, []);

  switch (view.kind) {
    case "connect": {
      const then = view.then;
      return <Connect onDone={() => go(then ?? { kind: "offers" })} onCancel={() => (then ? go(then) : first.kind === "connect" ? close() : go({ kind: "offers" }))} />;
    }
    case "offer":
      return <OfferPage key={view.id} id={view.id} go={go} />;
    case "trade":
      return <TradePage key={view.id} id={view.id} go={go} />;
    case "chat":
      return <Chat key={view.id} id={view.id} go={go} />;
    case "trades":
      return <Trades go={go} />;
    default:
      return <Offers go={go} />;
  }
}
