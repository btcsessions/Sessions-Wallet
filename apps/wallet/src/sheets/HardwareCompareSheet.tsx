import { useState } from "react";
import { Icon } from "../components/Icon";
import { Sheet } from "../components/ui";
import { COMPARE, FILTERS, SEEDSIGNER_SITE, SESSIONS_SIGNER_SOURCE, type CompareDef, type CompareFilter } from "../hw/compare";
import { DEVICES } from "../hw/devices";
import { useWallet } from "../state/store";

/** Opens a site in the phone's browser. If it can't, says so and names the site, so the person can go there themselves. */
async function openExternal(url: string) {
  try {
    if ("__TAURI_INTERNALS__" in window) {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
    } else {
      window.open(url, "_blank", "noopener");
    }
  } catch {
    useWallet.getState().notify("error", `Couldn't open your browser. Go to ${new URL(url).hostname.replace(/^www\./, "")} to get one.`);
  }
}

const nameOf = (d: CompareDef) => DEVICES.find((x) => x.id === d.id)?.name ?? d.alt;

function Photo({ d, size }: { d: CompareDef; size: "card" | "row" | "hero" }) {
  return (
    <span className={`hwc-photo ${size}${d.wide ? " wide" : ""}`}>
      <img src={d.photo} alt={size === "hero" ? d.alt : ""} loading="lazy" />
    </span>
  );
}

const Yes = () => (
  <span className="hwc-yes" role="img" aria-label="Yes">
    <Icon name="check" size={18} stroke={2.6} />
  </span>
);
const No = () => (
  <span className="hwc-no" role="img" aria-label="No">
    <Icon name="minus" size={18} stroke={2.4} />
  </span>
);

/**
 * Every hardware wallet this app supports, compared: a list, a side-by-side
 * table, and a page for each. Reached from Add a hardware wallet and from the
 * prompts that suggest getting one.
 */
