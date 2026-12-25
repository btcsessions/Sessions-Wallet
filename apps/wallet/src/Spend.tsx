import { groupNeedsMe, useGroups } from "./state/groups";
import { useInheritAttention } from "./sheets/InheritPrompts";
import { DndContext, DragOverlay, KeyboardSensor, MouseSensor, TouchSensor, useSensor, useSensors } from "@dnd-kit/core";
import { createPortal } from "react-dom";
import { noShift, tileCollisions, useLiveSort } from "./liveSort";
import { SortableContext, sortableKeyboardCoordinates } from "@dnd-kit/sortable";
import { useEffect } from "react";
import { Icon } from "./components/Icon";
import { Tile, type TileDef } from "./Home";
import { BtcMapModule } from "./modules/BtcMapModule";
import { TileArt } from "./components/TileArt";
import { FreedomiaModule } from "./modules/FreedomiaModule";
import type { ModuleProps } from "./modules/catalog";
import { buzz } from "./components/SuccessCheck";
import type { GiftCard, SpendOrder } from "./api/types";
import { relativeTime } from "./format";
import { SPEND_MODULES, cardColor, cardValue, useSpend } from "./state/spend";
import { useWallet } from "./state/store";
import { useTrade } from "./state/trade";

/** One saved card as a coloured strip (the list and the Spend screen's stack). */
export function CardStrip({ card, detail, onOpen }: { card: GiftCard; detail?: string; onOpen: () => void }) {
  return (
    <button className="gift-strip" style={{ ["--shop" as string]: cardColor(card.name) }} onClick={onOpen}>
      <span className="gift-strip-top">
        <span className="gift-name">{card.name}</span>
        <span className="num">{cardValue(card)}</span>
      </span>
      {detail && <span className="gift-strip-sub">{detail}</span>}
    </button>
  );
}

/** What a card has to redeem it with, in a few words. */
export function cardHas(card: GiftCard): string {
  if (card.code && card.pin) return "Code and PIN";
  if (card.code) return "Code";
  if (card.link) return "Opens on the shop's page";
  return "PIN";
}

function OrderNotice({ order }: { order: SpendOrder }) {
  const { open, accounts } = useWallet();
  const dismiss = useSpend((s) => s.dismissOrder);
  const problem = useSpend((s) => s.orderProblem);
  // Shown with a paid order too: the card is in the Bitrefill account whatever happens here.
  const trouble = problem && (
    <span className="notice-problem">
      Couldn't check this order just now ({problem}). {order.state === "paid" ? "Your card is safe in your Bitrefill account either way: bitrefill.com, under your orders." : "Trying again shortly."}
    </span>
  );
  const what = `${order.name} ${cardValue(order)}`;
  const spending = accounts.find((a) => a.rail === "spark")?.id;
  const expired = Date.now() / 1000 > order.expiresAt;
  if (order.state === "waiting") {
    return (
      <p className="notice" role="status">
        <strong>{what}: waiting for payment.</strong> {expired ? "The price has run out. Start again from the shop." : "Pay the invoice to get your card. Already paid? It shows here within a few seconds."}
        {trouble}
        <span className="notice-actions">
          {!expired && (
            <button className="btn small primary" onClick={() => open({ name: "pay", prefill: order.bolt11, from: spending })}>
              Pay now
            </button>
          )}
          <button className="btn small" onClick={() => void dismiss(order.invoiceId)}>
            {expired ? "Clear" : "Cancel"}
          </button>
        </span>
      </p>
    );
  }
  if (order.state === "paid") {
    return (
      <p className="notice ok" role="status">
        <span className="spinner small" aria-hidden /> <strong>{what}: paid.</strong> Bitrefill is getting your card ready. This usually takes under a minute.
        {trouble}
        <span className="notice-actions">
          <button className="btn small" onClick={() => void dismiss(order.invoiceId)}>
            Stop watching
          </button>
        </span>
      </p>
    );
  }
  return (
    <p className="notice danger" role="status">
      <strong>
        {what}: {order.state === "onHold" ? "on hold at Bitrefill." : "Bitrefill couldn't deliver this order."}
      </strong>{" "}
      {order.state === "onHold" ? "They review some orders by hand and may email you." : "Contact Bitrefill support about it."} Order {order.invoiceId}.
      <span className="notice-actions">
        <button className="btn small" onClick={() => void dismiss(order.invoiceId)}>
          Clear
        </button>
      </span>
    </p>
  );
}

