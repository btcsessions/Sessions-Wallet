// What an inheritance vault brings to the home screen (since 0.1.99): the
// card's state as the timer runs down, and the pop-ups shown when the wallet
// is opened and there is something to say.
//
// * A reminder that has come due (the owner's reset, the heir's unlock). The
//   phone also shows these as notifications when the wallet is closed; one
//   that has been seen either way isn't shown again.
// * The heir, with no hardware wallet yet: "Do you have a hardware wallet
//   yet?", once at the start and once at the halfway point of each timer.
// * The heir, when the vault is finished with (claimed and empty, or empty
//   and the owner has left): hide it from the home screen, keep it, or
//   delete it.

import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { AccountInfo, InheritRole } from "../api/types";
import { Icon } from "../components/Icon";
import { held } from "../format";
import { useWallet } from "../state/store";
import { aboutBlocks } from "./InheritSheets";

/** What the vault's card says about its timer. `tone` colours the card. */
export function inheritState(role: InheritRole | undefined): { tag: string; tone: "soon" | "now" | "open" | "setup"; line: string } | null {
  if (!role) return null;
  if (role.role === "heir") {
    return role.unlockedSat > 0 ? { tag: "UNLOCKED", tone: "open", line: "Yours to move. Tap to secure it." } : null;
  }
  const left = role.blocksLeft;
  if (role.level === 2) {
    return { tag: "RESET NOW", tone: "now", line: left === 0 ? "Your heir can now move what has unlocked" : `Unlocks for your heir in ${aboutBlocks(left ?? 0)}` };
  }
  // The plan itself is in doubt: that outranks an early reminder.
  if (role.heirLeft) return { tag: "HEIR HAS LEFT", tone: "now", line: "Their app no longer has this vault" };
  if (role.level === 1) return { tag: "RESET SOON", tone: "soon", line: `Unlocks for your heir in ${aboutBlocks(left ?? 0)}` };
  if (role.needsDevice) return { tag: "FINISH SET-UP", tone: "setup", line: `Show the vault to your ${role.needsDevice}` };
  return null;
}

/** Any vault here wants attention: a dot on the Wallet tab. */
export function useInheritAttention(): boolean {
  return useWallet((s) => s.inherit.some((r) => (r.role === "owner" && (r.level > 0 || !!r.needsDevice || !!r.heirLeft)) || (r.role === "heir" && r.unlockedSat > 0)));
}

// Vaults the heir took off the home screen, and claims sent from this phone.
// Kept on this device only: a small convenience, nothing depends on it.
const HIDDEN = "sw.inherit.hidden";
const CLAIMED = "sw.inherit.claimed";
function readList(key: string): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}
function writeList(key: string, list: string[]) {
  try {
    localStorage.setItem(key, JSON.stringify([...new Set(list)].slice(-50)));
  } catch {
    /* storage unavailable: the prompt simply shows again */
  }
}
/** The heir has sent a claim from this vault on this phone. */
export function noteClaimed(account: string) {
  writeList(CLAIMED, [...readList(CLAIMED), account]);
}

const moduleId = (account: string) => `vault:${account}`;

type Prompt =
  | { kind: "notice"; role: InheritRole; name: string; key: string; title: string; body: string }
  | { kind: "hardware"; role: InheritRole; name: string; key: string }
  | { kind: "tidy"; role: InheritRole; name: string; key: string; left: boolean }
  | { kind: "heirleft"; role: InheritRole; name: string; key: string };

