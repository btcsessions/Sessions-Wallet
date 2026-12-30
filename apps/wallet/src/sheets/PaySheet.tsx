import { readClipboard } from "../clipboard";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { AccountInfo, Execution, FeePriority, Leg, PaymentRequest, Plan, Prepared, PrivateQuote, SpendStyle } from "../api/types";
import { MintPicker, SpeedSwitch, defaultSpeed, privateCapable, usePrivateHub, type Speed } from "../components/PrivateLightning";
import { Icon } from "../components/Icon";
import { ScanButton, scanText } from "../components/Scanner";
import { AmountInput, FeePicker, HoldButton, QuoteNotes, Sheet, SpendStyleSwitch, feeEta, useBusy, useFeeRates } from "../components/ui";
import { Dropdown, accountOptions } from "../components/Dropdown";
import { CoinList } from "../components/Coins";
import { METHOD_LABEL, errorText, formatFiat, formatSats, held } from "../format";
import { useWallet, type SheetName } from "../state/store";
import { useTrade } from "../state/trade";
import { usePrivateOffered } from "../state/ecash";
import { RoutePreview } from "./RoutePreview";
import { activeAccounts } from "../modules/AccountModule";
import { SignStep } from "./SignStep";
import { ContactAvatar, ContactForm } from "./ContactsSheet";
import { SuccessCheck } from "../components/SuccessCheck";
import { findContact, searchContacts } from "../state/contacts";

type Step = "input" | "amount" | "review" | "sign" | "done";

function describe(r: PaymentRequest): string {
  switch (r.type) {
    case "unified":
      return `Bitcoin or Lightning`;
    case "bitcoinAddress":
      return `Bitcoin address ${r.address.slice(0, 8)}…${r.address.slice(-6)}`;
    case "lightningAddress":
      return r.address;
    case "liquidAddress":
      return `Liquid address ${r.address.slice(0, 8)}…${r.address.slice(-6)}`;
    case "silentPayment":
      return `Silent payment address ${r.address.slice(0, 8)}…${r.address.slice(-6)}`;
    default:
      return METHOD_LABEL[r.type];
  }
}

/** First step is an on-chain send from an on-chain account? Then privacy style applies. */
export function onchainAccountLeg(plan: Plan, accounts: AccountInfo[]): boolean {
  const first = plan.legs[0];
  return onchainLeg(first) && accounts.find((a) => a.id === first.from)?.rail === "onchain" && first.type !== "viaSwap";
}

/** Leg on-chain? Then fee choice matters. */
export function onchainLeg(l: Leg): boolean {
  return (
    (l.type === "toExternal" && (l.request.type === "bitcoinAddress" || l.request.type === "silentPayment")) ||
    (l.type === "toAccount" && l.method === "bitcoinAddress") ||
    (l.type === "viaSwap" && l.payMethod === "bitcoinAddress")
  );
}

/** A Bitcoin Well bill being paid: the pay sheet starts at the review and notes the payment against the payee once it is sent. */
export interface BillBeingPaid {
  payee: string;
  name: string;
  sats: number;
  fiatCents: number | null;
  currency: string;
  /** What a bitcoin costs right now in each currency the wallet prices (CAD always among them when it could be had). */
  rates?: Record<string, number>;
}

