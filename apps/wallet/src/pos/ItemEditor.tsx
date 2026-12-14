import { useId, useState } from "react";
import { createPortal } from "react-dom";
import type { PosItem } from "../api/types";
import { Icon } from "../components/Icon";
import { POS_COLORS, colorHex, currencyDigits, currencySymbol, itemTint, money, monogram, newItemId, usePos } from "../state/pos";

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
 * Name, price and colour for one item, with what goes wrong said in plain
 * words. One editor: the till and the settings list both open `ItemDialog`.
 */
export function useItemForm(item: PosItem | null, currency: string) {
  const digits = currencyDigits(currency);
  const [name, setName] = useState(item?.name ?? "");
  const [price, setPrice] = useState(item ? priceText(item.price, digits) : "");
  // A colour this version doesn't know is kept as it is unless another is picked.
  const [color, setColor] = useState<string | null>(item?.color ?? null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  /** Saves it; true when it's in. */
  const submit = async (): Promise<boolean> => {
    const n = name.trim();
    const p = parsePrice(price, digits);
    if (!n) return setError("Give it a name."), false;
    if (p === null) return setError(`Enter a price, like ${priceText(450, digits)}.`), false;
    const { settings, save } = usePos.getState();
    const next: PosItem = { id: item?.id ?? newItemId(), name: n, price: p, ...(color ? { color } : {}) };
    const items = item ? settings.items.map((i) => (i.id === item.id ? next : i)) : [...settings.items, next];
    setBusy(true);
    try {
      return await save({ ...settings, items });
    } finally {
      setBusy(false);
    }
  };

  return { name, setName, price, setPrice, color, setColor, error, setError, busy, submit, digits };
}

export function removeItem(id: string): Promise<boolean> {
  const { settings, save } = usePos.getState();
  return save({ ...settings, items: settings.items.filter((i) => i.id !== id) });
}

/**
 * Add or change an item: a sheet with the tile as it will look, the name,
 * the price and an optional colour. It asks for no passcode: whoever holds
 * the till can already key in any amount, and items touch no money. Getting
 * to the wallet or its settings still needs the passcode.
 */
export function ItemDialog({ item, currency, onClose }: { item: PosItem | null; currency: string; onClose: () => void }) {
  const form = useItemForm(item, currency);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const id = useId();
  const items = usePos((s) => s.settings.items);
  // Where it sits (or will sit) in the list decides its tint when it has no colour.
  const place = item ? Math.max(0, items.findIndex((i) => i.id === item.id)) : items.length;
  const tint = itemTint(form.color, place);
  const symbol = currencySymbol(currency);
  const shownPrice = parsePrice(form.price, form.digits);

  const done = async () => {
    if (await form.submit()) onClose();
  };

  return createPortal(
    <>
      <div className="sheet-scrim pos-sheet-scrim" onClick={onClose} />
      <div className="sheet pos-sheet pos-item-sheet" role="dialog" aria-modal="true" aria-label={item ? `Change ${item.name}` : "New item"}>
        <div className="sheet-grabber" />
        <div className="sheet-body">
          <h2 className="pos-leave-title">{item ? "Change item" : "New item"}</h2>

          <div className={`pos-item pos-preview${colorHex(form.color) ? " tinted" : ""}`} style={{ "--tint": tint } as React.CSSProperties} aria-hidden>
            <span className="pos-mono">{monogram(form.name)}</span>
            <span className="pos-item-text">
              <span className="pos-item-name">{form.name.trim() || "Name"}</span>
              <span className="pos-item-price num">{money(shownPrice ?? 0, currency)}</span>
            </span>
          </div>
          <p className="pos-preview-note">How it shows on the till</p>

          <label className="pos-field-label" htmlFor={`${id}-name`}>
            Name
          </label>
          <input
            id={`${id}-name`}
            className="pos-field"
            value={form.name}
            maxLength={40}
            placeholder="Coffee"
            autoFocus={!item}
            enterKeyHint="next"
            onChange={(e) => (form.setName(e.target.value), form.setError(null))}
          />

          <label className="pos-field-label" htmlFor={`${id}-price`}>
            Price
          </label>
          <div className="pos-field pos-price">
            {symbol && (
              <span className="pos-price-sym num" aria-hidden>
                {symbol}
              </span>
            )}
            <input
              id={`${id}-price`}
              className="num"
              value={form.price}
              inputMode="decimal"
              placeholder={priceText(0, form.digits)}
              enterKeyHint="done"
              aria-label={`Price in ${currency}`}
              onChange={(e) => (form.setPrice(e.target.value), form.setError(null))}
              onKeyDown={(e) => e.key === "Enter" && void done()}
            />
            <span className="pos-price-code" aria-hidden>
              {currency}
            </span>
          </div>

          <span className="pos-field-label" id={`${id}-colour`}>
            Colour <span className="pos-field-optional">· optional</span>
          </span>
          <div className="pos-swatches" role="group" aria-labelledby={`${id}-colour`}>
            {POS_COLORS.map((c) => (
              <button
                key={c.id}
                type="button"
                className="pos-swatch"
                aria-pressed={form.color === c.id}
                aria-label={c.label}
                style={{ "--swatch": c.hex } as React.CSSProperties}
                // Tapping the chosen one again takes the colour off.
                onClick={() => form.setColor(form.color === c.id ? null : c.id)}
              />
            ))}
          </div>

          <p className="field-error pos-sheet-error" role="alert">
            {form.error && (
              <>
                <Icon name="warn" size={14} /> {form.error}
              </>
            )}
          </p>

          <div className="pos-sheet-actions">
            <button className="btn pos-outline" onClick={onClose}>
              Cancel
            </button>
            <button className="btn primary" disabled={form.busy} onClick={() => void done()}>
              {item ? "Save changes" : "Add to till"}
            </button>
          </div>
          {item && (
            <button
              className="btn block pos-remove"
              onClick={() => {
                if (!confirmRemove) return setConfirmRemove(true);
                void removeItem(item.id).then((ok) => {
                  if (ok) onClose();
                });
              }}
            >
              <Icon name="trash" size={17} /> {confirmRemove ? `Tap again to remove ${item.name}` : "Remove from till"}
            </button>
          )}
        </div>
      </div>
    </>,
    document.body,
  );
}
