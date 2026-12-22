import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { Execution, FeePriority, GroupSpend, VaultSignatures } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { errorText, formatSats } from "../format";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { Av, KeyDots, toneOf, useError } from "./GroupParts";
import { SignWith } from "./VaultSign";

type Signer = VaultSignatures["keys"][number];
const shortTo = (to: string) => (to.length > 24 ? `${to.slice(0, 10)}…${to.slice(-6)}` : to);

function Amount({ sats, sub }: { sats: number; sub?: string }) {
  return (
    <div className="gv-amount">
      <div className="big-stat num" style={{ fontSize: 56 }}>
        {formatSats(sats)} <span className="balance-unit">sats</span>
      </div>
      {sub && <p className="balance-sub">{sub}</p>}
    </div>
  );
}

/** Who has signed, declined, or not answered yet. */
function Tracker({ spend }: { spend: GroupSpend }) {
  const line = spend.txid ? "Sent" : spend.cancelled ? "Cancelled" : spend.ready ? "Enough signatures" : spend.stuck ? `${spend.signed} of ${spend.needed} · too many declined to send` : `${spend.signed} of ${spend.needed} signatures`;
  // Enough signatures are in (or it has gone): who gave them no longer
  // matters, and a row still saying "Waiting" would read as a job left to do.
  if ((spend.ready || spend.txid) && !spend.cancelled) {
    return (
      <div className="gv-track done">
        <span className="tick" aria-hidden>
          <Icon name="check" size={26} stroke={3} />
        </span>
        <b>Signatures collected</b>
        <p>{spend.txid ? "Sent" : "Ready to send"}</p>
      </div>
    );
  }
  return (
    <div className="gv-track">
      <div className="row">
        {spend.signers.map((s, i) => (
          <span className="who" key={s.pubkey}>
            <Av name={s.me ? "You" : s.name} tone={toneOf(i)} size="lg" ring={s.state === "signed" ? "ok" : s.state === "declined" ? "no" : undefined} />
            {s.me ? "You" : s.name}
            <span className={`st ${s.state}`}>
              {s.state === "signed" && <Icon name="check" size={14} stroke={3} />}
              {s.state === "declined" && <Icon name="close" size={14} stroke={3} />}
              {s.state === "signed" ? "Signed" : s.state === "declined" ? "Declined" : "Waiting"}
            </span>
          </span>
        ))}
      </div>
      <p>{line}</p>
    </div>
  );
}

/** A new payment from a group vault: add a note, then ask the others. */
export function GroupPropose({ account, paused, onDone }: { account: string; paused: Execution; fee: FeePriority; onDone: () => void }) {
  const { open, close } = useWallet();
  const quote = paused.awaitingSignature!;
  const psbt = quote.needsSignature!.psbtBase64;
  const [sigs, setSigs] = useState<VaultSignatures | null>(null);
  const [note, setNote] = useState("");
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();

  useEffect(() => {
    void api()
      .then((a) => a.vaultSignatures(account, psbt))
      .then(setSigs)
      .catch((e) => setError(errorText(e)));
  }, [account, psbt, setError]);

  const dest = sigs?.destinations ?? [];
  // Nothing leaves the vault: an inheritance vault's timer reset.
  const toSelf = !!sigs && dest.length === 0;
  const to = dest.length === 1 ? dest[0].address : dest.length > 1 ? `${dest.length} recipients` : "";
  const needed = sigs?.needed ?? quote.needsSignature?.signaturesNeeded ?? 2;
  const signedHere = (sigs?.signed ?? 0) > 0;

  const ask = () =>
    run(async () => {
      setError(null);
      try {
        const sp = await (await api()).groupSpendPropose(account, psbt, note.trim() || (toSelf ? "Reset the timer" : null));
        void useGroups.getState().load();
        onDone();
        open({ name: "group-spend", account, id: sp.id });
      } catch (e) {
        setError(errorText(e));
      }
    });

  return (
    <Sheet
      title={toSelf ? "Reset the timer" : "Send from the vault"}
      left={
        <button className="text-button" onClick={close}>
          Cancel
        </button>
      }
    >
      <div className="gv">
        <Amount sats={quote.amountSat} />
        <div className="group" style={{ marginTop: 22 }}>
          <div className="cell">
            <span className="muted" style={{ width: 48 }}>
              To
            </span>
            <span className="grow mono" style={{ fontSize: 14 }}>
              {toSelf ? "A fresh address in this vault" : to ? shortTo(to) : "…"}
            </span>
          </div>
          <label className="cell">
            <span className="muted" style={{ width: 48 }}>
              Note
            </span>
            <input className="grow" value={note} onChange={(e) => setNote(e.target.value)} placeholder="What it's for" maxLength={140} />
          </label>
          <div className="cell">
            <span className="muted" style={{ width: 48 }}>
              Fee
            </span>
            <span className="grow mono" style={{ fontSize: 14 }}>
              {formatSats(quote.feeSat)} sats
            </span>
          </div>
        </div>
        <div className="gv-quorum">
          <KeyDots of={needed} on={signedHere ? 1 : 0} />
          <span>{signedHere ? `You sign now. ${needed - 1 === 1 ? "One more" : `${needed - 1} more`} and it sends.` : `It sends once ${needed} of you have signed.`}</span>
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy || !sigs} onClick={ask}>
            <Icon name="edit" size={20} /> {busy ? "Asking…" : toSelf && signedHere ? "Sign with this phone" : signedHere ? "Sign and ask the group" : "Ask the group"}
          </button>
        </div>
        {errorLine}
      </div>
    </Sheet>
  );
}

