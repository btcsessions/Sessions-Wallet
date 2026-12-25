import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { BackupStatus, GroupJoiner, GroupView, VaultKey } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { QR, Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { deviceFor } from "../hw/devices";
import { KeyPicker } from "../hw/KeyPicker";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { Av, BackupGate, KeyDots, Ring, toneOf, useError } from "./GroupParts";
import { timerText } from "./InheritSheets";

/** Who's in the vault, in a steady order (us first), for names and colours. */
function people(view: GroupView) {
  const order = [...view.members].sort((a, b) => Number(b.pubkey === view.me) - Number(a.pubkey === view.me));
  return order.map((m, i) => ({ ...m, me: m.pubkey === view.me, tone: toneOf(i), shown: m.pubkey === view.me ? "You" : m.name }));
}

const Done = () => {
  const close = useWallet((s) => s.close);
  return (
    <button className="text-button strong" onClick={close}>
      Done
    </button>
  );
};

/** Make a group vault: name it, pick how many people and signatures. One key each. */
function CreateGroup({ onMade }: { onMade: (v: GroupView) => void }) {
  const { open } = useWallet();
  const [gate, setGate] = useState(false);
  const [m, setM] = useState(2);
  const [n, setN] = useState(3);
  const [name, setName] = useState("");
  const [me, setMe] = useState("");
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();

  const create = () =>
    run(async () => {
      setError(null);
      setGate(false);
      try {
        onMade(await (await api()).groupCreate({ name, threshold: m, total: n, myName: me }));
      } catch (e) {
        setError(errorText(e));
      }
    });

  if (gate) return <BackupGate title={name.trim() || "New vault"} onOk={create} onBack={() => setGate(false)} />;

  const step = (label: string, value: number, down: () => void, up: () => void, min: boolean, max: boolean) => (
    <div className="cell">
      <span className="grow">{label}</span>
      <span className="stepper">
        <button aria-label={`Fewer: ${label}`} disabled={min} onClick={down}>
          <Icon name="minus" size={16} />
        </button>
        <b className="num">{value}</b>
        <button aria-label={`More: ${label}`} disabled={max} onClick={up}>
          <Icon name="plus" size={16} />
        </button>
      </span>
    </div>
  );
  return (
    <Sheet
      title="New vault"
      left={
        <button className="text-button" onClick={() => open({ name: "vault" })}>
          Cancel
        </button>
      }
    >
      <div className="gv">
        <h2 className="fr-heading">Vault with others</h2>
        <label className="gv-field" style={{ marginTop: 20 }}>
          <span>Vault name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Family vault" maxLength={40} />
        </label>
        <label className="gv-field">
          <span>Your name</span>
          <input value={me} onChange={(e) => setMe(e.target.value)} placeholder="Shown to the others" maxLength={40} />
        </label>
        <div className="group" style={{ marginTop: 8 }}>
          {step("People", n, () => (setN(n - 1), setM(Math.min(m, n - 1))), () => setN(n + 1), n <= 2, n >= 15)}
          {step("Signatures to spend", m, () => setM(m - 1), () => setM(m + 1), m <= 1, m >= n)}
        </div>
        <div className="gv-quorum">
          <KeyDots of={n} on={m} />
          <span>
            Any {m} of the {n} can spend. One key each.
          </span>
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy || !name.trim() || !me.trim()} onClick={() => setGate(true)}>
            {busy ? "Setting up…" : "Create and invite"}
          </button>
        </div>
        {errorLine}
      </div>
    </Sheet>
  );
}

