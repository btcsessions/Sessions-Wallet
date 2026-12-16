import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { AccountInfo, Prepared, SwapEstimate } from "../api/types";
import { Icon } from "../components/Icon";
import { AmountInput, HoldButton, Sheet, useBusy } from "../components/ui";
import { accountColor, accountKind, errorText, formatSats, held } from "../format";
import { activeAccounts } from "../modules/AccountModule";
import { swapHub, useLiquid } from "../state/liquid";
import { useWallet } from "../state/store";

/** Kept back when swapping everything out of a Liquid account, for the Liquid network's own fee. */
const LIQUID_FEE_RESERVE = 100;

/** The icon that stands for an account in the From and To cards. */
function AccountGlyph({ a }: { a: AccountInfo }) {
  const icon = a.rail === "liquid" ? "drop" : a.rail === "spark" ? "bolt" : a.rail === "ecash" ? "coins" : a.custody.type === "multisig" ? "vault" : a.custody.type === "hardware" ? "shield" : "key";
  return (
    <span className="swap-glyph" style={{ background: accountColor(a) }} aria-hidden>
      <Icon name={icon} size={19} />
    </span>
  );
}

function kindOf(a: AccountInfo): string {
  return a.rail === "liquid" ? "Liquid" : a.rail === "spark" ? "Lightning" : a.rail === "ecash" ? "Ecash" : a.rail === "onchain" ? "On-chain" : accountKind(a);
}

/** Add the Liquid account: what it is, who is trusted, one button. */
export function AddLiquidSheet() {
  const { refresh, notify, open } = useWallet();
  const [busy, run] = useBusy();
  const add = () =>
    run(async () => {
      const id = await (await api()).liquidAdd();
      await Promise.all([refresh(), useLiquid.getState().load()]);
      notify("ok", "Liquid account added");
      open({ name: "account", id });
    });
  return (
    <Sheet title="Add Liquid">
      <div className="hw-hero" style={{ width: 64, height: 64, borderRadius: 18, marginBottom: 12, background: "var(--rail-liquid)", color: "#fff" }}>
        <Icon name="drop" size={34} />
      </div>
      <p className="lede" style={{ textAlign: "center" }}>
        An account that holds L-BTC: bitcoin on the Liquid sidechain. Cheap and quick to move, and it swaps to and from Lightning in about a minute.
      </p>
      <div className="group">
        <div className="cell">
          <span className="grow">
            Your keys
            <div className="row-sub">From your recovery phrase, like your other accounts. Nothing new to write down.</div>
          </span>
        </div>
        <div className="cell">
          <span className="grow">
            Who you trust
            <div className="row-sub">The Liquid Federation holds the bitcoin behind all L-BTC. Keep everyday amounts here, not savings.</div>
          </span>
        </div>
        <button className="cell" onClick={() => open({ name: "about-liquid" })}>
          <span className="grow">About Liquid</span>
          <Icon name="chevron" size={16} />
        </button>
      </div>
      <button className="btn primary block" disabled={busy} onClick={() => void add()}>
        {busy ? "Adding…" : "Add Liquid account"}
      </button>
    </Sheet>
  );
}

