import { api } from "../api";
import type { EcashMint } from "../api/types";
import { formatSats } from "../format";
import { setEcash, useEcashOff } from "../state/ecash";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { SelectRow, useBusy } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

function hostOf(url: string): string {
  return url.replace(/^\w+:\/\//, "").replace(/\/.*$/, "");
}

/** Settings → Ecash: the switch, your mints, and which one private payments use. */
export function EcashSetting() {
  const off = useEcashOff();
  const mints = useWallet((s) => s.ecashMints);
  const contact = useWallet((s) => s.ecashContact);
  const privacy = useWallet((s) => s.synced.privacy);
  const { open, notify, refresh } = useWallet();
  const [busy, run] = useBusy();
  const paused = privacy.pausedMints ?? [];
  const held = mints.reduce((s, m) => s + m.balanceSat, 0);
  const active = mints.filter((m) => m.active);
  const hub = active.find((m) => m.id === privacy.hub) ?? active[0];

  const toggleAll = (on: boolean) =>
    run(async () => {
      if (!on) {
        const kept = held > 0 ? ` Your ${formatSats(held)} sats stay at ${mints.filter((m) => m.balanceSat > 0).length > 1 ? "your mints" : "the mint"} and are back when you turn it on.` : "";
        if (!(await confirmDialog(`Turn ecash off on all your devices? Ecash accounts and the Private option for Lightning go out of sight, and the wallet stops contacting your mints.${kept}`, { ok: "Turn off" }))) return;
      }
      await setEcash({ ecashOff: !on });
      notify("ok", on ? "Ecash is on" : "Ecash is off");
    });

  const toggleMint = (m: EcashMint, on: boolean) =>
    run(async () => {
      const next = on ? paused.filter((id) => id !== m.id) : [...paused.filter((id) => id !== m.id), m.id];
      // Ids of mints that are gone don't linger.
      await setEcash({ pausedMints: next.filter((id) => mints.some((x) => x.id === id)) });
      notify("ok", on ? `${m.name} is back on` : `${m.name} is paused. The wallet won't contact it until you switch it on.`);
    });

  const remove = (m: EcashMint) =>
    run(async () => {
      if (!(await confirmDialog(`Remove ${m.name}? It's empty. You can add this mint again any time.`, { ok: "Remove", danger: true }))) return;
      await (await api()).removeAccount(m.id);
      if (paused.includes(m.id)) await setEcash({ pausedMints: paused.filter((id) => id !== m.id) });
      else await refresh();
      notify("ok", `Removed ${m.name}`);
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
          <p className="group-label">Mints</p>
          <div className="group">
            {mints.map((m) => {
              const down = m.active && !!contact[m.id]?.error;
              const line = (
                <span className="grow gift-lines">
                  <span className="row-title">{m.name}</span>
                  <span className="row-sub">
                    <span style={down ? { color: "var(--red)" } : undefined}>{!m.active ? "Paused" : down ? "Can't be reached from here" : hostOf(m.mintUrl)}</span>
                    {m.balanceSat > 0 || m.active ? ` · ${formatSats(m.balanceSat)} sats` : ""}
                  </span>
                </span>
              );
              return (
                <div className="cell" key={m.id}>
                  {m.active ? (
                    <button className="grow mint-open" onClick={() => open({ name: "account", id: m.id })} aria-label={`Open ${m.name}`}>
                      {line}
                    </button>
                  ) : (
                    line
                  )}
                  {!m.active && m.balanceSat === 0 && (
                    <button className="text-button" style={{ color: "var(--red)" }} disabled={busy} onClick={() => remove(m)}>
                      Remove
                    </button>
                  )}
                  <input type="checkbox" role="switch" aria-label={`Use ${m.name}`} checked={m.active} disabled={busy} onChange={(e) => toggleMint(m, e.target.checked)} style={SWITCH} />
                </div>
              );
            })}
            <button className="cell" onClick={() => open({ name: "add-account", kind: "ecash" })}>
              <span className="grow" style={{ color: "var(--accent)" }}>
                Add a mint
              </span>
              <Icon name="plus" size={16} />
            </button>
          </div>
          <p className="group-note">
            {mints.length
              ? "Pause a mint that's giving trouble: its account goes out of sight and the wallet stops contacting it, on every linked device. Its sats stay with the mint. An empty mint can be removed."
              : "Add a mint to hold ecash and to make private Lightning payments."}
          </p>

          {active.length > 1 && hub && (
            <>
              <p className="group-label">Private Lightning</p>
              <div className="group">
                <SelectRow label="Goes through" value={hub.id} onChange={(id) => void setEcash({ hub: id })} options={active.map((m) => ({ value: m.id, label: m.name, detail: hostOf(m.mintUrl) }))} />
              </div>
            </>
          )}
        </>
      )}
    </>
  );
}
