import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import { useGroups } from "../state/groups";
import { useWallet } from "../state/store";

/**
 * Group vaults still being set up, as cards on the home screen from the moment they're made or joined.
 * They aren't stored in the layout: each turns into the vault's own card when it's finished.
 */
export function GroupSetupTiles({ editing = false }: { editing?: boolean }) {
  const setups = useGroups((s) => s.summary.setups);
  const open = useWallet((s) => s.open);
  return (
    <>
      {setups.map((g) => {
        const gone = g.stage === "abandoned";
        const keys = g.stage === "keys" || gone;
        const mine = !gone && (g.needsMe || (g.creator && !keys));
        return (
          // While the home screen is being edited the card stays in view,
          // dimmed: it can't be moved or resized until the vault is finished.
          <div
            className={`tile${editing ? " setup-waiting" : ""}`}
            data-size="small"
            key={g.groupId}
            aria-disabled={editing || undefined}
            // The whole card opens the vault, not only its button (which handles its own tap).
            onClick={(e) => {
              if (editing || (e.target as HTMLElement).closest("button")) return;
              open({ name: "group", groupId: g.groupId });
            }}
          >
            <TileArt tint="var(--rail-vault)">
              <span className="art-glyph">
                <Icon name="groupVault" size={112} stroke={1} />
              </span>
            </TileArt>
            <div className="tile-title" style={{ ["--tint" as string]: "var(--rail-vault)" }}>
              <Icon name="groupVault" size={16} />
              {g.name}
            </div>
            <div className="balance-line">
              <button style={{ textAlign: "left" }} data-tile-open disabled={editing} onClick={() => open({ name: "group", groupId: g.groupId })} aria-label={`${g.name}: ${keys ? `${g.keysIn} of ${g.total} keys added` : `${g.people} of ${g.total} people in`}. ${gone ? "Can't be finished" : mine ? "Finish setup" : "Being set up"}`}>
                <div className="big-stat num fit" style={{ ["--len" as string]: 6 }}>
                  {keys ? g.keysIn : g.people} of {g.total}
                </div>
              </button>
            </div>
            <div className="tile-foot" style={{ marginTop: 4 }}>
              {keys ? "keys added" : "people in"}
            </div>
            <span className={`gv-tag gv-tile-badge${gone ? " alert" : mine && !editing ? " accent" : ""}`}>{gone ? "Can't be finished" : editing ? "Finishing set-up" : mine ? "Finish setup" : "Setting up"}</span>
          </div>
        );
      })}
    </>
  );
}
