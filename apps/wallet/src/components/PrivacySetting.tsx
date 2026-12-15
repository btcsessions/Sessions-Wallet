import { useEffect, useState } from "react";
import { api } from "../api";
import type { AccountInfo, TorCheck, TorStatus } from "../api/types";
import { errorText } from "../format";
import { mintLabel, setEcash, useEcashOff, useEcashWallets } from "../state/ecash";
import { silentLine, useSilent } from "../state/silent";
import { useWallet } from "../state/store";
import { deviceTor, setTor, torLine, torPending, TOR_PARTS, useGroupTorRestart, useLinkedDevices, useTorStatus } from "../state/tor";
import { Icon, type IconName } from "./Icon";
import { SelectRow } from "./ui";

const SWITCH = { flex: "none", width: 22, height: 22, accentColor: "var(--accent)" } as const;

/** The accounts that can offer payjoin when receiving: hot on-chain ones. */
function payjoinAccounts(accounts: AccountInfo[]): AccountInfo[] {
  return accounts.filter((a) => a.rail === "onchain" && a.custody.type === "hot");
}

/** How many of those have it on, for the Settings menu's line. `null` until read. */
export function usePayjoinCount(): { on: number; of: number } | null {
  const accounts = useWallet((s) => s.accounts);
  const ids = payjoinAccounts(accounts)
    .map((a) => a.id)
    .join(",");
  const [count, setCount] = useState<{ on: number; of: number } | null>(null);
  useEffect(() => {
    let alive = true;
    const list = ids ? ids.split(",") : [];
    api()
      .then((a) => Promise.all(list.map((id) => a.payjoinReceive(id).catch(() => false))))
      .then((flags) => alive && setCount({ on: flags.filter(Boolean).length, of: list.length }))
      .catch(() => alive && setCount({ on: 0, of: list.length }));
    return () => {
      alive = false;
    };
  }, [ids]);
  return count;
}

/** One account's "payjoin when receiving" switch. */
function PayjoinRow({ account }: { account: AccountInfo }) {
  const notify = useWallet((s) => s.notify);
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.payjoinReceive(account.id))
      .then((v) => alive && setOn(v))
      .catch(() => alive && setOn(false));
    return () => {
      alive = false;
    };
  }, [account.id]);
  const toggle = async (v: boolean) => {
    setOn(v);
    try {
      await (await api()).setPayjoinReceive(account.id, v);
    } catch (e) {
      setOn(!v);
      notify("error", errorText(e));
    }
  };
  return (
    <label className="cell">
      <span className="grow">{account.name}</span>
      <input type="checkbox" role="switch" aria-label={`Payjoin when receiving into ${account.name}`} checked={!!on} disabled={on === null} onChange={(e) => void toggle(e.target.checked)} style={SWITCH} />
    </label>
  );
}

/** The screens under Settings → Privacy. */
export type PrivacyView = "main" | "tor" | "onchain" | "payjoin" | "lightning" | "silent";

/** Whether silent payments are on, for the Privacy page's line. `null` until read. */
function useSilentOn(): boolean | null {
  const view = useSilent((s) => s.view);
  const load = useSilent((s) => s.load);
  useEffect(() => {
    void load();
  }, [load]);
  return view ? view.on : null;
}

/**
 * Settings → Privacy → Silent payments. One hot on-chain account gets a
 * reusable address; a scanning server finds the payments made to it. The
 * server is told enough to see what arrives (never to spend), which is
 * said here, next to the choice of server, before anything is switched on.
 */
