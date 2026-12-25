import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { money, posCurrency, salesToday, usePos } from "../state/pos";
import { useWallet } from "../state/store";
import type { ModuleProps } from "./catalog";

/** The till's tile: today's takings on this device, and a tap to start selling. */
export function PosModule({ module }: ModuleProps) {
  const { settings, sales, openTill } = usePos();
  const walletCurrency = useWallet((s) => s.currency);
  const open = useWallet((s) => s.open);
  const small = module.size === "small";
  const currency = posCurrency(settings, walletCurrency);
  const today = salesToday(sales, currency);
  const go = () => (settings.enabled ? openTill() : open({ name: "settings", page: "pos" }));

  return (
    <div className={`pos-tile ${small ? "small" : ""}`}>
      {small && (
        <TileArt>
          <span className="art-glyph">
            <Icon name="bag" size={56} stroke={1.2} />
          </span>
        </TileArt>
      )}
      <div className="tile-title">
        <Icon name="bag" size={16} />
        <span className="grow">Point of sale</span>
      </div>
      {settings.enabled ? (
        <div className="pos-tile-stats">
          <span>
            <span className="big-stat num">{money(today.total, currency)}</span>
            <span className="tile-foot">Today · {currency}</span>
          </span>
          {!small && (
            <span>
              <span className="big-stat num pos-tile-count">{today.count}</span>
              <span className="tile-foot">{today.count === 1 ? "Sale" : "Sales"}</span>
            </span>
          )}
        </div>
      ) : (
        <>
          <div className="big-stat">Take payments</div>
          {!small && <div className="tile-foot">Turn it on in Settings</div>}
        </>
      )}
      <button className="round-action gift-go" data-tile-open aria-label={settings.enabled ? "Open point of sale" : "Set up point of sale"} onClick={go}>
        <Icon name={settings.enabled ? "bag" : "gear"} size={18} stroke={2.2} />
      </button>
    </div>
  );
}
