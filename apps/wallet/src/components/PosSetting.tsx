import { useEffect, useState, type ReactNode } from "react";
import type { PosItem } from "../api/types";
import { ItemFields, MAX_ITEMS, removeItem, useItemForm } from "../pos/ItemEditor";
import { lightningTargets, money, onchainTargets, POS_CURRENCIES, posCurrency, posRoutes, usePos } from "../state/pos";
import { useWallet } from "../state/store";
import { AccountPicker } from "./Dropdown";
import { Icon, type IconName } from "./Icon";

/** Settings › Point of sale, and the four screens under it. */
export type PosPage = "pos" | "pos-items" | "pos-currency" | "pos-payments" | "pos-device";

/** A row with the app's switch on the right. */
function SwitchCell({ title, sub, checked, disabled, onChange }: { title: string; sub?: string; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <button className="cell switch-cell" role="switch" aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)}>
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

function Row({ icon, tint, title, sub, onClick }: { icon: IconName; tint: string; title: string; sub: ReactNode; onClick: () => void }) {
  return (
    <button className="cell settings-row" onClick={onClick}>
      <span className="settings-icon" style={{ background: tint }} aria-hidden>
        <Icon name={icon} size={18} />
      </span>
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        <span className="row-sub">{sub}</span>
      </span>
      <Icon name="chevron" size={16} />
    </button>
  );
}

export function PosSetting({ page, go }: { page: PosPage; go: (p: PosPage) => void }) {
  const { settings, save, setEnabled, till, setTill, openTill, load } = usePos();
  const accounts = useWallet((s) => s.accounts);
  const verified = useWallet((s) => s.synced.verified);
  const walletCurrency = useWallet((s) => s.currency);
  const open = useWallet((s) => s.open);
  const currency = posCurrency(settings, walletCurrency);
  const ln = lightningTargets(accounts);
  const chain = onchainTargets(accounts);
  const spending = ln.find((a) => a.rail === "spark");
  const chainAccount = chain.find((a) => a.id === settings.onchain.account);
  const needsCheck = chainAccount && chainAccount.custody.type === "hardware" && !verified[chainAccount.id];
  const routes = posRoutes(settings, accounts, verified);

  useEffect(() => {
    void load();
  }, [load]);

  if (page === "pos-items") return <Items items={settings.items} currency={currency} />;

  if (page === "pos-currency")
    return (
      <>
        <div className="group" role="radiogroup" aria-label="Currency">
          {POS_CURRENCIES.map((c) => (
            <button key={c} className="cell" role="radio" aria-checked={c === currency} onClick={() => void save({ ...settings, currency: c })}>
              <span className="grow">{c}</span>
              {c === currency && <Icon name="check" size={18} />}
            </button>
          ))}
        </div>
        <p className="group-note">Prices are in {currency}. The bitcoin amount is worked out at checkout.</p>
      </>
    );

  if (page === "pos-payments")
    return (
      <>
        <div className="group">
          <SwitchCell title="Lightning" sub="Instant, for any amount" checked={settings.lightning.on} onChange={(on) => void save({ ...settings, lightning: { ...settings.lightning, on } })} />
          {settings.lightning.on && ln.length > 1 && (
            <AccountPicker label="Lightning goes to" accounts={ln} value={settings.lightning.account ?? spending?.id} onChange={(id) => void save({ ...settings, lightning: { ...settings.lightning, account: id === spending?.id ? null : id } })} />
          )}
        </div>
        <div className="group">
          <SwitchCell title="On-chain" sub="A fresh address for each sale" checked={settings.onchain.on} disabled={!chain.length} onChange={(on) => void save({ ...settings, onchain: { ...settings.onchain, on } })} />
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
      </>
    );

  if (page === "pos-device")
    return (
      <>
        <div className="group">
          <SwitchCell title="Open straight to point of sale" sub="For a phone used as a till" checked={till} onChange={setTill} />
        </div>
        <p className="group-note">
          <Icon name="lock" size={13} /> While it's open, balances stay hidden. Leaving needs your passcode or fingerprint.
        </p>
      </>
    );

  const takes = [routes.lightning && "Lightning", routes.onchain && "On-chain"].filter(Boolean).join(" and ");
  return (
    <>
      <div className="group">
        <SwitchCell title="Point of sale" sub="Take bitcoin in person" checked={settings.enabled} onChange={(on) => void setEnabled(on)} />
      </div>
      {!settings.enabled ? (
        <p className="group-note">Ring up items, show the customer one QR code, and see the moment it's paid. Your balances stay hidden while it's open.</p>
      ) : (
        <>
          <button className="btn primary block" style={{ marginBottom: 22 }} onClick={openTill}>
            <Icon name="bag" size={18} /> Open point of sale
          </button>
          <div className="group settings-menu">
            <Row icon="bag" tint="#d4730b" title="Items" sub={settings.items.length ? `${settings.items.length} saved` : "None yet"} onClick={() => go("pos-items")} />
            <Row icon="coins" tint="#2e9e5b" title="Currency" sub={`Prices in ${currency}`} onClick={() => go("pos-currency")} />
            <Row icon="wallet" tint="#3478f6" title="Payments go to" sub={takes || (needsCheck ? "Check an address first" : "Nothing chosen yet")} onClick={() => go("pos-payments")} />
            <Row icon="phone" tint="#8a5cf6" title="This device" sub={till ? "Opens straight to the till" : "Opens to the wallet"} onClick={() => go("pos-device")} />
          </div>
          <p className="group-note">Items, currency and where payments go are shared with your linked devices.</p>
        </>
      )}
    </>
  );
}