/** Creator: the join QR and code, and the people so far (approve the ones asking). */
function Invite({ view, onChange }: { view: GroupView; onChange: (v: GroupView) => void }) {
  const [requests, setRequests] = useState<GroupJoiner[]>([]);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const notify = useWallet((s) => s.notify);
  const id = view.vault.groupId;
  const here = people(view);
  // An inheritance vault is two people (the owner holds two of its three keys).
  const heirs = !!view.vault.timer;
  const wanted = heirs ? 2 : view.vault.total;
  const missing = Math.max(0, wanted - here.length - requests.length);

  useEffect(() => {
    let live = true;
    const poll = async () => {
      try {
        const r = await (await api()).groupRequests(id);
        if (live) setRequests(r);
      } catch {
        /* relays come and go */
      }
    };
    void poll();
    // Asking the relays, so not too often.
    const t = setInterval(poll, 9000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [id]);

  const copy = (text: string, what: string) => void navigator.clipboard.writeText(text).then(() => notify("ok", `${what} copied`));
  const code = view.code;
  return (
    <>
      {code ? (
        <>
          <QR value={code.link} />
          <div className="gv-code">
            <span aria-label="Join code">{code.code}</span>
            <button className="gv-sq" aria-label="Copy the code" onClick={() => copy(code.code, "Code")}>
              <Icon name="copy" size={20} />
            </button>
            <button className="gv-sq" aria-label="Copy a link to text them" onClick={() => copy(code.link, "Link")}>
              <Icon name="link" size={20} />
            </button>
          </div>
        </>
      ) : (
        <button className="btn block" disabled={busy} onClick={() => run(async () => onChange(await (await api()).groupCode(id)))}>
          New invite code
        </button>
      )}
      {heirs && code && <p className="gv-foot-note" style={{ marginTop: 12 }}>Send this to your heir. They only need Sessions Wallet: no file to store, no words to keep for you.</p>}
      <p className="group-label" style={{ marginTop: 22 }}>
        {heirs ? "You and your heir" : "People"} · {here.length} of {wanted}
      </p>
      <div className="group">
        {here.map((p) => (
          <div className="gv-person" key={p.pubkey}>
            <Av name={p.name} tone={p.tone} />
            <span className="who">
              <b>{p.name}</b>
              <small>{p.me ? "You" : "In"}</small>
            </span>
            <span className="ok" aria-label="In">
              <Icon name="check" size={20} stroke={2.6} />
            </span>
          </div>
        ))}
        {requests.map((r, i) => (
          <div className="gv-person" key={r.pubkey}>
            <Av name={r.name} tone={toneOf(here.length + i)} />
            <span className="who">
              <b>{r.name}</b>
              <small>Wants to join</small>
            </span>
            <button
              className="text-button"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await (await api()).groupIgnore(id, r.pubkey);
                  setRequests((x) => x.filter((y) => y.pubkey !== r.pubkey));
                })
              }
            >
              Ignore
            </button>
            <button
              className="btn small primary"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  setError(null);
                  try {
                    onChange(await (await api()).groupApprove(id, r));
                    setRequests((x) => x.filter((y) => y.pubkey !== r.pubkey));
                  } catch (e) {
                    setError(errorText(e));
                  }
                })
              }
            >
              Approve
            </button>
          </div>
        ))}
        {missing > 0 && (
          <div className="gv-person">
            <span className="gv-av empty" aria-hidden>
              <Icon name="clock" size={18} />
            </span>
            <span className="who" style={{ color: "var(--label-3)" }}>
              {heirs ? "Waiting for your heir to join" : `Waiting for ${missing === 1 ? "one more" : `${missing} more`}`}
            </span>
          </div>
        )}
      </div>
      {errorLine}
    </>
  );
}

