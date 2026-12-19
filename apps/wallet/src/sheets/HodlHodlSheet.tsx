import { readClipboard } from "../clipboard";
import { local } from "../clock";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { HodlMessage, HodlMyInstruction, HodlOffer, HodlPayout, HodlTrade, HodlTrader } from "../api/types";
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
      const text = (await readClipboard()).trim();
      if (text) set(text);
      else notify("error", "There's nothing to paste");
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

/** The id out of a pasted offer link (`https://hodlhodl.com/offers/<id>`), or a bare id. */
export function offerIdFrom(pasted: string): string | null {
  const t = pasted.trim();
  const fromLink = /hodlhodl\.com\/(?:[a-z-]+\/)?offers\/([A-Za-z0-9]{6,40})(?:[/?#]|$)/i.exec(t)?.[1];
  if (fromLink) return fromLink;
  return /^[A-Za-z0-9]{6,40}$/.test(t) ? t : null;
}

/** Which list is showing: people selling (to buy from) or people buying (to sell to). Kept while the sheet is open. */
let lastSide: "sell" | "buy" = "sell";

function Offers({ go }: { go: (v: View) => void }) {
  const { hodl, setHodl } = useTrade();
  const close = useWallet((s) => s.close);
  const [side, setSideState] = useState<"sell" | "buy">(lastSide);
  const setSide = (v: "sell" | "buy") => ((lastSide = v), setSideState(v), setMethod(""));
  // An offer looked up from a pasted link: shown above the list, whichever list it was pasted on.
  const [linked, setLinked] = useState<HodlOffer | null>(null);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [looking, setLooking] = useState(false);
  const [typing, setTyping] = useState(false);
  const [typed, setTyped] = useState("");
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
      .then((a) => a.hodlOffers({ currency, amount: asked, side }))
      .then((list) => alive && setOffers(list))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [currency, asked, side]);

  const lookUp = async (pasted: string) => {
    const id = offerIdFrom(pasted);
    setLinked(null);
    if (!id) return setLinkError("That isn't a Hodl Hodl offer link. It looks like hodlhodl.com/offers/…");
    setLinkError(null);
    setLooking(true);
    try {
      setLinked(await (await api()).hodlOffer(id));
    } catch (e) {
      setLinkError(errorText(e));
    } finally {
      setLooking(false);
    }
  };
  const paste = async () => {
    let text = "";
    try {
      text = await readClipboard();
    } catch {
      /* no clipboard access: ask for it to be typed */
    }
    // Nothing to read (or the phone didn't allow it): a box to paste into.
    if (!offerIdFrom(text)) return setTyping(true);
    await lookUp(text);
  };

  const pick = (code: string) => {
    setCurrency(code);
    setMethod("");
    // Remembered for the tile and for next time.
    api()
      .then((a) => a.hodlSetPrefs(null, code))
      .then(setHodl)
      .catch(() => {});
  };
  const methods = useMemo(() => Array.from(new Set((offers ?? []).flatMap(methodsOf))).sort((a, b) => a.localeCompare(b)), [offers]);
  const shown = (offers ?? []).filter((o) => method === "" || methodsOf(o).includes(method));
  const selling = side === "buy";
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
      <div className="segmented hh-sides" role="radiogroup" aria-label="Buy or sell">
        <button role="radio" aria-checked={!selling} aria-pressed={!selling} onClick={() => setSide("sell")}>
          Buy
        </button>
        <button role="radio" aria-checked={selling} aria-pressed={selling} onClick={() => setSide("buy")}>
          Sell
        </button>
      </div>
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

      <div className="hh-link">
        <Icon name="link" size={18} />
        <span className="grow">{selling ? "Have a link to a buyer's offer?" : "Have a link to an offer?"}</span>
        <button className="btn small" disabled={looking} onClick={() => void paste()}>
          <Icon name="paste" size={14} />
          {looking ? "Looking…" : "Paste"}
        </button>
      </div>
      {typing && (
        <form
          className="hh-link hh-link-type"
          onSubmit={(e) => {
            e.preventDefault();
            if (typed.trim()) void lookUp(typed).then(() => (setTyping(false), setTyped("")));
          }}
        >
          <label className="grow">
            <span className="visually-hidden">The offer's link</span>
            <input value={typed} placeholder="hodlhodl.com/offers/…" autoFocus autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} maxLength={200} onChange={(e) => setTyped(e.target.value)} />
          </label>
          <button className="btn small primary" disabled={looking || !typed.trim()}>
            Look up
          </button>
        </form>
      )}
      {linkError && (
        <p className="hh-link-error" role="alert">
          {linkError}
        </p>
      )}
      {linked && (
        <>
          <div className="hh-list-head">
            <span className="group-label" style={{ margin: 0 }}>
              From your link
            </span>
            <button className="text-button" onClick={() => setLinked(null)}>
              Clear
            </button>
          </div>
          <div className="group hh-offers hh-linked">
            <OfferRow offer={linked} best says={linked.side === "buy" ? "is buying" : "is selling"} onOpen={() => go({ kind: "offer", id: linked.id })} />
          </div>
        </>
      )}

      <div className="hh-list-head">
        <span className="group-label" style={{ margin: 0 }}>
          {linked ? `Everyone ${selling ? "buying" : "selling"} for ${currency}` : selling ? "Buying bitcoin" : "Selling bitcoin"}
        </span>
        <span className="row-sub">{offers ? `${shown.length} ${shown.length === 1 ? "offer" : "offers"}` : ""}</span>
      </div>

      {error ? (
        <p className="hh-empty">{error}</p>
      ) : offers === null ? (
        <p className="hh-empty">Asking Hodl Hodl…</p>
      ) : shown.length === 0 ? (
        <p className="hh-empty">No one is {selling ? "buying" : "selling"} for {currency}{method ? ` by ${method}` : ""}{asked ? ` at that amount` : ""} right now.</p>
      ) : (
        <div className="group hh-offers">
          {shown.map((o, i) => (
            <OfferRow key={o.id} offer={o} best={i === 0} only={method} onOpen={() => go({ kind: "offer", id: o.id })} />
          ))}
        </div>
      )}
      <p className="fr-note" style={{ textAlign: "center" }}>
        {linked ? "A link opens that one offer, even when it isn't in the list." : selling ? "What each buyer pays, against the market price. Best for you first." : "Offers from Hodl Hodl, cheapest first. Percentages are over the market price."}
      </p>
    </Sheet>
  );
}