/** Who is trusted with L-BTC, in plain words. */
export function AboutLiquidSheet() {
  return (
    <Sheet title="About Liquid">
      <p className="group-label">What it is</p>
      <div className="group">
        <div className="cell">
          <span className="grow about-text">
            Liquid is a sidechain of Bitcoin. L-BTC is bitcoin held on it: each L-BTC is meant to be backed by one bitcoin. Blocks come every minute and fees are a few sats. Amounts are hidden from everyone but the sender and receiver.
          </span>
        </div>
      </div>

      <p className="group-label">Who holds the bitcoin behind L-BTC</p>
      <div className="group">
        <div className="cell">
          <span className="grow about-text">
            Not you, and not Bitcoin's miners. A group of companies, the Liquid Federation, holds it together: 15 of them run the machines that sign Liquid's blocks and guard the bitcoin, and 11 of the 15 must agree to move it.
          </span>
        </div>
        <div className="cell">
          <span className="grow about-text">
            Your L-BTC itself is yours: its keys come from your recovery phrase, and nobody can spend it without them. What you depend on the federation for is that L-BTC stays worth bitcoin, and that the chain keeps running.
          </span>
        </div>
      </div>

      <p className="group-label">What can go wrong</p>
      <div className="group">
        <div className="cell">
          <span className="grow about-text">
            On 6 September 2026 a bug in Liquid's software let someone create about 4,000 L-BTC out of nothing and withdraw the bitcoin behind it. The chain was paused for several days. Most was returned the next day, and the federation reported every L-BTC backed again on 2 November 2026.
          </span>
        </div>
        <div className="cell">
          <span className="grow about-text">Nobody's keys were taken, and people's L-BTC stayed where it was. But for two months L-BTC was not fully backed, and it could not be turned back into bitcoin through the federation. That is the risk of holding it.</span>
        </div>
      </div>

      <p className="group-label">In this wallet</p>
      <div className="group">
        <div className="cell">
          <span className="grow about-text">
            Swaps between Liquid and Lightning go through Indra, a service run by JAN3 (the makers of Aqua). 1,000 to 1,000,000 sats a swap, 0.25% plus a few sats. A swap either completes or your money comes back to you.
          </span>
        </div>
        <div className="cell">
          <span className="grow about-text">
            Your balance is read from Blockstream's public Liquid server, through Tor when Tor is on. It sees this account's addresses, not its amounts.
          </span>
        </div>
        <div className="cell">
          <span className="grow about-text">Use it for everyday amounts and cheap, private payments. Keep savings on-chain, on keys only you hold.</span>
        </div>
      </div>
    </Sheet>
  );
}

type Stage =
  | { at: "form" }
  /** Step 1 is on its way to the hub account. */
  | { at: "landing"; hub: string; to: string; expect: number; baseline: number }
  /** It has landed: step 2 is priced and waits for a hold. */
  | { at: "step2"; hub: string; to: string; prepared: Prepared; arrives: number }
  | { at: "done"; text: string };

/**
 * Swap between a Liquid account and another account. Liquid and anything
 * that speaks Lightning: one swap. Liquid and on-chain: two steps, through
 * Spending, each shown and confirmed.
 */
