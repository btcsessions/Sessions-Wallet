import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { AccountInfo, Execution, FeePriority, Plan, Prepared, SpendStyle } from "../api/types";
import { Icon } from "../components/Icon";
import { AmountInput, FeePicker, HoldButton, QuoteNotes, Sheet, SpendStyleSwitch, feeEta, useBusy, useFeeRates } from "../components/ui";
import { AccountPicker, accountOptions, type DropdownOption } from "../components/Dropdown";
import { pinPrompt } from "../components/PinPrompt";
import { errorText, formatSats, held } from "../format";
import { useWallet } from "../state/store";
import { onchainAccountLeg } from "./PaySheet";
import { activeAccounts } from "../modules/AccountModule";
import { RoutePreview } from "./RoutePreview";
import { SignStep } from "./SignStep";
import { SwapSheet } from "./LiquidSheets";

/**
 * Transfer between two accounts. With a Liquid account as one of the two
 * the same Transfer goes through a swap, on its own screen that says so:
 * it opens that way, or switches the moment Liquid is picked.
 *
 * Across the private line (0.1.119). From the home screen both lists end
 * with a "Private" row: the private PIN then adds the accounts behind it,
 * under their own heading, for as long as this screen is open (a wrong PIN
 * and one never used look the same: no accounts). From the private screen
 * the home screen's accounts are listed under theirs. Nothing about either
 * is kept: the lists live in this screen, and the private accounts are
 * closed again when it goes.
 */

/** The row that asks for the private PIN. */
const ASK_PRIVATE = "__private";
/** The line shown when a PIN opens nothing. */
const NO_PRIVATE = "__none";
export function MoveSheet(props: { from?: string; to?: string; amount?: number }) {
  const liquid = useWallet((s) => s.accounts.find((a) => a.rail === "liquid")?.id);
  const [pair, setPair] = useState<{ from?: string; to?: string }>({ from: props.from, to: props.to });
  if (liquid && (pair.from === liquid || pair.to === liquid)) return <SwapSheet key={`${pair.from}-${pair.to}`} from={pair.from} to={pair.to} />;
  return <TransferSheet {...props} liquid={liquid} onLiquid={(from, to) => setPair({ from, to })} />;
}

