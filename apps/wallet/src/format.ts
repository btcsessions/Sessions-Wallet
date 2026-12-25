import type { AccountInfo, Method } from "./api/types";
import { local } from "./clock";
import { shortValue } from "./compact";

export type Unit = "sats" | "btc" | "fiat";

const satsFmt = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 });

export function formatSats(sats: number): string {
  return satsFmt.format(sats);
}

/** 0.04 250 000 — BTC with the last six digits grouped so sats stay readable. */
export function formatBtc(sats: number): string {
  const s = (sats / 1e8).toFixed(8);
  const [whole, frac] = s.split(".");
  return `${whole}.${frac.slice(0, 2)} ${frac.slice(2, 5)} ${frac.slice(5)}`;
}

export function formatFiat(sats: number, price: number | null, currency: string): string {
  if (price == null) return "—";
  const v = (sats / 1e8) * price;
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency,
    maximumFractionDigits: v < 100 ? 2 : 0,
  }).format(v);
}

/** "Hide balances" is on: balances and activity amounts show as dots. */
let hidden = false;
export const HIDDEN_AMOUNT = "•••••";
export function setBalancesHidden(v: boolean) {
  hidden = v;
}
/** A balance or activity amount as text: dots while balances are hidden. */
export function balanceText(text: string): string {
  return hidden ? HIDDEN_AMOUNT : text;
}

export function amountParts(sats: number, unit: Unit, price: number | null, currency: string): { value: string; suffix: string } {
  if (hidden) return { value: HIDDEN_AMOUNT, suffix: "" };
  switch (unit) {
    case "sats":
      return { value: formatSats(sats), suffix: "sats" };
    case "btc":
      return { value: formatBtc(sats), suffix: "BTC" };
    case "fiat":
      return { value: formatFiat(sats, price, currency), suffix: "" };
  }
}

/**
 * An amount for a small tile, where a long number doesn't fit (see `compact.ts`).
 * The full figure is always on the account's own screen and on larger tiles.
 */
export function shortParts(sats: number, unit: Unit, price: number | null, currency: string): { value: string; suffix: string } {
  if (hidden) return amountParts(sats, unit, price, currency);
  return shortValue(sats, unit, price, currency) ?? amountParts(sats, unit, price, currency);
}

export function signed(sats: number, dir: "incoming" | "outgoing" | "internal"): string {
  const s = formatSats(sats);
  return dir === "incoming" ? `+${s}` : dir === "outgoing" ? `−${s}` : s;
}

export const METHOD_LABEL: Record<Method, string> = {
  bitcoinAddress: "Bitcoin",
  bolt11: "Lightning",
  bolt12: "Lightning offer",
  lightningAddress: "Lightning address",
  lnurl: "LNURL",
  sparkAddress: "Spark",
  liquidAddress: "Liquid",
  cashuToken: "Ecash",
  silentPayment: "Silent payment",
};

/** What an account holds, unconfirmed incoming included (it can be spent at 0-conf). */
export function held(a: AccountInfo): number {
  return a.balance.confirmed + a.balance.pendingIn;
}

export function accountColor(a: AccountInfo): string {
  if (a.rail === "spark") return "var(--rail-spark)";
  if (a.rail === "ecash") return "var(--rail-ecash)";
  if (a.rail === "liquid") return "var(--rail-liquid)";
  if (a.custody.type === "multisig") return "var(--rail-vault)";
  if (a.custody.type === "hardware") return "var(--rail-hardware)";
  if (a.custody.type === "watchOnly") return "var(--rail-watch)";
  return "var(--rail-onchain)";
}

/** How many mints each ecash wallet has (wallet id → count), kept by the store. */
let mintCounts: Record<string, number> = {};
export function noteMintCounts(counts: Record<string, number>) {
  mintCounts = counts;
}

/** How many mints an ecash wallet spans (1 when it isn't one of several). */
export function mintCountOf(id: string): number {
  return mintCounts[id] ?? 1;
}

export function accountKind(a: AccountInfo): string {
  switch (a.custody.type) {
    case "hot":
      return a.rail === "spark" ? "Lightning & Spark" : a.rail === "liquid" ? "Liquid" : "On-chain";
    case "hardware":
      return a.custody.device;
    case "multisig":
      return `${a.custody.threshold}-of-${a.custody.total} vault`;
    case "watchOnly":
      return "Watch-only";
    case "mint":
      // Several mints: how many, not which (that's in the wallet's Mints).
      if ((mintCounts[a.id] ?? 1) > 1) return `Ecash at ${mintCounts[a.id]} mints`;
      try {
        return `Ecash from ${new URL(a.custody.url).host}`;
      } catch {
        return "Ecash";
      }
  }
}

export function relativeTime(unix: number): string {
  const diff = Date.now() / 1000 - unix;
  if (diff < 60) return "Just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} min ago`;
  if (diff < 86_400) return `${Math.floor(diff / 3600)} h ago`;
  if (diff < 7 * 86_400) return local(new Date(unix * 1000)).toLocaleDateString(undefined, { weekday: "long" });
  return local(new Date(unix * 1000)).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

export function errorText(e: unknown): string {
  // Never blank: screens show an error only when there is text to show.
  const said = typeof e === "string" ? e : e instanceof Error ? e.message : "";
  return said.trim() || "Something went wrong";
}
