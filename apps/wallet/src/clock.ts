// The phone's own clock is the truth for every time the wallet shows.
//
// The web view carries its own time zone rules, and they can lag behind the
// phone's: when a region changes its rules (Alberta staying on daylight time
// from 2026), the phone's clock is right and the web view's local time is an
// hour off until its own data catches up. So the app asks the system for the
// real offset and shifts what it prints by the difference. Where the two
// agree (nearly always) nothing changes.

/** Minutes the web view's local time is behind the device's. */
let shift = 0;

/** The device's own UTC offset in minutes (east positive), or null when the system can't be asked. */
export function setDeviceOffset(deviceMinutes: number | null, now: Date = new Date()): void {
  const web = -now.getTimezoneOffset();
  const d = deviceMinutes === null || !Number.isFinite(deviceMinutes) ? 0 : Math.round(deviceMinutes) - web;
  // An offset more than a day out is nonsense: leave the web view's time alone.
  shift = Math.abs(d) > 24 * 60 ? 0 : d;
}

export function clockShiftMinutes(): number {
  return shift;
}

/**
 * A moment as a Date whose local fields (and `toLocale…` text) read as the
 * device's own clock would show it. Use it for display only, never to
 * compute with: `local(new Date(unix * 1000)).toLocaleTimeString(...)`.
 */
export function local(d: Date): Date {
  return shift ? new Date(d.getTime() + shift * 60_000) : d;
}
