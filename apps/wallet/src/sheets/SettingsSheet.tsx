import { useEffect, useState } from "react";
import { api } from "../api";
import { Sheet, useBusy, useSecureScreen } from "../components/ui";
import { useWallet } from "../state/store";
import { THEMES, type Appearance } from "../theme";
import { ModeSwitch } from "../components/ModeSwitch";
import { BackupSection } from "../components/BackupSection";
import { BiometricSetting } from "../components/BiometricSetting";
import { AlertsSetting } from "../components/AlertsSetting";
import { CHECKIN_CHOICES, CheckinSetting } from "../components/Checkins";
import { Row, TickRow, Tile } from "../components/settingsUi";
import type { BackupStatus } from "../api/types";
import { Icon, type IconName } from "../components/Icon";
import { useSpend } from "../state/spend";
import { NodeConnection, type NodeView } from "../components/NodeConnection";
import { AutoLockSetting } from "../components/AutoLockSetting";
import { SpendSetting } from "../components/SpendSetting";
import { TradeSetting, type TradePage } from "../components/TradeSetting";
import { useTrade } from "../state/trade";
import { EcashSetting } from "../components/EcashSetting";
import { useEcashOff } from "../state/ecash";
import { PosSetting, type PosPage } from "../components/PosSetting";
import { PrivacySetting, usePayjoinCount, type PrivacyView } from "../components/PrivacySetting";
import { posCurrency, posRoutes, usePos } from "../state/pos";

const CURRENCIES: { code: string; name: string }[] = [
  { code: "CAD", name: "Canadian dollar" },
  { code: "USD", name: "US dollar" },
  { code: "EUR", name: "Euro" },
  { code: "GBP", name: "British pound" },
  { code: "AUD", name: "Australian dollar" },
  { code: "CHF", name: "Swiss franc" },
  { code: "JPY", name: "Japanese yen" },
];

type Page =
  | "menu"
  | "display"
  | "display-currencies"
  | "wallet"
  | "security"
  | "privacy"
  | "privacy-tor"
  | "privacy-onchain"
  | "privacy-payjoin"
  | "privacy-lightning"
  | "privacy-silent"
  | "backup"
  | "backup-checkins"
  | "spend"
  | "trade"
  | "trade-well"
  | "trade-hodl"
  | "pos"
  | "pos-items"
  | "pos-currency"
  | "pos-payments"
  | "pos-device"
  | "ecash"
  | "advanced"
  | "advanced-node"
  | "advanced-public"
  | "advanced-more";

const TITLES: Record<Page, string> = {
  menu: "Settings",
  display: "Display",
  "display-currencies": "Currencies",
  wallet: "Wallet",
  security: "Security",
  privacy: "Privacy",
  "privacy-tor": "What uses Tor",
  "privacy-onchain": "On-chain sends",
  "privacy-payjoin": "Payjoin",
  "privacy-lightning": "Lightning",
  "privacy-silent": "Silent payments",
  backup: "Backup & devices",
  "backup-checkins": "Check-ins",
  spend: "Spend",
  trade: "Buy/Sell",
  "trade-well": "Bitcoin Well",
  "trade-hodl": "Hodl Hodl",
  pos: "Point of sale",
  "pos-items": "Items",
  "pos-currency": "Currency",
  "pos-payments": "Payments go to",
  "pos-device": "This device",
  ecash: "Ecash",
  advanced: "Advanced",
  "advanced-node": "Bitcoin node",
  "advanced-public": "Public server",
  "advanced-more": "More options",
};

/** What a page's Back button says (shorter than the page's own title where that's long). */
const BACK: Partial<Record<Page, string>> = { backup: "Backup" };

/** The point of sale's line in the menu: what it takes and where it goes. */
function posSub(pos: import("../api/types").PosSettings, routes: ReturnType<typeof posRoutes>, currency: string): string {
  if (!pos.enabled) return "Take bitcoin in person";
  const to = [routes.lightning && "Lightning", routes.onchain && "on-chain"].filter(Boolean).join(" and ");
  return `${currency} · ${to || "choose where payments go"}`;
}

/** One line of the settings menu: a tinted icon, a name, and what's inside. */
function MenuRow({ icon, tint, title, sub, onClick }: { icon: IconName; tint: string; title: string; sub: string; onClick: () => void }) {
  return (
    <button className="cell settings-row" onClick={onClick}>
      <span className="settings-icon" style={{ background: tint }} aria-hidden>
        <Icon name={icon} size={18} />
      </span>
      <span className="grow gift-lines">
        <span className="row-title">{title}</span>
        <span className="row-sub">{sub}</span>
      </span>
      <Icon name="chevron" size={16} />
    </button>
  );
}