function candidates(inherit: InheritRole[], accounts: AccountInfo[]): Prompt[] {
  const out: Prompt[] = [];
  const hasHardware = accounts.some((a) => a.custody.type === "hardware" && a.rail === "onchain");
  const claimed = readList(CLAIMED);
  for (const role of inherit) {
    const account = accounts.find((a) => a.id === role.account);
    if (!account) continue;
    const name = account.name;
    if (role.notice) out.push({ kind: "notice", role, name, ...role.notice });
    if (role.role === "owner" && role.heirLeft) out.push({ kind: "heirleft", role, name, key: `inh:${role.account}:heirleft` });
    if (role.role !== "heir") continue;
    const empty = role.totalSat === 0 && held(account) === 0 && account.balance.pendingIn === 0;
    if (empty && (claimed.includes(role.account) || role.ownerLeft)) {
      out.push({ kind: "tidy", role, name, key: `inh:${role.account}:tidy`, left: role.ownerLeft && !claimed.includes(role.account) });
    } else if (!hasHardware && role.unlockedSat === 0 && !role.ownerLeft) {
      const half = role.blocksLeft !== null && role.blocksLeft <= role.blocks / 2;
      out.push({ kind: "hardware", role, name, key: half ? `inh:${role.account}:hw:half:${role.earliestUnlock}` : `inh:${role.account}:hw:start` });
    }
  }
  return out;
}

