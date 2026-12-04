import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { AccountPicker } from "../components/Dropdown";
import { useWallet } from "../state/store";
import type { ModuleProps } from "./catalog";
import { activeAccounts } from "./AccountModule";
import { DeviceIcon } from "../hw/devices";
import { accountColor } from "../format";
import type { AccountInfo } from "../api/types";
import { moduleDef } from "./catalog";

/** An account as a round badge: its colour and its kind's icon. */
function AccountBadge({ account }: { account: AccountInfo }) {
  const kind = account.rail === "spark" ? "spending" : account.rail === "ecash" ? "ecash" : account.custody.type === "multisig" ? "vault" : account.custody.type === "watchOnly" ? "watch" : account.custody.type === "hardware" ? "hardware" : "savings";
  return (
    <span className="move-badge" style={{ ["--tint" as string]: accountColor(account) }}>
      {account.custody.type === "hardware" ? <DeviceIcon device={account.custody.device} size={22} /> : <Icon name={moduleDef(kind)?.icon ?? "swap"} size={20} />}
    </span>
  );
}

export function MoveModule({ module }: ModuleProps) {
  const { accounts: all, layout, open } = useWallet();
  const accounts = activeAccounts(all, layout);
  const sources = accounts.filter((a) => a.pays.length > 0);
  const targets = accounts.filter((a) => a.custody.type !== "watchOnly");
  const [from, setFrom] = useState<string | undefined>();
  const [to, setTo] = useState<string | undefined>();

  // Sensible defaults once accounts load: richest spendable account to the next one.
  useEffect(() => {
    if (!from && sources.length) setFrom([...sources].sort((a, b) => b.balance.confirmed - a.balance.confirmed)[0].id);
  }, [sources, from]);
  useEffect(() => {
    if ((!to || to === from) && targets.length) setTo(targets.find((a) => a.id !== from)?.id);
  }, [targets, to, from]);

  const title = (
    <div className="tile-title" style={{ ["--tint" as string]: "var(--blue)" }}>
      <Icon name="swap" size={16} />
      Transfer
    </div>
  );

  if (accounts.length < 2) {
    return (
      <>
        {title}
        <p className="tile-foot" style={{ marginTop: 0 }}>Add a second account, like a hardware wallet or ecash, to transfer sats between them.</p>
      </>
    );
  }

  const fromAccount = accounts.find((a) => a.id === from);
  const toAccount = accounts.find((a) => a.id === to);
  if (module.size === "small") {
    return (
      <>
        {title}
        <div className="big-stat">Move sats</div>
        <p className="tile-foot move-names" style={{ marginTop: 6 }}>
          {fromAccount && toAccount ? `${fromAccount.name} to ${toAccount.name}` : "Between your accounts"}
        </p>
        <button className="move-pair" data-tile-open aria-label={fromAccount && toAccount ? `Transfer from ${fromAccount.name} to ${toAccount.name}` : "Transfer between accounts"} onClick={() => open({ name: "move", from, to })}>
          {fromAccount && <AccountBadge account={fromAccount} />}
          <Icon name="arrowRight" size={22} />
          {toAccount && <AccountBadge account={toAccount} />}
        </button>
      </>
    );
  }


  return (
    <div className="move-tile" style={{ display: "contents" }}>
      {title}
      <div className="group">
        <AccountPicker label="From" accounts={sources} value={from} onChange={setFrom} />
        <AccountPicker label="To" accounts={targets.filter((a) => a.id !== from)} value={to} onChange={setTo} />
      </div>
      <button className="btn small primary" style={{ alignSelf: "flex-start" }} disabled={!from || !to} onClick={() => open({ name: "move", from, to })}>
        Transfer
      </button>
    </div>
  );
}
