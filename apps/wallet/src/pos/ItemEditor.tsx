import { useState } from "react";
import type { PosItem } from "../api/types";
import { Icon } from "../components/Icon";
import { currencyDigits, newItemId, usePos } from "../state/pos";

/** The most items a till keeps (the wallet checks the same number). */
export const MAX_ITEMS = 100;

/** "4.50" → 450 (cents); null if it isn't a price. */
export function parsePrice(text: string, digits: number): number | null {
  const t = text.replace(/[^\d.,]/g, "").replace(",", ".");
  if (!/^\d*(\.\d*)?$/.test(t) || !t || t === ".") return null;
  const [whole, frac = ""] = t.split(".");
  if (frac.length > digits) return null;
  const minor = Number(whole || "0") * 10 ** digits + Number((frac + "0".repeat(digits)).slice(0, digits) || "0");
  return minor > 0 && minor <= 100_000_000 ? minor : null;
}

export function priceText(minor: number, digits: number): string {
  return (minor / 10 ** digits).toFixed(digits);
}

/**
 * Name and price for one item, with what goes wrong said in plain words.
 * Used by the settings list and by the till's own "Add item".
 */
export function useItemForm(item: PosItem | null, currency: string) {
  const digits = currencyDigits(currency);
  const [name, setName] = useState(item?.name ?? "");
  const [price, setPrice] = useState(item ? priceText(item.price, digits) : "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  /** Saves it; true when it's in. */
  const submit = async (): Promise<boolean> => {
    const n = name.trim();
    const p = parsePrice(price, digits);
    if (!n) return setError("Give it a name."), false;
    if (p === null) return setError(`Enter a price, like ${priceText(450, digits)}.`), false;
    const { settings, save } = usePos.getState();
    const next: PosItem = { id: item?.id ?? newItemId(), name: n, price: p };
    const items = item ? settings.items.map((i) => (i.id === item.id ? next : i)) : [...settings.items, next];
    setBusy(true);
    try {
      return await save({ ...settings, items });
    } finally {
      setBusy(false);
    }
  };

  return { name, setName, price, setPrice, error, setError, busy, submit };
}

export function removeItem(id: string): Promise<boolean> {
  const { settings, save } = usePos.getState();
  return save({ ...settings, items: settings.items.filter((i) => i.id !== id) });
}

/** The two boxes and the error line. */
export function ItemFields({ form, currency, onEnter }: { form: ReturnType<typeof useItemForm>; currency: string; onEnter: () => void }) {
  return (
    <>
      <label className="cell">
        <span className="visually-hidden">Name</span>
        <input className="grow" value={form.name} maxLength={40} placeholder="Name, like Coffee" autoFocus onChange={(e) => form.setName(e.target.value)} />
      </label>
      <label className="cell">
        <span className="visually-hidden">Price in {currency}</span>
        <input className="grow" value={form.price} inputMode="decimal" placeholder={`Price in ${currency}`} onChange={(e) => form.setPrice(e.target.value)} onKeyDown={(e) => e.key === "Enter" && onEnter()} />
      </label>
    </>
  );
}

/**
 * Add or change an item without leaving the till. It asks for no passcode:
 * whoever holds the till can already key in any amount, and items touch no
 * money. Getting to the wallet or its settings still needs the passcode.
 */
export function ItemDialog({ item, currency, onClose }: { item: PosItem | null; currency: string; onClose: () => void }) {
  const form = useItemForm(item, currency);
  const [confirmRemove, setConfirmRemove] = useState(false);

  const done = async () => {
    if (await form.submit()) onClose();
  };

  return (
    <>
      <div className="sheet-scrim" onClick={onClose} />
      <div className="sheet pos-leave pos-item-dialog" role="dialog" aria-modal="true" aria-label={item ? `Change ${item.name}` : "Add an item"}>
        <div className="sheet-grabber" />
        <div className="sheet-body">
          <h2 className="pos-leave-title">{item ? "Change item" : "New item"}</h2>
          <div className="group">
            <ItemFields form={form} currency={currency} onEnter={() => void done()} />
          </div>
          <p className="field-error" role="alert" style={{ minHeight: 20, margin: "8px 4px 0" }}>
            {form.error && (
              <>
                <Icon name="warn" size={14} /> {form.error}
              </>
            )}
          </p>
          <div className="pos-leave-actions">
            <button className="btn primary block" disabled={form.busy} onClick={() => void done()}>
              {item ? "Save" : "Add item"}
            </button>
            <button className="btn block" onClick={onClose}>
              Cancel
            </button>
            {item &&
              (confirmRemove ? (
                <button
                  className="text-button danger"
                  onClick={() =>
                    void removeItem(item.id).then((ok) => {
                      if (ok) onClose();
                    })
                  }
                >
                  Tap again to remove {item.name}
                </button>
              ) : (
                <button className="text-button danger" onClick={() => setConfirmRemove(true)}>
                  <Icon name="trash" size={16} /> Remove item
                </button>
              ))}
          </div>
        </div>
      </div>
    </>
  );
}
