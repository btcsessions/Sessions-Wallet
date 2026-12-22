import { useEffect, useState, type ReactNode } from "react";
import { api } from "../api";
import { Icon } from "../components/Icon";
import { Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { useWallet } from "../state/store";

/** A person's initial in their colour (the same colour everywhere for the same place in the vault). */
export function Av({ name, tone, size, ring }: { name: string; tone: string; size?: "sm" | "lg"; ring?: "ok" | "no" }) {
  return (
    <span aria-hidden className={`gv-av ${tone}${size ? ` ${size}` : ""}${ring ? ` ring-${ring}` : ""}`}>
      {(name.trim()[0] ?? "?").toUpperCase()}
    </span>
  );
}

export const TONES = ["a", "b", "c", "d", "e"];
export const toneOf = (i: number) => TONES[((i % TONES.length) + TONES.length) % TONES.length];

export function useError() {
  const [error, setError] = useState<string | null>(null);
  const line = error && (
    <p className="field-error" role="alert" style={{ margin: "14px 4px 0" }}>
      <Icon name="warn" size={14} /> {error}
    </p>
  );
  return [setError, line] as const;
}

/** Filled dots for the signatures needed, hollow for the rest. */
export function KeyDots({ of, on }: { of: number; on: number }) {
  return (
    <span className="gv-keys" aria-hidden>
      {Array.from({ length: of }, (_, i) => (
        <span key={i} className={i < on ? "on" : ""} />
      ))}
    </span>
  );
}

export function Ring({ done, of, label }: { done: number; of: number; label: string }) {
  const r = 64;
  const c = 2 * Math.PI * r;
  const part = of ? Math.min(1, done / of) : 0;
  return (
    <div className="gv-ring" role="img" aria-label={`${done} of ${of} ${label}`}>
      <svg width="148" height="148" viewBox="0 0 148 148" aria-hidden>
        <circle cx="74" cy="74" r={r} fill="none" stroke="var(--separator)" strokeWidth="10" />
        {part > 0 && <circle cx="74" cy="74" r={r} fill="none" stroke="var(--accent)" strokeWidth="10" strokeLinecap="round" strokeDasharray={`${c * part} ${c}`} transform="rotate(-90 74 74)" />}
      </svg>
      <div className="in">
        <b>
          {done} of {of}
        </b>
        <small>{label}</small>
      </div>
    </div>
  );
}

export function Points({ items }: { items: { icon: Parameters<typeof Icon>[0]["name"]; tone?: "accent" | "danger"; text: string }[] }) {
  return (
    <div className="gv-points">
      {items.map((p) => (
        <div key={p.text}>
          <span className={`ic${p.tone ? ` ${p.tone}` : ""}`} aria-hidden>
            <Icon name={p.icon} size={24} />
          </span>
          {p.text}
        </div>
      ))}
    </div>
  );
}

/**
 * Before creating or joining a group vault: the person's backup has to be good, because the whole group
 * relies on their key. A passkey is checked by itself; with a recovery phrase they confirm they have it,
 * then confirm again knowing what's at stake for the others.
 */
export function BackupGate({ title, onOk, onBack }: { title: string; onOk: () => void; onBack: () => void }) {
  const open = useWallet((s) => s.open);
  const [stage, setStage] = useState<"checking" | "ok" | "phrase" | "warn" | "failed">("checking");
  const [why, setWhy] = useState("");
  const [sure, setSure] = useState(false);
  const [busy, run] = useBusy();

  const check = () =>
    run(async () => {
      setStage("checking");
      try {
        const a = await api();
        const status = await a.backupStatus();
        if (!status.passkey) return setStage("phrase");
        const t = await a.testBackup("passkey");
        if (t.seedMatches) return setStage("ok");
        setWhy(t.message || "The passkey didn't open this wallet's backup.");
        setStage("failed");
      } catch (e) {
        setWhy(errorText(e));
        setStage("failed");
      }
    });
  // Once, when the screen opens.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => {
    void check();
  }, []);

  const back = (
    <button className="text-button" onClick={stage === "warn" ? () => setStage("phrase") : onBack}>
      Back
    </button>
  );
  let body: ReactNode;
  if (stage === "checking") {
    body = (
      <>
        <div className="gv-hero accent" aria-hidden>
          <Icon name="shield" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Checking your backup</h2>
        <p className="gv-sub gv-center">Your passkey may ask for you.</p>
      </>
    );
  } else if (stage === "ok") {
    body = (
      <>
        <div className="gv-hero" aria-hidden>
          <Icon name="check" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Backup checked</h2>
        <p className="gv-sub gv-center">Your passkey backup works.</p>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={onOk}>
            Continue
          </button>
        </div>
      </>
    );
  } else if (stage === "failed") {
    body = (
      <>
        <div className="gv-hero warn" aria-hidden>
          <Icon name="warn" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Couldn't check it</h2>
        <p className="gv-sub gv-center">{why}</p>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy} onClick={check}>
            Try again
          </button>
          <button className="btn block" onClick={() => setStage("phrase")}>
            I have my recovery phrase
          </button>
        </div>
      </>
    );
  } else if (stage === "phrase") {
    body = (
      <>
        <h2 className="fr-heading">Got your 12 words?</h2>
        <p className="gv-sub">Your key in this vault comes from them.</p>
        <div className="gv-words" aria-hidden>
          {Array.from({ length: 12 }, (_, i) => (
            <span key={i}>{i + 1}</span>
          ))}
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={() => setStage("warn")}>
            Yes, written down and safe
          </button>
          <button className="btn block" onClick={() => open({ name: "settings", page: "backup" })}>
            Show me my words
          </button>
        </div>
      </>
    );
  } else {
    body = (
      <>
        <div className="gv-hero warn" aria-hidden>
          <Icon name="warn" size={40} />
        </div>
        <h2 className="fr-heading gv-center">The group counts on it</h2>
        <Points
          items={[
            { icon: "phone", text: "Phone lost or broken" },
            { icon: "key", tone: "accent", text: "No words, no key" },
            { icon: "people", tone: "danger", text: "The whole group is a signer short" },
          ]}
        />
        <label className="gv-tick">
          <input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />
          <span>My words are written down and stored safely.</span>
        </label>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={!sure} onClick={onOk}>
            I understand, continue
          </button>
        </div>
      </>
    );
  }
  return (
    <Sheet
      title={title}
      left={back}
      right={
        // "Done" here read as the way forward and threw the step away.
        <button className="text-button" onClick={() => useWallet.getState().close()}>
          Cancel
        </button>
      }
    >
      <div className="gv">{body}</div>
    </Sheet>
  );
}
