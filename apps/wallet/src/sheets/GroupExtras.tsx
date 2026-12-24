import { useEffect, useState, type ReactNode } from "react";
import { api } from "../api";
import type { GroupView, VaultDetails } from "../api/types";
import { Icon } from "../components/Icon";
import { QR, Sheet, useBusy } from "../components/ui";
import { errorText } from "../format";
import { deviceFor } from "../hw/devices";
import { SignerUnlockSheet, UnlockSignerButton } from "../hw/SignerUnlock";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { Points, useError } from "./GroupParts";
import { VaultQR } from "./VaultPanel";

const spaced = (addr: string) => addr.replace(/(.{4})/g, "$1 ").trim();

function Steps({ at }: { at: 1 | 2 }) {
  const names = ["Get its key", "Introduce the vault", "Check an address"];
  return (
    <div className="gv-steps" aria-label={`Step ${at + 1} of 3: ${names[at]}`}>
      {names.map((n, i) => (
        <span key={n} style={{ display: "contents" }}>
          {i > 0 && <span className="bar" aria-hidden />}
          <span className={`dot${i < at ? " done" : i === at ? " on" : ""}`} aria-hidden>
            {i < at ? <Icon name="check" size={15} stroke={3} /> : i + 1}
          </span>
          {i === at && <span>{n}</span>}
        </span>
      ))}
    </div>
  );
}

/** What each hardware wallet needs before it can check this vault's addresses and payments itself. */
function plan(device: string, timed: boolean) {
  const d = deviceFor(device);
  if (d.id === "sessions-signer" && timed) {
    return {
      how: "QR code",
      steps: [
        "Open your signer's wallet. If it's locked, tap Unlock signer below.",
        "On the signer's home screen, press Scan.",
        "Scan the QR this phone shows next.",
        "Check the rules and keys it shows, then compare the first address with this phone's.",
      ],
      button: "Show the vault QR",
      foot: "At the end, choose Save to device so the signer remembers the vault.",
      kind: "qr" as const,
    };
  }
  if (d.connect === "jade") {
    return {
      how: "Bluetooth or cable",
      steps: ["Turn on your Jade and unlock it.", "Tap Register on my Jade below.", "On Jade, step through each key and confirm it.", "Press the tick to save the vault."],
      button: "Register on my Jade",
      foot: "Jade asks you to confirm this vault once.",
      kind: "direct" as const,
    };
  }
  if (d.connect === "bitbox") {
    return {
      how: "USB cable",
      steps: ["Plug in your BitBox02 and unlock it.", "Tap Register on my BitBox02 below.", "On the BitBox02, check the vault's name.", "Confirm each key it shows, one at a time."],
      button: "Register on my BitBox02",
      foot: "Once done, it shows the vault's name every time you sign.",
      kind: "direct" as const,
    };
  }
  if (d.connect === "ledger") {
    return {
      how: "USB or Bluetooth",
      steps: ["Plug in your Ledger, or turn on its Bluetooth, and unlock it.", "Tap Register on my Ledger below.", "On the Ledger, check the vault's name, then each key it shows.", "Approve to save the vault."],
      button: "Register on my Ledger",
      foot: "Done once per phone or computer you sign from.",
      kind: "direct" as const,
    };
  }
  if (d.id === "passport-prime") {
    return {
      how: "QR code",
      steps: ["On Prime, open Bitcoin Wallet.", "Tap ⋯ at the top right, then Import Multisig.", "Scan the QR this phone shows next.", "Check the details on Prime and name it."],
      button: "Show the vault QR",
      foot: "The vault then appears on Prime's Accounts page.",
      kind: "qr" as const,
    };
  }
  if (d.connect === "trezor") {
    return {
      kind: "none" as const,
      why: "A Trezor doesn't store vaults, so this key doesn't need or support registration.",
      instead: "The wallet tells your Trezor about the vault each time. Before you receive, check the address on its screen.",
    };
  }
  if (d.id === "seedsigner") {
    return {
      kind: "none" as const,
      why: "SeedSigner keeps nothing when it powers off, so this key doesn't support registration.",
      instead: "To check an address, load your seed on SeedSigner, then scan the vault's QR from Vault options › Export.",
    };
  }
  return {
    kind: "none" as const,
    why: `There's nothing to set up for ${device} here.`,
    instead: "If it asks about the vault, give it the vault file from Vault options › Export.",
  };
}

/**
 * "Introduce the vault" to our hardware wallet: device by device, in plain steps. Devices that keep nothing
 * (Trezor, SeedSigner) are told so. Then one address is checked on the device's own screen.
 */
