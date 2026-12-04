import { useEffect, useState } from "react";
import { api } from "../api";
import type { FeeRates } from "../api/types";
import { Icon } from "../components/Icon";
import { TileArt } from "../components/TileArt";
import type { ModuleProps } from "./catalog";

/** Typical single-input, two-output P2WPKH payment. */
const TYPICAL_VBYTES = 141;

export function FeesModule({ module }: ModuleProps) {
  const [fees, setFees] = useState<FeeRates | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let alive = true;
    // Goes through the wallet's own chain server, so a user running their
    // own node never leaks fee lookups to a third party.
    api()
      .then((a) => a.feeRates())
      .then((f) => alive && setFees(f))
      .catch(() => alive && setFailed(true));
    return () => {
      alive = false;
    };
  }, []);

  const rows: [string, number][] = fees
    ? [
        ["Next block", fees.fast],
        ["Within an hour", fees.normal],
        ["No rush", fees.slow],
      ]
    : [];

  return (
    <>
      <div className="tile-title" style={{ ["--tint" as string]: "#FF2D55" }}>
        <Icon name="gauge" size={16} />
        Network fees
      </div>
      {fees ? (
        module.size === "small" ? (
          <>
            <TileArt>
              {/* No rush, within an hour (lit), next block: each as tall as its rate. */}
              <span className="art-bars">
                {[fees.slow, fees.normal, fees.fast].map((rate, i) => (
                  <i key={i} className={i === 1 ? "on" : ""} style={{ height: `${Math.max(14, Math.round((rate / Math.max(fees.fast, fees.normal, fees.slow, 1)) * 100))}%` }} />
                ))}
              </span>
            </TileArt>
            <div className="big-stat num">
              {fees.normal}
              <span className="balance-unit">sat/vB</span>
            </div>
            <div className="tile-foot one-line" style={{ marginTop: 6 }}>
              About {(fees.normal * TYPICAL_VBYTES).toLocaleString()} sats
            </div>
          </>
        ) : (
          <div className="fee-bars num">
            {rows.map(([label, rate]) => (
              <div key={label}>
                <span>{label}</span>
                <span>
                  <b>{rate} sat/vB</b> ≈ {(rate * TYPICAL_VBYTES).toLocaleString()} sats
                </span>
              </div>
            ))}
          </div>
        )
      ) : (
        <p className="tile-foot" style={{ marginTop: 0 }}>{failed ? "Couldn't reach your chain server." : "Checking…"}</p>
      )}
    </>
  );
}
