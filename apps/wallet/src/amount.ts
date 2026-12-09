// Typing an amount in sats, BTC or a fiat currency. The wallet always
// works in sats: these turn what was typed into sats and back.

/** "sats", "btc", or a fiat currency's code ("CAD"). */
export type EntryUnit = string;

/** Decimal places a currency is written with (2 for most, 0 for yen). */
export function fiatDigits(currency: string): number {
  try {
    return new Intl.NumberFormat("en", { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

/** How many decimal places `unit` takes. */
export function unitDigits(unit: EntryUnit): number {
  return unit === "sats" ? 0 : unit === "btc" ? 8 : fiatDigits(unit);
}

/** Every bitcoin there will ever be, in sats: nothing typed can mean more. */
const MOST = 21e14;

/**
 * Keep what can be part of an amount in `unit`: digits, and for units with
 * decimals one point and that many places. A comma typed as the decimal
 * mark counts as the point.
 */
export function cleanAmount(text: string, unit: EntryUnit): string {
  const digits = unitDigits(unit);
  if (digits === 0) return text.replace(/\D/g, "").replace(/^0+(?=\d)/, "");
  const t = text.replace(/,/g, ".").replace(/[^\d.]/g, "");
  const [whole, ...rest] = t.split(".");
  const tidy = whole.replace(/^0+(?=\d)/, "");
  if (!rest.length) return tidy;
  return `${tidy || "0"}.${rest.join("").slice(0, digits)}`;
}

/**
 * What a typed amount is in sats. `price`: the currency's price of one
 * bitcoin, for a fiat unit. `null` when nothing is typed, or a fiat amount
 * has no price to go by.
 */
export function toSats(text: string, unit: EntryUnit, price: number | null): number | null {
  const t = cleanAmount(text, unit);
  if (!t || t === "0." || !/\d/.test(t)) return null;
  const n = Number(t);
  if (!Number.isFinite(n)) return null;
  let sats: number;
  if (unit === "sats") sats = n;
  else if (unit === "btc") sats = Math.round(n * 1e8);
  else {
    if (!price || price <= 0) return null;
    sats = Math.round((n / price) * 1e8);
  }
  return Math.min(sats, MOST);
}

/** An amount of sats written in `unit`, as it would be typed (no grouping). */
export function fromSats(sats: number, unit: EntryUnit, price: number | null): string {
  if (unit === "sats") return String(Math.round(sats));
  if (unit === "btc") return (sats / 1e8).toFixed(8).replace(/0+$/, "").replace(/\.$/, "");
  if (!price) return "";
  return ((sats / 1e8) * price).toFixed(fiatDigits(unit));
}

/** The unit after `unit` in sats, BTC, then each currency with a price. */
export function nextUnit(unit: EntryUnit, currencies: string[], prices: Record<string, number | null | undefined>): EntryUnit {
  const all = ["sats", "btc", ...currencies.filter((c) => prices[c] != null && (prices[c] as number) > 0)];
  return all[(all.indexOf(unit) + 1) % all.length] ?? "sats";
}

/** A unit's name on its button. */
export function unitLabel(unit: EntryUnit): string {
  return unit === "sats" ? "sats" : unit === "btc" ? "BTC" : unit;
}
