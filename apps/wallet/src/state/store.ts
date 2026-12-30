import { applyTheme, THEMES, type Appearance, type ThemeId } from "../theme";
import { adoptAccounts, defaultPrivateModules, retypeCards } from "../modules/adopt";
import { pinPrompt } from "../components/PinPrompt";
import { noteMintCounts, setBalancesHidden } from "../format";
import { create } from "zustand";
import { api } from "../api";
import type { AccountInfo, InstalledModule, Layout, Payment, SpendStyle, WalletStatus } from "../api/types";
import { errorText, type Unit } from "../format";
import { buzz } from "../components/SuccessCheck";
import { normalize, SYNCED_KEYS, type Synced, type SyncedKey } from "./synced";

export type SheetName =
  | { name: "pay"; prefill?: string; from?: string; bill?: { payee: string; name: string; sats: number; fiatCents: number | null; currency: string; rates?: Record<string, number> }; /** Where to go instead of closing: once it is sent, or if it is cancelled (RoboSats' holds come back to the trade). */ returnTo?: { done: SheetName; cancel: SheetName } }
  | { name: "receive"; account?: string }
  | { name: "move"; from?: string; to?: string; amount?: number }
  | { name: "gallery"; screen?: "spend" | "trade" }
  /** `thenSecure`: adding a hardware wallet from an inheritance vault's "Secure funds", which then carries on to the move. */
  | { name: "add-account"; kind: "multisig" | "hardware" | "watchOnly" | "ecash" | "savings" | "liquid"; thenSecure?: string; device?: string; /** Connect to spend: the watch-only account to connect a device to. */ connect?: string }
  | { name: "hw-compare"; device?: string; from?: "add"; thenSecure?: string }
  /** Inheritance vaults: set one up, reset its timer, the heir's key check and "Secure funds". */
  /** Basic mode's hardware suggestion: the short explanation. */
  | { name: "why-hardware" }
  /** Right after adding a hardware wallet: offer to move the extra from Spending to it. */
  | { name: "sweep-offer"; to: string }
  | { name: "inherit-setup" }
  | { name: "inherit-reset"; account: string }
  | { name: "inherit-check"; account: string }
  | { name: "inherit-secure"; account: string; to?: string }
  | { name: "swap"; from?: string; to?: string }
  | { name: "about-liquid"; back?: "add" }
  | { name: "account"; id: string }
  | { name: "settings"; page?: string }
  | { name: "ecash-token"; account: string }
  | { name: "tx"; id: string; back?: string }
  | { name: "coins"; account: string }
  | { name: "discover"; found: import("../api/types").FoundAccount[] }
  | { name: "contacts"; add?: string }
  | { name: "checkin" }
  | { name: "nwc" }
  | { name: "nostr-id" }
  | { name: "devices" }
  | { name: "accounts" }
  /** `heir`: opened as "Join an inheritance" (anyone can; a group vault's invite needs Advanced). */
  | { name: "group-join"; code?: string; heir?: boolean }
  | { name: "group"; groupId?: string }
  /** A payment in a group vault: who's signed, sign or decline. */
  | { name: "group-spend"; account: string; id: string }
  | { name: "group-chat"; groupId: string; spend?: string }
  | { name: "group-verify"; groupId: string }
  | { name: "group-leave"; account: string }
  /** Introduce the vault to our hardware wallet, device by device. */
  | { name: "group-hw"; account: string; device: string }
  | { name: "vault" }
  | { name: "vault-export"; account: string }
  | { name: "proposal"; id: string }
  // Spend: the Bitrefill shop (optionally straight to one product), and saved cards.
  | { name: "bitrefill"; product?: string; category?: string }
  | { name: "cards" }
  | { name: "bitrefill-orders" }
  | { name: "card"; id: string }
  | { name: "card-edit"; id?: string }
  | { name: "btcmap" }
  | { name: "freedomia" }
  /** Bitcoin Well: the e-Transfer details for buying, or the set-up form. */
  | { name: "bitcoinwell"; page?: "buy" | "setup" | "bills" | "pay" | "payee"; then?: "sell"; payee?: string }
  /** Hodl Hodl: offers (the default), connecting, the list of trades, one offer or one trade. */
  | { name: "hodlhodl"; page?: "offers" | "connect" | "trades"; offer?: string; trade?: string }
  | { name: "robosats"; side?: "buy" | "sell"; page?: "trades" | "post"; trade?: string; /** Back from the pay screen: what was just handed over. */ back?: "bond" | "escrow" }
  | { name: "btcmap-place"; id: number };

