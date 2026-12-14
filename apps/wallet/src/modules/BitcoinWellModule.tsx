import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { useTrade } from "../state/trade";
import type { ModuleProps } from "./catalog";

/** A banknote, tilted: dollars. Drawn, not a picture file. */
function Note() {
  return (
    <span className="bw-note" aria-hidden>
      <i />
      <i />
      <b>$</b>
    </span>
  );
}

/** A coin with a bolt: sats over Lightning. */
function Coin() {
  return (
    <span className="bw-coin" aria-hidden>
      <Icon name="bolt" size={26} />
    </span>
  );
}

/**
 * The Buy/Sell screen's Bitcoin Well tile. Large: two cards side by side,
 * Buy (from your bank) and Sell (to your bank). Small: the same two as
 * round buttons. Buy needs no set-up; until a welltag is saved, Sell asks
 * for it first.
 */
export function BitcoinWellModule({ module }: ModuleProps) {
  const { well, buy, sell } = useTrade();
  const setUp = !!well?.setUp;

  if (module.size === "small") {
    return (
      <>
        <TileArt tint="var(--electro-ink, var(--blue))">
          <span className="art-glyph bw-glyph">
            <Icon name="bank" size={124} />
          </span>
        </TileArt>
        <div className="tile-title bw-title">
          <Icon name="bank" size={16} />
          Bitcoin Well
        </div>
        <div className="big-stat">Buy &amp; sell</div>
        <div className="tile-foot art-beside one-line" style={{ marginTop: 6 }}>
          By e-Transfer
        </div>
        <div className="tile-actions">
          <button className="round-action bw-buy" aria-label="Buy bitcoin by e-Transfer" onClick={buy}>
            <Icon name="down" size={18} stroke={2.4} />
          </button>
          <button className="round-action" aria-label={setUp ? "Sell bitcoin to your bank" : "Set up selling to your bank"} onClick={sell}>
            <Icon name="up" size={18} stroke={2.2} />
          </button>
        </div>
      </>
    );
  }

  return (
    <>
      <div className="tile-title btc-title bw-title">
        <span className="grow">
          <Icon name="bank" size={16} />
          Bitcoin Well
        </span>
        {setUp && <span className="gift-count num bw-tag">{well?.welltag}</span>}
      </div>
      <div className="bw-pair">
        <button className="bw-card buy" onClick={buy}>
          <Note />
          <span className="bw-word">Buy</span>
          <span className="bw-sub">From your bank</span>
          <span className="bw-go primary" aria-hidden>
            <Icon name="down" size={16} stroke={2.4} />
          </span>
        </button>
        <button className="bw-card sell" onClick={sell}>
          <Coin />
          <span className="bw-word">Sell</span>
          <span className="bw-sub">To your bank</span>
          <span className="bw-go" aria-hidden>
            <Icon name="up" size={16} stroke={2.2} />
          </span>
        </button>
      </div>
    </>
  );
}
