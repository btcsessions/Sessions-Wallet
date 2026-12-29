import { sweepOfferFor } from "../components/Sweep";
import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { ConnectInfo, DescriptorPreview, FoundAccount } from "../api/types";
import { Icon } from "../components/Icon";
import { ScanButton, type ScanResult } from "../components/Scanner";
import { SelectRow, Sheet, useBusy } from "../components/ui";
import { CompareRow } from "./HardwareCompareSheet";
import { DEVICES, DeviceIcon, jadeLiveHint, viaFor, type DeviceDef } from "../hw/devices";
import { LedgerProgress, useLedgerProgress } from "../hw/LedgerProgress";
import { isMobile, trezorDescriptor, trezorDescriptors, type TrezorScript } from "../hw/trezor";
import { errorText, formatSats } from "../format";
import { JadeQrUnlock } from "../hw/JadeUnlock";
import { SignerUnlockCode, isSessionsSigner, rememberSigner } from "../hw/SignerUnlock";
import { BitboxProgress, useBitboxProgress } from "../hw/BitboxProgress";
import { JadeModeSwitch, JadeProgress, useJadeProgress, type JadeMode } from "../hw/JadeProgress";
import { switchMode } from "../state/mode";
import { useWallet } from "../state/store";
import { walletHasCard } from "../modules/AccountModule";
import { rememberVaultKey, vaultKeyIn } from "../hw/signerKeys";

/** The vault key a Sessions Signer's pairing code also carries (its Dec 22, 2026 build onwards), if it does. */
async function vaultKeyOf(r: ScanResult): Promise<string | null> {
  if (r.kind === "text") return null;
  try {
    const { keysFromUr } = await import("../hw/ur");
    const { Buffer } = await import("buffer");
    return vaultKeyIn(keysFromUr(r.type, Buffer.from(r.cbor)));
  } catch {
    return null;
  }
}

/** Turn whatever the device showed into text the import understands. */
async function exportText(r: ScanResult): Promise<string> {
  if (r.kind === "text") return r.text;
  const { descriptorFromUr, textFromUr } = await import("../hw/ur");
  // Passport (Prime and Core) shows its export file as a "bytes" UR.
  if (r.type === "bytes") return textFromUr(r.type, r.cbor);
  const { Buffer } = await import("buffer");
  return descriptorFromUr(r.type, Buffer.from(r.cbor));
}

/** A device's short name for a sentence: "your Trezor", "This Ledger holds…". */
function shortName(d: DeviceDef): string {
  return isSessionsSigner(d.name) ? "signer" : d.name.split(" ")[0];
}

/**
 * Pick a device → connect or scan → name it and check the first address.
 *
 * `connect`: a watch-only account's id. The same steps then end differently
 * ("Connect to spend"): the wallet checks that the device holds that very
 * account and, on a tap, turns it into a hardware account in place.
 */
