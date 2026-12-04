import type { BtcPlace } from "../api/types";

/**
 * Places around the user as dots on rings: which way and how far, with no
 * map behind it (so nothing is loaded from a map server).
 *
 * Distance is drawn on a square-root scale: with a straight one, everything
 * close by would pile up in the middle.
 */
export function Radar({
  places,
  radiusM,
  size,
  rings = [],
  onPick,
}: {
  places: BtcPlace[];
  /** What the outer edge stands for, in metres. */
  radiusM: number;
  /** Width and height in px. */
  size: number;
  /** Rings to label: how far each is (metres) and what to call it. */
  rings?: { m: number; label: string }[];
  onPick?: (p: BtcPlace) => void;
}) {
  const c = size / 2;
  // Dots stay clear of the edge.
  const reach = c - 12;
  const at = (m: number) => Math.sqrt(Math.min(1, m / radiusM)) * reach;
  const shown = places.filter((p) => p.distanceM <= radiusM).slice(0, 40);
  const nearest = shown[0];
  return (
    <div className="radar" style={{ width: size, height: size }} role={onPick ? "group" : "img"} aria-label={`${shown.length} ${shown.length === 1 ? "place" : "places"} around you`}>
      <span className="radar-line" style={{ left: c, top: 0, width: 1, height: size }} aria-hidden />
      <span className="radar-line" style={{ left: 0, top: c, width: size, height: 1 }} aria-hidden />
      {(rings.length ? rings : [{ m: radiusM / 4, label: "" }]).map((r) => {
        const px = at(r.m);
        return (
          <span key={r.m} aria-hidden>
            <span className="radar-ring" style={{ left: c - px, top: c - px, width: px * 2, height: px * 2 }} />
            {r.label && (
              <span className="radar-label" style={{ left: c + 6, top: c - px - 8 }}>
                {r.label}
              </span>
            )}
          </span>
        );
      })}
      {/* Farthest first, so the nearest sits on top. */}
      {[...shown].reverse().map((p) => {
        const px = at(p.distanceM);
        const a = (p.bearing * Math.PI) / 180;
        const x = c + Math.sin(a) * px;
        const y = c - Math.cos(a) * px;
        const dot = <span className={`radar-dot ${p === nearest ? "nearest" : ""}`} />;
        return onPick ? (
          <button key={p.id} className="radar-hit" style={{ left: x, top: y }} aria-label={p.name} onClick={() => onPick(p)}>
            {dot}
          </button>
        ) : (
          <span key={p.id} className="radar-hit" style={{ left: x, top: y }} aria-hidden>
            {dot}
          </span>
        );
      })}
      <span className="radar-you" style={{ left: c, top: c }} aria-hidden />
    </div>
  );
}
