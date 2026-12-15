import { switchMode } from "../state/mode";
import { useWallet } from "../state/store";

/** The Basic / Advanced choice, prominent, with what Advanced adds. */
export function ModeSwitch({ compact = false }: { compact?: boolean }) {
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  return (
    <div className={`mode-switch${compact ? " compact" : ""}`}>
      <div className="mode-options" role="radiogroup" aria-label="Wallet mode">
        <button role="radio" aria-checked={!advanced} onClick={() => void switchMode(false)}>
          <strong>Basic</strong>
          <span>Simple and safe</span>
        </button>
        <button role="radio" aria-checked={advanced} onClick={() => void switchMode(true)}>
          <strong>Advanced</strong>
          <span>Every tool</span>
        </button>
      </div>
      {!compact && (
        <p className="group-note" style={{ margin: "8px 16px 0" }}>
          {advanced ? "Advanced adds vaults, ecash, coin control, custom fees, private sends, your own node and technical details." : "Spending, hardware wallets and the essentials. Advanced adds vaults, coin control, custom fees and more."}
        </p>
      )}
    </div>
  );
}