export function SettingsSheet({ page: first }: { page?: string }) {
  const { currencies, setCurrencies, layout, setStatus, close, open, accounts, theme } = useWallet();
  const contacts = useWallet((s) => s.synced.contacts);
  const spendOn = useSpend((s) => s.enabled);
  const tradeOn = useTrade((s) => s.enabled);
  const wellSetUp = useTrade((s) => !!s.well?.setUp);
  const ecashOff = useEcashOff();
  const mints = useWallet((s) => s.ecashMints);
  const privateOpen = useWallet((s) => s.privateOpen);
  const pos = usePos((s) => s.settings);
  const verified = useWallet((s) => s.synced.verified);
  const currency = useWallet((s) => s.currency);
  const checkinEvery = useWallet((s) => s.synced.checkins.everyDays);
  const checkinLabel = CHECKIN_CHOICES.find((c) => c.days === checkinEvery)?.label ?? "Off";
  const [page, setPage] = useState<Page>(first && first in TITLES ? (first as Page) : "menu");
  const [phrase, setPhrase] = useState<string | null>(null);
  /** Backup & devices sent the user here for their words (also a Basic passkey wallet, e.g. when renewing its passkey fails). */
  const [phraseOffered, setPhraseOffered] = useState(false);
  const [backup, setBackup] = useState<BackupStatus | null>(null);
  const [passcode, setPasscode] = useState("");
  /** Security: the passcode is being asked for, to show the recovery phrase. */
  const [asking, setAsking] = useState(false);
  const [busy, run] = useBusy();
  useSecureScreen(!!phrase);
  const advanced = layout?.advanced ?? false;
  const payjoin = usePayjoinCount();
  const torOn = useWallet((s) => !!s.synced.privacy.tor);
  const privacySub = [
    torOn ? "Tor on" : "",
    layout?.spendStyle === "private" ? "Private sends" : "Efficient sends",
    payjoin && payjoin.of > 0 ? (payjoin.on ? `payjoin on ${payjoin.on} of ${payjoin.of}` : "payjoin off") : "",
  ]
    .filter(Boolean)
    .join(" · ");

  // Whether the recovery phrase is shown depends on how the wallet was made.
  useEffect(() => {
    let alive = true;
    api()
      .then((a) => a.backupStatus())
      .then((s) => alive && setBackup(s))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const go = (p: Page) => {
    // The words don't stay on screen behind another page.
    setPhrase(null);
    setPasscode("");
    setAsking(false);
    setPage(p);
    // Each page starts at its top.
    requestAnimationFrame(() => document.querySelector(".sheet-body, .sheet")?.scrollTo?.({ top: 0 }));
  };

  const reveal = () =>
    run(async () => {
      setPhrase(await (await api()).revealPhrase(passcode));
      setPasscode("");
      setAsking(false);
    });

  // A screen under a page ("privacy-tor", "pos-items", "advanced-node")
  // steps back to that page; a page steps back to the menu.
  const under = page.startsWith("privacy-");
  const parent: Page = page.includes("-") ? (page.slice(0, page.indexOf("-")) as Page) : "menu";
  const back =
    page === "menu" ? undefined : (
      <button className="text-button" onClick={() => go(parent)}>
        <Icon name="back" size={18} /> {BACK[parent] ?? TITLES[parent]}
      </button>
    );
  const codes = CURRENCIES.map((c) => c.code);

  return (
    <Sheet title={TITLES[page]} left={back}>
      {page === "menu" && (
        <>
          <div className="group settings-menu">
            <MenuRow icon="photo" tint="#8a5cf6" title="Display" sub={`${THEMES.find((t) => t.id === theme)?.name ?? "Theme"} theme · ${currencies.join(", ") || "sats only"}`} onClick={() => go("display")} />
            <MenuRow
              icon="wallet"
              tint="#f7931a"
              title="Wallet"
              sub={`${advanced ? "Advanced" : "Basic"} mode · ${accounts.length === 1 ? "1 account" : `${accounts.length} accounts`} · contacts, alerts`}
              onClick={() => go("wallet")}
            />
            <MenuRow icon="shield" tint="#2f9e6b" title="Security" sub="Unlocking, and your recovery phrase" onClick={() => go("security")} />
            {/* The privacy settings are Advanced ones; they used to be spread over three screens. */}
            {advanced && !privateOpen && <MenuRow icon="eye-off" tint="#3d6fd6" title="Privacy" sub={privacySub} onClick={() => go("privacy")} />}
            <MenuRow icon="stack" tint="#1c8fc7" title="Backup & devices" sub="Wallet backup, check-ins and linked devices" onClick={() => go("backup")} />
            <MenuRow icon="bag" tint="#c2477f" title="Spend" sub={spendOn ? "Gift cards and your Bitrefill sign-in" : "The Spend tab is off"} onClick={() => go("spend")} />
            <MenuRow icon="swap" tint="#0f9d8a" title="Buy/Sell" sub={!tradeOn ? "The Buy/Sell tab is off" : wellSetUp ? "Bitcoin Well: your welltag and e-Transfer details" : "Buy and sell with Bitcoin Well"} onClick={() => go("trade")} />
            {/* Ecash is an Advanced feature; the row stays for anyone who has a mint. */}
            {!privateOpen && (advanced || mints.length > 0 || ecashOff) && (
              <MenuRow
                icon="coins"
                tint="#34C759"
                title="Ecash"
                sub={ecashOff ? "Ecash is off" : mints.length ? `${mints.length === 1 ? "1 mint" : `${mints.length} mints`}${mints.some((m) => !m.active) ? ` · ${mints.filter((m) => !m.active).length} paused` : ""} · private Lightning` : "Wallets, mints and private Lightning"}
                onClick={() => go("ecash")}
              />
            )}
            {!privateOpen && <MenuRow icon="bag" tint="#d4730b" title="Point of sale" sub={posSub(pos, posRoutes(pos, accounts, verified), posCurrency(pos, currency))} onClick={() => go("pos")} />}
            {advanced && <MenuRow icon="server" tint="#5b6478" title="Advanced" sub="Your node, connected apps" onClick={() => go("advanced")} />}
          </div>
          {!privateOpen && pos.enabled && (
            <button className="btn primary block" style={{ marginTop: 22 }} onClick={() => usePos.getState().openTill()}>
              <Icon name="bag" size={18} />
              Open point of sale
            </button>
          )}
          <button
            className="btn block"
            style={{ marginTop: !privateOpen && pos.enabled ? 10 : 22 }}
            onClick={async () => {
              await (await api()).lock();
              close();
              setStatus("locked");
            }}
          >
            <Icon name="lock" size={18} />
            Lock wallet
          </button>
        </>
      )}

      {page === "display" && (
        <>
          <ThemePicker onCurrencies={() => go("display-currencies")} currencies={currencies} />
          <p className="group-note">Tap your balance to switch between sats, BTC and each currency you pick.</p>
        </>
      )}

      {page === "display-currencies" && (
        <>
          <div className="group" aria-label="Currencies">
            {CURRENCIES.map((c) => {
              const on = currencies.includes(c.code);
              return (
                <TickRow
                  key={c.code}
                  role="checkbox"
                  title={c.code}
                  sub={c.name}
                  on={on}
                  // Kept in the list's order, whatever order they were ticked in.
                  onClick={() => setCurrencies(on ? currencies.filter((x) => x !== c.code) : codes.filter((x) => x === c.code || currencies.includes(x)))}
                />
              );
            })}
          </div>
          <p className="group-note">Pick one or more. Tap your balance to switch between sats, BTC and each of these.</p>
        </>
      )}

      {page === "wallet" && (
        <>
          <p className="group-label">Mode</p>
          <ModeSwitch />
          <p className="group-label">Accounts and people</p>
          <div className="group settings-menu">
            <Row icon="wallet" tint="#d4730b" title="All accounts" sub={accounts.length === 1 ? "1 wallet" : `${accounts.length} wallets`} onClick={() => open({ name: "accounts" })} />
            <Row icon="user" tint="#3478f6" title="Contacts" sub={contacts.length ? `${contacts.length} saved` : "People you pay often"} onClick={() => open({ name: "contacts" })} />
          </div>
          <AlertsSetting />
        </>
      )}

      {page === "security" && (
        <>
          <BiometricSetting />
          <AutoLockSetting />
          {/* Passkey wallets keep their words out of sight in Basic mode. */}
          {(advanced || phraseOffered || backup?.seedOrigin !== "passkey") && (
            <>
      <p className="group-label">Recovery phrase</p>
      {phrase ? (
        <>
          <ol className="phrase-grid">
            {phrase.split(" ").map((w, i) => (
              <li key={i}>{w}</li>
            ))}
          </ol>
          {backup && !backup.phrase && (
            <button
              className="btn primary block"
              style={{ marginBottom: 10 }}
              onClick={async () => setBackup(await (await api()).setPhraseBackedUp(true))}
            >
              I've written them down
            </button>
          )}
          <button className="btn block" onClick={() => setPhrase(null)}>
            Hide
          </button>
        </>
      ) : (
        <>
          <div className="group settings-menu">
            {!asking ? (
              <Row icon="key" tint="#c2410c" title="Show recovery phrase" sub="Asks for your passcode first" onClick={() => setAsking(true)} />
            ) : (
              <label className="cell field-row">
                <span className="grow">Passcode</span>
                <input
                  type="password"
                  inputMode="numeric"
                  autoComplete="off" data-1p-ignore data-lpignore="true"
                  autoFocus
                  value={passcode}
                  onChange={(e) => setPasscode(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && passcode.length >= 6 && !busy && reveal()}
                  style={{ textAlign: "right" }}
                />
              </label>
            )}
          </div>
          <p className="group-note">These words restore every account in this wallet. Anyone who sees them can take your bitcoin.</p>
          {asking && (
            <div className="button-pair">
              <button className="btn" disabled={busy} onClick={() => (setAsking(false), setPasscode(""))}>
                Cancel
              </button>
              <button className="btn primary" disabled={passcode.length < 6 || busy} onClick={reveal}>
                Show
              </button>
            </div>
          )}
        </>
      )}
            </>
          )}
        </>
      )}

      {page === "backup" && (
        <>
          <BackupSection onStatus={setBackup} onShowPhrase={() => (setPhraseOffered(true), go("security"))} />
          <p className="group-label">Reminders and devices</p>
          <div className="group settings-menu">
            <Row icon="clock" tint="#8a5cf6" title="Backup check-ins" sub={checkinLabel} onClick={() => go("backup-checkins")} />
            <Row icon="phone" tint="#2e9e5b" title="Linked devices" sub="Phone and computer" onClick={() => open({ name: "devices" })} />
          </div>
        </>
      )}
      {page === "backup-checkins" && <CheckinSetting />}

      {page === "spend" && <SpendSetting />}
      {(page === "trade" || page.startsWith("trade-")) && <TradeSetting page={page as TradePage} go={go} />}
      {(page === "pos" || page.startsWith("pos-")) && <PosSetting page={page as PosPage} go={go} />}
      {page === "ecash" && <EcashSetting />}
      {(page === "privacy" || under) && (
        <PrivacySetting view={under ? (page.slice("privacy-".length) as PrivacyView) : "main"} go={(v) => go(v === "main" ? "privacy" : (`privacy-${v}` as Page))} />
      )}

      {(page === "advanced" || page.startsWith("advanced-")) && (
        <>
          <NodeConnection view={page === "advanced" ? "main" : (page.slice("advanced-".length) as NodeView)} go={(v) => go(v === "main" ? "advanced" : (`advanced-${v}` as Page))} />
          {page === "advanced" && (
            <>
              <p className="group-label">Apps and identity</p>
              <div className="group settings-menu">
                <Row icon="link" tint="#8a5cf6" title="Connected apps" sub="Nostr Wallet Connect" onClick={() => open({ name: "nwc" })} />
                <Row icon="user" tint="#2e9e5b" title="Nostr identity" sub="Used for group vaults" onClick={() => open({ name: "nostr-id" })} />
              </div>
            </>
          )}
        </>
      )}
    </Sheet>
  );
}

const APPEARANCES: { id: Appearance; label: string }[] = [
  { id: "auto", label: "Automatic" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

function ThemePicker({ currencies, onCurrencies }: { currencies: string[]; onCurrencies: () => void }) {
  const { theme, appearance, setTheme, setAppearance } = useWallet();
  return (
    <>
      <p className="group-label">Theme</p>
      <div className="theme-grid" role="radiogroup" aria-label="Theme">
        {THEMES.map((t) => {
          const [ground, card, accent, second] = t.swatch.dark;
          const [lg, lc] = t.swatch.light;
          return (
            <button key={t.id} role="radio" aria-checked={t.id === theme} className="theme-card" data-theme-preview={t.id} onClick={() => setTheme(t.id)}>
              <span className="theme-preview" aria-hidden>
                <span style={{ background: lg }}>
                  <i style={{ background: lc }} />
                  <b style={{ background: accent }} />
                </span>
                <span style={{ background: ground }}>
                  <i style={{ background: card }} />
                  <b style={{ background: accent }} />
                  <u style={{ background: second }} />
                </span>
              </span>
              <span className="theme-name">{t.name}</span>
              <span className="theme-blurb">{t.blurb}</span>
            </button>
          );
        })}
      </div>
      <p className="group-label">Look</p>
      <div className="group settings-menu">
        <div className="cell settings-row look-head">
          <Tile icon="photo" tint="#5b6cf0" />
          <span className="grow gift-lines">
            <span className="row-title">Appearance</span>
          </span>
        </div>
        <div className="look-body">
          <div className="segmented" role="radiogroup" aria-label="Appearance">
            {APPEARANCES.map((a) => (
              <button key={a.id} role="radio" aria-checked={a.id === appearance} aria-pressed={a.id === appearance} onClick={() => setAppearance(a.id)}>
                {a.label}
              </button>
            ))}
          </div>
        </div>
        <Row icon="coins" tint="#2e9e5b" title="Currencies" sub={currencies.join(", ") || "Sats only"} onClick={onCurrencies} />
      </div>
    </>
  );
}
