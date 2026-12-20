import { useState } from "react";
import { DeviceIcon } from "../hw/devices";
import { Sheet } from "./ui";
import type { AccountInfo } from "../api/types";
import { formatSats, held } from "../format";
import { useWallet } from "../state/store";
import type { SweepRule } from "../state/synced";
import { activeAccounts } from "../modules/AccountModule";
import { AccountPicker } from "./Dropdown";
import { Icon } from "./Icon";
import { OptionSwitch } from "./Options";

/** Sweeps smaller than this lose too much to the on-chain fee to be worth offering. */
export const MIN_SWEEP_SAT = 50_000;
/** Where a new rule starts: offer once Spending is over a million, leave half a million behind. */
export const SWEEP_OVER_SAT = 1_000_000;
export const SWEEP_KEEP_SAT = 500_000;

/** What's wrong with a rule's two amounts, or null. */
function amountsError(thresholdSat: number, keepSat: number): string | null {
  if (keepSat >= thresholdSat) return "Keep less than the limit, or there's nothing to move";
  if (thresholdSat - keepSat < MIN_SWEEP_SAT) return `Leave at least ${formatSats(MIN_SWEEP_SAT)} sats between the two, so a move is worth its network fee`;
  return null;
}

/** Where excess can go: your on-chain accounts (cold storage first). */
export function sweepTargets(accounts: AccountInfo[]): AccountInfo[] {
  const rank = (a: AccountInfo) => (a.custody.type === "hardware" ? 0 : a.custody.type === "multisig" ? 1 : a.custody.type === "watchOnly" ? 2 : 3);
  return accounts.filter((a) => a.rail === "onchain").sort((a, b) => rank(a) - rank(b));
}

/** The amount to offer now, or null when there's nothing to offer. */
export function sweepDue(rule: SweepRule, from: AccountInfo | undefined, to: AccountInfo | undefined): number | null {
  if (!rule.enabled || !from || !to) return null;
  const balance = held(from);
  if (balance <= rule.thresholdSat) return null;
  // "Not now": quiet until the balance has grown another tenth of the limit.
  if (rule.snoozedAtSat !== undefined && balance < rule.snoozedAtSat + rule.thresholdSat / 10) return null;
  const excess = balance - rule.keepSat;
  return excess >= MIN_SWEEP_SAT ? excess : null;
}

function SatsField({ label, value, onChange }: { label: string; value: number; onChange: (v: number) => void }) {
  const [text, setText] = useState(value ? value.toLocaleString("en-US") : "");
  return (
    <label className="cell">
      <span className="grow">{label}</span>
      <input
        className="num"
        inputMode="numeric"
        value={text}
        onChange={(e) => {
          const digits = e.target.value.replace(/\D/g, "").slice(0, 10);
          setText(digits ? Number(digits).toLocaleString("en-US") : "");
          onChange(Number(digits || 0));
        }}
        style={{ textAlign: "right", maxWidth: 150 }}
      />
      <span className="value">sats</span>
    </label>
  );
}

/** Spending options: auto-sweep, with its settings showing only while it's on. */
export function SweepOption({ account }: { account: AccountInfo }) {
  const { accounts, layout, synced, setSynced } = useWallet();
  const targets = sweepTargets(activeAccounts(accounts, layout));
  const saved = synced.sweep.find((r) => r.from === account.id);
  const [rule, setRule] = useState<SweepRule>(saved ?? { enabled: false, from: account.id, to: targets[0]?.id ?? "", thresholdSat: SWEEP_OVER_SAT, keepSat: SWEEP_KEEP_SAT });
  const [error, setError] = useState<string | null>(null);

  const save = (next: SweepRule) => {
    setRule(next);
    if (next.enabled) {
      if (!next.to) return setError("Add a hardware wallet or other on-chain account to sweep to first");
      const bad = amountsError(next.thresholdSat, next.keepSat);
      if (bad) return setError(bad);
    }
    setError(null);
    const { snoozedAtSat: _drop, ...clean } = next;
    void _drop;
    setSynced("sweep", [...synced.sweep.filter((r) => r.from !== account.id), clean]);
  };

  const none = !targets.length;
  const on = rule.enabled && !none;
  return (
    <OptionSwitch
      icon="vault"
      tone="accent"
      label="Auto-sweep"
      sub={none ? "Add a hardware wallet or on-chain account first" : "Move the excess to cold storage"}
      checked={on}
      disabled={none}
      onChange={(enabled) => save({ ...rule, enabled })}
    >
      {on && (
        <>
          <div className="group option-nested">
            <AccountPicker label="Sweep to" accounts={targets} value={rule.to} onChange={(to) => save({ ...rule, to })} />
            <SatsField label="When over" value={rule.thresholdSat} onChange={(thresholdSat) => save({ ...rule, thresholdSat })} />
            <SatsField label="Keep" value={rule.keepSat} onChange={(keepSat) => save({ ...rule, keepSat })} />
          </div>
          {error ? (
            <p className="field-error option-note">{error}</p>
          ) : (
            <p className="option-note">
              Once Spending holds more than {formatSats(rule.thresholdSat)} sats, you'll be offered a one-tap move of everything above {formatSats(rule.keepSat)} sats. It's an on-chain payment, so a network fee applies.
            </p>
          )}
        </>
      )}
    </OptionSwitch>
  );
}

