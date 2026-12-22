import { useEffect, useState } from "react";
import { api } from "../api";
import type { GroupJoinFound } from "../api/types";
import { Icon } from "../components/Icon";
import { ScanButton } from "../components/Scanner";
import { Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { BackupGate } from "./GroupParts";
import { HeirInvite } from "./InheritSheets";

const short = (npub: string) => `${npub.slice(0, 10)}…${npub.slice(-4)}`;

/** Join someone's group vault with the code (or link, or QR) they gave you. */
export function GroupJoinSheet({ code: initial, heir }: { code?: string; heir?: boolean }) {
  const { close, open, notify } = useWallet();
  // Group vaults are an Advanced feature; accepting an invitation to be
  // someone's heir is for everyone (0.1.99).
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  const asHeir = heir || !advanced;
  const [code, setCode] = useState(initial ?? "");
  const [found, setFound] = useState<GroupJoinFound | null>(null);
  const [name, setName] = useState("");
  const [gate, setGate] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();

  const lookup = (c: string) =>
    run(async () => {
      setError(null);
      try {
        const f = await (await api()).groupJoinLookup(c);
        if (!f.timer && !advanced) {
          setError("That invite is for a group vault, which is an Advanced feature. Turn Advanced mode on in Settings, then open the invite again.");
          return;
        }
        setFound(f);
        setCode(c);
      } catch (e) {
        setError(errorText(e));
      }
    });

  const send = () =>
    run(async () => {
      setError(null);
      setGate(false);
      try {
        await (await api()).groupJoinSend(code, name);
        setSent(true);
        void useGroups.getState().load();
      } catch (e) {
        setError(errorText(e));
      }
    });

  const copyDetails = () =>
    run(async () => {
      const text = await (await api()).groupDiagnostics();
      await navigator.clipboard.writeText(text);
      notify("ok", "Copied. It has no keys, codes or names in it.");
    });
  const errorLine = error && (
    <>
      <p className="field-error" role="alert" style={{ margin: "14px 4px 0" }}>
        <Icon name="warn" size={14} /> {error}
      </p>
      <button className="text-button" style={{ margin: "0 0 4px", alignSelf: "flex-start" }} disabled={busy} onClick={copyDetails}>
        Copy details for support
      </button>
    </>
  );

  // Once they let us in, the vault gets its card on the home screen; if this
  // screen is still open, go straight to it.
  const joined = useGroups((g) => (found ? g.summary.setups.find((s) => !s.creator && s.name === found.name) : undefined));
  useEffect(() => {
    if (sent && joined) open({ name: "group", groupId: joined.groupId });
  }, [sent, joined, open]);

  // Opened from a link or a scanned invite: straight to the invitation.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (initial?.trim()) lookup(initial);
  }, []);

  if (gate && found) return <BackupGate title={found.name} onOk={send} onBack={() => setGate(false)} />;

  if (sent && found) {
    return (
      <Sheet title={found.name} left={<span />}>
        <div className="gv">
          <div className="gv-hero accent" aria-hidden>
            <Icon name="clock" size={40} />
          </div>
          <h2 className="fr-heading gv-center">Request sent</h2>
          <p className="gv-sub gv-center">{found.timer ? "When they approve you, this phone adds its key and the vault appears on your home screen." : "When they approve you, the vault appears on your home screen."}</p>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={close}>
              Done
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  if (found?.timer) {
    return (
      <Sheet
        title="Invitation"
        left={
          <button className="text-button" onClick={() => (setFound(null), setError(null))}>
            Back
          </button>
        }
        right={
          <button className="text-button" onClick={close}>
            Cancel
          </button>
        }
      >
        <div className="gv">
          <HeirInvite name={found.name} timer={found.timer} />
          <label className="gv-field" style={{ marginTop: 16 }}>
            <span>Your name</span>
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="So they know it's you" maxLength={40} />
          </label>
          {errorLine}
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" disabled={busy || !name.trim()} onClick={() => setGate(true)}>
              {busy ? "Sending…" : "Accept and add my key"}
            </button>
            <p className="gv-foot-note">
              From <span className="mono">{short(found.hostNpub)}</span>. You can also sign for them when they ask, as one of the vault's three keys.
            </p>
          </div>
        </div>
      </Sheet>
    );
  }

  if (found) {
    return (
      <Sheet
        title="Join a vault"
        left={
          <button className="text-button" onClick={() => (setFound(null), setError(null))}>
            Back
          </button>
        }
        right={
          <button className="text-button" onClick={close}>
            Cancel
          </button>
        }
      >
        <div className="gv">
          <div className="gv-hero accent" aria-hidden>
            <Icon name="groupVault" size={40} />
          </div>
          <h2 className="fr-heading gv-center">{found.name}</h2>
          <p className="gv-sub gv-center">
            Made by <span className="mono">{short(found.hostNpub)}</span>
          </p>
          <label className="gv-field" style={{ marginTop: 28 }}>
            <span>Your name</span>
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="So they know it's you" maxLength={40} />
          </label>
          {errorLine}
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" disabled={busy || !name.trim()} onClick={() => setGate(true)}>
              {busy ? "Sending…" : "Ask to join"}
            </button>
            <p className="gv-foot-note">They approve you, then you add your key.</p>
          </div>
        </div>
      </Sheet>
    );
  }

  return (
    <Sheet
      title={asHeir ? "Join an inheritance" : "Join a vault"}
      left={
        <button className="text-button" onClick={() => (asHeir ? close() : open({ name: "vault" }))}>
          Cancel
        </button>
      }
      right={<span />}
    >
      <div className="gv">
        <h2 className="fr-heading">{asHeir ? "Scan their invite" : "Scan their code"}</h2>
        <p className="gv-sub">{asHeir ? "It's the QR on the owner's phone. Or type the code they sent you." : "It's the QR on the vault creator's phone. Or type the code they sent."}</p>
        <div style={{ height: 20 }} />
        <ScanButton
          className="btn primary block"
          label={asHeir ? "Scan invite QR" : "Scan join QR"}
          title={asHeir ? "Scan invite QR" : "Scan join QR"}
          hint={asHeir ? "Scan the QR on the owner's phone." : "Scan the QR on the vault creator's phone."}
          onResult={(r) => {
            if (r.kind === "text") lookup(r.text);
            else setError("That QR isn't a join code");
          }}
        />
        <label className="gv-field" style={{ marginTop: 14 }}>
          <span>Join code</span>
          <input value={code} onChange={(e) => setCode(e.target.value)} placeholder="K7QM-2XPA-9TRD" spellCheck={false} autoCapitalize="characters" autoCorrect="off" className="mono" />
        </label>
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn block" disabled={busy || !code.trim()} onClick={() => lookup(code)}>
            {busy ? "Looking it up…" : "Continue"}
          </button>
        </div>
      </div>
    </Sheet>
  );
}
