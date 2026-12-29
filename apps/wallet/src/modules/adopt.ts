import type { AccountInfo, InstalledModule, Layout } from "../api/types";
import { moduleAccount, moduleType } from "./catalog";
import { resolveAccount, walletHasCard } from "./AccountModule";

/** The card type for an account a person adds (hot accounts have their own). */
function cardFor(a: AccountInfo): string | null {
  if (a.rail === "liquid") return "liquid";
  switch (a.custody.type) {
    case "hardware":
      return "hardware";
    case "multisig":
      return "vault";
    case "watchOnly":
      return "watch";
    case "mint":
      return "ecash";
    default:
      return null;
  }
}

/**
 * The private accounts' screen before it's been customised: their balance,
 * a card for each, their activity.
 */
export function defaultPrivateModules(accounts: AccountInfo[], base: Layout): InstalledModule[] {
  if (!accounts.length) return [];
  const cards = adoptAccounts(accounts, { ...base, modules: [] }, []).layout?.modules ?? [];
  return [{ id: "balance", size: "large" }, ...cards, { id: "activity", size: "large" }];
}

/** A private account that has just arrived gets a card on a customised screen. */
export function withCardFor(accounts: AccountInfo[], modules: InstalledModule[], base: Layout, id: string): InstalledModule[] {
  const known = accounts.filter((a) => a.id !== id).map((a) => a.id);
  return adoptAccounts(accounts, { ...base, modules }, known).layout?.modules ?? modules;
}

/**
 * Give accounts a card on this device's home screen. Each kind of device
 * keeps its own layout, so an account added on a linked phone arrives here
 * without one: a "Set up" card of the same kind takes it, else it gets a new
 * card. Accounts this device has already seen are left alone, so removing a
 * card sticks. `known` is null the first time (nothing is added then, only
 * "Set up" cards filled). Returns the layout if it changed, and the accounts
 * now known.
 */
export function adoptAccounts(
  accounts: AccountInfo[],
  layout: Layout,
  known: string[] | null,
): { layout: Layout | null; known: string[] } {
  const modules = [...layout.modules];
  const shown = new Set(modules.map((m) => resolveAccount(accounts, m.id)?.id).filter(Boolean));
  let changed = false;
  for (const a of accounts) {
    const card = cardFor(a);
    if (!card || shown.has(a.id) || walletHasCard(accounts, { modules }, a)) continue;
    const empty = modules.findIndex((m) => moduleType(m.id) === card && !moduleAccount(m));
    if (empty >= 0) {
      modules[empty] = { ...modules[empty], id: `${card}:${a.id}` };
    } else if (known && !known.includes(a.id)) {
      modules.push({ id: `${card}:${a.id}`, size: "small" });
    } else {
      continue;
    }
    shown.add(a.id);
    changed = true;
  }
  const all = new Set([...(known ?? []), ...accounts.map((a) => a.id)]);
  return { layout: changed ? { ...layout, modules } : null, known: [...all] };
}

/**
 * A watch-only account that became a hardware account ("Connect to spend",
 * here or on a linked device) keeps its card: same place, same size, now the
 * device's kind. If that device's wallet already has a card, its accounts
 * live there, so the old card goes. Null when nothing needs changing.
 */
export function retypeCards(accounts: AccountInfo[], modules: InstalledModule[]): InstalledModule[] | null {
  let changed = false;
  const out: InstalledModule[] = [];
  for (const m of modules) {
    const a = moduleType(m.id) === "watch" && moduleAccount(m) ? resolveAccount(accounts, m.id) : undefined;
    if (!a || a.custody.type !== "hardware") {
      out.push(m);
      continue;
    }
    changed = true;
    if (!walletHasCard(accounts, { modules }, a)) out.push({ ...m, id: `hardware:${a.id}` });
  }
  return changed ? out : null;
}
