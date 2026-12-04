import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { GiftDetails, GiftProduct, GiftSearch } from "../api/types";
import { Dropdown } from "../components/Dropdown";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { errorText, formatFiat, formatSats, held } from "../format";
import { COUNTRIES, cardColor, useSpend } from "../state/spend";
import { useWallet } from "../state/store";

/** "food-delivery" → "Food delivery". */
function categoryName(id: string): string {
  const s = id.replace(/-n-/g, " & ").replace(/-/g, " ");
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** What's been searched for this session: going back to the list doesn't ask Bitrefill again. */
const searched = new Map<string, GiftSearch>();

function SignIn() {
  const { signingIn, signIn, cancelSignIn } = useSpend();
  const fail = useWallet((s) => s.fail);
  return (
    <div className="gift-signin">
      <span className="pin-badge" aria-hidden>
        <Icon name="gift" size={24} stroke={1.9} />
      </span>
      <h2>Gift cards from Bitrefill</h2>
      <p>
        Buy a gift card with the sats in Spending and keep it in this wallet. Sign in with your Bitrefill account to shop; cards already in the account are brought in too.
      </p>
      {signingIn ? (
        <>
          <p className="gift-waiting" role="status">
            <span className="spinner small" aria-hidden /> Waiting for you to sign in in your browser…
          </p>
          <button className="btn block" onClick={cancelSignIn}>
            Cancel
          </button>
        </>
      ) : (
        <button className="btn primary block" onClick={() => void signIn().catch(fail)}>
          Sign in with Bitrefill
        </button>
      )}
      <p className="group-note" style={{ margin: "14px 4px 0" }}>
        This opens bitrefill.com in your browser. The wallet never sees your password, and it stays signed in on this device until you sign out in Settings.
      </p>
    </div>
  );
}

function Shop({ onPick, startIn }: { onPick: (p: GiftProduct) => void; startIn?: string }) {
  const { country, setCountry } = useSpend();
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<string | null>(startIn ?? null);
  const [result, setResult] = useState<GiftSearch | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  // Search once typing pauses, not on every key (Bitrefill limits requests).
  useEffect(() => {
    const t = setTimeout(() => setQuery(text.trim()), 600);
    return () => clearTimeout(t);
  }, [text]);

  useEffect(() => {
    const key = `${country}|${category ?? ""}|${query.toLowerCase()}`;
    const known = searched.get(key);
    setError(null);
    if (known) {
      setResult(known);
      setLoading(false);
      return;
    }
    let alive = true;
    setLoading(true);
    api()
      .then((a) => a.bitrefillSearch({ query, country, category }))
      .then((r) => {
        searched.set(key, r);
        if (alive) setResult(r);
      })
      .catch((e) => alive && setError(errorText(e)))
      .finally(() => alive && setLoading(false));
    return () => {
      alive = false;
    };
  }, [query, category, country]);

  // The next page of the same search, added under what's already shown.
  const [loadingMore, setLoadingMore] = useState(false);
  const more = () => {
    if (!result || loadingMore) return;
    const key = `${country}|${category ?? ""}|${query.toLowerCase()}`;
    setLoadingMore(true);
    setError(null);
    api()
      .then((a) => a.bitrefillSearch({ query, country, category, page: result.page + 1 }))
      .then((r) => {
        const have = new Set(result.products.map((p) => p.id));
        const merged = { ...result, page: r.page, found: r.found, products: [...result.products, ...r.products.filter((p) => !have.has(p.id))] };
        // Nothing new came: there is no more, whatever the count said.
        if (merged.products.length === result.products.length) merged.found = merged.products.length;
        searched.set(key, merged);
        // Still looking at the same search?
        setResult((now) => (now === result ? merged : now));
      })
      .catch((e) => setError(errorText(e)))
      .finally(() => setLoadingMore(false));
  };

  // Every category for what's shown, busiest first, the chosen one always among them.
  const categories = useMemo(() => {
    const top = (result?.categories ?? []).map((c) => c.id);
    return category && !top.includes(category) ? [category, ...top] : top;
  }, [result, category]);
  const countryOptions = useMemo(() => {
    const list = COUNTRIES.some((c) => c.code === country) ? COUNTRIES : [{ code: country, name: country }, ...COUNTRIES];
    return list.map((c) => ({ value: c.code, label: c.name }));
  }, [country]);

  return (
    <>
      <div className="group" style={{ marginBottom: 12 }}>
        <label className="cell">
          <Icon name="search" size={18} />
          <span className="visually-hidden">Search gift cards</span>
          <input type="search" placeholder="Search gift cards" autoComplete="off" value={text} onChange={(e) => setText(e.target.value)} />
        </label>
      </div>
      <Dropdown
        label="Country"
        value={country}
        options={countryOptions}
        onChange={(c) => {
          setCategory(null);
          setCountry(c);
        }}
      />
      {categories.length > 0 && (
        <div className="chips" role="group" aria-label="Categories">
          <button className="chip" aria-pressed={!category} onClick={() => setCategory(null)}>
            All
          </button>
          {categories.map((c) => (
            <button key={c} className="chip" aria-pressed={category === c} onClick={() => setCategory(category === c ? null : c)}>
              {categoryName(c)}
            </button>
          ))}
        </div>
      )}

      {error && (
        <p className="notice danger" role="alert">
          {error}
        </p>
      )}
      {loading && !result && (
        <p className="empty">
          <span className="spinner small" aria-hidden /> Loading the shop…
        </p>
      )}
      {result && (
        <ul className="list" style={{ opacity: loading ? 0.5 : 1 }}>
          {result.products.map((p) => (
            <li key={p.id}>
              <button className="row gift-row" onClick={() => onPick(p)}>
                <span className="row-icon gift-initial" style={{ background: cardColor(p.name) }} aria-hidden>
                  {p.name.trim().charAt(0).toUpperCase()}
                </span>
                <span className="row-main">
                  <span className="row-title">{p.name}</span>
                  <span className="row-sub">
                    {p.inStock ? p.categories.slice(0, 2).map(categoryName).join(" · ") || "Gift card" : "Out of stock"}
                  </span>
                </span>
                <Icon name="chevron" size={16} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {result && !result.products.length && !loading && <p className="empty">Nothing found. Try another word, category or country.</p>}
      {result && result.found > result.products.length && (
        <>
          <button className="btn block" style={{ marginTop: 12 }} disabled={loadingMore || loading} onClick={more}>
            {loadingMore ? <span className="spinner small" aria-hidden /> : null}
            Show more
          </button>
          <p className="group-note" style={{ margin: "8px 4px 0", textAlign: "center" }}>
            Showing {result.products.length} of {result.found}.
          </p>
        </>
      )}
      <p className="group-note" style={{ margin: "18px 4px 0", textAlign: "center" }}>
        Sold and delivered by Bitrefill. Cards you buy are saved in My cards.
      </p>
    </>
  );
}

function Product({ id, name }: { id: string; name?: string }) {
  const { accounts, open, price, currency: fiat } = useWallet();
  const [details, setDetails] = useState<GiftDetails | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [value, setValue] = useState<string | null>(null);
  const [custom, setCustom] = useState("");
  const [busy, run] = useBusy();
  const customRef = useRef<HTMLInputElement>(null);
  const spending = accounts.find((a) => a.rail === "spark");

  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.bitrefillProduct(id))
      .then((d) => alive && setDetails(d))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [id]);

  const title = details?.name ?? name ?? "Gift card";
  const picked = details?.packages.find((p) => p.value === value) ?? null;
  const usingCustom = value === "custom";
  const amount = usingCustom ? custom.trim().replace(",", ".") : value;
  const range = details?.range ?? null;
  const customNumber = Number(amount);
  const customOk = !usingCustom || (range !== null && Number.isFinite(customNumber) && customNumber >= range.min && customNumber <= range.max);
  const ready = !!details?.buyable && !!amount && customOk && !!spending;
  const short = picked?.priceSat != null && spending ? picked.priceSat > held(spending) : false;

  const buy = () =>
    run(async () => {
      if (!details || !amount || !spending) return;
      const order = await (await api()).bitrefillBuy(details.id, usingCustom ? String(customNumber) : amount);
      await useSpend.getState().refresh().catch(() => {});
      // The wallet's own Send screen pays it: same checks, same confirmation.
      open({ name: "pay", prefill: order.bolt11, from: spending.id });
    });

  return (
    <>
      <div className="gift-hero" style={{ ["--shop" as string]: cardColor(title) }}>
        <div>
          <div className="gift-hero-name">{title}</div>
          <div className="gift-hero-sub">{details?.subtitle || "Gift card"}</div>
        </div>
        <div className="gift-hero-value num">{amount && customOk ? `${usingCustom ? customNumber : amount} ${details?.currency ?? ""}` : " "}</div>
      </div>

      {error && (
        <p className="notice danger" role="alert">
          {error}
        </p>
      )}
      {!details && !error && (
        <p className="empty">
          <span className="spinner small" aria-hidden /> Loading…
        </p>
      )}
      {details && (
        <>
          {details.blocked && (
            <p className="notice" role="status">
              {details.blocked}
            </p>
          )}
          <p className="group-label">Amount ({details.currency})</p>
          <div className="gift-amounts" role="group" aria-label="Amount">
            {details.packages.map((p) => (
              <button key={p.value} className="btn" aria-pressed={value === p.value} disabled={!details.buyable} onClick={() => setValue(p.value)}>
                {p.value}
              </button>
            ))}
            {range && (
              <button
                className="btn"
                aria-pressed={usingCustom}
                disabled={!details.buyable}
                onClick={() => {
                  setValue("custom");
                  setTimeout(() => customRef.current?.focus(), 50);
                }}
              >
                Other
              </button>
            )}
          </div>
          {usingCustom && range && (
            <>
              <div className="group" style={{ marginBottom: 6 }}>
                <label className="cell">
                  <span className="grow">Amount in {details.currency}</span>
                  <input ref={customRef} inputMode="decimal" autoComplete="off" placeholder={`${range.min} to ${range.max}`} value={custom} onChange={(e) => setCustom(e.target.value)} style={{ textAlign: "right" }} />
                </label>
              </div>
              {custom.trim() !== "" && !customOk && (
                <p className="field-error" style={{ margin: "0 16px 12px" }}>
                  Pick an amount from {range.min} to {range.max} {details.currency}.
                </p>
              )}
            </>
          )}

          <div className="group" style={{ marginTop: 16 }}>
            <div className="cell">
              <span className="grow">Pay from</span>
              <span className="value">{spending ? `${spending.name} · ${formatSats(held(spending))} sats` : "No Spending account"}</span>
            </div>
            <div className="cell">
              <span className="grow">You pay</span>
              <span className="value">
                {picked?.priceSat != null ? `${formatSats(picked.priceSat)} sats${price ? ` (${formatFiat(picked.priceSat, price, fiat)})` : ""}` : "Shown before you confirm"}
              </span>
            </div>
            <div className="cell">
              <span className="grow">Delivery</span>
              <span className="value">To My cards, usually within a minute</span>
            </div>
          </div>
          {short && <p className="field-error">That's more than Spending holds. Top it up first, or pick a smaller amount.</p>}
          <p className="group-note">Paid over Lightning. Bitrefill holds the price for a few minutes; the exact amount is on the next screen, before you confirm.</p>

          <button className="btn primary block" disabled={!ready || busy} onClick={buy}>
            {busy ? "Getting the invoice…" : "Continue to pay"}
          </button>

          {details.instructions && (
            <>
              <p className="group-label" style={{ marginTop: 22 }}>
                How it's used
              </p>
              <p className="gift-text">{details.instructions}</p>
            </>
          )}
          {details.terms && (
            <>
              <p className="group-label" style={{ marginTop: 16 }}>
                The shop's terms
              </p>
              <p className="gift-text small">{details.terms}</p>
            </>
          )}
          <p className="group-note" style={{ margin: "18px 4px 0", textAlign: "center" }}>
            Sold and delivered by Bitrefill. Gift cards can't be returned once they're delivered.
          </p>
        </>
      )}
    </>
  );
}

export function BitrefillSheet({ product, category }: { product?: string; category?: string }) {
  const signedIn = useSpend((s) => s.view?.signedIn ?? false);
  const loaded = useSpend((s) => s.view !== null);
  const [picked, setPicked] = useState<{ id: string; name?: string } | null>(product ? { id: product } : null);

  useEffect(() => {
    void useSpend.getState().refresh().catch(() => {});
  }, []);

  return (
    <Sheet
      title={picked && signedIn ? "Buy a gift card" : "Bitrefill"}
      left={
        picked && signedIn ? (
          <button className="text-button" onClick={() => setPicked(null)}>
            <Icon name="back" size={18} /> Shop
          </button>
        ) : undefined
      }
    >
      {!loaded ? (
        <p className="empty">
          <span className="spinner small" aria-hidden /> Loading…
        </p>
      ) : !signedIn ? (
        <SignIn />
      ) : picked ? (
        <Product key={picked.id} id={picked.id} name={picked.name} />
      ) : (
        <Shop onPick={(p) => setPicked({ id: p.id, name: p.name })} startIn={category} />
      )}
    </Sheet>
  );
}
