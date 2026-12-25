// Inheritance vaults (since 0.1.98): setting one up, the timer on the
// vault's screen, the owner's reset, the heir's key check and "Secure funds".
//
// The vault is a group vault of two people and three keys: the owner's
// phone, the owner's Ledger and the heir's phone. Any two spend at any
// time; once a coin has sat for the timer's length, the heir's key alone
// can move it. The wallet works all of that out from the chain itself.

import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { AccountInfo, ClaimQuote, Execution, FeePriority, InheritView, SendQuote } from "../api/types";
import { readClipboard } from "../clipboard";
import { Icon } from "../components/Icon";
import { ScanButton } from "../components/Scanner";
import { FactRow, Tile } from "../components/settingsUi";
import { HoldButton, Sheet, useBusy, useSecureScreen } from "../components/ui";
import { errorText, formatSats, held } from "../format";
import { local } from "../clock";
import { noteClaimed } from "./InheritPrompts";
import { DeviceIcon } from "../hw/devices";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";
import { BackupGate, useError } from "./GroupParts";
import { SignStep } from "./SignStep";

/** The timers offered: Bitcoin counts blocks, about one every ten minutes. */
export const TIMERS = [
  { blocks: 13_140, short: "3 mo", long: "3 months" },
  { blocks: 26_280, short: "6 mo", long: "6 months" },
  { blocks: 52_560, short: "12 mo", long: "12 months" },
  { blocks: 65_535, short: "15 mo", long: "15 months" },
];
export const TEST_TIMERS = [
  { blocks: 6, short: "1 hour", long: "1 hour" },
  { blocks: 144, short: "1 day", long: "1 day" },
  { blocks: 1_008, short: "1 week", long: "1 week" },
];

/** "12 months", "1 day": a timer's length in words. */
export function timerText(blocks: number): string {
  return [...TIMERS, ...TEST_TIMERS].find((t) => t.blocks === blocks)?.long ?? aboutBlocks(blocks).replace(/^about /, "");
}

/** Blocks as time: "about 11 months", "about 3 days", "about 40 minutes". */
export function aboutBlocks(blocks: number): string {
  const minutes = blocks * 10;
  const day = 24 * 60;
  if (minutes <= 0) return "any moment";
  const say = (n: number, unit: string) => `about ${n} ${unit}${n === 1 ? "" : "s"}`;
  if (minutes < 120) return say(minutes, "minute");
  if (minutes < 2 * day) return say(Math.floor(minutes / 60), "hour");
  if (minutes < 60 * day) return say(Math.floor(minutes / day), "day");
  return say(Math.round(minutes / ((day * 365) / 12)), "month");
}

/** "14 Nov 2027", or with the time when it is within two days. */
export function dateText(unix: number): string {
  const d = new Date(unix * 1000);
  const soon = Math.abs(unix * 1000 - Date.now()) < 2 * 86_400_000;
  return soon
    ? local(d).toLocaleString(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })
    : local(d).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

function ago(unix: number): string {
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 3600) return "just now";
  if (s < 86_400) return "today";
  const days = Math.floor(s / 86_400);
  if (days < 14) return `${days} day${days === 1 ? "" : "s"} ago`;
  if (days < 60) return `${Math.floor(days / 7)} weeks ago`;
  return `${Math.round(days / 30.4)} months ago`;
}

function Hero({ icon, line, tone }: { icon: Parameters<typeof Icon>[0]["name"]; line: string; tone?: "open" }) {
  return (
    <div className={`liquid-hero inh-hero${tone ? ` ${tone}` : ""}`}>
      <span className="liquid-hero-icon" aria-hidden>
        <Icon name={icon} size={34} />
      </span>
      <p>{line}</p>
    </div>
  );
}

/** Today and later, as two stages with the keys that can spend in each. */
function Stages({ blocks, heir }: { blocks: number; heir?: string }) {
  const Key = ({ icon, label, dim }: { icon: Parameters<typeof Icon>[0]["name"]; label: string; dim?: boolean }) => (
    <span className={`inh-key${dim ? " dim" : ""}`}>
      <Icon name={icon} size={16} /> {label}
    </span>
  );
  const who = heir?.trim() || "Heir";
  return (
    <div className="inh-stages">
      <div className="inh-stage">
        <span className="dot" aria-hidden />
        <b>Today</b>
        <small>Any 2 of these 3 keys can spend</small>
        <span className="inh-keys">
          <Key icon="phone" label="Your phone" />
          <Key icon="device" label="Your hardware wallet" />
          <Key icon="user" label={`${who}'s key`} />
        </span>
      </div>
      <div className="inh-stage later">
        <span className="dot" aria-hidden />
        <b>After {timerText(blocks)} with no reset</b>
        <small>One key is enough</small>
        <span className="inh-keys">
          <Key icon="user" label={`${who}'s key alone`} />
        </span>
      </div>
    </div>
  );
}

type SetupStep = "intro" | "timer" | "names" | "gate";