export function HardwareCompareSheet({ device, from, thenSecure }: { device?: string; from?: "add"; thenSecure?: string }) {
  const { open, close } = useWallet();
  const [view, setView] = useState<"list" | "table" | string>(device ?? "list");
  const [came, setCame] = useState<"list" | "table">("list");
  const [filter, setFilter] = useState<CompareFilter>("all");
  const add = (id?: string) => open({ name: "add-account", kind: "hardware", device: id, thenSecure });
  const leave = () => (from === "add" ? add() : close());
  const backTo = (to: "list" | "table") => (
    <button className="text-button" onClick={() => setView(to)}>
      Back
    </button>
  );
  const show = (id: string, via: "list" | "table") => {
    setCame(via);
    setView(id);
  };

  if (view === "table") {
    return (
      <Sheet title="Side by side" left={backTo("list")} right={<span />}>
        <p className="hwc-lede">How each one works with this wallet.</p>
        <div className="hwc-table" role="table" aria-label="Hardware wallets side by side">
          <div className="hwc-tr head" role="row">
            <span role="columnheader" />
            {["Price", "QR, air-gapped", "Bluetooth", "USB", "Inheritance vault"].map((h) => (
              <span key={h} role="columnheader" className="hwc-th">
                <span>{h}</span>
              </span>
            ))}
          </div>
          {COMPARE.map((d) => (
            <button key={d.id} className="hwc-tr" role="row" onClick={() => show(d.id, "table")}>
              <span className="hwc-td-name" role="rowheader">
                <Photo d={d} size="row" />
                <b>{nameOf(d)}</b>
              </span>
              <span className="hwc-band" role="cell">
                {d.band}
              </span>
              {[d.airGapped, d.bluetooth, d.usb, d.inheritance].map((v, i) => (
                <span key={i} role="cell">
                  {v ? <Yes /> : <No />}
                </span>
              ))}
            </button>
          ))}
        </div>
        <p className="hwc-foot-note">$ under $100 · $$ $100 to $200 · $$$ over $200. Tap a row for the details.</p>
      </Sheet>
    );
  }

  const d = COMPARE.find((x) => x.id === view);
  if (d) {
    const name = nameOf(d);
    return (
      <Sheet title={name} left={device && view === device && !from ? undefined : backTo(came)} right={<span />}>
        <div className="gv hwc-page">
          <div className="hwc-hero">
            <Photo d={d} size="hero" />
          </div>
          <p className="hwc-tagline">{d.tagline}</p>
          {d.experimental && (
            <p className="notice danger hwc-experimental">
              <strong>For experimenting only, for now.</strong> It is brand new and has not had a security audit.
            </p>
          )}
          <div className="hwc-facts">
            {[
              ["Price", d.price],
              ["Connects by", d.connects],
              ["Air-gapped", d.airGapped ? "Yes" : "No"],
            ].map(([k, v]) => (
              <div key={k} className="hwc-fact">
                <span>{k}</span>
                <b>{v}</b>
              </div>
            ))}
          </div>
          <div className="hwc-card good">
            <h3>Why pick it</h3>
            <ul>
              {d.why.map((t) => (
                <li key={t}>
                  <Icon name="check" size={18} stroke={2.4} />
                  <span>{t}</span>
                </li>
              ))}
            </ul>
          </div>
          <div className="hwc-card heed">
            <h3>Worth knowing</h3>
            <ul>
              {d.worth.map((t) => (
                <li key={t}>
                  <Icon name="info" size={18} />
                  <span>{t}</span>
                </li>
              ))}
            </ul>
          </div>
          <div className="hwc-card">
            <h3>In Sessions Wallet</h3>
            <div className="hwc-support">
              {(
                [
                  ["Your own wallet", true],
                  ["Shared vault", true],
                  ["Inheritance vault", d.inheritance],
                ] as const
              ).map(([k, v]) => (
                <div key={k}>
                  {v ? <Yes /> : <No />}
                  <span>{k}</span>
                </div>
              ))}
            </div>
          </div>
          {!d.buy && (
            <div className="hwc-card">
              <h3>How to get one</h3>
              <p className="hwc-how">It runs on the same hardware as a SeedSigner. Get a SeedSigner, then load the Sessions Signer software onto it.</p>
              <div className="group hwc-links">
                <button className="cell" onClick={() => void openExternal(SEEDSIGNER_SITE)}>
                  <span className="grow">
                    Get a SeedSigner
                    <small>seedsigner.com</small>
                  </span>
                  <Icon name="external" size={16} />
                </button>
                <button className="cell" onClick={() => void openExternal(SESSIONS_SIGNER_SOURCE)}>
                  <span className="grow">
                    Sessions Signer software
                    <small>On GitHub</small>
                  </span>
                  <Icon name="external" size={16} />
                </button>
              </div>
            </div>
          )}
          <div className="gv-fill" />
          <div className="gv-foot">
            {d.buy && (
              <button className="btn primary block" onClick={() => void openExternal(d.buy!)}>
                Get one <Icon name="external" size={17} />
              </button>
            )}
            <button className={`btn block${d.buy ? "" : " primary"}`} onClick={() => add(d.id)}>
              I have one: add it
            </button>
            {d.buy && <p className="gv-foot-note">Opens {new URL(d.buy).hostname.replace(/^www\./, "")} in your browser.</p>}
          </div>
        </div>
      </Sheet>
    );
  }

  const keep = FILTERS.find((f) => f.id === filter)!.keep;
  const shown = COMPARE.filter(keep);
  return (
    <Sheet
      title="Hardware wallets"
      left={
        <button className="text-button" onClick={leave}>
          {from === "add" ? "Back" : "Close"}
        </button>
      }
      right={<span />}
    >
      <div className="gv">
        <p className="hwc-lede">Every device that works with this wallet.</p>
        <div className="chips hwc-chips" role="group" aria-label="Show">
          {FILTERS.map((f) => (
            <button key={f.id} className="chip" aria-pressed={filter === f.id} onClick={() => setFilter(f.id)}>
              {f.label}
            </button>
          ))}
        </div>
        <div className="hwc-list">
          {shown.map((x) => (
            <button key={x.id} className="hwc-item" onClick={() => show(x.id, "list")}>
              <Photo d={x} size="card" />
              <span className="hwc-item-text">
                <b>{nameOf(x)}</b>
                <span>{x.tagline}</span>
                <span className="hwc-tags">
                  <i className={x.experimental ? "warn" : undefined}>{x.experimental ? "Experimental" : x.price}</i>
                  <i>{x.tag}</i>
                </span>
              </span>
              <Icon name="chevron" size={18} />
            </button>
          ))}
        </div>
        <div className="gv-fill" />
        <div className="gv-foot">
          <button className="btn block" onClick={() => setView("table")}>
            <Icon name="list" size={18} /> See them side by side
          </button>
        </div>
      </div>
    </Sheet>
  );
}

/** The way in from a screen that suggests a hardware wallet. */
export function CompareRow({ from, thenSecure }: { from?: "add"; thenSecure?: string }) {
  const open = useWallet((s) => s.open);
  return (
    <button className="hwc-entry" onClick={() => open({ name: "hw-compare", from, thenSecure })}>
      <span className="hwc-entry-icon" aria-hidden>
        <Icon name="list" size={22} />
      </span>
      <span className="grow">
        <b>Don't have one yet?</b>
        <small>Compare them and get one</small>
      </span>
      <Icon name="chevron" size={18} />
    </button>
  );
}