export function AddHardwareSheet({ thenSecure, start, connect }: { thenSecure?: string; start?: string; connect?: string } = {}) {
  const { addModule, refresh, notify, close: closeSheet, open } = useWallet();
  // Connect to spend: what to ask the device for, and what it turned out to hold.
  const [info, setInfo] = useState<ConnectInfo | null>(null);
  const [match, setMatch] = useState<"yes" | "no" | null>(null);
  const [turning, setTurning] = useState(false);
  // Added from an inheritance vault's "Secure funds": carry on to the move.
  const added = useRef<string | null>(null);
  // A Sessions Signer's pairing code also holds its vault key: kept for later vaults.
  const vaultKey = useRef<string | null>(null);
  const close = () => {
    if (connect) return open({ name: "account", id: connect });
    if (thenSecure) return open(added.current ? { name: "inherit-secure", account: thenSecure, to: added.current } : { name: "inherit-secure", account: thenSecure });
    // A hardware wallet was just added: offer to move the extra from Spending to it.
    const { accounts, synced, privateOpen } = useWallet.getState();
    if (added.current && !privateOpen && accounts.some((a) => a.id === added.current) && sweepOfferFor(accounts, synced.sweep)) return open({ name: "sweep-offer", to: added.current });
    closeSheet();
  };
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  // Arriving from a device's comparison page ("I have one: add it") starts on that device.
  const [device, setDevice] = useState<DeviceDef | null>(() => DEVICES.find((d) => d.id === start) ?? null);
  const [preview, setPreview] = useState<DescriptorPreview | null>(null);
  const [label, setLabel] = useState(() => DEVICES.find((d) => d.id === start)?.name ?? "");
  const [paste, setPaste] = useState("");
  const [showPaste, setShowPaste] = useState(false);
  const [script, setScript] = useState<TrezorScript>("wpkh");
  const [accountNo, setAccountNo] = useState("0");
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  // After adding a Trezor: its other used accounts (null = still looking).
  const [more, setMore] = useState<{
    name: string;
    found: FoundAccount[] | null;
  } | null>(null);
  const [adding, setAdding] = useState<number | null>(null);
  const [unlock, setUnlock] = useState(false);
  // Sessions Signer: the unlock code comes first. "saved": it was shown the
  // code (to save the wallet on its card, or to open one saved before).
  const isSigner = isSessionsSigner(device?.name);
  const [signerStep, setSignerStep] = useState<"code" | "scan">("code");
  const [signer, setSigner] = useState(0);
  const [saved, setSaved] = useState(true);
  const [talking, setTalking] = useState(false);
  const bitbox = useBitboxProgress(talking && device?.connect === "bitbox");
  const [jadeMode, setJadeMode] = useState<JadeMode>("ble");
  const jade = useJadeProgress(talking && device?.connect === "jade");
  const ledger = useLedgerProgress(talking && device?.connect === "ledger");
  // Devices we talk to directly (not by scanning QR codes).
  const direct = device?.connect === "trezor" || device?.connect === "bitbox" || device?.connect === "ledger" || (device?.connect === "jade" && jadeMode === "ble");

  useEffect(() => {
    if (!connect) return;
    let live = true;
    void api()
      .then((a) => a.connectInfo(connect))
      .then((i) => {
        if (!live) return;
        setInfo(i);
        if (i.script) setScript(i.script);
        if (i.account !== null && i.account < 10) setAccountNo(String(i.account));
      })
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [connect]);
  // The watch-only account this ends on: the one asked for, or (adding a
  // device the ordinary way) one the device turned out to be.
  const target = connect ? (info ? { id: connect, name: info.name } : null) : (preview?.watched ?? null);

  const inspect = async (text: string) => {
    setError(null);
    try {
      const a = await api();
      const p = await a.inspectDescriptor(text);
      // Connect to spend: is it that account? Nothing changes here.
      if (connect && device) setMatch((await a.connectCheck(connect, p.descriptor, device.name)) ? "yes" : "no");
      setPreview(p);
    } catch (e) {
      setError(errorText(e));
    }
  };

  /** "Turn on spending": the watched account becomes this device's, in place. */
  const turnOn = async () => {
    if (!device || !preview || !target || turning) return;
    setTurning(true);
    setError(null);
    try {
      const account = await (await api()).connectHardware(target.id, preview.descriptor, device.name);
      if (isSigner) rememberSigner(account.id, saved ? signer : "none");
      if (isSigner && vaultKey.current) rememberVaultKey(account.id, vaultKey.current);
      // The refresh moves its home card over to the device's kind.
      await refresh();
      notify("ok", `${account.name} can now spend`);
      open({ name: "account", id: account.id });
    } catch (e) {
      setError(errorText(e));
    } finally {
      setTurning(false);
    }
  };

  /** Descriptors for these account numbers from a connected device. */
  const descriptorsFrom = async (accounts: number[]): Promise<string[]> => {
    if (device?.connect === "bitbox") return (await api()).bitboxDescriptors(script, accounts);
    if (device?.connect === "ledger") return (await api()).ledgerDescriptors(script, accounts);
    if (device?.connect === "jade") return (await api()).jadeDescriptors(script, accounts);
    return trezorDescriptors(script, accounts);
  };

  const fromDevice = () =>
    run(async () => {
      setError(null);
      setTalking(true);
      try {
        const n = Number(accountNo);
        const [d] = device?.connect === "trezor" ? [await trezorDescriptor(script, false, n)] : await descriptorsFrom([n]);
        await inspect(d);
      } catch (e) {
        setError(errorText(e));
      } finally {
        setTalking(false);
      }
    });

  const add = () =>
    run(async () => {
      if (!device || !preview) return;
      const account = await (
        await api()
      ).addAccount({
        kind: "hardware",
        name: label.trim() || device.name,
        descriptor: preview.descriptor,
        device: device.name,
        private: useWallet.getState().privateOpen,
      });
      if (isSigner) rememberSigner(account.id, saved ? signer : "none");
      if (isSigner && vaultKey.current) rememberVaultKey(account.id, vaultKey.current);
      const { accounts: all, layout } = useWallet.getState();
      if (!walletHasCard([...all, account], layout, account)) await addModule({ id: `hardware:${account.id}`, size: "small" });
      await refresh();
      added.current = account.id;
      const staysOpen = direct && accountNo === "0" && !thenSecure;
      // When "Keep Spending light?" opens straight after, it says the wallet
      // was added itself; a toast on top of it covered its Turn on button.
      const now = useWallet.getState();
      const offerNext = !staysOpen && !thenSecure && !now.privateOpen && !!sweepOfferFor(now.accounts, now.synced.sweep);
      if (!offerNext) notify("ok", `Added ${account.name}`);
      if (staysOpen) void lookForMore(account.name);
      else close();
    });

  // A Trezor that's been used before may have accounts 2, 3… with coins in them.
  const lookForMore = async (name: string) => {
    setMore({ name, found: null });
    setTalking(true);
    try {
      const descs = await descriptorsFrom([1, 2, 3, 4, 5]);
      const found = (await (await api()).scanDescriptors(descs)).filter((f) => f.index > 0);
      if (!found.length) return close();
      setMore({ name, found });
    } catch {
      close();
    } finally {
      setTalking(false);
    }
  };

  const addMore = async (f: FoundAccount) => {
    if (!device || !more) return;
    setAdding(f.index);
    try {
      const inPrivate = useWallet.getState().privateOpen;
      if (!inPrivate && !useWallet.getState().layout?.advanced) await switchMode(true);
      const a = await (
        await api()
      ).addAccount({
        kind: "hardware",
        name: `${more.name} ${f.index + 1}`,
        descriptor: f.descriptor,
        device: device.name,
        private: inPrivate,
      });
      await refresh();
      notify("ok", `Added ${a.name}`);
      setMore((m) => (m && m.found ? { ...m, found: m.found.filter((x) => x.index !== f.index) } : m));
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setAdding(null);
    }
  };

  if (more) {
    return (
      <Sheet
        title="Other accounts"
        left={
          <button className="text-button" onClick={close}>
            Done
          </button>
        }
      >
        {!more.found ? (
          <>
            <BitboxProgress step={bitbox} />
            <JadeProgress state={jade} />
            <p className="empty">Checking your {device?.name} for other accounts with history…</p>
          </>
        ) : more.found.length === 0 ? (
          <p className="empty">All added.</p>
        ) : (
          <>
            <p className="group-note">This {device?.name} has other accounts that have been used. Add them to keep everything in one card.</p>
            <div className="group">
              {more.found.map((f) => (
                <div className="cell" key={f.index}>
                  <span className="grow">
                    <div>Account {f.index + 1}</div>
                    <div className="row-sub num">
                      {formatSats(f.balanceSat)} sats · {f.txCount} transaction
                      {f.txCount === 1 ? "" : "s"}
                    </div>
                  </span>
                  <button className="btn small primary" disabled={adding !== null} onClick={() => void addMore(f)}>
                    {adding === f.index ? "Adding…" : "Add"}
                  </button>
                </div>
              ))}
            </div>
            {!advanced && <p className="group-note">Adding a second account turns on Advanced mode.</p>}
          </>
        )}
      </Sheet>
    );
  }

  const back = (
    <button
      className="text-button"
      onClick={() => {
        if (preview) {
          setPreview(null);
          setMatch(null);
        } else if (isSigner && signerStep === "scan") {
          setSignerStep("code");
          setError(null);
        } else {
          setDevice(null);
          setError(null);
        }
      }}
    >
      Back
    </button>
  );

  const problem = error && (
    <p className="field-error" role="alert" style={{ marginTop: 14 }}>
      <Icon name="warn" size={14} /> {error}
    </p>
  );

  // Connect to spend, step 1: which device holds this account?
  if (connect && !device) {
    return (
      <Sheet
        title="Connect hardware"
        left={
          <button className="text-button" onClick={close}>
            Back
          </button>
        }
        right={<span />}
      >
        {info?.refused ? (
          <p className="notice">{info.refused}</p>
        ) : (
          <>
            <h2 className="cts-ask">
              Which device holds <strong>{info?.name ?? "this account"}</strong>?
            </h2>
            <div className="group">
              {DEVICES.map((d) => (
                <button
                  key={d.id}
                  className="cell"
                  disabled={!info}
                  onClick={() => {
                    setDevice(d);
                    setSignerStep("code");
                    setSaved(true);
                    setError(null);
                  }}
                >
                  <span className="cts-device">
                    <DeviceIcon device={d.name} size={30} />
                  </span>
                  <span className="grow">
                    <div>{d.name}</div>
                    <div className="row-sub">{viaFor(d)}</div>
                  </span>
                  <Icon name="chevron" size={16} />
                </button>
              ))}
            </div>
            <p className="group-note">The device has to hold this exact account. The wallet checks.</p>
          </>
        )}
        {problem}
      </Sheet>
    );
  }

  // The device answered, and it's about a watch-only account: a match
  // (asked for, or found while adding the device), or a different wallet.
  if (device && preview && (match === "no" || (target && (match === "yes" || !connect)))) {
    const short = shortName(device);
    if (match === "no") {
      return (
        <Sheet title={device.name} left={<span />} right={<span />}>
          <div className="cts-result">
            <span className="cts-mark warn">
              <Icon name="warn" size={30} />
            </span>
            <h2>This device holds a different wallet</h2>
            <p>
              Nothing was changed. <strong>{info?.name ?? "The account"}</strong> is still watch-only.
            </p>
          </div>
          <p className="group-label">Usual reasons</p>
          <div className="group">
            <div className="cell">The account is on another device</div>
            <div className="cell">The account uses a passphrase: enter the same one on your {short}</div>
            {info && (
              <div className="cell">
                It's a different account on the device: this one is {info.scriptType}
                {info.account !== null ? `, account ${info.account + 1}` : ""}
              </div>
            )}
          </div>
          <button
            className="btn primary block"
            style={{ marginTop: 16 }}
            onClick={() => {
              setPreview(null);
              setMatch(null);
            }}
          >
            Try again
          </button>
          <p style={{ textAlign: "center", margin: "12px 0 0" }}>
            <button
              className="text-button"
              onClick={() => {
                setPreview(null);
                setMatch(null);
                setDevice(null);
              }}
            >
              Pick another device
            </button>
          </p>
        </Sheet>
      );
    }
    if (target) {
      const found = !connect;
      return (
        <Sheet title={found ? "Add hardware wallet" : device.name} left={found ? back : <span />} right={<span />}>
          <div className="cts-result">
            <span className={`cts-mark ${found ? "info" : "ok"}`}>
              <Icon name={found ? "eye" : "check"} size={30} />
            </span>
            <h2>{found ? "You already watch this account" : "It's a match"}</h2>
            <p>
              {found ? (
                <>
                  Your {short}'s account is in your wallet as <strong>{target.name}</strong>, watch-only.
                </>
              ) : (
                <>
                  This {short} holds <strong>{target.name}</strong>.
                </>
              )}
            </p>
          </div>
          {found ? (
            <>
              <div className="cts-swap" aria-hidden>
                <span className="cts-chip">
                  <Icon name="eye" size={14} />
                  Watch-only
                </span>
                <Icon name="arrowRight" size={16} />
                <span className="cts-chip on">
                  <DeviceIcon device={device.name} size={16} />
                  {device.name}
                </span>
              </div>
              <p className="cts-lead">Turn it into a hardware account to send from it. Its history and labels stay.</p>
            </>
          ) : (
            <div className="group">
              <div className="cell cts-tick">
                <Icon name="check" size={16} />
                <span className="grow">Send and transfer from this account, signing on your {short}</span>
              </div>
              <div className="cell cts-tick">
                <Icon name="check" size={16} />
                <span className="grow">Its name, history and labels stay as they are</span>
              </div>
              <div className="cell cts-tick">
                <Icon name="check" size={16} />
                <span className="grow">Its badge changes from Watch-only to {device.name}</span>
              </div>
            </div>
          )}
          <button className="btn primary block" style={{ marginTop: 16 }} disabled={turning} onClick={() => void turnOn()}>
            {turning ? "Turning on…" : "Turn on spending"}
          </button>
          <p style={{ textAlign: "center", margin: "12px 0 0" }}>
            <button className="text-button" disabled={turning} onClick={found ? closeSheet : close}>
              {found ? "Leave it watch-only" : "Not now"}
            </button>
          </p>
          {problem}
        </Sheet>
      );
    }
  }

  // Step 1: which device?
  if (!device) {
    return (
      <Sheet
        title="Add hardware wallet"
        left={
          <button className="text-button" onClick={close}>
            Cancel
          </button>
        }
      >
        <p className="notice">Your keys stay on the device. This wallet only sees balances and prepares transactions for the device to sign.</p>
        <div className="device-grid">
          {DEVICES.map((d) => (
            <button
              key={d.id}
              className="device-card featured"
              onClick={() => {
                setDevice(d);
                setLabel(d.name);
                setSignerStep("code");
                setSaved(true);
              }}
            >
              <DeviceIcon device={d.name} size={40} />
              <strong>{d.name}</strong>
              <span>{viaFor(d)}</span>
            </button>
          ))}
        </div>
        <CompareRow from="add" thenSecure={thenSecure} />
      </Sheet>
    );
  }

  // Step 3: name it and check the address on the device.
  if (preview) {
    return (
      <Sheet
        title={device.name}
        left={back}
        right={
          <button className="text-button strong" disabled={busy} onClick={add}>
            Add
          </button>
        }
      >
        <div className="hw-hero">
          <DeviceIcon device={device.name} size={56} />
        </div>
        <p className="group-label">Label</p>
        <div className="group">
          <label className="cell">
            <span className="visually-hidden">Label</span>
            <input value={label} onChange={(e) => setLabel(e.target.value)} maxLength={32} placeholder={device.name} autoFocus />
          </label>
        </div>
        <div className="group">
          <div className="cell">
            <span className="grow">Device</span>
            <span className="value">{device.name}</span>
          </div>
          {isSigner && (
            <div className="cell">
              <span className="grow">Saved on the signer</span>
              <span className="value">{saved ? "Yes" : "No"}</span>
            </div>
          )}
          {advanced && (
            <>
              <div className="cell">
                <span className="grow">Fingerprint</span>
                <span className="value mono">{preview.fingerprint}</span>
              </div>
              <div className="cell">
                <span className="grow">Address type</span>
                <span className="value">{preview.scriptType}</span>
              </div>
            </>
          )}
        </div>
        <p className="group-label">First receive address</p>
        <div className="group">
          <div className="cell mono" style={{ wordBreak: "break-all", fontSize: 14 }}>
            {preview.firstAddress}
          </div>
        </div>
        <p className="group-note">Check this matches the first address your {isSigner ? "signer" : device.name} shows. If it doesn't, don't use this account.</p>
        <button className="btn primary block" disabled={busy} onClick={add}>
          {busy ? "Adding…" : `Add ${label.trim() || device.name}`}
        </button>
      </Sheet>
    );
  }

  // Connect to spend: a directly connected device is asked for the account's
  // own address type and number, so there's nothing to pick. Only when the
  // account doesn't say its number (watched without its key origin) is it asked.
  const lookingFor = connect && info && (
    <>
      <div className="group">
        <div className="cell">
          <span className="grow">Account</span>
          <span className="value">{info.name}</span>
        </div>
        <div className="cell">
          <span className="grow">Looking for</span>
          <span className="value">
            {info.scriptType}
            {info.account !== null ? `, account ${info.account + 1}` : ""}
          </span>
        </div>
      </div>
      {direct && info.account === null && info.script && (
        <div className="group">
          <SelectRow
            label="Its account on the device"
            value={accountNo}
            onChange={setAccountNo}
            options={Array.from({ length: 10 }, (_, i) => ({
              value: String(i),
              label: `Account ${i + 1}`,
            }))}
          />
        </div>
      )}
    </>
  );
  // The older address types aren't asked of a connected device here.
  const cantAsk = !!connect && !!info && direct && !info.script;

  // Address type and account number, for devices we talk to directly.
  const pickers = !connect && advanced && (
    <div className="group">
      <SelectRow
        label="Address type"
        value={script}
        onChange={(v) => setScript(v as TrezorScript)}
        options={[
          { value: "wpkh", label: "Native SegWit (bc1q)" },
          { value: "tr", label: "Taproot (bc1p)" },
        ]}
      />
      <SelectRow
        label="Account"
        value={accountNo}
        onChange={setAccountNo}
        options={Array.from({ length: 10 }, (_, i) => ({
          value: String(i),
          label: `Account ${i + 1}`,
        }))}
      />
    </div>
  );

  // Sessions Signer, step 2: show it the unlock code (it saves the wallet on
  // its card with it, or opens one saved earlier), then scan it like any other.
  if (isSigner && signerStep === "code") {
    return (
      <Sheet title={device.name} left={back} right={<span />}>
        <div className="hw-hero">
          <DeviceIcon device={device.name} size={56} />
        </div>
        <SignerUnlockCode signer={signer} onSigner={setSigner} notice="On your signer, choose Save to device and scan this unlock code." />
        <button
          className="btn primary block"
          style={{ marginTop: 14 }}
          onClick={() => {
            setSaved(true);
            setSignerStep("scan");
          }}
        >
          Next: scan your signer
        </button>
        <p className="group-note" style={{ marginTop: 12 }}>
          Already saved on this signer? Choose Unlock on it and scan the same code.
        </p>
        <p style={{ textAlign: "center", margin: "10px 0 0" }}>
          <button
            className="text-button"
            onClick={() => {
              setSaved(false);
              setSignerStep("scan");
            }}
          >
            Not saving to the signer? Skip
          </button>
        </p>
      </Sheet>
    );
  }

  if (cantAsk) {
    return (
      <Sheet title={device.name} left={back} right={<span />}>
        <div className="hw-hero">
          <DeviceIcon device={device.name} size={56} />
        </div>
        {lookingFor}
        <p className="notice">
          This account uses {info!.scriptType} addresses. The wallet can only ask a connected {shortName(device)} for Native SegWit or Taproot accounts, so this one can't be connected this way yet.
        </p>
        {device.connect === "jade" && (
          <button className="btn block" onClick={() => setJadeMode("qr")}>
            Use Jade's QR codes instead
          </button>
        )}
      </Sheet>
    );
  }

  // Step 2: connect or scan.
  return (
    <Sheet title={device.name} left={back} right={<span />}>
      <div className="hw-hero">
        <DeviceIcon device={device.name} size={56} />
      </div>
      {connect && <h2 className="cts-ask center">Connect your {shortName(device)}</h2>}
      {lookingFor}

      {device.connect === "trezor" ? (
        <>
          <p className="notice">
            {isMobile()
              ? "This opens the Trezor Suite app. Unlock your Trezor there and approve sharing the wallet, and you'll be brought back here."
              : "Open Trezor Suite on this computer and unlock your Trezor. Suite will ask you to allow Sessions Wallet."}
          </p>
          {pickers}
          <button className="btn primary block" disabled={busy} onClick={fromDevice}>
            {busy ? "Waiting for Trezor…" : "Connect Trezor"}
          </button>
          {isMobile() && <p className="group-note">Needs the Trezor Suite app, version 26.8 or later.</p>}
        </>
      ) : device.connect === "ledger" ? (
        <>
          <p className="notice">
            {isMobile()
              ? "Plug your Ledger into this phone (USB-C), or turn it on with Bluetooth enabled and keep it close. Unlock it with your PIN; the wallet opens the Bitcoin app for you."
              : "Plug your Ledger into this computer, or turn it on with Bluetooth enabled and keep it close. Unlock it with your PIN; the wallet opens the Bitcoin app for you."}
          </p>
          {pickers}
          <LedgerProgress step={ledger} />
          <button className="btn primary block" disabled={busy} onClick={fromDevice}>
            {busy ? "Waiting for Ledger…" : "Connect Ledger"}
          </button>
          <p className="group-note" style={{ marginTop: 12 }}>Needs the Bitcoin app (2.1 or newer), installed with Ledger Live. Close Ledger Live while you connect.</p>
        </>
      ) : device.connect === "bitbox" ? (
        <>
          <p className="notice">
            {isMobile()
              ? "Plug your BitBox02 into this phone (USB-C, or with an OTG adapter) and allow access when asked. You'll unlock it with your password on the device."
              : "Plug your BitBox02 into this computer. You'll unlock it with your password on the device."}
          </p>
          {pickers}
          <BitboxProgress step={bitbox} />
          <button className="btn primary block" disabled={busy} onClick={fromDevice}>
            {busy ? "Waiting for BitBox02…" : "Connect BitBox02"}
          </button>
        </>
      ) : (
        <>
          {device.connect === "jade" && <JadeModeSwitch value={jadeMode} onChange={(m) => (setJadeMode(m), setError(null))} />}
          {device.connect === "jade" && jadeMode === "ble" ? (
            <>
              <p className="notice">
                {jadeLiveHint()} {isMobile() ? "Allow Bluetooth access when asked." : ""} You'll enter your PIN on Jade; the app checks it with Jade's PIN server
                automatically.
              </p>
              {pickers}
              <JadeProgress state={jade} />
              <button className="btn primary block" disabled={busy} onClick={fromDevice}>
                {busy ? "Waiting for Jade…" : "Connect Jade"}
              </button>
            </>
          ) : device.connect === "jade" && unlock ? (
            <>
              <JadeQrUnlock onDone={() => setUnlock(false)} />
              <p style={{ textAlign: "center", margin: "14px 0 0" }}>
                <button className="text-button" onClick={() => setUnlock(false)}>
                  Back to export
                </button>
              </p>
            </>
          ) : (
            <>
              <p className="notice">{isSigner && saved ? `Your signer now shows "Saved to device". ${device.exportHint}` : device.exportHint}</p>
              <ScanButton
                className="btn primary block"
                label="Scan wallet QR"
                title={`Scan from ${device.name}`}
                hint="Hold steady. Animated codes fill in as you scan."
                onResult={(r) => {
                  if (isSigner) void vaultKeyOf(r).then((k) => (vaultKey.current = k));
                  return exportText(r)
                    .then(inspect)
                    .catch((e) => setError(errorText(e)));
                }}
              />
              {!showPaste ? (
                <p style={{ textAlign: "center", margin: "14px 0 0" }}>
                  <button className="text-button" onClick={() => setShowPaste(true)}>
                    Paste instead
                  </button>
                </p>
              ) : (
                <>
                  <p className="group-label" style={{ marginTop: 20 }}>
                    Wallet export
                  </p>
                  <div className="group">
                    <label className="cell">
                      <span className="visually-hidden">Descriptor or xpub</span>
                      <textarea
                        value={paste}
                        onChange={(e) => setPaste(e.target.value)}
                        placeholder="wpkh([fingerprint/84h/0h/0h]xpub…/<0;1>/*) or [fingerprint/84h/0h/0h]zpub…"
                        spellCheck={false}
                        autoCapitalize="off"
                        autoCorrect="off"
                      />
                    </label>
                  </div>
                  <button className="btn block" disabled={paste.trim().length < 20 || busy} onClick={() => run(() => inspect(paste))}>
                    Continue
                  </button>
                </>
              )}
              {device.connect === "jade" && (
                <p style={{ textAlign: "center", margin: "6px 0 0" }}>
                  <button className="text-button" onClick={() => setUnlock(true)}>
                    Jade locked? Unlock it with QR
                  </button>
                </p>
              )}
            </>
          )}
        </>
      )}
      {connect && <p className="group-note" style={{ marginTop: 12 }}>The wallet checks that it holds this account. Nothing is sent or signed in this step.</p>}
      {problem}
    </Sheet>
  );
}
