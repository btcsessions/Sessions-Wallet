import { useEffect, useState } from "react";
import { api } from "../api";
import { isBiometricError, type BiometricStatus } from "../api/types";
import { Icon } from "../components/Icon";
import { errorText } from "../format";
import { Keypad } from "../Onboarding";
import { usePos } from "../state/pos";
import { useWallet } from "../state/store";

const BIO_LABEL: Record<BiometricStatus["kind"], string> = { fingerprint: "fingerprint", face: "face", biometric: "fingerprint or face" };

/**
 * Leaving the till: the wallet's passcode or a fingerprint first, so a
 * customer holding the phone can't get into the wallet. Then settings or
 * the wallet. (Unlocking an open wallet only checks the passcode.)
 */
export function LeaveTill({ onStay }: { onStay: () => void }) {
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

  const leave = (then?: "settings") => {
    usePos.getState().closeTill();
    if (then) useWallet.getState().open({ name: "settings", page: "pos" });
  };

  return (
    <>
      <div className="sheet-scrim" onClick={ok ? undefined : onStay} />
      <div className="sheet pos-leave" role="dialog" aria-modal="true" aria-label={ok ? "Leave point of sale" : "Unlock to leave"}>
        <div className="sheet-grabber" />
        <div className="sheet-body">
          {ok ? (
            <>
              <h2 className="pos-leave-title">Unlocked</h2>
              <div className="pos-leave-actions">
                <button className="btn block" onClick={() => leave("settings")}>
                  <Icon name="gear" size={18} /> Point of sale settings
                </button>
                <button className="btn primary block" onClick={() => leave()}>
                  Go to the wallet
                </button>
                <button className="text-button" onClick={onStay}>
                  Stay in point of sale
                </button>
              </div>
            </>
          ) : (
            <>
              <h2 className="pos-leave-title">Unlock to leave</h2>
              <p className="row-sub" style={{ textAlign: "center", margin: "0 0 14px" }}>
                Keeps customers out of your wallet.
              </p>
              <p className="balance-sub" style={{ minHeight: 20, textAlign: "center" }} role="alert">
                {error}
              </p>
              {usePin ? (
                <Keypad value={code} onChange={setCode} onComplete={tryCode} shake={shake} />
              ) : (
                <div style={{ display: "grid", placeItems: "center", padding: "12px 0" }}>
                  <button className="pos-bio" aria-label={`Unlock with ${bio ? BIO_LABEL[bio.kind] : "fingerprint"}`} disabled={busy} onClick={() => void tryBio()}>
                    <Icon name="lock" size={34} stroke={1.8} />
                  </button>
                </div>
              )}
              <div className="pos-leave-actions">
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
                <button className="btn block" onClick={onStay}>
                  Stay in point of sale
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </>
  );
}
