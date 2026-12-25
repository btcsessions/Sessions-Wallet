import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { ChainStatus, ConnectionTest, NodeList, PublicServer, Settings } from "../api/types";
import { setTor } from "../state/tor";
import { errorText, formatSats } from "../format";
import { useWallet } from "../state/store";
import { Icon } from "./Icon";
import { confirmDialog } from "./Confirm";
import type { DropdownOption } from "./Dropdown";
import { Row, StatusCard, TickRow } from "./settingsUi";

/** On your own network (no need to warn about an unencrypted link). */
export function isLocalHost(url: string): boolean {
  const host = url
    .trim()
    .replace(/^\w+:\/\//, "")
    .replace(/^\[([^\]]+)\].*$/, "$1")
    .replace(/:\d+(:[st])?$/, "")
    .toLowerCase();
  if (/^(10\.|192\.168\.|127\.|169\.254\.)/.test(host)) return true;
  if (/^172\.(1[6-9]|2\d|3[01])\./.test(host)) return true;
  if (/^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./.test(host)) return true; // Tailscale
  return host === "localhost" || !host.includes(".") || /\.(local|lan|home|internal|home\.arpa)$/.test(host);
}

/** Can the wallet reach its chain server? Checked every minute while open. */
export function useChainStatus(): ChainStatus | null {
  const status = useWallet((s) => s.chain);
  return status;
}

/** Android 17+: ask for home-network access, then check again. */
export async function allowLocalNetwork() {
  try {
    await (await api()).allowLocalNetwork();
  } finally {
    await refreshChainStatus();
  }
}

export async function refreshChainStatus() {
  try {
    const s = await (await api()).chainStatus();
    useWallet.setState({ chain: s });
  } catch {
    /* locked, or not available: keep the last one */
  }
}

