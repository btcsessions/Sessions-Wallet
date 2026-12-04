import { useRef, useState } from "react";
import type { FreedomiaCard } from "../api/types";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { balanceText } from "../format";
import { cardLabel, updatedLabel, usd, useFreedomia } from "../state/freedomia";
import { useWallet } from "../state/store";

/** First open: what signing in means, then Freedomia's own page. */
function Intro() {
  const { signIn, showing } = useFreedomia();
  const [busy, run] = useBusy();
  return (
    <div className="fr-intro">
      <h2 className="fr-heading">Sign in once</h2>
      <div className="fr-browser" role="img" aria-label="Freedomia's own sign-in page, shown inside the wallet">
        <div className="fr-browser-bar">
          <Icon name="lock" size={14} stroke={2.2} />
          <span className="num">freedomia.io</span>
        </div>
        <div className="fr-browser-page">
          <span className="fr-line short" />
          <span className="fr-field">
            <span className="fr-line" />
          </span>
          <span className="fr-field">
            <span className="fr-dots">
              <i />
              <i />
              <i />
              <i />
              <i />
              <i />
            </span>
          </span>
          <span className="fr-field filled" />
        </div>
      </div>

      <div className="fr-points">
        <div>
          <span className="fr-point a" aria-hidden>
            <Icon name="lock" size={24} stroke={1.9} />
          </span>
          <span>Password stays with Freedomia</span>
        </div>
        <div>
          <span className="fr-point b" aria-hidden>
            <Icon name="card" size={24} stroke={1.9} />
          </span>
          <span>Card numbers are never stored</span>
        </div>
        <div>
          <span className="fr-point c" aria-hidden>
            <Icon name="refresh" size={24} stroke={1.9} />
          </span>
          <span>Balances update when you tap</span>
        </div>
      </div>

      <button className="btn primary block" disabled={busy || showing !== null} onClick={() => run(signIn)}>
        {showing === "signin" ? "Freedomia is open…" : "Continue to Freedomia"}
      </button>
      <p className="fr-note" style={{ textAlign: "center" }}>
        Stays on this device. Not backed up or synced. Use your email and password: a passkey may not work inside the wallet.
      </p>
    </div>
  );
}

function BigCard({ card, n, on, onPick }: { card: FreedomiaCard; n: number; on: boolean; onPick: () => void }) {
  return (
    <button className={`fr-card ${n % 2 ? "alt" : ""} ${on ? "on" : ""}`} aria-label={`Show ${cardLabel(card, n)}`} aria-pressed={on} onClick={onPick}>
      <span className="fr-card-top">
        <span className="fr-card-kind">{card.alias ?? "Virtual debit"}</span>
        {!card.active && <span className="fr-paused">Paused</span>}
      </span>
      <span className="fr-chip big" aria-hidden />
      <span className="fr-card-number num">•••• {card.last4 ?? "••••"}</span>
      {card.address && (
        <span className="fr-card-address">
          <Icon name="bolt" size={13} />
          {card.address}
        </span>
      )}
    </button>
  );
}

/** The cards: swipe between them, refresh, top up, copy an address. */
function Cards() {
  const { open, accounts, notify } = useWallet();
  const { view, busy, refresh, signIn, openSite, showing } = useFreedomia();
  const [at, setAt] = useState(0);
  const [working, run] = useBusy();
  const track = useRef<HTMLDivElement>(null);
  const cards = view?.cards ?? [];
  const card = cards[Math.min(at, cards.length - 1)];
  const signedIn = !!view?.signedIn;
  const spending = accounts.find((a) => a.rail === "spark")?.id;
  if (!card) return null;

  const pick = (i: number) => {
    setAt(i);
    track.current?.children[i]?.scrollIntoView({ behavior: "smooth", inline: "center", block: "nearest" });
  };
  // Swiping: the card nearest the middle is the one in hand.
  const onScroll = () => {
    const el = track.current;
    if (!el) return;
    const mid = el.scrollLeft + el.clientWidth / 2;
    let best = 0;
    let gap = Infinity;
    Array.from(el.children).forEach((c, i) => {
      const k = c as HTMLElement;
      const d = Math.abs(k.offsetLeft + k.offsetWidth / 2 - mid);
      if (d < gap) {
        gap = d;
        best = i;
      }
    });
    if (best !== at) setAt(best);
  };
  const copy = async () => {
    if (!card.address) return;
    try {
      await navigator.clipboard.writeText(card.address);
      notify("ok", "Copied");
    } catch {
      notify("error", "Couldn't copy. Select the text instead.");
    }
  };
  const balance = signedIn && card.balance != null ? balanceText(usd(card.balance)) : "$ – – –";

  return (
    <>
      <div className={`fr-track ${cards.length === 1 ? "one" : ""}`} ref={track} onScroll={onScroll}>
        {cards.map((c, i) => (
          <BigCard key={c.id} card={c} n={i} on={i === at} onPick={() => pick(i)} />
        ))}
      </div>
      {cards.length > 1 && (
        <div className="fr-pager" aria-hidden>
          {cards.map((c, i) => (
            <span key={c.id} className={i === at ? "on" : ""} />
          ))}
        </div>
      )}

      <div className="fr-balance">
        <div>
          <div className={`fr-amount ${signedIn ? "" : "fr-dim"}`}>{balance}</div>
          <div className="fr-updated" aria-live="polite">
            {signedIn ? updatedLabel(view, busy) : "Signed out"}
          </div>
        </div>
        {signedIn && (
          <button className="round-action big" aria-label="Refresh the balance" disabled={busy} onClick={() => void refresh()}>
            <span className={`fr-turn ${busy ? "fr-spin" : ""}`}>
              <Icon name="refresh" size={20} stroke={2.2} />
            </span>
          </button>
        )}
      </div>

      {!signedIn && (
        <p className="notice" role="status">
          <strong>Signed out.</strong> Sign in again to see balances. Topping up still works.
          <span className="notice-actions">
            <button className="btn small primary" disabled={working || showing !== null} onClick={() => run(signIn)}>
              Sign in
            </button>
          </span>
        </p>
      )}

      <button className="btn primary block" disabled={!card.address} onClick={() => card.address && open({ name: "pay", prefill: card.address, from: spending })}>
        <Icon name="bolt" size={18} />
        Top up
      </button>

      <div className="group" style={{ marginTop: 16 }}>
        {card.address && (
          <button className="cell" onClick={() => void copy()}>
            <span className="grow">Address</span>
            <span className="value num fr-address">{card.address}</span>
            <Icon name="copy" size={16} />
          </button>
        )}
        <button className="cell" disabled={working || showing !== null} onClick={() => run(openSite)}>
          <span className="grow">Card number and CVV</span>
          <span className="value">On Freedomia</span>
          <Icon name="external" size={16} />
        </button>
      </div>
      {cards.length > 1 && signedIn && view?.total != null && (
        <div className="fr-total">
          <span>{cards.length === 2 ? "Both cards" : `All ${cards.length} cards`}</span>
          <span className="num">{balanceText(usd(view.total))}</span>
        </div>
      )}
      <p className="fr-note">Topping up pays the card's Lightning address from Spending. Freedomia takes its own top-up fee and holds the money once it's on the card.</p>
    </>
  );
}

export function FreedomiaSheet() {
  const cards = useFreedomia((s) => s.view?.cards.length ?? 0);
  return <Sheet title="Freedomia">{cards ? <Cards /> : <Intro />}</Sheet>;
}
