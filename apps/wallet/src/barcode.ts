/**
 * Reading a barcode out of a picture, and drawing one. Both happen on this
 * device: the picture goes nowhere. The drawing library is large, so it
 * loads only when a barcode is actually shown.
 */

import { api } from "./api";

/** A barcode as what it is and what it says. `kind` is the name it is drawn by. */
export interface Bars {
  kind: string;
  text: string;
}

/** What each kind is called on screen. */
export const KIND_NAMES: Record<string, string> = {
  code128: "Code 128",
  code39: "Code 39",
  code93: "Code 93",
  ean13: "EAN-13",
  ean8: "EAN-8",
  upca: "UPC-A",
  upce: "UPC-E",
  interleaved2of5: "ITF",
  qrcode: "QR code",
  pdf417: "PDF417",
  datamatrix: "Data Matrix",
  azteccode: "Aztec",
};

const SQUARE = new Set(["qrcode", "datamatrix", "azteccode"]);

/** Draw a barcode as SVG markup, black on white. Throws if the text can't be that kind of barcode. */
export async function drawBars(bars: Bars): Promise<string> {
  if (!(bars.kind in KIND_NAMES)) throw new Error("unknown kind");
  const bwip = await import("bwip-js/browser");
  const square = SQUARE.has(bars.kind);
  return bwip.toSVG({
    bcid: bars.kind,
    text: bars.text,
    scale: 2,
    ...(square ? {} : bars.kind === "pdf417" ? { columns: 6 } : { height: 16 }),
    includetext: false,
    // The quiet margin scanners expect.
    paddingwidth: square ? 4 : 16,
    paddingheight: square ? 4 : 5,
    backgroundcolor: "FFFFFF",
    barcolor: "000000",
  });
}

/** A card's code as it would go into a plain Code 128 barcode: the code
 * without the spaces and dashes that are there for people. */
export function barsFromCode(code: string): Bars | null {
  const text = code.replace(/[\s-]+/g, "");
  return /^[\x21-\x7e]{4,40}$/.test(text) ? { kind: "code128", text } : null;
}

/** Find the barcode in a picture (a screenshot of a shop's page, a photo of
 * a card). `null`: none could be read. The picture is turned into plain
 * brightness values here and read by the app itself. */
export async function readBars(file: Blob): Promise<Bars | null> {
  const picture = await createImageBitmap(file);
  try {
    // Big enough to keep thin bars apart, small enough to be quick.
    const scale = Math.min(1, 2000 / Math.max(picture.width, picture.height));
    const w = Math.max(1, Math.round(picture.width * scale));
    const h = Math.max(1, Math.round(picture.height * scale));
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return null;
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, w, h);
    ctx.drawImage(picture, 0, 0, w, h);
    const px = ctx.getImageData(0, 0, w, h).data;
    const grey = new Uint8Array(w * h);
    for (let i = 0, j = 0; j < grey.length; i += 4, j++) grey[j] = (px[i] * 306 + px[i + 1] * 601 + px[i + 2] * 117) >> 10;
    // Base64 in pieces: one call can't take a few million arguments.
    let binary = "";
    for (let i = 0; i < grey.length; i += 0x8000) binary += String.fromCharCode(...grey.subarray(i, i + 0x8000));
    return await (await api()).cardReadBarcode(w, h, btoa(binary));
  } finally {
    picture.close();
  }
}
