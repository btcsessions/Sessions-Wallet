/** A payment RoboSats only holds: its amount and the time it could have been made in (unix seconds). */
export interface HoldWindow {
  sats: number;
  from: number;
  until: number;
  kind: "bond" | "escrow";
  open: boolean;
}

/**
 * A Lightning payment out of Spending that RoboSats only holds (a bond, or
 * the sats being sold), matched by its amount and when it was handed over.
 * A wallet calls such a payment "pending" while it is held and "failed" when
 * it is let go, which is alarming and wrong: the sats never left. A payment
 * that completed was really sent (a lost bond, or sats sold) and is not one.
 */
export function heldBy<H extends HoldWindow>(p: { direction: string; method: string; status: string; amountSat: number; timestamp: number }, holds: H[]): H | null {
  if (p.direction !== "outgoing" || p.method !== "bolt11" || p.status === "complete") return null;
  return holds.find((h) => h.sats === p.amountSat && p.timestamp >= h.from && p.timestamp <= h.until) ?? null;
}
