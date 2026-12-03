import { useEffect, useState } from "react";
import { api } from "../api";
import type { GiftCard } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { CopyButton, Sheet, useBusy, useSecureScreen } from "../components/ui";
import { relativeTime } from "../format";
import { CardStrip, cardHas } from "../Spend";
import { cardColor, cardValue, useSpend } from "../state/spend";
import { useWallet } from "../state/store";

/** My cards: the ones in use, and the ones put away. */
export function CardsSheet() {
  const { open, notify } = useWallet();
  const { cards, view, refresh, importCards } = useSpend();
  const [tab, setTab] = useState<"active" | "archived">("active");
  const [busy, run] = useBusy();
  const active = cards.filter((c) => !c.archived);
  const archived = cards.filter((c) => c.archived);

  useEffect(() => {
    void refresh().catch(() => {});
  }, [refresh]);

  const restore = (c: GiftCard) =>
    run(async () => {
      await (await api()).cardArchive(c.id, false);
      await refresh();
    });
  const remove = (list: GiftCard[]) =>
    run(async () => {
      const what = list.length === 1 ? `the ${list[0].name} card` : `all ${list.length} archived cards`;
      const yes = await confirmDialog(`Delete ${what} for good? The code is removed from this wallet, its backup and your linked devices, and can't be brought back.`, { ok: "Delete", danger: true });
      if (!yes) return;
      const a = await api();
      for (const c of list) await a.cardDelete(c.id);
      await refresh();
      notify("ok", list.length === 1 ? "Card deleted" : "Cards deleted");
    });

  return (
    <Sheet
      title="My cards"
      left={
        <button className="icon-button" aria-label="Add a card" onClick={() => open({ name: "card-edit" })}>
          <Icon name="plus" size={20} stroke={2.2} />
        </button>
      }
    >
      <div className="segmented" role="group" aria-label="Which cards">
        <button aria-pressed={tab === "active"} onClick={() => setTab("active")}>
          Active{active.length ? ` · ${active.length}` : ""}
        </button>
        <button aria-pressed={tab === "archived"} onClick={() => setTab("archived")}>
          Archived{archived.length ? ` · ${archived.length}` : ""}
        </button>
      </div>

      {tab === "active" ? (
        <>
          {active.length ? (
            <div className="gift-list">
              {active.map((c) => (
                <CardStrip key={c.id} card={c} detail={`${cardHas(c)} · ${c.source === "bitrefill" ? "Bitrefill" : "Added by hand"} · ${relativeTime(c.addedAt)}`} onOpen={() => open({ name: "card", id: c.id })} />
              ))}
            </div>
          ) : (
            <p className="empty">No cards yet. Buy one from Bitrefill on the Spend screen, or add one you already have.</p>
          )}
          <div className="group" style={{ marginTop: 22 }}>
            <button className="cell" onClick={() => open({ name: "card-edit" })}>
              <span className="row-icon">
                <Icon name="plus" size={18} />
              </span>
              <span className="grow gift-lines">
                <span className="row-title">Add a card</span>
                <span className="row-sub">Type in a code, a PIN or the card's link</span>
              </span>
              <Icon name="chevron" size={16} />
            </button>
            {view?.signedIn && (
              <button className="cell" disabled={busy} onClick={() => run(() => importCards(false))}>
                <span className="row-icon">
                  <Icon name="down" size={18} />
                </span>
                <span className="grow gift-lines">
                  <span className="row-title">Bring in my Bitrefill cards</span>
                  <span className="row-sub">From your account's recent orders</span>
                </span>
                {busy ? <span className="spinner small" aria-hidden /> : <Icon name="chevron" size={16} />}
              </button>
            )}
          </div>
          <p className="group-note">Archive a card when it's used up: open it and choose Archive.</p>
        </>
      ) : (
        <>
          {archived.length ? (
            <>
              <div className="group">
                {archived.map((c) => (
                  <div className="cell" key={c.id}>
                    <button className="grow gift-lines" style={{ textAlign: "left" }} onClick={() => open({ name: "card", id: c.id })}>
                      <span className="row-title">{c.name}</span>
                      <span className="row-sub">{[cardValue(c), relativeTime(c.addedAt)].filter(Boolean).join(" · ")}</span>
                    </button>
                    <button className="text-button" disabled={busy} onClick={() => restore(c)}>
                      Restore
                    </button>
                    <button className="text-button danger" disabled={busy} onClick={() => remove([c])}>
                      Delete
                    </button>
                  </div>
                ))}
              </div>
              <p className="group-note">Archived cards are off the Spend screen but stay in your backup until you delete them.</p>
              {archived.length > 1 && (
                <button className="btn block danger-outline" disabled={busy} onClick={() => remove(archived)}>
                  Delete all archived cards
                </button>
              )}
            </>
          ) : (
            <p className="empty">Nothing archived.</p>
          )}
        </>
      )}
    </Sheet>
  );
}

