import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { useWallet } from "../state/store";
import { HODL_CURRENCY, useTrade } from "../state/trade";
import { SIGNUP, openSignup } from "../signup";
import type { ModuleProps } from "./catalog";

/** "+1.8%" or "-0.5%". */
export function premiumText(p: number): string {
  const rounded = Math.round(p * 10) / 10;
  return `${rounded > 0 ? "+" : rounded < 0 ? "−" : ""}${Math.abs(rounded).toFixed(1)}%`;
}

/**
 * The escrow as a picture: a lock, and around it the three who each hold a
 * key (you, the other trader, Hodl Hodl). Any two of them move the coins.
 */
export function EscrowArt({ size = 132, lit = [true, true, false] }: { size?: number; lit?: boolean[] }) {
  const c = size / 2;
  const r = size * 0.33;
  const chip = Math.round(size * 0.27);
  const lock = Math.round(size * 0.3);
  const holders: { angle: number; cls: string; icon: "user" | "shield" }[] = [
    { angle: -90, cls: "you", icon: "user" },
    { angle: 30, cls: "them", icon: "user" },
    { angle: 150, cls: "site", icon: "shield" },
  ];
  return (
    <span className="hh-escrow" style={{ width: size, height: size }} role="img" aria-label="Coins locked in escrow: any two of you, the other trader and Hodl Hodl can release them">
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} fill="none" aria-hidden>
        <circle cx={c} cy={c} r={r} strokeWidth="1.5" strokeDasharray="4 5" />
      </svg>
      {holders.map((h, i) => {
        const x = c + r * Math.cos((h.angle * Math.PI) / 180) - chip / 2;
        const y = c + r * Math.sin((h.angle * Math.PI) / 180) - chip / 2;
        return (
          <i key={h.cls} className={`hh-holder ${h.cls} ${lit[i] ? "" : "dim"}`} style={{ left: x, top: y, width: chip, height: chip }} aria-hidden>
            <Icon name={h.icon} size={Math.round(chip * 0.5)} stroke={2} />
          </i>
        );
      })}
      <i className="hh-lock" style={{ left: c - lock / 2, top: c - lock / 2, width: lock, height: lock }} aria-hidden>
        <Icon name="lock" size={Math.round(lock * 0.5)} stroke={2.2} />
      </i>
    </span>
  );
}

/**
 * The Buy/Sell screen's Hodl Hodl tile: how many people are selling in the
 * currency last looked at, the best price among them, and the way in.
 * Selling isn't here yet, so there is one button.
 */
export function HodlHodlModule({ module }: ModuleProps) {
  const open = useWallet((s) => s.open);
  const { hodlOffers, hodlOpen, hodl } = useTrade();
  const currency = hodlOffers?.currency ?? hodl?.currency ?? HODL_CURRENCY;
  const count = hodlOffers && hodlOffers.count > 0 ? hodlOffers.count : null;
  const headline = count === null ? "Offers" : `${count} ${count === 1 ? "offer" : "offers"}`;
  const best = hodlOffers?.bestPremium ?? null;
  const line = best !== null ? `Best price ${premiumText(best)} · ${currency}` : `Buy from a person · ${currency}`;
  const offers = () => open({ name: "hodlhodl" });
  const trades = () => open({ name: "hodlhodl", page: "trades" });
  const pill = hodlOpen > 0 && (
    <button className="hh-pill" onClick={trades}>
      <Icon name="clock" size={13} stroke={2.4} />
      {hodlOpen} open {hodlOpen === 1 ? "trade" : "trades"}
    </button>
  );

  // No account connected here yet: the way to one.
  const signUp = () => void openSignup(SIGNUP.hodlHodl);
  const signPill = !hodl?.connected && (
    <button className="hh-pill signup-pill" aria-label="Sign up for Hodl Hodl" onClick={signUp}>
      Sign up
      <Icon name="chevron" size={12} stroke={2.6} />
    </button>
  );

  if (module.size === "small") {
    return (
      <>
        <TileArt tint="var(--purple, #b38cff)">
          <span className="art-glyph hh-glyph">
            <Icon name="lock" size={120} />
          </span>
        </TileArt>
        <div className="tile-title hh-title">
          <Icon name="people" size={16} />
          Hodl Hodl
        </div>
        <div className="big-stat">{headline}</div>
        <div className="tile-foot art-beside one-line" style={{ marginTop: 6 }}>
          {hodlOpen > 0 ? `${hodlOpen} open ${hodlOpen === 1 ? "trade" : "trades"}` : !hodl?.connected ? (
            <button className="tile-link" onClick={signUp}>
              New here? Sign up
            </button>
          ) : best !== null ? `Best ${premiumText(best)} · ${currency}` : `Person to person`}
        </div>
        <div className="tile-actions">
          <button className="round-action bw-buy" data-tile-open aria-label="Buy bitcoin from a person" onClick={hodlOpen > 0 ? trades : offers}>
            <Icon name="down" size={18} stroke={2.4} />
          </button>
        </div>
      </>
    );
  }

  return (
    <>
      <div className="tile-title btc-title hh-title">
        <span className="grow">
          <Icon name="people" size={16} />
          Hodl Hodl
        </span>
        {pill || signPill || <span className="gift-count">Person to person</span>}
      </div>
      <div className="fr-tile-body hh-tile-body">
        <button className="hh-art-button" data-tile-open aria-label="See who is selling" onClick={offers}>
          <EscrowArt />
        </button>
        <div className="fr-tile-words">
          <div className="big-stat">{headline}</div>
          <div className="tile-foot one-line">{line}</div>
          <div className="tile-actions">
            <button className="round-action bw-buy" aria-label="Buy bitcoin from a person" onClick={offers}>
              <Icon name="down" size={18} stroke={2.4} />
            </button>
            {hodl?.connected && (
              <button className="round-action" aria-label="Your trades" onClick={trades}>
                <Icon name="clock" size={18} />
              </button>
            )}
          </div>
        </div>
      </div>
    </>
  );
}