/** Our key: this phone's, or a hardware wallet's. */
function AddKey({ view, onChange }: { view: GroupView; onChange: (v: GroupView) => void }) {
  const [hardware, setHardware] = useState(false);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const s = view.setup!;
  // An inheritance vault: this phone's key goes in by itself; ours to add is the hardware wallet's (the second slot).
  const heirs = !!s.proposal.timer;
  const slot = heirs ? 1 : (view.mySlots.find((i) => !s.slots[i].key) ?? view.mySlots[0]);
  const who = people(view);
  const inCount = s.slots.filter((x) => x.key).length;

  const submit = (k: VaultKey) =>
    run(async () => {
      setError(null);
      setHardware(false);
      try {
        const device = k.source.type === "phone" ? "This phone" : k.source.type === "device" ? k.source.device : k.label || null;
        const source = k.source.type === "phone" ? "phone" : k.source.type === "device" ? "device" : "external";
        onChange(await (await api()).groupSubmitKey(view.vault.groupId, slot, k.key, device, source));
      } catch (e) {
        setError(errorText(e));
      }
    });

  if (hardware) {
    return <KeyPicker index={slot} only={heirs ? INHERIT_DEVICES : undefined} phoneUsed taken={s.slots.flatMap((x, i) => (i !== slot && x.fingerprint ? [x.fingerprint] : []))} onCancel={() => setHardware(false)} onPick={submit} />;
  }
  if (heirs) {
    return (
      <Sheet title={view.vault.name} left={<span />} right={<Done />}>
        <div className="gv">
          <h2 className="fr-heading">Your two keys</h2>
          <p className="gv-sub">One on this phone, one on your hardware wallet.</p>
          <div style={{ marginTop: 24 }}>
            <div className="gv-choice" aria-disabled>
              <span className="ic" aria-hidden>
                <Icon name="phone" size={26} />
              </span>
              <span className="tx">
                <b>This phone</b>
                <small>{s.slots[0].key ? "Key added" : "Adding its key…"}</small>
              </span>
              {s.slots[0].key && (
                <span style={{ color: "var(--green)" }} aria-label="Added">
                  <Icon name="check" size={20} stroke={2.6} />
                </span>
              )}
            </div>
            <button className="gv-choice" disabled={busy} onClick={() => setHardware(true)}>
              <span className="ic blue" aria-hidden>
                <Icon name="device" size={26} />
              </span>
              <span className="tx">
                <b>Add your hardware wallet</b>
                <small>Ledger, BitBox02, Jade or Sessions Signer. It signs your everyday spends with this phone.</small>
              </span>
              <Icon name="chevron" size={18} />
            </button>
          </div>
          <p className="gv-foot-note" style={{ marginTop: 14 }}>A Ledger, BitBox02, Jade or Sessions Signer can sign for an inheritance vault. Jade needs firmware 1.0.30 or newer, BitBox02 9.15.0 or newer, and a Sessions Signer needs a build that has Shared wallets.</p>
          {errorLine}
        </div>
      </Sheet>
    );
  }
  return (
    <Sheet title={view.vault.name} left={<span />} right={<Done />}>
      <div className="gv">
        <h2 className="fr-heading">Add your key</h2>
        <p className="gv-sub">One key each. Pick where yours lives.</p>
        <div style={{ marginTop: 24 }}>
          <button className="gv-choice" disabled={busy} onClick={() => run(async () => submit(await (await api()).vaultPhoneKey()))}>
            <span className="ic" aria-hidden>
              <Icon name="phone" size={26} />
            </span>
            <span className="tx">
              <b>This phone</b>
              <small>Quickest. Covered by your backup.</small>
            </span>
            <Icon name="chevron" size={18} />
          </button>
          <button className="gv-choice" disabled={busy} onClick={() => setHardware(true)}>
            <span className="ic blue" aria-hidden>
              <Icon name="device" size={26} />
            </span>
            <span className="tx">
              <b>Hardware wallet</b>
              <small>Jade, BitBox02, Trezor, Passport, SeedSigner</small>
            </span>
            <Icon name="chevron" size={18} />
          </button>
        </div>
        <p className="group-label" style={{ marginTop: 30 }}>
          Keys · {inCount} of {s.slots.length}
        </p>
        <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "0 4px" }}>
          {who.map((p) => (
            <Av key={p.pubkey} name={p.name} tone={p.tone} ring={s.slots.some((x) => x.holder === p.pubkey && x.key) ? "ok" : undefined} />
          ))}
        </div>
        {errorLine}
      </div>
    </Sheet>
  );
}

/** Nothing for us to do right now: people are still joining, or keys are still coming in. */
/** The hardware wallets that can sign for an inheritance vault (they register its wallet policy). */
const INHERIT_DEVICES = ["ledger", "bitbox", "jade", "sessions-signer"];

