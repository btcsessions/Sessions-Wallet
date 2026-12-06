import { formatSats } from "../format";
import { mintLabel, openMints, setEcash, useEcashOff, useEcashWallets } from "../state/ecash";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { SelectRow, useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** Settings → Ecash: the switch, your ecash wallets, and which one private payments use. Each wallet's mints are on its own Mints screen. */
export function EcashSetting() {
  const off = useEcashOff();
  const wallets = useEcashWallets();
  const contact = useWallet((s) => s.ecashContact);
  const privacy = useWallet((s) => s.synced.privacy);
  const { open, notify } = useWallet();
  const [busy, run] = useBusy();
  const held = wallets.reduce((s, w) => s + w.balanceSat, 0);
  const mintCount = wallets.reduce((n, w) => n + w.mints.length, 0);
  const active = wallets.filter((w) => w.active);
  const hub = active.find((w) => w.id === privacy.hub) ?? active[0];

  const toggleAll = (on: boolean) =>
    run(async () => {
      if (!on) {
        const kept = held > 0 ? ` Your ${formatSats(held)} sats stay at ${mintCount > 1 ? "your mints" : "the mint"} and are back when you turn it on.` : "";
        if (!(await confirmDialog(`Turn ecash off on all your devices? Ecash accounts and the Private option for Lightning go out of sight, and the wallet stops contacting your mints.${kept}`, { ok: "Turn off" }))) return;
      }
      await setEcash({ ecashOff: !on });
      notify("ok", on ? "Ecash is on" : "Ecash is off");
    });

  return (
    <>
      <div className="group">
        <label className="cell">
          <span className="grow gift-lines">
            <span className="row-title">Ecash</span>
            <span className="row-sub">{off ? "Off on all your devices" : "Ecash accounts and private Lightning"}</span>
          </span>
          <input type="checkbox" role="switch" aria-label="Ecash" checked={!off} disabled={busy} onChange={(e) => toggleAll(e.target.checked)} style={SWITCH} />
        </label>
      </div>
      <p className="group-note">
        {off
          ? held > 0
            ? `Nothing is contacting your mints. ${formatSats(held)} sats are still held there; turn ecash on to use them.`
            : "Nothing is contacting your mints. Turn it on to use ecash and private Lightning again."
          : "Ecash is private, instant sats held by a mint. Private Lightning payments pass through one too. Turning this off applies to every linked device."}
      </p>

      {!off && (
        <>
          <p className="group-label">{wallets.length > 1 ? "Ecash wallets" : "Ecash wallet"}</p>
          <div className="group">
            {wallets.map((w) => {
              const paused = w.mints.filter((m) => !m.active).length;
              const down = w.mints.some((m) => m.active && contact[m.id]?.error);
              const what = w.mints.length > 1 ? `${w.mints.length} mints` : mintLabel(w.mints[0]);
              return (
                <button className="cell" key={w.id} onClick={() => (w.active ? openMints(w.id) : void setEcash({ pausedMints: (privacy.pausedMints ?? []).filter((id) => !w.mints.some((m) => m.id === id)) }))} disabled={busy}>
                  <span className="grow gift-lines">
                    <span className="row-title">{w.name}</span>
                    <span className="row-sub">
                      {what}
                      {!w.active ? " · paused" : paused ? ` · ${paused} paused` : ""}
                      {down && <span style={{ color: "var(--red)" }}> · one can't be reached</span>}
                      {` · ${formatSats(w.balanceSat)} sats`}
                    </span>
                  </span>
                  {w.active ? <Icon name="chevron" size={16} /> : <span style={{ color: "var(--accent)" }}>Switch on</span>}
                </button>
              );
            })}
            <button className="cell" onClick={() => open({ name: "add-account", kind: "ecash" })}>
              <span className="grow" style={{ color: "var(--accent)" }}>
                {wallets.length ? "New ecash wallet" : "Add an ecash wallet"}
              </span>
              <Icon name="plus" size={16} />
            </button>
          </div>
          <p className="group-note">
            {wallets.length
              ? "Open a wallet to see its mints: add one, change the main one, pause one that's giving trouble, or remove it. A new wallet keeps a separate balance and its own card."
              : "An ecash wallet holds sats at a mint and makes private Lightning payments. It can use several mints as one balance."}
          </p>

          {active.length > 1 && hub && (
            <>
              <p className="group-label">Private Lightning</p>
              <div className="group">
                <SelectRow label="Goes through" value={hub.id} onChange={(id) => void setEcash({ hub: id })} options={active.map((w) => ({ value: w.id, label: w.name, detail: w.mints.length > 1 ? `${w.mints.length} mints` : mintLabel(w.mints[0]) }))} />
              </div>
            </>
          )}
        </>
      )}
    </>
  );
}
