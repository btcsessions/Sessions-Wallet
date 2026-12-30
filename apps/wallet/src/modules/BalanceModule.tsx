import { useWallet } from "../state/store";
import { accountColor, amountParts, balanceText, formatFiat, formatSats, held } from "../format";
import { PendingClock } from "../components/PendingClock";
import { Icon } from "../components/Icon";
import type { ModuleProps } from "./catalog";
import { activeAccounts } from "./AccountModule";

/** Wallets named in the tile before the rest fold into "more". */
const NAMED = 4;

export function BalanceModule({ module }: ModuleProps) {
  const { accounts: all, unit, price, currency, cycleUnit, open, layout, privateOpen, homeTotal, setModuleConfig, inherit, loaded } = useWallet();
  // A vault we are only the heir of isn't our money: it is left out of the total.
  const accounts = activeAccounts(all, layout).filter((a) => !inherit.some((v) => v.account === a.id && v.role === "heir"));
  // On the private screen, by choice: everything on the home screen too,
  // for one true total. The choice is kept with the private screen's own
  // layout (sealed behind its PIN), never in the wallet's settings.
  const withHome = privateOpen && (module.config as { withHome?: boolean } | undefined)?.withHome === true;
  const home = withHome ? (homeTotal ?? 0) : 0;
  const own = accounts.reduce((s, a) => s + held(a), 0);
  const total = own + home;
  const incoming = accounts.reduce((s, a) => s + a.balance.pendingIn, 0);
  // Before the accounts are read there is no total yet: not "0".
  const { value, suffix } = loaded ? amountParts(total, unit, price, currency) : { value: "…", suffix: "" };
  // Shrink long amounts (BTC, big fiat) so they stay on one line.
  const fit = Math.min(1, 11.4 / (value.length + suffix.length * 0.6));
  const large = module.size === "large";
  const worth = (a: (typeof accounts)[number]) => a.balance.confirmed + a.balance.pendingIn;
  const funded = accounts.filter((a) => worth(a) > 0).sort((x, y) => worth(y) - worth(x));
  // The biggest few by name; the rest as one line and one grey slice, so
  // the tile stays the same size however many wallets there are.
  const named = funded.slice(0, NAMED);
  // Empty wallets were never listed here, and don't count as "more".
  const rest = funded.slice(NAMED);
  const restWorth = rest.reduce((s, a) => s + worth(a), 0);
  const small = (sats: number) => amountParts(sats, unit === "fiat" ? "fiat" : "sats", price, currency).value;

  return (
    <>
      <div className="tile-title">Total balance</div>
      <div className="balance-line">
      <button
        className="balance-amount num"
        style={{ ["--fit" as string]: fit }}
        onClick={cycleUnit}
        aria-label={`Total balance ${value} ${suffix}. Tap to change unit.`}
      >
        {value}
        {suffix && <span className="balance-unit">{suffix}</span>}
      </button>
        <PendingClock sats={incoming} size={18} />
      </div>
      <div className="balance-sub num">{loaded ? balanceText(unit === "fiat" ? `${formatSats(total)} sats` : formatFiat(total, price, currency)) : "\u00a0"}</div>
      {withHome && (
        <div className="balance-with-home">
          <Icon name="plus" size={13} stroke={2.6} />
          Includes home screen balances
        </div>
      )}

      {/* Colour bar on every size; the named breakdown when there's room. */}
      <div className="split" role="img" aria-label="Where your balance sits, by wallet" style={large ? undefined : { margin: "14px 0 0" }}>
        {named.map((a) => (
          <span key={a.id} title={a.name} style={{ flexGrow: worth(a), background: accountColor(a) }} />
        ))}
        {restWorth > 0 && <span title="Other wallets" style={{ flexGrow: restWorth, background: "var(--label-3)" }} />}
        {home > 0 && <span title="Home screen" style={{ flexGrow: home, background: "var(--accent)" }} />}
      </div>
      {large && (
        <>
          <ul className="split-legend">
            {named.map((a) => (
              <li key={a.id}>
                <span className="dot" style={{ background: accountColor(a) }} />
                <button className="name" style={{ textAlign: "left" }} onClick={() => open({ name: "account", id: a.id })}>
                  {a.name}
                </button>
                <span className="amt num">{small(held(a))}</span>
              </li>
            ))}
            {home > 0 && (
              <li>
                <span className="dot" style={{ background: "var(--accent)" }} />
                <span className="name">Home screen</span>
                <span className="amt num">{small(home)}</span>
              </li>
            )}
          </ul>
          {rest.length > 0 && (
            <button className="split-more" onClick={() => open({ name: "accounts" })}>
              <span className="dot" style={{ background: "var(--label-3)" }} />
              <span className="grow">
                {rest.length} more {rest.length === 1 ? "wallet" : "wallets"}
              </span>
              <span className="num">{small(rest.reduce((s, a) => s + held(a), 0))}</span>
              <Icon name="chevron" size={15} />
            </button>
          )}
        </>
      )}
      {privateOpen && module.size !== "small" && (
        <button
          className="balance-home-switch"
          role="switch"
          aria-checked={withHome}
          aria-label="Include home screen balances in this total"
          onClick={() => void setModuleConfig(module.id, { withHome: !withHome })}
        >
          <span>Include home screen</span>
          <span className={`toggle${withHome ? " on" : ""}`} aria-hidden>
            <span />
          </span>
        </button>
      )}
    </>
  );
}
