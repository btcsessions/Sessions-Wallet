import { useEffect } from "react";
import { useTrade } from "../state/trade";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** Settings: the Buy/Sell tab, and what's kept for Bitcoin Well. */
export function TradeSetting() {
  const { enabled, setEnabled, well, load, forgetWell } = useTrade();
  const notify = useWallet((s) => s.notify);
  const open = useWallet((s) => s.open);
  const [busy, run] = useBusy();

  useEffect(() => {
    if (enabled) void load().catch(() => {});
  }, [enabled, load]);

  const remove = () =>
    run(async () => {
      if (!(await confirmDialog("Remove Bitcoin Well from this device? Your welltag and e-Transfer details are removed from the wallet. Your Bitcoin Well account isn't touched.", { ok: "Remove" }))) return;
      await forgetWell();
      notify("ok", "Bitcoin Well removed from this device");
    });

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
              <span className="grow">{well?.setUp ? "Welltag and e-Transfer details" : "Set up"}</span>
              {well?.setUp && <span className="value num">{well.welltag}</span>}
              <Icon name="chevron" size={16} />
            </button>
            {well?.setUp && (
              <button className="cell" disabled={busy} onClick={remove}>
                <span className="grow">Remove from this device</span>
                <Icon name="chevron" size={16} />
              </button>
            )}
          </div>
          <p className="group-note">
            Buying and selling by Interac e-Transfer, for Bitcoin Well accounts in Canada. You copy your welltag and e-Transfer details in once; the wallet keeps them sealed on this device and never contacts Bitcoin Well. Selling pays your Bitcoin Well sell address from Spending.
          </p>
        </>
      )}
    </>
  );
}
