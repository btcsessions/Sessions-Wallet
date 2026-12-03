import { useEffect } from "react";
import { api } from "../api";
import { useSpend } from "../state/spend";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** Settings: the Spend screen (off until switched on), and the Bitrefill sign-in. */
export function SpendSetting() {
  const { enabled, setEnabled, view, refresh, signOut } = useSpend();
  const notify = useWallet((s) => s.notify);
  const [busy, run] = useBusy();

  useEffect(() => {
    if (enabled) void refresh().catch(() => {});
  }, [enabled, refresh]);

  const copyDetails = () =>
    run(async () => {
      const text = await (await api()).spendDiagnostics();
      await navigator.clipboard.writeText(text);
      notify("ok", "Copied. It has no codes, links or account details in it.");
    });
  const leave = () =>
    run(async () => {
      if (!(await confirmDialog("Sign out of Bitrefill on this device? Your saved cards stay in the wallet.", { ok: "Sign out" }))) return;
      await signOut();
      notify("ok", "Signed out of Bitrefill");
    });

  return (
    <>
      <p className="group-label">Spend</p>
      <div className="group">
        <label className="cell">
          <span className="grow">Spend screen</span>
          <input type="checkbox" role="switch" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} style={SWITCH} />
        </label>
        {enabled && view?.signedIn && (
          <button className="cell" disabled={busy} onClick={leave}>
            <span className="grow">Sign out of Bitrefill</span>
            <Icon name="chevron" size={16} />
          </button>
        )}
        {enabled && (
          <button className="cell" disabled={busy} onClick={copyDetails}>
            <span className="grow">Copy details for support</span>
            <Icon name="copy" size={16} />
          </button>
        )}
      </div>
      <p className="group-note">
        Early and off by default. Adds a Spend screen for buying gift cards from Bitrefill with the sats in Spending, and keeping them in the wallet. Bitrefill sees what you buy; this wallet's other accounts stay out of it.
      </p>
    </>
  );
}
