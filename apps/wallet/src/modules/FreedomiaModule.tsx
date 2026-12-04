import type { FreedomiaCard } from "../api/types";
import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { balanceText } from "../format";
import { updatedLabel, usd, useFreedomia } from "../state/freedomia";
import { useWallet } from "../state/store";
import type { ModuleProps } from "./catalog";

/** A card as a small picture: its last four digits, nothing more. */
export function MiniCard({ card, n }: { card: FreedomiaCard; n: number }) {
  return (
    <span className={`fr-mini ${n % 2 ? "alt" : ""}`} aria-hidden>
      <span className="fr-chip" />
      <span className="fr-mini-foot">
        <Icon name="bolt" size={11} />
        <span className="num">•• {card.last4 ?? "••••"}</span>
      </span>
    </span>
  );
}

/** The Spend screen's tile: every card's balance added up, refresh, top up. */
export function FreedomiaModule({ module }: ModuleProps) {
  const { open } = useWallet();
  const { view, busy, refresh, topUp: pay } = useFreedomia();
  const small = module.size === "small";
  const cards = view?.cards ?? [];

  const title = (
    <div className="tile-title btc-title fr-title">
      <span className="grow">
        <Icon name="card" size={16} />
        Freedomia
      </span>
      {!small && cards.length > 0 && <span className="gift-count">{cards.length === 1 ? "1 card" : `${cards.length} cards`}</span>}
      {small && view && !view.signedIn && cards.length > 0 && <Icon name="lock" size={14} />}
    </div>
  );

  // Not set up on this device yet.
  if (!cards.length) {
    return (
      <div className={`btc-tile ${small ? "small" : ""}`}>
        {title}
        <div className="big-stat">Debit card</div>
        {!small && (
          <div className="tile-foot" style={{ marginTop: 6 }}>
            Top up from Spending
          </div>
        )}
        <button className="round-action gift-go" data-tile-open aria-label="Set up Freedomia" onClick={() => open({ name: "freedomia" })}>
          <Icon name="card" size={18} stroke={2.2} />
        </button>
      </div>
    );
  }

  const signedIn = !!view?.signedIn;
  const total = signedIn && view?.total != null ? balanceText(usd(view.total)) : "$ – – –";
  const sub = signedIn ? updatedLabel(view, busy) : "Signed out";
  // One card: straight to paying its address. More: pick the card first.
  const only = cards.length === 1 ? cards[0] : null;
  const topUp = () => (only ? void pay(only.id) : open({ name: "freedomia" }));
  const actions = (
    <div className="tile-actions">
      {signedIn ? (
        <button className="round-action" aria-label="Refresh the balance" disabled={busy} onClick={() => void refresh()}>
          <span className={`fr-turn ${busy ? "fr-spin" : ""}`}>
            <Icon name="refresh" size={18} stroke={2.2} />
          </span>
        </button>
      ) : (
        <button className="btn small primary fr-signin" onClick={() => open({ name: "freedomia" })}>
          Sign in
        </button>
      )}
      <button className="round-action" aria-label="Top up a card from Spending" onClick={topUp}>
        <Icon name="plus" size={18} stroke={2.2} />
      </button>
    </div>
  );

  if (small) {
    return (
      <>
        <TileArt>
          <span className="art-cards fr-stack">
            {cards
              .slice(0, 2)
              .reverse()
              .map((c) => (
                <MiniCard key={c.id} card={c} n={cards.indexOf(c)} />
              ))}
          </span>
        </TileArt>
        {title}
        <button className="fr-open" data-tile-open aria-label="Open your Freedomia cards" onClick={() => open({ name: "freedomia" })}>
          <span className={`big-stat fit ${signedIn ? "" : "fr-dim"}`} style={{ ["--len" as string]: total.length }}>
            {total}
          </span>
          <span className="tile-foot one-line" style={{ marginTop: 6 }} aria-live="polite">
            {signedIn && !busy && cards.length > 1 ? `${cards.length} cards · ${sub.replace(/^Updated /, "")}` : sub}
          </span>
        </button>
        {actions}
      </>
    );
  }
  return (
    <>
      {title}
      <div className="fr-tile-body">
        <button className="fr-stack" data-tile-open aria-label="Open your Freedomia cards" onClick={() => open({ name: "freedomia" })}>
          {cards
            .slice(0, 2)
            .reverse()
            .map((c) => (
              <MiniCard key={c.id} card={c} n={cards.indexOf(c)} />
            ))}
        </button>
        <div className="fr-tile-words">
          <span className={`big-stat fit ${signedIn ? "" : "fr-dim"}`} style={{ ["--len" as string]: total.length }}>
            {total}
          </span>
          <span className="tile-foot" style={{ marginTop: 6 }} aria-live="polite">
            {sub}
          </span>
          {actions}
        </div>
      </div>
    </>
  );
}
