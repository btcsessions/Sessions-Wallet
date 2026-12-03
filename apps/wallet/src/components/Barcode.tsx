import { useEffect, useState } from "react";
import { drawBars, type Bars } from "../barcode";

/** A barcode, black on white whatever the theme (scanners need the
 * contrast), as wide as it's given room for. */
export function Barcode({ bars }: { bars: Bars }) {
  const [svg, setSvg] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let alive = true;
    setSvg(null);
    setFailed(false);
    drawBars(bars)
      .then((markup) => alive && setSvg(markup))
      .catch(() => alive && setFailed(true));
    return () => {
      alive = false;
    };
  }, [bars.kind, bars.text]);
  if (failed) return <p className="group-note">This can't be drawn as a barcode.</p>;
  return (
    <div
      className={`gift-barcode ${["qrcode", "datamatrix", "azteccode"].includes(bars.kind) ? "square" : ""}`}
      role="img"
      aria-label="The card's barcode"
      // Markup made on this device by the barcode library from the card's own text.
      dangerouslySetInnerHTML={svg ? { __html: svg } : undefined}
    />
  );
}