/** Owner: what an inheritance vault is, how long the timer runs, then on to inviting the heir. */
export function InheritSetupSheet() {
  const { open } = useWallet();
  const [step, setStep] = useState<SetupStep>("intro");
  const [blocks, setBlocks] = useState(52_560);
  const [testing, setTesting] = useState(false);
  const [name, setName] = useState("");
  const [me, setMe] = useState("");
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();

  const create = () =>
    run(async () => {
      setError(null);
      setStep("names");
      try {
        const v = await (await api()).groupCreate({ name, threshold: 2, total: 3, myName: me, timer: blocks });
        void useGroups.getState().load();
        open({ name: "group", groupId: v.vault.groupId });
      } catch (e) {
        setError(errorText(e));
      }
    });

  if (step === "gate") return <BackupGate title={name.trim() || "Inheritance vault"} onOk={create} onBack={() => setStep("names")} />;

  const back = (to: SetupStep | null) => (
    <button className="text-button" onClick={() => (to ? setStep(to) : open({ name: "vault" }))}>
      {to ? "Back" : "Cancel"}
    </button>
  );

  if (step === "intro") {
    return (
      <Sheet title="Inheritance vault" left={back(null)}>
        <div className="gv">
          <Hero icon="people" line="Pass it on, without a lawyer or a company holding your keys. Bitcoin itself enforces the handover." />
          <div className="group">
            <FactRow icon="shield" tint="var(--rail-vault)" title="Three keys, two to spend" sub="Your phone, your hardware wallet, and your heir's phone." />
            <FactRow icon="clock" tint="var(--accent)" title="If you go quiet" sub="After the time you pick, your heir's key is enough." />
            <FactRow icon="refresh" tint="var(--green)" title="Stay in charge" sub="Reset the timer and the count starts again." />
          </div>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={() => setStep("timer")}>
              Continue
            </button>
            <p className="gv-foot-note">You need a Ledger, BitBox02, Jade or Sessions Signer for your second key. Your heir only needs Sessions Wallet.</p>
          </div>
        </div>
      </Sheet>
    );
  }

  if (step === "timer") {
    const short = TEST_TIMERS.some((t) => t.blocks === blocks);
    return (
      <Sheet title="When it unlocks" left={back("intro")}>
        <div className="gv">
          <h2 className="fr-heading">Go quiet for how long?</h2>
          <p className="gv-sub">Resetting the timer starts the count again. Miss it, and your heir can step in.</p>
          <div className="segmented inh-lengths" role="radiogroup" aria-label="Timer length">
            {TIMERS.map((t) => (
              <button key={t.blocks} role="radio" aria-checked={blocks === t.blocks} aria-pressed={blocks === t.blocks} onClick={() => setBlocks(t.blocks)}>
                {t.short}
              </button>
            ))}
          </div>
          <button className="text-button inh-test-toggle" aria-expanded={testing} onClick={() => (testing && short && setBlocks(52_560), setTesting(!testing))}>
            {testing ? "Hide the testing lengths" : "Short lengths for testing"}
          </button>
          {testing && (
            <>
              <div className="segmented inh-lengths" role="radiogroup" aria-label="Testing length">
                {TEST_TIMERS.map((t) => (
                  <button key={t.blocks} role="radio" aria-checked={blocks === t.blocks} aria-pressed={blocks === t.blocks} onClick={() => setBlocks(t.blocks)}>
                    {t.short}
                  </button>
                ))}
              </div>
              {short && (
                <p className="notice danger" role="alert">
                  <b>For testing only.</b> After {timerText(blocks)} your heir's key alone can take everything in this vault. Use a small amount.
                </p>
              )}
            </>
          )}
          <Stages blocks={blocks} />
          <p className="gv-foot-note" style={{ textAlign: "left", marginTop: 14 }}>
            {blocks.toLocaleString()} blocks. Bitcoin counts blocks, not days, so dates are estimates. Each deposit starts its own clock.
            {blocks === 65_535 ? " 15 months is the longest Bitcoin allows this way." : ""}
          </p>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={() => setStep("names")}>
              Continue
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  return (
    <Sheet title="Name it" left={back("timer")}>
      <div className="gv">
        <h2 className="fr-heading">Name your vault</h2>
        <p className="gv-sub">Your heir sees both names on the invitation.</p>
        <label className="gv-field" style={{ marginTop: 20 }}>
          <span>Vault name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Family vault" maxLength={40} />
        </label>
        <label className="gv-field">
          <span>Your name</span>
          <input value={me} onChange={(e) => setMe(e.target.value)} placeholder="Shown to your heir" maxLength={40} />
        </label>
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy || !name.trim() || !me.trim()} onClick={() => setStep("gate")}>
            {busy ? "Setting up…" : "Create and invite my heir"}
          </button>
          <p className="gv-foot-note">Unlocks after {timerText(blocks)} with no reset.</p>
        </div>
      </div>
    </Sheet>
  );
}

/** Load a vault's timer, and keep it fresh while the screen is open. */
export function useInherit(account: string | null) {
  const [view, setView] = useState<InheritView | null>(null);
  const load = useCallback(async () => {
    if (!account) return;
    try {
      setView(await (await api()).inheritView(account));
    } catch {
      /* not an inheritance vault, or the wallet just locked */
    }
  }, [account]);
  useEffect(() => {
    void load();
    const t = setInterval(load, 15_000);
    return () => clearInterval(t);
  }, [load]);
  return [view, load] as const;
}

/** How far the first coin is through its timer, as a bar. */
function Progress({ view }: { view: InheritView }) {
  const left = view.timer.blocksLeft;
  const done = left === null ? 0 : Math.min(1, Math.max(0, 1 - left / view.blocks));
  return (
    <div className="inh-bar" role="img" aria-label={left === null ? "The timer hasn't started" : `${Math.round(done * 100)}% of the timer has passed`}>
      <span style={{ width: `${Math.max(2, done * 100)}%` }} />
    </div>
  );
}

/** The timer on an inheritance vault's screen, for the owner or the heir. */
export function InheritCard({ account }: { account: string }) {
  const open = useWallet((s) => s.open);
  const [view] = useInherit(account);
  const needsDevice = useWallet((s) => s.inherit.find((r) => r.account === account)?.needsDevice ?? null);
  if (!view) return null;
  const t = view.timer;
  const left = t.blocksLeft;
  const when = view.unlocksAbout ? `Around ${dateText(view.unlocksAbout)}` : null;
  const tag = view.testing ? <span className="gv-tag alert">TESTING · {timerText(view.blocks)}</span> : null;

  if (view.role === "owner") {
    const urgent = left !== null && left <= view.reminders[0];
    return (
      <>
        {needsDevice && (
          <button className="gv-need" onClick={() => open({ name: "group-hw", account, device: needsDevice })}>
            <span className="ic" aria-hidden>
              <Icon name="device" size={18} />
            </span>
            <span className="tx">
              <b>Finish set-up: show the vault to your {needsDevice}</b>
              <small>It can't sign for this vault until it has seen it. About a minute, once.</small>
            </span>
            <Icon name="chevron" size={16} />
          </button>
        )}
        <div className={`inh-card${urgent ? " urgent" : ""}`}>
          <div className="inh-card-top">
            <span className="gv-tag">INHERITANCE</span>
            {tag}
          </div>
          {left === null ? (
            <>
              <b className="inh-line">The timer starts with your first deposit</b>
              <small>
                {view.heirName} can step in after {timerText(view.blocks)} with no reset.
              </small>
            </>
          ) : left === 0 ? (
            <>
              <b className="inh-line">{view.heirName} can now move what has unlocked</b>
              <small>{formatSats(t.unlockedSat)} sats · reset the timer to start the count again</small>
            </>
          ) : (
            <>
              <b className="inh-line">
                {view.heirName} can claim in {aboutBlocks(left)}
              </b>
              <small>{when}</small>
            </>
          )}
          <Progress view={view} />
          {t.totalSat > 0 && (
            <button className={`btn block${urgent ? " primary" : ""}`} disabled={view.resetCoins === 0 && left !== null && !urgent} onClick={() => open({ name: "inherit-reset", account })}>
              <Icon name="refresh" size={18} /> Reset the timer
            </button>
          )}
        </div>
        <div className="group" style={{ marginTop: 12 }}>
          <div className="cell settings-row">
            <Tile icon="user" tint="var(--rail-vault)" />
            <span className="grow gift-lines">
              <span className="row-title">Heir · {view.heirName}</span>
              <span className="row-sub">{view.lastChecked ? `Key checked ${ago(view.lastChecked)}` : "Key not checked yet"}</span>
            </span>
          </div>
          <div className="cell settings-row">
            <Tile icon="bell" tint="var(--accent)" />
            <span className="grow gift-lines">
              <span className="row-title">Reminders</span>
              <span className="row-sub">
                You: {view.reminders.map((b) => aboutBlocks(b).replace(/^about /, "")).join(", ")} before · {view.heirName}: at unlock
              </span>
            </span>
          </div>
        </div>
      </>
    );
  }

  // The heir.
  const unlocked = t.unlockedSat > 0;
  return (
    <>
      <div className={`inh-card${unlocked ? " open" : ""}`}>
        <div className="inh-card-top">
          <span className={`gv-tag${unlocked ? " accent" : ""}`}>{unlocked ? "UNLOCKED" : "LOCKED"}</span>
          <span className="gv-tag">{view.ownerName}'s · you are the heir</span>
          {tag}
        </div>
        {unlocked ? (
          <>
            <b className="inh-line">This bitcoin is now yours to move</b>
            <small>{formatSats(t.unlockedSat)} sats · your key alone can sign</small>
            <button className="btn primary block" onClick={() => open({ name: "inherit-secure", account })}>
              <Icon name="shield" size={18} /> Secure funds
            </button>
            <small className="inh-foot">Until you move it, {view.ownerName}'s keys can still spend it too.</small>
          </>
        ) : left === null ? (
          <>
            <b className="inh-line">Nothing to do</b>
            <small>The vault is empty, so no timer is running. It isn't counted in your total.</small>
          </>
        ) : (
          <>
            <b className="inh-line">Nothing to do</b>
            <small>
              Opens for you in {aboutBlocks(left)} if {view.ownerName} doesn't reset the timer. {when}. Not counted in your total.
            </small>
            <Progress view={view} />
          </>
        )}
      </div>
      {view.checkDue && (
        <button className="gv-need" onClick={() => open({ name: "inherit-check", account })}>
          <span className="ic" aria-hidden>
            <Icon name="key" size={18} />
          </span>
          <span className="tx">
            <b>Time for a quick key check</b>
            <small>A few seconds. Nothing moves.</small>
          </span>
          <Icon name="chevron" size={16} />
        </button>
      )}
      <div className="group" style={{ marginTop: 12 }}>
        <button className="cell settings-row" onClick={() => open({ name: "inherit-check", account })}>
          <Tile icon="key" tint="var(--rail-vault)" />
          <span className="grow gift-lines">
            <span className="row-title">Your key · this phone</span>
            <span className="row-sub">{view.lastChecked ? `Checked ${ago(view.lastChecked)}` : "Not checked yet"}</span>
          </span>
          <Icon name="chevron" size={16} />
        </button>
        {!unlocked && <HeadsUp view={view} />}
      </div>
    </>
  );
}

/** Heir: the optional heads-up before the vault opens. Off unless turned on. */
function HeadsUp({ view }: { view: InheritView }) {
  const [on, setOn] = useState(view.headsUp);
  const toggle = () => {
    const next = !on;
    setOn(next);
    void api()
      .then((a) => a.inheritSetHeadsUp(view.account, next))
      .catch(() => setOn(!next));
  };
  return (
    <div className="cell settings-row">
      <Tile icon="bell" tint="var(--accent)" />
      <span className="grow gift-lines">
        <span className="row-title">Tell me {aboutBlocks(view.headsUpBlocks).replace(/^about /, "")} before</span>
        <span className="row-sub">A heads-up that a reset is due. You're always told when it unlocks.</span>
      </span>
      <button role="switch" aria-checked={on} aria-label="Tell me before it unlocks" className={`toggle${on ? " on" : ""}`} onClick={toggle}>
        <span />
      </button>
    </div>
  );
}

/** Owner: move the coins that are close to unlocking to a fresh address of the same vault. */
export function InheritResetSheet({ account }: { account: string }) {
  const { open, accounts } = useWallet();
  const [view] = useInherit(account);
  const [all, setAll] = useState(false);
  const [paused, setPaused] = useState<Execution | null>(null);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const inGroup = useGroups((g) => g.summary.vaults.some((v) => v.account === account));
  const fee: FeePriority = "normal";
  const name = accounts.find((a) => a.id === account)?.name ?? "Vault";
  const back = (
    <button className="text-button" onClick={() => open({ name: "account", id: account })}>
      Back
    </button>
  );

  if (paused) return <SignStep paused={paused} fee={fee} onDone={() => open({ name: "account", id: account })} />;
  if (!view) return <Sheet title="Reset the timer" left={back}><p className="empty">Opening…</p></Sheet>;

  const confirmed = view.timer.coins.filter((c) => c.unlocksAt !== null);
  const everything = all || view.resetCoins === 0;
  const coins = everything ? confirmed.length : view.resetCoins;
  const left = view.timer.blocksLeft;
  const reset = () =>
    run(async () => {
      setError(null);
      try {
        const a = await api();
        const quote: SendQuote = await a.inheritReset(account, everything, fee);
        const waiting: Execution = { payments: [], awaitingSignature: quote, remaining: [], amountSat: quote.amountSat };
        const psbt = quote.needsSignature?.psbtBase64;
        // The phone's signature is the tap itself: straight on to the payment,
        // where the hardware wallet finishes it. Nothing is sent until then.
        // (A vault with no group on this device, or a group that can't be
        // reached just now, collects its signatures the longer way.)
        if (inGroup && psbt) {
          try {
            const sp = await a.groupSpendPropose(account, psbt, "Reset the timer");
            void useGroups.getState().load();
            return open({ name: "group-spend", account, id: sp.id });
          } catch {
            // Fall through to the screen that asks, where the reason shows.
          }
        }
        setPaused(waiting);
      } catch (e) {
        setError(errorText(e));
      }
    });

  return (
    <Sheet title="Reset the timer" left={back}>
      <div className="gv">
        <Hero icon="refresh" line={left === null ? "Nothing is counting down yet." : left === 0 ? `${view.heirName} can already move what has unlocked. A reset starts the count again.` : `${aboutBlocks(left).replace(/^about /, "About ")} until ${view.heirName} can claim.`} />
        <div className="group">
          <div className="cell">
            <span className="grow">New timer</span>
            <span className="muted">Keep {timerText(view.blocks)}</span>
          </div>
          <div className="cell">
            <span className="grow">Coins to move</span>
            <span className="muted">
              {coins} of {confirmed.length}
            </span>
          </div>
          <div className="cell">
            <span className="grow">New unlock date</span>
            <span className="muted">Around {dateText(Date.now() / 1000 + view.blocks * 600)}</span>
          </div>
          <div className="cell">
            <span style={{ flex: "none", whiteSpace: "nowrap" }}>Signs with</span>
            <span className="muted" style={{ flex: 1, minWidth: 0, textAlign: "right" }}>
              This phone + your hardware wallet
            </span>
          </div>
        </div>
        {view.resetCoins > 0 && view.resetCoins < confirmed.length && (
          <label className="gv-tick" style={{ marginTop: 12 }}>
            <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
            <span>Move all {confirmed.length} coins, so they share one unlock date.</span>
          </label>
        )}
        <p className="swap-why">
          Your coins move to a fresh address in {name}. {view.heirName} is asked to check their key, and the reset goes ahead either way.
        </p>
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy || confirmed.length === 0} onClick={reset}>
            {busy ? "Signing with this phone…" : "Reset the timer"}
          </button>
          {confirmed.length > 0 && <p className="gv-foot-note">This phone signs when you tap. Your hardware wallet signs next, and only then does anything move.</p>}
          {confirmed.length === 0 && <p className="gv-foot-note">Nothing in the vault has confirmed yet.</p>}
        </div>
      </div>
    </Sheet>
  );
}