function Items({ items, currency }: { items: PosItem[]; currency: string }) {
  /** The item open in the form: one of the list's, or `"new"`. */
  const [edit, setEdit] = useState<PosItem | "new" | null>(null);
  return (
    <>
      <div className="group">
        {items.map((i) =>
          edit !== "new" && edit?.id === i.id ? (
            <ItemForm key={i.id} item={i} currency={currency} onDone={() => setEdit(null)} />
          ) : (
            <div className="cell" key={i.id}>
              <button className="grow gift-lines pos-item-row" onClick={() => setEdit(i)}>
                <span className="row-title">{i.name}</span>
                <span className="row-sub num">{money(i.price, currency)}</span>
              </button>
              <button className="icon-button" aria-label={`Remove ${i.name}`} onClick={() => void removeItem(i.id)}>
                <Icon name="trash" size={18} />
              </button>
            </div>
          ),
        )}
        {edit === "new" ? (
          <ItemForm item={null} currency={currency} onDone={() => setEdit(null)} />
        ) : (
          <button className="cell" disabled={items.length >= MAX_ITEMS} onClick={() => setEdit("new")}>
            <Icon name="plus" size={16} />
            <span className="grow">Add an item</span>
          </button>
        )}
      </div>
      <p className="group-note">Items you sell often. Anything else can be typed on the keypad. You can also add and change them from the till.</p>
    </>
  );
}

function ItemForm({ item, currency, onDone }: { item: PosItem | null; currency: string; onDone: () => void }) {
  const form = useItemForm(item, currency);
  const done = async () => {
    if (await form.submit()) onDone();
  };
  return (
    <div className="pos-item-form">
      <ItemFields form={form} currency={currency} onEnter={() => void done()} />
      {form.error && (
        <p className="field-error" role="alert" style={{ margin: "0 16px 10px" }}>
          <Icon name="warn" size={14} /> {form.error}
        </p>
      )}
      <div className="pos-form-actions">
        <button className="btn small" onClick={onDone}>
          Cancel
        </button>
        <button className="btn small primary" disabled={form.busy} onClick={() => void done()}>
          {item ? "Save" : "Add"}
        </button>
      </div>
    </div>
  );
}
