import { useEffect } from "react";
import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { Radar } from "../components/Radar";
import { KIND_ICON, distanceLabel, radiusLabel, reachOf, useBtcMap } from "../state/btcmap";
import { useWallet } from "../state/store";
import type { ModuleProps } from "./catalog";

/** The Spend screen's tile: how many places are near, and the way in. */
export function BtcMapModule({ module }: ModuleProps) {
  const { open } = useWallet();
  const { where, radius, around, busy, error, refresh } = useBtcMap();
  const small = module.size === "small";

  useEffect(() => {
    if (where) void refresh();
  }, [where, refresh]);

  const title = (
    <div className="tile-title btc-title">
      <span className="grow">
        <Icon name="pin" size={16} />
        BTC Map
      </span>
      {!small && where && <span className="gift-count">{where.kind === "city" ? where.name : radius === null ? "Near you" : `Within ${radiusLabel(radius)}`}</span>}
    </div>
  );

  if (!where) {
    return (
      <div className={`btc-tile ${small ? "small" : ""}`}>
        {small && (
          <TileArt>
            <span className="art-radar">
              <i />
              <i />
              <i />
            </span>
          </TileArt>
        )}
        {title}
        <div className="big-stat">Spend nearby</div>
        {small && (
          <div className="tile-foot" style={{ marginTop: 6 }}>
            Places that take bitcoin
          </div>
        )}
        {!small && (
          <div className="tile-foot" style={{ marginTop: 6 }}>
            Places that take bitcoin
          </div>
        )}
        <button className="round-action gift-go" data-tile-open aria-label="Set up BTC Map" onClick={() => open({ name: "btcmap" })}>
          <Icon name="pin" size={18} stroke={2.2} />
        </button>
      </div>
    );
  }

  const places = around?.places ?? [];
  const atms = around?.kinds.atm ?? 0;
  const total = Object.values(around?.kinds ?? {}).reduce((a, b) => a + (b ?? 0), 0);
  const spendable = total - atms;
  // ATMs sell bitcoin; the headline is places to spend it.
  const headline = !around ? (busy ? "Looking…" : "—") : spendable > 0 ? `${spendable} ${spendable === 1 ? "place" : "places"}` : atms > 0 ? `${atms} ${atms === 1 ? "ATM" : "ATMs"}` : "None yet";
  const nearest = places.find((p) => p.kind !== "atm") ?? places[0];
  const sub = error && !around ? "Tap to set where to look" : nearest ? `Nearest ${distanceLabel(nearest.distanceM)}${spendable > 0 && atms > 0 ? ` · ${atms} ${atms === 1 ? "ATM" : "ATMs"}` : ""}` : around ? "Tap for gift cards instead" : "";

  if (small) {
    return (
      <>
        <TileArt>
          <span className="art-radar">
            <i />
            <i />
            <i />
            {/* The nearest few, nearer the corner the nearer they are. */}
            {places.slice(0, 4).map((p, n) => (
              <b key={p.id} className={n === 0 ? "near" : ""} style={{ ["--d" as string]: Math.min(1, p.distanceM / Math.max(1, reachOf(radius, places))), ["--a" as string]: `${20 + ((n * 47) % 60)}deg` }} />
            ))}
          </span>
        </TileArt>
        {title}
        <div className="big-stat">{headline}</div>
        <div className="tile-foot art-beside one-line" style={{ marginTop: 6 }}>
          {nearest ? `${distanceLabel(nearest.distanceM)} · ${nearest.name}` : where.kind === "city" ? where.name : radius === null ? "near you" : `within ${radiusLabel(radius)}`}
        </div>
        <div className="tile-actions">
          <button className="round-action" data-tile-open aria-label="Open BTC Map" onClick={() => open({ name: "btcmap" })}>
            <Icon name="chevron" size={18} stroke={2.2} />
          </button>
        </div>
      </>
    );
  }
  const first = places.slice(0, 3);
  return (
    <>
      {title}
      <button className="btc-tile-body" data-tile-open aria-label="Open BTC Map" onClick={() => open({ name: "btcmap" })}>
        <Radar places={places} radiusM={reachOf(radius, places)} size={124} />
        <span className="btc-tile-words">
          <span className="big-stat">{headline}</span>
          {sub && <span className="tile-foot">{sub}</span>}
          {first.length > 0 && (
            <span className="btc-tile-kinds" aria-hidden>
              {first.map((p) => (
                <span key={p.id} className={`btc-kind ${p.kind}`}>
                  <Icon name={KIND_ICON[p.kind]} size={18} />
                </span>
              ))}
              {total > first.length && <span className="btc-kind more">+{total - first.length}</span>}
            </span>
          )}
        </span>
      </button>
    </>
  );
}
