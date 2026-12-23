import { useEffect, useState } from "react";
import { api } from "../api";
import { Icon } from "../components/Icon";
import { QR, SelectRow, Sheet, useSecureScreen } from "../components/ui";
import { errorText } from "../format";
import { useWallet } from "../state/store";
import { DeviceIcon, deviceFor } from "./devices";

/**
 * Sessions Signer: a SeedSigner-style signer that can keep a wallet on its
 * card, encrypted with a key this wallet holds. The key is shown to it as a QR
 * (the "unlock code"), once to save and again each time it is switched on.
 *
 * The code comes from the recovery phrase (BIP85, one per signer number), so
 * every linked device shows the same one and nothing new is stored for it.
 *
 * Which signer an account belongs to, and whether it was saved there at all,
 * is remembered on this device only. A device that doesn't know assumes the
 * first signer and "saved": the worst that costs is one extra tap, and the
 * signer itself says which number it was saved with if the code is wrong.
 */

export const isSessionsSigner = (device: string | undefined) => deviceFor(device).id === "sessions-signer";

/** "none": paired without saving on the signer, so there is nothing to unlock. */
export type SignerChoice = number | "none";

const KEY = "sessionsSigner";
const MAX_SHOWN = 5;

function read(): Record<string, SignerChoice> {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}

/** The signer this account was saved on, as far as this device knows (default: the first, saved). */
export function signerFor(account: string): SignerChoice {
  const v = read()[account];
  return v === "none" || (typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 999) ? v : 0;
}

export function rememberSigner(account: string, choice: SignerChoice) {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...read(), [account]: choice }));
  } catch {
    // Private browsing or a full disk: the default (first signer) still works.
  }
}

/** The unlock code for one signer, as a QR, with the screen protected while it shows. */
export function SignerUnlockCode({ signer, onSigner, notice }: { signer: number; onSigner?: (n: number) => void; notice: string }) {
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  const [code, setCode] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useSecureScreen();

  useEffect(() => {
    let live = true;
    setCode(null);
    setError(null);
    api()
      .then((a) => a.signerUnlockCode(signer))
      .then((c) => live && setCode(c))
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [signer]);

  return (
    <>
      <p className="notice">{notice}</p>
      <div className="qr-wrap">{code ? <QR value={code} /> : <div className="qr" aria-busy={!error} />}</div>
      {error && (
        <p className="field-error" role="alert" style={{ marginTop: 14 }}>
          <Icon name="warn" size={14} /> {error}
        </p>
      )}
      {/* A second signer has its own code. Most people have one, so this stays out of the way. */}
      {onSigner && (advanced || signer !== 0) && (
        <div className="group" style={{ marginTop: 14 }}>
          <SelectRow
            label="Signer"
            value={String(signer)}
            onChange={(v) => onSigner(Number(v))}
            options={Array.from({ length: Math.max(MAX_SHOWN, signer + 1) }, (_, i) => ({
              value: String(i),
              label: i === 0 ? "Signer 0 (your first)" : `Signer ${i}`,
            }))}
          />
        </div>
      )}
    </>
  );
}

/** "Unlock signer": the button a vault's screens carry wherever the signer has to be awake. */
export function UnlockSignerButton({ onClick }: { onClick: () => void }) {
  return (
    <button className="btn block" style={{ marginTop: 10 }} onClick={onClick}>
      <Icon name="lock" size={16} />
      Unlock signer
    </button>
  );
}

/** The unlock code on a screen of its own, for a signer that holds a vault's key. */
export function SignerUnlockSheet({ onBack }: { onBack: () => void }) {
  const [signer, setSigner] = useState(0);
  return (
    <Sheet
      title="Unlock signer"
      left={
        <button className="text-button" onClick={onBack}>
          Back
        </button>
      }
    >
      <div className="hw-hero" style={{ width: 64, height: 64, borderRadius: 18, marginBottom: 12 }}>
        <DeviceIcon device="Sessions Signer" size={38} />
      </div>
      <SignerUnlockCode signer={signer} onSigner={setSigner} notice="On your signer, press Unlock and scan this code. It stays unlocked until you switch it off. New signer? Choose Save to device and scan it." />
      <button className="btn primary block" style={{ marginTop: 14 }} onClick={onBack}>
        Done
      </button>
    </Sheet>
  );
}
