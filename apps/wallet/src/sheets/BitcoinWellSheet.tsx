import { useEffect, useState } from "react";
import { api } from "../api";
import type { BitcoinWellView, LightningAddress } from "../api/types";
import { confirmDialog } from "../components/Confirm";
import { Icon } from "../components/Icon";
import { Sheet, useBusy, useSecureScreen } from "../components/ui";
import { useWallet } from "../state/store";
import { useTrade } from "../state/trade";

const SELL_HOST = "sell.btcw.app";

/** One line of the e-Transfer details, with a button that copies it. */
function CopyRow({ label, value, shown, mono, what }: { label: string; value: string; shown?: string; mono?: boolean; what: string }) {
  const notify = useWallet((s) => s.notify);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      notify("ok", `${what} copied`);
    } catch {
      notify("error", "Couldn't copy. Open Edit to see and select it.");
    }
  };
  return (
    <div className="cell bw-row">
      <span className="grow bw-row-text">
        <span className="row-sub">{label}</span>
        <span className={`bw-row-value ${mono ? "num" : ""}`}>{shown ?? value}</span>
      </span>
      <button className="icon-button" aria-label={`Copy ${what.toLowerCase()}`} onClick={() => void copy()}>
        <Icon name="copy" size={19} />
      </button>
    </div>
  );
}

