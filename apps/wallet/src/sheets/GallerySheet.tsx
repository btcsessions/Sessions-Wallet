import { Icon } from "../components/Icon";
import { Fragment } from "react";
import { Sheet } from "../components/ui";
import { CATALOG, SECTIONS, moduleType } from "../modules/catalog";
import { useWallet } from "../state/store";
import { SPEND_MODULES, useSpend, type ScreenModule } from "../state/spend";
import { TRADE_MODULES, useTrade } from "../state/trade";
import { useEcashOff } from "../state/ecash";
import { ModeSwitch } from "../components/ModeSwitch";
import { usePos } from "../state/pos";

const PRIVATE_MODULES = new Set(["balance", "pay-receive", "activity", "hardware", "watch", "move", "price", "fees"]);

/** What a tab's own "Add a module" lists. */
const SCREENS = {
  spend: { title: "Spend", lede: "Ways to spend your bitcoin.", modules: SPEND_MODULES },
  trade: { title: "Buy & Sell", lede: "Ways between dollars and bitcoin.", modules: TRADE_MODULES },
};

/** One tab's modules: the same rows as the wallet's, added to that tab. */
function ScreenModules({ title, lede, modules, has, add }: { title: string; lede: string; modules: ScreenModule[]; has: (id: string) => boolean; add: (id: string) => void }) {
  const notify = useWallet((s) => s.notify);
  return (
    <section className="gallery-section">
      <h3>{title}</h3>
      <p className="lede">{lede}</p>
      {modules.map((m) => (
        <div className="gallery-item" key={m.id}>
          <span className="gallery-icon" style={{ background: m.tint }}>
            <Icon name={m.icon} size={24} />
          </span>
          <div>
            <h4>{m.name}</h4>
            <p>{m.blurb}</p>
          </div>
          {has(m.id) ? (
            <span className="added">Added</span>
          ) : (
            <button
              className="btn small primary"
              aria-label={`Add ${m.name}`}
              onClick={() => {
                add(m.id);
                notify("ok", `Added ${m.name}`);
              }}
            >
              Add
            </button>
          )}
        </div>
      ))}
    </section>
  );
}

/** "Add a module": the wallet's modules, or one tab's when opened from that tab. */
export function GallerySheet({ screen }: { screen?: "spend" | "trade" }) {
  const { layout, addModule, open, notify } = useWallet();
  const spendLayout = useSpend((s) => s.layout);
  const addSpend = useSpend((s) => s.addModule);
  const tradeLayout = useTrade((s) => s.layout);
  const addTrade = useTrade((s) => s.addModule);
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
      {screen === "spend" && <ScreenModules {...SCREENS.spend} has={(id) => spendLayout.some((m) => m.id === id)} add={addSpend} />}
      {screen === "trade" && <ScreenModules {...SCREENS.trade} has={(id) => tradeLayout.some((m) => m.id === id)} add={addTrade} />}
      {!screen && SECTIONS.map((section) => {
        const items = Object.values(CATALOG).filter((d) => d.section === section.id && (inPrivate ? PRIVATE_MODULES.has(d.type) : advanced || !d.advanced) && !(d.type === "ecash" && ecashOff));
        if (!items.length) return null;
        return (
          <Fragment key={section.id}>
          <section className="gallery-section">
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
                        // Adding the till's tile turns the point of sale on.
                        if (d.type === "pos" && !usePos.getState().settings.enabled) await usePos.getState().setEnabled(true);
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
          {section.id === "accounts" && !inPrivate && (
            <section className="gallery-section">
              <h3>Inheritance</h3>
              <p className="lede">Someone named you as their heir? Their invite brings you in.</p>
              <div className="gallery-item">
                <span className="gallery-icon" style={{ background: "var(--rail-vault)" }}>
                  <Icon name="gift" size={24} />
                </span>
                <div>
                  <h4>Join an inheritance</h4>
                  <p>Scan the invite on the owner's phone. This phone adds its key and nothing else is needed.</p>
                </div>
                <button className="btn small primary" aria-label="Join an inheritance" onClick={() => open({ name: "group-join", heir: true })}>
                  Join
                </button>
              </div>
            </section>
          )}
          </Fragment>
        );
      })}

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
      {!inPrivate && !screen && (
        <>
          <p className="group-label">More modules in Advanced mode</p>
          <ModeSwitch compact />
        </>
      )}
    </Sheet>
  );
}