/** The ways an offer is paid: a seller's instructions, or the kinds a buyer pays by. */
function methodsOf(o: HodlOffer): string[] {
  return o.side === "buy" ? o.methods.map((m) => m.name) : o.instructions.map((i) => i.method);
}

/** One offer in a list. */
function OfferRow({ offer: o, best, only, says, onOpen }: { offer: HodlOffer; best?: boolean; only?: string; says?: string; onOpen: () => void }) {
  const ways = methodsOf(o);
  return (
    <button className="cell hh-offer" onClick={onOpen}>
      <Avatar trader={o.trader} />
      <span className="grow hh-trader-text">
        <span className="hh-login">
          {o.trader.login}
          {says && <span className="hh-says"> {says}</span>}
        </span>
        <Standing trader={o.trader} />
        <span className="row-sub one-line">
          {(only ? [only] : ways.slice(0, 2)).join(", ")}
          {!only && ways.length > 2 ? ` +${ways.length - 2}` : ""}
        </span>
      </span>
      <span className="hh-price">
        <span className={`hh-premium ${best && o.premiumPercent !== null ? "best" : ""}`}>{o.premiumPercent !== null ? premiumText(o.premiumPercent) : money(o.price, o.currency, 0)}</span>
        <span className="row-sub">
          {money(o.min, o.currency, 0)} – {money(o.max, o.currency, 0)}
        </span>
      </span>
    </button>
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
  // Selling: the user's own saved payment details on Hodl Hodl (null: not read yet).
  const [mine, setMine] = useState<HodlMyInstruction[] | null>(null);
  const [mineError, setMineError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const connectedNow = !!hodl?.connected;

  useEffect(() => {
    if (offer?.side !== "buy" || !connectedNow) return;
    let alive = true;
    api()
      .then((a) => a.hodlMyInstructions())
      .then((list) => {
        if (!alive) return;
        const fits = list.filter((i) => offer.methods.some((m) => m.id === i.methodId));
        setMine(fits);
        setInstruction(fits[0]?.id ?? "");
      })
      .catch((e) => alive && setMineError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [offer, connectedNow]);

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
        title="Offer"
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

  const selling = offer.side === "buy";
  const sellStart = () =>
    run(async () => {
      if (!hodl?.connected) {
        go({ kind: "connect", then: { kind: "offer", id } });
        return;
      }
      const by = mine?.find((i) => i.id === instruction);
      if (!by) throw new Error("Pick the payment details the buyer should pay you by");
      const ok = await confirmDialog(`Start a trade to sell ${money(value, offer.currency)} of bitcoin to ${t.login}, paid by "${by.name}"? You then lock the coins in escrow, and release them once the money is in your bank.`, { ok: "Start trade" });
      if (!ok) return;
      const trade = await (await api()).hodlSellStart(offer.id, by.id, Math.round(value * 100));
      useWallet.getState().notify("ok", "Trade started");
      void useTrade.getState().loadHodl(true).catch(() => {});
      go({ kind: "trade", id: trade.id });
    });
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
      title={selling ? "Sell" : "Buy"}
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
              about {formatSats(sats)} sats{selling ? " to lock" : ", before fees"}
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

      {selling ? (
        <>
          <div className="group">
            {!hodl?.connected ? (
              <div className="cell">
                <span className="grow">Paid by</span>
                <span className="value">{offer.methods.map((m) => m.name).join(", ") || "Not said"}</span>
              </div>
            ) : mine === null ? (
              <div className="cell">
                <span className="grow">Paid by</span>
                <span className="value">{mineError ?? "Reading your payment details…"}</span>
              </div>
            ) : mine.length === 0 ? (
              <div className="cell">
                <span className="grow">Paid by</span>
                <span className="value">None saved yet</span>
              </div>
            ) : (
              <label className="cell">
                <span className="grow">Paid by</span>
                {mine.length > 1 ? (
                  <select className="hh-select" value={instruction} onChange={(e) => setInstruction(e.target.value)}>
                    {mine.map((i) => (
                      <option key={i.id} value={i.id}>
                        {i.name || "Payment details"}
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="value">{mine[0].name || "Your payment details"}</span>
                )}
              </label>
            )}
            <div className="cell">
              <span className="grow">Buyer pays within</span>
              <span className="value">{offer.paymentWindowMinutes} minutes</span>
            </div>
            <div className="cell">
              <span className="grow">Price</span>
              <span className="value num">{money(offer.price, offer.currency, 0)}</span>
            </div>
          </div>
          {mine && mine.length > 0 && (
            <p className="group-note hh-mine">
              The buyer will be shown: <span className="hh-mine-text">{mine.find((i) => i.id === instruction)?.details || "(nothing written)"}</span>
            </p>
          )}
          {mine && mine.length === 0 && (
            <p className="group-note">
              This buyer pays by {offer.methods.map((m) => m.name).join(" or ") || "a way you have no details for"}. Add your payment details for it in your Hodl Hodl account first, then come back.
            </p>
          )}
        </>
      ) : (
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
      )}
      {(offer.title || offer.description) && (
        <details className="hh-terms">
          <summary>
            {selling ? "The buyer's terms" : "The seller's terms"}
            <span className="hh-caret" aria-hidden><Icon name="chevron" size={14} stroke={2.4} /></span>
          </summary>
          {offer.title && <p className="hh-terms-title">{offer.title}</p>}
          {offer.description && <p>{offer.description}</p>}
        </details>
      )}

      {selling && mine && mine.length === 0 ? (
        <button className="btn primary block" disabled={busy} onClick={() => run(async () => (await api()).hodlOpen(hodl?.site ?? "https://hodlhodl.com"))}>
          Open Hodl Hodl
          <Icon name="external" size={16} />
        </button>
      ) : (
        <button className="btn primary block" disabled={!valid || (hodl?.connected && !instruction) || busy} onClick={selling ? sellStart : start}>
          {hodl?.connected ? "Start trade" : "Connect to start"}
        </button>
      )}
      <p className="fr-note" style={{ textAlign: "center" }}>
        {selling
          ? `You lock the coins once the escrow is checked, and release them with your Hodl Hodl payment password after the money arrives. They count as locked after ${offer.confirmations} ${offer.confirmations === 1 ? "confirmation" : "confirmations"}.`
          : `The seller's payment details appear once the trade starts. The coins count as locked after ${offer.confirmations} ${offer.confirmations === 1 ? "confirmation" : "confirmations"}.`}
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
    return <SellTrade trade={trade} back={back} error={error} over={over} depositLeft={depositLeft} payLeft={payLeft} refresh={refresh} took={took} go={go} />;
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

// ── a trade, selling ────────────────────────────────────────────────────────

const SELL_STATUS: Record<string, string> = {
  pending: "Setting up",
  depositing: "Waiting for your coins",
  in_progress: "Waiting for the buyer's payment",
  paid: "The buyer says they paid",
  completed: "Done",
  canceled: "Cancelled",
  disputed: "In dispute",
  resolved: "Dispute settled",
};

/**
 * Sign a payout out of the escrow with the Hodl Hodl payment password: the
 * release to the buyer once their money is in, or the refund back to the
 * seller after a cancelled or lost trade. The password is typed here each
 * time, used for the one signature, and never kept.
 */
function PayoutPanel({ trade, took }: { trade: HodlTrade; took: (t: HodlTrade) => void }) {
  const notify = useWallet((s) => s.notify);
  const [payout, setPayout] = useState<HodlPayout | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [wrong, setWrong] = useState<string | null>(null);
  const [busy, run] = useBusy();
  useSecureScreen(true);
  const them = trade.counterparty.login || "the buyer";

  const load = useCallback(() => {
    setError(null);
    setPayout(null);
    return api()
      .then((a) => a.hodlPayout(trade.id))
      .then(setPayout)
      .catch((e) => setError(errorText(e)));
  }, [trade.id]);
  useEffect(() => void load(), [load]);

  if (error) {
    return (
      <div className="hh-payout">
        <p className="hh-danger" role="alert">
          {error}
        </p>
        <button className="btn block" onClick={() => void load()}>
          Try again
        </button>
      </div>
    );
  }
  if (!payout) return <p className="hh-empty">Checking the payout…</p>;
  const release = payout.kind === "release";
  const sign = () =>
    run(async () => {
      setWrong(null);
      const ok = await confirmDialog(
        release
          ? `Release ${formatSats(payout.sats)} sats to ${them}? Only do this once ${trade.value} ${trade.currency} is really in your bank. It can't be taken back.`
          : `Sign to get your ${formatSats(payout.sats)} sats back out of the escrow?`,
        { ok: release ? "Release the coins" : "Get my coins back", danger: release },
      );
      if (!ok) return;
      try {
        const after = await (await api()).hodlSignPayout(trade.id, password, payout.address, payout.sats);
        setPassword("");
        took(after);
        notify("ok", release ? "Released. Hodl Hodl is sending the coins on" : "Signed. Your coins are on their way back");
        void useTrade.getState().loadHodl(true).catch(() => {});
      } catch (e) {
        setPassword("");
        setWrong(errorText(e));
      }
    });

  return (
    <div className="hh-payout">
      {release ? (
        <div className="hh-payout-ask">
          <span className="hh-payout-amount num">
            {trade.value} {trade.currency}
          </span>
          <span className="hh-payout-check">Check your bank first. Is it really there?</span>
        </div>
      ) : (
        <p className="hh-payout-check">This trade ended with your coins still in the escrow. Sign to send them back.</p>
      )}
      <div className="group">
        <div className="cell">
          <span className="grow">{release ? "Goes to the buyer" : "Comes back to you"}</span>
          <span className="value num">{formatSats(payout.sats)} sats</span>
        </div>
        <div className="cell">
          <span className="grow">To the address</span>
          <button className="value num hh-addr" aria-label="Copy the address" onClick={() => void copy(payout.address, "Address")}>
            {payout.address.slice(0, 8)}…{payout.address.slice(-6)}
          </button>
        </div>
        <div className="cell">
          <span className="grow">Fees</span>
          <span className="value num">{formatSats(payout.otherSat + payout.feeSat)} sats</span>
        </div>
        <div className="cell">
          <span className="grow">Signed by</span>
          <span className="value">Hodl Hodl, then you</span>
        </div>
      </div>
      {!release && <p className="group-note">That address is the one your Hodl Hodl account has for you. If it isn't yours, don't sign: ask Hodl Hodl's support.</p>}
      <label className="pos-field-label" htmlFor="hh-payment-password">
        Your Hodl Hodl payment password
      </label>
      <input
        id="hh-payment-password"
        className="hh-password"
        type="password"
        value={password}
        autoComplete="off"
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        aria-invalid={!!wrong}
        onChange={(e) => (setPassword(e.target.value), setWrong(null))}
      />
      {wrong ? (
        <p className="hh-link-error" role="alert">
          {wrong}
        </p>
      ) : (
        <p className="group-note hh-password-note">It unlocks your escrow key on this device to sign. It is never stored or sent.</p>
      )}
      <button className="btn primary block" disabled={busy || password === ""} onClick={sign}>
        {busy ? "Signing…" : release ? "Release the coins" : "Get my coins back"}
      </button>
    </div>
  );
}

function SellTrade({
  trade,
  back,
  error,
  over,
  depositLeft,
  payLeft,
  refresh,
  took,
  go,
}: {
  trade: HodlTrade;
  back: React.ReactNode;
  error: string | null;
  over: boolean;
  depositLeft: number | null;
  payLeft: number | null;
  refresh: () => Promise<unknown>;
  took: (t: HodlTrade) => void;
  go: (v: View) => void;
}) {
  const { hodl } = useTrade();
  const { accounts, notify, open, close } = useWallet();
  const [busy, run] = useBusy();
  const them = trade.counterparty;
  const name = them.login || "The buyer";
  const value = `${trade.value} ${trade.currency}`;
  const site = () => run(async () => (await api()).hodlOpen(hodl?.site ?? "https://hodlhodl.com"));
  const stage = { pending: 0, depositing: 1, in_progress: 2, paid: 3, completed: 4 }[trade.status as "pending"] ?? -1;
  const at = (n: number): "done" | "now" | "todo" => (stage > n ? "done" : stage === n ? "now" : "todo");
  const locked = trade.escrow.depositedSat >= trade.volumeSat && trade.volumeSat > 0;
  const sending = trade.escrow.depositedSat > 0 || !!trade.escrow.depositTxid;
  // The escrow still holds coins after the trade ended without a release: they come back with a signature.
  const refund = (trade.status === "canceled" && trade.escrow.depositedSat > trade.escrow.releasedSat) || (trade.status === "resolved" && trade.disputeStatus === "resolved_in_favor_of_seller" && trade.escrow.depositedSat > trade.escrow.releasedSat);
  const danger =
    trade.escrowOk === false
      ? trade.escrowNote
      : trade.keyOurs === false
        ? "This wallet can't find your key among this escrow's three. Don't send coins to it from here. Finish this trade on Hodl Hodl's site, or cancel it."
        : null;
  // Coins are sent from an on-chain account, picked on the pay sheet that opens next.
  const from = accounts.find((a) => a.id === hodl?.account && a.rail === "onchain");
  const anyOnchain = accounts.some((a) => a.rail === "onchain");

  const lock = () =>
    run(async () => {
      const due = await (await api()).hodlLock(trade.id);
      if (!(await confirmDialog(`Lock ${formatSats(due.sats)} sats in this trade's escrow? Send exactly that, once. Next you'll choose the fee and confirm the payment.`, { ok: "Continue" }))) return;
      open({ name: "pay", prefill: due.request, from: from?.id });
    });
  const cancel = () =>
    run(async () => {
      if (!(await confirmDialog(sending ? "Cancel this trade? Your coins are in the escrow: after cancelling you sign to get them back." : "Cancel this trade?", { ok: "Cancel trade", danger: true }))) return;
      took(await (await api()).hodlCancel(trade.id));
      notify("ok", "Trade cancelled");
      void useTrade.getState().loadHodl(true).catch(() => {});
    });

  return (
    <Sheet
      title={`Selling ${value}`}
      left={back}
      right={
        !over || refund ? (
          <button className="text-button" disabled={busy} onClick={() => run(async () => void (await refresh()))}>
            Refresh
          </button>
        ) : undefined
      }
    >
      {trade.status === "completed" ? (
        <div className="hh-done">
          <span className="hh-done-mark" aria-hidden>
            <Icon name="check" size={52} stroke={2.2} />
          </span>
          <h2>Sold</h2>
          <p>
            {formatSats(trade.escrow.releasedSat || trade.volumeSat)} sats released to {name} for {value}.
          </p>
        </div>
      ) : (
        <div className="hh-trade-head">
          <EscrowArt size={60} lit={[true, true, true]} />
          <span className="grow hh-trader-text">
            <span className="hh-sats">{formatSats(trade.volumeSat)} sats</span>
            <span className={`hh-lock-line ${locked && stage >= 2 ? "ok" : ""}`}>{["canceled", "disputed", "resolved"].includes(trade.status) ? SELL_STATUS[trade.status] : locked && stage >= 2 ? "Locked in escrow" : sending ? "On its way to the escrow" : "Not locked yet"}</span>
          </span>
          {(stage === 1 && !sending ? depositLeft : stage === 2 ? payLeft : null) !== null && (
            <span className="hh-timer">
              <span className="num">
                <Icon name="clock" size={14} stroke={2.2} />
                {clock((stage === 1 ? depositLeft : payLeft) ?? 0)}
              </span>
              <span className="row-sub">{stage === 1 ? "left to lock" : "for them to pay"}</span>
            </span>
          )}
        </div>
      )}
      {danger && (
        <p className="hh-danger" role="alert">
          {danger}
        </p>
      )}
      {error && <p className="hh-empty">{error}</p>}

      {refund ? (
        <PayoutPanel trade={trade} took={took} />
      ) : trade.status === "canceled" || trade.status === "disputed" || trade.status === "resolved" ? (
        <>
          <TraderCard trader={them} right={<span className="hh-state">{SELL_STATUS[trade.status]}</span>} />
          <p className="hh-empty">
            {trade.status === "canceled"
              ? "This trade was cancelled. Nothing of yours is left in its escrow."
              : trade.status === "disputed"
                ? "This trade is in dispute. Hodl Hodl settles disputes on its own site: answer there. Your coins stay in the escrow until it's settled."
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
              <span className="grow">Received</span>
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
            sub={stage > 0 ? "A 2-of-3, and one of its keys is yours" : trade.escrowOk === null ? `Waiting for ${name} to open it` : danger ? "It didn't pass" : trade.keyOurs === null ? "Checking whose keys it holds…" : trade.escrow.youConfirmed ? `Waiting for ${name}` : "Checked. Telling Hodl Hodl…"}
          />
          <Step
            state={at(1)}
            title={stage > 1 ? "Your coins are locked" : "Lock your coins in the escrow"}
            sub={
              stage === 1
                ? sending
                  ? `${trade.escrow.confirmations} of ${trade.confirmationsNeeded} ${trade.confirmationsNeeded === 1 ? "confirmation" : "confirmations"}`
                  : null
                : stage > 1
                  ? `${trade.escrow.confirmations} ${trade.escrow.confirmations === 1 ? "confirmation" : "confirmations"}`
                  : "Not yet: wait for the escrow to be checked"
            }
          >
            {stage === 1 && !sending && !danger && (
              <span className="hh-pay">
                <span className="hh-pay-row">
                  <span className="hh-pay-text">
                    <span className="row-sub">Send</span>
                    <span className="hh-pay-value num">{formatSats(trade.volumeSat)} sats</span>
                  </span>
                </span>
                <span className="hh-pay-row">
                  <span className="hh-pay-text">
                    <span className="row-sub">From</span>
                    <span className="hh-pay-details">{anyOnchain ? "An on-chain account you pick next" : "An on-chain account (add one first)"}</span>
                  </span>
                </span>
              </span>
            )}
          </Step>
          <Step state={at(2)} title={stage > 2 ? `${name} says they paid` : `${name} sends you ${value}`} sub={stage <= 2 ? (trade.paymentMethod ?? null) : null}>
            {stage === 2 && trade.paymentDetails && <span className="hh-pay-details hh-told">They were told: {trade.paymentDetails}</span>}
          </Step>
          <Step state={at(3)} title="You check your bank, then release" sub={stage < 3 ? "Never release before the money is really there" : null} />
        </ol>
      )}

      {trade.status === "paid" && <PayoutPanel trade={trade} took={took} />}

      <div className="hh-actions">
        {stage === 1 && !sending && (
          <button className="btn primary block" disabled={busy || !!danger || trade.keyOurs !== true || !anyOnchain} onClick={lock}>
            Lock the coins
          </button>
        )}
        {trade.status === "completed" && (
          <button className="btn primary block" onClick={close}>
            Done
          </button>
        )}
        {!["completed", "canceled"].includes(trade.status) && (
          <button className="btn block" onClick={() => go({ kind: "chat", id: trade.id })}>
            <Icon name="chat" size={17} />
            Chat with {name}
          </button>
        )}
        {(trade.status === "paid" || trade.status === "disputed" || trade.status === "resolved") && (
          <button className="btn block" disabled={busy} onClick={site}>
            {trade.status === "paid" ? "Not received: get help" : "Open Hodl Hodl"}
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
    return Number.isNaN(d.getTime()) ? "" : local(d).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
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
          {t.counterparty.login} · {(t.role === "seller" ? SELL_STATUS : STATUS)[t.status] ?? t.status}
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
