/**
 * Cashu mints offered as suggestions. Minibits is the default. Any other mint
 * can be added by its address ("Other mint…").
 *
 * Only mints that can share one payment with other mints are suggested
 * (NUT-15, "multinut"): each was checked on its own /v1/info on 2026-12-06,
 * and picked from the best-reviewed mints on cashumints.space. Coinos was
 * dropped from this list then: its info page couldn't be read. Anyone who
 * already has a mint keeps it; this list is only what's offered.
 */
export const MINTS = [
  { value: "https://mint.minibits.cash/Bitcoin", label: "Minibits" },
  { value: "https://mint.westernbtc.com", label: "WesternBTC" },
  { value: "https://mint.macadamia.cash", label: "macadamia" },
  { value: "https://mint.cubabitcoin.org", label: "Cuba Bitcoin" },
  { value: "https://kashu.me", label: "Kashu.me" },
];
