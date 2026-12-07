import { useEffect, useState } from "react";
import { api } from "../api";
import type { GroupSpend, GroupView } from "../api/types";
import { Icon } from "../components/Icon";
import { OptionGroup, OptionRow } from "../components/Options";
import { formatSats } from "../format";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { Av, toneOf } from "./GroupParts";
import { useVault } from "./VaultPanel";

/** The group behind a vault account, when it is a group vault here. */
export function useGroupOf(account: string) {
  return useGroups((s) => s.summary.vaults.find((v) => v.account === account));
}

/** Top of a group vault's screen: who's in it (opens the keys), and the chat with its unread count. */
export function GroupPills({ account, groupId, threshold, total, onKeys }: { account: string; groupId: string; threshold: number; total: number; onKeys: () => void }) {
  const open = useWallet((s) => s.open);
  const { details } = useVault(account);
  const unread = useGroupOf(account)?.unread ?? 0;
  return (
    <>
      <button className="acct-pill" aria-label={`${threshold} of ${total} keys. Show the people and keys`} onClick={onKeys}>
        <span className="gv-stack" aria-hidden>
          {(details?.keys ?? []).slice(0, 4).map((k, i) => (
            <Av key={`${k.fingerprint}-${i}`} name={k.label} tone={toneOf(i)} size="sm" />
          ))}
        </span>
        {threshold} of {total}
      </button>
      <button className="acct-pill" aria-label={unread ? `Chat, ${unread} unread` : "Chat"} onClick={() => open({ name: "group-chat", groupId })}>
        <span className="acct-pill-icon" style={{ color: "var(--accent)" }}>
          <Icon name="chat" size={16} />
        </span>
        Chat
        {unread > 0 && <span className="gv-count">{unread}</span>}
      </button>
    </>
  );
}

/** Payments under way: the ones waiting on us first, then the ones waiting on others. */
export function GroupNeeds({ account }: { account: string }) {
  const open = useWallet((s) => s.open);
  const badge = useGroupOf(account);
  const [list, setList] = useState<GroupSpend[]>([]);
  const needs = badge?.needsMe ?? 0;
  useEffect(() => {
    let live = true;
    const load = () =>
      void api()
        .then((a) => a.groupSpends(account))
        .then((l) => live && setList(l.filter((s) => !s.txid && !s.cancelled)))
        .catch(() => {});
    load();
    const t = setInterval(load, 6000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [account, needs]);
  const ordered = [...list].sort((a, b) => Number(b.needsMe) - Number(a.needsMe));
  return (
    <>
      {ordered.map((s) => (
        <button
          key={s.id}
          className={`gv-need${s.needsMe || s.ready ? "" : " quiet"}`}
          aria-label={s.needsMe ? `${s.proposer} proposed a payment of ${formatSats(s.amountSat)} sats. It needs your signature` : `A payment of ${formatSats(s.amountSat)} sats, ${s.signed} of ${s.needed} signatures`}
          onClick={() => open({ name: "group-spend", account, id: s.id })}
        >
          <span className="ic" aria-hidden>
            <Icon name={s.ready ? "up" : "edit"} size={18} />
          </span>
          <span className="tx">
            <b>{s.needsMe ? "Needs your signature" : s.ready ? "Ready to send" : s.stuck ? "Can't be sent" : "Waiting for signatures"}</b>
            <small>
              <span className="mono">{formatSats(s.amountSat)} sats</span> · {s.needsMe ? `from ${s.proposer}` : `${s.signed} of ${s.needed}`}
            </small>
          </span>
          <Icon name="chevron" size={16} />
        </button>
      ))}
    </>
  );
}

/** The extra rows a group vault has in its options. */
export function GroupOptions({ account, groupId, go }: { account: string; groupId: string; go: (s: Parameters<ReturnType<typeof useWallet.getState>["open"]>[0]) => void }) {
  const [view, setView] = useState<GroupView | null>(null);
  useEffect(() => {
    void api()
      .then((a) => a.groupView(groupId))
      .then(setView)
      .catch(() => {});
  }, [groupId]);
  const device = view?.vault.myDevice ?? null;
  return (
    <>
      <OptionRow icon="chat" tone="accent" label="Chat" onClick={() => go({ name: "group-chat", groupId })} />
      {device && <OptionRow icon="device" tone="electro" label={`Introduce to my ${device}`} onClick={() => go({ name: "group-hw", account, device })} />}
      <OptionRow icon="eye" tone="violet" label="Verify in person" onClick={() => go({ name: "group-verify", groupId })} />
    </>
  );
}

export function GroupLeaveOption({ account, go }: { account: string; go: (s: Parameters<ReturnType<typeof useWallet.getState>["open"]>[0]) => void }) {
  return (
    <OptionGroup>
      <OptionRow icon="external" tone="danger" label="Leave vault" onClick={() => go({ name: "group-leave", account })} />
    </OptionGroup>
  );
}
