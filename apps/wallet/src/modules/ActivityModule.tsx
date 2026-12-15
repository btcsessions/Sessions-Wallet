import { Icon } from "../components/Icon";
import { useWallet } from "../state/store";
import { balanceText, METHOD_LABEL, relativeTime, signed } from "../format";
import type { Payment } from "../api/types";
import type { ModuleProps } from "./catalog";

/** `plain`: on an account's own screen, where the account and how it was paid go without saying. */
export function ActivityRow({ p, back, plain = false }: { p: Payment; back?: string; plain?: boolean }) {
  const accounts = useWallet((s) => s.accounts);
  const open = useWallet((s) => s.open);
  const account = accounts.find((a) => a.id === p.account);
  const title =
    p.label ||
    p.description ||
    (plain
      ? p.direction === "incoming"
        ? "Received"
        : p.direction === "internal"
          ? "Transferred"
          : "Sent"
      : p.direction === "incoming"
        ? `Received via ${METHOD_LABEL[p.method]}`
        : p.direction === "internal"
          ? "Transferred between accounts"
          : `Sent via ${METHOD_LABEL[p.method]}`);
  return (
    <li>
      <button className="row row-button" onClick={() => open({ name: "tx", id: p.id, back })}>
      <span className={`row-icon ${p.direction === "incoming" ? "in" : ""}`}>
        <Icon name={p.direction === "incoming" ? "down" : p.direction === "internal" ? "swap" : "up"} size={18} />
      </span>
      <span className="row-main">
        <div className="row-title">
          {title}
          {/* Arrived at the account's reusable (silent payment) address. */}
          {p.method === "silentPayment" && p.direction === "incoming" && <span className="tag-outline">Reusable</span>}
        </div>
        <div className="row-sub">
          {relativeTime(p.timestamp)}
          {!plain && account && `, ${account.name}`}
          {p.status === "pending" && <span className="pending-chip">Pending</span>}
          {p.status === "failed" && <span className="pending-chip" style={{ color: "var(--red)" }}>Failed</span>}
        </div>
      </span>
      {/* Sends show what left the wallet: amount plus fee. */}
      <span className={`row-amount num ${p.direction === "incoming" ? "in" : ""}`}>
        {balanceText(signed(p.direction === "outgoing" ? p.amountSat + p.feeSat : p.amountSat, p.direction))}
      </span>
      </button>
    </li>
  );
}

export function ActivityModule({ module }: ModuleProps) {
  const activity = useWallet((s) => s.activity);
  const shown = activity.slice(0, module.size === "large" ? 6 : 3);
  return (
    <>
      <div className="tile-title">
        <Icon name="list" size={16} />
        Activity
      </div>
      {shown.length === 0 ? (
        <p className="empty">Payments you send and receive will show up here.</p>
      ) : (
        <ul className="list">
          {shown.map((p) => (
            <ActivityRow key={p.id} p={p} />
          ))}
        </ul>
      )}
    </>
  );
}
