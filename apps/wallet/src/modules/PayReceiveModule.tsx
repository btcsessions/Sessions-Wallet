import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../components/Icon";
import { usePos } from "../state/pos";
import { useWallet } from "../state/store";
import type { ModuleProps } from "./catalog";

export function PayReceiveModule({ module }: ModuleProps) {
  const { open, accounts } = useWallet();
  const small = module.size === "small";
  const canMove = accounts.length > 1;
  return (
    <div className={canMove && !small ? "three-actions" : "pay-receive"} style={small ? { gridTemplateColumns: "1fr" } : undefined}>
      <button className="btn primary" onClick={() => open({ name: "pay" })}>
        <Icon name="up" size={22} />
        Send
      </button>
      <ReceiveButton />
      {canMove && !small && (
        <button className="btn" onClick={() => open({ name: "move" })}>
          <Icon name="swap" size={22} />
          Transfer
        </button>
      )}
    </div>
  );
}

/**
 * Receive. With the point of sale on, holding it down offers "Charge a
 * customer" (and holding it doesn't start editing the home screen).
 */
function ReceiveButton() {
  const open = useWallet((s) => s.open);
  const editing = useWallet((s) => s.editing);
  const posOn = usePos((s) => s.settings.enabled);
  const [menu, setMenu] = useState<DOMRect | null>(null);
  const press = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number } | null>(null);
  const held = useRef(false);
  const button = useRef<HTMLButtonElement>(null);

  const cancel = () => {
    if (press.current) clearTimeout(press.current.timer);
    press.current = null;
  };
  useEffect(() => cancel, []);

  const down = (e: React.PointerEvent) => {
    if (!posOn || editing || e.button > 0) return;
    // The tile's own long-press (edit the home screen) doesn't start here.
    e.stopPropagation();
    held.current = false;
    cancel();
    press.current = {
      x: e.clientX,
      y: e.clientY,
      timer: setTimeout(() => {
        press.current = null;
        held.current = true;
        navigator.vibrate?.(12);
        setMenu(button.current?.getBoundingClientRect() ?? null);
      }, 450),
    };
  };
  const move = (e: React.PointerEvent) => {
    const p = press.current;
    if (p && Math.hypot(e.clientX - p.x, e.clientY - p.y) > 8) cancel();
  };

  return (
    <>
      <button
        ref={button}
        className="btn"
        aria-haspopup={posOn ? "menu" : undefined}
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={cancel}
        onPointerLeave={cancel}
        onPointerCancel={cancel}
        onContextMenu={(e) => {
          if (!posOn) return;
          // Right-click on a computer, or the system's long-press.
          e.preventDefault();
          cancel();
          held.current = true;
          setMenu(button.current?.getBoundingClientRect() ?? null);
        }}
        onClick={() => {
          if (held.current) {
            held.current = false;
            return;
          }
          open({ name: "receive" });
        }}
      >
        <Icon name="down" size={22} />
        Receive
      </button>
      {menu &&
        createPortal(
        <>
          <div className="sheet-scrim receive-menu-scrim" onClick={() => setMenu(null)} />
          <div
            className="receive-menu"
            role="menu"
            aria-label="Receive options"
            style={{ top: Math.min(menu.bottom + 10, window.innerHeight - 170), left: Math.max(12, Math.min(menu.left + menu.width / 2 - 150, window.innerWidth - 312)) }}
            onKeyDown={(e) => e.key === "Escape" && setMenu(null)}
          >
            <button role="menuitem" autoFocus onClick={() => (setMenu(null), open({ name: "receive" }))}>
              <span className="receive-menu-icon" aria-hidden>
                <Icon name="down" size={20} />
              </span>
              <span className="gift-lines">
                <span className="row-title">Receive</span>
                <span className="row-sub">Into one of your accounts</span>
              </span>
            </button>
            <button role="menuitem" className="pos-choice" onClick={() => (setMenu(null), usePos.getState().openTill())}>
              <span className="receive-menu-icon" aria-hidden>
                <Icon name="bag" size={20} />
              </span>
              <span className="gift-lines">
                <span className="row-title">Charge a customer</span>
                <span className="row-sub">Opens point of sale</span>
              </span>
            </button>
          </div>
        </>,
          document.body,
        )}
    </>
  );
}
