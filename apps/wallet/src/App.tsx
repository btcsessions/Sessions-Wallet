import { useGroups } from "./state/groups";
import { setDeviceOffset } from "./clock";
import { InheritPrompts } from "./sheets/InheritPrompts";
import { RenewPasskeyPrompt } from "./components/RenewPasskey";
import { Fragment, useEffect } from "react";
import { lockAfterMinutes } from "./state/autolock";
import { refreshChainStatus } from "./components/NodeConnection";
import { refreshSpendingHealth, resetSpendingHealth } from "./components/SpendingHealth";
import { refreshEcashContact } from "./components/EcashContact";
import { ConfirmHost } from "./components/Confirm";
import { TransferPopups } from "./components/TransferPopups";
import { HardwareSuggestPopup, WhyHardwareSheet } from "./components/HardwareSuggest";
import { SweepSetupSheet } from "./components/Sweep";
import { PinHost } from "./components/PinPrompt";
import { api } from "./api";
import { DesktopShell, useDesktopLayout } from "./Desktop";
import { Home } from "./Home";
import { Lock, Onboarding } from "./Onboarding";
import { Toast } from "./components/ui";
import { AccountSheet } from "./sheets/AccountSheet";
import { AddAccountSheet } from "./sheets/AddAccountSheet";
import { AddHardwareSheet } from "./sheets/AddHardwareSheet";
import { HardwareCompareSheet } from "./sheets/HardwareCompareSheet";
import { EcashTokenSheet } from "./sheets/EcashTokenSheet";
import { GallerySheet } from "./sheets/GallerySheet";
import { MoveSheet } from "./sheets/MoveSheet";
import { AboutLiquidSheet, AddLiquidSheet, SwapSheet } from "./sheets/LiquidSheets";
import { PaySheet } from "./sheets/PaySheet";
import { ReceiveSheet } from "./sheets/ReceiveSheet";
import { SettingsSheet } from "./sheets/SettingsSheet";
import { AccountsSheet } from "./sheets/AccountsSheet";
import { TxSheet } from "./sheets/TxSheet";
import { CoinsSheet } from "./sheets/CoinsSheet";
import { DiscoverSheet } from "./sheets/DiscoverSheet";
import { ContactsSheet } from "./sheets/ContactsSheet";
import { CheckinSheet } from "./components/Checkins";
import { GroupSheet } from "./sheets/GroupSheet";
import { InheritCheckSheet, InheritResetSheet, InheritSecureSheet, InheritSetupSheet } from "./sheets/InheritSheets";
import { GroupJoinSheet } from "./sheets/GroupJoinSheet";
import { GroupChatSheet } from "./sheets/GroupChatSheet";
import { GroupHardwareSheet, GroupLeaveSheet, GroupVerifySheet } from "./sheets/GroupExtras";
import { GroupSpendSheet } from "./sheets/GroupSpendSheet";
import { NostrIdSheet } from "./sheets/NostrIdSheet";
import { DevicesSheet } from "./sheets/DevicesSheet";
import { NwcSheet } from "./sheets/NwcSheet";
import { VaultSheet } from "./sheets/VaultSheet";
import { VaultExportSheet } from "./sheets/VaultPanel";
import { ProposalSheet } from "./sheets/VaultSign";
import { useWallet } from "./state/store";
import { useSpend } from "./state/spend";
import { Spend, SpendTabs } from "./Spend";
import { TabSwipe } from "./components/TabSwipe";
import { BitrefillSheet } from "./sheets/BitrefillSheet";
import { BtcMapSheet, BtcPlaceSheet } from "./sheets/BtcMapSheet";
import { useBtcMap } from "./state/btcmap";
import { FreedomiaSheet } from "./sheets/FreedomiaSheet";
import { useFreedomia } from "./state/freedomia";
import { CardEditSheet, CardSheet, CardsSheet, PastOrdersSheet } from "./sheets/CardsSheet";
import { Trade } from "./Trade";
import { useTrade } from "./state/trade";
import { BitcoinWellSheet } from "./sheets/BitcoinWellSheet";
import { HodlHodlSheet } from "./sheets/HodlHodlSheet";
import { RoboSatsSheet } from "./sheets/RoboSatsSheet";
import { usePos } from "./state/pos";
import { PointOfSale } from "./pos/PointOfSale";