interface Toast {
  kind: "ok" | "error";
  text: string;
}

interface State {
  status: WalletStatus | "loading";
  /** Set when startup fails, so the user sees why instead of a blank screen. */
  bootError: string | null;
  accounts: AccountInfo[];
  activity: Payment[];
  /**
   * The private accounts are on screen (a private PIN was entered): then
   * `accounts` and `activity` are theirs alone, and the wallet's own stay
   * out of sight until they're closed. Never both at once, so private
   * accounts can't turn up in a total, a picker or the activity list.
   */
  privateOpen: boolean;
  /** While the private screen is open and its total includes the home screen: what the home screen's wallets hold (sats). Never stored. */
  homeTotal: number | null;
  /** Set one module's own settings (kept with the layout it is on). */
  setModuleConfig(id: string, config: Record<string, unknown>): Promise<void>;
  /** A new private PIN has been typed twice (before its first account). */
  privateConfirmed: boolean;
  enterPrivate(pin: string): Promise<void>;
  leavePrivate(): Promise<void>;
  /** Show balances and activity amounts as dots (this device only). */
  hideBalances: boolean;
  setHideBalances(v: boolean): void;
  layout: Layout | null;
  /**
   * The accounts have been read at least once since the wallet opened. Until
   * then the home screen is drawn from its saved layout alone, and tiles show
   * a quiet placeholder instead of "0" or "Set up".
   */
  loaded: boolean;
  unit: Unit;
  /** The fiat currency shown right now (and under amounts). One of `currencies`. */
  currency: string;
  /** Fiat currencies the user picked; tapping a balance cycles sats, BTC, then each of these. */
  currencies: string[];
  setCurrencies(list: string[]): void;
  prices: Record<string, number | null>;
  theme: ThemeId;
  appearance: Appearance;
  setTheme(t: ThemeId): void;
  setAppearance(a: Appearance): void;
  price: number | null;
  editing: boolean;
  sheet: SheetName | null;
  /** Vault accounts run with other people (group vaults). */
  groupAccounts: string[];
  /** Inheritance vaults here and our part in each (an heir's vault isn't counted in their total). */
  inherit: import("../api/types").InheritRole[];
  /** Desktop window: a sidebar and pages instead of a phone screen. */
  desktop: boolean;
  /** Desktop: what the main area shows. */
  page: { kind: "home" } | { kind: "account"; id: string } | { kind: "spend" } | { kind: "trade" };
  toast: Toast | null;
  syncing: boolean;
  isMock: boolean;
  unavailable: { id: string; name?: string | null; reason: string }[];
  /** Can the wallet reach its chain server (checked every minute). */
  chain: import("../api/types").ChainStatus | null;
  /** Spending's last sync and funds to recover (checked with `chain`). */
  spendingHealth: import("../api/types").SpendingHealth | null;
  /** Ecash accounts whose mint this device can reach, or not (checked with `chain`). */
  ecashContact: Record<string, import("../api/types").MintContact>;
  /** Every ecash account, switched-off ones included (Settings → Ecash, and what to hide). */
  ecashMints: import("../api/types").EcashMint[];
  /** Alerts, contacts, auto-sweep, check-ins: saved in the wallet (and its backup). */
  synced: Synced;
  setSynced<K extends SyncedKey>(key: K, value: Synced[K]): void;

