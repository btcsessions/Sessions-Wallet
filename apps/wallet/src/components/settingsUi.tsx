import type { ReactNode } from "react";
import { Icon, type IconName } from "./Icon";

/**
 * The pieces every Settings page is laid out with (the style first built
 * for Settings › Point of sale): a switch row, a row that opens something,
 * a status card, and a row of a tick list.
 */

/** A tinted square with an icon in it. */
export function Tile({ icon, tint }: { icon: IconName; tint: string }) {
  return (
    <span className="settings-icon" style={{ background: tint }} aria-hidden>
      <Icon name={icon} size={18} />
    </span>
  );
}

/** A row with the app's switch on the right. */
export function SwitchCell({
  icon,
  tint,
  title,
  sub,
  checked,
  disabled,
  onChange,
}: {
  icon?: IconName;
  tint?: string;
  title: string;
  sub?: ReactNode;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <button className={`cell switch-cell${icon ? " settings-row" : ""}`} role="switch" aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)}>
      {icon && <Tile icon={icon} tint={tint ?? "var(--label-3)"} />}
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        {sub && <span className="row-sub">{sub}</span>}
      </span>
      <span className={`toggle${checked ? " on" : ""}`} aria-hidden>
        <span />
      </span>
    </button>
  );
}

/** A row that opens something: a tinted icon, a name, what's inside, and optionally its state on the right. */
export function Row({
  icon,
  tint,
  title,
  sub,
  value,
  disabled,
  end = "chevron",
  onClick,
}: {
  icon: IconName;
  tint: string;
  title: string;
  sub?: ReactNode;
  value?: ReactNode;
  disabled?: boolean;
  /** What closes the row: a chevron (it opens something), or another icon (it does something). */
  end?: IconName | null;
  onClick: () => void;
}) {
  return (
    <button className="cell settings-row" disabled={disabled} onClick={onClick}>
      <Tile icon={icon} tint={tint} />
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        {sub && <span className="row-sub">{sub}</span>}
      </span>
      {value && <span className="value settings-value">{value}</span>}
      {end && <Icon name={end} size={16} />}
    </button>
  );
}

/** The same shape, for a fact rather than a button. */
export function FactRow({ icon, tint, title, sub, bad }: { icon: IconName; tint: string; title: string; sub: ReactNode; bad?: boolean }) {
  return (
    <div className="cell settings-row">
      <Tile icon={icon} tint={tint} />
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        <span className="row-sub" style={bad ? { color: "var(--red)" } : undefined}>
          {sub}
        </span>
      </span>
    </div>
  );
}

/** How something stands, at the top of a page: a round tinted icon, two lines, and one thing to do about it. */
export function StatusCard({
  icon,
  tone,
  title,
  sub,
  action,
  busy,
}: {
  icon: IconName;
  tone: "ok" | "warn" | "bad" | "idle";
  title: ReactNode;
  sub?: ReactNode;
  action?: { label: string; onClick: () => void; strong?: boolean };
  busy?: boolean;
}) {
  return (
    <div className={`group status-card ${tone}`}>
      <span className="status-icon" aria-hidden>
        {busy ? <span className="spinner small" /> : <Icon name={icon} size={22} />}
      </span>
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        {sub && <span className="row-sub">{sub}</span>}
      </span>
      {action && (
        <button className={`text-button${action.strong ? " strong" : ""}`} onClick={action.onClick}>
          {action.label}
        </button>
      )}
    </div>
  );
}

/** One row of a tick list: pick one (`radio`) or several (`checkbox`). */
export function TickRow({
  role,
  title,
  sub,
  mono,
  on,
  busy,
  disabled,
  tag,
  onClick,
}: {
  role: "radio" | "checkbox";
  title: ReactNode;
  sub?: ReactNode;
  /** The second line is an address. */
  mono?: boolean;
  on: boolean;
  busy?: boolean;
  disabled?: boolean;
  tag?: ReactNode;
  onClick: () => void;
}) {
  return (
    <button className={`cell tick-row${busy ? " busy" : ""}`} role={role} aria-checked={on} disabled={disabled} onClick={onClick}>
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        {sub && <span className={`row-sub${mono ? " mono" : ""}`}>{sub}</span>}
      </span>
      {tag}
      {busy ? <span className="spinner small" aria-label="Switching" /> : on ? <Icon name="check" size={20} stroke={2.6} /> : null}
    </button>
  );
}

/** The app's switch on its own, for a row laid out by hand. */
export function Toggle({ label, checked, disabled, onChange }: { label: string; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <button type="button" className="toggle-button" role="switch" aria-label={label} aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className={`toggle${checked ? " on" : ""}`} aria-hidden>
        <span />
      </span>
    </button>
  );
}
