import JsBarcode from "jsbarcode";
import { useEffect, useRef, useState } from "react";

/** What a till's scanner can be shown as a Code 128 barcode: plain printable
 * text of a sensible length. Spaces and dashes in a card number are for
 * people; the barcode carries the number without them. */
export function barcodeText(code: string): string | null {
  const text = code.replace(/[\s-]+/g, "");
  return /^[\x21-\x7e]{4,40}$/.test(text) ? text : null;
}

/** A card number as a Code 128 barcode, black on white whatever the theme
 * (scanners need the contrast), with the quiet margin they expect. */
export function Barcode({ value }: { value: string }) {
  const ref = useRef<SVGSVGElement>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const svg = ref.current;
    if (!svg) return;
    try {
      JsBarcode(svg, value, { format: "CODE128", displayValue: false, width: 2, height: 96, margin: 24, background: "#ffffff", lineColor: "#000000" });
      // Drawn at a fixed size; let it fill the width it's given.
      const w = Number(svg.getAttribute("width")?.replace("px", ""));
      const h = Number(svg.getAttribute("height")?.replace("px", ""));
      if (w && h) {
        svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
        svg.removeAttribute("width");
        svg.removeAttribute("height");
        svg.style.removeProperty("width");
        svg.style.removeProperty("height");
      }
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, [value]);
  if (failed) return <p className="group-note">This number can't be drawn as a barcode.</p>;
  return (
    <div className="gift-barcode">
      <svg ref={ref} role="img" aria-label="Barcode of the card's code" shapeRendering="crispEdges" preserveAspectRatio="xMidYMid meet" />
    </div>
  );
}
