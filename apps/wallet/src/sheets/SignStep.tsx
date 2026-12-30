import { useState } from "react";
import { LedgerProgress, useLedgerProgress } from "../hw/LedgerProgress";
import { api } from "../api";
import type { Execution, FeePriority } from "../api/types";
import { AnimatedPsbtQR } from "../components/AnimatedQR";
import { Icon } from "../components/Icon";
import { SuccessCheck } from "../components/SuccessCheck";
import { ScanButton, type ScanResult } from "../components/Scanner";
import { CopyButton, Sheet, useBusy } from "../components/ui";
import { DeviceIcon, deviceFor } from "../hw/devices";
import { isMobile, trezorSign } from "../hw/trezor";
import { errorText } from "../format";
import { JadeQrUnlock } from "../hw/JadeUnlock";
import { SignerUnlockCode, isSessionsSigner, rememberSigner, signerFor } from "../hw/SignerUnlock";
import { BitboxProgress, useBitboxProgress } from "../hw/BitboxProgress";
import { JadeModeSwitch, JadeProgress, useJadeProgress, type JadeMode } from "../hw/JadeProgress";
import { useWallet } from "../state/store";
import { VaultSign } from "./VaultSign";
import { GroupPropose } from "./GroupSpendSheet";
import { useGroups } from "../state/groups";

/** A signed PSBT from whatever the device showed: UR, base64 or hex. */
async function signedFrom(r: ScanResult): Promise<string> {
  if (r.kind === "ur") {
    const { psbtFromUr } = await import("../hw/ur");
    const { Buffer } = await import("buffer");
    return psbtFromUr(r.type, Buffer.from(r.cbor));
  }
  return r.text.trim();
}

