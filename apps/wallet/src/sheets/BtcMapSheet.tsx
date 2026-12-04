import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import type { BtcKind, BtcPlace, BtcPlaceDetails, GiftProduct } from "../api/types";
import { Icon } from "../components/Icon";
import { Radar } from "../components/Radar";
import { Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { CAN_LOCATE, KINDS, KIND_ICON, MILES, RADII, distanceLabel, loadCities, plain, radiusLabel, reachOf, useBtcMap, type City } from "../state/btcmap";
import { cardColor, useSpend } from "../state/spend";
import { useWallet } from "../state/store";
import { CardStrip, cardHas } from "../Spend";

/** Where a kind of place lines up with one of Bitrefill's categories. */
const GIFT_CATEGORY: Partial<Record<BtcKind, { id: string; name: string }>> = {
  food: { id: "restaurants", name: "Restaurant" },
  groceries: { id: "groceries", name: "Grocery" },
  shops: { id: "department-stores", name: "Shop" },
  stay: { id: "accommodation", name: "Travel" },
};

const kindName = (k: BtcKind) => KINDS.find((x) => x.id === k)?.one ?? "Place";

/** "Checked 3 weeks ago" from the day BTC Map has for it. */
function checkedLabel(verified: string | null): string {
  const then = verified ? Date.parse(verified) : NaN;
  if (!Number.isFinite(then)) return "Not checked yet";
  const days = Math.max(0, Math.floor((Date.now() - then) / 86_400_000));
  if (days < 2) return "Checked this week";
  if (days < 14) return `Checked ${days} days ago`;
  if (days < 60) return `Checked ${Math.round(days / 7)} weeks ago`;
  if (days < 365) return `Checked ${Math.round(days / 30)} months ago`;
  return days < 730 ? "Checked over a year ago" : `Checked ${Math.floor(days / 365)} years ago`;
}

/** "5 km", "1.5 km", "3 mi": a ring's distance, without a trailing ".0". */
function ringLabel(m: number): string {
  if (MILES) return `${+(m / 1609.344).toFixed(m < 16_000 ? 1 : 0)} mi`;
  return m < 1000 ? `${Math.round(m)} m` : `${+(m / 1000).toFixed(m < 10_000 ? 1 : 0)} km`;
}

function ringsFor(reachM: number): { m: number; label: string }[] {
  const inner = MILES ? Math.max(1609.344, Math.round(reachM / 5 / 1609.344) * 1609.344) : Math.max(1000, Math.round(reachM / 5 / 1000) * 1000);
  const rings = [{ m: reachM, label: ringLabel(reachM) }];
  if (inner < reachM * 0.7) rings.unshift({ m: inner, label: ringLabel(inner) });
  return rings;
}

/** A still picture of the radar for the first screen (nothing is known yet). */
const SAMPLE: BtcPlace[] = [
  [350, 40],
  [700, 265],
  [1400, 150],
  [2100, 315],
  [3300, 85],
  [3900, 205],
].map(([distanceM, bearing], id) => ({ id, name: "", icon: "", kind: "food" as BtcKind, lat: 0, lon: 0, distanceM, bearing, verified: null, fresh: true }));

function CityPicker({ onPick, onBack }: { onPick: (c: City) => void; onBack?: () => void }) {
  const [text, setText] = useState("");
  const [cities, setCities] = useState<City[] | null>(null);
  useEffect(() => {
    void loadCities().then(setCities);
  }, []);
  const found = useMemo(() => {
    const q = plain(text.trim());
    if (!cities || q.length < 2) return [];
    // Names that start with what's typed first; the list is biggest cities first.
    const starts = cities.filter((c) => plain(c.name).startsWith(q));
    const holds = starts.length < 20 ? cities.filter((c) => !plain(c.name).startsWith(q) && plain(c.name).includes(q)) : [];
    return [...starts, ...holds].slice(0, 20);
  }, [cities, text]);
  return (
    <>
      <div className="group" style={{ marginBottom: 12 }}>
        <label className="cell">
          <Icon name="search" size={18} />
          <span className="visually-hidden">City</span>
          <input type="search" placeholder="City" autoComplete="off" autoFocus value={text} onChange={(e) => setText(e.target.value)} />
        </label>
      </div>
      {found.length > 0 && (
        <div className="group">
          {found.map((c) => (
            <button key={`${c.name}-${c.country}-${c.lat}`} className="cell" onClick={() => onPick(c)}>
              <span className="grow">{c.name}</span>
              <span className="value">{c.country}</span>
            </button>
          ))}
        </div>
      )}
      {text.trim().length >= 2 && cities && !found.length && <p className="empty">No city by that name here. Try the nearest larger one.</p>}
      {onBack && (
        <button className="btn block" style={{ marginTop: 16 }} onClick={onBack}>
          Back
        </button>
      )}
      <p className="group-note" style={{ margin: "14px 4px 0", textAlign: "center" }}>
        The city is looked up on this device. City list: GeoNames.
      </p>
    </>
  );
}

function Setup() {
  const { setWhere, busy, error } = useBtcMap();
  const [picking, setPicking] = useState(false);
  if (picking) return <CityPicker onPick={(c) => void setWhere({ kind: "city", ...c })} onBack={() => setPicking(false)} />;
  return (
    <div className="btc-setup">
      <Radar places={SAMPLE} radiusM={5000} size={220} />
      <h2>Spend bitcoin near you</h2>
      <div className="btc-points">
        <div>
          <Icon name="shield" size={26} stroke={1.9} />
          {CAN_LOCATE ? "Location stays on your phone" : "Searched on this device"}
        </div>
        <div>
          <Icon name="offline" size={26} stroke={1.9} />
          Works offline
        </div>
        <div>
          <Icon name="people" size={26} stroke={1.9} />
          Kept current by locals
        </div>
      </div>
      {error && (
        <p className="notice danger" role="alert">
          {error}
        </p>
      )}
      {busy ? (
        <p className="gift-waiting" role="status">
          <span className="spinner small" aria-hidden /> Getting the list of places…
        </p>
      ) : (
        <div className="btc-setup-actions">
          {CAN_LOCATE && (
            <button className="btn primary block" onClick={() => void setWhere({ kind: "here" })}>
              <Icon name="locate" size={20} />
              Use my location
            </button>
          )}
          <button className={`btn block ${CAN_LOCATE ? "" : "primary"}`} onClick={() => setPicking(true)}>
            {CAN_LOCATE ? "Pick a city instead" : "Pick a city"}
          </button>
        </div>
      )}
      <p className="group-note" style={{ margin: "14px 4px 0", textAlign: "center" }}>
        Places from BTC Map, saved on this device (about 2 MB).
      </p>
    </div>
  );
}

/** Nothing of this kind nearby: a gift card is another way to pay with sats. */
function GiftFallback({ kind }: { kind: BtcKind | null }) {
  const { open } = useWallet();
  const signedIn = useSpend((s) => s.view?.signedIn ?? false);
  const cards = useSpend((s) => s.cards);
  const country = useSpend((s) => s.country);
  const category = kind ? GIFT_CATEGORY[kind] : undefined;
  const [products, setProducts] = useState<GiftProduct[] | null>(null);

  useEffect(() => {
    void useSpend.getState().refresh().catch(() => {});
  }, []);
  // One look at Bitrefill's shelf for this kind, and only when signed in.
  useEffect(() => {
    setProducts(null);
    if (!signedIn || !category) return;
    let alive = true;
    void api()
      .then((a) => a.bitrefillSearch({ query: "", country, category: category.id }))
      .then((r) => alive && setProducts(r.products.filter((p) => p.inStock)))
      .catch(() => alive && setProducts([]));
    return () => {
      alive = false;
    };
  }, [signedIn, category, country]);

  if (kind === "atm" || kind === "services") return null;
  const mine = products ? cards.filter((c) => !c.archived && c.productId && products.some((p) => p.id === c.productId)) : [];
  const shopLabel = category ? `${category.name} gift cards` : "Gift cards";
  return (
    <div className="btc-fallback">
      {mine.length > 0 && (
        <>
          <p className="group-label">Use a card you have</p>
          <div className="gift-list">
            {mine.slice(0, 2).map((c) => (
              <CardStrip key={c.id} card={c} detail={cardHas(c)} onOpen={() => open({ name: "card", id: c.id })} />
            ))}
          </div>
        </>
      )}
      <p className="group-label btc-fallback-head">
        <span>
          <Icon name="gift" size={16} />
          Pay with a gift card
        </span>
        {products && products.length > 4 && (
          <button className="text-button" onClick={() => open({ name: "bitrefill", category: category?.id })}>
            See all
          </button>
        )}
      </p>
      {products && products.length > 0 ? (
        <div className="btc-gifts">
          {products.slice(0, 4).map((p) => (
            <button key={p.id} onClick={() => open({ name: "bitrefill", product: p.id })}>
              <span className="btc-gift-swatch" style={{ background: cardColor(p.name) }} aria-hidden />
              <span className="btc-gift-name">{p.name}</span>
            </button>
          ))}
        </div>
      ) : (
        <button className="btn block" onClick={() => open({ name: "bitrefill", category: category?.id })}>
          <Icon name="gift" size={18} />
          {shopLabel} on Bitrefill
        </button>
      )}
      <p className="group-note" style={{ margin: "10px 4px 0", textAlign: "center" }}>
        Check the shop has a branch near you first.
      </p>
    </div>
  );
}

function Near() {
  const { open } = useWallet();
  const { where, radius, kind, around, nearby, busy, error, status, setRadius, setKind, setWhere, refresh } = useBtcMap();
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  if (picking) {
    return (
      <>
        {CAN_LOCATE && where?.kind !== "here" && (
          <button
            className="btn primary block"
            style={{ marginBottom: 12 }}
            onClick={() => {
              setPicking(false);
              void setWhere({ kind: "here" });
            }}
          >
            <Icon name="locate" size={20} />
            Use my location
          </button>
        )}
        <CityPicker
          onPick={(c) => {
            setPicking(false);
            void setWhere({ kind: "city", ...c });
          }}
          onBack={() => setPicking(false)}
        />
      </>
    );
  }

  const list = nearby?.places ?? [];
  const reach = reachOf(radius, around?.places ?? []);
  const pick = (p: BtcPlace) => open({ name: "btcmap-place", id: p.id });
  const count = (k: BtcKind) => around?.kinds[k] ?? 0;
  return (
    <>
      <div className="chips" role="group" aria-label="Kind of place">
        <button className="chip" aria-pressed={kind === null} onClick={() => void setKind(null)}>
          All
        </button>
        {KINDS.map((k) => (
          <button key={k.id} className="chip" aria-pressed={kind === k.id} onClick={() => void setKind(k.id)}>
            {k.name}
            {count(k.id) > 0 && <span className="chip-count">{count(k.id)}</span>}
          </button>
        ))}
      </div>

      <div className="btc-radar-panel">
        <Radar places={list} radiusM={reach} size={220} rings={ringsFor(reach)} onPick={pick} />
        <button className="btc-where" onClick={() => setPicking(true)}>
          <Icon name={where?.kind === "here" ? "locate" : "pin"} size={15} />
          {where?.kind === "city" ? where.name : "Near you"}
        </button>
        {where?.kind === "here" && (
          <button className="btc-again" aria-label="Find my location again" disabled={busy} onClick={() => void refresh({ again: true })}>
            <Icon name="refresh" size={16} />
          </button>
        )}
      </div>

      <div className="segmented" role="group" aria-label="Distance">
        {RADII.map((r) => (
          <button key={String(r)} aria-pressed={radius === r} onClick={() => void setRadius(r)}>
            {radiusLabel(r)}
          </button>
        ))}
      </div>

      {error && (
        <p className="notice danger" role="alert">
          {error}
          <span className="notice-actions">
            <button className="btn small" onClick={() => setPicking(true)}>
              Pick a city
            </button>
            <button className="btn small" onClick={() => void refresh({ again: true })}>
              Try again
            </button>
          </span>
        </p>
      )}

      {busy && !nearby ? (
        <p className="empty">
          <span className="spinner small" aria-hidden /> {status?.places ? "Looking around…" : "Getting the list of places…"}
        </p>
      ) : list.length > 0 ? (
        <>
          <ul className="list btc-list">
            {list.map((p) => (
              <li key={p.id}>
                <button className="row" onClick={() => pick(p)}>
                  <span className={`row-icon btc-kind ${p.kind}`} aria-hidden>
                    <Icon name={KIND_ICON[p.kind]} size={18} />
                  </span>
                  <span className="row-main">
                    <span className="row-title">{p.name || kindName(p.kind)}</span>
                  </span>
                  <span className={`btc-fresh ${p.fresh ? "yes" : ""}`} role="img" aria-label={p.fresh ? "Checked this year" : "Not checked lately"} />
                  <span className="btc-distance">{distanceLabel(p.distanceM)}</span>
                </button>
              </li>
            ))}
          </ul>
          {nearby && nearby.total > list.length && (
            <p className="group-note" style={{ margin: "8px 4px 0", textAlign: "center" }}>
              The closest {list.length} of {nearby.total}.
            </p>
          )}
          <p className="btc-legend">
            <span>
              <span className="btc-fresh yes" aria-hidden /> Checked this year
            </span>
            <span>
              <span className="btc-fresh" aria-hidden /> Not lately
            </span>
          </p>
        </>
      ) : (
        nearby &&
        !error && (
          <>
            <div className="btc-none">
              <strong>{kind ? `No ${KINDS.find((k) => k.id === kind)?.name.toLowerCase()} here yet` : "Nothing here yet"}</strong>
              <span>{radius === null ? "BTC Map lists none" : `None within ${radiusLabel(radius)} take bitcoin`}</span>
            </div>
            <GiftFallback kind={kind} />
          </>
        )
      )}
    </>
  );
}

/** BTC Map: set it up the first time, then what's near. */
export function BtcMapSheet() {
  const where = useBtcMap((s) => s.where);
  return <Sheet title="BTC Map">{where ? <Near /> : <Setup />}</Sheet>;
}

const KIND_COLOR: Record<BtcKind, string> = { food: "#7a4a2b", groceries: "#1f6f4a", shops: "#3f3d9e", services: "#4a4f63", atm: "#7a4405", stay: "#1c6f95" };

/** One place: how to get there, how to reach it, and paying. */
export function BtcPlaceSheet({ id }: { id: number }) {
  const { open } = useWallet();
  const known = useBtcMap((s) => s.nearby?.places.find((p) => p.id === id) ?? s.around?.places.find((p) => p.id === id));
  const [place, setPlace] = useState<BtcPlaceDetails | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const spending = useWallet((s) => s.accounts.find((a) => a.rail === "spark")?.id);

  useEffect(() => {
    let alive = true;
    void api()
      .then((a) => a.btcmapPlace(id))
      .then((p) => alive && setPlace(p))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [id]);

  const kind = place?.kind ?? known?.kind ?? "services";
  const name = place?.name ?? known?.name ?? "";
  const verified = place ? place.verified : (known?.verified ?? null);
  const fresh = place ? place.fresh : (known?.fresh ?? false);
  const go = (what: "directions" | "website" | "call" | "app" | "page") => run(async () => (await api()).btcmapOpen(id, what));
  const pays = place ? [place.lightning && "Lightning", place.onchain && "On-chain", place.contactless && "Tap to pay"].filter(Boolean) : [];

  return (
    <Sheet
      title="Place"
      left={
        <button className="text-button" onClick={() => open({ name: "btcmap" })}>
          <Icon name="back" size={18} /> Back
        </button>
      }
    >
      <div className="btc-card" style={{ ["--shop" as string]: KIND_COLOR[kind] }}>
        <span className="btc-card-mark" aria-hidden>
          <Icon name={KIND_ICON[kind]} size={150} stroke={1.3} />
        </span>
        <span className={`btc-checked ${fresh ? "yes" : ""}`}>
          <Icon name={fresh ? "check" : "clock"} size={14} stroke={2.6} />
          {checkedLabel(verified)}
        </span>
        <span className="btc-card-foot">
          <span className="btc-card-name">
            <strong>{name || kindName(kind)}</strong>
            <span>{kindName(kind)}</span>
          </span>
          {known && <span className="btc-card-distance">{distanceLabel(known.distanceM)}</span>}
        </span>
      </div>

      <div className="btc-actions">
        <button className="btn primary" onClick={() => open({ name: "pay", from: spending })}>
          <Icon name="scan" size={20} />
          Pay
        </button>
        <button className="btn" disabled={busy || !place} onClick={() => go("directions")}>
          <Icon name="locate" size={19} />
          Directions
        </button>
      </div>

      {error && (
        <p className="notice danger" role="alert">
          Couldn't get this place's details ({error}).
        </p>
      )}
      {!place && !error && (
        <p className="empty">
          <span className="spinner small" aria-hidden /> Getting details…
        </p>
      )}

      {place && (
        <>
          <div className="btc-quick">
            <button disabled={busy || !place.phone} onClick={() => go("call")}>
              <span className="btc-kind groceries">
                <Icon name="call" size={22} />
              </span>
              Call
            </button>
            <button disabled={busy || !place.website} onClick={() => go("website")}>
              <span className="btc-kind stay">
                <Icon name="globe" size={22} />
              </span>
              Website
            </button>
            <button disabled={busy} onClick={() => go("page")}>
              <span className="btc-kind atm">
                <Icon name="flag" size={22} />
              </span>
              Report
            </button>
          </div>

          {(place.address || place.hours || pays.length > 0 || place.needsApp) && (
            <div className="group">
              {place.address && (
                <div className="cell">
                  <Icon name="pin" size={20} stroke={1.9} title="Address" />
                  <span className="grow">{place.address}</span>
                </div>
              )}
              {place.hours && (
                <div className="cell">
                  <Icon name="clock" size={20} stroke={1.9} title="Hours" />
                  <span className="grow">{place.hours}</span>
                </div>
              )}
              {pays.length > 0 && (
                <div className="cell">
                  <Icon name="bolt" size={20} stroke={1.9} title="Takes" />
                  <span className="grow">{pays.join(" · ")}</span>
                </div>
              )}
              {place.needsApp && (
                <button className="cell" disabled={busy} onClick={() => go("app")}>
                  <Icon name="phone" size={20} stroke={1.9} />
                  <span className="grow">Needs its own app to pay</span>
                  <Icon name="external" size={16} />
                </button>
              )}
            </div>
          )}
          {place.description && <p className="group-note">{place.description}</p>}
        </>
      )}
      <p className="group-note" style={{ margin: "14px 4px 0", textAlign: "center" }}>
        Listing from BTC Map. Report opens its page there.
      </p>
    </Sheet>
  );
}