/** A payment in a group vault: see who's signed, then sign, decline, send or cancel. */
export function GroupSpendSheet({ account, id }: { account: string; id: string }) {
  const { open, refresh, notify } = useWallet();
  const [spend, setSpend] = useState<GroupSpend | null>(null);
  const [missing, setMissing] = useState(false);
  const groupId = useGroups((g) => g.summary.vaults.find((v) => v.account === account)?.groupId);
  const [device, setDevice] = useState<Signer | null>(null);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();

  const load = useCallback(async () => {
    try {
      const list = await (await api()).groupSpends(account);
      const found = list.find((x) => x.id === id);
      if (found) setSpend(found);
      else setMissing(true);
    } catch (e) {
      setError(errorText(e));
    }
  }, [account, id, setError]);

  useEffect(() => {
    void load();
    const t = setInterval(load, 5000);
    return () => clearInterval(t);
  }, [load]);

  const back = (
    <button className="text-button" onClick={() => open({ name: "account", id: account })}>
      Back
    </button>
  );
  if (missing && !spend) {
    return (
      <Sheet title="Payment" left={back}>
        <p className="empty">This payment isn't in the vault any more.</p>
      </Sheet>
    );
  }
  if (!spend) return <Sheet title="Payment" left={back}>{errorLine || <p className="empty">Opening…</p>}</Sheet>;

  /** Send it: whoever's signature completes the quorum does this, and tells the group. */
  const send = async (sp: GroupSpend) => {
    const done = await (await api()).resume(sp.execution, sp.psbt, "normal");
    const txid = done.payments[done.payments.length - 1]?.id ?? "";
    await (await api()).groupSpendSent(account, sp.id, txid);
    await refresh();
    notify("ok", "Sent");
    await load();
  };
  const after = async (sp: GroupSpend) => {
    setSpend(sp);
    void useGroups.getState().load();
    if (sp.ready && !sp.txid && !sp.cancelled) await send(sp);
  };
  const guard = (fn: () => Promise<void>) =>
    run(async () => {
      setError(null);
      try {
        await fn();
      } catch (e) {
        setError(errorText(e));
        void load();
      }
    });

  const sign = () =>
    guard(async () => {
      const a = await api();
      const sigs = await a.vaultSignatures(account, spend.psbt);
      // Our key is the one that isn't someone else's: the phone's own, or our hardware wallet.
      const ours = sigs.keys.filter((k) => k.source.type !== "external");
      const mine = ours.find((k) => !k.signed) ?? ours[0];
      if (!mine) throw new Error("This phone doesn't hold a key for this vault");
      if (mine.source.type === "phone") return after(await a.groupSpendSignPhone(account, id));
      setDevice(mine);
    });
  const decline = () =>
    guard(async () => {
      if (!(await confirmDialog("Decline this payment? The others will see that you said no. You can still sign later.", { ok: "Decline", danger: true }))) return;
      await after(await (await api()).groupSpendDecline(account, id, null));
    });
  const cancel = () =>
    guard(async () => {
      if (!(await confirmDialog("Cancel this payment? It disappears for everyone. Signatures already given aren't erased.", { ok: "Cancel payment", danger: true }))) return;
      await (await api()).groupSpendCancel(account, id);
      void useGroups.getState().load();
      notify("ok", "Payment cancelled");
      open({ name: "account", id: account });
    });

  if (device) {
    return (
      <SignWith
        signer={device}
        account={account}
        psbt={spend.psbt}
        onBack={() => setDevice(null)}
        onSigned={async (signed) => {
          const sp = await (await api()).groupSpendSign(account, id, signed);
          setDevice(null);
          await after(sp);
        }}
      />
    );
  }

  const open_ = !spend.txid && !spend.cancelled;
  const me = spend.signers.find((s) => s.me);
  const said = spend.signers.filter((s) => s.state === "declined" && s.note);
  return (
    <Sheet title="Payment" left={back}>
      <div className="gv">
        <Amount sats={spend.amountSat} sub={spend.mine ? undefined : `Proposed by ${spend.proposer}`} />
        <Tracker spend={spend} />
        {said.map((s) => (
          <div className="gv-said" key={s.pubkey}>
            <Av name={s.name} tone={toneOf(spend.signers.indexOf(s))} size="sm" />
            <span>“{s.note}”</span>
          </div>
        ))}
        <div className="group" style={{ marginTop: 12 }}>
          {spend.note && (
            <div className="cell">
              <span className="muted" style={{ width: 48 }}>
                For
              </span>
              <span className="grow" style={{ overflowWrap: "anywhere" }}>
                {spend.note}
              </span>
            </div>
          )}
          <div className="cell">
            <span className="muted" style={{ width: 48 }}>
              To
            </span>
            <span className="grow mono" style={{ fontSize: 14, wordBreak: "break-all" }}>
              {spend.to}
            </span>
          </div>
          <div className="cell">
            <span className="muted" style={{ width: 48 }}>
              Fee
            </span>
            <span className="grow mono" style={{ fontSize: 14 }}>
              {formatSats(spend.feeSat)} sats
            </span>
          </div>
          {groupId && (
            <button className="gv-row" onClick={() => open({ name: "group-chat", groupId, spend: spend.id })}>
              <span className="ic" aria-hidden>
                <Icon name="chat" size={18} />
              </span>
              <span className="grow">Ask the group</span>
              <Icon name="chevron" size={16} />
            </button>
          )}
        </div>
        <div className="gv-fill" />
        {open_ && (
          <div className="gv-foot">
            {spend.ready ? (
              <button className="btn primary block" disabled={busy} onClick={() => guard(() => send(spend))}>
                {busy ? "Sending…" : "Send"}
              </button>
            ) : (
              <>
                {me && (me.state !== "signed" || spend.canSignMore) && (
                  <button className="btn primary block" disabled={busy} onClick={sign}>
                    <Icon name="edit" size={20} /> {busy ? "Signing…" : spend.canSignMore ? "Sign with your hardware wallet" : me.state === "declined" ? "Sign after all" : "Sign"}
                  </button>
                )}
                {spend.canSignMore && <p className="gv-foot-note">Your phone has signed. Your hardware wallet finishes it, or your heir can sign instead.</p>}
                {spend.needsMe && !spend.mine && (
                  <button className="btn block gv-danger" disabled={busy} onClick={decline}>
                    Decline
                  </button>
                )}
              </>
            )}
            {spend.mine && (
              <>
                <button className="btn block gv-danger" disabled={busy} onClick={cancel}>
                  Cancel this payment
                </button>
                <p className="gv-foot-note">It disappears for everyone. Signatures already given aren't erased.</p>
              </>
            )}
          </div>
        )}
        {errorLine}
      </div>
    </Sheet>
  );
}