function Waiting({ view, onChange }: { view: GroupView; onChange: (v: GroupView) => void }) {
  const { open, close } = useWallet();
  const s = view.setup;
  const who = people(view);
  const keysIn = s ? s.slots.filter((x) => x.key).length : 0;
  const finishing = !!s && s.slots.every((x) => x.key);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  // An inheritance vault: this phone's key goes in by itself (and is sent
  // again if it doesn't show). If it still isn't in after a while, offer
  // the way out rather than a screen with nothing to tap.
  const mySlot = s?.proposal.timer ? (view.mySlots.includes(2) ? 2 : view.mySlots.includes(0) ? 0 : null) : null;
  const myKeyMissing = mySlot !== null && !!s && !s.slots[mySlot]?.key;
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!myKeyMissing) return setSlow(false);
    const t = setTimeout(() => setSlow(true), 8_000);
    return () => clearTimeout(t);
  }, [myKeyMissing]);
  const sendKey = () =>
    run(async () => {
      setError(null);
      try {
        onChange(await (await api()).groupSendPhoneKey(view.vault.groupId));
      } catch (e) {
        setError(errorText(e));
      }
    });

  // Every key is in: nothing left for anyone to do but wait a moment.
  if (finishing) {
    return (
      <Sheet title={view.vault.name} left={<span />}>
        <div className="gv">
          <div className="gv-hero accent" aria-hidden>
            <Icon name="clock" size={40} />
          </div>
          <h2 className="fr-heading gv-center">Your vault will be ready in a minute</h2>
          <p className="gv-sub gv-center">All the keys are in. The wallet is finishing the set-up, and you don't need to wait here: the vault's card appears on your home screen when it's done.</p>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={close}>
              OK
            </button>
          </div>
          {/* Finishing waits on the other person's phone. If that never comes
              (they deleted the vault), this is the only screen the card opens,
              so the way out and the support details must be here too. */}
          <CopySupport />
          <DeleteGroup groupId={view.vault.groupId} name={view.vault.name} creator={view.vault.creator} finishing />
        </div>
      </Sheet>
    );
  }
  return (
    <Sheet title={view.vault.name} left={<span />} right={<Done />}>
      <div className="gv">
        {s ? <Ring done={keysIn} of={s.slots.length} label="keys in" /> : <Ring done={who.length} of={view.vault.total} label="people in" />}
        <h2 className="fr-heading gv-center" style={{ marginTop: 18 }}>
          {finishing ? "Finishing up" : s ? "Almost there" : "Waiting for everyone"}
        </h2>
        <p className="gv-sub gv-center">
          {view.vault.timer && !view.vault.creator
            ? "Nothing for you to do. This phone adds its key by itself, and the vault finishes when the owner's keys are in."
            : s
              ? myKeyMissing
                ? "This phone is adding its key by itself. Nothing for you to do."
                : "The vault finishes by itself when the last key arrives."
              : "You'll add your key once everyone is in."}
        </p>
        <div className="group" style={{ marginTop: 24 }}>
          {who.map((p) => {
            // Someone with two keys (an inheritance vault's owner) is done when both are in.
            const theirs = s?.slots.filter((x) => x.holder === p.pubkey) ?? [];
            const slot = theirs.length && theirs.every((x) => x.key) ? theirs[theirs.length - 1] : theirs.find((x) => !x.key);
            // This phone's own key is on its way: say so, rather than "Not yet" as if the person had something left to do.
            const sending = myKeyMissing && s!.slots[mySlot!]?.holder === p.pubkey;
            return (
              <div className="gv-person" key={p.pubkey}>
                <Av name={p.name} tone={p.tone} />
                <span className="who">
                  <b>{p.shown}</b>
                  <small>{slot?.key ? (theirs.length > 1 ? "Both keys added" : (slot.device ?? "Key added")) : sending ? "Adding this phone's key…" : s ? (theirs.some((x) => x.key) ? "One key to go" : "Hasn't added a key") : "In"}</small>
                </span>
                {slot?.key || !s ? (
                  <span className="ok" aria-label="Done">
                    <Icon name="check" size={20} stroke={2.6} />
                  </span>
                ) : sending ? (
                  <span className="spinner small" role="status" aria-label="Adding this phone's key" />
                ) : (
                  <span className="later">Not yet</span>
                )}
              </div>
            );
          })}
        </div>
        {(s?.problems.length ?? 0) > 0 && <p className="gv-foot-note" style={{ marginTop: 14 }}>{s!.problems[s!.problems.length - 1]}</p>}
        {myKeyMissing && slow && <p className="gv-foot-note" style={{ marginTop: 14 }}>Still sending this phone's key. The wallet keeps trying, or you can send it now.</p>}
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          {myKeyMissing && slow && (
            <button className="btn primary block" disabled={busy} onClick={sendKey}>
              <Icon name="key" size={20} /> {busy ? "Sending…" : "Add this phone's key"}
            </button>
          )}
          <button className="btn block" onClick={() => open({ name: "group-chat", groupId: view.vault.groupId })}>
            <Icon name="chat" size={20} /> Message the group
          </button>
        </div>
        <CopySupport />
        <DeleteGroup groupId={view.vault.groupId} name={view.vault.name} creator={view.vault.creator} />
      </div>
    </Sheet>
  );
}

