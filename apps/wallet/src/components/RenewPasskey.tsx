/**
 * 0.1.110 only: the pop-up that tells a wallet whose passkey was made for the
 * old address (btcsessions.github.io) to renew it for the new one. The
 * renewal itself is in Settings › Backup & devices (`BackupSection`).
 * To be taken out in the release after, with `renew_passkey_backup`.
 */
import { useEffect, useState } from "react";
import { api } from "../api";
import { useWallet } from "../state/store";
import { Icon } from "./Icon";

/** "Remind me later": until the app is next opened. */
let later = false;
/** "Renew now" was tapped: Backup & devices starts the renewal when it opens. */
let start = false;

/** Whether Backup & devices should start renewing as it opens (asked once). */
export function takeRenewStart(): boolean {
  const s = start;
  start = false;
  return s;
}

export function RenewPasskeyPrompt() {
  const sheet = useWallet((s) => s.sheet);
  const open = useWallet((s) => s.open);
  const [due, setDue] = useState(false);
  const [hidden, setHidden] = useState(later);

  useEffect(() => {
    let off: (() => void) | undefined;
    let alive = true;
    void api().then(async (a) => {
      // Only where a passkey can be made (a phone): a computer can't renew.
      const can = await a.passkeySupported().catch(() => false);
      if (!alive || !can) return;
      a.backupStatus().then((s) => alive && setDue(!!s.passkeyRenew)).catch(() => {});
      const f = await a.onBackupStatus((s) => alive && setDue(!!s.passkeyRenew));
      if (alive) off = f;
      else f();
    });
    return () => {
      alive = false;
      off?.();
    };
  }, []);

  if (!due || hidden || sheet) return null;
  const notNow = () => ((later = true), setHidden(true));
  return (
    <>
      <div className="sheet-scrim confirm-scrim" onClick={notNow} />
      <div className="inh-pop" role="alertdialog" aria-modal="true" aria-label="Renew your passkey">
        <div className="gv-hero inh-pop-hero accent" aria-hidden>
          <Icon name="key" size={36} />
        </div>
        <h2 className="fr-heading gv-center">Renew your passkey</h2>
        <p className="gv-sub gv-center">Sessions Wallet now keeps passkeys at its own address. Renew yours so it can still restore this wallet.</p>
        <p className="gv-sub gv-center renew-same">Nothing moves. Same wallet, same funds.</p>
        <div className="inh-pop-actions">
          <button className="btn primary block" onClick={() => (notNow(), (start = true), open({ name: "settings", page: "backup" }))}>
            Renew now
          </button>
          <button className="text-button inh-pop-quiet" onClick={notNow}>
            Remind me later
          </button>
        </div>
      </div>
    </>
  );
}