let publicCache: PublicServer[] | null = null;
/** The public servers that can be picked by name (read once). */
export function usePublicServers(): PublicServer[] {
  const [list, setList] = useState<PublicServer[]>(publicCache ?? []);
  useEffect(() => {
    if (publicCache) return;
    let alive = true;
    api()
      .then((a) => a.publicServers())
      .then((l) => ((publicCache = l), alive && setList(l)))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  return list;
}

/**
 * Home: a warning while the wallet can't reach its chain server, with what
 * can be done about it. A server you picked is never swapped behind your
 * back: you choose another, or hand the choice back to the wallet. With Tor
 * on, turning it off is offered too.
 */
export function ChainWarning() {
  const status = useChainStatus();
  const open = useWallet((s) => s.open);
  const torOn = useWallet((s) => !!s.synced.privacy.tor);
  const publics = usePublicServers();
  const [busy, setBusy] = useState(false);
  if (!status || status.connected) return null;
  const picked = status.custom && publics.some((p) => p.url === status.server);
  const who = status.name ?? hostOf(status.server);
  const act = async (what: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await what();
      await refreshChainStatus();
      await useWallet.getState().refresh();
    } catch (e) {
      useWallet.getState().notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="notice" role="alert">
      <strong>{picked ? `Can't reach ${who}'s server.` : status.custom ? `Can't reach your node (${who}).` : "Can't reach the bitcoin network."}</strong>{" "}
      {status.needsPermission ? "The wallet needs permission to use your home network." : "On-chain balances may be out of date."}
      <div className="notice-actions">
        {status.needsPermission ? (
          <button className="btn small" onClick={() => void allowLocalNetwork()}>
            Allow
          </button>
        ) : (
          <>
            <button className="btn small" disabled={busy} onClick={() => open({ name: "settings", page: "advanced" })}>
              {picked ? "Choose another" : "Check connection"}
            </button>
            {picked && (
              <button className="btn small" disabled={busy} onClick={() => void act(async () => (await api()).useNode(null))}>
                Let the wallet pick
              </button>
            )}
            {torOn && (
              <button className="btn small" disabled={busy} onClick={() => void act(() => setTor(false))}>
                Turn off Tor
              </button>
            )}
          </>
        )}
      </div>
    </div>
  );
}

/** How a saved server shows in the box: plain host:port, with ssl:// only for encrypted servers elsewhere. */
function displayUrl(url: string): string {
  if (!url) return "";
  if (isLocalHost(url)) return url.replace(/^\w+:\/\//, "");
  return url;
}

function hostOf(url: string): string {
  return url.replace(/^\w+:\/\//, "").replace(/:\d+$/, "");
}

/** The dropdown's value for "no node of my own". */
const PUBLIC = "public";

/**
 * Settings › Connection: the node this device uses, picked from the nodes
 * saved under a name (shared with your linked devices), and a form that
 * adds one. An address is tested before it's saved, in whatever form it
 * was pasted.
 */
export type NodeView = "main" | "node" | "public" | "more";

export function NodeConnection({ view, go }: { view: NodeView; go: (v: NodeView) => void }) {
  const notify = useWallet((s) => s.notify);
  const status = useChainStatus();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [list, setList] = useState<NodeList | null>(null);
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState(false);
  const [address, setAddress] = useState("");
  const [name, setName] = useState("");
  const [esplora, setEsplora] = useState("");
  const [breezKey, setBreezKey] = useState("");
  const [test, setTest] = useState<ConnectionTest | null>(null);
  const [testing, setTesting] = useState(false);
  const [busy, setBusy] = useState(false);

  const load = async () => {
    const a = await api();
    const [s, l] = await Promise.all([a.settings(), a.nodes()]);
    setSettings(s);
    setList(l);
    setEsplora(s.esploraUrl ?? "");
  };
  useEffect(() => {
    void load().catch(() => {});
    void refreshChainStatus();
  }, []);

  const saved = list?.saved ?? [];
  const current = list?.current ?? null;
  const publics = usePublicServers();
  const torOn = useWallet((s) => !!s.synced.privacy.tor);
  /** The public server picked by name, if that is what this device uses. */
  const pickedPublic = publics.find((p) => p.url === current) ?? null;
  const nameOf = (url: string) => saved.find((n) => n.id === url)?.name ?? publics.find((p) => p.url === url)?.name ?? hostOf(displayUrl(url));

  /** After the server in use changed: the wallet reopens its accounts on it. */
  const settle = async (l: NodeList, said: string) => {
    setList(l);
    await refreshChainStatus();
    await useWallet.getState().refresh();
    notify("ok", said);
  };

  // Switching reopens every wallet on the new server, which can take a
  // while. A tap is never dropped: the row shows it at once, and a tap on
  // another row meanwhile is the one that counts when this one is done.
  const [switching, setSwitching] = useState<string | null>(null);
  const queued = useRef<string | null>(null);
  const pick = async (value: string) => {
    if (switching) {
      queued.current = value;
      setSwitching(value);
      return;
    }
    let want: string | null = value;
    let now = current;
    while (want) {
      const url = want === PUBLIC ? null : want;
      queued.current = null;
      if (url === now) break;
      setSwitching(want);
      try {
        const l = await (await api()).useNode(url);
        now = l.current;
        setList(l);
        const pub = publics.find((p) => p.url === url);
        if (!queued.current) notify("ok", pub ? `Using ${pub.name}'s server` : url ? `Using ${l.saved.find((n) => n.id === url)?.name ?? "your node"}` : "The wallet chooses the server");
      } catch (e) {
        notify("error", errorText(e));
        queued.current = null;
        break;
      }
      want = queued.current;
    }
    setSwitching(null);
    // The check against the new server runs on its own: it can be slow,
    // and nothing here waits for it.
    void refreshChainStatus();
    void useWallet.getState().refresh();
  };

  const runTest = async (): Promise<ConnectionTest | null> => {
    if (!address.trim()) return null;
    setTesting(true);
    setTest(null);
    try {
      const t = await (await api()).testConnection(address.trim());
      setTest(t);
      return t;
    } catch (e) {
      const t = { ok: false, encrypted: false, millis: 0, error: errorText(e) };
      setTest(t);
      return t;
    } finally {
      setTesting(false);
    }
  };

  const closeForm = () => {
    setAdding(false);
    setAddress("");
    setName("");
    setTest(null);
  };

  /** Save the node in the form and start using it. `force`: as typed, though the test failed. */
  const add = async (force = false) => {
    let url = address.trim();
    if (!url) return;
    if (!force) {
      const t = test?.ok ? test : await runTest();
      if (!t?.ok) return;
      url = t.url ?? url;
    }
    setBusy(true);
    try {
      const l = await (await api()).saveNode(url, name.trim(), true);
      closeForm();
      await settle(l, `Connected to ${l.saved.find((n) => n.id === l.current)?.name ?? "your node"}`);
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const rename = async (url: string, to: string) => {
    const v = to.trim();
    if (!v || v === nameOf(url)) return;
    try {
      setList(await (await api()).saveNode(url, v, false));
      await refreshChainStatus();
    } catch (e) {
      notify("error", errorText(e));
    }
  };

  const forget = async (url: string) => {
    const inUse = url === current;
    const ask = `Forget ${nameOf(url)}? It comes off the list on all your linked devices.${inUse ? " This device goes back to the public servers." : ""}`;
    if (!(await confirmDialog(ask, { ok: "Forget", danger: true }))) return;
    setBusy(true);
    try {
      const l = await (await api()).forgetNode(url);
      if (inUse) await settle(l, "Using the public servers");
      else setList(l);
      if (!l.saved.length) setEditing(false);
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const saveMore = async () => {
    setBusy(true);
    try {
      await (await api()).saveSettings({ esploraUrl: esplora.trim() || null, hasBreezKey: false, breezApiKey: breezKey.trim() || null });
      setBreezKey("");
      await load();
      await refreshChainStatus();
      await useWallet.getState().refresh();
      notify("ok", "Saved");
    } catch (e) {
      notify("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const copyLog = async () => {
    try {
      await navigator.clipboard.writeText(await (await api()).nodeLog());
      notify("ok", "Connection log copied. It holds server addresses and timings only.");
    } catch {
      notify("error", "Couldn't copy the log");
    }
  };

  const options: DropdownOption<string>[] = [
    ...saved.map((n) => ({ value: n.id, label: n.name, detail: displayUrl(n.id), color: "var(--green)" })),
    { value: PUBLIC, label: "Public servers", detail: pickedPublic ? `${pickedPublic.name}, picked by you` : "The wallet chooses, and moves on if one can't be reached" },
  ];
  const plain = test?.ok && !test.encrypted && !isLocalHost(test.url ?? address);
  const moreChanged = esplora.trim() !== (settings?.esploraUrl ?? "") || !!breezKey.trim();
  const who = status?.custom ? (status.name ?? hostOf(status.server)) : null;

  const usingPublic = !current || !!pickedPublic;

  // ── Advanced › More options ──
  if (view === "more")
    return (
      <>
        <div className="group">
          <label className="cell field-row">
            <span className="grow">Esplora server</span>
            <input value={esplora} onChange={(e) => setEsplora(e.target.value)} placeholder="Optional" inputMode="url" autoCapitalize="off" spellCheck={false} style={{ textAlign: "right" }} />
          </label>
          <label className="cell field-row">
            <span className="grow">Breez API key</span>
            <input
              type="password"
              value={breezKey}
              onChange={(e) => setBreezKey(e.target.value)}
              placeholder={settings?.hasBreezKey ? "Saved" : "Needed for Spending"}
              autoCapitalize="off"
              spellCheck={false}
              style={{ textAlign: "right" }}
            />
          </label>
        </div>
        <p className="group-note">An Esplora server (https://…) is used only when no node is chosen.</p>
        {moreChanged && (
          <button className="btn primary block" style={{ marginBottom: 22 }} disabled={busy} onClick={() => void saveMore()}>
            Save
          </button>
        )}
        <div className="group settings-menu">
          <Row icon="copy" tint="#5b6cf0" title="Copy connection log" sub="Server addresses and timings only" end="copy" onClick={() => void copyLog()} />
        </div>
        <p className="group-note">The log helps when a node won't connect.</p>
      </>
    );

  // ── Advanced › Public server ──
  if (view === "public")
    return (
      <>
        <div className="group" role="radiogroup" aria-label="Public server">
          {[null, ...publics].map((p) => {
            const value = p ? p.url : PUBLIC;
            const now = switching ?? current ?? PUBLIC;
            // An onion address can't be reached with Tor off.
            const blocked = !!p?.onion && !torOn;
            const tag = !p ? null : p.onion ? (torOn ? "Tor only" : "Needs Tor") : !torOn ? null : p.tor ? "Works with Tor" : "Refuses Tor";
            return (
              <TickRow
                key={value}
                role="radio"
                title={p ? p.name : "Automatic"}
                sub={!p ? (torOn ? "From the servers that work with Tor" : "Recommended") : undefined}
                on={now === value}
                busy={switching === value}
                disabled={blocked}
                tag={tag && <span className={`node-tag${p && torOn && !p.tor && !p.onion ? " bad" : p && (p.tor || p.onion) && torOn ? " ok" : ""}`}>{tag}</span>}
                onClick={() => void pick(value)}
              />
            );
          })}
        </div>
        <p className="group-note">
          {!usingPublic ? `This device is on your own node (${nameOf(current!)}). Picking a server here switches it to that public server. ` : ""}
          Whoever runs a server can see which addresses your wallet asks about. Your own node avoids that.
        </p>
      </>
    );

  // ── Advanced › Bitcoin node ──
  if (view === "node")
    return (
      <>
        {!adding && !editing && (
          <>
            <div className="group">
              <div role="radiogroup" aria-label="Bitcoin node">
                {options.map((o) => {
                  const now = switching ?? current ?? PUBLIC;
                  // A public server picked by name still counts as "Public servers".
                  const on = o.value === PUBLIC ? now === PUBLIC || publics.some((p) => p.url === now) : now === o.value;
                  return <TickRow key={o.value} role="radio" title={o.label} sub={o.detail} mono={o.value !== PUBLIC} on={on} busy={switching === o.value} onClick={() => !(o.value === PUBLIC && on) && void pick(o.value)} />;
                })}
              </div>
              <button className="cell" onClick={() => setAdding(true)}>
                <Icon name="plus" size={18} />
                <span className="grow">Add a node</span>
              </button>
            </div>
            <p className="group-note">
              {switching
                ? `Switching to ${switching === PUBLIC ? "the public servers" : nameOf(switching)}… a home node can take up to half a minute.`
                : pickedPublic
                  ? "This device stays on the server you picked. If it stops answering, the wallet tells you instead of switching."
                  : current
                    ? "This device uses your node only, with no fallback, so nothing else sees your addresses."
                    : "Without a node of your own, the wallet uses well-known public servers."}{" "}
              Each device makes its own choice. Saved nodes show on all of them.
            </p>
            {saved.length > 0 && (
              <button className="btn block" onClick={() => setEditing(true)}>
                Rename or remove
              </button>
            )}
          </>
        )}

        {editing && !adding && (
          <>
            <div className="group">
              {saved.map((n) => (
                <div className="cell" key={n.id}>
                  <span className="grow">
                    <input
                      className="editable"
                      aria-label={`Name for ${displayUrl(n.id)}`}
                      defaultValue={n.name}
                      maxLength={32}
                      style={{ width: "100%" }}
                      onBlur={(e) => void rename(n.id, e.target.value)}
                      onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
                    />
                    <div className="row-sub mono">{displayUrl(n.id)}</div>
                  </span>
                  <button className="icon-button" aria-label={`Forget ${n.name}`} disabled={busy} onClick={() => void forget(n.id)}>
                    <Icon name="trash" size={18} />
                  </button>
                </div>
              ))}
            </div>
            <p className="group-note">Tap a name to change it. Removing a node takes it off the list on all your linked devices.</p>
            <button className="btn block" onClick={() => setEditing(false)}>
              Done
            </button>
          </>
        )}

        {adding && (
          <>
            <p className="group-label">Add a node</p>
            <div className="group">
              <label className="cell field-row">
                <span className="visually-hidden">Node address</span>
                <input
                  value={address}
                  onChange={(e) => (setAddress(e.target.value), setTest(null))}
                  onBlur={() => address.trim() && !test && !testing && void runTest()}
                  placeholder="umbrel.local:50001"
                  inputMode="url"
                  autoCapitalize="off"
                  autoCorrect="off"
                  spellCheck={false}
                  className="mono"
                />
                {address && (
                  <button className="icon-button" aria-label="Clear" onClick={(e) => (e.preventDefault(), setAddress(""), setTest(null))}>
                    <Icon name="close" size={16} />
                  </button>
                )}
              </label>
              <label className="cell field-row">
                <span className="grow">Name</span>
                <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Home node" maxLength={32} style={{ textAlign: "right" }} />
              </label>
            </div>
            {!test && !testing && (
              <p className="group-note" style={{ marginTop: -8 }}>
                Paste the address however your node shows it (Umbrel: Electrs or Fulcrum › Connect). Your device needs to be on the same network as the node, or a VPN like Tailscale.
              </p>
            )}
            {testing && (
              <p className="group-note" role="status" style={{ marginTop: -8 }}>
                Looking for your node… a home node can take up to half a minute.
              </p>
            )}
            {test?.ok && (
              <p className="notice ok" role="status">
                <strong>Found your node.</strong> <span className="mono">{displayUrl(test.url ?? "")}</span>
                <br />
                Block {formatSats(test.height ?? 0)} · {test.millis < 1500 ? `${test.millis} ms` : `${(test.millis / 1000).toFixed(1)} s`}
                {test.encrypted ? " · encrypted" : isLocalHost(test.url ?? address) ? " · on your network" : ""}
              </p>
            )}
            {test && !test.ok && (
              <p className="field-error" role="alert" style={{ marginTop: -6 }}>
                <Icon name="warn" size={14} /> {test.error}
              </p>
            )}
            {plain && (
              <p className="field-error" role="alert">
                <Icon name="warn" size={14} /> Not encrypted: anyone between you and this server can see your addresses. Use ssl:// unless it's on a network you trust.
              </p>
            )}
            <div className="button-pair" style={{ gridTemplateColumns: "auto 1fr" }}>
              <button className="btn" disabled={testing || busy} onClick={closeForm}>
                Cancel
              </button>
              <button className="btn primary" disabled={testing || busy || !address.trim()} onClick={() => void add()}>
                {testing ? "Testing…" : busy ? "Connecting…" : "Save and connect"}
              </button>
            </div>
            {test && !test.ok && address.trim() && (
              <p style={{ textAlign: "center", margin: "0 0 10px" }}>
                <button className="text-button" disabled={busy || testing} onClick={() => void runTest()}>
                  Try again
                </button>
                {" · "}
                <button className="text-button" disabled={busy} onClick={() => void add(true)}>
                  Save anyway
                </button>
              </p>
            )}
          </>
        )}
      </>
    );

  // ── Advanced ──
  const nodeLine = switching ? "Switching…" : current && !pickedPublic ? nameOf(current) : "Public servers";
  return (
    <>
      <StatusCard
        icon={!status ? "server" : status.connected ? "check" : "warn"}
        tone={switching || !status ? "idle" : status.connected ? "ok" : "bad"}
        busy={!!switching}
        title={switching ? `Switching to ${switching === PUBLIC ? "the public servers" : nameOf(switching)}…` : !status ? "Checking…" : status.connected ? (who ? `Connected to ${who}` : "Connected to public servers") : who ? `Can't reach ${who}` : "Not connected"}
        sub={
          switching ? (
            "A home node can take up to half a minute"
          ) : status?.connected && status.height ? (
            <span className="num">Block {formatSats(status.height)}</span>
          ) : status && !status.connected && status.error ? (
            status.error
          ) : undefined
        }
        action={status?.needsPermission ? { label: "Allow", onClick: () => void allowLocalNetwork(), strong: true } : { label: "Check", onClick: () => void refreshChainStatus() }}
      />
      <p className="group-label">Connection</p>
      <div className="group settings-menu">
        <Row icon="server" tint="#d4730b" title="Bitcoin node" sub={nodeLine} onClick={() => go("node")} />
        {publics.length > 0 && <Row icon="globe" tint="#1f8fd6" title="Public server" sub={pickedPublic ? pickedPublic.name : usingPublic ? "Automatic" : "Not in use: your own node is"} onClick={() => go("public")} />}
        <Row icon="list" tint="#5b6cf0" title="More options" sub="Esplora, connection log" onClick={() => go("more")} />
      </div>
    </>
  );
}