function ActiveSheet() {
  const sheet = useWallet((s) => s.sheet);
  if (!sheet) return null;
  // Keyed so each opening starts fresh.
  switch (sheet.name) {
    case "pay":
      return <PaySheet key={`pay-${sheet.from}-${sheet.bill?.payee ?? ""}`} prefill={sheet.prefill} from={sheet.from} bill={sheet.bill} returnTo={sheet.returnTo} />;
    case "receive":
      return <ReceiveSheet key={`r-${sheet.account}`} account={sheet.account} />;
    case "move":
      return <MoveSheet key={`m-${sheet.from}-${sheet.to}-${sheet.amount}`} from={sheet.from} to={sheet.to} amount={sheet.amount} />;
    case "gallery":
      return <GallerySheet key={sheet.screen ?? "home"} screen={sheet.screen} />;
    case "add-account":
      return sheet.kind === "hardware" ? <AddHardwareSheet key={sheet.connect ? `connect:${sheet.connect}` : (sheet.device ?? "pick")} thenSecure={sheet.thenSecure} start={sheet.device} connect={sheet.connect} /> : sheet.kind === "multisig" ? <VaultSheet /> : sheet.kind === "liquid" ? <AddLiquidSheet /> : <AddAccountSheet key={sheet.kind} kind={sheet.kind} />;
    case "swap":
      return <SwapSheet key={`s-${sheet.from}-${sheet.to}`} from={sheet.from} to={sheet.to} />;
    case "hw-compare":
      return <HardwareCompareSheet key={`${sheet.device ?? "list"}-${sheet.from ?? ""}`} device={sheet.device} from={sheet.from} thenSecure={sheet.thenSecure} />;
    case "why-hardware":
      return <WhyHardwareSheet />;
    case "sweep-offer":
      return <SweepSetupSheet key={sheet.to} to={sheet.to} />;
    case "about-liquid":
      return <AboutLiquidSheet back={sheet.back} />;
    case "vault":
      return <VaultSheet />;
    case "vault-export":
      return <VaultExportSheet account={sheet.account} />;
    case "proposal":
      return <ProposalSheet key={sheet.id} id={sheet.id} />;
    case "discover":
      return <DiscoverSheet found={sheet.found} />;
    case "coins":
      return <CoinsSheet account={sheet.account} />;
    case "tx":
      return <TxSheet key={sheet.id} id={sheet.id} back={sheet.back} />;
    case "account":
      return <AccountSheet key={sheet.id} id={sheet.id} />;
    case "settings":
      return <SettingsSheet key={sheet.page ?? "menu"} page={sheet.page} />;
    case "nwc":
      return <NwcSheet />;
    case "inherit-setup":
      return <InheritSetupSheet />;
    case "inherit-reset":
      return <InheritResetSheet key={sheet.account} account={sheet.account} />;
    case "inherit-check":
      return <InheritCheckSheet key={sheet.account} account={sheet.account} />;
    case "inherit-secure":
      return <InheritSecureSheet key={`${sheet.account}-${sheet.to ?? ""}`} account={sheet.account} to={sheet.to} />;
    case "group":
      return <GroupSheet key={sheet.groupId ?? "new"} groupId={sheet.groupId} />;
    case "group-join":
      return <GroupJoinSheet code={sheet.code} heir={sheet.heir} />;
    case "group-spend":
      return <GroupSpendSheet key={sheet.id} account={sheet.account} id={sheet.id} />;
    case "group-chat":
      return <GroupChatSheet key={sheet.groupId} groupId={sheet.groupId} spend={sheet.spend} />;
    case "group-verify":
      return <GroupVerifySheet groupId={sheet.groupId} />;
    case "group-leave":
      return <GroupLeaveSheet account={sheet.account} />;
    case "group-hw":
      return <GroupHardwareSheet key={sheet.account} account={sheet.account} device={sheet.device} />;
    case "nostr-id":
      return <NostrIdSheet />;
    case "devices":
      return <DevicesSheet />;
    case "accounts":
      return <AccountsSheet />;
    case "checkin":
      return <CheckinSheet />;
    case "contacts":
      return <ContactsSheet add={sheet.add} />;
    case "ecash-token":
      return <EcashTokenSheet account={sheet.account} />;
    case "bitrefill":
      return <BitrefillSheet key={sheet.product ?? sheet.category ?? "shop"} product={sheet.product} category={sheet.category} />;
    case "cards":
      return <CardsSheet />;
    case "bitrefill-orders":
      return <PastOrdersSheet />;
    case "card":
      return <CardSheet key={sheet.id} id={sheet.id} />;
    case "card-edit":
      return <CardEditSheet key={sheet.id ?? "new"} id={sheet.id} />;
    case "btcmap":
      return <BtcMapSheet />;
    case "freedomia":
      return <FreedomiaSheet />;
    case "btcmap-place":
      return <BtcPlaceSheet key={sheet.id} id={sheet.id} />;
    case "bitcoinwell":
      return <BitcoinWellSheet key={`${sheet.page ?? "buy"}:${sheet.payee ?? ""}`} page={sheet.page} then={sheet.then} payee={sheet.payee} />;
    case "hodlhodl":
      return <HodlHodlSheet key={`${sheet.page ?? ""}:${sheet.offer ?? ""}:${sheet.trade ?? ""}`} page={sheet.page} offer={sheet.offer} trade={sheet.trade} />;
    case "robosats":
      return <RoboSatsSheet key={`${sheet.side ?? ""}:${sheet.page ?? ""}:${sheet.trade ?? ""}:${sheet.back ?? ""}`} side={sheet.side} page={sheet.page} trade={sheet.trade} back={sheet.back} />;
  }
}

