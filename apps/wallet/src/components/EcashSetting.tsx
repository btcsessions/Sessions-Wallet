import { formatSats } from "../format";
import { mintLabel, openMints, setEcash, useEcashOff, useEcashWallets } from "../state/ecash";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { Row, SwitchCell } from "./settingsUi";
import { useBusy } from "./ui";

/** Settings → Ecash: the switch and your ecash wallets. Each wallet's mints are on its own Mints screen; which wallet private Lightning uses is on Settings → Privacy. */
export function EcashSetting() {
  const off = useEcashOff();
  const wallets = useEcashWallets();
  const contact = useWallet((s) => s.ecashContact);
  const privacy = useWallet((s) => s.synced.privacy);
  const { open, notify } = useWallet();
  const [busy, run] = useBusy();
  const held = wallets.reduce((s, w) => s + w.balanceSat, 0);
  const mintCount = wallets.reduce((n, w) => n + w.mints.length, 0);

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
        <SwitchCell title="Ecash" sub={off ? "Off on all your devices" : "Private, instant sats held by a mint"} checked={!off} disabled={busy} onChange={(on) => void toggleAll(on)} />
      </div>
      <p className="group-note">
        {off
          ? held > 0
            ? `Nothing is contacting your mints. ${formatSats(held)} sats are still held there; turn ecash on to use them.`
            : "Nothing is contacting your mints. Turn it on to use ecash and private Lightning again."
          : "Private Lightning payments pass through a mint too. Turning this off applies to every linked device."}
      </p>

      {!off && (
        <>
          <p className="group-label">{wallets.length > 1 ? "Ecash wallets" : "Ecash wallet"}</p>
          <div className="group settings-menu">
            {wallets.map((w) => {
              const paused = w.mints.filter((m) => !m.active).length;
              const down = w.mints.some((m) => m.active && contact[m.id]?.error);
              const what = w.mints.length > 1 ? `${w.mints.length} mints` : mintLabel(w.mints[0]);
              return (
                <Row
                  key={w.id}
                  icon="coins"
                  tint="#3fa8d4"
                  title={w.name}
                  sub={
                    <>
                      {what}
                      {!w.active ? " · paused" : paused ? ` · ${paused} paused` : ""}
                      {down && <span style={{ color: "var(--red)" }}> · one can't be reached</span>}
                      {` · ${formatSats(w.balanceSat)} sats`}
                    </>
                  }
                  value={w.active ? undefined : <span style={{ color: "var(--accent-ink, var(--accent))" }}>Switch on</span>}
                  end={w.active ? "chevron" : null}
                  disabled={busy}
                  onClick={() => (w.active ? openMints(w.id) : void setEcash({ pausedMints: (privacy.pausedMints ?? []).filter((id) => !w.mints.some((m) => m.id === id)) }))}
                />
              );
            })}
            <button className="cell" onClick={() => open({ name: "add-account", kind: "ecash" })}>
              <Icon name="plus" size={18} />
              <span className="grow">{wallets.length ? "New ecash wallet" : "Add an ecash wallet"}</span>
            </button>
          </div>
          <p className="group-note">
            {wallets.length
              ? "Open a wallet to see its mints: add one, change the main one, pause one that's giving trouble, or remove it. A new wallet keeps a separate balance and its own card."
              : "An ecash wallet holds sats at a mint and makes private Lightning payments. It can use several mints as one balance."}
          </p>
        </>
      )}
    </>
  );
}