export function PaySheet({ prefill, from: initialFrom, bill, returnTo }: { prefill?: string; from?: string; bill?: BillBeingPaid; returnTo?: { done: SheetName; cancel: SheetName } }) {
  const { accounts, close, notify, refresh, price, currency, open } = useWallet();
  const contacts = useWallet((s) => s.synced.contacts);
  const [step, setStep] = useState<Step>("input");
  const [saveContact, setSaveContact] = useState(false);
  const [input, setInput] = useState(prefill ?? "");
  const [request, setRequest] = useState<PaymentRequest | null>(null);
  const [fixedAmount, setFixedAmount] = useState<number | null>(null);
  const [parseError, setParseError] = useState<string | null>(null);
  const [amount, setAmount] = useState<number | null>(null);
  const [from, setFrom] = useState<string | null>(initialFrom ?? null);
  const [fee, setFee] = useState<FeePriority>("normal");
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  // Basic mode is always Efficient; advanced starts from the user's default.
  const [style, setStyle] = useState<SpendStyle>(advanced ? (useWallet.getState().layout?.spendStyle ?? "efficient") : "efficient");
  /** Why Private can't be used for this payment, once we've found out. */
  const [privateBlocked, setPrivateBlocked] = useState<string | null>(null);
  /** "All": fees come out of the amount, which is tuned once fees are known. */
  const [all, setAll] = useState(false);
  const allRef = useRef(false);
  allRef.current = all;
  const tunes = useRef(0);
  const rates = useFeeRates();
  // Coin control and labels (Advanced, on-chain accounts).
  const [coinMode, setCoinMode] = useState<"auto" | "manual">("auto");
  const [coins, setCoins] = useState<Map<string, number>>(new Map());
  const [label, setLabel] = useState("");
  const [labelSent, setLabelSent] = useState("");
  const coinSum = [...coins.values()].reduce((x, y) => x + y, 0);
  const manual = coinMode === "manual" && coins.size > 0;
  /** What "All" can spend: the chosen coins, or the whole account. */
  const pool = (payer: AccountInfo | undefined) => (manual ? coinSum : payer ? held(payer) : 0);
  const [plan, setPlan] = useState<Plan | null>(null);
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  /** "All" from an on-chain account: the wallet sweeps it exactly, no tuning needed. */
  const payerRail = accounts.find((x) => x.id === from)?.rail;
  const drain = all && payerRail === "onchain" && style !== "private";
  const [planError, setPlanError] = useState<string | null>(null);
  const [paused, setPaused] = useState<Execution | null>(null);
  const [busy, run] = useBusy();
  const layout = useWallet((s) => s.layout);
  const payers = useMemo(() => activeAccounts(accounts, layout).filter((a) => a.pays.length > 0 || a.id === initialFrom), [accounts, layout, initialFrom]);

  // Private Lightning (Advanced): Spending pays through the ecash mint.
  const [speed, setSpeed] = useState<Speed>(defaultSpeed);
  const hub = usePrivateHub();
  const privatePayer = from ? accounts.find((a) => a.id === from && a.rail === "spark") : payers.find((a) => a.rail === "spark");
  const privateOffered = usePrivateOffered();
  const canPrivate = advanced && privateOffered && !all && privateCapable(request) && !!privatePayer;
  const isPrivate = canPrivate && speed === "private";
  const [privateQuote, setPrivateQuote] = useState<PrivateQuote | null>(null);
  const [privateRound, setPrivateRound] = useState(0);

  // Parse as the user types/pastes.
  useEffect(() => {
    if (!input.trim()) {
      setRequest(null);
      setParseError(null);
      return;
    }
    let alive = true;
    api()
      .then((a) => a.parse(input))
      .then((r) => alive && (setRequest(r.request), setFixedAmount(r.amountSat), setParseError(null)))
      .catch((e) => alive && (setRequest(null), setFixedAmount(null), setParseError(errorText(e))));
    return () => {
      alive = false;
    };
  }, [input]);

  // Re-plan and re-price whenever the inputs on the review screen change.
  useEffect(() => {
    if (step !== "review" || !amount || isPrivate) return;
    let alive = true;
    setPrepared(null);
    setPlanError(null);
    (async () => {
      try {
        const a = await api();
        const p = await a.planPayment(input, amount, from);
        if (!alive) return;
        setPlan(p);
        const spend = labelSent || manual || drain ? { label: labelSent || null, coins: manual ? [...coins.keys()] : null, sendMax: drain } : undefined;
        const prep = await a.prepare(p, fee, style, spend);
        if (!alive) return;
        setPrepared(prep);
        // Show what actually arrives once the fee is taken out.
        if (drain && prep.amountSat !== amount) setAmount(prep.amountSat);
      } catch (e) {
        if (!alive) return;
        if (style === "private") {
          // Private isn't possible here: fall back to Efficient and say why on tap.
          setPrivateBlocked(errorText(e));
          setStyle("efficient");
          return;
        }
        const payer = accounts.find((x) => x.id === from);
        if (allRef.current && !drain && payer && tunes.current < 5) {
          tunes.current += 1;
          const need = /need ([\d,]+)/i.exec(errorText(e))?.[1];
          const over = need && !manual ? Number(need.replace(/,/g, "")) - pool(payer) : Math.ceil(amount * 0.01);
          setAmount(Math.max(1, amount - Math.max(1, over)));
          return;
        }
        setPlanError(errorText(e));
      }
    })();
    return () => {
      alive = false;
    };
  }, [step, input, amount, from, fee, style, coins, coinMode, labelSent, isPrivate]); // eslint-disable-line react-hooks/exhaustive-deps

  // Private: price the hop through the mint instead.
  useEffect(() => {
    if (step !== "review" || !amount || !isPrivate || !hub || !privatePayer) return;
    let alive = true;
    setPrivateQuote(null);
    setPlanError(null);
    api()
      .then((a) => a.privatePayPrepare(input, amount, privatePayer.id, hub.id))
      .then((q) => alive && setPrivateQuote(q))
      .catch((e) => alive && setPlanError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [step, input, amount, isPrivate, hub?.id, privatePayer?.id, privateRound]); // eslint-disable-line react-hooks/exhaustive-deps

  // Sending everything: shrink the amount until amount + fees is exactly the balance.
  useEffect(() => {
    const payer = accounts.find((x) => x.id === from);
    if (!all || drain || !prepared || !payer || !amount) return;
    const over = prepared.quote.amountSat + prepared.quote.feeSat - pool(payer);
    if ((over > 0 || over < -3) && tunes.current < 5) {
      tunes.current += 1;
      setAmount(Math.max(1, amount - over));
    }
  }, [all, prepared, from, amount]); // eslint-disable-line react-hooks/exhaustive-deps

  // A new speed or account re-fits "All".
  useEffect(() => {
    tunes.current = 0;
  }, [fee, from, style, coins, coinMode]);

  // Coins belong to one account.
  useEffect(() => {
    setCoins(new Map());
    setCoinMode("auto");
  }, [from]);

  // "All" with chosen coins sends exactly those coins.
  useEffect(() => {
    if (all && manual) {
      tunes.current = 0;
      setAmount(coinSum);
    }
  }, [all, manual, coinSum]);

  // Privacy only matters per account.
  useEffect(() => {
    setPrivateBlocked(null);
  }, [from]);

  const isToken = request?.type === "cashuToken";
  const contact = request?.type === "lightningAddress" ? findContact(contacts, request.address) : undefined;
  const to = (r: PaymentRequest) => (contact ? `${contact.label} (${describe(r)})` : describe(r));
  // Typing a name finds the contact; an empty box shows them all.
  const contactMatches = request ? [] : searchContacts(contacts, input).slice(0, input.trim() ? 4 : 12);

  async function paste() {
    try {
      const text = (await readClipboard()).trim();
      if (text) setInput(text);
      else notify("error", "There's nothing to paste");
    } catch {
      notify("error", "Couldn't read the clipboard. Paste into the box instead.");
    }
  }

  // A bill comes with its address and amount already set (and checked, on
  // the Bitcoin Well screens): straight to the review.
  useEffect(() => {
    if (bill && request && fixedAmount && step === "input") {
      setAmount(fixedAmount);
      setStep("review");
    }
  }, [bill, request, fixedAmount, step]);
  // Closed by any route, a payment made for another screen goes back to it.
  const leave = returnTo ? () => open(returnTo.cancel) : undefined;
  const backToBill = () => bill && open({ name: "bitcoinwell", page: "pay", payee: bill.payee });
  /** Keep what was sent to the payee, for its history. A failure here must not look like a failed payment. */
  const noteBill = async (payment: string | null) => {
    if (!bill) return;
    const payer = accounts.find((a) => a.id === from) ?? accounts.find((a) => a.id === plan?.legs[0]?.from);
    try {
      const sats = amount ?? bill.sats;
      const fiat = Object.fromEntries(Object.entries(bill.rates ?? {}).filter(([, p]) => p > 0).map(([c, p]) => [c, Math.round((sats / 1e8) * p * 100)]));
      await useTrade.getState().billPaid({ payee: bill.payee, sats, fiatCents: bill.fiatCents, currency: bill.currency, account: payer?.id ?? "", accountName: payer?.name ?? "", payment, fiat });
    } catch {
      notify("error", "Sent, but it couldn't be added to this payee's history. It is in the account's own activity.");
    }
  };

  function next() {
    if (!request) return;
    if (fixedAmount) {
      setAmount(fixedAmount);
      setStep("review");
    } else {
      setStep("amount");
    }
  }

  const send = () =>
    run(async () => {
      if (!prepared) return;
      const ex = await (await api()).confirm(prepared, fee);
      await refresh();
      if (ex.awaitingSignature) {
        setPaused(ex);
        setStep("sign");
      } else {
        await noteBill(ex.payments.filter((p) => p.direction === "outgoing").at(-1)?.id ?? null);
        // A payment made for another screen (a RoboSats bond or hold) goes
        // straight back to it: "Sent" would be the wrong word for a hold.
        if (returnTo) open(returnTo.done);
        else setStep("done");
      }
    });

  const sendPrivate = () =>
    run(async () => {
      if (!privateQuote) return;
      try {
        await (await api()).privatePay(privateQuote.id);
      } catch (e) {
        // A quote is single use: price it again before another try.
        setPrivateRound((n) => n + 1);
        await refresh();
        throw e;
      }
      await refresh();
      // A bill paid privately is a bill paid: it belongs in its payee's history too (0.1.117).
      await noteBill(null);
      setStep("done");
    });

  const redeem = () =>
    run(async () => {
      const p = await (await api()).redeem(input, null);
      await refresh();
      notify("ok", `Received ${formatSats(p.amountSat)} sats`);
      close();
    });

  if (step === "done") {
    const newAddress = request?.type === "lightningAddress" && !contact ? request.address : null;
    return (
      <Sheet onClose={leave} title="Sent">
        <div className="center-screen" style={{ minHeight: 0, padding: "28px 0", textAlign: "center" }}>
          <div style={{ margin: "0 auto 14px" }}>
            <SuccessCheck size={84} />
          </div>
          <div className="big-stat num received-amount">{formatSats(amount ?? 0)} sats</div>
          <p className="balance-sub received-amount">{bill ? `to ${bill.name}` : request ? to(request) : ""}</p>
        </div>
        {bill && <p className="group-note" style={{ textAlign: "center", marginBottom: 16 }}>Bitcoin Well pays the bill once this confirms. Allow 3 business days to reach the biller.</p>}
        {newAddress && saveContact && <ContactForm address={newAddress} onDone={() => setSaveContact(false)} />}
        {newAddress && !saveContact && (
          <button className="btn block" style={{ marginBottom: 10 }} onClick={() => setSaveContact(true)}>
            <Icon name="user" size={16} /> Save as a contact
          </button>
        )}
        <button className="btn primary block" onClick={() => (bill ? open({ name: "bitcoinwell", page: "payee", payee: bill.payee }) : close())}>
          Done
        </button>
      </Sheet>
    );
  }

  if (step === "sign" && paused) {
    return <SignStep paused={paused} fee={fee} onDone={() => void noteBill(null).then(() => setStep("done"))} />;
  }

  if (bill && step === "input") {
    return (
      <Sheet
        onClose={leave}
        title={`Pay ${bill.name}`}
        left={
          <button className="text-button" onClick={backToBill}>
            Back
          </button>
        }
      >
        <p className="empty" role={parseError ? "alert" : undefined}>
          {parseError ?? "One moment…"}
        </p>
      </Sheet>
    );
  }

  if (step === "amount") {
    const payer = accounts.find((a) => a.id === from);
    return (
      <Sheet
        onClose={leave}
        title="Amount"
        left={
          <button className="text-button" onClick={() => setStep("input")}>
            Back
          </button>
        }
        right={
          <button className="text-button strong" disabled={!amount} onClick={() => setStep("review")}>
            Next
          </button>
        }
      >
        <AmountInput value={amount || null} onChange={(v) => (setAll(false), setAmount(v))} autoFocus max={payer ? held(payer) : undefined} />
        <div className="quick-amounts">
          {[1_000, 10_000, 100_000].map((v) => (
            <button key={v} className="chip num" onClick={() => (setAll(false), setAmount(v))}>
              {formatSats(v)}
            </button>
          ))}
          <button
            className="chip"
            aria-pressed={all}
            onClick={() => {
              // "All" needs a source: the chosen account, else the one holding the most.
              const src = payer ?? [...payers].sort((x, y) => held(y) - held(x))[0];
              if (!src) return;
              tunes.current = 0;
              setFrom(src.id);
              setAll(true);
              setAmount(held(src));
            }}
          >
            All
          </button>
        </div>
        {all && payer && <p className="group-note" style={{ textAlign: "center", margin: "-6px 0 16px" }}>Everything in {payer.name}. Fees are taken from this amount.</p>}
        <button className="btn primary block" disabled={!amount} onClick={() => setStep("review")}>
          Review
        </button>
      </Sheet>
    );
  }

  if (step === "review" && request) {
    const showFees = plan ? plan.legs.some(onchainLeg) : false;
    const total = prepared ? prepared.quote.amountSat + prepared.quote.feeSat : null;
    return (
      <Sheet
        onClose={leave}
        title="Review"
        left={
          <button className="text-button" onClick={() => (bill ? backToBill() : setStep(fixedAmount ? "input" : "amount"))}>
            Back
          </button>
        }
        right={
          <button className="text-button" onClick={leave ?? close}>
            Cancel
          </button>
        }
      >
        <div className="amount-entry" style={{ paddingTop: 4 }}>
          <div className="big-stat num" style={{ fontSize: 44 }}>
            {formatSats(amount ?? 0)} <span className="balance-unit">sats</span>
          </div>
          <div className="balance-sub">{bill ? `to ${bill.name}, a Bitcoin Well bill` : `to ${to(request)}`}</div>
          {request.type === "silentPayment" && (
            <p className="group-note" style={{ margin: "10px auto 0", maxWidth: 320, textAlign: "center" }}>
              {(() => {
                const payer = accounts.find((x) => x.id === (plan?.legs[0]?.from ?? from));
                const oneTime = "a one-time on-chain address only the recipient can recognise";
                if (!plan || !payer) return `Paid to ${oneTime}.`;
                // A second step: this account can't pay a reusable address itself
                // (its keys aren't on this device), so Spending does.
                if (plan.legs.length > 1 && payer.rail === "onchain") return `${payer.name}'s keys aren't on this device, which paying a reusable address needs. So this goes through Spending, which pays ${oneTime}.`;
                if (payer.rail === "onchain") return `Sent straight from ${payer.name}, in one transaction, to ${oneTime}.`;
                return `Sent from ${payer.name} to ${oneTime}.`;
              })()}
            </p>
          )}
          {(request.type === "bitcoinAddress" || request.type === "liquidAddress" || request.type === "silentPayment") && (
            // The whole address, in groups of four, to check against where it came from.
            <p className="mono" aria-label="Full address" style={{ margin: "10px auto 0", maxWidth: 300, fontSize: 14, lineHeight: 1.6, wordSpacing: 4, textAlign: "center", color: "var(--label-2)" }}>
              {request.address.match(/.{1,4}/g)?.join(" ")}
            </p>
          )}
        </div>

        <div className="group">
          <Dropdown
            label="Send from"
            value={from ?? "auto"}
            onChange={(v) => {
              tunes.current = 0;
              if (all && v !== "auto") {
                const src = accounts.find((a) => a.id === v);
                if (src) setAmount(held(src));
              }
              if (v === "auto") setAll(false);
              setFrom(v === "auto" ? null : v);
            }}
            options={[{ value: "auto", label: "Best account", detail: "Cheapest way to pay", color: "var(--label-2)", icon: <Icon name="bolt" size={14} /> }, ...accountOptions(payers)]}
          />
        </div>
        {all && <p className="group-note" style={{ margin: "-12px 16px 16px" }}>Sending everything. Fees are taken from the amount.</p>}

        {canPrivate && <SpeedSwitch value={speed} onChange={setSpeed} />}

        {isPrivate ? (
          <PrivateReview amount={amount ?? 0} payer={privatePayer!} quote={privateQuote} error={planError} busy={busy} onSend={sendPrivate} />
        ) : (
          <>
        {planError ? (
          <p className="notice">{planError}</p>
        ) : plan ? (
          <RoutePreview plan={plan} />
        ) : (
          <p className="empty">Finding the best route…</p>
        )}

        {showFees && <FeePicker value={fee} onChange={setFee} rates={rates} />}

        {advanced && plan && onchainAccountLeg(plan, accounts) && <SpendStyleSwitch value={style} onChange={setStyle} unavailable={privateBlocked} payjoin={!!prepared?.quote.payjoin} />}

        {advanced && from && plan && onchainAccountLeg(plan, accounts) && (
          <>
            <p className="group-label">Coins</p>
            <div className="segmented" style={{ marginBottom: 8 }}>
              <button aria-pressed={coinMode === "auto"} onClick={() => setCoinMode("auto")}>
                Automatic
              </button>
              <button aria-pressed={coinMode === "manual"} onClick={() => setCoinMode("manual")}>
                {manual ? `${coins.size} chosen · ${formatSats(coinSum)}` : "Choose coins"}
              </button>
            </div>
            {coinMode === "manual" && (
              <CoinList
                account={from}
                selected={new Set(coins.keys())}
                onToggle={(u) =>
                  setCoins((m) => {
                    const n = new Map(m);
                    if (n.has(u.outpoint)) n.delete(u.outpoint);
                    else n.set(u.outpoint, u.amountSat);
                    return n;
                  })
                }
              />
            )}
          </>
        )}

        {advanced && from && plan && plan.legs[0] && accounts.find((a) => a.id === plan.legs[0].from)?.rail === "onchain" && (
          <div className="group">
            <label className="cell">
              <span className="grow">Label</span>
              <input
                value={label}
                placeholder="Only you see this"
                maxLength={80}
                style={{ textAlign: "right" }}
                onChange={(e) => setLabel(e.target.value)}
                onBlur={() => setLabelSent(label.trim())}
              />
            </label>
          </div>
        )}

        {prepared && <QuoteNotes notes={prepared.quote.notes} payjoin={prepared.quote.payjoin} />}
        {prepared && <QuoteParts parts={prepared.quote.parts} />}

        {prepared && (
          <div className="group">
            <div className="cell">
              <span className="grow">Fee</span>
              <span className="value num">
                {formatSats(prepared.quote.feeSat)} sats{showFees && feeEta(fee, rates) ? ` · ${feeEta(fee, rates)}` : ""}
              </span>
            </div>
            {prepared.swapFeeSat > 0 && (
              <div className="cell">
                <span className="grow">Swap fee</span>
                <span className="value num">{formatSats(prepared.swapFeeSat)} sats</span>
              </div>
            )}
            {prepared.hopsAfter > 0 && (
              <div className="cell">
                <span className="grow">Extra hop</span>
                <span className="value">A few sats more</span>
              </div>
            )}
            <div className="cell">
              <span className="grow" style={{ fontWeight: 600 }}>
                Total
              </span>
              <span className="num" style={{ fontWeight: 600, textAlign: "right" }}>
                {formatSats(total!)} sats
                <div className="row-sub">{formatFiat(total!, price, currency)}</div>
              </span>
            </div>
          </div>
        )}

        <HoldButton disabled={!prepared || busy} onConfirm={send}>
          {busy ? "Sending…" : prepared?.quote.needsSignature ? "Hold to prepare for signing" : "Hold to send"}
        </HoldButton>
          </>
        )}
      </Sheet>
    );
  }

  // Step: input
  return (
    <Sheet onClose={leave} title="Send">
      <p className="group-label">Send to</p>
      <div className="group">
        <label className="cell">
          <span className="visually-hidden">Address, invoice or Lightning address</span>
          <textarea
            autoFocus
            value={input}
            onChange={(e) => setInput(e.target.value)}
            placeholder="Bitcoin or Liquid address, Lightning invoice, Lightning address, or ecash token"
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
          />
        </label>
      </div>
      {parseError && input.trim().length > 6 && <p className="field-error">{parseError}</p>}
      {request && !isToken && (
        <p className="group-note">
          <Icon name="check" size={14} /> {to(request)}
        </p>
      )}

      <div style={{ display: "flex", gap: 10, marginBottom: 22 }}>
        <button className="btn small" onClick={paste}>
          <Icon name="paste" size={16} />
          Paste
        </button>
        <ScanButton
          hint="Scan a bitcoin address, Lightning invoice or ecash token."
          onResult={(r) =>
            scanText(r)
              .then(setInput)
              .catch(() => notify("error", "That QR code isn't a payment. Try a bitcoin address or Lightning invoice."))
          }
        />
      </div>

      {contactMatches.length > 0 && (
        <>
          <p className="group-label">Contacts</p>
          <div className="contact-chips">
            {contactMatches.map((c) => (
              <button key={c.id} className="contact-chip" onClick={() => setInput(c.address)} aria-label={`Pay ${c.label}`}>
                <ContactAvatar contact={c} size={48} />
                <span>{c.label}</span>
              </button>
            ))}
            {!input.trim() && (
              <button className="contact-chip add" onClick={() => open({ name: "contacts" })} aria-label="Manage contacts">
                <span className="contact-avatar" style={{ width: 48, height: 48 }}>
                  <Icon name="edit" size={18} />
                </span>
                <span>Edit</span>
              </button>
            )}
          </div>
        </>
      )}

      {isToken ? (
        <>
          <p className="notice">This is an ecash token. Receiving it moves the sats into your ecash account for that mint.</p>
          <button className="btn primary block" disabled={busy} onClick={redeem}>
            {busy ? "Receiving…" : "Receive ecash"}
          </button>
        </>
      ) : (
        <button className="btn primary block" disabled={!request} onClick={next}>
          Next
        </button>
      )}
    </Sheet>
  );
}

/** Review for a private Lightning payment: route through the mint, the most it can cost, send. */
function PrivateReview({ amount, payer, quote, error, busy, onSend }: { amount: number; payer: AccountInfo; quote: PrivateQuote | null; error: string | null; busy: boolean; onSend: () => void }) {
  const hub = usePrivateHub();
  const { price, currency } = useWallet();
  if (!hub) return <MintPicker />;
  const total = quote ? amount + quote.maxFeeSat : null;
  return (
    <>
      <div className="group">
        <div className="cell">
          <span className="grow">
            Route
            <div className="row-sub">
              {payer.name} → {hub.name} → recipient
            </div>
          </span>
        </div>
        {quote && (
          <>
            <div className="cell">
              <span className="grow">Fee</span>
              <span className="value num">Up to {formatSats(quote.maxFeeSat)} sats</span>
            </div>
            <div className="cell">
              <span className="grow" style={{ fontWeight: 600 }}>
                Total
              </span>
              <span className="num" style={{ fontWeight: 600, textAlign: "right" }}>
                Up to {formatSats(total!)} sats
                <div className="row-sub">{formatFiat(total!, price, currency)}</div>
              </span>
            </div>
          </>
        )}
      </div>
      {error ? <p className="notice">{error}</p> : !quote ? <p className="empty">Pricing the private route…</p> : <p className="group-note">Any fee the mint doesn't use stays in {hub.name}.</p>}
      <HoldButton disabled={!quote || busy} onConfirm={onSend}>
        {busy ? "Sending privately…" : "Hold to send privately"}
      </HoldButton>
    </>
  );
}

/** An ecash wallet paying from more than one mint: one quiet line, the split behind Show. */
function QuoteParts({ parts }: { parts?: { source: string; amountSat: number; feeSat: number }[] }) {
  const [open, setOpen] = useState(false);
  if (!parts || parts.length < 2) return null;
  return (
    <div className="quote-parts">
      <button className="quote-parts-line" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="swap" size={16} />
        <span className="grow">Paid from {parts.length} mints as one payment</span>
        <span className="text-button strong">{open ? "Hide" : "Show"}</span>
      </button>
      {open && (
        <ul className="quote-parts-list">
          {parts.map((p) => (
            <li key={p.source}>
              <span className="grow">{p.source.replace(/^mint\./, "")}</span>
              <span className="mint-sats">{formatSats(p.amountSat)}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
