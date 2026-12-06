import { useState } from "react";
import { api } from "../api";
import type { EcashMint } from "../api/types";
import { formatSats } from "../format";
import { ecashChanged, mintHost, mintLabel, setEcash, useEcashWallets, useWalletMints, walletsPref } from "../state/ecash";
import { MINTS } from "../state/mints";
import { useWallet } from "../state/store";
import { confirmDialog } from "./Confirm";
import { Icon } from "./Icon";
import { OptionGroup, OptionRow, OptionSwitch } from "./Options";
import { useBusy } from "./ui";

function Sats({ n }: { n: number }) {
  return <span className="mint-sats">{formatSats(n)}</span>;
}

/** What's worth saying under a mint's name: trouble first, else its address. */
function MintSub({ m }: { m: EcashMint }) {
  const down = useWallet((s) => m.active && !!s.ecashContact[m.id]?.error);
  if (!m.active) return <>Paused</>;
  if (down) return <span className="mint-warn">Can't be reached from here</span>;
  return <>{mintHost(m.mintUrl)}</>;
}

/**
 * An ecash wallet's mints: the main one (new sats arrive there), then the
 * fallbacks in order. The only place the balance is shown mint by mint.
 */
export function MintsList({ wallet, onMint, onAdd }: { wallet: string; onMint: (id: string) => void; onAdd: () => void }) {
  const mints = useWalletMints(wallet);
  if (!mints.length) return <p className="option-note">Loading…</p>;
  const [main, ...rest] = mints;
  const total = mints.reduce((n, m) => n + m.balanceSat, 0);
  const row = (m: EcashMint) => (
    <OptionRow
      key={m.id}
      icon="bank"
      tone="electro"
      label={mintLabel(m)}
      sub={<MintSub m={m} />}
      value={
        <>
          {m.main && <span className="mint-badge">Main</span>}
          <Sats n={m.balanceSat} />
        </>
      }
      onClick={() => onMint(m.id)}
    />
  );
  return (
    <>
      {mints.length > 1 && (
        <p className="mint-summary">
          One balance of <strong>{formatSats(total)} sats</strong>, held at {mints.length} mints
        </p>
      )}
      <p className="option-label-row">Main mint</p>
      <OptionGroup>{row(main)}</OptionGroup>
      <p className="option-note">New sats arrive here.</p>
      {rest.length > 0 && (
        <>
          <p className="option-label-row">Fallbacks</p>
          <OptionGroup>{rest.map(row)}</OptionGroup>
          <p className="option-note">Used in this order when the main mint can't be reached.</p>
        </>
      )}
      <OptionGroup>
        <OptionRow icon="plus" tone="accent" label="Add a mint" sub={rest.length ? undefined : "A fallback for when this one can't be reached"} onClick={onAdd} />
      </OptionGroup>
      {mints.length > 1 && <p className="option-note">Sending draws on whichever mints hold the sats, together when one isn't enough.</p>}
    </>
  );
}

/** One mint of a wallet: make it the main one, empty it, pause it, remove it. */
export function MintView({ mint, onGone }: { mint: string; onGone: () => void }) {
  const m = useWallet((s) => s.ecashMints.find((x) => x.id === mint));
  const all = useWallet((s) => s.ecashMints);
  const wallets = useEcashWallets();
  // (A fresh [] from the selector would re-render forever.)
  const paused = useWallet((s) => s.synced.privacy.pausedMints) ?? [];
  const notify = useWallet((s) => s.notify);
  const [busy, run] = useBusy();
  const [moving, setMoving] = useState(false);
  if (!m) return null;
  const siblings = all.filter((x) => x.wallet === m.wallet);
  const main = siblings[0];
  const label = mintLabel(m);
  const alone = siblings.length < 2;

  const makeMain = () =>
    run(async () => {
      const next = wallets.map((w) => (w.id === m.wallet ? { ...w, mints: [m, ...w.mints.filter((x) => x.id !== m.id)] } : w));
      await setEcash({ wallets: walletsPref(next) });
      notify("ok", `New sats now arrive at ${label}`);
    });

  const pause = (on: boolean) =>
    run(async () => {
      const next = on ? [...paused.filter((id) => id !== m.id), m.id] : paused.filter((id) => id !== m.id);
      await setEcash({ pausedMints: next.filter((id) => all.some((x) => x.id === id)) });
      notify("ok", on ? `${label} is paused. The wallet won't contact it until you switch it back on.` : `${label} is back on`);
    });

  const move = () =>
    run(async () => {
      if (!(await confirmDialog(`Move ${label}'s ${formatSats(m.balanceSat)} sats to ${mintLabel(main)}? They go over Lightning, so a small fee comes out of them.`, { ok: "Move" }))) return;
      setMoving(true);
      try {
        const sent = await (await api()).ecashMoveToMain(m.id);
        await useWallet.getState().refresh();
        notify("ok", `Sent ${formatSats(sent)} sats to ${mintLabel(main)}. They show there in a moment.`);
      } finally {
        setMoving(false);
      }
    });

  const remove = () =>
    run(async () => {
      if (!(await confirmDialog(`Remove ${label} from this wallet? It's empty. You can add it again any time.`, { ok: "Remove", danger: true }))) return;
      await (await api()).ecashRemoveMint(m.id);
      await ecashChanged();
      notify("ok", `Removed ${label}`);
      onGone();
    });

  return (
    <>
      <div className="mint-head">
        <span className="mint-head-icon" aria-hidden>
          <Icon name="bank" size={26} />
        </span>
        <span className="mint-head-sub">
          {mintHost(m.mintUrl)} · {m.main ? "Main mint" : "Fallback"}
        </span>
        <span className="big-stat num mint-head-balance">
          {formatSats(m.balanceSat)}
          <span className="balance-unit">sats</span>
        </span>
        {m.splits === false && <span className="mint-head-sub mint-warn">Pays on its own: it can't share a payment with your other mints</span>}
      </div>
      <OptionGroup>
        {!m.main && <OptionRow icon="flag" tone="accent" label="Make it the main mint" sub="New sats arrive here instead" chevron={false} disabled={busy || !m.active} onClick={() => void makeMain()} />}
        {!m.main && m.balanceSat > 0 && (
          <OptionRow
            icon="swap"
            tone="electro"
            label={`Move its sats to ${mintLabel(main)}`}
            sub={moving ? "Moving…" : "Over Lightning, less a small fee"}
            chevron={false}
            disabled={busy || !m.active || !main.active}
            onClick={() => void move()}
          />
        )}
        <OptionSwitch icon="clock" label="Pause" sub="No contact with it; its sats stay put" checked={!m.active || paused.includes(m.id)} disabled={busy} onChange={(v) => void pause(v)} />
      </OptionGroup>
      {!alone && (
        <OptionGroup>
          <OptionRow
            icon="trash"
            tone="danger"
            label="Remove from this wallet"
            sub={m.balanceSat > 0 ? `Move its ${formatSats(m.balanceSat)} sats out first` : undefined}
            chevron={false}
            disabled={busy || m.balanceSat > 0}
            onClick={() => void remove()}
          />
        </OptionGroup>
      )}
      <p className="option-note">The mint holds these sats for you. Keep amounts small and use mints you trust.</p>
    </>
  );
}

/** Add a mint to a wallet: a suggested one, any address, or an ecash wallet you already have. */
export function AddMint({ wallet, onDone }: { wallet: string; onDone: () => void }) {
  const all = useWallet((s) => s.ecashMints);
  const wallets = useEcashWallets();
  const notify = useWallet((s) => s.notify);
  const [busy, run] = useBusy();
  const [url, setUrl] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const has = (u: string) => all.some((m) => m.mintUrl.replace(/\/+$/, "").toLowerCase() === u.replace(/\/+$/, "").toLowerCase());
  const mine = wallets.find((w) => w.id === wallet);
  // Ecash wallets of one mint that could join this one instead of standing alone.
  const others = wallets.filter((w) => w.id !== wallet && w.mints.length === 1);

  const add = (mintUrl: string) =>
    run(async () => {
      setAdding(mintUrl);
      try {
        const w = await api();
        const id = await w.ecashAddMint(wallet, mintUrl.trim());
        await ecashChanged();
        const added = useWallet.getState().ecashMints.find((m) => m.id === id);
        notify("ok", added?.splits === false ? `Added ${mintLabel({ mintUrl })}. It can't share a payment with your other mints, so it only pays on its own.` : `Added ${mintLabel({ mintUrl })} as a fallback`);
        onDone();
      } finally {
        setAdding(null);
      }
    });

  const combine = (other: string, name: string) =>
    run(async () => {
      if (!(await confirmDialog(`Combine ${name} into ${mine?.name ?? "this wallet"}? Its mint becomes a fallback here and its sats count in this balance. Its own card leaves the home screen.`, { ok: "Combine" }))) return;
      const o = wallets.find((w) => w.id === other);
      if (!mine || !o) return;
      const next = wallets.filter((w) => w.id !== other).map((w) => (w.id === wallet ? { ...w, mints: [...w.mints, ...o.mints] } : w));
      const { synced } = useWallet.getState();
      await setEcash({ wallets: walletsPref(next), ...(synced.privacy.hub === other ? { hub: wallet } : {}) });
      notify("ok", `${name} is part of ${mine.name} now`);
      onDone();
    });

  const custom = url.trim();
  return (
    <>
      <div className="option-group">
        <label className="mint-input">
          <Icon name="link" size={18} />
          <span className="visually-hidden">Mint address</span>
          <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="Paste any mint address" inputMode="url" autoCapitalize="off" autoCorrect="off" spellCheck={false} />
          {custom && (
            <button className="btn small primary" disabled={busy || !/^https:\/\/\S+\.\S+/.test(custom) || has(custom)} onClick={() => void add(custom)}>
              {adding === custom ? "Adding…" : "Add"}
            </button>
          )}
        </label>
      </div>
      {custom && has(custom) && <p className="option-note">That mint is already in your wallet.</p>}
      <p className="option-label-row">Suggested</p>
      <OptionGroup>
        {MINTS.map((s) => {
          const inWallet = has(s.value);
          return (
            <div className="option-row mint-suggest" key={s.value}>
              <span className="option-icon tone-electro" aria-hidden>
                <Icon name="bank" size={18} />
              </span>
              <span className="option-main">
                <span className="option-label">{s.label}</span>
                <span className="option-sub">{mintHost(s.value)}</span>
              </span>
              {inWallet ? (
                <span className="option-value">In wallet</span>
              ) : (
                <button className="btn small primary" disabled={busy} onClick={() => void add(s.value)} aria-label={`Add ${s.label}`}>
                  {adding === s.value ? "Adding…" : "Add"}
                </button>
              )}
            </div>
          );
        })}
      </OptionGroup>
      <p className="option-note">A new mint joins this wallet as a fallback. Your balance stays one number. Every suggested mint can share one payment with your others; a mint you paste in is checked when you add it.</p>
      {others.length > 0 && (
        <>
          <p className="option-label-row">Your other ecash wallets</p>
          <OptionGroup>
            {others.map((w) => (
              <OptionRow key={w.id} icon="stack" tone="violet" label={`Combine ${w.name}`} sub={`${mintLabel(w.mints[0])} · ${formatSats(w.balanceSat)} sats`} chevron={false} disabled={busy} onClick={() => void combine(w.id, w.name)} />
            ))}
          </OptionGroup>
        </>
      )}
    </>
  );
}