/** Mounted once on the home screen: one pop-up at a time, only with no sheet open. */
export function InheritPrompts() {
  const { inherit, accounts, layout, sheet, open, addModule, removeModule, notify, refresh } = useWallet();
  const privateOpen = useWallet((s) => s.privateOpen);
  const [showing, setShowing] = useState<Prompt | null>(null);
  const [explain, setExplain] = useState(false);
  // "Later" lasts until the app is next opened.
  const later = useRef(new Set<string>());
  const asking = useRef(false);

  // A hidden vault comes back when bitcoin arrives at one of its addresses.
  useEffect(() => {
    if (!layout) return;
    const hidden = readList(HIDDEN);
    if (!hidden.length) return;
    for (const id of hidden) {
      const a = accounts.find((x) => x.id === id);
      const on = layout.modules.some((m) => m.id === moduleId(id));
      if (!a || on) {
        writeList(HIDDEN, readList(HIDDEN).filter((x) => x !== id));
      } else if (held(a) + a.balance.pendingIn > 0) {
        writeList(HIDDEN, readList(HIDDEN).filter((x) => x !== id));
        void addModule({ id: moduleId(id), size: "medium" }).then(() => notify("ok", `${a.name} is back on your home screen: bitcoin arrived`));
      }
    }
  }, [accounts, layout, addModule, notify]);

  useEffect(() => {
    if (showing || sheet || privateOpen || asking.current) return;
    const next = candidates(inherit, accounts).find((p) => !later.current.has(p.key));
    if (!next) return;
    if (next.kind === "notice") {
      // A due reminder shows until it is acted on or put off.
      setShowing(next);
      return;
    }
    // A question is asked once: the wallet remembers that it was.
    asking.current = true;
    void api()
      .then((a) => a.inheritSeen(next.key))
      .then((first) => {
        if (first) {
          setExplain(false);
          setShowing(next);
        } else later.current.add(next.key);
      })
      .catch(() => later.current.add(next.key))
      .finally(() => (asking.current = false));
  }, [inherit, accounts, sheet, privateOpen, showing]);

  if (!showing || sheet || privateOpen) return null;
  const p = showing;
  const account = p.role.account;
  const done = () => {
    later.current.add(p.key);
    setShowing(null);
  };
  const seen = () =>
    void api()
      .then((a) => a.inheritSeen(p.key))
      .then(() => refresh())
      .catch(() => {});

  let icon: Parameters<typeof Icon>[0]["name"] = "clock";
  let tone = "accent";
  let title = "";
  let body = "";
  let actions: { label: string; kind?: "primary" | "quiet" | "danger"; icon?: Parameters<typeof Icon>[0]["name"]; run: () => void }[] = [];

  if (p.kind === "notice") {
    const heir = p.role.role === "heir";
    icon = heir ? "shield" : "clock";
    tone = heir ? "open" : p.role.level === 2 ? "danger" : "accent";
    title = heir ? `${p.name} has unlocked` : p.role.level === 2 ? "Reset your vault's timer now" : "Reset your vault's timer soon";
    body = heir ? "Your key alone can now move it. Secure the funds when you're ready." : p.body.replace(/^/, `${p.name}: `).replace(" Reset the timer to start the count again.", " Resetting starts the count again.");
    actions = heir
      ? [
          { label: "Secure funds", kind: "primary", icon: "shield", run: () => (seen(), done(), open({ name: "inherit-secure", account })) },
          { label: "Later", kind: "quiet", run: done },
        ]
      : [
          { label: "Reset the timer", kind: "primary", icon: "refresh", run: () => (seen(), done(), open({ name: "inherit-reset", account })) },
          { label: "Remind me later", kind: "quiet", run: done },
        ];
  } else if (p.kind === "hardware") {
    icon = "device";
    tone = "hardware";
    title = "Do you have a hardware wallet yet?";
    body = explain
      ? "A hardware wallet is a small device that keeps your keys off your phone, so a lost or hacked phone can't take your bitcoin. You approve each payment on the device itself."
      : `If ${p.name} ever unlocks for you, a hardware wallet is the safe place to move it. Having one ready makes that day simple.`;
    actions = [
      { label: "Yes, add it now", kind: "primary", run: () => (done(), open({ name: "add-account", kind: "hardware" })) },
      ...(explain ? [] : [{ label: "What is a hardware wallet?", icon: "info" as const, run: () => setExplain(true) }]),
      { label: "Compare them and get one", icon: "list" as const, run: () => (done(), open({ name: "hw-compare" })) },
      { label: "Not yet", kind: "quiet", run: done },
    ];
  } else if (p.kind === "heirleft") {
    const heir = p.role.heirName || "Your heir";
    icon = "warn";
    tone = "danger";
    title = "Your heir has left this vault";
    body = `${heir} removed ${p.name} from their app. They won't see the countdown or be told when it unlocks, and they can't sign with you any more. Your phone and your hardware wallet still spend as before.`;
    actions = [
      { label: "Move the funds out", kind: "primary", icon: "up", run: () => (done(), open({ name: "move", from: account })) },
      { label: "Keep the vault as it is", run: done },
    ];
  } else {
    icon = "check";
    tone = "open";
    title = p.left ? "The owner has left this vault" : "Inheritance claimed";
    body = `${p.name} is empty. You can take it off your home screen.`;
    actions = [
      {
        label: "Hide from home",
        kind: "primary",
        icon: "eye-off",
        run: () => {
          writeList(HIDDEN, [...readList(HIDDEN), account]);
          void removeModule(moduleId(account)).then(() => notify("ok", `${p.name} is hidden. It comes back if bitcoin arrives.`));
          done();
        },
      },
      { label: "Keep it", run: done },
      { label: "Delete vault", kind: "danger", icon: "trash", run: () => (done(), open({ name: "group-leave", account })) },
    ];
  }

  return (
    <>
      <div className="sheet-scrim confirm-scrim" onClick={done} />
      <div className="inh-pop" role="alertdialog" aria-modal="true" aria-label={title}>
        <div className={`gv-hero inh-pop-hero ${tone}`} aria-hidden>
          <Icon name={icon} size={36} />
        </div>
        <h2 className="fr-heading gv-center">{title}</h2>
        <p className="gv-sub gv-center">{body}</p>
        <div className="inh-pop-actions">
          {actions.map((a) => (
            <button key={a.label} className={a.kind === "quiet" || a.kind === "danger" ? `text-button inh-pop-quiet${a.kind === "danger" ? " danger" : ""}` : `btn block${a.kind === "primary" ? " primary" : ""}`} onClick={a.run}>
              {a.icon && <Icon name={a.icon} size={18} />} {a.label}
            </button>
          ))}
        </div>
        {p.kind === "heirleft" && (
          <p className="inh-pop-note">Their key still exists. If they kept their recovery words, it can claim once the timer runs out, so reset the timer or move the funds if you don't want that.</p>
        )}
        {p.kind === "tidy" && <p className="inh-pop-note">Hidden keeps watching: if bitcoin ever arrives at one of its addresses, the vault comes back. Deleted does not.</p>}
      </div>
    </>
  );
}