/** Shown while the engine starts, and with the reason if it fails. */
function Splash() {
  const { bootError, boot } = useWallet();
  return (
    <main className="center-screen" style={{ textAlign: "center", alignItems: "center" }}>
      <img className="welcome-mark" src="/icon.svg" alt="" />
      {bootError ? (
        <>
          <h1 className="welcome-title" style={{ fontSize: 22 }}>
            The wallet couldn't start
          </h1>
          <p className="request-text" style={{ maxWidth: 360 }}>
            {bootError}
          </p>
          <button className="btn primary" onClick={() => void boot()}>
            Try again
          </button>
        </>
      ) : (
        <p className="balance-sub">Starting…</p>
      )}
    </main>
  );
}

/** Screens worth coming back to after an auto-lock. */
const RESUME = ["group", "group-join", "group-spend", "group-chat", "group-hw", "group-verify", "vault", "account", "inherit-setup", "inherit-reset", "inherit-check", "inherit-secure"];
let resumeAt: ReturnType<typeof useWallet.getState>["sheet"] = null;

export function App() {
  const { status, boot } = useWallet();
  const desktop = useWallet((s) => s.desktop);
  const privateOpen = useWallet((s) => s.privateOpen);
  const hideBalances = useWallet((s) => s.hideBalances);
  const spendOn = useSpend((s) => s.enabled);
  const tradeOn = useTrade((s) => s.enabled);
  const posOpen = usePos((s) => s.open);
  // Phones: the Wallet, Spend and Buy/Sell tabs. Never with private accounts on screen.
  const tabs = (spendOn || tradeOn) && !desktop && !privateOpen;
  useDesktopLayout();

  // Locking closes the private accounts (the wallet drops them too).
  useEffect(() => {
    if (status !== "unlocked" && useWallet.getState().privateOpen) useWallet.setState({ privateOpen: false, accounts: [], activity: [], layout: null, loaded: false });
  }, [status]);

  useEffect(() => {
    void boot();
  }, [boot]);

  // Group vaults: cards and badges while the wallet is open; and back to
  // where the person was when the phone locked itself.
  useEffect(() => {
    if (status === "unlocked") {
      void useGroups.getState().start();
      if (resumeAt) {
        const at = resumeAt;
        resumeAt = null;
        useWallet.getState().open(at);
      }
    } else if (status === "locked" || status === "empty") {
      useGroups.getState().reset();
    }
  }, [status]);

  // The phone's own clock is the truth for every time shown (see clock.ts).
  useEffect(() => {
    const read = () =>
      void api()
        .then((a) => a.deviceUtcOffset())
        .then((m) => setDeviceOffset(m))
        .catch(() => {});
    read();
    const again = () => document.visibilityState === "visible" && read();
    document.addEventListener("visibilitychange", again);
    return () => document.removeEventListener("visibilitychange", again);
  }, []);

  // Join links (sessionswallet://join/CODE) from a text message or a browser.
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let stop: (() => void) | undefined;
    const handle = (urls: string[] | null) => {
      // The browser coming back from "Sign in with Bitrefill" (phones).
      const back = urls?.find((u) => u.startsWith("sessionswallet://bitrefill/"));
      if (back) void useSpend.getState().cameBack(back);
      const join = urls?.find((u) => u.startsWith("sessionswallet://join/"));
      if (!join) return;
      const st = useWallet.getState();
      // Anyone can accept an invitation to be an heir; the join screen
      // turns a group vault's invite away while Advanced is off.
      st.open({ name: "group-join", code: join, heir: !st.layout?.advanced });
    };
    void import("@tauri-apps/plugin-deep-link").then(async ({ onOpenUrl, getCurrent }) => {
      handle(await getCurrent().catch(() => null));
      stop = await onOpenUrl(handle);
    });
    return () => stop?.();
  }, []);

  // Spend: load it once the wallet is open, forget it when it locks, and
  // hear the browser come back after a sign-in (computers).
  useEffect(() => {
    if (status !== "unlocked") {
      useSpend.getState().clear();
      useBtcMap.getState().clear();
      useFreedomia.getState().clear();
      return;
    }
    if (spendOn) void useSpend.getState().refresh().catch(() => {});
    // What's kept on this device; nothing is asked of Freedomia here.
    if (spendOn) void useFreedomia.getState().load().catch(() => {});
  }, [status, spendOn]);
  // Point of sale: its settings once the wallet is open; a phone used as a
  // till goes straight to it. The till stays open through an auto-lock, so
  // unlocking comes back to it; a wallet removed from the device closes it.
  useEffect(() => {
    if (status === "unlocked") {
      void usePos
        .getState()
        .load()
        .then(() => {
          const p = usePos.getState();
          if (p.till && p.settings.enabled && !useWallet.getState().privateOpen) p.openTill();
        });
    } else if (status === "empty") {
      usePos.getState().closeTill();
      usePos.getState().clear();
    }
  }, [status]);
  // Buy/Sell: read what's kept here once the wallet is open, forget it when it locks.
  useEffect(() => {
    if (status !== "unlocked") {
      useTrade.getState().clear();
      return;
    }
    if (!tradeOn) return;
    void useTrade.getState().load().catch(() => {});
    void useTrade.getState().loadHodl().catch(() => {});
    // RoboSats: with no trade open this reads a file and connects nothing.
    void useTrade.getState().loadRobo(true).catch(() => {});
    let stop: (() => void) | undefined;
    void api()
      .then((a) => a.onRoboChange(() => void useTrade.getState().loadRobo().catch(() => {})))
      .then((s) => (stop = s));
    return () => stop?.();
  }, [status, tradeOn]);
  // The Freedomia window closed (computers).
  useEffect(() => {
    let stop: (() => void) | undefined;
    void api()
      .then((a) => a.onFreedomiaClosed((r) => void useFreedomia.getState().closed(r.reached)))
      .then((off) => (stop = off));
    return () => stop?.();
  }, []);
  useEffect(() => {
    let stop: (() => void) | undefined;
    void api()
      .then((a) => a.onSpendSignedIn((r) => void useSpend.getState().signedIn(r)))
      .then((off) => (stop = off));
    return () => stop?.();
  }, []);

  // Auto-lock after a minute in the background (computers: as chosen in Settings).
  useEffect(() => {
    let hiddenAt = 0;
    const onVis = async () => {
      const minutes = lockAfterMinutes();
      if (document.hidden) {
        hiddenAt = Date.now();
      } else if (minutes > 0 && hiddenAt && Date.now() - hiddenAt > minutes * 60_000 && useWallet.getState().status === "unlocked") {
        await (await api()).lock();
        // Come back to the same screen after unlocking (a vault being set up,
        // an account, a payment): being sent home each time is tedious.
        const at = useWallet.getState().sheet;
        resumeAt = at && RESUME.includes(at.name) && !useWallet.getState().privateOpen ? at : null;
        useWallet.setState({ status: "locked", sheet: null });
      }
    };
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, []);

  // Is the chain server reachable? Every minute while unlocked, and on return.
  useEffect(() => {
    if (status !== "unlocked") {
      useWallet.setState({ chain: null });
      return;
    }
    resetSpendingHealth();
    const check = () => void (refreshChainStatus(), refreshSpendingHealth(), refreshEcashContact());
    check();
    const t = setInterval(() => !document.hidden && check(), 60_000);
    const onVis = () => !document.hidden && check();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      clearInterval(t);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [status]);

  return (
    <>
      {/* macOS: the title bar is overlaid; this strip moves the window. */}
      {!desktop && <div className="window-drag" data-tauri-drag-region />}
      {status === "loading" && <Splash />}
      {status === "empty" && <Onboarding />}
      {status === "locked" && <Lock />}
      {status === "unlocked" && (
        // Keyed, so hiding or showing balances redraws every amount.
        <Fragment key={hideBalances ? "hidden" : "shown"}>
          {posOpen && !privateOpen ? (
            <PointOfSale />
          ) : privateOpen ? (
            <Home title="Private accounts" />
          ) : desktop ? (
            <DesktopShell />
          ) : tabs ? (
            <div className="with-tabs">
              <TabSwipe>{(tab) => (tab === "spend" ? <Spend /> : tab === "trade" ? <Trade /> : <Home />)}</TabSwipe>
              <SpendTabs />
            </div>
          ) : (
            <Home />
          )}
          {!(posOpen && !privateOpen) && <ActiveSheet />}
          {!posOpen && !privateOpen && <InheritPrompts />}
          {!posOpen && !privateOpen && <HardwareSuggestPopup />}
          {!posOpen && !privateOpen && <RenewPasskeyPrompt />}
        </Fragment>
      )}
      <Toast />
      <TransferPopups />
      <ConfirmHost />
      <PinHost />
    </>
  );
}
