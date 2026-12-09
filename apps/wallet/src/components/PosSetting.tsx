import { useEffect, useState } from "react";
import type { PosItem } from "../api/types";
import { currencyDigits, lightningTargets, money, newItemId, onchainTargets, POS_CURRENCIES, posCurrency, usePos } from "../state/pos";
import { useWallet } from "../state/store";
import { AccountPicker } from "./Dropdown";
import { Icon } from "./Icon";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** "4.50" → 450 (cents); null if it isn't a price. */
function parsePrice(text: string, digits: number): number | null {
  const t = text.replace(/[^\d.,]/g, "").replace(",", ".");
  if (!/^\d*(\.\d*)?$/.test(t) || !t || t === ".") return null;
  const [whole, frac = ""] = t.split(".");
  if (frac.length > digits) return null;
  const minor = Number(whole || "0") * 10 ** digits + Number((frac + "0".repeat(digits)).slice(0, digits) || "0");
  return minor > 0 && minor <= 100_000_000 ? minor : null;
}

function priceText(minor: number, digits: number): string {
  return (minor / 10 ** digits).toFixed(digits);
}

/** Settings › Point of sale. */
export function PosSetting() {
  const { settings, save, setEnabled, till, setTill, openTill, load } = usePos();
  const accounts = useWallet((s) => s.accounts);
  const verified = useWallet((s) => s.synced.verified);
  const walletCurrency = useWallet((s) => s.currency);
  const open = useWallet((s) => s.open);
  const currency = posCurrency(settings, walletCurrency);
  const digits = currencyDigits(currency);
  const ln = lightningTargets(accounts);
  const chain = onchainTargets(accounts);
  const spending = ln.find((a) => a.rail === "spark");
  const chainAccount = chain.find((a) => a.id === settings.onchain.account);
  const needsCheck = chainAccount && chainAccount.custody.type === "hardware" && !verified[chainAccount.id];

  useEffect(() => {
    void load();
  }, [load]);

  const [edit, setEdit] = useState<{ id: string | null; name: string; price: string } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const saveItem = async () => {
    if (!edit) return;
    const name = edit.name.trim();
    const price = parsePrice(edit.price, digits);
    if (!name) return setError("Give it a name.");
    if (price === null) return setError(`Enter a price, like ${priceText(450, digits)}.`);
    const item: PosItem = { id: edit.id ?? newItemId(), name, price };
    const items = edit.id ? settings.items.map((i) => (i.id === edit.id ? item : i)) : [...settings.items, item];
    if (await save({ ...settings, items })) {
      setEdit(null);
      setError(null);
    }
  };

  const remove = (id: string) => void save({ ...settings, items: settings.items.filter((i) => i.id !== id) });

  return (
    <>
      <div className="group">
        <label className="cell">
          <span className="grow gift-lines">
            <span className="row-title">Point of sale</span>
            <span className="row-sub">Take bitcoin in person</span>
          </span>
          <input type="checkbox" role="switch" checked={settings.enabled} onChange={(e) => void setEnabled(e.target.checked)} style={SWITCH} />
        </label>
      </div>
      {!settings.enabled ? (
        <p className="group-note">Ring up items, show the customer one QR code, and see the moment it's paid. Your balances stay hidden while it's open.</p>
      ) : (
        <>
          <button className="btn primary block" style={{ marginBottom: 22 }} onClick={openTill}>
            <Icon name="bag" size={18} /> Open point of sale
          </button>

          <p className="group-label">Currency</p>
          <div className="chips" style={{ flexWrap: "wrap" }}>
            {POS_CURRENCIES.map((c) => (
              <button key={c} className="chip" aria-pressed={c === currency} onClick={() => void save({ ...settings, currency: c })}>
                {c}
              </button>
            ))}
          </div>
          <p className="group-note" style={{ marginTop: 6 }}>Prices are in {currency}. The bitcoin amount is worked out at checkout.</p>

          <p className="group-label">Items</p>
          <div className="group">
            {settings.items.map((i) =>
              edit?.id === i.id ? null : (
                <div className="cell" key={i.id}>
                  <button className="grow gift-lines pos-item-row" onClick={() => (setEdit({ id: i.id, name: i.name, price: priceText(i.price, digits) }), setError(null))}>
                    <span className="row-title">{i.name}</span>
                    <span className="row-sub num">{money(i.price, currency)}</span>
                  </button>
                  <button className="icon-button" aria-label={`Remove ${i.name}`} onClick={() => remove(i.id)}>
                    <Icon name="trash" size={18} />
                  </button>
                </div>
              ),
            )}
            {edit ? (
              <div className="pos-item-form">
                <label className="cell">
                  <span className="visually-hidden">Name</span>
                  <input className="grow" value={edit.name} maxLength={40} placeholder="Name, like Coffee" autoFocus onChange={(e) => setEdit({ ...edit, name: e.target.value })} />
                </label>
                <label className="cell">
                  <span className="visually-hidden">Price in {currency}</span>
                  <input
                    className="grow"
                    value={edit.price}
                    inputMode="decimal"
                    placeholder={`Price in ${currency}`}
                    onChange={(e) => setEdit({ ...edit, price: e.target.value })}
                    onKeyDown={(e) => e.key === "Enter" && void saveItem()}
                  />
                </label>
                {error && (
                  <p className="field-error" role="alert" style={{ margin: "0 16px 10px" }}>
                    <Icon name="warn" size={14} /> {error}
                  </p>
                )}
                <div className="pos-form-actions">
                  <button className="btn small" onClick={() => (setEdit(null), setError(null))}>
                    Cancel
                  </button>
                  <button className="btn small primary" onClick={() => void saveItem()}>
                    {edit.id ? "Save" : "Add"}
                  </button>
                </div>
              </div>
            ) : (
              <button className="cell" disabled={settings.items.length >= 100} onClick={() => (setEdit({ id: null, name: "", price: "" }), setError(null))}>
                <Icon name="plus" size={16} />
                <span className="grow">Add an item</span>
              </button>
            )}
          </div>
          <p className="group-note">Items you sell often. Anything else can be typed on the keypad. Shared with your linked devices.</p>

          <p className="group-label">Payments go to</p>
          <div className="group">
            <label className="cell">
              <span className="grow gift-lines">
                <span className="row-title">Lightning</span>
                <span className="row-sub">Instant, for any amount</span>
              </span>
              <input type="checkbox" role="switch" checked={settings.lightning.on} onChange={(e) => void save({ ...settings, lightning: { ...settings.lightning, on: e.target.checked } })} style={SWITCH} />
            </label>
            {settings.lightning.on && ln.length > 1 && (
              <AccountPicker label="Lightning goes to" accounts={ln} value={settings.lightning.account ?? spending?.id} onChange={(id) => void save({ ...settings, lightning: { ...settings.lightning, account: id === spending?.id ? null : id } })} />
            )}
          </div>
          <div className="group">
            <label className="cell">
              <span className="grow gift-lines">
                <span className="row-title">On-chain</span>
                <span className="row-sub">A fresh address for each sale</span>
              </span>
              <input
                type="checkbox"
                role="switch"
                checked={settings.onchain.on}
                disabled={!chain.length}
                onChange={(e) => void save({ ...settings, onchain: { ...settings.onchain, on: e.target.checked } })}
                style={SWITCH}
              />
            </label>
            {settings.onchain.on && chain.length > 0 && (
              <AccountPicker label="On-chain goes to" accounts={chain} value={chainAccount?.id ?? ""} onChange={(id) => void save({ ...settings, onchain: { ...settings.onchain, account: id } })} />
            )}
          </div>
          {!chain.length ? (
            <p className="group-note">To take on-chain payments, add a hardware wallet or an on-chain wallet first.</p>
          ) : settings.onchain.on && !chainAccount ? (
            <p className="group-note">Choose the wallet on-chain sales go to.</p>
          ) : needsCheck ? (
            <p className="notice">
              Check an address on your {chainAccount!.name} before it takes sales.{" "}
              <button className="text-button" onClick={() => open({ name: "receive", account: chainAccount!.id })}>
                Check it now
              </button>
            </p>
          ) : (
            <p className="group-note">On-chain sales show as paid as soon as they're seen. They confirm in about 10 to 60 minutes.</p>
          )}

          <p className="group-label">This device</p>
          <div className="group">
            <label className="cell">
              <span className="grow gift-lines">
                <span className="row-title">Open straight to point of sale</span>
                <span className="row-sub">For a phone used as a till</span>
              </span>
              <input type="checkbox" role="switch" checked={till} onChange={(e) => setTill(e.target.checked)} style={SWITCH} />
            </label>
          </div>
          <p className="group-note">
            <Icon name="lock" size={13} /> While it's open, balances stay hidden. Leaving needs your passcode or fingerprint.
          </p>
        </>
      )}
    </>
  );
}
