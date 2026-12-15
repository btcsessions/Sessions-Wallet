import { useEffect } from "react";
import { api } from "../api";
import { useBtcMap } from "../state/btcmap";
import { useFreedomia } from "../state/freedomia";
import { useSpend } from "../state/spend";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Row, SwitchCell } from "./settingsUi";
import { useBusy } from "./ui";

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
      <div className="group">
        <SwitchCell title="Spend tab" sub="Gift cards from Bitrefill, paid from Spending" checked={enabled} onChange={setEnabled} />
      </div>
      <p className="group-note">An early version. Bitrefill sees what you buy; this wallet's other accounts stay out of it.</p>
      {enabled && view?.signedIn && (
        <>
          <p className="group-label">Bitrefill</p>
          <div className="group settings-menu">
            <Row icon="bag" tint="#c2477f" title="Sign out of Bitrefill" sub="Your saved cards stay in the wallet" disabled={busy} onClick={leave} />
          </div>
        </>
      )}
      {enabled && map.where && (
        <>
          <p className="group-label">BTC Map</p>
          <div className="group settings-menu">
            <Row icon="globe" tint="#2e9e5b" title="Looks around" sub={map.where.kind === "city" ? map.where.name : "Your location"} onClick={() => open({ name: "btcmap" })} />
            <Row icon="refresh" tint="#1f8fd6" title="Update the list of places" sub="Saved on this device" end="refresh" disabled={busy} onClick={updateMap} />
            <Row icon="close" tint="#5b6478" title="Turn BTC Map off" sub="Removes its list from this device" disabled={busy} onClick={removeMap} />
          </div>
          <p className="group-note">
            The list of places is saved on this device and searched here, so where you are is never sent anywhere. BTC Map sees a download of the list, and which place you open.
          </p>
        </>
      )}
      {enabled && (freedomia.view?.signedIn || (freedomia.view?.cards.length ?? 0) > 0) && (
        <>
          <p className="group-label">Freedomia</p>
          <div className="group settings-menu">
            <Row icon="card" tint="#8a5cf6" title="Cards" sub={freedomia.view?.signedIn ? "Signed in" : "Signed out"} onClick={() => open({ name: "freedomia" })} />
            <Row icon="close" tint="#5b6478" title="Sign out of Freedomia" sub="Your account and cards aren't touched" disabled={busy} onClick={leaveFreedomia} />
          </div>
          <p className="group-note">
            You sign in on Freedomia's own page; the wallet never sees your password. It keeps the sign-in, your cards' last four digits and their Lightning addresses on this device only, and asks Freedomia for balances only when you tap refresh.
          </p>
        </>
      )}
      {enabled && (
        <>
          <p className="group-label">Help</p>
          <div className="group settings-menu">
            <Row icon="copy" tint="#3478f6" title="Copy details for support" sub="Version and settings, never keys" end="copy" disabled={busy} onClick={copyDetails} />
          </div>
        </>
      )}
    </>
  );
}
