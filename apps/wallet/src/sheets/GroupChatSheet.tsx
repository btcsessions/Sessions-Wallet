import { useCallback, useEffect, useRef, useState } from "react";
import { local } from "../clock";
import { api } from "../api";
import type { GroupChat } from "../api/types";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { Av, toneOf, useError } from "./GroupParts";

const clock = (at: number) => local(new Date(at * 1000)).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** The vault's conversation, with what happened in the vault (proposed, signed, sent) in between. */
export function GroupChatSheet({ groupId, spend }: { groupId: string; spend?: string }) {
  const open = useWallet((s) => s.open);
  const [chat, setChat] = useState<GroupChat | null>(null);
  const [text, setText] = useState("");
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const end = useRef<HTMLDivElement>(null);
  const count = chat?.items.length ?? 0;

  const load = useCallback(async () => {
    try {
      const a = await api();
      setChat(await a.groupChat(groupId));
      await a.groupChatRead(groupId);
    } catch (e) {
      setError(errorText(e));
    }
  }, [groupId, setError]);

  useEffect(() => {
    void load().then(() => useGroups.getState().load());
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, [load]);
  // Keep the newest message in view.
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [count]);

  const send = () =>
    run(async () => {
      const t = text.trim();
      if (!t) return;
      setError(null);
      try {
        await (await api()).groupChatSend(groupId, t);
        setText("");
        await load();
      } catch (e) {
        setError(errorText(e));
      }
    });

  const order = chat?.people.map((p) => p.pubkey) ?? [];
  const tone = (pubkey: string) => toneOf(Math.max(0, order.indexOf(pubkey)));
  const back = () => (chat?.account && spend ? open({ name: "group-spend", account: chat.account, id: spend }) : chat?.account ? open({ name: "account", id: chat.account }) : open({ name: "group", groupId }));
  return (
    <Sheet
      title={chat?.name ?? "Chat"}
      left={
        <button className="icon-button" aria-label="Back to the vault" onClick={back}>
          <Icon name="back" size={22} />
        </button>
      }
      right={
        <span className="gv-stack" style={{ paddingRight: 8 }} aria-label={`${order.length} people`}>
          {chat?.people.map((p) => <Av key={p.pubkey} name={p.name} tone={tone(p.pubkey)} size="sm" />)}
        </span>
      }
    >
      <div className="gv-chat">
        <div className="gv-chat-list">
          {chat && chat.items.length === 0 && <p className="empty">Say hello. Only the people in this vault can read it.</p>}
          {chat?.items.map((m) =>
            m.kind === "event" ? (
              <div className="gv-event" key={m.id}>
                <span className={`ic ${m.tone}`} aria-hidden>
                  <Icon name={m.tone === "sent" ? "up" : m.tone === "warn" ? "edit" : m.tone === "good" ? "check" : "info"} size={14} stroke={2.4} />
                </span>
                <span>{m.text}</span>
                {m.spend && chat.account && (
                  <button className="view" onClick={() => open({ name: "group-spend", account: chat.account!, id: m.spend! })}>
                    View
                  </button>
                )}
              </div>
            ) : m.mine ? (
              <div className="gv-msg me" key={m.id}>
                <div className="gv-bubble">{m.text}</div>
              </div>
            ) : (
              <div className="gv-msg" key={m.id}>
                <Av name={m.name} tone={tone(m.from)} size="sm" />
                <div>
                  <small>
                    {m.name} · {clock(m.at)}
                  </small>
                  <div className="gv-bubble">{m.text}</div>
                </div>
              </div>
            ),
          )}
          <div ref={end} />
        </div>
        {errorLine}
        <form
          className="gv-chat-bar"
          onSubmit={(e) => {
            e.preventDefault();
            void send();
          }}
        >
          <label className="visually-hidden" htmlFor="gv-chat-text">
            Message
          </label>
          <input id="gv-chat-text" value={text} onChange={(e) => setText(e.target.value)} placeholder="Message the group" maxLength={1000} autoComplete="off" />
          <button type="submit" aria-label="Send" disabled={busy || !text.trim()}>
            <Icon name="up" size={22} stroke={2.6} />
          </button>
        </form>
      </div>
    </Sheet>
  );
}