/** A secret shown as text with a copy button; dots while balances are hidden. */
function Secret({ label, value }: { label: string; value: string }) {
  const hidden = useWallet((s) => s.hideBalances);
  const [shown, setShown] = useState(false);
  const masked = hidden && !shown;
  return (
    <div className="cell gift-secret">
      <span className="gift-secret-label">{label}</span>
      <span className="grow gift-code" data-no-tap>
        {masked ? "••••  ••••  ••••" : value}
      </span>
      {masked ? (
        <button className="btn small" onClick={() => setShown(true)}>
          Show
        </button>
      ) : (
        <CopyButton text={value.replace(/\s+/g, "")} sensitive />
      )}
    </div>
  );
}

/** One saved card: what to show at the till, and putting it away. */
export function CardSheet({ id }: { id: string }) {
  const { open, close, notify } = useWallet();
  const card = useSpend((s) => s.cards.find((c) => c.id === id));
  const refresh = useSpend((s) => s.refresh);
  const [busy, run] = useBusy();
  // A code is as good as money: keep it out of screenshots and the app switcher.
  useSecureScreen(true);

  useEffect(() => {
    void refresh().catch(() => {});
  }, [refresh]);

  if (!card) {
    return (
      <Sheet title="Gift card">
        <p className="empty">This card isn't in the wallet any more.</p>
      </Sheet>
    );
  }
  const extras = Object.entries(card.extra ?? {});
  const archive = (archived: boolean) =>
    run(async () => {
      const reached = await (await api()).cardArchive(card.id, archived);
      await refresh();
      const too = reached === "bitrefill" ? ", here and in your Bitrefill account" : "";
      notify("ok", archived ? `Archived${too}. It's under Archived in My cards.` : `Back among your active cards${too}`);
      if (archived) open({ name: "cards" });
    });
  const remove = () =>
    run(async () => {
      const yes = await confirmDialog(`Delete the ${card.name} card for good? The code is removed from this wallet, its backup and your linked devices, and can't be brought back. If it may still have money on it, archive it instead.`, { ok: "Delete", danger: true });
      if (!yes) return;
      await (await api()).cardDelete(card.id);
      await refresh();
      notify("ok", "Card deleted");
      close();
    });

  return (
    <Sheet
      title="Gift card"
      left={
        <button className="text-button" onClick={() => open({ name: "cards" })}>
          <Icon name="back" size={18} /> My cards
        </button>
      }
    >
      <div className="gift-hero" style={{ ["--shop" as string]: cardColor(card.name) }}>
        <div>
          <div className="gift-hero-name">{card.name}</div>
          <div className="gift-hero-sub">
            {card.source === "bitrefill" ? "From Bitrefill" : "Added by hand"} · {relativeTime(card.addedAt)}
            {card.archived ? " · Archived" : ""}
          </div>
        </div>
        <div className="gift-hero-value num">{cardValue(card) || " "}</div>
      </div>

      {(card.code || card.pin) && (
        <div className="group">
          {card.code && <Secret label="Code" value={card.code} />}
          {card.pin && <Secret label="PIN" value={card.pin} />}
        </div>
      )}
      {card.link && (
        <>
          <button className={`btn block ${card.code ? "" : "primary"}`} onClick={() => run(async () => (await api()).cardOpenLink(card.id))}>
            <Icon name="external" size={18} />
            Open the card's page
          </button>
          <p className="group-note" style={{ marginTop: 8 }}>
            {card.code ? "The shop's own page for this card, in your browser." : "This card is used from the shop's own page, which opens in your browser. If it shows a code there, you can save it here with Edit."}
          </p>
        </>
      )}

      {card.instructions && (
        <>
          <p className="group-label">How it's used</p>
          <p className="gift-text">{card.instructions}</p>
        </>
      )}
      {extras.length > 0 && (
        <>
          <p className="group-label" style={{ marginTop: 16 }}>
            Details
          </p>
          <div className="group">
            {extras.map(([k, v]) => (
              <div className="cell gift-detail" key={k}>
                <span className="gift-secret-label">{k.replace(/[_-]+/g, " ").replace(/^./, (c) => c.toUpperCase())}</span>
                <span className="gift-detail-value" data-no-tap>
                  {v}
                </span>
              </div>
            ))}
          </div>
        </>
      )}

      <div className="gift-actions">
        <button className="btn" disabled={busy} onClick={() => open({ name: "card-edit", id: card.id })}>
          <Icon name="edit" size={18} />
          Edit
        </button>
        <button className="btn" disabled={busy} onClick={() => archive(!card.archived)}>
          <Icon name="archive" size={18} />
          {card.archived ? "Restore" : "Archive"}
        </button>
        <button className="btn danger-outline" disabled={busy} onClick={remove}>
          <Icon name="trash" size={18} />
          Delete
        </button>
      </div>
      <p className="group-note" style={{ textAlign: "center", margin: "12px 4px 0" }}>
        Saved with your wallet backup and on your linked devices. Archive it when it's used up.
      </p>
    </Sheet>
  );
}

