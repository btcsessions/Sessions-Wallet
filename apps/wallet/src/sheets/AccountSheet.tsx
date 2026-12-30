import { GroupLeaveOption, GroupNeeds, GroupOptions, GroupPills, useGroupOf } from "./GroupAccount";
import { InheritCard } from "./InheritSheets";
import { ActivityRow } from "../modules/ActivityModule";
import { walletAccounts } from "../modules/AccountModule";
import { DiscoverHot } from "../components/Discover";
import { LightningAddressCard, LightningAddressRow } from "./LightningAddressCard";
import { useEffect, useState, type CSSProperties } from "react";
import { api } from "../api";
import { Icon } from "../components/Icon";
import { CopyButton, Sheet, useBusy } from "../components/ui";
import { OptionGroup, OptionRow, OptionSwitch, OptionsPanel } from "../components/Options";
import type { AccountInfo, DetailRow, LightningAddress } from "../api/types";
import { DeviceIcon, deviceFor } from "../hw/devices";
import { SignerUnlockCode, isSessionsSigner, rememberSigner, signerFor } from "../hw/SignerUnlock";
import { amountParts, balanceText, errorText, formatFiat, formatSats, held } from "../format";
import { PendingClock } from "../components/PendingClock";
import { SpendingDeposits } from "../components/SpendingDeposits";
import { SpendingRecovery } from "../components/SpendingHealth";
import { EcashQuoteForm, useEcashCheck } from "../components/EcashClaim";
import { EcashContactNotice, useEcashDown } from "../components/EcashContact";
import { AddMint, MintsList, MintView } from "../components/EcashMints";
import { mintLabel, useAccountIntent, useWalletMints } from "../state/ecash";
import { SweepOption } from "../components/Sweep";
import { VaultKeys, VaultProposals } from "./VaultPanel";
import { useWallet } from "../state/store";
import { confirmDialog } from "../components/Confirm";
import { pinPrompt } from "../components/PinPrompt";
import { withCardFor } from "../modules/adopt";
import { useHomeCard } from "./AccountsSheet";
import { useLiquid } from "../state/liquid";

/** What the options panel is showing. Views opened straight from the screen (not through the menu) have no way back to the menu. */
type View = "menu" | "details" | "keys" | "quote" | "accounts" | "discover" | "address" | "mints" | "mint" | "add-mint";
const VIEW_TITLE: Record<Exclude<View, "menu">, string> = {
  details: "Wallet details",
  keys: "Keys",
  quote: "Collect a payment",
  accounts: "Accounts",
  discover: "Other accounts",
  address: "Lightning address",
  mints: "Mints",
  mint: "Mint",
  "add-mint": "Add a mint",
};

function mintHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url.replace(/^\w+:\/\//, "").replace(/\/.*$/, "");
  }
}

export function AccountSheet({ id }: { id: string }) {
  const a = useWallet((s) => s.accounts.find((x) => x.id === id));
  if (!a) return null;
  return <AccountView a={a} key={a.id} />;
}

/**
 * One account: balance, the three actions, anything that needs attention
 * now, and activity. Everything else is one tap away in the options panel.
 */
