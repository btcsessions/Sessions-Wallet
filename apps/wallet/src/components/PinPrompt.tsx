import { useEffect, useRef, useState } from "react";
import { Icon } from "./Icon";

/**
 * Ask for the private PIN. Digits, typed blind, never a fingerprint or face:
 * something you can be made to touch isn't something only you know.
 */
type Ask = { title: string; message: string; ok: string; resolve: (pin: string | null) => void };
let show: ((a: Ask) => void) | null = null;

export const MIN_PIN = 6;

export function pinPrompt(title: string, message: string, ok = "Open"): Promise<string | null> {
  return new Promise((resolve) => {
    if (!show) return resolve(null);
    show({ title, message, ok, resolve });
  });
}

/** Mounted once at the app root. */
export function PinHost() {
  const [ask, setAsk] = useState<Ask | null>(null);
  const [pin, setPin] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    show = (a) => {
      setPin("");
      setAsk(a);
    };
    return () => {
      show = null;
    };
  }, []);
  useEffect(() => {
    if (ask) input.current?.focus();
  }, [ask]);
  if (!ask) return null;
  const answer = (v: string | null) => {
    ask.resolve(v);
    setAsk(null);
    setPin("");
  };
  const ready = pin.length >= MIN_PIN;
  return (
    <>
      <div className="sheet-scrim confirm-scrim" onClick={() => answer(null)} />
      <form
        className="confirm pin-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={ask.title}
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) answer(pin);
        }}
        onKeyDown={(e) => e.key === "Escape" && answer(null)}
      >
        <span className="pin-badge" aria-hidden>
          <Icon name="lock" size={22} stroke={1.9} />
        </span>
        <h2>{ask.title}</h2>
        <p className="pin-message">{ask.message}</p>
        <input
          ref={input}
          className="pin-field"
          type="password"
          inputMode="numeric"
          pattern="[0-9]*"
          autoComplete="off"
          aria-label="Private PIN"
          aria-describedby="pin-hint"
          placeholder="PIN"
          value={pin}
          onChange={(e) => setPin(e.target.value.replace(/\D/g, "").slice(0, 32))}
        />
        <p className="pin-hint" id="pin-hint">
          {pin.length === 0 ? `Digits only, ${MIN_PIN} or more` : pin.length < MIN_PIN ? `${MIN_PIN - pin.length} more to go` : `${pin.length} digits`}
        </p>
        <div className="confirm-actions">
          <button type="button" className="btn" onClick={() => answer(null)}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!ready}>
            {ask.ok}
          </button>
        </div>
      </form>
    </>
  );
}
