import { useEffect } from "react";
import { api } from "../api";
import { useBtcMap } from "../state/btcmap";
import { useFreedomia } from "../state/freedomia";
import { useSpend } from "../state/spend";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** Settings: the Spend tab, and the Bitrefill sign-in. */
export function SpendSetting() {
  const { enabled, setEnabled, view, refresh, signOut } = useSpend();
  const notify = useWallet((s) => s.notify);
  const open = useWallet((s) => s.open);
  const [busy, run] = useBusy();
  const map = useBtcMap();
  const freedomia = useFreedomia();

  useEffect(() => {
    if (enabled) void refresh().catch(() => {});
  }, [enabled, refresh]);

  const copyDetails = () =>
    run(async () => {
      const text = await (await api()).spendDiagnostics();
      await navigator.clipboard.writeText(text);
      notify("ok", "Copied. It has no codes, links or account details in it.");
    });
  const updateMap = () =>
    run(async () => {
      const before = map.status?.syncedAt ?? 0;
      const status = await (await api()).btcmapSync(true);
      useBtcMap.setState({ status });
      notify("ok", status.syncedAt > before ? "BTC Map's list is up to date" : "Already up to date. It can be checked again in a few minutes.");
    });
  const removeMap = () =>
    run(async () => {
      if (!(await confirmDialog("Turn BTC Map off on this device? Its list of places is removed. You can set it up again from the Spend tab.", { ok: "Turn off" }))) return;
      await map.forget();
      notify("ok", "BTC Map turned off");
    });
  const leaveFreedomia = () =>
    run(async () => {
      if (!(await confirmDialog("Sign out of Freedomia on this device? Its cards and balances are removed from the wallet. Your Freedomia account and the money on your cards aren't touched.", { ok: "Sign out" }))) return;
      await freedomia.signOut();
      notify("ok", "Signed out of Freedomia");
    });
  const leave = () =>
    run(async () => {
      if (!(await confirmDialog("Sign out of Bitrefill on this device? Your saved cards stay in the wallet.", { ok: "Sign out" }))) return;
      await signOut();
      notify("ok", "Signed out of Bitrefill");
    });

  return (
    <>
      <p className="group-label">Spend tab</p>
      <div className="group">
        <label className="cell">
          <span className="grow">Spend tab</span>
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
      {enabled && map.where && (
        <>
          <p className="group-label">BTC Map</p>
          <div className="group">
            <button className="cell" onClick={() => open({ name: "btcmap" })}>
              <span className="grow">Looks around</span>
              <span className="value">{map.where.kind === "city" ? map.where.name : "Your location"}</span>
              <Icon name="chevron" size={16} />
            </button>
            <button className="cell" disabled={busy} onClick={updateMap}>
              <span className="grow">Update the list of places</span>
              <Icon name="refresh" size={16} />
            </button>
            <button className="cell" disabled={busy} onClick={removeMap}>
              <span className="grow">Turn BTC Map off</span>
              <Icon name="chevron" size={16} />
            </button>
          </div>
          <p className="group-note">
            The list of places is saved on this device and searched here, so where you are is never sent anywhere. BTC Map sees a download of the list, and which place you open.
          </p>
        </>
      )}
      {enabled && (freedomia.view?.signedIn || (freedomia.view?.cards.length ?? 0) > 0) && (
        <>
          <p className="group-label">Freedomia</p>
          <div className="group">
            <button className="cell" onClick={() => open({ name: "freedomia" })}>
              <span className="grow">Cards</span>
              <span className="value">{freedomia.view?.signedIn ? "Signed in" : "Signed out"}</span>
              <Icon name="chevron" size={16} />
            </button>
            <button className="cell" disabled={busy} onClick={leaveFreedomia}>
              <span className="grow">Sign out of Freedomia</span>
              <Icon name="chevron" size={16} />
            </button>
          </div>
          <p className="group-note">
            You sign in on Freedomia's own page; the wallet never sees your password. It keeps the sign-in, your cards' last four digits and their Lightning addresses on this device only, and asks Freedomia for balances only when you tap refresh.
          </p>
        </>
      )}
      <p className="group-note">
        An early version. A Spend tab for buying gift cards from Bitrefill with the sats in Spending, and keeping them in the wallet. Bitrefill sees what you buy; this wallet's other accounts stay out of it.
      </p>
    </>
  );
}
