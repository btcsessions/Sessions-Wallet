import { useEffect } from "react";
import { api } from "../api";
import { useTrade } from "../state/trade";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Row, StatusCard, SwitchCell } from "./settingsUi";
import { useBusy } from "./ui";

/** Settings: the Buy/Sell tab, and what's kept for Bitcoin Well. */
export type TradePage = "trade" | "trade-well" | "trade-hodl";

export function TradeSetting({ page, go }: { page: TradePage; go: (p: TradePage) => void }) {
  const { enabled, setEnabled, well, load, forgetWell, setBankApp, hodl, setHodl, loadHodl } = useTrade();
  const accounts = useWallet((s) => s.accounts);
  const notify = useWallet((s) => s.notify);
  const open = useWallet((s) => s.open);
  const [busy, run] = useBusy();

  useEffect(() => {
    if (enabled) void load().catch(() => {});
    if (enabled) void loadHodl().catch(() => {});
  }, [enabled, load, loadHodl]);

  const remove = () =>
    run(async () => {
      if (!(await confirmDialog("Remove your sell address from this device? Your Bitcoin Well account isn't touched, and buying carries on as it is.", { ok: "Remove" }))) return;
      await forgetWell();
      notify("ok", "Sell address removed from this device");
    });

  const disconnect = () =>
    run(async () => {
      if (!(await confirmDialog("Disconnect Hodl Hodl from this device? Its keys are removed from the wallet. Your Hodl Hodl account and any open trade aren't touched: finish open trades on Hodl Hodl's site.", { ok: "Disconnect" }))) return;
      setHodl(await (await api()).hodlDisconnect());
      void loadHodl(true).catch(() => {});
      notify("ok", "Hodl Hodl disconnected");
    });
  const onchain = accounts.filter((a) => a.rail === "onchain");
  const receive = (account: string) => run(async () => setHodl(await (await api()).hodlSetPrefs(account, null)));

  if (page === "trade-well")
    return (
      <>
        <StatusCard icon={well?.setUp ? "check" : "swap"} tone={well?.setUp ? "ok" : "idle"} title={well?.setUp ? "Selling is set up" : "Not set up yet"} sub="For Bitcoin Well accounts in Canada" />
        <p className="group-label">Selling</p>
        <div className="group settings-menu">
          <Row
            icon="wallet"
            tint="#d4730b"
            title={well?.setUp ? "Sell address" : "Set up selling"}
            sub={well?.setUp ? <span className="num">{well.welltag}</span> : "Your Bitcoin Well welltag"}
            value={well?.setUp ? "Change" : "Add"}
            onClick={() => open({ name: "bitcoinwell", page: "setup" })}
          />
          {well?.setUp && <Row icon="trash" tint="#5b6478" title="Remove sell address" sub="Only from this device" disabled={busy} onClick={remove} />}
        </div>
        {well?.bankApp && (
          <>
            <p className="group-label">Buying</p>
            <div className="group settings-menu">
              <Row icon="phone" tint="#3478f6" title="Forget banking app" sub={well.bankApp} end={null} disabled={busy} onClick={() => run(() => setBankApp(null))} />
            </div>
          </>
        )}
        <p className="group-label">About</p>
        <p className="group-note" style={{ marginTop: 0 }}>
          Buy and sell by Interac e-Transfer. Buying needs no set-up. The wallet never contacts Bitcoin Well: selling pays your sell address from Spending, and what it keeps stays sealed on this device.
        </p>
      </>
    );

  if (page === "trade-hodl")
    return (
      <>
        <StatusCard
          icon={hodl?.connected ? "check" : "user"}
          tone={hodl?.connected ? "ok" : "idle"}
          title={hodl?.connected ? `Connected as ${hodl.login ?? "your account"}` : "Not connected"}
          sub="Person to person, with escrow"
          action={hodl?.connected ? undefined : { label: "Connect", onClick: () => open({ name: "hodlhodl", page: "connect" }), strong: true }}
        />
        {hodl?.connected && (
          <>
            <p className="group-label">Trades pay out to</p>
            <div className="group">
              {hodl.hasSignatureKey ? (
                <label className="cell">
                  <span className="grow">Receive in</span>
                  <select className="hh-select" disabled={busy} value={hodl.account ?? ""} onChange={(e) => receive(e.target.value)}>
                    {!hodl.account && <option value="">Choose</option>}
                    {onchain.map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.name}
                      </option>
                    ))}
                  </select>
                </label>
              ) : (
                <div className="cell">
                  <span className="grow">Receive at</span>
                  <span className="value">Your Hodl Hodl address</span>
                </div>
              )}
            </div>
            <p className="group-label">Account</p>
            <div className="group settings-menu">
              <Row icon="key" tint="#3478f6" title="Change the keys" sub="Your API key and signature key" onClick={() => open({ name: "hodlhodl", page: "connect" })} />
              <Row icon="close" tint="#5b6478" title="Disconnect" sub="Removes the keys from this device" disabled={busy} onClick={disconnect} />
            </div>
          </>
        )}
        <p className="group-label">About</p>
        <p className="group-note" style={{ marginTop: 0 }}>
          Buying from and selling to another person, with the coins held in a 2-of-3 escrow until the payment is confirmed. Your API key is sealed on this device and is sent only to Hodl Hodl.{" "}
          {hodl?.hasSignatureKey ? "Each trade pays out to a new address of the account above." : "Without the signature key, trades pay out to the address saved in your Hodl Hodl account."}
        </p>
      </>
    );

  return (
    <>
      <div className="group">
        <SwitchCell title="Buy/Sell tab" sub="Buy and sell bitcoin from the wallet" checked={enabled} onChange={setEnabled} />
      </div>
      {enabled && (
        <>
          <p className="group-label">Services</p>
          <div className="group settings-menu">
            <Row icon="swap" tint="#0f9d8a" title="Bitcoin Well" sub="Interac e-Transfer, Canada" value={well?.setUp ? "Set up" : "Not set up"} onClick={() => go("trade-well")} />
            <Row icon="user" tint="#3478f6" title="Hodl Hodl" sub="Person to person, with escrow" value={hodl?.connected ? "Connected" : "Connect"} onClick={() => go("trade-hodl")} />
          </div>
          <p className="group-note">Each service is set up on its own screen. Nothing is shared between them.</p>
        </>
      )}
    </>
  );
}