/** Home: "Spending is over your limit. Move the excess?" */
export function SweepOffers() {
  const { accounts, synced, setSynced, open } = useWallet();
  const offers = synced.sweep
    .map((rule) => {
      const from = accounts.find((a) => a.id === rule.from);
      const to = accounts.find((a) => a.id === rule.to);
      const amount = sweepDue(rule, from, to);
      return amount && from && to ? { rule, from, to, amount } : null;
    })
    .filter((o) => o !== null);
  if (!offers.length) return null;
  return (
    <>
      {offers.map(({ rule, from, to, amount }) => (
        <div className="sweep-offer" key={rule.from} role="status">
          <div className="sweep-offer-text">
            <Icon name="vault" size={18} />
            <span>
              {from.name} is over {formatSats(rule.thresholdSat)} sats. Move <b className="num">{formatSats(amount)} sats</b> to {to.name}?
            </span>
          </div>
          <div className="sweep-offer-actions">
            <button
              className="text-button"
              onClick={() =>
                setSynced(
                  "sweep",
                  synced.sweep.map((r) => (r.from === rule.from ? { ...r, snoozedAtSat: held(from) } : r)),
                )
              }
            >
              Not now
            </button>
            <button className="btn primary small" onClick={() => open({ name: "move", from: from.id, to: to.id, amount })}>
              Move
            </button>
          </div>
        </div>
      ))}
    </>
  );
}

/** Whether to offer the move right after a hardware wallet is added: there is a Spending account and no rule for it yet. */
export function sweepOfferFor(accounts: AccountInfo[], rules: SweepRule[]): AccountInfo | null {
  const spending = accounts.find((a) => a.rail === "spark");
  return spending && !rules.some((r) => r.from === spending.id && r.enabled) ? spending : null;
}

/**
 * The last step of adding a hardware wallet: "Keep Spending light?". Turns on the same rule as Auto-sweep
 * in Spending's options. Nothing ever moves by itself: the wallet offers, the person taps.
 */
export function SweepSetupSheet({ to }: { to: string }) {
  const { accounts, synced, setSynced, close, notify } = useWallet();
  const target = accounts.find((a) => a.id === to);
  const spending = accounts.find((a) => a.rail === "spark");
  const [thresholdSat, setThreshold] = useState(SWEEP_OVER_SAT);
  const [keepSat, setKeep] = useState(SWEEP_KEEP_SAT);
  if (!target || !spending) {
    return (
      <Sheet title="Keep Spending light?">
        <p className="empty">That wallet isn't here any more.</p>
      </Sheet>
    );
  }
  const error = amountsError(thresholdSat, keepSat);
  const device = target.custody.type === "hardware" ? target.custody.device : "";
  const on = () => {
    if (error) return;
    setSynced("sweep", [...synced.sweep.filter((r) => r.from !== spending.id), { enabled: true, from: spending.id, to: target.id, thresholdSat, keepSat }]);
    notify("ok", `On. You'll be offered a move when ${spending.name} goes over ${formatSats(thresholdSat)} sats.`);
    close();
  };
  return (
    <Sheet title={`${target.name} added`} left={<span />}>
      <div className="gv">
        <div className="gv-hero" aria-hidden>
          <Icon name="check" size={40} />
        </div>
        <h2 className="fr-heading gv-center">Keep Spending light?</h2>
        <p className="gv-sub gv-center">
          When {spending.name} holds more than you set, the wallet offers to move the extra to {target.name}. You tap to approve each time.
        </p>
        <div className="sweep-route" aria-hidden>
          <span className="sweep-route-end">
            <span className="settings-icon" style={{ background: "var(--rail-spark)" }}>
              <Icon name="bolt" size={18} />
            </span>
            <b>{spending.name}</b>
          </span>
          <Icon name="arrowRight" size={18} />
          <span className="sweep-route-end">
            <b>{target.name}</b>
            <span className="settings-icon" style={{ background: "var(--rail-hardware)" }}>
              <DeviceIcon device={device} size={20} />
            </span>
          </span>
        </div>
        <div className="group">
          <SatsField label="When over" value={thresholdSat} onChange={setThreshold} />
          <SatsField label={`Keep in ${spending.name}`} value={keepSat} onChange={setKeep} />
        </div>
        {error ? <p className="field-error option-note">{error}</p> : <p className="option-note">It's an on-chain payment, so a network fee applies. Change or turn this off any time in {spending.name}'s options.</p>}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={!!error} onClick={on}>
            Turn on
          </button>
          <button className="btn block" onClick={close}>
            Not now
          </button>
        </div>
      </div>
    </Sheet>
  );
}
