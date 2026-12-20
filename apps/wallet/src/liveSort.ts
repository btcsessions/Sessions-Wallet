// Dragging tiles (Wallet, Spend, Buy/Sell): the grid shows where a tile
// will land while it is still being dragged.
//
// The order is changed for real as the tile passes over others, but only in
// this screen's memory. Nothing is saved, and nothing goes to linked
// devices, until the tile is dropped. Letting go outside, or Escape, puts
// everything back.

import { useRef, useState } from "react";
import type { DragEndEvent, DragOverEvent, DragStartEvent } from "@dnd-kit/core";
import { closestCenter, pointerWithin } from "@dnd-kit/core";
import type { CollisionDetection } from "@dnd-kit/core";
import { arrayMove } from "@dnd-kit/sortable";

/** After a move, how long before another is taken: tiles of different sizes would otherwise swap back and forth under a still finger. */
const SETTLE_MS = 140;

/** `ids`: the saved order. `commit`: called once, on drop, when the order changed. */
export function useLiveSort(ids: string[], commit: (order: string[]) => void) {
  const [live, setLive] = useState<string[] | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const moved = useRef(0);
  const last = useRef<string | null>(null);
  // The saved order changed under us (a card added or removed): follow it.
  const same = live && live.length === ids.length && live.every((id) => ids.includes(id));
  const order = live && same ? live : ids;

  return {
    order,
    /** The tile being dragged: drawn in the overlay at its own size, its place in the grid left as an outline. */
    active,
    handlers: {
      onDragStart: (e: DragStartEvent) => {
        navigator.vibrate?.(8);
        last.current = null;
        setLive(ids);
        setActive(String(e.active.id));
      },
      onDragOver: (e: DragOverEvent) => {
        const over = e.over ? String(e.over.id) : null;
        // Off every tile, or back on its own outline: ready to trade places with anything again.
        if (!over || over === String(e.active.id)) {
          last.current = null;
          return;
        }
        // The tile it just traded places with may still be under the finger (they differ in size): once is enough.
        if (over === last.current) return;
        const now = Date.now();
        if (now - moved.current < SETTLE_MS) return;
        const from = order.indexOf(String(e.active.id));
        const to = order.indexOf(over);
        if (from < 0 || to < 0) return;
        moved.current = now;
        last.current = over;
        setLive(arrayMove(order, from, to));
      },
      onDragEnd: (e: DragEndEvent) => {
        // What is on screen is what is kept: the drop takes the order the grid already shows.
        const next = order;
        void e;
        setLive(null);
        setActive(null);
        if (next.some((id, i) => id !== ids[i])) commit(next);
      },
      onDragCancel: () => {
        setLive(null);
        setActive(null);
      },
    },
  };
}

/** The grid itself moves the tiles (the order really changes while dragging), so the library adds no guesses of its own. */
export const noShift = () => null;

/** Under the finger when there is one; nearest tile when sorting from the keyboard, which has no pointer. */
export const tileCollisions: CollisionDetection = (args) => (args.pointerCoordinates ? pointerWithin(args) : closestCenter(args));
