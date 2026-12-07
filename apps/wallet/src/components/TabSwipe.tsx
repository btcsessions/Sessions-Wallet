import { useRef, useState, type ReactNode, type TouchEvent } from "react";
import { useSpend, type Tab } from "../state/spend";
import { useTrade } from "../state/trade";
import { useWallet } from "../state/store";

/** A sideways flick at least this long (px) changes tab. */
const FAR_ENOUGH = 64;
/** … and this many times longer than it is tall, so scrolling the page never does. */
const SIDEWAYS = 1.8;
/** … and done within this long (ms): a slow drag is something else. */
const QUICK = 700;
/** Touches starting this close to a side edge are the system's back gesture. */
const EDGE = 24;

/** Something under the finger scrolls sideways itself, or is being typed in or dragged. */
function busyUnder(target: EventTarget | null, stop: Element): boolean {
  let el = target instanceof Element ? target : null;
  while (el && el !== stop) {
    if (el.matches("input, textarea, select, [contenteditable], [data-no-swipe], .segmented")) return true;
    if (el.scrollWidth > el.clientWidth + 4) {
      const o = getComputedStyle(el).overflowX;
      if (o === "auto" || o === "scroll") return true;
    }
    el = el.parentElement;
  }
  return false;
}

/**
 * Phones: the tab screens (Wallet, Spend, Buy/Sell), with a sideways swipe
 * moving to the tab beside the one showing. Off while the screen is being
 * edited, where a drag moves a module. Sheets sit outside this element, so
 * a swipe on one never reaches it.
 */
export function TabSwipe({ children }: { children: (tab: Tab) => ReactNode }) {
  const { tab, setTab, enabled: spendOn } = useSpend();
  const tradeOn = useTrade((s) => s.enabled);
  const editing = useWallet((s) => s.editing);
  const from = useRef<{ x: number; y: number; at: number } | null>(null);
  const [came, setCame] = useState<"left" | "right" | null>(null);

  const order: Tab[] = ["wallet", ...(spendOn ? (["spend"] as Tab[]) : []), ...(tradeOn ? (["trade"] as Tab[]) : [])];
  // A tab that was switched off shows the wallet.
  const showing: Tab = order.includes(tab) ? tab : "wallet";

  const onTouchStart = (e: TouchEvent<HTMLDivElement>) => {
    from.current = null;
    if (editing || e.touches.length !== 1) return;
    const t = e.touches[0];
    if (t.clientX < EDGE || t.clientX > window.innerWidth - EDGE) return;
    if (busyUnder(e.target, e.currentTarget)) return;
    from.current = { x: t.clientX, y: t.clientY, at: Date.now() };
  };
  const onTouchEnd = (e: TouchEvent<HTMLDivElement>) => {
    const start = from.current;
    from.current = null;
    const t = e.changedTouches[0];
    if (!start || !t || editing) return;
    const dx = t.clientX - start.x;
    const dy = t.clientY - start.y;
    if (Math.abs(dx) < FAR_ENOUGH || Math.abs(dx) < Math.abs(dy) * SIDEWAYS || Date.now() - start.at > QUICK) return;
    // Swiping left brings in the tab on the right.
    const next = order[order.indexOf(showing) + (dx < 0 ? 1 : -1)];
    if (!next) return;
    setCame(dx < 0 ? "right" : "left");
    setTab(next);
  };

  return (
    <div className="tab-swipe" onTouchStart={onTouchStart} onTouchEnd={onTouchEnd} onTouchCancel={() => (from.current = null)}>
      <div key={showing} className={came ? `tab-screen from-${came}` : "tab-screen"} onAnimationEnd={() => setCame(null)}>
        {children(showing)}
      </div>
    </div>
  );
}
