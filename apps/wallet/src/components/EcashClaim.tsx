import { useState } from "react";
import { api } from "../api";
import { errorText, formatSats } from "../format";
import { useWallet } from "../state/store";

/** Find ecash received on a linked device (or before a reinstall). One request to the mint, on a tap. */
export function useEcashCheck(account: string) {
  const notify = useWallet((s) => s.notify);
  const [checking, setChecking] = useState(false);
  const check = async () => {
    if (checking) return;
    setChecking(true);
    try {
      const sats = await (await api()).checkEcashMint(account);
      notify("ok", sats > 0 ? `Found ${formatSats(sats)} sats` : "Up to date: nothing missing");
      void useWallet.getState().refresh();
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setChecking(false);
    }
  };
  return { checking, check };
}

/**
 * Ecash options: collect a payment the mint has but this device lost track
 * of (made on another device, or before a reinstall), by its quote ID.
 */
export function EcashQuoteForm({ account, onDone }: { account: string; onDone: () => void }) {
  const notify = useWallet((s) => s.notify);
  const [id, setId] = useState("");
  const [busy, setBusy] = useState(false);

  const claim = async () => {
    setBusy(true);
    try {
      const sats = await (await api()).claimEcashQuote(account, id.trim());
      notify("ok", `Collected ${formatSats(sats)} sats`);
      void useWallet.getState().refresh();
      onDone();
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Quote ID</span>
          <input
            style={{ flex: 1 }}
            className="mono"
            value={id}
            onChange={(e) => setId(e.target.value)}
            placeholder="Quote ID from the mint"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
          />
        </label>
      </div>
      <p className="group-note" style={{ marginTop: -8 }}>
        For a payment the mint received but this device never collected. It must have been made with this wallet's recovery phrase.
      </p>
      <button className="btn primary block" disabled={busy || !id.trim()} onClick={() => void claim()}>
        {busy ? "Collecting…" : "Collect"}
      </button>
    </>
  );
}