function TransferSheet({
  from: initialFrom,
  to: initialTo,
  amount: initialAmount,
  liquid,
  onLiquid,
}: {
  from?: string;
  to?: string;
  amount?: number;
  /** The Liquid account, when there is one: offered in both lists. */
  liquid?: string;
  onLiquid: (from: string | undefined, to: string | undefined) => void;
}) {
  const { accounts: everyAccount, layout, refresh, notify, close, fail } = useWallet();
  const inPrivate = useWallet((s) => s.privateOpen);
  // The Liquid account is in the lists, but picking it hands over to the
  // swap screen, so everything below works on the others.
  const own = activeAccounts(everyAccount, layout).filter((a) => a.rail !== "liquid");
  const liquidAccount = everyAccount.filter((a) => a.id === liquid);
  const [paused, setPaused] = useState<Execution | null>(null);

  // The accounts on the other side of the private line. From home: `null`
  // until the PIN is entered, then what it opened (nothing, for a wrong or
  // unused PIN). From the private screen: the home screen's accounts.
  const [others, setOthers] = useState<AccountInfo[] | null>(null);
  /** We opened the private accounts for this transfer, so we close them. */
  const openedPrivate = useRef(false);
  /** Bumped to open a list again once the PIN has added to it. */
  const [reopen, setReopen] = useState({ from: 0, to: 0 });
  const privateIds = (inPrivate ? everyAccount : (others ?? [])).map((a) => a.id);
  const isPrivate = (id: string | undefined) => !!id && privateIds.includes(id);

  // From the private screen: the home screen's accounts, as its own
  // Transfer would list them (kept in this screen only).
  useEffect(() => {
    if (!inPrivate) return;
    let alive = true;
    void (async () => {
      try {
        const a = await api();
        const [home, homeLayout] = await Promise.all([a.accounts(), a.layout()]);
        if (alive) setOthers(activeAccounts(home, homeLayout).filter((x) => x.rail !== "liquid"));
      } catch {
        /* the private accounts' own transfers still work */
      }
    })();
    return () => {
      alive = false;
    };
  }, [inPrivate]);

  // From home, once the PIN is in: keep the private accounts' balances and
  // reading state current (they are read afresh each time they open).
  const opened = !inPrivate && others !== null && others.length > 0;
  useEffect(() => {
    if (!opened) return;
    let alive = true;
    const look = async () => {
      try {
        const view = await (await api()).privateView();
        if (alive && view.open) setOthers(view.accounts);
      } catch {
        /* the next look will do */
      }
    };
    const t = setInterval(() => void look(), 2500);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [opened]);

  // Leaving this screen closes what its PIN opened.
  useEffect(
    () => () => {
      if (openedPrivate.current && !useWallet.getState().privateOpen) void api().then((a) => a.privateClose()).catch(() => {});
    },
    [],
  );

  // Like the private screen itself: two minutes in the background and the
  // private accounts are closed, so this screen goes with them.
  useEffect(() => {
    let hiddenAt = 0;
    const onVis = () => {
      if (document.hidden) hiddenAt = Date.now();
      else if (openedPrivate.current && hiddenAt && Date.now() - hiddenAt > 2 * 60_000) close();
    };
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, [close]);

  const askPrivate = async (list: "from" | "to") => {
    const pin = await pinPrompt("Private accounts", "Enter your private PIN to choose from those accounts.", "Open");
    if (pin === null) return;
    try {
      const view = await (await api()).privateOpen(pin);
      openedPrivate.current = true;
      setOthers(view.accounts);
      setReopen((r) => ({ ...r, [list]: r[list] + 1 }));
    } catch (e) {
      fail(e);
    }
  };

  // Everything this screen can move between, and where each list gets it.
  const accounts = [...own, ...(others ?? [])];
  const sources = own.filter((a) => a.pays.length > 0);
  // A private watch-only account can be paid into (never from); the home
  // screen's watch-only accounts stay out of "To", as before.
  const canReceive = (a: AccountInfo) => a.custody.type !== "watchOnly" || privateIds.includes(a.id);
  const lock = <Icon name="lock" size={15} stroke={2.2} />;
  const headed = (list: AccountInfo[], heading: string): DropdownOption<string>[] => accountOptions(list).map((o, i) => (i === 0 ? { ...o, heading } : o));
  const otherRows = (list: AccountInfo[]): DropdownOption<string>[] =>
    inPrivate
      ? headed(list, "Home screen")
      : others === null
        ? [{ value: ASK_PRIVATE, label: "Private", detail: "Opens with your private PIN", icon: lock }]
        : others.length === 0
          ? [{ value: NO_PRIVATE, label: "No private accounts set up yet", icon: lock, plain: true, heading: "Private" }]
          : list.length
            ? headed(list, "Private")
            : [];
  const [from, setFrom] = useState(initialFrom ?? sources.find((a) => held(a) > 0)?.id ?? sources[0]?.id);
  const [to, setTo] = useState(initialTo ?? accounts.find((a) => a.id !== from && a.custody.type !== "watchOnly")?.id);
  const [amount, setAmount] = useState<number | null>(initialAmount ?? null);
  /** "All": fees come out of the amount, so it's tuned once fees are known. */
  const [all, setAll] = useState(false);
  const tunes = useRef(0);
  const allRef = useRef(false);
  allRef.current = all;
  const [fee, setFee] = useState<FeePriority>("normal");
  const advanced = layout?.advanced ?? false;
  const [style, setStyle] = useState<SpendStyle>(advanced ? (layout?.spendStyle ?? "efficient") : "efficient");
  const [privateBlocked, setPrivateBlocked] = useState<string | null>(null);
  const rates = useFeeRates();
  const [plan, setPlan] = useState<Plan | null>(null);
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, run] = useBusy();
  const source = accounts.find((a) => a.id === from);
  const target = accounts.find((a) => a.id === to);
  // A private account is read afresh when its PIN opens it. Until that is
  // done its balance isn't known, and an address handed out now could be one
  // it has used before: the transfer waits for it.
  const reading = [source, target].find((a) => a && isPrivate(a.id) && a.scanning);
  /** "All" from an on-chain account: the wallet sweeps it exactly, no tuning needed. */
  const drain = all && source?.rail === "onchain" && style !== "private";

  useEffect(() => {
    setPlan(null);
    setPrepared(null);
    setError(null);
    if (!from || !to || !amount || reading) return;
    let alive = true;
    const t = setTimeout(async () => {
      try {
        const a = await api();
        const p = await a.planMove(from, to, amount);
        if (!alive) return;
        setPlan(p);
        const prep = await a.prepare(p, fee, style, drain ? { sendMax: true } : undefined);
        if (!alive) return;
        setPrepared(prep);
        if (drain && prep.amountSat !== amount) setAmount(prep.amountSat);
      } catch (e) {
        if (!alive) return;
        if (style === "private") {
          setPrivateBlocked(errorText(e));
          setStyle("efficient");
          return;
        }
        // Sending everything and it doesn't fit: take the shortfall (or 1%) off and retry.
        const balance = (() => { const x = accounts.find((y) => y.id === from); return x ? held(x) : 0; })();
        if (allRef.current && !drain && tunes.current < 5) {
          tunes.current += 1;
          const need = /need ([\d,]+)/i.exec(errorText(e))?.[1];
          const over = need ? Number(need.replace(/,/g, "")) - balance : Math.ceil(amount * 0.01);
          setAmount(Math.max(1, amount - Math.max(1, over)));
          return;
        }
        setError(errorText(e));
      }
    }, 350);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [from, to, amount, fee, style, drain, !!reading]); // eslint-disable-line react-hooks/exhaustive-deps

  // Sending everything: shrink the amount until amount + fees fits the balance.
  useEffect(() => {
    if (!all || drain || !prepared || !source || !amount) return;
    const spend = prepared.quote.amountSat + prepared.quote.feeSat;
    const over = spend - held(source);
    if ((over > 0 || over < -3) && tunes.current < 4) {
      tunes.current += 1;
      setAmount(Math.max(1, amount - over));
    }
  }, [all, prepared, source, amount]);

  // New fee speed, route or style: let "All" re-fit the amount.
  useEffect(() => {
    tunes.current = 0;
  }, [fee, to, from, style]);

  useEffect(() => {
    setPrivateBlocked(null);
  }, [from]);

  const pickAmount = (v: number | null, everything = false) => {
    tunes.current = 0;
    setAll(everything);
    setAmount(v);
  };

  const swap = () => {
    if (!to) return;
    const target = accounts.find((a) => a.id === to);
    if (!target?.pays.length) return;
    setFrom(to);
    setTo(from);
  };

  const onchain = plan?.legs.some((l) => l.type === "toAccount" && l.method === "bitcoinAddress");

  const confirm = () =>
    run(async () => {
      if (!prepared) return;
      const ex: Execution = await (await api()).confirm(prepared, fee);
      await refresh();
      if (ex.awaitingSignature) {
        setPaused(ex);
        return;
      }
      notify("ok", `Transferred ${formatSats(amount ?? 0)} sats`);
      close();
    });

  if (paused) {
    return (
      <SignStep
        paused={paused}
        fee={fee}
        extra={others ?? []}
        onDone={() => {
          notify("ok", `Transferred ${formatSats(amount ?? 0)} sats`);
          close();
        }}
      />
    );
  }


  return (
    <Sheet title="Transfer">
      <AmountInput value={amount} onChange={(v) => pickAmount(v)} max={(source ? held(source) : undefined)} />
      {source && (
        <div className="quick-amounts">
          {[0.25, 0.5].map((f) => (
            <button key={f} className="chip" aria-pressed={false} onClick={() => pickAmount(Math.floor(held(source) * f))}>
              {`${f * 100}%`}
            </button>
          ))}
          <button className="chip" aria-pressed={all} onClick={() => pickAmount(held(source), true)}>
            All
          </button>
        </div>
      )}
      {all && <p className="group-note" style={{ textAlign: "center", margin: "-6px 0 16px" }}>Fees are taken from this amount, so the whole balance moves.</p>}

      <div className="group" style={{ position: "relative" }}>
        <AccountPicker label="From" openSignal={reopen.from} extra={otherRows((others ?? []).filter((a) => a.pays.length > 0))} accounts={[...sources, ...liquidAccount]} value={from} onChange={(id) => (id === ASK_PRIVATE ? void askPrivate("from") : id === liquid ? onLiquid(id, from) : id === to ? swap() : (setFrom(id), all && pickAmount((() => { const x = accounts.find((a) => a.id === id); return x ? held(x) : null; })(), true)))} />
        <AccountPicker label="To" openSignal={reopen.to} extra={otherRows((others ?? []).filter((a) => canReceive(a) && a.id !== from))} accounts={[...own.filter((a) => canReceive(a) && a.id !== from), ...liquidAccount]} value={to} onChange={(id) => (id === ASK_PRIVATE ? void askPrivate("to") : id === liquid ? onLiquid(from, id) : id === from ? swap() : setTo(id))} />
      </div>
      <div style={{ display: "flex", justifyContent: "center", margin: "-12px 0 12px" }}>
        <button className="btn small" onClick={swap} aria-label="Swap from and to">
          <Icon name="swap" size={16} />
          Swap
        </button>
      </div>

      {error && <p className="notice">{error}</p>}
      {reading && <p className="notice">Reading {reading.name}. This transfer can go ahead in a moment.</p>}
      {plan && <RoutePreview plan={plan} extra={others ?? []} />}

      {onchain && <FeePicker value={fee} onChange={setFee} rates={rates} />}

      {advanced && plan && onchainAccountLeg(plan, accounts) && <SpendStyleSwitch value={style} onChange={setStyle} unavailable={privateBlocked} />}
      {prepared && <QuoteNotes notes={prepared.quote.notes} />}

      {prepared && (
        <div className="group">
          <div className="cell">
            <span className="grow">Fee</span>
            <span className="value num">
              {formatSats(prepared.quote.feeSat + prepared.swapFeeSat)} sats{prepared.hopsAfter > 0 ? " plus a few for the extra hop" : ""}
              {onchain && feeEta(fee, rates) ? ` · ${feeEta(fee, rates)}` : ""}
            </span>
          </div>
        </div>
      )}

      <HoldButton disabled={!prepared || busy} onConfirm={confirm}>
        {busy ? "Transferring…" : "Hold to transfer"}
      </HoldButton>
    </Sheet>
  );
}
