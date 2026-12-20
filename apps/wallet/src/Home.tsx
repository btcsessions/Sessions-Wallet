import { GroupSetupTiles } from "./modules/GroupSetupTiles";
import { DndContext, DragOverlay, KeyboardSensor, MouseSensor, TouchSensor, useSensor, useSensors } from "@dnd-kit/core";
import { createPortal } from "react-dom";
import { noShift, tileCollisions, useLiveSort } from "./liveSort";
import { ChainWarning } from "./components/NodeConnection";
import { SpendingWarning } from "./components/SpendingHealth";
import { EcashWarning } from "./components/EcashContact";
import { useHiddenModule } from "./state/ecash";
import { SortableContext, sortableKeyboardCoordinates, useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { useEffect, useRef, useState } from "react";
import type { InstalledModule } from "./api/types";
import { Icon } from "./components/Icon";
import { Scanner, scanText } from "./components/Scanner";
import { api } from "./api";
import { moduleDef, type ModuleDef } from "./modules/catalog";
import { useWallet } from "./state/store";
import { pinPrompt } from "./components/PinPrompt";
import { errorText } from "./format";
import { SweepOffers } from "./components/Sweep";
import { HardwareSuggestRow } from "./components/HardwareSuggest";
import { CheckinReminder } from "./components/Checkins";

/** Set by setup when Basic was chosen; cleared the first time the tip is dismissed. This device only. */
export const BASIC_TIP = "basicTip";

/** What a tile needs to know about its module (the Spend screen brings its own). */
export type TileDef = Pick<ModuleDef, "name" | "sizes" | "component">;

export function Tile({
  module,
  editing,
  def: given,
  onRemove,
  onResize,
  overlay = false,
}: {
  module: InstalledModule;
  editing: boolean;
  /** The copy that follows the finger while this tile is dragged (in a `DragOverlay`): not a place in the grid. */
  overlay?: boolean;
  def?: TileDef;
  onRemove?: (id: string) => void;
  onResize?: (id: string, sizes: InstalledModule["size"][]) => void;
}) {
  const wallet = useWallet();
  const { setEditing } = wallet;
  const removeModule = onRemove ?? wallet.removeModule;
  const resizeModule = onResize ?? wallet.resizeModule;
  const def: TileDef | undefined = given ?? moduleDef(module.id);
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: overlay ? `${module.id}::dragging` : module.id, disabled: overlay || !editing });
  const press = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number } | null>(null);

  // Cancel a pending long-press as soon as the page scrolls.
  useEffect(() => {
    const onScroll = () => cancelPress();
    window.addEventListener("scroll", onScroll, { passive: true, capture: true });
    return () => window.removeEventListener("scroll", onScroll, { capture: true });
  }, []);

  if (!def) return null;
  const Comp = def.component;

  // Long-press (finger held still) enters edit mode, like the iOS home screen.
  // Any real movement, a scroll, or the browser taking the gesture cancels it.
  const startPress = (e: React.PointerEvent) => {
    if (editing || e.button > 0) return;
    cancelPress();
    press.current = {
      x: e.clientX,
      y: e.clientY,
      timer: setTimeout(() => {
        press.current = null;
        navigator.vibrate?.(12);
        setEditing(true);
      }, 500),
    };
  };
  function cancelPress() {
    if (press.current) clearTimeout(press.current.timer);
    press.current = null;
  }
  // Tapping anywhere on a card (not on one of its buttons) does what tapping
  // its main area does, e.g. opens the account.
  const tap = (e: React.MouseEvent<HTMLDivElement>) => {
    if (editing) return;
    const target = e.target as HTMLElement;
    const own = target.closest("button, a, input, select, textarea, label, [role=button], [data-no-tap]");
    if (own && own !== e.currentTarget && e.currentTarget.contains(own)) return;
    e.currentTarget.querySelector<HTMLElement>("[data-tile-open]")?.click();
  };
  const movePress = (e: React.PointerEvent) => {
    const p = press.current;
    if (p && Math.hypot(e.clientX - p.x, e.clientY - p.y) > 8) cancelPress();
  };

  return (
    <div
      ref={setNodeRef}
      className={`tile ${overlay ? "dragging" : isDragging ? "landing" : ""}`}
      data-size={module.size}
      // Moved, never scaled: a tile keeps its own size while it makes room. The dragged tile's own place
      // stays put as an outline (the copy in the overlay is what follows the finger).
      style={overlay ? undefined : { transform: isDragging ? undefined : CSS.Translate.toString(transform), transition }}
      onPointerDown={startPress}
      onPointerUp={cancelPress}
      onPointerLeave={cancelPress}
      onPointerCancel={cancelPress}
      onPointerMove={movePress}
      onContextMenu={(e) => e.preventDefault()}
      onClick={tap}
      {...(editing ? { ...attributes, ...listeners, "aria-label": `${def.name}. Drag to reorder.` } : {})}
    >
      {editing && (
        <>
          <button className="tile-badge remove" aria-label={`Remove ${def.name}`} onPointerDown={(e) => e.stopPropagation()} onClick={() => removeModule(module.id)}>
            <Icon name="minus" size={14} stroke={3} />
          </button>
          {def.sizes.length > 1 && (
            <button className="tile-badge resize" aria-label={`Resize ${def.name}`} onPointerDown={(e) => e.stopPropagation()} onClick={() => resizeModule(module.id, def.sizes)}>
              <Icon name="resize" size={13} stroke={2.5} />
            </button>
          )}
        </>
      )}
      <Comp module={module} />
    </div>
  );
}