/** Type in a card, or correct one. */
export function CardEditSheet({ id }: { id?: string }) {
  const { open } = useWallet();
  const existing = useSpend((s) => (id ? s.cards.find((c) => c.id === id) : undefined));
  const refresh = useSpend((s) => s.refresh);
  const [name, setName] = useState(existing?.name ?? "");
  const [value, setValue] = useState(existing?.value ?? "");
  const [currency, setCurrency] = useState(existing?.currency ?? useWallet.getState().currency);
  const [code, setCode] = useState(existing?.code ?? "");
  const [pin, setPin] = useState(existing?.pin ?? "");
  const [link, setLink] = useState(existing?.link ?? "");
  const [busy, run] = useBusy();
  useSecureScreen(true);

  const ready = name.trim() !== "" && (code.trim() !== "" || pin.trim() !== "" || link.trim() !== "");
  const save = () =>
    run(async () => {
      const card = await (await api()).cardSave({ id, name, value, currency: value.trim() ? currency : undefined, code, pin, link });
      await refresh();
      open({ name: "card", id: card.id });
    });
  const field = { autoComplete: "off", autoCapitalize: "off", spellCheck: false, style: { textAlign: "right" as const } };

  return (
    <Sheet
      title={id ? "Edit card" : "Add a card"}
      left={
        <button className="text-button" onClick={() => open(id ? { name: "card", id } : { name: "cards" })}>
          Cancel
        </button>
      }
      right={
        <button className="text-button strong" disabled={!ready || busy} onClick={save}>
          Save
        </button>
      }
    >
      <div className="group">
        <label className="cell">
          <span className="grow">Shop</span>
          <input {...field} autoCapitalize="words" placeholder="Where it's used" maxLength={60} value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">Value</span>
          <input {...field} inputMode="decimal" placeholder="Optional" maxLength={12} value={value} onChange={(e) => setValue(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">Currency</span>
          <input {...field} autoCapitalize="characters" placeholder="CAD" maxLength={3} value={currency} onChange={(e) => setCurrency(e.target.value.toUpperCase())} />
        </label>
      </div>
      <div className="group">
        <label className="cell">
          <span className="grow">Code</span>
          <input {...field} className="gift-code" placeholder="The card's number or code" maxLength={120} value={code} onChange={(e) => setCode(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">PIN</span>
          <input {...field} className="gift-code" placeholder="If it has one" maxLength={40} value={pin} onChange={(e) => setPin(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">Link</span>
          <input {...field} inputMode="url" placeholder="https://… (the card's own page)" maxLength={600} value={link} onChange={(e) => setLink(e.target.value.trim())} />
        </label>
      </div>
      <p className="group-note">A card needs at least a code, a PIN or a link. Everything here is saved encrypted with your wallet.</p>
      <button className="btn primary block" disabled={!ready || busy} onClick={save}>
        {id ? "Save changes" : "Save to My cards"}
      </button>
    </Sheet>
  );
}