function AccountView({ a }: { a: AccountInfo }) {
  const id = a.id;
  const { accounts, activity, unit, price, currency, open, refresh, notify, close, cycleUnit } = useWallet();
  const privateOpen = useWallet((s) => s.privateOpen);
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  const sheet = useWallet((s) => s.sheet);
  const [busy, run] = useBusy();
  const [panel, setPanel] = useState<{ view: View; viaMenu: boolean } | null>(null);
  const [lnAddress, setLnAddress] = useState<LightningAddress | null | undefined>(undefined);
  const home = useHomeCard(a);
  const ecashCheck = useEcashCheck(id);
  const mintDown = useEcashDown(id);
  const mints = useWalletMints(id);
  const mintsDown = useWallet((s) => mints.filter((m) => m.active && s.ecashContact[m.id]?.error).length);
  const [mintId, setMintId] = useState<string | null>(null);
  const intent = useAccountIntent((s) => s.intent);
  // Sessions Signer: unlock the wallet saved on it without sending anything.
  const [unlocking, setUnlocking] = useState(false);
  const [signerPick, setSignerPick] = useState<number | null>(null);
  const signerSaved = a.custody.type === "hardware" && isSessionsSigner(a.custody.device) ? signerFor(id) : "none";

  const { value, suffix } = amountParts(held(a), unit, price, currency);
  // Under the balance: the same amount the other way (dollars under sats, sats under dollars).
  const other = unit === "fiat" ? `${formatSats(held(a))} sats` : price != null ? formatFiat(held(a), price, currency) : "";
  const items = activity.filter((p) => p.account === id);
  const siblings = walletAccounts(accounts, a);
  const switchable = siblings.length > 1 || (advanced && !!a.group);
  const accountNo = (a.accountIndex ?? Math.max(0, siblings.indexOf(a))) + 1;
  const spark = a.rail === "spark";
  const isLiquid = a.rail === "liquid";
  // "Liquid swaps": a switch on accounts that pay over Lightning.
  const liquidView = useLiquid((s) => s.view);
  const loadLiquid = useLiquid((s) => s.load);
  useEffect(() => {
    void loadLiquid();
  }, [loadLiquid, id]);
  const liquidSwaps = !!liquidView?.swaps.includes(id);
  const canLiquidSwap = !privateOpen && !!liquidView?.canSwitch.includes(id) && (advanced || liquidSwaps);
  const setLiquidSwaps = (on: boolean) =>
    run(async () => {
      await useLiquid.getState().setSwaps(id, on);
      notify("ok", on ? `${a.name} can now pay and be paid at Liquid addresses` : `Liquid swaps are off for ${a.name}`);
    });

  useEffect(() => {
    if (!spark) return;
    let alive = true;
    api()
      .then((w) => w.lightningAddress(id))
      .then((v) => alive && setLnAddress(v))
      .catch(() => alive && setLnAddress(null));
    return () => {
      alive = false;
    };
  }, [id, spark]);

  // Anything opening over this screen (a sheet, a settings page) takes the panel away with it.
  useEffect(() => setPanel(null), [sheet]);
  // Sent here to see this wallet's mints (from Settings, or adding a mint).
  useEffect(() => {
    if (intent?.id !== id) return;
    setPanel({ view: intent.view, viaMenu: false });
    useAccountIntent.getState().clear();
  }, [intent, id]);

  const show = (view: View) => setPanel({ view, viaMenu: panel?.view === "menu" });
  const go = (next: Parameters<typeof open>[0]) => {
    setPanel(null);
    open(next);
  };

  // Hardware and watch-only accounts can be private: their keys are
  // elsewhere, so a forgotten PIN never loses funds.
  const makePrivate = () =>
    run(async () => {
      const pin = await pinPrompt(
        `Make ${a.name} private`,
        "Enter your private PIN (or choose one now). The account leaves your balance, activity and every list, and only shows after this PIN. Its labels aren't kept.",
        "Continue",
      );
      if (pin === null) return;
      const w = await api();
      try {
        const view = await w.privateOpen(pin);
        // Nothing under this PIN yet: type it again, so a slip of the
        // finger can't put the account behind a PIN nobody knows.
        if (!view.accounts.length) {
          const again = await pinPrompt("Enter the PIN again", "There's no way to reset it. If you forget it, add the account again from the device.", "Make private");
          if (again === null) return;
          if (!(await w.privateConfirm(again))) return notify("error", "Those PINs don't match. Nothing was changed.");
        }
        const newId = await w.makeAccountPrivate(a.id);
        // A screen that's been customised gets a card for it.
        const after = await w.privateView();
        const base = useWallet.getState().layout;
        if (after.modules && base) await w.privateSaveModules(withCardFor(after.accounts, after.modules, base, newId));
        notify("ok", `${a.name} is private now. Find it behind the lock on your home screen.`);
        useWallet.getState().showPage({ kind: "home" });
        close();
      } finally {
        await w.privateClose().catch(() => {});
        await refresh();
      }
    });

  const makePublic = () =>
    run(async () => {
      if (!(await confirmDialog(`Make ${a.name} an ordinary account again? It goes back into your balance, activity and lists.`, { ok: "Make public" }))) return;
      await (await api()).makeAccountPublic(a.id);
      await refresh();
      notify("ok", `${a.name} is back with your other accounts. Close private accounts to see it.`);
      close();
    });

  const remove = () =>
    run(async () => {
      if (privateOpen) {
        if (!(await confirmDialog(`Remove ${a.name} from your private accounts? Its bitcoin isn't touched: you can add it again from the device.`, { ok: "Remove", danger: true }))) return;
        await (await api()).removeAccount(a.id);
        await refresh();
        notify("ok", `Removed ${a.name}`);
        return close();
      }
      const again = a.custody.type === "hot" ? "Its keys come from your recovery phrase, so you can add it back any time." : "You can add it back any time.";
      if (!(await confirmDialog(`Remove ${a.name}? It's empty. ${again}`, { ok: "Remove", danger: true }))) return;
      await (await api()).removeAccount(a.id);
      await refresh();
      notify("ok", `Removed ${a.name}`);
      close();
    });

  const grp = useGroupOf(id);
  // Basic mode too, once it has been turned on from the add-hardware offer: it has to be reachable to change or switch off.
  const hasSweep = useWallet((s) => s.synced.sweep.some((r) => r.from === id));
  const isInherit = useWallet((s) => s.inherit.some((v) => v.account === id));
  const pill = (() => {
    const no = switchable ? <span className="soft">Account {accountNo}</span> : null;
    const chevron = (
      <span className="soft" aria-hidden>
        <Icon name="chevron" size={14} />
      </span>
    );
    switch (a.custody.type) {
      case "hardware": {
        const def = deviceFor(a.custody.device);
        const name = def.id !== "other" ? def.name : /hardware wallet|other device|cold storage/i.test(a.custody.device) ? "Hardware wallet" : a.custody.device;
        const inner = (
          <>
            <span className="acct-pill-icon" style={{ color: "var(--rail-hardware)" }}>
              <DeviceIcon device={a.custody.device} size={16} />
            </span>
            {name}
            {no}
          </>
        );
        return switchable ? (
          <button className="acct-pill" aria-label={`Switch account. ${name}, account ${accountNo}`} onClick={() => setPanel({ view: "accounts", viaMenu: false })}>
            {inner}
            {chevron}
          </button>
        ) : (
          <span className="acct-pill">{inner}</span>
        );
      }
      case "hot":
        return a.rail === "onchain" && switchable ? (
          <button className="acct-pill" aria-label={`Switch account. Account ${accountNo}`} onClick={() => setPanel({ view: "accounts", viaMenu: false })}>
            <span className="acct-pill-icon" style={{ color: "var(--rail-onchain)" }}>
              <Icon name="coins" size={16} />
            </span>
            Account {accountNo}
            {chevron}
          </button>
        ) : null;
      case "watchOnly":
        return (
          <span className="acct-pill">
            <span className="acct-pill-icon" style={{ color: "var(--rail-watch)" }}>
              <Icon name="eye" size={16} />
            </span>
            Watch-only
          </span>
        );
      case "multisig":
        if (grp) return <GroupPills account={id} groupId={grp.groupId} threshold={a.custody.threshold} total={a.custody.total} onKeys={() => setPanel({ view: "keys", viaMenu: false })} />;
        return (
          <button className="acct-pill" aria-label={`${a.custody.threshold} of ${a.custody.total} keys. Show the keys`} onClick={() => setPanel({ view: "keys", viaMenu: false })}>
            <span className="acct-pill-icon" style={{ color: "var(--rail-vault)" }}>
              <Icon name="shield" size={16} />
            </span>
            {a.custody.threshold} of {a.custody.total}
            <span className="soft">keys</span>
            {chevron}
          </button>
        );
      case "mint": {
        // One mint: its name. Several: just how many (which holds what is in Mints).
        const several = mints.length > 1;
        const what = several ? `${mints.length} mints` : mints[0] ? mintLabel(mints[0]) : mintHost(a.custody.url);
        return (
          <button
            className={`acct-pill${mintDown ? " offline" : ""}`}
            aria-label={`${several ? what : `Mint: ${what}`}${mintDown ? ", one can't be reached" : ""}. Opens mints`}
            onClick={() => setPanel({ view: "mints", viaMenu: false })}
          >
            <span className="acct-pill-icon" style={{ color: mintDown ? "var(--accent-ink)" : "var(--rail-ecash)" }}>
              <Icon name={mintDown ? "offline" : "bank"} size={16} />
            </span>
            <span className="acct-pill-text">{what}</span>
            {!several && <span className="soft">mint</span>}
            {mintDown && <span className="soft">{several ? `${mintsDown} offline` : "offline"}</span>}
            {chevron}
          </button>
        );
      }
    }
  })();

  // Connect to spend: a watch-only account of one key can be paired with the
  // device that holds it (never a watched vault). Asked once it's on screen.
  const [connectable, setConnectable] = useState(false);
  const watched = a.custody.type === "watchOnly";
  useEffect(() => {
    setConnectable(false);
    if (!watched) return;
    let live = true;
    void api()
      .then((w) => w.connectInfo(id))
      .then((i) => live && setConnectable(!i.refused))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [id, watched]);
  const connectToSpend = () => open({ name: "add-account", kind: "hardware", connect: id });

  const removable = a.id !== "spending" && (privateOpen || a.balance.confirmed + a.balance.pendingIn + a.balance.pendingOut === 0);

  const menu = (
    <>
      <OptionGroup>
        {connectable && <OptionRow icon="plug" tone="accent" label="Connect hardware to spend" sub="Send from this account with your device" onClick={() => go({ name: "add-account", kind: "hardware", connect: id })} />}
        {spark && (advanced || hasSweep) && <SweepOption account={a} />}
        {spark && advanced && <OptionRow icon="plug" tone="violet" label="Connected apps" sub="Nostr Wallet Connect" onClick={() => go({ name: "nwc" })} />}
        {a.custody.type === "multisig" && (
          <>
            <OptionRow icon="shield" tone="accent" label="Keys" value={`${a.custody.threshold} of ${a.custody.total}`} onClick={() => show("keys")} />
            <OptionRow icon="export" tone="violet" label="Export vault" onClick={() => go({ name: "vault-export", account: id })} />
            {grp && <GroupOptions account={id} groupId={grp.groupId} go={go} />}
          </>
        )}
        {a.rail === "ecash" && (
          <>
            <OptionRow
              icon="refresh"
              tone="electro"
              label="Check for missing ecash"
              sub={ecashCheck.checking ? "Checking the mint…" : undefined}
              chevron={false}
              disabled={ecashCheck.checking}
              onClick={() => void ecashCheck.check()}
            />
            <OptionRow icon="hash" tone="violet" label="Collect by quote ID" onClick={() => show("quote")} />
            {a.custody.type === "mint" && <OptionRow icon="bank" tone="accent" label="Mints" value={mints.length > 1 ? String(mints.length) : mints[0] ? mintLabel(mints[0]) : mintHost(a.custody.url)} onClick={() => show("mints")} />}
          </>
        )}
        {a.rail === "onchain" && a.custody.type === "hot" && <PayjoinOption account={id} />}
        {advanced && a.rail === "onchain" && <OptionRow icon="coins" tone="accent" label="Coins and labels" onClick={() => go({ name: "coins", account: id })} />}
        {advanced && a.group === "hot" && <OptionRow icon="search" tone="electro" label="Other accounts" sub="Find more from your recovery phrase" onClick={() => show("discover")} />}
        {privateOpen ? (
          <OptionRow icon="eye" tone="violet" label="Make public again" chevron={false} disabled={busy} onClick={() => void makePublic()} />
        ) : (
          (a.custody.type === "hardware" || a.custody.type === "watchOnly") && (
            <OptionRow icon="lock" tone="violet" label="Make private" sub="Behind a PIN, out of your balance" disabled={busy} onClick={() => void makePrivate()} />
          )
        )}
        {!privateOpen && home && <OptionSwitch icon="home" tone="electro" label="Show on home screen" checked={home.shown} onChange={() => void home.toggle()} />}
        <OptionRow icon="key" label="Wallet details" onClick={() => show("details")} />
      </OptionGroup>
      {canLiquidSwap && (
        <>
          <p className="option-heading">Liquid</p>
          <OptionGroup>
            <OptionSwitch icon="drop" tone="electro" label="Liquid swaps" sub="Pay and get paid at Liquid addresses" checked={liquidSwaps} disabled={busy} onChange={(on) => void setLiquidSwaps(on)} />
            <OptionRow icon="swap" label="Swap service" value={liquidView?.provider ?? "Indra"} onClick={() => go({ name: "about-liquid" })} />
          </OptionGroup>
          <p className="option-note">This account never holds L-BTC. Each Liquid payment is swapped to or from Lightning as it happens: 1,000 to 1,000,000 sats, 0.25% plus a few sats.</p>
        </>
      )}
      {isLiquid && (
        <OptionGroup>
          <OptionRow
            icon="refresh"
            tone="electro"
            label="Check the Liquid chain now"
            chevron={false}
            disabled={busy}
            onClick={() =>
              void run(async () => {
                await (await api()).liquidRefresh();
                await refresh();
                notify("ok", "Up to date");
              })
            }
          />
          <OptionRow icon="info" tone="violet" label="About Liquid" sub="Who holds the bitcoin behind L-BTC" onClick={() => go({ name: "about-liquid" })} />
        </OptionGroup>
      )}
      {grp && <GroupLeaveOption account={id} go={go} />}
      {removable && !grp && (
        <OptionGroup>
          <OptionRow icon="trash" tone="danger" label={`Remove ${a.name}`} chevron={false} disabled={busy} onClick={() => void remove()} />
        </OptionGroup>
      )}
      {a.custody.type === "mint" && (
        <p className="option-note">
          {mints.length > 1 ? "Held by your mints" : `Held by the mint at ${a.custody.url}`}. Keep amounts small and transfer larger ones to Spending or a vault.
        </p>
      )}
    </>
  );

  if (unlocking && signerSaved !== "none" && a.custody.type === "hardware") {
    return (
      <Sheet
        title="Unlock signer"
        left={
          <button className="text-button" onClick={() => setUnlocking(false)}>
            Back
          </button>
        }
      >
        <div className="hw-hero" style={{ width: 64, height: 64, borderRadius: 18, marginBottom: 12 }}>
          <DeviceIcon device={a.custody.device} size={38} />
        </div>
        <SignerUnlockCode
          signer={signerPick ?? signerSaved}
          onSigner={(n) => {
            setSignerPick(n);
            rememberSigner(id, n);
          }}
          notice="On your signer, press Unlock and scan this code. It stays unlocked until you switch it off."
        />
        <button className="btn primary block" style={{ marginTop: 14 }} onClick={() => setUnlocking(false)}>
          Done
        </button>
      </Sheet>
    );
  }

  const view = panel?.view;
  return (
    <Sheet
      title={a.name}
      left={
        <button className="icon-button" aria-label={`${a.name} options`} onClick={() => setPanel({ view: "menu", viaMenu: false })}>
          <Icon name="sliders" size={22} />
        </button>
      }
    >
      {pill && <div className={`acct-pill-row${grp ? " gv-pills" : ""}`}>{pill}</div>}
      <div className="amount-entry acct-balance">
        <div className="big-stat num" style={{ "--len": value.length + (suffix ? 3 : 0) } as CSSProperties}>
          {/* Tap the amount to see it in sats, BTC or money, as on the home screen's total. */}
          <button className="acct-unit" onClick={cycleUnit} aria-label={`${a.name}: ${value} ${suffix}. Tap to change unit.`}>
            {value}
            {suffix && <span className="balance-unit">{suffix}</span>}
          </button>
          <PendingClock sats={a.balance.pendingIn} size={18} />
        </div>
        {other && <div className="balance-sub">{balanceText(other)}</div>}
      </div>

      <div className="three-actions acct-actions" style={{ gridTemplateColumns: `repeat(${a.pays.length > 0 ? (accounts.length > 1 ? 3 : 2) : connectable ? 2 : 1}, 1fr)` }}>
        {connectable && (
          <button className="btn primary" onClick={connectToSpend}>
            <Icon name="plug" size={20} />
            Connect to spend
          </button>
        )}
        {a.pays.length > 0 && (
          <button className="btn primary" onClick={() => open({ name: "pay", from: a.id })}>
            <Icon name="up" size={20} />
            Send
          </button>
        )}
        <button className="btn" onClick={() => open({ name: "receive", account: a.id })}>
          <Icon name="down" size={20} />
          Receive
        </button>
        {a.pays.length > 0 && accounts.length > 1 && (
          <button className="btn" onClick={() => open({ name: "move", from: a.id })}>
            <Icon name="swap" size={20} />
            Transfer
          </button>
        )}
      </div>

      {connectable && <p className="cts-hint">Have this account's hardware wallet? Connect it once to send from here.</p>}

      {signerSaved !== "none" && (
        <button className="btn block" style={{ marginTop: 10 }} onClick={() => setUnlocking(true)}>
          <Icon name="lock" size={16} />
          Unlock signer
        </button>
      )}

      {a.scanning && (
        <div className="acct-alert quiet" role="status">
          <div className="acct-alert-line">
            <span className="spinner small" aria-hidden />
            <span className="grow">
              {isLiquid && a.scanError ? "Couldn't read the Liquid chain yet" : "Loading this wallet's history"}
              {(a.scanStatus || a.scanError) && <small className="muted">{isLiquid ? (a.scanError ?? a.scanStatus) : (a.scanStatus ?? a.scanError)}</small>}
            </span>
          </div>
        </div>
      )}
      {spark && <SpendingRecovery account={id} />}
      {spark && <SpendingDeposits account={id} />}
      {a.rail === "ecash" && <EcashContactNotice account={id} />}
      {isInherit && <InheritCard account={id} />}
      {a.custody.type === "multisig" && (grp ? <GroupNeeds account={id} /> : <VaultProposals account={id} />)}
      {spark && <LightningAddressRow address={lnAddress} onClaim={() => setPanel({ view: "address", viaMenu: false })} />}

      {isLiquid && (
        <div className="group" style={{ marginTop: 14 }}>
          <button className="cell" onClick={() => open({ name: "about-liquid" })}>
            <span className="grow">
              About Liquid
            </span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
      )}

      <p className="group-label acct-activity-label">Activity</p>
      {items.length ? (
        <ul className="list">
          {items.map((p) => (
            <ActivityRow key={p.id} p={p} back={a.id} plain />
          ))}
        </ul>
      ) : (
        <p className="empty">Nothing here yet.</p>
      )}

      {view && (
        <OptionsPanel
          title={view === "menu" ? `${a.name} options` : view === "mint" ? (mints.find((m) => m.id === mintId) ? mintLabel(mints.find((m) => m.id === mintId)!) : "Mint") : VIEW_TITLE[view]}
          onClose={() => setPanel(null)}
          onBack={
            view === "mint" || view === "add-mint"
              ? () => setPanel({ view: "mints", viaMenu: panel.viaMenu })
              : view !== "menu" && panel.viaMenu
                ? () => setPanel({ view: "menu", viaMenu: false })
                : undefined
          }
        >
          {view === "mints" && (
            <MintsList
              wallet={id}
              onMint={(m) => {
                setMintId(m);
                setPanel({ view: "mint", viaMenu: panel.viaMenu });
              }}
              onAdd={() => setPanel({ view: "add-mint", viaMenu: panel.viaMenu })}
            />
          )}
          {view === "mint" && mintId && <MintView mint={mintId} onGone={() => setPanel({ view: "mints", viaMenu: panel.viaMenu })} />}
          {view === "add-mint" && <AddMint wallet={id} onDone={() => setPanel({ view: "mints", viaMenu: panel.viaMenu })} />}
          {view === "menu" && menu}
          {view === "details" && <WalletDetails id={id} name={a.name} />}
          {view === "keys" && <VaultKeys account={id} />}
          {view === "quote" && <EcashQuoteForm account={id} onDone={() => setPanel(null)} />}
          {view === "discover" && <DiscoverHot />}
          {view === "address" && (
            <LightningAddressCard
              account={id}
              onChange={(v) => {
                setLnAddress(v);
                setPanel(null);
              }}
            />
          )}
          {view === "accounts" && (
            <OptionGroup>
              {siblings.map((x, i) => (
                <OptionRow
                  key={x.id}
                  icon={x.custody.type === "hardware" ? <DeviceIcon device={x.custody.device} size={18} /> : "coins"}
                  tone={x.id === id ? "accent" : "plain"}
                  label={x.name}
                  sub={`Account ${(x.accountIndex ?? i) + 1} · ${balanceText(`${formatSats(x.balance.confirmed)} sats`)}`}
                  value={x.id === id ? <Icon name="check" size={18} /> : undefined}
                  chevron={false}
                  onClick={() => (x.id === id ? setPanel(null) : go({ name: "account", id: x.id }))}
                />
              ))}
              {advanced && (
                <OptionRow
                  icon="plus"
                  tone="electro"
                  label="Add an account"
                  sub={a.group === "hot" ? "Another account from your recovery phrase" : "Another account from this device"}
                  onClick={() => go({ name: "add-account", kind: a.group === "hot" ? "savings" : "hardware" })}
                />
              )}
            </OptionGroup>
          )}
        </OptionsPanel>
      )}
    </Sheet>
  );
}

/** On-chain options: offer payjoin when receiving. */
function PayjoinOption({ account }: { account: string }) {
  const notify = useWallet((s) => s.notify);
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    api()
      .then((a) => a.payjoinReceive(account))
      .then(setOn)
      .catch(() => setOn(false));
  }, [account]);
  const toggle = async (v: boolean) => {
    setOn(v);
    try {
      await (await api()).setPayjoinReceive(account, v);
    } catch (e) {
      setOn(!v);
      notify("error", errorText(e));
    }
  };
  return (
    <OptionSwitch icon="shield" tone="electro" label="Payjoin when receiving" sub="More private, when the sender supports it" checked={!!on} disabled={on === null} onChange={(v) => void toggle(v)}>
      {on && (
        <p className="option-note">
          Payjoin-capable senders mix one of your coins into their payment, which breaks common chain analysis. Makes your receive QR longer. Needs at least one confirmed coin in this wallet; otherwise a normal address is shown.
        </p>
      )}
    </OptionSwitch>
  );
}