/** The most a nearly-fitting home screen is tightened by, in pixels. */
const HOME_SQUEEZE_MAX = 24;

export function Home({ title = "Sessions Wallet" }: { title?: string }) {
  const { layout, editing, setEditing, reorder, open, sync, syncing, isMock, unavailable, accounts, notify } = useWallet();
  const hideBalances = useWallet((s) => s.hideBalances);
  const inPrivate = useWallet((s) => s.privateOpen);
  const hiddenModule = useHiddenModule();
  const leavePrivate = useWallet((s) => s.leavePrivate);
  // Private accounts left in the background go back out of sight.
  useEffect(() => {
    if (!inPrivate) return;
    let hiddenAt = 0;
    const onVis = () => {
      if (document.hidden) hiddenAt = Date.now();
      else if (hiddenAt && Date.now() - hiddenAt > 2 * 60_000) void leavePrivate();
    };
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, [inPrivate, leavePrivate]);
  const [opening, setOpening] = useState(false);
  // Shown once, after a wallet is set up in Basic: where Advanced lives.
  const [basicTip, setBasicTip] = useState(() => {
    try {
      return localStorage.getItem(BASIC_TIP) === "1";
    } catch {
      return false;
    }
  });
  const doneWithTip = () => {
    if (!basicTip) return;
    setBasicTip(false);
    try {
      localStorage.removeItem(BASIC_TIP);
    } catch {
      /* best effort */
    }
  };
  // The lock is on every wallet's home screen, private accounts or not.
  const openPrivate = async () => {
    const pin = await pinPrompt("Private accounts", "Enter your private PIN.");
    if (pin === null) return;
    setOpening(true);
    try {
      await useWallet.getState().enterPrivate(pin);
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setOpening(false);
    }
  };
  const [scanning, setScanning] = useState(false);
  // Choosing a module to add: the tiles hold still behind the sheet.
  const sheetOpen = useWallet((s) => s.sheet !== null);
  const sensors = useSensors(
    // Mouse: drag as soon as it moves. Touch: hold briefly, then drag, so a
    // quick swipe always scrolls the page, even in edit mode.
    useSensor(MouseSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, { activationConstraint: { delay: 220, tolerance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  // Just restored: quietly look for on-chain accounts this phrase used before.
  useEffect(() => {
    if (!useWallet.getState().restored) return;
    useWallet.setState({ restored: false });
    api()
      .then((a) => a.discoverHotAccounts())
      .then((found) => {
        const used = found.filter((f) => f.txCount > 0);
        if (used.length) open({ name: "discover", found: used });
      })
      .catch(() => {});
  }, [open]);

  useEffect(() => {
    void sync();
    const t = setInterval(() => void sync(), 60_000);
    return () => clearInterval(t);
  }, [sync]);

  // While a wallet's history is loading, keep its progress note fresh.
  const loading = useWallet((s) => s.accounts.some((a) => a.scanning));
  useEffect(() => {
    if (!loading) return;
    const t = setInterval(() => void useWallet.getState().refresh(), 5_000);
    return () => clearInterval(t);
  }, [loading]);

  // A home screen that is only a little taller than the phone shouldn't
  // scroll by a few pixels (0.1.99): take the difference out of the spare
  // room under the last card and under the title. Anything taller scrolls
  // as before.
  const root = useRef<HTMLElement>(null);
  const cards = layout?.modules.length ?? 0;
  useEffect(() => {
    const el = root.current;
    if (!el || !el.closest(".with-tabs")) return;
    const fit = () => {
      const had = parseFloat(el.style.getPropertyValue("--home-squeeze")) || 0;
      // What it would overflow by with nothing taken out.
      const over = Math.ceil(el.getBoundingClientRect().height + had - window.innerHeight);
      const take = !editing && over > 0 && over <= HOME_SQUEEZE_MAX ? over : 0;
      if (take !== had) el.style.setProperty("--home-squeeze", `${take}px`);
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    window.addEventListener("resize", fit);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", fit);
    };
  }, [editing, cards]);

  // Every card, hidden ones included: reordering must not drop them.
  const ids = (layout?.modules ?? []).map((m) => m.id);
  // While a tile is dragged the others take the places they would have if
  // it were dropped there; the layout is saved only on the drop.
  const sort = useLiveSort(ids, (order) => void reorder(order));
  if (!layout) return null;
  const byId = new Map(layout.modules.map((m) => [m.id, m]));
  const ordered = sort.order.flatMap((id) => byId.get(id) ?? []);
  const shown = inPrivate ? ordered : ordered.filter((m) => !hiddenModule(m.id));

  return (
    <main ref={root} className={`app ${editing ? "editing" : ""} ${sheetOpen ? "sheet-open" : ""}`}>
      {isMock && <p className="mock-banner">Design preview with pretend sats. Real funds only move in the app.</p>}
      <div className="topbar">
        {editing ? (
          <button className="icon-button filled" aria-label="Add a module" onClick={() => open({ name: "gallery" })}>
            <Icon name="plus" size={18} stroke={2.5} />
          </button>
        ) : inPrivate ? (
          <button className="text-button strong" onClick={() => void leavePrivate()}>
            Close
          </button>
        ) : (
          <button className={`icon-button${basicTip ? " tip-ring" : ""}`} aria-label="Settings" onClick={() => (doneWithTip(), open({ name: "settings" }))}>
            <Icon name="gear" size={22} stroke={1.8} />
          </button>
        )}
        <div className="topbar-actions">
          {!editing && (
            <button className="icon-button" aria-label={hideBalances ? "Show balances" : "Hide balances"} aria-pressed={hideBalances} onClick={() => useWallet.getState().setHideBalances(!hideBalances)}>
              <Icon name={hideBalances ? "eye-off" : "eye"} size={20} stroke={1.8} />
            </button>
          )}
          {!editing && !inPrivate && (
            <button className="icon-button" aria-label="Private accounts" onClick={() => void openPrivate()} disabled={opening}>
              <Icon name="lock" size={20} stroke={1.8} />
            </button>
          )}
          {!editing && !inPrivate && (
            <button className="icon-button" aria-label="Scan a QR code" onClick={() => setScanning(true)}>
              <Icon name="scan" size={20} stroke={1.8} />
            </button>
          )}
          {!editing && (
            <button className="icon-button" aria-label="Refresh" onClick={() => void sync(true)} disabled={syncing}>
              <span style={{ display: "grid", animation: syncing ? "spin 0.9s linear infinite" : undefined }}>
                <Icon name="refresh" size={20} stroke={1.8} />
              </span>
            </button>
          )}
          <button className={`text-button ${editing ? "strong" : ""}`} onClick={() => setEditing(!editing)}>
            {editing ? "Done" : "Edit"}
          </button>
        </div>
      </div>
      {basicTip && !editing && !inPrivate && (
        <div className="basic-tip" role="status">
          <strong>You're in Basic</strong>
          <p>Want coin control, vaults or your own node? Switch to Advanced here in Settings, any time.</p>
          <button className="btn small" onClick={doneWithTip}>
            Got it
          </button>
        </div>
      )}
      <h1 className="large-title">{title}</h1>
      {inPrivate && accounts.length === 0 && (
        <section className="private-empty">
          <span className="pin-badge" aria-hidden>
            <Icon name="lock" size={24} stroke={1.9} />
          </span>
          <h2>No private accounts set up yet.</h2>
          <p>
            A private account stays out of your balance, your activity and every list in the wallet. It only shows here, after its PIN.
          </p>
          <div className="group">
            <button className="cell" onClick={() => open({ name: "add-account", kind: "hardware" })}>
              <span className="row-icon">
                <Icon name="device" size={18} />
              </span>
              <span className="grow">
                <span className="row-title">Add a hardware wallet</span>
                <span className="row-sub">Trezor, Ledger, Coldcard, Jade and others</span>
              </span>
              <Icon name="chevron" size={16} />
            </button>
            <button className="cell" onClick={() => open({ name: "add-account", kind: "watchOnly" })}>
              <span className="row-icon">
                <Icon name="eye" size={18} />
              </span>
              <span className="grow">
                <span className="row-title">Watch a wallet</span>
                <span className="row-sub">A descriptor, an xpub or a multisig wallet</span>
              </span>
              <Icon name="chevron" size={16} />
            </button>
          </div>
          <p className="private-empty-note">
            Only hardware and watch-only accounts can be private, so a forgotten PIN never costs you bitcoin. To move an account you already have, open it and choose Make private under Wallet details.
          </p>
        </section>
      )}
      {!inPrivate && unavailable.map((u) => (
        <p className="notice" key={u.id} role="status">
          <strong>{u.name ?? accounts.find((a) => a.id === u.id)?.name ?? (u.id === "spending" ? "Spending" : u.id)} is unavailable.</strong> {u.reason}, then lock and unlock to try again.
        </p>
      ))}

      <ChainWarning />
      {!editing && !inPrivate && <SpendingWarning />}
      {!editing && !inPrivate && <EcashWarning />}
      {!editing && !inPrivate && <HardwareSuggestRow />}
      {!editing && !inPrivate && <SweepOffers />}
      {!editing && !inPrivate && <CheckinReminder />}

      <DndContext sensors={sensors} collisionDetection={tileCollisions} {...sort.handlers}>
        <SortableContext items={shown.map((m) => m.id)} strategy={noShift}>
          <div className="grid">
            {shown.map((m) => (
              <Tile key={m.id} module={m} editing={editing} />
            ))}
            {!inPrivate && <GroupSetupTiles editing={editing} />}
            {editing && (
              <button className="add-tile" onClick={() => open({ name: "gallery" })}>
                <Icon name="plus" size={22} />
                Add a module
              </button>
            )}
          </div>
        </SortableContext>
        {/* Drawn at the top of the document: the tab pages slide with a transform, which would pin it to the page, not the screen. */}
        {createPortal(<div className="editing drag-copy"><DragOverlay dropAnimation={null}>{sort.active && byId.get(sort.active) ? <Tile overlay module={byId.get(sort.active)!} editing /> : null}</DragOverlay></div>, document.body)}
      </DndContext>

      {!editing && !inPrivate && shown.length <= 3 && (
        <p className="subtitle" style={{ margin: "22px 0 0", textAlign: "center" }}>
          Want more? {useWallet.getState().desktop ? "Click" : "Tap"} Edit to add savings, a vault, hardware wallets, ecash and more.
        </p>
      )}
      {scanning && (
        <Scanner
          hint="Scan an address, invoice or ecash token to send or receive."
          onClose={() => setScanning(false)}
          onResult={(r) => {
            setScanning(false);
            scanText(r)
              .then((text) => open({ name: "pay", prefill: text }))
              .catch(() => notify("error", "That QR code isn't something this wallet can pay or receive."));
          }}
        />
      )}
      <style>{"@keyframes spin { to { transform: rotate(360deg); } }"}</style>
    </main>
  );
}
