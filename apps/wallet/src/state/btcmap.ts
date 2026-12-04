import { create } from "zustand";
import { api } from "../api";
import type { BtcKind, BtcMapStatus, BtcNearby, BtcPlace } from "../api/types";
import type { IconName } from "../components/Icon";
import { errorText } from "../format";

/**
 * BTC Map on the Spend screen: places that take bitcoin near a point.
 *
 * The list of places is on the device and the looking is done there. Where
 * the user is stays in memory here and is never saved or sent. What is saved
 * (this device only): whether the module is set up, a city if one was picked
 * instead of the device's location, and the distance.
 */

function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* preferences are best-effort */
  }
}

export interface City {
  name: string;
  /** Two letters. */
  country: string;
  lat: number;
  lon: number;
}

/** Where to look around: this device's location, or a city picked from the list. */
export type Where = { kind: "here" } | ({ kind: "city" } & City);

/** Miles where people use them. */
export const MILES = /-(US|GB|LR|MM)\b/i.test(typeof navigator === "undefined" ? "" : navigator.language);

/** The distances offered, in km (`null`: any distance). Round numbers in either unit. */
export const RADII: (number | null)[] = MILES ? [1.609, 8.047, 40.234, null] : [1, 5, 25, null];
const DEFAULT_RADIUS = RADII[1];

export function radiusLabel(km: number | null): string {
  if (km === null) return "Any";
  return MILES ? `${Math.round(km / 1.609344)} mi` : `${km} km`;
}

/** "350 m", "1.4 km", "12 km" (or feet and miles). */
export function distanceLabel(m: number): string {
  if (MILES) {
    const mi = m / 1609.344;
    if (mi < 0.1) return `${Math.max(10, Math.round((m * 3.28084) / 10) * 10)} ft`;
    return mi < 10 ? `${mi.toFixed(1)} mi` : `${Math.round(mi)} mi`;
  }
  if (m < 1000) return `${Math.max(10, Math.round(m / 10) * 10)} m`;
  return m < 10_000 ? `${(m / 1000).toFixed(1)} km` : `${Math.round(m / 1000)} km`;
}

export const KINDS: { id: BtcKind; name: string; one: string }[] = [
  { id: "food", name: "Food", one: "Food and drink" },
  { id: "groceries", name: "Groceries", one: "Groceries" },
  { id: "shops", name: "Shops", one: "Shop" },
  { id: "services", name: "Services", one: "Service" },
  { id: "stay", name: "Stay", one: "Place to stay" },
  { id: "atm", name: "ATMs", one: "Bitcoin ATM" },
];

export const KIND_ICON: Record<BtcKind, IconName> = { food: "cup", groceries: "basket", shops: "bag", services: "scissors", atm: "atm", stay: "bed" };

/** What the outer ring of the radar stands for, in metres. */
export function reachOf(radius: number | null, places: BtcPlace[]): number {
  if (radius !== null) return radius * 1000;
  // Any distance: far enough for the nearest handful.
  const far = places[Math.min(places.length, 12) - 1]?.distanceM ?? 5000;
  return Math.max(1000, far);
}

/** A phone can say where it is; the desktop app's window can't. */
export const CAN_LOCATE = typeof navigator !== "undefined" && /android|iphone|ipad/i.test(navigator.userAgent) && "geolocation" in navigator;

/** A position is good for this long before the device is asked again. */
const POINT_FOR_MS = 3 * 60_000;

function locate(): Promise<{ lat: number; lon: number }> {
  return new Promise((resolve, reject) => {
    if (!CAN_LOCATE) return reject("This device can't share its location with the wallet. Pick a city instead.");
    navigator.geolocation.getCurrentPosition(
      (p) => resolve({ lat: p.coords.latitude, lon: p.coords.longitude }),
      (e) =>
        reject(
          e.code === e.PERMISSION_DENIED
            ? "Location is turned off for Sessions Wallet. Allow it in your phone's settings, or pick a city."
            : e.code === e.TIMEOUT
              ? "Finding your location took too long. Try again, or pick a city."
              : "Couldn't find your location. Try again, or pick a city.",
        ),
      { enableHighAccuracy: true, timeout: 20_000, maximumAge: 60_000 },
    );
  });
}

function validWhere(w: unknown): Where | null {
  if (!w || typeof w !== "object") return null;
  const v = w as Partial<City> & { kind?: string };
  if (v.kind === "here") return { kind: "here" };
  if (v.kind === "city" && typeof v.name === "string" && typeof v.lat === "number" && typeof v.lon === "number") {
    return { kind: "city", name: v.name, country: typeof v.country === "string" ? v.country : "", lat: v.lat, lon: v.lon };
  }
  return null;
}

