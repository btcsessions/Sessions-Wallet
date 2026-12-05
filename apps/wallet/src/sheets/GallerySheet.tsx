import { Icon } from "../components/Icon";
import { Sheet } from "../components/ui";
import { CATALOG, SECTIONS, moduleType } from "../modules/catalog";
import { useWallet } from "../state/store";
import { useSpend } from "../state/spend";
import { useTrade } from "../state/trade";
import { useEcashOff } from "../state/ecash";
import { ModeSwitch } from "../components/ModeSwitch";

const PRIVATE_MODULES = new Set(["balance", "pay-receive", "activity", "hardware", "watch", "move", "price", "fees"]);

export function GallerySheet() {
  const { layout, addModule, open, notify } = useWallet();
  const installed = new Set(layout?.modules.map((m) => moduleType(m.id)));
  const advanced = layout?.advanced ?? false;
  // Private accounts are hardware and watch-only: only what works with them.
  const inPrivate = useWallet((s) => s.privateOpen);
  const spendOn = useSpend((s) => s.enabled);
  const setSpendOn = useSpend((s) => s.setEnabled);
  const tradeOn = useTrade((s) => s.enabled);
  const setTradeOn = useTrade((s) => s.setEnabled);
  const ecashOff = useEcashOff();

  return (
    <Sheet title="Add a module">
      {!inPrivate && (
        <section className="gallery-section">
          <h3>Tabs</h3>
          <p className="lede">Whole screens of their own, next to Wallet.</p>
          <div className="gallery-item">
            <span className="gallery-icon" style={{ background: "#c2477f" }}>
              <Icon name="bag" size={24} />
            </span>
            <div>
              <h4>Spend</h4>
              <p>Buy gift cards with bitcoin and keep them in the wallet.</p>
            </div>
            {spendOn ? (
              <span className="added">Added</span>
            ) : (
              <button
                className="btn small primary"
                aria-label="Add the Spend tab"
                onClick={() => {
                  setSpendOn(true);
                  notify("ok", "Added the Spend tab");
                }}
              >
                Add
              </button>
            )}
          </div>
          <div className="gallery-item">
            <span className="gallery-icon" style={{ background: "#0f9d8a" }}>
              <Icon name="swap" size={24} />
            </span>
            <div>
              <h4>Buy/Sell</h4>
              <p>Buy bitcoin from your bank and sell it back, with Bitcoin Well.</p>
            </div>
            {tradeOn ? (
              <span className="added">Added</span>
            ) : (
              <button
                className="btn small primary"
                aria-label="Add the Buy/Sell tab"
                onClick={() => {
                  setTradeOn(true);
                  notify("ok", "Added the Buy/Sell tab");
                }}
              >
                Add
              </button>
            )}
          </div>
        </section>
      )}
      {SECTIONS.map((section) => {
        const items = Object.values(CATALOG).filter((d) => d.section === section.id && (inPrivate ? PRIVATE_MODULES.has(d.type) : advanced || !d.advanced) && !(d.type === "ecash" && ecashOff));
        if (!items.length) return null;
        return (
          <section className="gallery-section" key={section.id}>
            <h3>{section.title}</h3>
            <p className="lede">{section.lede}</p>
            {items.map((d) => {
              const has = installed.has(d.type);
              const canAdd = !has || d.multiple;
              return (
                <div className="gallery-item" key={d.type}>
                  <span className="gallery-icon" style={{ background: d.tint }}>
                    <Icon name={d.icon} size={24} />
                  </span>
                  <div>
                    <h4>{d.name}</h4>
                    <p>{d.blurb}</p>
                  </div>
                  {canAdd ? (
                    <button
                      className="btn small primary"
                      aria-label={`Add ${d.name}`}
                      onClick={async () => {
                        if (d.setup) {
                          open({ name: "add-account", kind: d.setup });
                          return;
                        }
                        await addModule({ id: d.type, size: d.sizes[0] });
                        notify("ok", `Added ${d.name}`);
                      }}
                    >
                      {d.setup ? "Set up" : "Add"}
                    </button>
                  ) : (
                    <span className="added">Added</span>
                  )}
                </div>
              );
            })}
          </section>
        );
      })}

      {!inPrivate && (
        <>
          <p className="group-label">More modules in Advanced mode</p>
          <ModeSwitch compact />
        </>
      )}
    </Sheet>
  );
}
