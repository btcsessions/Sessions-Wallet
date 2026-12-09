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

/** Past this much sideways travel (px) the screen starts following the finger. */
const TAKES_HOLD = 12;

/**
 * Phones: the tab screens (Wallet, Spend, Buy/Sell). A sideways swipe
 * anywhere on the screen drags it with the finger, and letting go past a
 * third of the way (or with a quick flick) moves to the tab beside it;
 * otherwise it settles back. At the first and last tab the screen gives a
 * little and returns. Off while the screen is being edited, where a drag
 * moves a module. Sheets sit outside this element, so a swipe on one never
 * reaches it.
 */
export function TabSwipe({ children }: { children: (tab: Tab) => ReactNode }) {
  const { tab, setTab, enabled: spendOn } = useSpend();
  const tradeOn = useTrade((s) => s.enabled);
  const editing = useWallet((s) => s.editing);
  const from = useRef<{ x: number; y: number; at: number; held: boolean } | null>(null);
  const screen = useRef<HTMLDivElement | null>(null);
  const [came, setCame] = useState<"left" | "right" | null>(null);

  const order: Tab[] = ["wallet", ...(spendOn ? (["spend"] as Tab[]) : []), ...(tradeOn ? (["trade"] as Tab[]) : [])];
  // A tab that was switched off shows the wallet.
  const showing: Tab = order.includes(tab) ? tab : "wallet";
  const neighbour = (dx: number): Tab | undefined => order[order.indexOf(showing) + (dx < 0 ? 1 : -1)];

  /** Put the screen `dx` px off its place (0: back where it belongs, eased). */
  const place = (dx: number, ease = false) => {
    const el = screen.current;
    if (!el) return;
    el.style.transition = ease ? "transform 0.2s ease-out, opacity 0.2s ease-out" : "none";
    el.style.transform = dx ? `translateX(${dx}px)` : "";
    el.style.opacity = dx ? String(Math.max(0.35, 1 - Math.abs(dx) / (window.innerWidth * 1.2))) : "";
  };

  const onTouchStart = (e: TouchEvent<HTMLDivElement>) => {
    from.current = null;
    if (editing || e.touches.length !== 1 || order.length < 2) return;
    const t = e.touches[0];
    if (t.clientX < EDGE || t.clientX > window.innerWidth - EDGE) return;
    if (busyUnder(e.target, e.currentTarget)) return;
    from.current = { x: t.clientX, y: t.clientY, at: Date.now(), held: false };
  };
  const onTouchMove = (e: TouchEvent<HTMLDivElement>) => {
    const start = from.current;
    const t = e.touches[0];
    if (!start || !t) return;
    const dx = t.clientX - start.x;
    const dy = t.clientY - start.y;
    if (!start.held) {
      // Mostly up or down: that's the page scrolling, not this.
      if (Math.abs(dy) > TAKES_HOLD && Math.abs(dy) > Math.abs(dx)) return void (from.current = null);
      if (Math.abs(dx) < TAKES_HOLD || Math.abs(dx) < Math.abs(dy) * SIDEWAYS) return;
      start.held = true;
    }
    // No tab on that side: give a little, like the end of a list.
    place(neighbour(dx) ? dx : dx * 0.2);
  };
  const onTouchEnd = (e: TouchEvent<HTMLDivElement>) => {
    const start = from.current;
    from.current = null;
    const t = e.changedTouches[0];
    if (!start || !t) return;
    const dx = t.clientX - start.x;
    const dy = t.clientY - start.y;
    const flick = Math.abs(dx) >= FAR_ENOUGH && Math.abs(dx) >= Math.abs(dy) * SIDEWAYS && Date.now() - start.at <= QUICK;
    const far = start.held && Math.abs(dx) >= window.innerWidth / 3;
    const next = neighbour(dx);
    if (editing || !next || !(flick || far)) return place(0, true);
    // The new screen comes in from the side the old one left by.
    place(0);
    setCame(dx < 0 ? "right" : "left");
    setTab(next);
  };

  return (
    <div className="tab-swipe" onTouchStart={onTouchStart} onTouchMove={onTouchMove} onTouchEnd={onTouchEnd} onTouchCancel={() => ((from.current = null), place(0, true))}>
      <div key={showing} ref={screen} className={came ? `tab-screen from-${came}` : "tab-screen"} onAnimationEnd={() => setCame(null)}>
        {children(showing)}
      </div>
    </div>
  );
}