  boot(): Promise<void>;
  refresh(): Promise<void>;
  /** `manual`: the user asked, so say if it fails. Background syncs stay quiet. */
  sync(manual?: boolean): Promise<void>;
  setStatus(s: WalletStatus): void;
  /** Apply the preferences saved in the wallet (restored from backup or set on another device). */
  loadPrefs(): Promise<void>;
  /** Set right after restoring from a phrase: look for accounts with history. */
  restored: boolean;
  cycleUnit(): void;
  setEditing(v: boolean): void;
  open(s: SheetName): void;
  close(): void;
  setDesktop(on: boolean): void;
  showPage(page: State["page"]): void;
  notify(kind: Toast["kind"], text: string): void;
  fail(e: unknown): void;

  addModule(m: InstalledModule): Promise<void>;
  removeModule(id: string): Promise<void>;
  resizeModule(id: string, sizes: InstalledModule["size"][]): Promise<void>;
  reorder(ids: string[]): Promise<void>;
  setAdvanced(v: boolean, keep?: (moduleId: string) => boolean): Promise<void>;
  setSpendStyle(v: SpendStyle): Promise<void>;
}

const UNITS: Unit[] = ["sats", "btc", "fiat"];
const SIZES: InstalledModule["size"][] = ["small", "medium", "large"];

function loadPref<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

/** Preferences that travel with the wallet backup (not just this device). */
const SYNCED_PREFS = ["unit", "currency", "currencies", "theme", "appearance", "qrDensity", ...SYNCED_KEYS] as const;
let prefsTimer: ReturnType<typeof setTimeout> | undefined;
let prefsReady = false;

function readPref(key: string): unknown {
  try {
    const v = localStorage.getItem(key);
    return v === null ? undefined : JSON.parse(v);
  } catch {
    return undefined;
  }
}

/** Save this device's synced preferences into the wallet (and so its backup), debounced. */
export function pushPrefs() {
  if (!prefsReady) return;
  clearTimeout(prefsTimer);
  prefsTimer = setTimeout(() => {
    const prefs: Record<string, unknown> = {};
    for (const k of SYNCED_PREFS) {
      const v = readPref(k);
      if (v !== undefined) prefs[k] = v;
    }
    void api()
      .then((a) => a.savePrefs(prefs))
      .catch(() => {});
  }, 1500);
}

/**
 * Save the synced preferences now, without the usual wait: for a setting the
 * wallet itself acts on (ecash on or off), so the screen can show the result.
 */
export async function flushPrefs(): Promise<void> {
  if (!prefsReady) return;
  clearTimeout(prefsTimer);
  const prefs: Record<string, unknown> = {};
  for (const k of SYNCED_PREFS) {
    const v = readPref(k);
    if (v !== undefined) prefs[k] = v;
  }
  await (await api()).savePrefs(prefs);
}

function savePref(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* preferences are best-effort */
  }
  if ((SYNCED_PREFS as readonly string[]).includes(key)) pushPrefs();
}

let toastTimer: ReturnType<typeof setTimeout> | undefined;
/** The point of sale is on screen: no payment toasts (they name accounts; the till shows its own "Paid"). */
let quietPayments = false;
export function setQuietPayments(on: boolean) {
  quietPayments = on;
}
let unlisten: (() => void) | null = null;