/** While an order is on its way, look in on it (gently: Bitrefill limits requests). */
function useOrderWatch() {
  const orders = useSpend((s) => s.view?.orders ?? []);
  const active = orders.filter((o) => o.state === "waiting" || o.state === "paid");
  const key = active.map((o) => `${o.invoiceId}:${o.state}`).join(",");
  useEffect(() => {
    if (!key) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const started = Date.now();
    const look = async () => {
      if (stopped) return;
      if (!document.hidden) {
        // (A card arriving changes the orders, which ends this watch: say
        // so first, then stop.)
        const arrived = await useSpend.getState().checkOrders().catch(() => []);
        if (arrived.length) {
          const w = useWallet.getState();
          w.notify("ok", `Your ${arrived[0].name} card is ready`);
          buzz();
          // Don't pull a screen out from under the user: only open it when nothing else is.
          if (!w.sheet) w.open({ name: "card", id: arrived[0].id });
        }
        if (stopped) return;
      }
      // Every 6 seconds for three minutes, then every 20; after half an
      // hour only when the screen is opened again.
      const age = Date.now() - started;
      if (age > 30 * 60_000) return;
      timer = setTimeout(() => void look(), age < 3 * 60_000 ? 6_000 : 20_000);
    };
    timer = setTimeout(() => void look(), 3_000);
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [key]);
}

/** Saved gift cards: the newest few when large, just the count when small. */
function CardsModule({ module }: ModuleProps) {
  const { open } = useWallet();
  const cards = useSpend((s) => s.cards);
  const active = cards.filter((c) => !c.archived);
  const count = active.length === 1 ? "1 card" : `${active.length} cards`;
  if (module.size === "small") {
    return (
      <>
        {/* The newest three, fanned, each in its shop's colour. */}
        <TileArt>
          <span className={`art-fan ${active.length ? "" : "ghost"}`}>
            {(active.length ? active.slice(0, 3) : [null, null, null]).map((c, i) => (
              <i key={c?.id ?? i} style={c ? { background: cardColor(c.name) } : undefined} />
            ))}
          </span>
        </TileArt>
        <div className="tile-title">
          <Icon name="card" size={16} />
          My cards
        </div>
        <div className="big-stat">{active.length ? count : "No cards"}</div>
        {active.length === 0 && (
          <div className="tile-foot art-beside one-line" style={{ marginTop: 6 }}>
            Add one you have
          </div>
        )}
        <div className="tile-actions">
          <button className="round-action" data-tile-open aria-label="Open My cards" onClick={() => open({ name: "cards" })}>
            <Icon name="chevron" size={18} stroke={2.2} />
          </button>
        </div>
      </>
    );
  }
  return (
    <>
      <div className="tile-title gift-title">
        <span className="grow">
          <Icon name="card" size={16} />
          My cards
        </span>
        {active.length > 0 && <span className="gift-count">{count}</span>}
      </div>
      {active.length ? (
        <div className="gift-stack">
          {active.slice(0, 3).map((c) => (
            <CardStrip key={c.id} card={c} detail={`${cardHas(c)} · ${relativeTime(c.addedAt)}`} onOpen={() => open({ name: "card", id: c.id })} />
          ))}
        </div>
      ) : (
        <p className="tile-foot" style={{ marginTop: 0 }}>
          Gift cards you buy here are kept here, with your wallet backup. You can add cards you already have too.
        </p>
      )}
      <button className="btn small" data-tile-open style={{ marginTop: 12, alignSelf: "flex-start" }} onClick={() => open({ name: "cards" })}>
        {active.length > 3 ? `All ${active.length} cards` : active.length ? "All cards" : "Open My cards"}
        {active.length > 0 && <Icon name="chevron" size={14} />}
      </button>
    </>
  );
}

/** The Bitrefill shop. */
function BitrefillModule({ module }: ModuleProps) {
  const { open } = useWallet();
  const signedIn = useSpend((s) => s.view?.signedIn);
  const small = module.size === "small";
  return (
    <>
      {small && (
        <TileArt>
          <span className="art-fan outline">
            <i />
            <i />
            <i className="ribbon" />
          </span>
        </TileArt>
      )}
    <div className={`gift-shop ${small ? "small" : ""}`}>
      <div className="tile-title">
        <Icon name="gift" size={16} />
        Bitrefill
      </div>
      <div className="big-stat">Gift cards</div>
      {small && (
        <div className="tile-foot" style={{ marginTop: 6 }}>
          Buy with sats
        </div>
      )}
      {!small && (
        <div className="tile-foot" style={{ marginTop: 6 }}>
          {signedIn ? "Thousands of shops. Pay from Spending, get the card here." : "Sign in to shop. Pay from Spending, get the card here."}
        </div>
      )}
      <button className="round-action gift-go" data-tile-open aria-label="Open the Bitrefill shop" onClick={() => open({ name: "bitrefill" })}>
        <Icon name="search" size={18} stroke={2.2} />
      </button>
    </div>
    </>
  );
}

const COMPONENTS: Record<string, TileDef["component"]> = { cards: CardsModule, bitrefill: BitrefillModule, btcmap: BtcMapModule, freedomia: FreedomiaModule };

function tileDef(id: string): TileDef | undefined {
  const m = SPEND_MODULES.find((x) => x.id === id);
  return m && COMPONENTS[id] ? { name: m.name, sizes: m.sizes, component: COMPONENTS[id] } : undefined;
}

/** The Spend screen: ways to spend bitcoin, as tiles like the home screen's. */
export function Spend() {
  const { open, notify, editing, setEditing } = useWallet();
  const { view, refresh, layout, removeModule, resizeModule, reorder } = useSpend();
  const sheetOpen = useWallet((s) => s.sheet !== null);
  useOrderWatch();
  // The same drag rules as the home screen.
  const sensors = useSensors(
    useSensor(MouseSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, { activationConstraint: { delay: 220, tolerance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  useEffect(() => {
    void refresh()
      // Cards bought or archived on Bitrefill's own site, now and then.
      .then(() => useSpend.getState().syncCards())
      .catch((e) => notify("error", String(e)));
  }, [refresh, notify]);

  // The same live reordering as the home screen: saved only on the drop.
  const sort = useLiveSort(layout.map((m) => m.id), (order) => reorder(order));
  const ids = sort.order;
  const tiles = ids.flatMap((id) => layout.find((m) => m.id === id) ?? []);

  return (
    <main className={`app ${editing ? "editing" : ""} ${sheetOpen ? "sheet-open" : ""}`}>
      <div className="topbar">
        {editing ? (
          <button className="icon-button filled" aria-label="Add a module" onClick={() => open({ name: "gallery", screen: "spend" })}>
            <Icon name="plus" size={18} stroke={2.5} />
          </button>
        ) : (
          <button className="icon-button" aria-label="Settings" onClick={() => open({ name: "settings" })}>
            <Icon name="gear" size={22} stroke={1.8} />
          </button>
        )}
        <div className="topbar-actions">
          <button className={`text-button ${editing ? "strong" : ""}`} onClick={() => setEditing(!editing)}>
            {editing ? "Done" : "Edit"}
          </button>
        </div>
      </div>
      <h1 className="large-title">Spend</h1>

      {!editing && view?.orders.map((o) => <OrderNotice key={o.invoiceId} order={o} />)}

      <DndContext sensors={sensors} collisionDetection={tileCollisions} {...sort.handlers}>
        <SortableContext items={ids} strategy={noShift}>
          <div className="grid">
            {tiles.map((m) => (
              <Tile key={m.id} module={m} editing={editing} def={tileDef(m.id)} onRemove={removeModule} onResize={(id) => resizeModule(id)} />
            ))}
            {editing && (
              <button className="add-tile" onClick={() => open({ name: "gallery", screen: "spend" })}>
                <Icon name="plus" size={22} />
                Add a module
              </button>
            )}
          </div>
        </SortableContext>
        {/* Drawn at the top of the document: the tab pages slide with a transform, which would pin it to the page, not the screen. */}
        {createPortal(<div className="editing drag-copy"><DragOverlay dropAnimation={null}>
          {(() => {
            const m = sort.active ? layout.find((x) => x.id === sort.active) : undefined;
            return m ? <Tile overlay module={m} editing def={tileDef(m.id)} onRemove={removeModule} onResize={(id) => resizeModule(id)} /> : null;
          })()}
        </DragOverlay></div>, document.body)}
      </DndContext>
      {!editing && layout.length === 0 && (
        <p className="subtitle" style={{ margin: "22px 0 0", textAlign: "center" }}>
          Nothing here. {useWallet.getState().desktop ? "Click" : "Tap"} Edit to add a module.
        </p>
      )}
    </main>
  );
}

/** Phones: the sections, side by side at the bottom. Wallet always; the
 * others can be removed in edit mode and added back from "Add a module". */
export function SpendTabs() {
  const { tab, setTab, setEnabled, enabled: spendOn } = useSpend();
  const tradeOn = useTrade((s) => s.enabled);
  const setTradeOn = useTrade((s) => s.setEnabled);
  const editing = useWallet((s) => s.editing);
  const notify = useWallet((s) => s.notify);
  const waiting = useGroups((g) => groupNeedsMe(g.summary));
  const attention = useInheritAttention();
  return (
    <nav className={`tabs ${editing ? "editing" : ""}`} aria-label="Sections">
      <div className="tab-slot">
        <button className={`btn ${tab === "wallet" ? "primary" : ""}`} aria-current={tab === "wallet" ? "page" : undefined} onClick={() => setTab("wallet")}>
          <Icon name="wallet" size={22} />
          Wallet
        </button>
        {attention && waiting === 0 && tab !== "wallet" && !editing && (
          <span className="gv-dot" aria-label="An inheritance vault needs you">
            !
          </span>
        )}
        {waiting > 0 && tab !== "wallet" && !editing && (
          <span className="gv-dot" aria-label={`${waiting} waiting for you in a group vault`}>
            {waiting}
          </span>
        )}
      </div>
      {spendOn && (
        <div className="tab-slot">
          <button className={`btn ${tab === "spend" ? "primary" : ""}`} aria-current={tab === "spend" ? "page" : undefined} onClick={() => setTab("spend")}>
            <Icon name="bag" size={22} />
            Spend
          </button>
          {editing && (
            <button
              className="tile-badge remove"
              aria-label="Remove the Spend tab"
              onClick={() => {
                setEnabled(false);
                notify("ok", "Spend tab removed. Add it back from Edit, then Add a module.");
              }}
            >
              <Icon name="minus" size={14} stroke={3} />
            </button>
          )}
        </div>
      )}
      {tradeOn && (
        <div className="tab-slot">
          <button className={`btn ${tab === "trade" ? "primary" : ""}`} aria-current={tab === "trade" ? "page" : undefined} onClick={() => setTab("trade")}>
            <Icon name="swap" size={22} />
            Buy/Sell
          </button>
          {editing && (
            <button
              className="tile-badge remove"
              aria-label="Remove the Buy/Sell tab"
              onClick={() => {
                setTradeOn(false);
                notify("ok", "Buy/Sell tab removed. Add it back from Edit, then Add a module.");
              }}
            >
              <Icon name="minus" size={14} stroke={3} />
            </button>
          )}
        </div>
      )}
    </nav>
  );
}
