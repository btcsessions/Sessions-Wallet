// The vault key of a paired Sessions Signer, kept from its pairing QR.
//
// Since its Dec 22, 2026 build the signer's "Pair app › Sessions Wallet" code
// carries two public keys: the single-wallet key the hardware account is made
// from, and the key it uses inside a vault (m/48'/coin'/0'/2'). Keeping the
// second one means a vault can take this signer as a key with one tap, with
// nothing to find or scan on the signer.
//
// Public keys only, kept on this device (like which signer an account is on):
// a linked or restored device simply scans the signer once more.
import type { AccountInfo } from "../api/types";

const KEY = "sw.signer.vaultkeys";
const SHAPE = /^\[[0-9a-fA-F]{8}\/48[h']\/[01][h']\/\d+[h']\/2[h']\][A-Za-z0-9]+$/;

function read(): Record<string, string> {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return v && typeof v === "object" && !Array.isArray(v) ? v : {};
  } catch {
    return {};
  }
}

/** The vault key among the keys a scanned code held, if it held one. */
export function vaultKeyIn(keys: string[]): string | null {
  return keys.find((k) => SHAPE.test(k.trim()))?.trim() ?? null;
}

export function rememberVaultKey(account: string, key: string) {
  if (!SHAPE.test(key)) return;
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...read(), [account]: key }));
  } catch {
    // Storage unavailable: the vault's set-up asks for a scan, as before.
  }
}

/** Paired Sessions Signers this device holds a vault key for, one per signer (by fingerprint). */
export function pairedSigners(accounts: AccountInfo[]): { account: string; name: string; fingerprint: string; key: string }[] {
  const saved = read();
  const out: { account: string; name: string; fingerprint: string; key: string }[] = [];
  for (const a of accounts) {
    const key = saved[a.id];
    if (!key || !SHAPE.test(key) || a.custody.type !== "hardware" || a.custody.device !== "Sessions Signer") continue;
    const fingerprint = key.slice(1, 9).toLowerCase();
    if (!out.some((x) => x.fingerprint === fingerprint)) out.push({ account: a.id, name: a.name, fingerprint, key });
  }
  return out;
}