/** Hardware wallet / cosigner round-trip for a paused payment or move. */
export function SignStep({ paused, fee, onDone, extra = [] }: { paused: Execution; fee: FeePriority; onDone: () => void; /** Accounts the screen knows that the wallet's own list doesn't hold (a transfer across the private line). */ extra?: import("../api/types").AccountInfo[] }) {
  const { refresh, accounts: own } = useWallet();
  const accounts = [...own, ...extra];
  const [signed, setSigned] = useState("");
  // The signed transaction came from a scan (not typed into the paste box):
  // the QR has done its job, so a check and Send take its place.
  const [scanned, setScanned] = useState(false);
  const [showManual, setShowManual] = useState(false);
  const [unlock, setUnlock] = useState(false);
  // Sessions Signer: a wallet saved on it has to be unlocked before it can
  // sign, so its unlock code comes first (see hw/SignerUnlock).
  const [signerCode, setSignerCode] = useState(true);
  const [signer, setSigner] = useState<number | null>(null);
  const [talking, setTalking] = useState(false);
  const bitbox = useBitboxProgress(talking);
  const jade = useJadeProgress(talking);
  const [jadeMode, setJadeMode] = useState<JadeMode>("ble");
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const quote = paused.awaitingSignature;
  const quoteAccount = accounts.find((a) => a.id === quote?.account);
  const isBitbox = quoteAccount?.custody.type === "hardware" && deviceFor(quoteAccount.custody.device).connect === "bitbox";
  const isLedger = quoteAccount?.custody.type === "hardware" && deviceFor(quoteAccount.custody.device).connect === "ledger";
  const ledger = useLedgerProgress(talking && isLedger);
  const ns = quote?.needsSignature;
  const inGroup = useGroups((g) => !!quote && g.summary.vaults.some((v) => v.account === quote.account));
  if (quote && ns && quoteAccount?.custody.type === "multisig") {
    // A group vault's payment goes to the group; a vault of our own collects its signatures here.
    return inGroup ? <GroupPropose account={quote.account} paused={paused} fee={fee} onDone={onDone} /> : <VaultSign account={quote.account} paused={paused} fee={fee} onDone={onDone} />;
  }
  if (!quote || !ns) return null;

  const account = accounts.find((a) => a.id === quote.account);
  const device = account?.custody.type === "hardware" ? account.custody.device : undefined;
  const def = device ? deviceFor(device) : undefined;
  const isTrezor = def?.connect === "trezor";
  const name = def && def.id !== "other" ? def.name : "your hardware wallet";

  const send = (psbt: string) =>
    run(async () => {
      setError(null);
      try {
        await (await api()).resume(paused, psbt.trim(), fee);
        await refresh();
        onDone();
      } catch (e) {
        setError(errorText(e));
      }
    });

  const signWithTrezor = () =>
    run(async () => {
      setError(null);
      try {
        const psbt = await trezorSign(ns.psbtBase64);
        await (await api()).resume(paused, psbt, fee);
        await refresh();
        onDone();
      } catch (e) {
        setError(errorText(e));
      }
    });

  const signDirect = (kind: "bitbox" | "jade" | "ledger") =>
    run(async () => {
      setError(null);
      setTalking(true);
      try {
        const a = await api();
        const psbt = kind === "bitbox" ? await a.bitboxSign(ns.psbtBase64) : kind === "ledger" ? await a.ledgerSign(ns.psbtBase64) : await a.jadeSign(ns.psbtBase64);
        await (await api()).resume(paused, psbt, fee);
        await refresh();
        onDone();
      } catch (e) {
        setError(errorText(e));
      } finally {
        setTalking(false);
      }
    });

  const more = ns.signaturesNeeded > 1 ? ` and ${ns.signaturesNeeded - 1} more cosigner${ns.signaturesNeeded > 2 ? "s" : ""}` : "";

  // The phone can't know whether the signer is already unlocked, so there is
  // one button: Continue. Accounts paired without saving skip this.
  const savedOn = account && isSessionsSigner(device) ? signerFor(account.id) : "none";
  if (account && savedOn !== "none" && signerCode) {
    const n = signer ?? savedOn;
    return (
      <Sheet title="Sign on your device">
        <div className="hw-hero" style={{ width: 64, height: 64, borderRadius: 18, marginBottom: 12 }}>
          <DeviceIcon device={device} size={38} />
        </div>
        <SignerUnlockCode
          signer={n}
          onSigner={(v) => {
            setSigner(v);
            rememberSigner(account.id, v);
          }}
          notice="If your signer is locked, press Unlock on it and scan this code."
        />
        <button className="btn primary block" style={{ marginTop: 14 }} onClick={() => setSignerCode(false)}>
          Continue
        </button>
      </Sheet>
    );
  }

  if (scanned && signed) {
    return (
      <Sheet title="Ready to send">
        <div style={{ display: "flex", justifyContent: "center", margin: "6px 0 14px" }}>
          <SuccessCheck size={88} />
        </div>
        <p style={{ textAlign: "center", margin: "0 0 4px", fontWeight: 700, fontSize: 18, color: "var(--green)" }}>Signature scanned</p>
        <p className="group-note" style={{ textAlign: "center", margin: "0 0 16px" }}>
          Signed on {name}. Press Send to finish.
        </p>
        <button className="btn primary block" disabled={busy} onClick={() => send(signed)}>
          {busy ? "Sending…" : "Send"}
        </button>
        {error && (
          <p className="field-error" role="alert" style={{ marginTop: 14 }}>
            <Icon name="warn" size={14} /> {error}
          </p>
        )}
        <p style={{ textAlign: "center", margin: "16px 0 0" }}>
          <button className="text-button" disabled={busy} onClick={() => (setScanned(false), setSigned(""), setError(null))}>
            Scan again
          </button>
        </p>
      </Sheet>
    );
  }

  return (
    <Sheet title="Sign on your device">
      {device && (
        <div className="hw-hero" style={{ width: 64, height: 64, borderRadius: 18, marginBottom: 12 }}>
          <DeviceIcon device={device} size={38} />
        </div>
      )}

      {isTrezor ? (
        <>
          <p className="notice">
            {isMobile()
              ? `This opens Trezor Suite. Check the amount and address on your ${name}, confirm, and you'll come back here to send.`
              : `Keep Trezor Suite open with your ${name} unlocked. Check the amount and address on the device's screen, then confirm.`}
          </p>
          <button className="btn primary block" disabled={busy} onClick={signWithTrezor}>
            {busy ? "Waiting for Trezor…" : "Sign with Trezor"}
          </button>
        </>
      ) : isLedger ? (
        <>
          <p className="notice">Plug in your {name}, or turn it on with Bluetooth and keep it close. Unlock it, then check the amount and address on its screen and sign.</p>
          <LedgerProgress step={ledger} signing />
          <button className="btn primary block" disabled={busy} onClick={() => signDirect("ledger")}>
            {busy ? "Waiting for Ledger…" : "Sign with Ledger"}
          </button>
        </>
      ) : isBitbox ? (
        <>
          <p className="notice">Plug in your {name}. You'll unlock it with your password, then check the amount and address on its screen and confirm.</p>
          <BitboxProgress step={bitbox} signing />
          <button className="btn primary block" disabled={busy} onClick={() => signDirect("bitbox")}>
            {busy ? "Waiting for BitBox02…" : "Sign with BitBox02"}
          </button>
        </>
      ) : def?.connect === "jade" && jadeMode === "ble" ? (
        <>
          <JadeModeSwitch value={jadeMode} onChange={(m) => (setJadeMode(m), setError(null))} />
          <p className="notice">Turn on Jade and choose Bluetooth. Enter your PIN on Jade if asked, then check the amount and address on its screen and confirm.</p>
          <JadeProgress state={jade} signing />
          <button className="btn primary block" disabled={busy} onClick={() => signDirect("jade")}>
            {busy ? "Waiting for Jade…" : "Sign with Jade"}
          </button>
        </>
      ) : def?.connect === "jade" && unlock ? (
        <>
          <JadeQrUnlock onDone={() => setUnlock(false)} />
          <p style={{ textAlign: "center", margin: "14px 0 0" }}>
            <button className="text-button" onClick={() => setUnlock(false)}>
              Back to signing
            </button>
          </p>
        </>
      ) : (
        <>
          {def?.connect === "jade" && <JadeModeSwitch value={jadeMode} onChange={(m) => (setJadeMode(m), setError(null))} />}
          {def?.connect === "jade" && (
            <p style={{ textAlign: "center", margin: "0 0 10px" }}>
              <button className="text-button" onClick={() => setUnlock(true)}>
                Jade locked? Unlock it with QR first
              </button>
            </p>
          )}
          {savedOn !== "none" && (
            <p style={{ textAlign: "center", margin: "0 0 10px" }}>
              <button className="text-button" onClick={() => setSignerCode(true)}>
                Signer locked? Back to the unlock code
              </button>
            </p>
          )}
          <p className="notice">
            {def?.id === "passport-prime" ? (
              "On Passport Prime, tap the QR icon at the bottom right and scan this. Check the amount and address, slide to sign, then scan the signed transaction it shows."
            ) : (
              <>
                Scan this with {name}
                {more}. Check the amount and address on its screen, then scan the signed transaction it shows.
              </>
            )}
          </p>
          <div className="qr-wrap">
            <AnimatedPsbtQR psbt={ns.psbtBase64} adjustable />
          </div>
          <ScanButton
            className="btn primary block"
            label="Scan signed transaction"
            title="Scan signed transaction"
            hint={`Scan the QR code ${name} shows after signing.`}
            onResult={(r) =>
              signedFrom(r)
                .then((p) => (setSigned(p), setScanned(true), setError(null)))
                .catch((e) => setError(errorText(e)))
            }
          />
        </>
      )}

      {error && (
        <p className="field-error" role="alert" style={{ marginTop: 14 }}>
          <Icon name="warn" size={14} /> {error}
        </p>
      )}

      <p style={{ textAlign: "center", margin: "16px 0 0" }}>
        <button className="text-button" onClick={() => setShowManual(!showManual)}>
          {showManual ? "Hide file and copy options" : "Use a PSBT file or copy-paste"}
        </button>
      </p>
      {showManual && (
        <>
          <div
            style={{
              display: "flex",
              justifyContent: "center",
              margin: "8px 0 18px",
            }}
          >
            <CopyButton text={ns.psbtBase64} label="Copy PSBT" />
          </div>
          <p className="group-label">Signed transaction</p>
          <div className="group">
            <label className="cell">
              <span className="visually-hidden">Signed PSBT</span>
              <textarea value={signed} onChange={(e) => setSigned(e.target.value)} placeholder="Paste the signed PSBT" spellCheck={false} />
            </label>
          </div>
          <button className="btn block" disabled={!signed.trim() || busy} onClick={() => send(signed)}>
            {busy ? "Sending…" : "Send"}
          </button>
        </>
      )}
    </Sheet>
  );
}
