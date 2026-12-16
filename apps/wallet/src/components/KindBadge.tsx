import type { AccountInfo } from "../api/types";
import { HardwareBadge } from "../hw/devices";
import { Icon } from "./Icon";

/** What kind of wallet a mint account is part of: one mint, or several. */
function mints(n: number | undefined) {
  return n && n > 1 ? `${n} mints` : null;
}

/**
 * The kind of wallet, as a small coloured badge: Lightning, On-chain,
 * Liquid, Hardware, Multisig, Group, Watch-only or Ecash. One look for every
 * wallet tile (the hardware badge came first; the others follow it).
 * `compact` drops the detail after the dot, for small tiles. `group`: the
 * vault is shared with other people (a group vault).
 */
export function KindBadge({ account, compact, group, mintCount }: { account: AccountInfo; compact?: boolean; group?: boolean; mintCount?: number }) {
  const c = account.custody;
  if (c.type === "hardware") return <HardwareBadge device={c.device} compact={compact} />;
  const [icon, label, detail, color] =
    c.type === "hot"
      ? account.rail === "spark"
        ? (["bolt", "Lightning", null, "var(--rail-spark)"] as const)
        : account.rail === "liquid"
          ? (["drop", "Liquid", null, "var(--rail-liquid)"] as const)
          : (["key", "On-chain", null, "var(--rail-onchain)"] as const)
      : c.type === "multisig"
        ? group
          ? (["groupVault", "Group", `${c.total} people`, "var(--green)"] as const)
          : (["vault", "Multisig", `${c.threshold} of ${c.total}`, "var(--rail-vault)"] as const)
        : c.type === "watchOnly"
          ? (["eye", "Watch-only", null, "var(--rail-watch)"] as const)
          : (["coins", "Ecash", mints(mintCount), "var(--rail-ecash)"] as const);
  return (
    <span className="hw-badge kind-badge" style={{ ["--kind" as string]: color }} title={detail ? `${label}: ${detail}` : label}>
      <Icon name={icon} size={13} stroke={2.2} />
      <span>{label}</span>
      {detail && !compact && (
        <>
          <span className="hw-badge-sep" aria-hidden>
            ·
          </span>
          <span>{detail}</span>
        </>
      )}
    </span>
  );
}