function SilentSetting() {
  const { view, load, set, rescan } = useSilent();
  const notify = useWallet((s) => s.notify);
  const [busy, setBusy] = useState(false);
  /** Which server choice is showing; null: whatever is saved. */
  const [ownPicked, setOwnPicked] = useState<boolean | null>(null);
  const [address, setAddress] = useState<string | null>(null);

  useEffect(() => {
    void load();
  }, [load]);
  // While it's on, keep the status line true: often until it's up to date, then now and then.
  const phase = view?.on ? view.status?.phase : "off";
  useEffect(() => {
    if (!view?.on) return;
    const t = setInterval(() => void load(), phase === "ready" ? 15_000 : 1_500);
    return () => clearInterval(t);
  }, [view?.on, phase, load]);

  if (!view) return <p className="empty">One moment…</p>;
  if (!view.account)
    return (
      <p className="privacy-lead">
        Silent payments need an on-chain account kept on this device. Add one under Accounts, then come back.
      </p>
    );

  const account = view.account;
  const own = ownPicked ?? (!!view.ownServer || !view.publicServer);
  const typed = (address ?? view.ownServer ?? "").trim();
  const line = silentLine(view);
  const apply = async (on: boolean, acct: string, server: string | null) => {
    setBusy(true);
    try {
      await set(on, acct, server);
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const flip = (on: boolean) => {
    if (on && own && !typed) {
      notify("error", "Enter your server's address first");
      return;
    }
    void apply(on, account, own ? typed || null : null);
  };
  const name = view.accounts.find((a) => a.id === account)?.name ?? "";

  return (
    <>
      <div className="group privacy-tor">
        <label className="cell">
          <span className="settings-icon silent-icon" aria-hidden>
            <Icon name="repeat" size={22} />
          </span>
          <span className="grow gift-lines">
            <span className="row-title">Reusable address</span>
            <span className={`privacy-state ${line.tone}`}>
              {line.tone !== "off" && <span className="privacy-dot" aria-hidden />}
              {line.tone === "off" ? "One address to share, again and again" : line.text}
            </span>
          </span>
          {busy ? <span className="spinner small" aria-label="Switching" /> : <input type="checkbox" role="switch" aria-label="Silent payments" checked={view.on} onChange={(e) => flip(e.target.checked)} style={SWITCH} />}
        </label>
        {view.accounts.length > 1 ? (
          <SelectRow label="Receives into" value={account} onChange={(id) => void apply(view.on, id, view.ownServer)} options={view.accounts.map((a) => ({ value: a.id, label: a.name }))} />
        ) : (
          <div className="cell">
            <span className="grow">Receives into</span>
            <span className="value">{name}</span>
          </div>
        )}
      </div>
      {view.accounts.length > 1 && <p className="group-note">Each account has its own reusable address. Only the one chosen here is watched.</p>}

      {view.on && view.status?.phase === "error" && (
        <p className="notice" role="alert">
          <strong>Can't reach the server</strong>
          {view.status.error ? ` (${view.status.error})` : ""}. The wallet keeps trying. What you've already received is safe and still spendable.
        </p>
      )}

      <p className="group-label">Who finds your payments</p>
      <div role="radiogroup" aria-label="Who finds your payments">
        {view.publicServer && (
          <Choice
            title="Public server"
            sub="Works straight away"
            on={!own}
            onClick={() => {
              setOwnPicked(false);
              if (view.ownServer) void apply(view.on, account, null);
            }}
          />
        )}
        <Choice title="Your own server" sub="Most private. Needs Frigate on your node" on={own} onClick={() => setOwnPicked(true)} />
      </div>
      {own && (
        <div className="group">
          <label className="cell">
            <span className="visually-hidden">Your server's address</span>
            <input className="editable mono" value={address ?? view.ownServer ?? ""} placeholder="ssl://your-node:50002" autoCapitalize="none" autoCorrect="off" spellCheck={false} onChange={(e) => setAddress(e.target.value)} />
          </label>
          <button className="cell" disabled={busy || !typed || typed === view.ownServer} onClick={() => void apply(view.on, account, typed)}>
            <span className="grow" style={{ color: "var(--accent-ink, var(--accent))" }}>
              {typed && typed === view.ownServer ? "Using this server" : "Use this server"}
            </span>
          </button>
        </div>
      )}
      <p className="notice silent-notice">
        <Icon name="info" size={18} />
        <span>
          {own ? (
            <>
              <strong>Your server sees what you receive here.</strong> Nobody else does. It can never spend.
            </>
          ) : (
            <>
              <strong>This server can see what you receive here.</strong> It can never spend.
            </>
          )}
        </span>
      </p>

      {view.on && (
        <div className="group">
          <button className="cell" disabled={busy} onClick={() => void (async () => { setBusy(true); try { await rescan(); } catch (e) { notify("error", errorText(e)); } finally { setBusy(false); } })()}>
            <span className="grow gift-lines">
              <span className="row-title">Look further back</span>
              <span className="row-sub">If this wallet's phrase already had a reusable address somewhere else. Takes about half a minute</span>
            </span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
      )}
      <p className="group-note">Experimental: try a small amount first. The payer's wallet has to support silent payments. Hardware wallets and vaults can't receive them yet.</p>
    </>
  );
}

/** One line of the Privacy page: a tinted icon, a name, its current setting. */
function NavRow({ icon, tint, title, value, onClick }: { icon: IconName; tint: string; title: string; value: string; onClick: () => void }) {
  return (
    <button className="cell settings-row" onClick={onClick}>
      <span className="settings-icon" style={{ background: tint }} aria-hidden>
        <Icon name={icon} size={18} />
      </span>
      <span className="grow row-title">{title}</span>
      <span className="value">{value}</span>
      <Icon name="chevron" size={16} />
    </button>
  );
}

/** One of two ways to do something: a name, a line about it, what it costs. */
function Choice({ title, sub, cost, on, onClick }: { title: string; sub: string; cost?: string; on: boolean; onClick: () => void }) {
  return (
    <button className={`privacy-choice${on ? " on" : ""}`} role="radio" aria-checked={on} onClick={onClick}>
      <span className="privacy-radio" aria-hidden />
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        <span className="row-sub">{sub}</span>
      </span>
      {cost && <span className="privacy-cost">{cost}</span>}
    </button>
  );
}

/** The dot and words under "Tor": off, turning on, connecting, connected, or why not. */
function TorState({ on, status }: { on: boolean; status: TorStatus | null }) {
  const pending = torPending(on, status);
  const tone = !on && !pending ? "off" : status?.state === "ready" && !pending ? "ok" : status?.state === "failed" || (status && !status.available) ? "bad" : "busy";
  return (
    <span className={`privacy-state ${tone}`}>
      {tone !== "off" && <span className="privacy-dot" aria-hidden />}
      {tone === "off" ? "Hide your internet address" : torLine(on, status)}
    </span>
  );
}

/**
 * Proof, not a status line: ask the Tor Project's own check page, through
 * the wallet's route, where the request arrived from.
 */
function TorTest({ on }: { on: boolean }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<TorCheck | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setResult(null);
    setError(null);
    try {
      setResult(await (await api()).torCheck());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <div className="group">
        <button className="cell" onClick={() => void run()} disabled={busy}>
          <span className="grow gift-lines">
            <span className="row-title">Test Tor</span>
            <span className="row-sub">Asks the Tor Project where the wallet is connecting from</span>
          </span>
          {busy ? <span className="spinner small" aria-label="Testing" /> : <Icon name="chevron" size={16} />}
        </button>
        {result && (
          <div className={`cell privacy-result ${result.isTor ? "ok" : on ? "bad" : ""}`} role="status">
            <Icon name={result.isTor ? "check" : "info"} size={20} stroke={2.6} />
            <span className="grow gift-lines">
              <span className="row-title">{result.isTor ? "Yes, through Tor" : on ? "No: not through Tor" : "Not through Tor (Tor is off)"}</span>
              <span className="row-sub mono">
                {result.isTor ? "Seen as " : "Your address: "}
                {result.ip}
              </span>
            </span>
          </div>
        )}
        {error && (
          <div className="cell privacy-result bad" role="alert">
            <Icon name="warn" size={20} />
            <span className="grow gift-lines">
              <span className="row-title">The test didn't get through</span>
              <span className="row-sub">{error}</span>
            </span>
          </div>
        )}
      </div>
      {on && (error || (result && !result.isTor)) && (
        <div className="group">
          <button className="cell" onClick={() => void setTor(false)}>
            <span className="grow" style={{ color: "var(--accent-ink, var(--accent))" }}>
              Turn off Tor
            </span>
          </button>
          <button className="cell" onClick={() => useWallet.getState().open({ name: "settings", page: "advanced" })}>
            <span className="grow">Choose a different server</span>
            <Icon name="chevron" size={16} />
          </button>
        </div>
      )}
    </>
  );
}

/**
 * Settings → Privacy. The main screen is a Tor card and one row per
 * default, with no paragraphs; each explanation lives one tap in, on the
 * screen it belongs to.
 */
export function PrivacySetting({ view, go }: { view: PrivacyView; go: (v: PrivacyView) => void }) {
  const { layout, setSpendStyle } = useWallet();
  const accounts = useWallet((s) => s.accounts);
  const privacy = useWallet((s) => s.synced.privacy);
  const ecashOff = useEcashOff();
  const wallets = useEcashWallets();
  const hot = payjoinAccounts(accounts);
  const payjoin = usePayjoinCount();
  const active = wallets.filter((w) => w.active);
  const hub = active.find((w) => w.id === privacy.hub) ?? active[0];
  const style = layout?.spendStyle ?? "efficient";
  const lightning = !ecashOff && !!hub;

  const silentOn = useSilentOn();
  const tor = useTorStatus();
  const torOn = !!privacy.tor;
  const [switchingTor, setSwitchingTor] = useState(false);
  const flipTor = async (on: boolean) => {
    setSwitchingTor(true);
    try {
      await setTor(on);
    } catch (e) {
      useWallet.getState().notify("error", errorText(e));
    } finally {
      setSwitchingTor(false);
    }
  };
  const through = TOR_PARTS.filter((p) => p.tor);
  const direct = TOR_PARTS.filter((p) => !p.tor);
  const groupRestart = useGroupTorRestart();
  const devices = useLinkedDevices(`${view}:${tor?.inUse}:${tor?.state}`);
  const restartNotice = groupRestart && (
    <p className="notice" role="status">
      <strong>Restart the app for group vaults.</strong> They're paused until you close Sessions Wallet completely and open it again, so they pick up the Tor change.
    </p>
  );

  if (view === "tor")
    return (
      <>
        {restartNotice}
        <TorTest on={torOn} />
        <p className="group-label">Through Tor</p>
        <div className="group">
          {through.map((p) => (
            <div className="cell privacy-part" key={p.label}>
              <Icon name={p.icon} size={18} />
              <span className="grow">{p.label}</span>
              <span className="privacy-tick" aria-label="Through Tor">
                <Icon name="check" size={18} stroke={2.6} />
              </span>
            </div>
          ))}
        </div>
        {direct.length > 0 && (
          <>
            <p className="group-label">Not yet</p>
            <div className="group">
              {direct.map((p) => (
                <div className="cell privacy-part direct" key={p.label}>
                  <Icon name={p.icon} size={18} />
                  <span className="grow">{p.label}</span>
                  <span className="value">Direct</span>
                </div>
              ))}
            </div>
          </>
        )}
        {torOn && devices.length > 1 && (
          <>
            <p className="group-label">Your devices</p>
            <div className="group">
              {devices.map((d) => {
                const t = deviceTor(d);
                return (
                  <div className="cell privacy-part" key={d.id}>
                    <Icon name={d.kind === "desktop" ? "desktop" : "phone"} size={18} />
                    <span className="grow">
                      {d.name}
                      {d.thisDevice ? " (this device)" : ""}
                    </span>
                    <span className={`value privacy-device ${t.tone}`}>{t.text}</span>
                  </div>
                );
              })}
            </div>
            <p className="group-note">Each device runs its own Tor. The others show how they stood when they last synced.</p>
          </>
        )}
        <p className="group-note">A node on your own network always connects directly. Links that open in your browser use your browser's connection, not the wallet's.</p>
      </>
    );

  if (view === "onchain")
    return (
      <>
        <p className="privacy-lead">How sends from on-chain accounts start. You can change it on each one.</p>
        <div role="radiogroup" aria-label="Default for on-chain sends">
          <Choice title="Efficient" sub="One payment, plain and simple" cost="Lowest fee" on={style === "efficient"} onClick={() => void setSpendStyle("efficient")} />
          <Choice title="Private" sub="Looks like two people paying" cost="Higher fee" on={style === "private"} onClick={() => void setSpendStyle("private")} />
        </div>
      </>
    );

  if (view === "payjoin")
    return (
      <>
        <p className="privacy-lead">A sender who supports payjoin mixes one of your coins into their payment, which breaks common chain analysis.</p>
        <div className="group">
          {hot.map((a) => (
            <PayjoinRow key={a.id} account={a} />
          ))}
        </div>
        <p className="group-note">Makes your receive QR longer, and needs at least one confirmed coin in the account.</p>
      </>
    );

  if (view === "silent") return <SilentSetting />;

  if (view === "lightning")
    return (
      <>
        <p className="privacy-lead">How Lightning payments and receives start. You can change it on each one.</p>
        <div role="radiogroup" aria-label="Default for Lightning">
          <Choice title="Fast" sub="Straight from Spending" on={!privacy.lightningPrivate} onClick={() => void setEcash({ lightningPrivate: false })} />
          <Choice title="Private" sub="Passed through your ecash wallet" cost="A few sats more" on={!!privacy.lightningPrivate} onClick={() => void setEcash({ lightningPrivate: true })} />
        </div>
        <p className="group-label">Private payments</p>
        <div className="group">
          {active.length > 1 ? (
            <SelectRow label="Goes through" value={hub.id} onChange={(id) => void setEcash({ hub: id })} options={active.map((w) => ({ value: w.id, label: w.name, detail: w.mints.length > 1 ? `${w.mints.length} mints` : mintLabel(w.mints[0]) }))} />
          ) : (
            <div className="cell">
              <span className="grow">Goes through</span>
              <span className="value">{hub?.name}</span>
            </div>
          )}
        </div>
      </>
    );

  return (
    <>
      {restartNotice}
      <div className="group privacy-tor">
        <label className="cell">
          <span className={`settings-icon privacy-tor-icon${torOn ? " on" : ""}`} aria-hidden>
            <Icon name="globe" size={22} />
          </span>
          <span className="grow gift-lines">
            <span className="row-title">Tor</span>
            <TorState on={torOn} status={tor} />
          </span>
          {switchingTor ? (
            <span className="spinner small" aria-label="Switching" />
          ) : (
            <input type="checkbox" role="switch" aria-label="Use Tor" checked={torOn} disabled={!tor || (!tor.available && !torOn)} onChange={(e) => void flipTor(e.target.checked)} style={SWITCH} />
          )}
        </label>
        {torOn && (
          <button className="cell privacy-meter" onClick={() => go("tor")}>
            <span className="grow">
              <span className="row-title">
                {through.length} of {TOR_PARTS.length} parts of the wallet use Tor
              </span>
              <span className="privacy-bar" aria-hidden>
                {TOR_PARTS.map((p) => (
                  <i key={p.label} className={p.tor ? "on" : ""} />
                ))}
              </span>
            </span>
            <Icon name="chevron" size={16} />
          </button>
        )}
        {!torOn && (
          <button className="cell" onClick={() => go("tor")}>
            <span className="grow">What Tor covers, and a test</span>
            <Icon name="chevron" size={16} />
          </button>
        )}
      </div>

      <p className="group-label">Defaults</p>
      <div className="group">
        <NavRow icon="link" tint="#c2571a" title="On-chain sends" value={style === "private" ? "Private" : "Efficient"} onClick={() => go("onchain")} />
        {hot.length > 0 && <NavRow icon="swap" tint="#1f8a70" title="Payjoin" value={payjoin ? `${payjoin.on} of ${payjoin.of}` : ""} onClick={() => go("payjoin")} />}
        {lightning && <NavRow icon="bolt" tint="#b8860b" title="Lightning" value={privacy.lightningPrivate ? "Private" : "Fast"} onClick={() => go("lightning")} />}
      </div>

      {hot.length > 0 && (
        <>
          <p className="group-label">Receiving</p>
          <div className="group">
            <button className="cell settings-row" onClick={() => go("silent")}>
              <span className="settings-icon" style={{ background: "#7a5cf0" }} aria-hidden>
                <Icon name="repeat" size={18} />
              </span>
              <span className="grow gift-lines">
                <span className="row-title">Silent payments</span>
                <span className="tag-outline">Experimental</span>
              </span>
              <span className="value">{silentOn === null ? "" : silentOn ? "On" : "Off"}</span>
              <Icon name="chevron" size={16} />
            </button>
          </div>
        </>
      )}
    </>
  );
}