export function GroupHardwareSheet({ account, device }: { account: string; device: string }) {
  const { open } = useWallet();
  const d = deviceFor(device);
  // An inheritance vault (known at once, from the vaults already loaded).
  const timed = useWallet((s) => s.inherit.some((r) => r.account === account));
  const p = plan(device, timed);
  // A Sessions Signer shows the vault's first address itself, straight after scanning the QR.
  const comparesOnScan = d.id === "sessions-signer" && timed;
  const [stage, setStage] = useState<"intro" | "qr" | "check">("intro");
  const [details, setDetails] = useState<VaultDetails | null>(null);
  const [shown, setShown] = useState(false);
  const [unlocking, setUnlocking] = useState(false);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const back = () => open({ name: "account", id: account });
  /** The device now knows the vault: the "finish set-up" note on an inheritance vault goes. */
  const known = async () => {
    try {
      await (await api()).inheritDeviceShown(account);
    } catch {
      // Only a reminder depends on it.
    }
    void useWallet.getState().refresh();
  };
  const matches = () => run(async () => (await known(), back()));
  const differs = () => setError("Don't use this vault yet. Ask the others to check theirs, and compare the vault code under Verify in person.");

  useEffect(() => {
    void api()
      .then((a) => a.vaultDetails(account))
      .then(setDetails)
      .catch(() => {});
  }, [account]);

  const register = () =>
    run(async () => {
      setError(null);
      if (p.kind === "qr") return setStage("qr");
      try {
        const a = await api();
        await (d.connect === "bitbox" ? a.bitboxRegisterMultisig(account) : d.connect === "ledger" ? a.ledgerRegisterMultisig(account) : a.jadeRegisterMultisig(account));
        setStage("check");
        await known();
      } catch (e) {
        setError(errorText(e));
      }
    });

  /** Have the device show the vault's first address on its own screen (checked against ours). */
  const show = () =>
    run(async () => {
      setError(null);
      try {
        const a = await api();
        if (d.connect === "bitbox") await a.bitboxShowMultisigAddress(account, 0);
        else if (d.connect === "jade") await a.jadeShowMultisigAddress(account, 0);
        else if (d.connect === "ledger") await a.ledgerShowMultisigAddress(account, 0);
        else {
          const { trezorShowMultisigAddress } = await import("../hw/trezor");
          await trezorShowMultisigAddress(account, 0);
        }
        setShown(true);
      } catch (e) {
        setError(errorText(e));
      }
    });

  const tags = (how: string) => (
    <div className="gv-tags">
      <span className="gv-tag accent">{device}</span>
      <span className="gv-tag">{how}</span>
    </div>
  );
  const left = (
    <button className="text-button" onClick={stage === "intro" ? back : () => setStage("intro")}>
      Back
    </button>
  );
  const direct = d.connect === "bitbox" || d.connect === "jade" || d.connect === "trezor" || d.connect === "ledger";

  if (unlocking) return <SignerUnlockSheet onBack={() => setUnlocking(false)} />;

  let body: ReactNode;
  if (stage === "check") {
    body = (
      <>
        <Steps at={2} />
        {tags(direct ? "On its screen" : "By QR code")}
        <h2 className="fr-heading">Same on both?</h2>
        <p className="gv-sub">{direct ? `Have your ${device} show the vault's first address. It should match this one.` : `On your ${device}, verify this address. It should say it belongs to the vault.`}</p>
        <div className="gv-panel">
          <span className="cap">First address</span>
          <span className="addr">{details ? spaced(details.firstAddress) : "…"}</span>
        </div>
        {!direct && details && (
          <div style={{ marginTop: 16 }}>
            <QR value={details.firstAddress} />
          </div>
        )}
        <div className="gv-fill" />
        <div className="gv-foot">
          {direct && !shown ? (
            <button className="btn primary block" disabled={busy} onClick={show}>
              {busy ? `Look at your ${device}…` : `Show it on my ${device}`}
            </button>
          ) : (
            <button className="btn primary block" disabled={busy} onClick={matches}>
              <Icon name="check" size={20} /> It matches
            </button>
          )}
          {(shown || !direct) && (
            <button className="btn block gv-danger" onClick={differs}>
              It's different
            </button>
          )}
        </div>
      </>
    );
  } else if (stage === "qr") {
    body = (
      <>
        <Steps at={1} />
        {tags("QR code")}
        <h2 className="fr-heading">{comparesOnScan ? "Show your signer" : `Scan with ${device}`}</h2>
        {comparesOnScan && <p className="gv-sub">On your Sessions Signer's home screen, choose Scan and scan this.</p>}
        {details && <VaultQR details={details} account={account} bare={comparesOnScan} initial={d.id === "seedsigner" ? "output" : "file"} />}
        {comparesOnScan && (
          <div className="gv-panel" style={{ marginTop: 12 }}>
            <span className="cap">First address (the signer's step 4)</span>
            <span className="addr">{details ? spaced(details.firstAddress) : "…"}</span>
          </div>
        )}
        <div className="gv-fill" />
        <div className="gv-foot">
          {comparesOnScan ? (
            <>
              <button className="btn primary block" disabled={busy || !details} onClick={matches}>
                <Icon name="check" size={20} /> It matches
              </button>
              <button className="btn block gv-danger" onClick={differs}>
                It's different
              </button>
            </>
          ) : (
            <button className="btn primary block" onClick={() => setStage("check")}>
              It's on my {device}
            </button>
          )}
        </div>
      </>
    );
  } else if (p.kind === "none") {
    body = (
      <>
        <Steps at={1} />
        {tags("No registration")}
        <div className="gv-hero" aria-hidden>
          <Icon name="check" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Nothing to register</h2>
        <p className="gv-sub gv-center">{p.why}</p>
        <div className="gv-info">
          <span className="gv-row" style={{ padding: 0, minHeight: 0, width: "auto" }}>
            <span className="ic" aria-hidden>
              <Icon name="eye" size={18} />
            </span>
          </span>
          <span>{p.instead}</span>
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={() => (d.connect === "trezor" ? setStage("check") : d.id === "seedsigner" ? setStage("qr") : back())}>
            {d.connect === "trezor" ? "Check an address now" : d.id === "seedsigner" ? "Show the vault QR" : "Done"}
          </button>
        </div>
      </>
    );
  } else {
    body = (
      <>
        <Steps at={1} />
        {tags(p.how)}
        <h2 className="fr-heading">Introduce the vault</h2>
        <p className="gv-sub">So your {device} knows the vault it belongs to.</p>
        <ol className="gv-list">
          {p.steps.map((t, i) => (
            <li key={t}>
              <span className="n" aria-hidden>
                {i + 1}
              </span>
              <span>{t}</span>
            </li>
          ))}
        </ol>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy} onClick={register}>
            {p.kind === "qr" && <Icon name="scan" size={20} />} {busy ? `Confirm on your ${device}…` : p.button}
          </button>
          {d.id === "sessions-signer" && <UnlockSignerButton onClick={() => setUnlocking(true)} />}
          <p className="gv-foot-note">{p.foot}</p>
        </div>
      </>
    );
  }
  return (
    <Sheet title="Hardware wallet" left={left}>
      <div className="gv">
        {body}
        {errorLine}
      </div>
    </Sheet>
  );
}

/** Optional: read the vault's code to each other, and see its first address. */
export function GroupVerifySheet({ groupId }: { groupId: string }) {
  const { open, close } = useWallet();
  const [view, setView] = useState<GroupView | null>(null);
  const [setError, errorLine] = useError();
  useEffect(() => {
    void api()
      .then((a) => a.groupView(groupId))
      .then(setView)
      .catch((e) => setError(errorText(e)));
  }, [groupId, setError]);
  const done = () => (view?.vault.account ? open({ name: "account", id: view.vault.account }) : close());
  const code = view?.shortCode;
  return (
    <Sheet
      title="Verify in person"
      left={
        <button className="text-button" onClick={done}>
          Back
        </button>
      }
    >
      <div className="gv">
        <h2 className="fr-heading">Read it out</h2>
        <p className="gv-sub">Everyone should see the same code.</p>
        <div className="gv-panel">
          <span className="cap" style={{ textAlign: "center" }}>
            Vault code
          </span>
          <span className="code">{code ? code.split(" ").reduce<ReactNode[]>((out, part, i) => [...out, i === 2 ? <br key="br" /> : i ? " " : "", part], []) : "…"}</span>
        </div>
        {view?.setup?.firstAddress && (
          <div className="gv-panel" style={{ marginTop: 12 }}>
            <span className="cap">First address</span>
            <span className="addr" style={{ fontSize: 14 }}>
              {spaced(view.setup.firstAddress)}
            </span>
          </div>
        )}
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={done}>
            All good
          </button>
        </div>
      </div>
    </Sheet>
  );
}

/** Leaving a finished vault, said honestly: it comes off this phone, but the key is still part of the vault. */
export function GroupLeaveSheet({ account }: { account: string }) {
  const { open, close, refresh, notify, accounts } = useWallet();
  const a = accounts.find((x) => x.id === account);
  const [sure, setSure] = useState(false);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const name = a?.name ?? "this vault";
  const stay = () => open({ name: "account", id: account });
  const leave = () =>
    run(async () => {
      setError(null);
      try {
        await (await api()).groupLeave(account);
        await refresh();
        void useGroups.getState().load();
        notify("ok", `Left ${name}`);
        close();
      } catch (e) {
        setError(errorText(e));
      }
    });
  return (
    <Sheet
      title="Leave vault"
      left={
        <button className="text-button" onClick={stay}>
          Back
        </button>
      }
    >
      <div className="gv">
        <div className="gv-hero danger" aria-hidden>
          <Icon name="external" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Leave {name}?</h2>
        <Points
          items={[
            { icon: "phone", text: "It comes off this phone" },
            { icon: "key", tone: "accent", text: "Your key stays part of the vault" },
            { icon: "people", tone: "danger", text: "Lose your backup and the group is a signer short" },
          ]}
        />
        <label className="gv-tick">
          <input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />
          <span>My backup is safe. I can still sign if the group needs me.</span>
        </label>
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" onClick={stay}>
            Stay in the vault
          </button>
          <button className="btn block gv-danger" disabled={busy || !sure} onClick={leave}>
            {busy ? "Leaving…" : "Leave vault"}
          </button>
        </div>
      </div>
    </Sheet>
  );
}
