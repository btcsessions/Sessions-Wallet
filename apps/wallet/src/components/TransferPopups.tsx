import { useEffect } from "react";
import { formatSats } from "../format";
import { useWallet } from "../state/store";
import { useTransfers } from "../state/transfers";
import { Icon } from "./Icon";
import { SuccessCheck } from "./SuccessCheck";

/**
 * A transfer that takes a minute: a clock and "On its way", then, when the receiving account really has
 * it, the green check and "Received". Shown wherever the person is in the app.
 */
export function TransferPopups() {
  const { list, close } = useTransfers();
  const { refresh, open } = useWallet();
  const waiting = list.some((t) => t.stage === "on-its-way");

  // While one is on its way, ask for the balances now and then (the wallet also tells us by itself).
  useEffect(() => {
    if (!waiting) return;
    const t = setInterval(() => void refresh().then(() => useTransfers.getState().check()), 8000);
    return () => clearInterval(t);
  }, [waiting, refresh]);

  const t = list.find((x) => !x.closed);
  if (!t) return null;
  const ok = () => close(t.id);
  const title = t.stage === "arrived" ? `Received in ${t.toName}` : t.stage === "failed" ? "The transfer didn't go through" : `On its way to ${t.toName}`;
  return (
    <>
      <div className="sheet-scrim confirm-scrim" onClick={ok} />
      <div className="inh-pop transfer-pop" role="alertdialog" aria-modal="true" aria-label={title}>
        {t.stage === "failed" ? (
          <div className="gv-hero inh-pop-hero danger" aria-hidden>
            <Icon name="warn" size={36} />
          </div>
        ) : (
          <div className="transfer-pop-check">
            <SuccessCheck key={t.stage} pending={t.stage === "on-its-way"} size={84} />
          </div>
        )}
        {t.stage !== "failed" && <div className="big-stat num received-amount transfer-pop-amount">{formatSats(t.amountSat)} sats</div>}
        <h2 className="fr-heading gv-center">{title}</h2>
        <p className="gv-sub gv-center">{t.stage === "arrived" ? "It's there now." : t.stage === "failed" ? (t.error ?? "Check both accounts before trying again.") : "About a minute. You'll see a check when it lands."}</p>
        <div className="inh-pop-actions">
          <button className="btn primary block" onClick={ok}>
            OK
          </button>
          {t.stage === "arrived" && (
            <button className="text-button inh-pop-quiet" onClick={() => (close(t.id), open({ name: "account", id: t.to }))}>
              Open {t.toName}
            </button>
          )}
        </div>
      </div>
    </>
  );
}