interface BtcMapState {
  /** Where to look around; `null` until the module is set up on this device. */
  where: Where | null;
  /** km; `null` is any distance. */
  radius: number | null;
  kind: BtcKind | null;
  status: BtcMapStatus | null;
  /** Everything within the distance, closest first (the tile and the radar). */
  around: BtcNearby | null;
  /** The same, for the kind picked (the list). */
  nearby: BtcNearby | null;
  /** Looking (downloading the list the first time, or finding the device). */
  busy: boolean;
  error: string | null;

  /** Set the module up, or change where it looks. */
  setWhere(where: Where): Promise<void>;
  setRadius(km: number | null): Promise<void>;
  setKind(kind: BtcKind | null): Promise<void>;
  /** Bring the list up to date if it's due, find the point and look around it. */
  refresh(opts?: { again?: boolean }): Promise<void>;
  /** Turn the module off on this device and remove the list. */
  forget(): Promise<void>;
  /** The wallet locked: nothing stays in memory here. */
  clear(): void;
}

/** Where the device last said it was. Memory only. */
let point: { lat: number; lon: number; at: number } | null = null;
let running: Promise<void> | null = null;

async function pointFor(where: Where, again: boolean): Promise<{ lat: number; lon: number }> {
  if (where.kind === "city") return { lat: where.lat, lon: where.lon };
  if (point && !again && Date.now() - point.at < POINT_FOR_MS) return point;
  const p = await locate();
  point = { ...p, at: Date.now() };
  return p;
}

export const useBtcMap = create<BtcMapState>((set, get) => ({
  where: validWhere(load<unknown>("btcmapWhere", null)),
  radius: (() => {
    const saved = load<number | null | undefined>("btcmapRadius", undefined);
    return saved === undefined || !RADII.includes(saved) ? DEFAULT_RADIUS : saved;
  })(),
  kind: null,
  status: null,
  around: null,
  nearby: null,
  busy: false,
  error: null,

  async setWhere(where) {
    save("btcmapWhere", where);
    if (where.kind === "here") point = null;
    set({ where, around: null, nearby: null, error: null });
    await get().refresh();
  },
  async setRadius(radius) {
    save("btcmapRadius", radius);
    set({ radius });
    await get().refresh();
  },
  async setKind(kind) {
    set({ kind });
    await get().refresh();
  },

  refresh(opts) {
    // One at a time: the tile and the sheet both ask when they appear.
    if (running) return running;
    const where = get().where;
    if (!where) return Promise.resolve();
    running = (async () => {
      set({ busy: true, error: null });
      try {
        const a = await api();
        // Once a day at most; the first time this is the download.
        const status = await a.btcmapSync(false).catch(async (e) => {
          // Offline with a list already here: carry on with what's saved.
          const have = await a.btcmapStatus();
          if (!have.places) throw e;
          return have;
        });
        set({ status });
        const at = await pointFor(where, !!opts?.again);
        const { radius, kind } = get();
        const around = await a.btcmapNear({ ...at, radiusKm: radius, kind: null, limit: 120 });
        const nearby = kind ? await a.btcmapNear({ ...at, radiusKm: radius, kind, limit: 120 }) : around;
        set({ around, nearby });
      } catch (e) {
        set({ error: errorText(e) });
      } finally {
        set({ busy: false });
        running = null;
      }
    })();
    return running;
  },

  async forget() {
    try {
      localStorage.removeItem("btcmapWhere");
    } catch {
      /* nothing to remove */
    }
    point = null;
    const status = await (await api()).btcmapForget();
    set({ where: null, status, around: null, nearby: null, error: null, kind: null });
  },

  clear() {
    point = null;
    set({ status: null, around: null, nearby: null, error: null, busy: false, kind: null });
  },
}));

/** The city list (the world's larger cities; loaded only when the picker opens). */
let cities: Promise<City[]> | null = null;
export function loadCities(): Promise<City[]> {
  // As text: 12,000 rows are quicker to parse than to type-check.
  cities ??= import("../data/cities.json?raw").then((m) => (JSON.parse(m.default) as [string, string, number, number][]).map(([name, country, lat, lon]) => ({ name, country, lat, lon })));
  return cities;
}

/** Without accents and case, for matching what's typed. */
export function plain(s: string): string {
  return s
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase();
}
