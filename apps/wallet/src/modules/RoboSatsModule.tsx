import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";
import type { ModuleProps } from "./catalog";

/**
 * A robot's face, drawn for this wallet (not RoboSats' artwork): each trade
 * gets a throwaway robot, and this stands for all of them.
 */
export function RobotArt({ size = 132, awake = true }: { size?: number; awake?: boolean }) {
  return (
    <svg className={`rs-robot ${awake ? "" : "asleep"}`} width={size} height={size} viewBox="0 0 132 132" fill="none" role="img" aria-label="A robot">
      <circle className="rs-halo" cx="66" cy="70" r="56" />
      <path className="rs-line" d="M66 30v-12" strokeWidth="4" strokeLinecap="round" />
      <circle className="rs-bulb" cx="66" cy="14" r="6" />
      <rect className="rs-ear" x="16" y="58" width="12" height="28" rx="6" />
      <rect className="rs-ear" x="104" y="58" width="12" height="28" rx="6" />
      <rect className="rs-head" x="26" y="30" width="80" height="80" rx="22" />
      <rect className="rs-visor" x="38" y="48" width="56" height="30" rx="15" />
      <circle className="rs-eye" cx="54" cy="63" r="6" />
      <circle className="rs-eye" cx="78" cy="63" r="6" />
      <path className="rs-line" d="M52 92h28" strokeWidth="4" strokeLinecap="round" />
    </svg>
  );
}

/**
 * The Buy/Sell screen's RoboSats tile. Nothing here connects: the count is
 * of trades kept on this phone, and Tor starts only when Buy or Sell is tapped.
 */
export function RoboSatsModule({ module }: ModuleProps) {
  const open = useWallet((s) => s.open);
  const robo = useTrade((s) => s.robo);
  const count = robo?.open ?? 0;
  const first = robo?.trades.find((t) => t.open);
  const buy = () => open({ name: "robosats", side: "buy" });
  const sell = () => open({ name: "robosats", side: "sell" });
  const trades = () => (count === 1 && first ? open({ name: "robosats", trade: first.key }) : open({ name: "robosats", page: "trades" }));
  const openWords = `${count} ${count === 1 ? "trade" : "trades"} open`;
  const pill = count > 0 && (
    <button className="hh-pill" onClick={trades}>
      <Icon name="clock" size={13} stroke={2.4} />
      {openWords}
    </button>
  );

  if (module.size === "small") {
    return (
      <>
        <TileArt tint="var(--purple, #b38cff)">
          <span className="art-glyph rs-glyph">
            <Icon name="bolt" size={120} />
          </span>
        </TileArt>
        <div className="tile-title hh-title">
          <Icon name="bolt" size={16} />
          RoboSats
        </div>
        <div className="big-stat">{count > 0 ? openWords : "Buy & sell"}</div>
        <div className="tile-foot art-beside one-line" style={{ marginTop: 6 }}>
          {count > 0 ? "Tap the clock to open it" : "Person to person"}
        </div>
        <div className="tile-actions">
          {count > 0 ? (
            <button className="round-action bw-buy" data-tile-open aria-label="Open your RoboSats trade" onClick={trades}>
              <Icon name="clock" size={18} />
            </button>
          ) : (
            <>
              <button className="round-action bw-buy" data-tile-open aria-label="Buy bitcoin on RoboSats" onClick={buy}>
                <Icon name="down" size={18} stroke={2.4} />
              </button>
              <button className="round-action" aria-label="Sell bitcoin on RoboSats" onClick={sell}>
                <Icon name="up" size={18} stroke={2.2} />
              </button>
            </>
          )}
        </div>
      </>
    );
  }

  return (
    <>
      <div className="tile-title btc-title hh-title">
        <span className="grow">
          <Icon name="bolt" size={16} />
          RoboSats
        </span>
        {pill || <span className="gift-count">Person to person</span>}
      </div>
      <div className="fr-tile-body hh-tile-body">
        <button className="hh-art-button" data-tile-open aria-label={count > 0 ? "Open your RoboSats trade" : "See RoboSats offers"} onClick={count > 0 ? trades : buy}>
          <RobotArt awake={count > 0} />
        </button>
        <div className="fr-tile-words">
          <div className="big-stat rs-stat">No account</div>
          <div className="tile-foot">Paid over Lightning. Connects privately when you tap Buy or Sell.</div>
          <div className="tile-actions rs-tile-actions">
            <button className="btn small primary" onClick={buy}>
              Buy
            </button>
            <button className="btn small" onClick={sell}>
              Sell
            </button>
          </div>
        </div>
      </div>
    </>
  );
}