/** Buy: the e-Transfer details to copy into the bank, and the way to the bank. */
function Buy({ well, onEdit }: { well: BitcoinWellView; onEdit: () => void }) {
  const { accounts, open } = useWallet();
  const [busy, run] = useBusy();
  const spending = accounts.find((a) => a.rail === "spark");
  // The address Bitcoin Well must have on file for the sats to land here.
  const [address, setAddress] = useState<LightningAddress | null | undefined>(undefined);
  useEffect(() => {
    if (!spending) {
      setAddress(null);
      return;
    }
    let alive = true;
    api()
      .then((a) => a.lightningAddress(spending.id))
      .then((a) => alive && setAddress(a))
      .catch(() => alive && setAddress(null));
    return () => {
      alive = false;
    };
  }, [spending?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const openBank = () => run(async () => (await api()).bitcoinwellOpenBank());

  return (
    <>
      <ol className="fr-points bw-steps" aria-label="How buying works">
        <li>
          <span className="fr-point b" aria-hidden>
            <Icon name="copy" size={22} stroke={1.9} />
          </span>
          <span>Copy</span>
        </li>
        <li>
          <span className="fr-point c" aria-hidden>
            <Icon name="bank" size={24} stroke={1.9} />
          </span>
          <span>Send e-Transfer</span>
        </li>
        <li>
          <span className="fr-point a bw-filled" aria-hidden>
            <Icon name="bolt" size={22} />
          </span>
          <span>Sats arrive</span>
        </li>
      </ol>

      {well.sendTo ? (
        <div className="group">
          <CopyRow label="Send to" value={well.sendTo} mono what="Address" />
          {well.question && <CopyRow label="Security question" value={well.question} what="Question" />}
          {well.answer && <CopyRow label="Answer" value={well.answer} shown="••••••••••" mono what="Answer" />}
          {well.message && <CopyRow label="Message" value={well.message} mono what="Message" />}
        </div>
      ) : (
        <>
          <div className="group">
            <button className="cell" onClick={onEdit}>
              <span className="grow">Add your e-Transfer details</span>
              <Icon name="chevron" size={16} />
            </button>
          </div>
          <p className="group-note">They're on Bitcoin Well's Buy page, under Interac e-Transfer. Copy them in once and they stay here.</p>
        </>
      )}

      <div className="group">
        <div className="cell">
          <span className="grow">Arrives in</span>
          <span className="value bw-arrives">
            <i aria-hidden />
            {spending?.name ?? "Spending"}
          </span>
        </div>
        {address ? (
          <CopyRow label="At your Lightning address" value={address.address} mono what="Lightning address" />
        ) : (
          address === null &&
          spending && (
            <button className="cell" onClick={() => open({ name: "account", id: spending.id })}>
              <span className="grow">Get a Lightning address first</span>
              <Icon name="chevron" size={16} />
            </button>
          )
        )}
      </div>
      <p className="group-note">
        {address === null ? "Bitcoin Well sends what you buy to a Lightning address. Claim one in Spending, then save it in your Bitcoin Well account." : "Bitcoin Well sends what you buy to the Lightning address saved in your Bitcoin Well account. Make sure it's this one."}
      </p>

      {well.bankLink ? (
        <button className="btn primary block" disabled={busy} onClick={openBank}>
          Open banking app
          <Icon name="external" size={16} />
        </button>
      ) : (
        <button className="btn block" onClick={onEdit}>
          Add your bank's link
        </button>
      )}
      <p className="fr-note" style={{ textAlign: "center" }}>
        Send the e-Transfer from your bank with exactly these details.
      </p>
    </>
  );
}

/** Set up, or change: the welltag and what Bitcoin Well's buy page shows, typed in once. */
function Setup({ well, onSaved, onCancel }: { well: BitcoinWellView | null; onSaved: () => void; onCancel: () => void }) {
  const { saveWell, forgetWell } = useTrade();
  const { notify, close } = useWallet();
  const [welltag, setWelltag] = useState(well?.welltag ?? "");
  const [sendTo, setSendTo] = useState(well?.sendTo ?? "");
  const [question, setQuestion] = useState(well?.question ?? "");
  const [answer, setAnswer] = useState(well?.answer ?? "");
  const [message, setMessage] = useState(well?.message ?? "");
  const [bankLink, setBankLink] = useState(well?.bankLink ?? "");
  const [busy, run] = useBusy();
  // The security answer is on screen here: keep it out of screenshots. (The
  // buy page shows it as dots, so that one can be captured.)
  useSecureScreen(true);

  // A whole sell address pasted in: keep the name.
  const typeTag = (v: string) => {
    const t = v.replace(/\s/g, "").replace(/^lightning:/i, "").toLowerCase();
    setWelltag(t.endsWith(`@${SELL_HOST}`) ? t.slice(0, -(SELL_HOST.length + 1)) : t);
  };
  const ready = welltag.trim() !== "";
  const save = () =>
    run(async () => {
      await saveWell({ welltag, sendTo, question, answer, message, bankLink });
      notify("ok", well?.setUp ? "Saved" : "Bitcoin Well is set up");
      onSaved();
    });
  const openSite = () => run(async () => (await api()).bitcoinwellOpenSite());
  const remove = () =>
    run(async () => {
      if (!(await confirmDialog("Remove Bitcoin Well from this device? Your welltag and e-Transfer details are removed from the wallet. Your Bitcoin Well account isn't touched.", { ok: "Remove" }))) return;
      await forgetWell();
      notify("ok", "Bitcoin Well removed from this device");
      close();
    });
  const field = { autoComplete: "off", autoCapitalize: "off", autoCorrect: "off", spellCheck: false, style: { textAlign: "right" as const } };

  return (
    <Sheet
      title="Bitcoin Well"
      left={
        <button className="text-button" onClick={onCancel}>
          Cancel
        </button>
      }
      right={
        <button className="text-button strong" disabled={!ready || busy} onClick={save}>
          Save
        </button>
      }
    >
      <h2 className="fr-heading bw-heading">{well?.setUp ? "Your details" : "Set up once"}</h2>
      <p className="fr-note bw-lede">Copy these from your Bitcoin Well account. Nothing is sent to Bitcoin Well from here.</p>
      <button className="btn small bw-site" disabled={busy} onClick={openSite}>
        Open Bitcoin Well
        <Icon name="external" size={14} />
      </button>

      <p className="group-label">Selling</p>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Welltag</span>
          <input value={welltag} onChange={(e) => typeTag(e.target.value)} placeholder="yourwelltag" autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} maxLength={90} />
          <span className="value">@{SELL_HOST}</span>
        </label>
      </div>
      <p className="group-note">Your sell address, from Bitcoin Well's Sell page under Lightning. Sats paid to it are sold and sent to your bank by e-Transfer.</p>

      <p className="group-label">Buying</p>
      <div className="group">
        <label className="cell">
          <span className="grow">Send to</span>
          <input {...field} inputMode="email" placeholder="The e-Transfer address" maxLength={200} value={sendTo} onChange={(e) => setSendTo(e.target.value.trim())} />
        </label>
        <label className="cell">
          <span className="grow">Question</span>
          <input {...field} placeholder="Security question" maxLength={200} value={question} onChange={(e) => setQuestion(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">Answer</span>
          <input {...field} placeholder="Security answer" maxLength={200} value={answer} onChange={(e) => setAnswer(e.target.value)} />
        </label>
        <label className="cell">
          <span className="grow">Message</span>
          <input {...field} placeholder="If it asks for one" maxLength={200} value={message} onChange={(e) => setMessage(e.target.value)} />
        </label>
      </div>
      <p className="group-note">From Bitcoin Well's Buy page, under Interac e-Transfer. Leave these empty if you only sell.</p>

      <p className="group-label">Your bank</p>
      <div className="group">
        <label className="cell">
          <span className="grow">Link</span>
          <input {...field} inputMode="url" placeholder="Your bank's sign-in page" maxLength={600} value={bankLink} onChange={(e) => setBankLink(e.target.value.trim())} />
        </label>
      </div>
      <p className="group-note">For the "Open banking app" button. It opens this address: in your bank's app if the app takes its bank's links, otherwise in the browser.</p>

      <button className="btn primary block" disabled={!ready || busy} onClick={save}>
        {well?.setUp ? "Save changes" : "Save"}
      </button>
      <p className="fr-note" style={{ textAlign: "center" }}>
        Sealed on this device. Not backed up or synced.
      </p>
      {well?.setUp && (
        <button className="btn block bw-remove" disabled={busy} onClick={remove}>
          Remove Bitcoin Well from this device
        </button>
      )}
    </Sheet>
  );
}

/** Bitcoin Well: the buy details, or the set-up form. */
export function BitcoinWellSheet({ page }: { page?: "buy" | "setup" }) {
  const well = useTrade((s) => s.well);
  const close = useWallet((s) => s.close);
  const first = page === "buy" && well?.setUp ? "buy" : "setup";
  const [at, setAt] = useState<"buy" | "setup">(first);
  if (at === "setup" || !well?.setUp) {
    // Came here from the buy page: go back to it. Otherwise this was the way in.
    const back = first === "buy" && !!well?.setUp;
    // Set up on the way to buying: carry on to the details.
    return <Setup well={well} onSaved={() => (back || page === "buy" ? setAt("buy") : close())} onCancel={() => (back ? setAt("buy") : close())} />;
  }
  return (
    <Sheet
      title="Buy"
      right={
        <button className="text-button" onClick={() => setAt("setup")}>
          Edit
        </button>
      }
    >
      <Buy well={well} onEdit={() => setAt("setup")} />
    </Sheet>
  );
}
