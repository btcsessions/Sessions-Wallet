import { DndContext, DragOverlay, KeyboardSensor, MouseSensor, TouchSensor, useSensor, useSensors } from "@dnd-kit/core";
import { createPortal } from "react-dom";
import { noShift, tileCollisions, useLiveSort } from "./liveSort";
import { SortableContext, sortableKeyboardCoordinates } from "@dnd-kit/sortable";
import { Icon } from "./components/Icon";
import { Tile, type TileDef } from "./Home";
import { BitcoinWellModule } from "./modules/BitcoinWellModule";
import { HodlHodlModule } from "./modules/HodlHodlModule";
import { RoboSatsModule } from "./modules/RoboSatsModule";
import { useWallet } from "./state/store";
import { TRADE_MODULES, useTrade } from "./state/trade";

const COMPONENTS: Record<string, TileDef["component"]> = { bitcoinwell: BitcoinWellModule, hodlhodl: HodlHodlModule, robosats: RoboSatsModule };

function tileDef(id: string): TileDef | undefined {
  const m = TRADE_MODULES.find((x) => x.id === id);
  return m && COMPONENTS[id] ? { name: m.name, sizes: m.sizes, component: COMPONENTS[id] } : undefined;
}

/** The Buy/Sell screen: ways between dollars and bitcoin, as tiles like the home screen's. */
export function Trade() {
  const { open, editing, setEditing } = useWallet();
  const { layout, removeModule, resizeModule, reorder } = useTrade();
  const sheetOpen = useWallet((s) => s.sheet !== null);
  // The same drag rules as the home screen.
  const sensors = useSensors(
    useSensor(MouseSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, { activationConstraint: { delay: 220, tolerance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  // The same live reordering as the home screen: saved only on the drop.
  const sort = useLiveSort(layout.map((m) => m.id), (order) => reorder(order));
  const ids = sort.order;
  const tiles = ids.flatMap((id) => layout.find((m) => m.id === id) ?? []);

  return (
    <main className={`app ${editing ? "editing" : ""} ${sheetOpen ? "sheet-open" : ""}`}>
      <div className="topbar">
        {editing ? (
          <button className="icon-button filled" aria-label="Add a module" onClick={() => open({ name: "gallery", screen: "trade" })}>
            <Icon name="plus" size={18} stroke={2.5} />
          </button>
        ) : (
          <button className="icon-button" aria-label="Settings" onClick={() => open({ name: "settings" })}>
            <Icon name="gear" size={22} stroke={1.8} />
          </button>
        )}
        <div className="topbar-actions">
          <button className={`text-button ${editing ? "strong" : ""}`} onClick={() => setEditing(!editing)}>
            {editing ? "Done" : "Edit"}
          </button>
        </div>
      </div>
      <h1 className="large-title">Buy &amp; Sell</h1>

      <DndContext sensors={sensors} collisionDetection={tileCollisions} {...sort.handlers}>
        <SortableContext items={ids} strategy={noShift}>
          <div className="grid">
            {tiles.map((m) => (
              <Tile key={m.id} module={m} editing={editing} def={tileDef(m.id)} onRemove={removeModule} onResize={(id) => resizeModule(id)} />
            ))}
            {editing && (
              <button className="add-tile" onClick={() => open({ name: "gallery", screen: "trade" })}>
                <Icon name="plus" size={22} />
                Add a module
              </button>
            )}
          </div>
        </SortableContext>
        {/* Drawn at the top of the document: the tab pages slide with a transform, which would pin it to the page, not the screen. */}
        {createPortal(<div className="editing drag-copy"><DragOverlay dropAnimation={null}>
          {(() => {
            const m = sort.active ? layout.find((x) => x.id === sort.active) : undefined;
            return m ? <Tile overlay module={m} editing def={tileDef(m.id)} onRemove={removeModule} onResize={(id) => resizeModule(id)} /> : null;
          })()}
        </DragOverlay></div>, document.body)}
      </DndContext>
      {!editing && layout.length === 0 && (
        <p className="subtitle" style={{ margin: "22px 0 0", textAlign: "center" }}>
          Nothing here. {useWallet.getState().desktop ? "Click" : "Tap"} Edit to add a module.
        </p>
      )}
    </main>
  );
}
