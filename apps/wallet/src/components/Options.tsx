import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./Icon";

/** The colour of an option's icon tile. */
export type OptionTone = "accent" | "electro" | "violet" | "plain" | "danger";

/**
 * A short panel over an account's screen for everything that isn't balance,
 * paying or activity. From the bottom on phones, centred on wider screens.
 */
export function OptionsPanel({ title, onClose, onBack, children }: { title: string; onClose: () => void; onBack?: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const step = onBack ?? onClose;

  useEffect(() => {
    const prev = document.activeElement as HTMLElement | null;
    ref.current?.focus();
    return () => prev?.focus?.();
  }, []);

  // Escape steps back out of the panel first, before the screen under it hears it.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      step();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [step]);

  return createPortal(
    <>
      <div className="options-scrim" onClick={onClose} />
      <div className="options-panel sheet" role="dialog" aria-modal="true" aria-label={title} ref={ref} tabIndex={-1}>
        <div className="sheet-grabber" />
        <header className="options-header">
          {onBack && (
            <button className="icon-button" aria-label="Back" onClick={onBack}>
              <Icon name="back" size={20} />
            </button>
          )}
          <h2>{title}</h2>
          <button className="icon-button options-close" aria-label="Close" onClick={onClose}>
            <Icon name="close" size={20} />
          </button>
        </header>
        <div className="options-body">{children}</div>
      </div>
    </>,
    document.body,
  );
}

/** The rounded card that holds a run of option rows. */
export function OptionGroup({ children }: { children: ReactNode }) {
  return <div className="option-group">{children}</div>;
}

function Tile({ icon, tone }: { icon: IconName | ReactNode; tone: OptionTone }) {
  return (
    <span className={`option-icon tone-${tone}`} aria-hidden>
      {typeof icon === "string" ? <Icon name={icon as IconName} size={18} /> : icon}
    </span>
  );
}

/** A row that opens something or does something. */
export function OptionRow({
  icon,
  tone = "plain",
  label,
  sub,
  value,
  onClick,
  disabled,
  chevron = true,
}: {
  icon: IconName | ReactNode;
  tone?: OptionTone;
  label: string;
  sub?: ReactNode;
  value?: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  chevron?: boolean;
}) {
  return (
    <button className={`option-row${tone === "danger" ? " danger" : ""}`} disabled={disabled} onClick={onClick}>
      <Tile icon={icon} tone={tone} />
      <span className="option-main">
        <span className="option-label">{label}</span>
        {sub && <span className="option-sub">{sub}</span>}
      </span>
      {value != null && value !== "" && <span className="option-value">{value}</span>}
      {chevron && (
        <span className="option-chevron" aria-hidden>
          <Icon name="chevron" size={16} />
        </span>
      )}
    </button>
  );
}

/** A row with a switch. Anything passed as children shows under the row (settings that only matter when it's on). */
export function OptionSwitch({
  icon,
  tone = "plain",
  label,
  sub,
  checked,
  onChange,
  disabled,
  children,
}: {
  icon: IconName | ReactNode;
  tone?: OptionTone;
  label: string;
  sub?: ReactNode;
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
  children?: ReactNode;
}) {
  return (
    <div className="option-block">
      <button className="option-row" role="switch" aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)}>
        <Tile icon={icon} tone={tone} />
        <span className="option-main">
          <span className="option-label">{label}</span>
          {sub && <span className="option-sub">{sub}</span>}
        </span>
        <span className={`toggle${checked ? " on" : ""}`} aria-hidden>
          <span />
        </span>
      </button>
      {children}
    </div>
  );
}