export function SwapSheet({ from: initialFrom, to: initialTo }: { from?: string; to?: string }) {
  const { accounts: everyAccount, layout, refresh, notify, close, open } = useWallet();
  const accounts = useMemo(() => activeAccounts(everyAccount, layout), [everyAccount, layout]);
  const liquid = everyAccount.find((a) => a.rail === "liquid");
  const hubDefault = swapHub(everyAccount, []);
  const [from, setFrom] = useState(initialFrom ?? liquid?.id ?? "");
  const [to, setTo] = useState(initialTo ?? (initialFrom && initialFrom !== liquid?.id ? liquid?.id : hubDefault?.id) ?? "");
  const [amount, setAmount] = useState<number | null>(null);
  const [estimate, setEstimate] = useState<SwapEstimate | null | undefined>(undefined);
  const [hubEstimate, setHubEstimate] = useState<SwapEstimate | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stage, setStage] = useState<Stage>({ at: "form" });
  const [busy, run] = useBusy();
  const a = everyAccount.find((x) => x.id === from);
  const b = everyAccount.find((x) => x.id === to);
  // The other side of the pair: one of them is always the Liquid account.
  const others = accounts.filter((x) => x.rail !== "liquid" && x.custody.type !== "watchOnly");
  const hub = a && b ? swapHub(everyAccount, [a.id, b.id]) : undefined;

  // Limits and fees, from the swap service's live terms (asked at most once a minute by the wallet).
  useEffect(() => {
    setEstimate(undefined);
    setHubEstimate(null);
    setError(null);
    if (!from || !to || from === to) return;
    let alive = true;
    const t = setTimeout(async () => {
      try {
        const w = await api();
        const e = await w.liquidSwapEstimate(from, to, amount);
        if (!alive) return;
        setEstimate(e);
        // No single swap: price the first of two steps (Liquid to the hub).
        if (!e && hub && a?.rail === "liquid") {
          const first = await w.liquidSwapEstimate(from, hub.id, amount);
          if (alive) setHubEstimate(first);
        }
      } catch (err) {
        if (alive) setError(errorText(err));
      }
    }, 250);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [from, to, amount, hub?.id, a?.rail]);

  // Step 1 sent: watch for it landing in the hub account, then price step 2.
  const pricing = useRef(false);
  useEffect(() => {
    if (stage.at !== "landing") return;
    const timer = setInterval(() => void refresh(), 5_000);
    return () => clearInterval(timer);
  }, [stage.at, refresh]);
  useEffect(() => {
    if (stage.at !== "landing" || pricing.current) return;
    const h = everyAccount.find((x) => x.id === stage.hub);
    if (!h || h.balance.confirmed < stage.baseline + stage.expect - 5) return;
    pricing.current = true;
    void (async () => {
      try {
        const w = await api();
        // Price it once to learn the fee, then send what is left after it.
        const first = await w.prepare(await w.planMove(stage.hub, stage.to, stage.expect), "normal");
        const fee = first.quote.feeSat + first.swapFeeSat;
        const arrives = stage.expect - fee;
        if (arrives <= 0) throw `The on-chain fee (${formatSats(fee)} sats) is more than what arrived.`;
        const prepared = await w.prepare(await w.planMove(stage.hub, stage.to, arrives), "normal");
        setStage({ at: "step2", hub: stage.hub, to: stage.to, prepared, arrives });
      } catch (err) {
        setError(errorText(err));
        setStage({ at: "done", text: `It's in ${h.name}. Step 2 couldn't be priced just now: send it on from ${h.name} when you're ready.` });
      } finally {
        pricing.current = false;
      }
    })();
  }, [stage, everyAccount]);

  if (!liquid || !a || !b) {
    return (
      <Sheet title="Swap">
        <p className="empty">Add a Liquid account first (Add a module › Add accounts).</p>
      </Sheet>
    );
  }

  const flip = () => {
    if (!b.pays.length) return;
    setFrom(to);
    setTo(from);
    setAmount(null);
  };
  const pickOther = (id: string) => (a.rail === "liquid" ? setTo(id) : setFrom(id));

  const balance = held(a);
  const direct = !!estimate;
  const twoStepOut = estimate === null && a.rail === "liquid" && !!hub;
  const twoStepIn = estimate === null && b.rail === "liquid" && !!hub;
  const terms = estimate ?? hubEstimate;
  const tooSmall = !!terms && amount != null && amount < terms.minSat;
  const tooBig = !!terms && amount != null && amount > terms.maxSat;
  const overBalance = amount != null && amount > balance;
  const max = Math.max(0, Math.min(terms?.maxSat ?? balance, balance - (a.rail === "liquid" ? LIQUID_FEE_RESERVE : Math.max(10, Math.ceil(balance * 0.005)))));
  const inRange = !tooSmall && !tooBig;
  const ready = !!terms?.deliverSat && inRange && !overBalance && !busy;

  /** One swap from `from` into `into` so that no more than `amount` leaves. Returns what will arrive. */
  const swapInto = async (into: string): Promise<number> => {
    const w = await api();
    const e = await w.liquidSwapEstimate(from, into, amount);
    if (!e?.deliverSat || !amount) throw "That amount can't be swapped";
    let deliver = e.deliverSat;
    let prepared = await w.prepare(await w.planMove(from, into, deliver), "normal");
    // The service's own figure can differ from the estimate by a sat or two: never spend more than was shown.
    if (prepared.quote.amountSat > amount) {
      deliver -= prepared.quote.amountSat - amount;
      prepared = await w.prepare(await w.planMove(from, into, deliver), "normal");
      if (prepared.quote.amountSat > amount) throw "The swap's price changed. Try again";
    }
    await w.confirm(prepared, "normal");
    await refresh();
    return deliver;
  };

  const confirmDirect = () =>
    run(async () => {
      setError(null);
      try {
        const arrives = await swapInto(to);
        notify("ok", `Swapping. ${formatSats(arrives)} sats arrive in ${b.name} in about a minute.`);
        close();
      } catch (err) {
        setError(errorText(err));
      }
    });

  const confirmFirstStep = () =>
    run(async () => {
      if (!hub) return;
      setError(null);
      try {
        const baseline = hub.balance.confirmed;
        const expect = await swapInto(hub.id);
        setStage({ at: "landing", hub: hub.id, to, expect, baseline });
      } catch (err) {
        setError(errorText(err));
      }
    });

  const confirmSecondStep = () =>
    run(async () => {
      if (stage.at !== "step2") return;
      setError(null);
      try {
        await (await api()).confirm(stage.prepared, "normal");
        await refresh();
        notify("ok", `Sent ${formatSats(stage.arrives)} sats on-chain to ${b.name}`);
        close();
      } catch (err) {
        setError(errorText(err));
      }
    });

  const hubAccount = stage.at === "landing" || stage.at === "step2" ? everyAccount.find((x) => x.id === stage.hub) : undefined;
  if (stage.at === "landing" || stage.at === "step2" || stage.at === "done") {
    return (
      <Sheet title="Swap">
        <ol className="swap-steps" aria-label="Steps">
          <li className="done">
            <span className="swap-step-no">
              <Icon name="check" size={16} stroke={3} />
            </span>
            <span className="grow">
              Liquid to Lightning
              <small>{stage.at === "landing" ? `On its way to ${hubAccount?.name ?? "Spending"}. About a minute.` : `Landed in ${hubAccount?.name ?? "Spending"}`}</small>
            </span>
            {stage.at === "landing" && <span className="spinner small" aria-hidden />}
          </li>
          <li className={stage.at === "step2" ? "now" : ""}>
            <span className="swap-step-no">2</span>
            <span className="grow">
              Lightning to on-chain
              <small>
                {stage.at === "step2"
                  ? `${hubAccount?.name ?? "Spending"} sends ${formatSats(stage.arrives)} sats to ${b.name}`
                  : stage.at === "landing"
                    ? `Next: ${hubAccount?.name ?? "Spending"} sends it to ${b.name}`
                    : stage.text}
              </small>
            </span>
          </li>
        </ol>
        {stage.at === "step2" && (
          <div className="group">
            <div className="cell">
              <span className="grow">On-chain fee</span>
              <span className="value num">{formatSats(stage.prepared.quote.feeSat + stage.prepared.swapFeeSat)} sats</span>
            </div>
            <div className="cell">
              <span className="grow">Arrives in {b.name}</span>
              <span className="value num strong">{formatSats(stage.arrives)} sats</span>
            </div>
            <div className="cell">
              <span className="grow">Takes</span>
              <span className="value">1 confirmation</span>
            </div>
          </div>
        )}
        {error && <p className="notice">{error}</p>}
        {stage.at !== "done" && (
          <p className="group-note" style={{ textAlign: "center", margin: "0 4px 16px" }}>
            You can close this. The sats stay in {hubAccount?.name ?? "Spending"} and you can send them on from there any time.
          </p>
        )}
        {stage.at === "step2" ? (
          <HoldButton disabled={busy} onConfirm={confirmSecondStep}>
            {busy ? "Sending…" : "Hold to send"}
          </HoldButton>
        ) : stage.at === "done" ? (
          <button className="btn primary block" onClick={close}>
            Done
          </button>
        ) : null}
      </Sheet>
    );
  }

  return (
    <Sheet title="Swap">
      <div className="swap-card">
        <span className="swap-side">From</span>
        <AccountGlyph a={a} />
        <span className="grow">
          <b>{a.name}</b>
          <small>{formatSats(balance)} sats</small>
        </span>
        {a.rail !== "liquid" && others.length > 1 && <AccountChooser accounts={others} value={a.id} onChange={pickOther} />}
      </div>
      <div className="swap-flip">
        <button aria-label="Swap direction" onClick={flip} disabled={!b.pays.length}>
          <Icon name="swap" size={19} />
        </button>
      </div>
      <div className="swap-card">
        <span className="swap-side">To</span>
        <AccountGlyph a={b} />
        <span className="grow">
          <b>{b.name}</b>
          <small>{kindOf(b)}</small>
        </span>
        {b.rail !== "liquid" && others.length > 1 && <AccountChooser accounts={others} value={b.id} onChange={pickOther} />}
      </div>

      <AmountInput value={amount} onChange={setAmount} max={balance} />
      <div className="quick-amounts">
        <button className="chip" aria-pressed={amount === max && max > 0} disabled={max <= 0} onClick={() => setAmount(max)}>
          Max
        </button>
      </div>

      {twoStepIn ? (
        <>
          <p className="group-label">How it gets there</p>
          <ol className="swap-steps">
            <li>
              <span className="swap-step-no">1</span>
              <span className="grow">
                On-chain to Lightning
                <small>
                  {a.name} sends it to {hub!.name}. Needs confirmations.
                </small>
              </span>
            </li>
            <li>
              <span className="swap-step-no">2</span>
              <span className="grow">
                Lightning to Liquid
                <small>Swap by Indra, from {hub!.name}, once it has arrived</small>
              </span>
            </li>
          </ol>
          <button className="btn primary block" disabled={!amount || overBalance} onClick={() => open({ name: "move", from: a.id, to: hub!.id, amount: amount ?? undefined })}>
            Start step 1
          </button>
          <p className="swap-foot">When it has arrived in {hub!.name}, come back here and swap {hub!.name} to Liquid.</p>
        </>
      ) : (
        <>
          {twoStepOut && (
            <>
              <p className="group-label">How it gets there</p>
              <ol className="swap-steps">
                <li>
                  <span className="swap-step-no">1</span>
                  <span className="grow">
                    Liquid to Lightning
                    <small>Swap by Indra, lands in {hub!.name}</small>
                  </span>
                </li>
                <li>
                  <span className="swap-step-no">2</span>
                  <span className="grow">
                    Lightning to on-chain
                    <small>
                      {hub!.name} sends it to {b.name}
                    </small>
                  </span>
                </li>
              </ol>
            </>
          )}
          {(direct || twoStepOut) && (
            <div className="group">
              <div className="cell">
                <span className="grow">Swap fee</span>
                <span className="value num">{inRange && terms?.feeSat != null ? `${formatSats(terms.feeSat)} sats` : `${terms?.feePercent ?? 0.25}% + a few sats`}</span>
              </div>
              {twoStepOut && (
                <div className="cell">
                  <span className="grow">On-chain fee</span>
                  <span className="value">Shown at step 2</span>
                </div>
              )}
              <div className="cell">
                <span className="grow">Arrives in {twoStepOut ? hub!.name : b.name}</span>
                <span className="value num strong good">{inRange && terms?.deliverSat != null ? `${formatSats(terms.deliverSat)} sats` : "—"}</span>
              </div>
              <div className="cell">
                <span className="grow">Takes</span>
                <span className="value">{twoStepOut ? "Minutes, then 1 confirmation" : "About a minute"}</span>
              </div>
            </div>
          )}
          {estimate === null && !twoStepOut && <p className="notice">These two accounts can't be swapped directly.</p>}
          {tooSmall && <p className="notice">The least that can be swapped is {formatSats(terms!.minSat)} sats.</p>}
          {tooBig && <p className="notice">The most in one swap is {formatSats(terms!.maxSat)} sats. Swap that, then swap again.</p>}
          {overBalance && !tooBig && <p className="notice">That's more than {a.name} holds.</p>}
          {error && <p className="notice">{error}</p>}

          <HoldButton disabled={!ready || (!direct && !twoStepOut)} onConfirm={twoStepOut ? confirmFirstStep : confirmDirect}>
            {busy ? "Swapping…" : twoStepOut ? "Hold to swap in 2 steps" : "Hold to swap"}
          </HoldButton>
          <p className="swap-foot">
            Swap by {terms?.provider ?? "Indra"}
            {terms ? ` · up to ${formatSats(terms.maxSat)} sats per swap` : ""}
            {a.rail === "liquid" ? ". Liquid's own network fee, a few dozen sats, is on top." : ""}
          </p>
        </>
      )}
    </Sheet>
  );
}

/** A small "Change" control: pick which other account is on this side. */
function AccountChooser({ accounts, value, onChange }: { accounts: AccountInfo[]; value: string; onChange: (id: string) => void }) {
  return (
    <label className="swap-choose">
      <span className="visually-hidden">Choose account</span>
      <select value={value} onChange={(e) => onChange(e.target.value)}>
        {accounts.map((x) => (
          <option key={x.id} value={x.id}>
            {x.name}
          </option>
        ))}
      </select>
      <Icon name="chevron" size={16} />
    </label>
  );
}
