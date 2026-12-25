// Short amounts for small tiles. No imports, so the check script can run it as it is.

/** 1,459,140,000 → "1.459B", 1,240,000 → "1.24M": four digits at most, cut (never rounded up, so it can't overstate). */
export function compactNumber(n: number): string {
  const [unit, letter] = n >= 1e9 ? [1e9, "B"] : [1e6, "M"];
  const whole = Math.floor(n / unit);
  const places = whole >= 100 ? 1 : whole >= 10 ? 2 : 3;
  const cut = Math.floor(n / (unit / 10 ** places)) / 10 ** places;
  return `${cut.toFixed(places).replace(/\.?0+$/, "")}${letter}`;
}

/**
 * The short form, or null when the amount reads in full: from a million sats
 * (or a million in money) up it is shortened, and a whole bitcoin or more
 * keeps four decimals.
 */
export function shortValue(sats: number, unit: "sats" | "btc" | "fiat", price: number | null, currency: string): { value: string; suffix: string } | null {
  if (unit === "sats" && sats >= 1_000_000) return { value: compactNumber(sats), suffix: "sats" };
  if (unit === "btc" && sats >= 1e8) return { value: (Math.floor(sats / 1e4) / 1e4).toFixed(4).replace(/\.?0+$/, ""), suffix: "BTC" };
  if (unit === "fiat" && price != null && (sats / 1e8) * price >= 1_000_000) {
    // The currency's own sign, wherever this language puts it.
    const zero = new Intl.NumberFormat(undefined, { style: "currency", currency, maximumFractionDigits: 0 }).format(0);
    return { value: zero.replace("0", compactNumber((sats / 1e8) * price)), suffix: "" };
  }
  return null;
}