/** The vault exists: it's in the backup, there's a file to keep, and hardware wallets get introduced to it. */
function Ready({ view }: { view: GroupView }) {
  const open = useWallet((s) => s.open);
  const [backup, setBackup] = useState<BackupStatus | null>(null);
  const account = view.vault.account!;
  const who = people(view);
  const s = view.setup;
  const device = view.vault.myDevice ?? null;
  const needsIntro = !!device && ["bitbox", "jade", "qr", "trezor", "ledger"].includes(deviceFor(device).connect);

  useEffect(() => {
    let live = true;
    const load = () =>
      void api()
        .then((a) => a.backupStatus())
        .then((b) => live && setBackup(b))
        .catch(() => {});
    load();
    const t = setInterval(load, 4000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, []);

  const saved = backup && !backup.pending && !backup.lastError;
  return (
    <Sheet title={view.vault.name} left={<span />} right={<Done />}>
      <div className="gv">
        <div className="gv-hero" aria-hidden>
          <Icon name="check" size={40} />
        </div>
        <h2 className="fr-heading gv-center">{view.vault.timer && needsIntro ? "One step left" : "Vault ready"}</h2>
        <p className="gv-sub gv-center" style={{ display: "flex", alignItems: "center", justifyContent: "center", gap: 10 }}>
          <span className="gv-stack">
            {who.map((p) => (
              <Av key={p.pubkey} name={p.name} tone={p.tone} size="sm" />
            ))}
          </span>
          Any {s?.proposal.threshold ?? view.vault.threshold} of {s?.slots.length ?? view.vault.total} can spend
        </p>
        {view.vault.timer && (
          <p className="gv-sub gv-center" style={{ marginTop: 4 }}>
            {view.vault.creator ? "Your heir's key alone" : "Your key alone"} after {timerText(view.vault.timer)} with no reset
          </p>
        )}
        <div className="group" style={{ marginTop: 28 }}>
          <div className="gv-row">
            <span className="ic green" aria-hidden>
              <Icon name="shield" size={18} />
            </span>
            <span className="grow">In your backup</span>
            <span className={`val${saved ? " green" : ""}`}>{saved ? "Saved" : backup?.lastError ? "Not yet" : "Saving…"}</span>
          </div>
          <button className="gv-row" onClick={() => open({ name: "vault-export", account })}>
            <span className="ic" aria-hidden>
              <Icon name="export" size={18} />
            </span>
            <span className="grow">Save a copy of the vault file</span>
            <Icon name="chevron" size={16} />
          </button>
          <button className="gv-row" onClick={() => open({ name: "group-verify", groupId: view.vault.groupId })}>
            <span className="ic" aria-hidden>
              <Icon name="eye" size={18} />
            </span>
            <span className="grow">Verify in person</span>
            <span className="val">Optional</span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          {needsIntro ? (
            <>
              {view.vault.timer && <p className="gv-foot-note">Your {device} must be shown this vault before it can sign for it. It takes a minute and is done once.</p>}
              <button className="btn primary block" onClick={() => open({ name: "group-hw", account, device: device! })}>
                {view.vault.timer ? `Show the vault to my ${device}` : `Introduce the vault to my ${device}`}
              </button>
              <button className="btn block" onClick={() => open({ name: "account", id: account })}>
                Open vault
              </button>
            </>
          ) : (
            <button className="btn primary block" onClick={() => open({ name: "account", id: account })}>
              Open vault
            </button>
          )}
        </div>
      </div>
    </Sheet>
  );
}

/** Abandon a vault that isn't set up: everyone is taken out and it's gone from here. */
/** What this phone knows about group messaging, for a support request: no keys, codes or names. */
function CopySupport() {
  const notify = useWallet((s) => s.notify);
  const [busy, run] = useBusy();
  const copy = () =>
    run(async () => {
      try {
        await navigator.clipboard.writeText(await (await api()).groupDiagnostics());
        notify("ok", "Copied. It has no keys, codes or names in it.");
      } catch (e) {
        notify("error", errorText(e));
      }
    });
  return (
    <button className="text-button" style={{ alignSelf: "center", minHeight: 40 }} disabled={busy} onClick={copy}>
      Copy details for support
    </button>
  );
}

/** Everyone else has left the vault before it was finished: say so, and offer the way out. */
function Abandoned({ view }: { view: GroupView }) {
  const { open, notify } = useWallet();
  const [busy, run] = useBusy();
  const { groupId, name } = view.vault;
  const remove = () =>
    run(async () => {
      try {
        await (await api()).groupDelete(groupId);
        void useGroups.getState().load();
        notify("ok", `Removed ${name}`);
        open({ name: "vault" });
      } catch (e) {
        notify("error", errorText(e));
      }
    });
  return (
    <Sheet title={name} left={<span />}>
      <div className="gv">
        <div className="gv-hero danger" aria-hidden>
          <Icon name="warn" size={40} />
        </div>
        <h2 className="fr-heading gv-center">This vault can't be finished</h2>
        <p className="gv-sub gv-center">The other person left or deleted it.</p>
        <p className="gv-sub gv-center">Remove it from this phone. To share a vault with them, set up a new one together.</p>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy} onClick={remove}>
            Remove vault
          </button>
          <CopySupport />
        </div>
      </div>
    </Sheet>
  );
}

function DeleteGroup({ groupId, name, creator, finishing = false }: { groupId: string; name: string; creator: boolean; finishing?: boolean }) {
  const { open, notify } = useWallet();
  const [busy, run] = useBusy();
  const del = () =>
    run(async () => {
      const unfinished = creator ? `Delete ${name}? Everyone is taken out of it and its invite stops working. No funds are involved: it isn't set up yet.` : `Leave ${name}? It's removed from this phone. No funds are involved: it isn't set up yet.`;
      // All the keys are in: the other phone may already have finished the vault.
      const what = finishing
        ? creator
          ? `Delete ${name}? Everyone is taken out of it. Its set-up hasn't finished on this phone; if another phone has already finished it, that phone keeps its own copy. Only do this if the set-up is stuck.`
          : `Leave ${name}? Its set-up hasn't finished on this phone. If another phone has already finished it, the vault stays there but is gone from here, and this phone would have to be invited again to see it. Only do this if the set-up is stuck.`
        : unfinished;
      if (!(await confirmDialog(what, { ok: creator ? "Delete" : "Leave", danger: true }))) return;
      try {
        await (await api()).groupDelete(groupId);
        void useGroups.getState().load();
        notify("ok", creator ? `Deleted ${name}` : `Left ${name}`);
        open({ name: "vault" });
      } catch (e) {
        notify("error", errorText(e));
      }
    });
  return (
    <p style={{ textAlign: "center", margin: "18px 0 0" }}>
      <button className="text-button" style={{ color: "var(--red)" }} disabled={busy} onClick={del}>
        {creator ? "Delete this vault" : "Leave this vault"}
      </button>
    </p>
  );
}

/** A group vault being set up: one screen at a time, each with one thing to do. */
export function GroupSheet({ groupId }: { groupId?: string }) {
  const { open } = useWallet();
  const [view, setView] = useState<GroupView | null>(null);
  const [setError, errorLine] = useError();
  const id = groupId ?? view?.vault.groupId;

  const reload = useCallback(async () => {
    if (!id) return;
    try {
      setView(await (await api()).groupView(id));
      setError(null);
    } catch (e) {
      setError(errorText(e));
    }
  }, [id, setError]);

  // Reads what's already on the phone, so it can keep up closely.
  useEffect(() => {
    void reload();
    const t = setInterval(reload, 4000);
    return () => clearInterval(t);
  }, [reload]);

  const changed = (v: GroupView) => {
    setView(v);
    void useGroups.getState().load();
  };

  if (!groupId && !view) return <CreateGroup onMade={changed} />;
  if (!view) {
    return (
      <Sheet title="Group vault">
        {errorLine || <p className="empty">Opening…</p>}
      </Sheet>
    );
  }
  if (view.vault.account) return <Ready view={view} />;
  if (view.abandoned) return <Abandoned view={view} />;

  const s = view.setup;
  // An inheritance vault: the phone's key adds itself; only the owner's hardware key (the second slot) is added by hand.
  const mine = s ? (s.proposal.timer ? view.mySlots.includes(1) && !s.slots[1].key : view.mySlots.some((i) => !s.slots[i].key)) : false;
  if (s && mine && !s.finalized) return <AddKey view={view} onChange={changed} />;
  if (s || !view.vault.creator) {
    return (
      <>
        <Waiting view={view} onChange={changed} />
      </>
    );
  }
  return (
    <Sheet
      title={view.vault.timer ? "Invite your heir" : view.vault.name}
      left={
        <button className="text-button" onClick={() => open({ name: "vault" })}>
          Back
        </button>
      }
      right={<Done />}
    >
      <Invite view={view} onChange={changed} />
      {errorLine}
      <DeleteGroup groupId={view.vault.groupId} name={view.vault.name} creator={view.vault.creator} />
    </Sheet>
  );
}

export { DeleteGroup };
