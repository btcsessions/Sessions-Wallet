import { useCallback, useEffect, useState } from "react";
import { local } from "../clock";
import { PASSKEY_BACKUPS } from "../features";
import { api } from "../api";
import { isBackupTestError, type BackupStatus, type BackupTest, type BackupTestMethod } from "../api/types";
import { errorText } from "../format";
import { useWallet } from "../state/store";
import { Icon } from "./Icon";
import { FactRow, StatusCard } from "./settingsUi";

function ago(ts: number): string {
  const s = Math.max(0, Math.floor(Date.now() / 1000) - ts);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return local(new Date(ts * 1000)).toLocaleDateString();
}

/** Backup status, "back up now", and (Advanced) adding a passkey backup. */
export function BackupSection({ onStatus, onShowPhrase }: { onStatus?: (s: BackupStatus) => void; onShowPhrase?: () => void }) {
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  const notify = useWallet((s) => s.notify);
  const [status, setStatus] = useState<BackupStatus | null>(null);
  const [passkeys, setPasskeys] = useState(false);
  const [busy, setBusy] = useState<"now" | "passkey" | "replace" | "remove" | BackupTestMethod | null>(null);
  const [testing, setTesting] = useState(false);
  const [words, setWords] = useState("");
  const [result, setResult] = useState<BackupTest | null>(null);

  const update = useCallback(
    (s: BackupStatus) => {
      setStatus(s);
      onStatus?.(s);
    },
    [onStatus],
  );

  useEffect(() => {
    let off: (() => void) | undefined;
    let alive = true;
    void api().then(async (a) => {
      a.backupStatus().then((s) => alive && update(s)).catch(() => {});
      a.passkeySupported().then((v) => alive && setPasskeys(v)).catch(() => {});
      const f = await a.onBackupStatus((s) => alive && update(s));
      if (alive) off = f;
      else f();
    });
    return () => {
      alive = false;
      off?.();
    };
  }, [update]);

  const act = async (kind: "now" | "passkey") => {
    setBusy(kind);
    try {
      const a = await api();
      update(kind === "now" ? await a.backupNow() : await a.enablePasskeyBackup());
      notify("ok", kind === "now" ? "Backed up" : "Passkey backup added");
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(null);
    }
  };

  /** New passkey for a phrase wallet (e.g. moving from a manager that can't sign back in). */
  const swap = async (kind: "replace" | "remove") => {
    setBusy(kind);
    try {
      const a = await api();
      if (kind === "replace") {
        update(await a.enablePasskeyBackup());
        notify("ok", "New passkey saved. Test it to make sure it works.");
      } else {
        update(await a.disablePasskeyBackup());
        notify("ok", "Passkey backup removed, and its copy erased from the backup servers. Your recovery phrase still backs up this wallet.");
      }
    } catch (e) {
      if (!isBackupTestError(e, "cancelled") && !/cancel/i.test(errorText(e))) notify("error", errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const test = async (method: BackupTestMethod) => {
    setBusy(method);
    setResult(null);
    try {
      const r = await (await api()).testBackup(method, method === "phrase" ? words : undefined);
      setResult(r);
      if (method === "phrase") setWords("");
      update(await (await api()).backupStatus());
    } catch (e) {
      if (!isBackupTestError(e, "cancelled")) notify("error", errorText(e));
    } finally {
      setBusy(null);
    }
  };

  if (!status) return null;
  const methods = [status.passkey && "passkey", status.phrase && "recovery phrase"].filter(Boolean).join(" and ");
  return (
    <>
      {/* How the backup stands, and the one thing to do about it. */}
      {!status.phrase && status.seedOrigin === "phrase" ? (
        <StatusCard
          icon="warn"
          tone="warn"
          title="Recovery phrase not confirmed"
          sub={passkeys && PASSKEY_BACKUPS && !status.passkey ? "Write it down, or add a passkey backup" : "Write it down, then test it"}
          action={onShowPhrase ? { label: "Show", onClick: onShowPhrase, strong: true } : undefined}
        />
      ) : status.lastError ? (
        <StatusCard icon="warn" tone="bad" title="The last save didn't go through" sub="It retries on its own" />
      ) : (
        <StatusCard icon="check" tone="ok" title="Backed up" sub={status.lastTestedAt ? `Last tested ${ago(status.lastTestedAt)}` : "Not tested yet"} />
      )}
      <div className="group settings-menu">
        <FactRow
          icon="stack"
          tint="#1f8fd6"
          title="Accounts, labels and layout"
          bad={!!status.lastError}
          sub={`${status.pending ? "Saving…" : status.lastError ? "Not saved" : status.lastBackupAt ? `Saved ${ago(status.lastBackupAt)}` : "Not saved yet"} · ${status.relays.length} independent servers`}
        />
        <FactRow icon="key" tint="#c2410c" title="Backed up with" sub={methods ? methods[0].toUpperCase() + methods.slice(1) : "Nothing yet"} />
      </div>
      {!testing && (
        <div className="button-pair">
          <button className="btn" disabled={!!busy} onClick={() => void act("now")}>
            {busy === "now" ? "Backing up…" : "Back up now"}
          </button>
          <button className="btn" disabled={!!busy} onClick={() => (setTesting(true), setResult(null))}>
            Test my backup
          </button>
        </div>
      )}
      <p className="group-note" style={{ marginTop: 0 }}>
        {status.lastError
          ? `Last attempt failed: ${status.lastError}. It retries on its own.`
          : `Encrypted so only your ${methods || "phrase or passkey"} can open it. Saved automatically when anything changes.`}
      </p>
      <div style={{ display: "grid", gap: 10, marginBottom: 22 }}>
        {!testing ? null : (
          <div className="group" style={{ padding: 14, margin: 0 }}>
            <p style={{ margin: "0 0 10px", color: "var(--label-2)", fontSize: 15 }}>
              Checks that your backup would restore this wallet. Nothing is changed.
            </p>
            <div style={{ display: "grid", gap: 8 }}>
              {status.passkey && (
                <button className="btn primary block" disabled={!!busy} onClick={() => void test("passkey")}>
                  {busy === "passkey" ? "Choose your passkey…" : "Test with my passkey"}
                </button>
              )}
              {(advanced || status.seedOrigin === "phrase") && (
                <>
                  <textarea
                    value={words}
                    onChange={(e) => setWords(e.target.value)}
                    placeholder="Type your recovery phrase to check it"
                    spellCheck={false}
                    autoCapitalize="off"
                    autoCorrect="off"
                    style={{ minHeight: 80, borderRadius: 12, padding: 10, background: "var(--fill)", color: "var(--label)", border: 0, font: "inherit" }}
                  />
                  <button className="btn block" disabled={!!busy || words.trim().split(/\s+/).length < 12} onClick={() => void test("phrase")}>
                    {busy === "phrase" ? "Checking…" : "Test my recovery phrase"}
                  </button>
                </>
              )}
              <button className="btn block" disabled={!!busy} onClick={() => void test("state")}>
                {busy === "state" ? "Checking…" : "Check the backup servers"}
              </button>
              <button className="text-button" onClick={() => (setTesting(false), setResult(null), setWords(""))}>
                Done
              </button>
            </div>
            {result && (
              <p className={result.ok ? "notice ok" : "notice"} role="status" style={{ marginTop: 12, marginBottom: 0 }}>
                <Icon name={result.ok ? "check" : "warn"} size={16} /> {result.message}
              </p>
            )}
          </div>
        )}
        {advanced && passkeys && status.passkey && status.seedOrigin === "phrase" && (
          <div style={{ display: "grid", gridTemplateColumns: PASSKEY_BACKUPS ? "1fr 1fr" : "1fr", gap: 10 }}>
            {PASSKEY_BACKUPS && (
              <button className="btn" disabled={!!busy} onClick={() => void swap("replace")}>
                {busy === "replace" ? "Create it when asked…" : "Replace passkey"}
              </button>
            )}
            <button className="btn" disabled={!!busy} onClick={() => void swap("remove")}>
              {busy === "remove" ? "Removing…" : "Remove passkey"}
            </button>
          </div>
        )}
        {advanced && passkeys && PASSKEY_BACKUPS && !status.passkey && (
          <button className="btn block" disabled={!!busy} onClick={() => void act("passkey")}>
            {busy === "passkey" ? "Create your passkey when asked…" : "Add a passkey backup"}
          </button>
        )}
      </div>
    </>
  );
}
