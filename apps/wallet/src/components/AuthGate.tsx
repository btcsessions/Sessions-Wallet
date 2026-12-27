import { useEffect, useState, type ReactNode } from "react";
import { api } from "../api";
import { isBiometricError, type BiometricStatus } from "../api/types";
import { errorText } from "../format";
import { Keypad } from "../Onboarding";
import { Icon } from "./Icon";
import { Sheet } from "./ui";

const BIO_LABEL: Record<BiometricStatus["kind"], string> = { fingerprint: "fingerprint", face: "face", biometric: "fingerprint or face" };

/**
 * The wallet's passcode or a fingerprint before one sensitive action, on a
 * wallet that is already open (the same check the till makes before letting
 * someone out of it). `children` are shown once it passes.
 *
 * It keeps a person who picks up an unlocked phone, or a slip of the thumb,
 * from changing where money goes. It is a check on the screen: it does not
 * protect against software that controls the app.
 */
export function AuthGate({ title, why, onCancel, children }: { title: string; why: string; onCancel: () => void; children: ReactNode }) {
  const [bio, setBio] = useState<BiometricStatus | null>(null);
  const [code, setCode] = useState("");
  const [shake, setShake] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [usePin, setUsePin] = useState(false);
  const [ok, setOk] = useState(false);
  const [busy, setBusy] = useState(false);

  const tryBio = async () => {
    setBusy(true);
    setError(null);
    try {
      await (await api()).unlockBiometric();
      setOk(true);
    } catch (e) {
      if (!isBiometricError(e, "cancelled")) setError(errorText(e));
      setUsePin(true);
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.biometricStatus())
      .then((s) => {
        if (!alive) return;
        setBio(s);
        if (s.available && s.enabled) void tryBio();
        else setUsePin(true);
      })
      .catch(() => alive && setUsePin(true));
    return () => {
      alive = false;
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const tryCode = async (c: string) => {
    try {
      await (await api()).unlock(c);
      setOk(true);
    } catch (e) {
      setError(errorText(e));
      setShake(true);
      setTimeout(() => (setShake(false), setCode("")), 450);
    }
  };

  if (ok) return <>{children}</>;
  return (
    <Sheet
      title={title}
      left={
        <button className="text-button" onClick={onCancel}>
          Cancel
        </button>
      }
      right={<></>}
    >
      <div className="auth-gate">
        <span className="auth-gate-mark" aria-hidden>
          <Icon name="lock" size={30} stroke={1.9} />
        </span>
        <h2>Your passcode first</h2>
        <p>{why}</p>
        <p className="balance-sub auth-gate-error" role="alert">
          {error}
        </p>
        {usePin ? (
          <Keypad value={code} onChange={setCode} onComplete={tryCode} shake={shake} />
        ) : (
          <button className="pos-bio" aria-label={`Unlock with ${bio ? BIO_LABEL[bio.kind] : "fingerprint"}`} disabled={busy} onClick={() => void tryBio()}>
            <Icon name="lock" size={34} stroke={1.8} />
          </button>
        )}
        {!usePin ? (
          <button className="text-button" onClick={() => setUsePin(true)}>
            Use passcode
          </button>
        ) : (
          bio?.available &&
          bio.enabled && (
            <button className="text-button" disabled={busy} onClick={() => void tryBio()}>
              Use {BIO_LABEL[bio.kind]}
            </button>
          )
        )}
      </div>
    </Sheet>
  );
}
