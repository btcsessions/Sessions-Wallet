import { DndContext, KeyboardSensor, MouseSensor, TouchSensor, closestCenter, useSensor, useSensors, type DragEndEvent } from "@dnd-kit/core";
import { SortableContext, arrayMove, rectSortingStrategy, sortableKeyboardCoordinates } from "@dnd-kit/sortable";
import { Icon } from "./components/Icon";
import { Tile, type TileDef } from "./Home";
import { BitcoinWellModule } from "./modules/BitcoinWellModule";
import { HodlHodlModule } from "./modules/HodlHodlModule";
import { useWallet } from "./state/store";
import { TRADE_MODULES, useTrade } from "./state/trade";

const COMPONENTS: Record<string, TileDef["component"]> = { bitcoinwell: BitcoinWellModule, hodlhodl: HodlHodlModule };

function tileDef(id: string): TileDef | undefined {
  const m = TRADE_MODULES.find((x) => x.id === id);
  return m && COMPONENTS[id] ? { name: m.name, sizes: m.sizes, component: COMPONENTS[id] } : undefined;
}

/** The Buy/Sell screen: ways between dollars and bitcoin, as tiles like the home screen's. */
export function Trade() {
  const { open, editing, setEditing } = useWallet();
  const { layout, addModule, removeModule, resizeModule, reorder } = useTrade();
  const sheetOpen = useWallet((s) => s.sheet !== null);
  // The same drag rules as the home screen.
  const sensors = useSensors(
    useSensor(MouseSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, { activationConstraint: { delay: 220, tolerance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  const ids = layout.map((m) => m.id);
  const missing = TRADE_MODULES.filter((m) => !ids.includes(m.id));
  const onDragEnd = (e: DragEndEvent) => {
    if (!e.over || e.active.id === e.over.id) return;
    reorder(arrayMove(ids, ids.indexOf(String(e.active.id)), ids.indexOf(String(e.over.id))));
  };

  return (
    <main className={`app ${editing ? "editing" : ""} ${sheetOpen ? "sheet-open" : ""}`}>
      <div className="topbar">
        <button className="icon-button" aria-label="Settings" onClick={() => open({ name: "settings" })}>
          <Icon name="gear" size={22} stroke={1.8} />
        </button>
        <div className="topbar-actions">
          <button className={`text-button ${editing ? "strong" : ""}`} onClick={() => setEditing(!editing)}>
            {editing ? "Done" : "Edit"}
          </button>
        </div>
      </div>
      <h1 className="large-title">Buy &amp; Sell</h1>

      <DndContext sensors={sensors} collisionDetection={closestCenter} onDragStart={() => navigator.vibrate?.(8)} onDragEnd={onDragEnd}>
        <SortableContext items={ids} strategy={rectSortingStrategy}>
          <div className="grid">
            {layout.map((m) => (
              <Tile key={m.id} module={m} editing={editing} def={tileDef(m.id)} onRemove={removeModule} onResize={(id) => resizeModule(id)} />
            ))}
            {editing &&
              missing.map((m) => (
                <button key={m.id} className="add-tile" onClick={() => addModule(m.id)}>
                  <Icon name="plus" size={22} />
                  Add {m.name}
                </button>
              ))}
          </div>
        </SortableContext>
      </DndContext>
      {!editing && layout.length === 0 && (
        <p className="subtitle" style={{ margin: "22px 0 0", textAlign: "center" }}>
          Nothing here. {useWallet.getState().desktop ? "Click" : "Tap"} Edit to add a module back.
        </p>
      )}
    </main>
  );
}
