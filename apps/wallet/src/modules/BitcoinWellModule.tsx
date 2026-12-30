import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { local } from "../clock";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";
import { SIGNUP, openSignup } from "../signup";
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

/** A bitcoin coin: selling is on-chain. */
function Coin() {
  return (
    <span className="bw-coin" aria-hidden>
      <b className="bw-coin-b">₿</b>
    </span>
  );
}

/** "Dec 12", in the device's own time. */
function shortDay(at: number): string {
  return local(new Date(at * 1000)).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/**
 * The Buy/Sell screen's Bitcoin Well tile. Large: two cards side by side,
 * Buy (from your bank) and Sell (to your bank), and a Pay bills strip under
 * them. Small: the same three as round buttons. Everything is on-chain:
 * Bitcoin Well has Lightning switched off.
 */
export function BitcoinWellModule({ module }: ModuleProps) {
  const { well, buy, sell } = useTrade();
  const open = useWallet((s) => s.open);
  const bills = () => open({ name: "bitcoinwell", page: "bills" });
  const payees = well?.payees ?? [];
  const lastPaid = payees.reduce<number | null>((m, p) => (p.lastPaid && (!m || p.lastPaid > m) ? p.lastPaid : m), null);
  const needsLook = payees.some((p) => p.standing === "changed");
  const billsLine = needsLook
    ? "A payee's address has changed"
    : payees.length === 0
      ? "Each bill gets its own address"
      : `${payees.length} ${payees.length === 1 ? "payee" : "payees"}${lastPaid ? ` · last paid ${shortDay(lastPaid)}` : ""}`;

  // Nothing saved yet: offer the way to an account.
  const fresh = !well?.sell && !well?.buysAddress && payees.length === 0;
  const signUp = () => void openSignup(SIGNUP.bitcoinWell);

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
          {fresh ? (
            <button className="tile-link" onClick={signUp}>
              New here? Sign up
            </button>
          ) : (
            "And pay bills"
          )}
        </div>
        <div className="tile-actions">
          <button className="round-action bw-buy" aria-label="Buy bitcoin by e-Transfer" onClick={buy}>
            <Icon name="down" size={18} stroke={2.4} />
          </button>
          <button className="round-action" aria-label={well?.sell ? "Sell bitcoin to your bank" : "Set up selling to your bank"} onClick={sell}>
            <Icon name="up" size={18} stroke={2.2} />
          </button>
          <button className="round-action" aria-label="Pay bills with bitcoin" onClick={bills}>
            <Icon name="list" size={18} stroke={2.2} />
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
        {fresh && (
          <button className="hh-pill signup-pill" aria-label="Sign up for Bitcoin Well" onClick={signUp}>
            Sign up
            <Icon name="chevron" size={12} stroke={2.6} />
          </button>
        )}
        {well?.sell && (
          <button className="bw-manage" aria-label="Your Bitcoin Well sell address" onClick={() => open({ name: "bitcoinwell", page: "setup" })}>
            <Icon name="gear" size={16} />
          </button>
        )}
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
      <button className={`bw-bills ${needsLook ? "alert" : ""}`} onClick={bills}>
        <span className="bw-bills-mark" aria-hidden>
          <Icon name="list" size={18} stroke={2.2} />
        </span>
        <span className="grow bw-bills-text">
          <span className="bw-bills-title">Pay bills</span>
          <span className="bw-bills-sub one-line">{billsLine}</span>
        </span>
        <Icon name="chevron" size={16} stroke={2.4} />
      </button>
    </>
  );
}