export const useWallet = create<State>((set, get) => {
  async function persistLayout(layout: Layout) {
    // The private accounts' screen is saved sealed with them, never in the
    // wallet's settings.
    if (get().privateOpen) {
      // Before the first account there's nothing to lay out: the screen
      // starts from the usual balance, cards and activity once there is.
      if (!get().accounts.length) return;
      set({ layout });
      await (await api()).privateSaveModules(layout.modules);
      return;
    }
    set({ layout });
    await (await api()).saveLayout(layout);
  }

  return {
    status: "loading",
    bootError: null,
    accounts: [],
    activity: [],
    privateOpen: false,
    homeTotal: null,
    async setModuleConfig(id, config) {
      const layout = get().layout;
      if (!layout) return;
      await persistLayout({ ...layout, modules: layout.modules.map((m) => (m.id === id ? { ...m, config: { ...((m.config as object) ?? {}), ...config } } : m)) });
      if (get().privateOpen) await get().refresh();
    },
    privateConfirmed: false,
    hideBalances: (setBalancesHidden(loadPref("hideBalances", false)), loadPref("hideBalances", false)),
    layout: null,
    loaded: false,
    unit: loadPref<Unit>("unit", "sats"),
    currency: loadPref("currency", "CAD"),
    currencies: (() => {
      const list = loadPref<string[]>("currencies", []);
      const main = loadPref("currency", "CAD");
      return list.length ? list : [main];
    })(),
    prices: {},
    setCurrencies(list) {
      if (!list.length) return;
      const currency = list.includes(get().currency) ? get().currency : list[0];
      savePref("currencies", list);
      savePref("currency", currency);
      set({ currencies: list, currency, price: get().prices[currency] ?? null });
      void get().refresh();
    },
    restored: false,
    theme: loadPref<ThemeId>("theme", "sessions"),
    appearance: loadPref<Appearance>("appearance", "dark"),
    setTheme(theme) {
      const def = THEMES.find((t) => t.id === theme) ?? THEMES[0];
      const appearance = def.preferred;
      savePref("theme", theme);
      savePref("appearance", appearance);
      applyTheme(theme, appearance);
      set({ theme, appearance });
    },
    setAppearance(appearance) {
      savePref("appearance", appearance);
      applyTheme(get().theme, appearance);
      set({ appearance });
    },
    price: null,
    editing: false,
    sheet: null,
    desktop: false,
    page: { kind: "home" },
    groupAccounts: [],
    inherit: [],
    toast: null,
    syncing: false,
    isMock: false,
    unavailable: [],
    chain: null,
    spendingHealth: null,
    ecashContact: {},
    ecashMints: [],
    synced: Object.fromEntries(SYNCED_KEYS.map((k) => [k, normalize(k, loadPref(k, undefined))])) as unknown as Synced,
    setSynced(key, value) {
      // With private accounts on screen nothing is saved: a setting could
      // name one of them, and settings are in the backup.
      if (get().privateOpen) return;
      savePref(key, value);
      set({ synced: { ...get().synced, [key]: value } });
    },

    async boot() {
      set({ bootError: null });
      try {
        const a = await api();
        let status = await Promise.race([
          a.status(),
          new Promise<never>((_, reject) => setTimeout(() => reject(new Error("The wallet engine didn't respond within 15 seconds.")), 15_000)),
        ]);
        // The wallet kept running while the app's screen was closed (it was
        // watching for payments): opening the app again asks for the passcode.
        if (status === "unlocked" && !a.isMock) {
          await a.lock();
          status = await a.status();
        }
        set({ isMock: a.isMock, status });
        if (status === "unlocked") {
          await get().refresh();
          void get().loadPrefs();
        }
        // Refresh as soon as an account reports a change (debounced).
        if (!unlisten) {
          let t: ReturnType<typeof setTimeout> | undefined;
          // A payment landed while the Receive screen isn't the one showing it.
          void a.onPayment((e) => {
            const sheet = get().sheet;
            if (get().status !== "unlocked" || sheet?.name === "receive") return;
            if (quietPayments) {
              void get().refresh();
              return;
            }
            const amount = `${e.amountSat.toLocaleString("en-US")} sats`;
            const text =
              e.kind === "received"
                ? `Received ${amount} in ${e.accountName}`
                : e.kind === "confirmed"
                  ? `${amount} confirmed in ${e.accountName}`
                  : `Incoming ${amount} to ${e.accountName}`;
            get().notify("ok", text);
            buzz();
            void get().refresh();
          });
          void a.onStateRestored(() => {
            void get().refresh();
            void get().loadPrefs();
          });
          // Coming back to the app: pick up changes from linked devices.
          let lastSync = 0;
          document.addEventListener("visibilitychange", () => {
            if (document.visibilityState !== "visible" || get().status !== "unlocked") return;
            if (Date.now() - lastSync < 60_000) return;
            lastSync = Date.now();
            void a.syncNow("both").catch(() => {});
          });
          unlisten = await a.onChange(() => {
            clearTimeout(t);
            t = setTimeout(() => {
              if (get().status === "unlocked") void get().refresh();
            }, 300);
          });
        }
      } catch (e) {
        set({ bootError: errorText(e) });
      }
    },

    async enterPrivate(pin) {
      const view = await (await api()).privateOpen(pin);
      const base = get().layout;
      set({
        privateOpen: true,
        privateConfirmed: view.accounts.length > 0,
        accounts: view.accounts,
        activity: [],
        layout: base && { ...base, modules: view.modules ?? defaultPrivateModules(view.accounts, base) },
        sheet: null,
        page: { kind: "home" },
        editing: false,
      });
      void get().sync();
    },
    async leavePrivate() {
      await (await api()).privateClose().catch(() => {});
      if (!get().privateOpen) return;
      set({ privateOpen: false, homeTotal: null, accounts: [], activity: [], layout: null, loaded: false, sheet: null, page: { kind: "home" }, editing: false });
      await get().refresh();
    },
    setHideBalances(v) {
      savePref("hideBalances", v);
      setBalancesHidden(v);
      set({ hideBalances: v });
    },

    async refresh() {
      const a = await api();
      try {
        const fiats = get().currencies;
        // Private accounts on screen: show them and nothing else. If the
        // wallet closed them meanwhile (locked, or restored from the
        // backup), go back to the wallet's own.
        const view = get().privateOpen ? await a.privateView() : null;
        if (get().privateOpen && !view?.open) set({ privateOpen: false, accounts: [], activity: [], layout: null, loaded: false, sheet: null, editing: false });
        const inPrivate = !!view?.open;
        // The price comes from the internet and can take its time (or never
        // come): nothing below waits for it. It is filled in when it arrives.
        void Promise.all(fiats.map((c) => a.btcPrice(c).catch(() => null))).then((list) => {
          if (get().status !== "unlocked") return;
          const prices = Object.fromEntries(fiats.map((c, i) => [c, list[i]]));
          set({ prices, price: prices[get().currency] ?? null });
        });
        // First look since the wallet opened: draw the home screen from its
        // saved layout straight away, and let the rest fill in.
        if (!inPrivate && get().layout === null) {
          const early = await a.layout().catch(() => null);
          if (early && get().layout === null && !get().privateOpen && get().status === "unlocked") set({ layout: early });
        }
        const [accounts, activity, ownLayout, unavailable, groupAccounts, ecashMints, inherit] = await Promise.all([
          inPrivate ? Promise.resolve(view!.accounts) : a.accounts(),
          inPrivate ? a.privateActivity(50) : a.activity(50),
          a.layout(),
          a.unavailableAccounts().catch(() => []),
          a.groupAccounts().catch(() => [] as string[]),
          a.ecashMints().catch(() => []),
          a.inheritRoles().catch(() => [] as import("../api/types").InheritRole[]),
        ]);
        // Closed or opened while this was loading: the next refresh shows it.
        if (get().privateOpen !== inPrivate) return;
        // The private screen has modules of its own; everything else about
        // the layout (Advanced mode…) is the wallet's.
        const loaded = inPrivate ? { ...ownLayout, modules: view!.modules ?? defaultPrivateModules(accounts, ownLayout) } : ownLayout;
        // A watch-only account that became a hardware account (here or on a
        // linked device) keeps its card, as the device's kind.
        const retyped = loaded ? retypeCards(accounts, loaded.modules) : null;
        const layout = retyped ? { ...loaded, modules: retyped } : loaded;
        noteMintCounts(ecashMints.reduce<Record<string, number>>((n, m) => ({ ...n, [m.wallet]: (n[m.wallet] ?? 0) + 1 }), {}));
        // The private total can take in the home screen's wallets too:
        // asked for only then, summed here, kept in memory only.
        const wantsHome = inPrivate && (layout?.modules ?? []).some((m) => (m.config as { withHome?: boolean } | undefined)?.withHome === true);
        const homeTotal = wantsHome ? (await a.accounts().catch(() => [] as AccountInfo[])).reduce((s, x) => s + x.balance.confirmed + x.balance.pendingIn, 0) : null;
        if (get().privateOpen !== inPrivate) return;
        set({ accounts, activity, layout, loaded: true, unavailable, groupAccounts, ecashMints, homeTotal, inherit });
        // Saved where it lives (the private screen's only once it has been
        // customised: the default one is worked out from the accounts).
        if (retyped && layout && (!inPrivate || view!.modules)) await persistLayout(layout);
        // Accounts added on a linked device get a card here too (never
        // private ones: they have no place on the home screen).
        if (layout && !inPrivate) {
          const adopted = adoptAccounts(accounts, layout, loadPref<string[] | null>("knownAccounts", null));
          savePref("knownAccounts", adopted.known);
          if (adopted.layout) await persistLayout(adopted.layout);
        }
      } catch (e) {
        get().fail(e);
      }
    },

    async sync(manual = false) {
      if (get().syncing) return;
      set({ syncing: true });
      // Show what's already known straight away; the network catches up after.
      void get().refresh();
      try {
        await (await api()).sync(manual);
        await get().refresh();
      } catch (e) {
        if (manual) get().fail(e);
        else console.warn("background sync:", e);
      } finally {
        set({ syncing: false });
      }
    },

    setStatus(status) {
      set({ status });
      if (status === "unlocked") {
        void get().refresh();
        void get().loadPrefs();
      } else prefsReady = false;
    },

    async loadPrefs() {
      try {
        const saved = await (await api()).prefs();
        if (Object.keys(saved).length) {
          for (const k of SYNCED_PREFS) if (k in saved) localStorage.setItem(k, JSON.stringify(saved[k]));
          const theme = (saved.theme as ThemeId) ?? get().theme;
          const appearance = (saved.appearance as Appearance) ?? get().appearance;
          applyTheme(theme, appearance);
          set({
            theme,
            appearance,
            unit: (saved.unit as Unit) ?? get().unit,
            currency: (saved.currency as string) ?? get().currency,
            currencies: (saved.currencies as string[]) ?? get().currencies,
            synced: Object.fromEntries(SYNCED_KEYS.map((k) => [k, normalize(k, k in saved ? saved[k] : readPref(k))])) as unknown as Synced,
          });
          prefsReady = true;
          void get().refresh();
        } else {
          // First time: this device's choices become the wallet's.
          prefsReady = true;
          pushPrefs();
        }
      } catch {
        prefsReady = true;
      }
    },

    cycleUnit() {
      // sats → BTC → each chosen fiat currency → sats
      const { unit, currency, currencies, prices } = get();
      const i = currencies.indexOf(currency);
      if (unit === "fiat" && i >= 0 && i < currencies.length - 1) {
        const next = currencies[i + 1];
        savePref("currency", next);
        set({ currency: next, price: prices[next] ?? null });
        return;
      }
      const nextUnit = UNITS[(UNITS.indexOf(unit) + 1) % UNITS.length];
      savePref("unit", nextUnit);
      if (nextUnit === "fiat" && currencies.length) {
        const first = currencies[0];
        savePref("currency", first);
        set({ unit: nextUnit, currency: first, price: prices[first] ?? null });
      } else set({ unit: nextUnit });
    },

    setEditing(editing) {
      set({ editing });
    },
    open(sheet) {
      // A new private PIN is typed again before its first account goes
      // under it, so a slip of the finger can't hide an account for good.
      if (sheet.name === "add-account" && get().privateOpen && !get().privateConfirmed) {
        void (async () => {
          const again = await pinPrompt("Enter the PIN again", "These accounts will only ever open with this PIN. There's no way to reset it: if you forget it, add them again from the device.", "Continue");
          if (again === null) return;
          try {
            if (!(await (await api()).privateConfirm(again))) return get().notify("error", "That's not the PIN you just entered. Close and start again.");
            set({ privateConfirmed: true });
            get().open(sheet);
          } catch (e) {
            get().fail(e);
          }
        })();
        return;
      }
      // On the desktop an account is a page beside the sidebar, not a sheet
      // (private accounts have no sidebar: theirs is a sheet everywhere).
      if (get().desktop && sheet.name === "account" && !get().privateOpen) {
        set({ page: { kind: "account", id: sheet.id }, sheet: null, editing: false });
        return;
      }
      // The module gallery belongs to edit mode; everything else leaves it.
      set({ sheet, editing: sheet.name === "gallery" || sheet.name === "add-account" ? get().editing : false });
    },
    setDesktop(desktop) {
      if (desktop === get().desktop) return;
      const { sheet, page } = get();
      // Carry an open account across: phone sheet ⇄ desktop page.
      if (desktop && sheet?.name === "account") set({ desktop, page: { kind: "account", id: sheet.id }, sheet: null });
      else if (!desktop && page.kind === "account") set({ desktop, page: { kind: "home" }, sheet: sheet ?? { name: "account", id: page.id } });
      else set({ desktop });
    },
    showPage(page) {
      set({ page, editing: false });
    },
    close() {
      set({ sheet: null });
    },

    notify(kind, text) {
      clearTimeout(toastTimer);
      set({ toast: { kind, text } });
      toastTimer = setTimeout(() => set({ toast: null }), 3200);
    },
    fail(e) {
      get().notify("error", errorText(e));
    },

    async addModule(m) {
      const layout = get().layout;
      if (!layout || layout.modules.some((x) => x.id === m.id)) return;
      await persistLayout({ ...layout, modules: [...layout.modules, m] });
    },
    async removeModule(id) {
      const layout = get().layout;
      if (!layout) return;
      await persistLayout({ ...layout, modules: layout.modules.filter((m) => m.id !== id) });
    },
    async resizeModule(id, sizes) {
      const layout = get().layout;
      if (!layout) return;
      const allowed = sizes.length ? sizes : SIZES;
      await persistLayout({
        ...layout,
        modules: layout.modules.map((m) =>
          m.id === id ? { ...m, size: allowed[(allowed.indexOf(m.size) + 1) % allowed.length] } : m,
        ),
      });
    },
    async reorder(ids) {
      const layout = get().layout;
      if (!layout) return;
      const byId = new Map(layout.modules.map((m) => [m.id, m]));
      await persistLayout({ ...layout, modules: ids.map((id) => byId.get(id)!).filter(Boolean) });
    },
    async setSpendStyle(spendStyle) {
      const layout = get().layout;
      if (!layout) return;
      await persistLayout({ ...layout, spendStyle });
    },
    async setAdvanced(advanced, keep) {
      const layout = get().layout;
      if (!layout) return;
      // Leaving Advanced: only the modules the caller keeps, and sends go back to Efficient.
      const modules = keep ? layout.modules.filter((m) => keep(m.id)) : layout.modules;
      await persistLayout({ ...layout, advanced, modules, spendStyle: advanced ? layout.spendStyle : "efficient" });
    },
  };
});
