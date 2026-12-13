import { useEffect, useState } from "react";
import { api } from "../api";
import type { AccountInfo } from "../api/types";
import { errorText } from "../format";
import { mintLabel, setEcash, useEcashOff, useEcashWallets } from "../state/ecash";
import { useWallet } from "../state/store";
import { setTor, torLine, torPending, useTorStatus } from "../state/tor";
import { Icon } from "./Icon";
import { SelectRow } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** The accounts that can offer payjoin when receiving: hot on-chain ones. */
function payjoinAccounts(accounts: AccountInfo[]): AccountInfo[] {
  return accounts.filter((a) => a.rail === "onchain" && a.custody.type === "hot");
}

/** How many of those have it on, for the Settings menu's line. `null` until read. */
export function usePayjoinCount(): { on: number; of: number } | null {
  const accounts = useWallet((s) => s.accounts);
  const ids = payjoinAccounts(accounts)
    .map((a) => a.id)
    .join(",");
  const [count, setCount] = useState<{ on: number; of: number } | null>(null);
  useEffect(() => {
    let alive = true;
    const list = ids ? ids.split(",") : [];
    api()
      .then((a) => Promise.all(list.map((id) => a.payjoinReceive(id).catch(() => false))))
      .then((flags) => alive && setCount({ on: flags.filter(Boolean).length, of: list.length }))
      .catch(() => alive && setCount({ on: 0, of: list.length }));
    return () => {
      alive = false;
    };
  }, [ids]);
  return count;
}

/** One account's "payjoin when receiving" switch. */
function PayjoinRow({ account }: { account: AccountInfo }) {
  const notify = useWallet((s) => s.notify);
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.payjoinReceive(account.id))
      .then((v) => alive && setOn(v))
      .catch(() => alive && setOn(false));
    return () => {
      alive = false;
    };
  }, [account.id]);
  const toggle = async (v: boolean) => {
    setOn(v);
    try {
      await (await api()).setPayjoinReceive(account.id, v);
    } catch (e) {
      setOn(!v);
      notify("error", errorText(e));
    }
  };
  return (
    <label className="cell">
      <span className="grow">{account.name}</span>
      <input type="checkbox" role="switch" aria-label={`Payjoin when receiving into ${account.name}`} checked={!!on} disabled={on === null} onChange={(e) => void toggle(e.target.checked)} style={SWITCH} />
    </label>
  );
}

/**
 * Settings → Privacy: every privacy setting in one place. The on-chain
 * default used to be on the Advanced page, the private Lightning wallet on
 * the Ecash page, and payjoin only in each account's options (where it
 * still is too).
 */
export function PrivacySetting() {
  const { layout, setSpendStyle } = useWallet();
  const accounts = useWallet((s) => s.accounts);
  const privacy = useWallet((s) => s.synced.privacy);
  const ecashOff = useEcashOff();
  const wallets = useEcashWallets();
  const hot = payjoinAccounts(accounts);
  const active = wallets.filter((w) => w.active);
  const hub = active.find((w) => w.id === privacy.hub) ?? active[0];
  const style = layout?.spendStyle ?? "efficient";

  const tor = useTorStatus();
  const torOn = !!privacy.tor;
  const lockNow = async () => {
    await (await api()).lock();
    useWallet.getState().close();
    useWallet.getState().setStatus("locked");
  };

  return (
    <>
      <p className="group-label">Tor</p>
      <div className="group">
        <label className="cell">
          <span className="grow gift-lines">
            <span className="row-title">Use Tor</span>
            <span className="row-sub">{torLine(torOn, tor)}</span>
          </span>
          <input type="checkbox" role="switch" aria-label="Use Tor" checked={torOn} disabled={!tor || (!tor.available && !torOn)} onChange={(e) => void setTor(e.target.checked)} style={SWITCH} />
        </label>
        {torPending(torOn, tor) && (
          <button className="cell" onClick={() => void lockNow()}>
            <span className="grow" style={{ color: "var(--accent)" }}>
              Lock now to apply
            </span>
            <Icon name="lock" size={16} />
          </button>
        )}
      </div>
      <p className="group-note">Hides your internet address from the servers the wallet talks to. Slower. Applies to every linked device, each from its next unlock.</p>
      <div className="group">
        <div className="cell">
          <span className="grow gift-lines">
            <span className="row-title">Goes through Tor</span>
            <span className="row-sub">On-chain accounts and your bitcoin node, including onion addresses. Spending. Prices, BTC Map, gift cards, Hodl Hodl offers, payjoin.</span>
          </span>
        </div>
        <div className="cell">
          <span className="grow gift-lines">
            <span className="row-title">Not yet</span>
            <span className="row-sub">Ecash mints. Backup and device sync. Payment alerts. Wallet Connect. Group vaults. Sign-in pages.</span>
          </span>
        </div>
      </div>
      <p className="group-note">With Tor on, the "Not yet" parts still connect directly for now. A node on your own network (like umbrel.local) is always reached directly.</p>

      <p className="group-label">On-chain sends</p>
      <div className="segmented" role="radiogroup" aria-label="Default for on-chain sends" style={{ marginBottom: 6 }}>
        <button role="radio" aria-checked={style === "efficient"} aria-pressed={style === "efficient"} onClick={() => setSpendStyle("efficient")}>
          Efficient
        </button>
        <button role="radio" aria-checked={style === "private"} aria-pressed={style === "private"} onClick={() => setSpendStyle("private")}>
          Private
        </button>
      </div>
      <p className="group-note" style={{ margin: "0 16px 22px" }}>
        The default for sends from on-chain accounts. You can switch on each send. Private looks like a coinjoin and costs more in fees.
      </p>

      {hot.length > 0 && (
        <>
          <p className="group-label">Payjoin when receiving</p>
          <div className="group">
            {hot.map((a) => (
              <PayjoinRow key={a.id} account={a} />
            ))}
          </div>
          <p className="group-note">Payjoin-capable senders mix one of your coins into their payment, which breaks common chain analysis. Makes your receive QR longer, and needs at least one confirmed coin in the account.</p>
        </>
      )}

      {!ecashOff && hub && (
        <>
          <p className="group-label">Private Lightning</p>
          <div className="group">
            {active.length > 1 ? (
              <SelectRow label="Goes through" value={hub.id} onChange={(id) => void setEcash({ hub: id })} options={active.map((w) => ({ value: w.id, label: w.name, detail: w.mints.length > 1 ? `${w.mints.length} mints` : mintLabel(w.mints[0]) }))} />
            ) : (
              <div className="cell">
                <span className="grow">Goes through</span>
                <span className="value">{hub.name}</span>
              </div>
            )}
            <label className="cell">
              <span className="grow">Private by default</span>
              <input type="checkbox" role="switch" aria-label="Lightning payments start on Private" checked={!!privacy.lightningPrivate} onChange={(e) => void setEcash({ lightningPrivate: e.target.checked })} style={SWITCH} />
            </label>
          </div>
          <p className="group-note">
            {privacy.lightningPrivate
              ? "Lightning payments and receives start on Private, through this ecash wallet. You can still pick Fast on each one."
              : "Lightning payments and receives start on Fast. You can still pick Private on each one, which passes it through this ecash wallet."}
          </p>
        </>
      )}
    </>
  );
}