/** Heir: the key check is the backup test on this phone. Passing it is what the owner sees. */
export function InheritCheckSheet({ account }: { account: string }) {
  const { open } = useWallet();
  const [view, reload] = useInherit(account);
  const [done, setDone] = useState(false);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  // A wallet kept with a recovery phrase is checked with the phrase, here
  // (0.1.99): until then this screen only knew the passkey test.
  const [passkey, setPasskey] = useState<boolean | null>(null);
  const [words, setWords] = useState("");
  useEffect(() => {
    void api()
      .then((a) => a.backupStatus())
      .then((b) => setPasskey(b.passkey))
      .catch(() => setPasskey(true));
  }, []);
  const byPhrase = passkey === false;
  useSecureScreen(byPhrase);
  const back = (
    <button className="text-button" onClick={() => open({ name: "account", id: account })}>
      {done ? "Done" : "Later"}
    </button>
  );
  const check = () =>
    run(async () => {
      setError(null);
      try {
        const a = await api();
        const t = byPhrase ? await a.testBackup("phrase", words) : await a.testBackup("passkey");
        if (byPhrase && t.seedMatches === false) {
          setError(t.message || "Those words don't open this wallet. Check each word and its order, then try again.");
          return;
        }
        if (!t.ok) {
          setError(t.message || "The backup test didn't pass. Open Settings › Backup to fix it, then check again.");
          return;
        }
        await a.inheritReportCheck(account);
        setWords("");
        setDone(true);
        void reload();
      } catch (e) {
        setError(errorText(e));
      }
    });

  if (!view) return <Sheet title="Key check" left={back}><p className="empty">Opening…</p></Sheet>;
  if (done) {
    return (
      <Sheet title="Key check" left={<span />} right={back}>
        <div className="gv">
          <div className="gv-hero" aria-hidden>
            <Icon name="check" size={40} />
          </div>
          <h2 className="fr-heading gv-center">Your key works</h2>
          <p className="gv-sub gv-center">{view.ownerName} can see it was checked today.</p>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={() => open({ name: "account", id: account })}>
              Done
            </button>
          </div>
        </div>
      </Sheet>
    );
  }
  return (
    <Sheet title="Key check" left={back}>
      <div className="gv">
        <Hero
          icon="key"
          line={
            byPhrase
              ? `Type your recovery phrase to prove you still hold your key to ${view.ownerName}'s vault. Nothing moves, and the words never leave this phone.`
              : `Your phone proves its backup still holds your key to ${view.ownerName}'s vault. Nothing moves and it takes a few seconds.`
          }
        />
        <div className="group">
          <div className="cell">
            <span className="grow">Last check</span>
            <span className="muted">{view.lastChecked ? ago(view.lastChecked) : "Never"}</span>
          </div>
          <div className="cell">
            <span className="grow">Asked for</span>
            <span className="muted">Every 3 months and at each reset</span>
          </div>
          <div className="cell">
            <span className="grow">{view.ownerName} sees</span>
            <span className="muted">That it passed, and when</span>
          </div>
        </div>
        {byPhrase ? (
          <label className="gv-field" style={{ marginTop: 12, minHeight: 96 }}>
            <span>Recovery phrase</span>
            <textarea
              value={words}
              onChange={(e) => setWords(e.target.value)}
              rows={3}
              placeholder="Your 12 or 24 words, in order"
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              autoComplete="off"
              style={{ background: "none", border: 0, color: "inherit", font: "inherit", resize: "none", width: "100%", outline: "none" }}
            />
          </label>
        ) : (
          <p className="swap-why">It is the same test as Settings › Backup: your passkey opens your saved backup and finds this wallet in it.</p>
        )}
        {byPhrase && <p className="swap-why">It is the same test as Settings › Backup. Do it somewhere private: anyone who sees these words can take your wallet.</p>}
        {errorLine}
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn primary block" disabled={busy || passkey === null || (byPhrase && words.trim().split(/\s+/).length < 12)} onClick={check}>
            {busy ? "Checking…" : "Check my key"}
          </button>
        </div>
      </div>
    </Sheet>
  );
}

