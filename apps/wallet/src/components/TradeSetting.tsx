import { useEffect } from "react";
import { api } from "../api";
import { useTrade } from "../state/trade";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** Settings: the Buy/Sell tab, and what's kept for Bitcoin Well. */
export function TradeSetting() {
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

  return (
    <>
      <p className="group-label">Buy/Sell tab</p>
      <div className="group">
        <label className="cell">
          <span className="grow">Buy/Sell tab</span>
          <input type="checkbox" role="switch" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} style={SWITCH} />
        </label>
      </div>
      {enabled && (
        <>
          <p className="group-label">Bitcoin Well</p>
          <div className="group">
            <button className="cell" onClick={() => open({ name: "bitcoinwell", page: "setup" })}>
              <span className="grow">{well?.setUp ? "Sell address" : "Set up selling"}</span>
              {well?.setUp && <span className="value num">{well.welltag}</span>}
              <Icon name="chevron" size={16} />
            </button>
            {well?.setUp && (
              <button className="cell" disabled={busy} onClick={remove}>
                <span className="grow">Remove sell address</span>
                <Icon name="chevron" size={16} />
              </button>
            )}
            {well?.bankApp && (
              <button className="cell" disabled={busy} onClick={() => run(() => setBankApp(null))}>
                <span className="grow">Forget banking app</span>
                <span className="value">{well.bankApp}</span>
              </button>
            )}
          </div>
          <p className="group-note">
            Buying and selling by Interac e-Transfer, for Bitcoin Well accounts in Canada. Buying needs no set-up. Selling pays your Bitcoin Well sell address from Spending. The wallet never contacts Bitcoin Well; what it keeps stays sealed on this device.
          </p>

          <p className="group-label">Hodl Hodl</p>
          <div className="group">
            {hodl?.connected ? (
              <>
                <div className="cell">
                  <span className="grow">Connected as</span>
                  <span className="value">{hodl.login ?? "your account"}</span>
                </div>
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
                <button className="cell" onClick={() => open({ name: "hodlhodl", page: "connect" })}>
                  <span className="grow">Change the keys</span>
                  <Icon name="chevron" size={16} />
                </button>
                <button className="cell" disabled={busy} onClick={disconnect}>
                  <span className="grow">Disconnect</span>
                  <Icon name="chevron" size={16} />
                </button>
              </>
            ) : (
              <button className="cell" onClick={() => open({ name: "hodlhodl", page: "connect" })}>
                <span className="grow">Connect</span>
                <Icon name="chevron" size={16} />
              </button>
            )}
          </div>
          <p className="group-note">
            Buying from another person, with the coins held in a 2-of-3 escrow until the seller confirms your payment. Your API key is sealed on this device and is sent only to Hodl Hodl. {hodl?.hasSignatureKey ? "Each trade pays out to a new address of the account above." : "Without the signature key, trades pay out to the address saved in your Hodl Hodl account."}
          </p>
        </>
      )}
    </>
  );
}