/** Rows only shown in Advanced mode. */
const TECHNICAL = new Set(["Address type", "Fingerprint", "Derivation path", "Extended public key", "Descriptor", "Receives with", "Account id", "Policy"]);

/** Options › Wallet details: the name, and the technical details of the account. */
function WalletDetails({ id, name }: { id: string; name: string }) {
  const advanced = useWallet((s) => s.layout?.advanced ?? false);
  const [rows, setRows] = useState<DetailRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.accountDetails(id))
      .then((r) => alive && setRows(r))
      .catch((e) => alive && setError(errorText(e)));
    return () => {
      alive = false;
    };
  }, [id]);

  return (
    <>
      <RenameRow id={id} name={name} />
      <div className="group details">
        {error && <div className="cell field-error">{error}</div>}
        {!rows && !error && <div className="cell empty">Loading…</div>}
        {rows
          ?.filter((r) => advanced || !TECHNICAL.has(r.label))
          .map((r, i) => (
            <div className="cell detail-row" key={`${r.label}-${i}`}>
              <span className="detail-label">{r.label}</span>
              <span className={`detail-value${r.mono ? " mono" : ""}`}>{r.value}</span>
              {r.mono && <CopyButton text={r.value} label="" />}
            </div>
          ))}
      </div>
    </>
  );
}

/** Every account can be labelled. */
function RenameRow({ id, name }: { id: string; name: string }) {
  const { refresh, notify } = useWallet();
  const [value, setValue] = useState(name);
  useEffect(() => setValue(name), [name]);
  const save = async () => {
    const v = value.trim();
    if (!v || v === name) return setValue(name);
    try {
      await (await api()).renameAccount(id, v);
      await refresh();
      notify("ok", "Renamed");
    } catch (e) {
      notify("error", errorText(e));
      setValue(name);
    }
  };
  return (
    <div className="group">
      <label className="cell">
        <span className="grow">Name</span>
        <input className="editable" aria-label="Wallet name" value={value} maxLength={32} style={{ textAlign: "right" }} onChange={(e) => setValue(e.target.value)} onBlur={() => void save()} onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()} />
      </label>
    </div>
  );
}