type SecureStep = "choose" | "address" | "temporary" | "about" | "review" | "done";

/** Heir: move what has unlocked to somewhere only they control. */
export function InheritSecureSheet({ account, to: preset }: { account: string; to?: string }) {
  const { open, accounts, refresh, notify } = useWallet();
  const [view] = useInherit(account);
  const [step, setStep] = useState<SecureStep>("choose");
  const [target, setTarget] = useState<AccountInfo | null>(null);
  const [address, setAddress] = useState("");
  const [claim, setClaim] = useState<ClaimQuote | null>(null);
  const [busy, run] = useBusy();
  const [setError, errorLine] = useError();
  const fee: FeePriority = "normal";
  const hardware = accounts.filter((a) => a.custody.type === "hardware" && a.rail === "onchain");
  // The person's own wallets on this phone that can take bitcoin sent to an
  // address (Spending, a hot on-chain account), whether or not they have a
  // card on the home screen. Fine for a while, not where it should stay.
  const inherit = useWallet((s) => s.inherit);
  const onPhone = accounts.filter(
    (a) => a.id !== account && (a.rail === "spark" || (a.rail === "onchain" && a.custody.type === "hot")) && a.receives.includes("bitcoinAddress") && !inherit.some((r) => r.account === a.id),
  );
  const [temp, setTemp] = useState<AccountInfo | null>(null);

  const prepare = (to: { account?: string; address?: string }, into: AccountInfo | null) =>
    run(async () => {
      setError(null);
      try {
        setClaim(await (await api()).inheritClaimPrepare(account, to, fee));
        setTarget(into);
        setStep("review");
      } catch (e) {
        setError(errorText(e));
      }
    });

  // Back from adding a hardware wallet: straight on to the move.
  useEffect(() => {
    const into = preset ? accounts.find((a) => a.id === preset) : undefined;
    if (into && step === "choose" && !claim) prepare({ account: into.id }, into);
  }, [preset]); // eslint-disable-line react-hooks/exhaustive-deps

  const send = () =>
    run(async () => {
      if (!claim) return;
      setError(null);
      try {
        await (await api()).inheritClaimSend(account, claim.quote);
        noteClaimed(account);
        await refresh();
        setStep("done");
      } catch (e) {
        setError(errorText(e));
      }
    });

  const toAccount = { name: "account", id: account } as const;
  const back = (to: SecureStep | null) => (
    <button className="text-button" onClick={() => (to ? (setError(null), setStep(to)) : open(toAccount))}>
      Back
    </button>
  );
  if (!view) return <Sheet title="Secure funds" left={back(null)}><p className="empty">Opening…</p></Sheet>;

  if (step === "done" && claim) {
    return (
      <Sheet title="Secure funds" left={<span />}>
        <div className="gv">
          <div className="gv-hero" aria-hidden>
            <Icon name="check" size={40} />
          </div>
          <h2 className="fr-heading gv-center">On its way{target ? ` to ${target.name}` : ""}</h2>
          <p className="gv-sub gv-center">
            {formatSats(claim.quote.amountSat)} sats · {target?.rail === "spark" ? "arrives after 3 confirmations, about 30 minutes" : "confirms in about 10 minutes"}
          </p>
          {target && target.custody.type !== "hardware" && <p className="gv-sub gv-center">{target.name} is a temporary home. Move it to a hardware wallet when you can.</p>}
          <div className="gv-fill" />
          <div className="gv-foot">
            {target && (
              <button className="btn primary block" onClick={() => open({ name: "account", id: target.id })}>
                Open {target.name}
              </button>
            )}
            <button className={`btn block${target ? "" : " primary"}`} onClick={() => open(toAccount)}>
              Back to the vault
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  if (step === "review" && claim) {
    return (
      <Sheet title="Secure funds" left={back("choose")}>
        <div className="gv">
          <div className="gv-amount">
            <div className="big-stat num" style={{ fontSize: 52 }}>
              {formatSats(claim.quote.amountSat)} <span className="balance-unit">sats</span>
            </div>
            <p className="balance-sub">Signed by this phone alone</p>
          </div>
          <div className="group" style={{ marginTop: 12 }}>
            <div className="cell">
              <span className="muted" style={{ width: 48 }}>
                To
              </span>
              <span className="grow" style={{ overflowWrap: "anywhere" }}>
                {target ? <b>{target.name}</b> : null}
                <span className="mono" style={{ display: "block", fontSize: 13, color: "var(--label-2)", wordBreak: "break-all" }}>
                  {claim.address}
                </span>
              </span>
            </div>
            <div className="cell">
              <span className="muted" style={{ width: 48 }}>
                Fee
              </span>
              <span className="grow mono" style={{ fontSize: 14 }}>
                {formatSats(claim.quote.feeSat)} sats
              </span>
            </div>
          </div>
          <p className="swap-why">
            {target?.rail === "spark"
              ? `It shows in ${target.name} after 3 confirmations, about 30 minutes, less a small network fee for adding it. Coins still on their timer stay in the vault.`
              : "Once it confirms, the funds are in an ordinary account that only you control. Coins still on their timer stay in the vault."}
          </p>
          {errorLine}
          <div className="gv-fill" />
          <div className="gv-foot">
            <HoldButton disabled={busy} onConfirm={send}>
              {busy ? "Sending…" : "Hold to move"}
            </HoldButton>
          </div>
        </div>
      </Sheet>
    );
  }

  if (step === "address") {
    return (
      <Sheet title="Another wallet" left={back("choose")}>
        <div className="gv">
          <h2 className="fr-heading">Where should it go?</h2>
          <p className="gv-sub">A bitcoin address you control.</p>
          <label className="gv-field" style={{ marginTop: 20 }}>
            <span>Address</span>
            <input value={address} onChange={(e) => setAddress(e.target.value)} placeholder="bc1q…" spellCheck={false} autoCapitalize="off" autoCorrect="off" className="mono" />
          </label>
          <div style={{ display: "flex", gap: 10, marginTop: 10 }}>
            <button
              className="btn block"
              onClick={() =>
                void readClipboard()
                  .then((t) => (t.trim() ? setAddress(t.trim()) : notify("error", "Nothing to paste. Copy the address first.")))
                  .catch((e) => notify("error", errorText(e)))
              }
            >
              <Icon name="paste" size={18} /> Paste
            </button>
            <ScanButton className="btn block" label="Scan" title="Scan an address" hint="Scan the address to move the funds to." onResult={(r) => r.kind === "text" && setAddress(r.text.replace(/^bitcoin:/i, "").split("?")[0])} />
          </div>
          {errorLine}
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" disabled={busy || !address.trim()} onClick={() => prepare({ address }, null)}>
              {busy ? "Checking…" : "Continue"}
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  if (step === "temporary" && temp) {
    return (
      <Sheet title="Secure funds" left={back("choose")}>
        <div className="gv">
          <div className="gv-hero warn" aria-hidden>
            <Icon name="phone" size={40} />
          </div>
          <h2 className="fr-heading gv-center">{temp.name} is a temporary home</h2>
          <p className="gv-sub gv-center">Fine for now. Not where an inheritance should stay.</p>
          <div className="group" style={{ marginTop: 20 }}>
            <FactRow icon="check" tint="var(--green)" title="It becomes yours alone" sub="In a wallet you already use, on this phone." />
            <FactRow icon="phone" tint="#f5b942" title="A phone is easier to lose or break into" sub="A hardware wallet keeps the keys off it." />
            <FactRow
              icon="clock"
              tint="var(--label-3)"
              title={temp.rail === "spark" ? "Arrives in about 30 minutes" : "Confirms in about 10 minutes"}
              sub={temp.rail === "spark" ? "After 3 confirmations. A small network fee comes out of it." : "A network fee comes out of it."}
            />
          </div>
          {errorLine}
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" disabled={busy} onClick={() => open({ name: "add-account", kind: "hardware", thenSecure: account })}>
              <Icon name="device" size={18} /> Add a hardware wallet instead
            </button>
            <button className="btn block" disabled={busy} onClick={() => prepare({ account: temp.id }, temp)}>
              {busy ? "Checking…" : `Move to ${temp.name} for now`}
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  if (step === "about") {
    return (
      <Sheet title="Hardware wallets" left={back("choose")}>
        <div className="gv">
          <Hero icon="device" line="A small device that keeps your keys off your phone." />
          <div className="group">
            <FactRow icon="shield" tint="var(--green)" title="Why it is safer" sub="A lost, stolen or hacked phone can't move your bitcoin: every payment is approved on the device." />
            <FactRow icon="key" tint="var(--rail-vault)" title="You hold it" sub="It comes with its own recovery words. Keep them on paper, somewhere safe." />
            <FactRow icon="device" tint="var(--rail-hardware)" title="Works with this wallet" sub="Trezor, BitBox02, Ledger, Jade, Passport Prime, SeedSigner, Sessions Signer." />
          </div>
          <p className="swap-why">Buy one from its maker's own website, never second-hand. Your inheritance can wait in the vault, or in a wallet on this phone, until it arrives.</p>
          <div className="gv-fill" />
          <div className="gv-foot">
            <button className="btn primary block" onClick={() => open({ name: "add-account", kind: "hardware", thenSecure: account })}>
              I have one: add it
            </button>
            <button className="btn block" onClick={() => open({ name: "hw-compare", thenSecure: account })}>
              <Icon name="list" size={18} /> Compare them and get one
            </button>
            <button className="btn block" onClick={() => setStep("choose")}>
              Back to the choices
            </button>
          </div>
        </div>
      </Sheet>
    );
  }

  const ready = view.timer.unlockedSat;
  return (
    <Sheet title="Secure funds" left={back(null)}>
      <div className="gv">
        <Hero icon="shield" tone="open" line={ready > 0 ? `${formatSats(ready)} sats ready to move, signed by this phone.` : "Nothing has unlocked yet."} />
        <p className="group-label">Safest</p>
        <div className="group">
          {hardware.map((h) => (
            <button className="cell settings-row" key={h.id} disabled={busy || ready === 0} onClick={() => prepare({ account: h.id }, h)}>
              <span className="settings-icon" style={{ background: "var(--rail-hardware)" }} aria-hidden>
                <DeviceIcon device={h.custody.type === "hardware" ? h.custody.device : ""} size={20} />
              </span>
              <span className="grow gift-lines">
                <span className="row-title">
                  {h.name}
                  <span className="inh-temp best">HARDWARE</span>
                </span>
                <span className="row-sub">Your hardware wallet · {formatSats(held(h))} sats</span>
              </span>
              <Icon name="chevron" size={16} />
            </button>
          ))}
          <button className="cell settings-row" disabled={busy} onClick={() => open({ name: "add-account", kind: "hardware", thenSecure: account })}>
            <Tile icon="device" tint="var(--rail-hardware)" />
            <span className="grow gift-lines">
              <span className="row-title">
                {hardware.length ? "Add another hardware wallet" : "A hardware wallet"}
                {!hardware.length && <span className="inh-temp best">RECOMMENDED</span>}
              </span>
              <span className="row-sub">Add one here, then the move carries on</span>
            </span>
            <Icon name="chevron" size={16} />
          </button>
          {!hardware.length && (
            <button className="cell settings-row" onClick={() => (setError(null), setStep("about"))}>
              <Tile icon="info" tint="var(--label-3)" />
              <span className="grow gift-lines">
                <span className="row-title">Don't have one?</span>
                <span className="row-sub">What it is, and how to get one</span>
              </span>
              <Icon name="chevron" size={16} />
            </button>
          )}
        </div>
        {onPhone.length > 0 && (
          <>
            <p className="group-label">Your wallets on this phone</p>
            <div className="group">
              {onPhone.map((a) => (
                <button className="cell settings-row" key={a.id} disabled={busy || ready === 0} onClick={() => (setError(null), setTemp(a), setStep("temporary"))}>
                  <Tile icon={a.rail === "spark" ? "up" : "phone"} tint={a.rail === "spark" ? "var(--accent)" : "var(--rail-onchain)"} />
                  <span className="grow gift-lines">
                    <span className="row-title">
                      {a.name}
                      <span className="inh-temp">TEMPORARY</span>
                    </span>
                    <span className="row-sub">{formatSats(held(a))} sats</span>
                  </span>
                  <Icon name="chevron" size={16} />
                </button>
              ))}
            </div>
          </>
        )}
        <p className="group-label">Somewhere else</p>
        <div className="group">
          <button className="cell settings-row" disabled={busy || ready === 0} onClick={() => (setError(null), setStep("address"))}>
            <Tile icon="scan" tint="var(--label-3)" />
            <span className="grow gift-lines">
              <span className="row-title">Another wallet</span>
              <span className="row-sub">Scan or paste an address you control</span>
            </span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
        {errorLine}
        <p className="swap-why">Until you move it, {view.ownerName}'s keys can still spend it too. Once moved, it is in a wallet that only you control.</p>
      </div>
    </Sheet>
  );
}

/** Heir: the invitation, before asking to join. */
export function HeirInvite({ name, timer }: { name: string; timer: number }) {
  return (
    <>
      <Hero icon="people" line={`You're named as heir to ${name}.`} />
      <div className="group">
        <FactRow icon="check" tint="var(--green)" title="Nothing to do for now" sub="The owner keeps full use of the vault." />
        <FactRow icon="clock" tint="var(--accent)" title={`If they go quiet for ${timerText(timer)}`} sub="This phone alone can move the bitcoin to you." />
        <FactRow icon="key" tint="var(--rail-vault)" title="Nothing extra to store" sub="Your own wallet backup holds everything needed." />
      </div>
    </>
  );
}
