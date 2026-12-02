// BBQr (Coldcard Q, Sparrow, Nunchuk): a file split over several QR codes.
// Each part is `B$` + encoding (H hex, 2 base32, Z zlib then base32) + file
// type + total parts + this part's index (two base-36 digits each) + data.

const B32 = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/** More parts than any wallet export needs. */
const MAX_PARTS = 1295;

export function isBbqr(text: string): boolean {
  return /^B\$[H2Z][A-Z][0-9A-Z]{4}/.test(text.trim());
}

function base32(s: string): Uint8Array {
  const out = new Uint8Array(Math.floor((s.length * 5) / 8));
  let bits = 0;
  let acc = 0;
  let n = 0;
  for (const c of s.replace(/=+$/, "")) {
    const v = B32.indexOf(c.toUpperCase());
    if (v < 0) throw new Error("That code is damaged. Scan it again.");
    acc = (acc << 5) | v;
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      out[n++] = (acc >> bits) & 0xff;
    }
  }
  return out.subarray(0, n);
}

function hex(s: string): Uint8Array {
  if (s.length % 2 || /[^0-9a-f]/i.test(s)) throw new Error("That code is damaged. Scan it again.");
  return Uint8Array.from(s.match(/../g) ?? [], (b) => parseInt(b, 16));
}

async function inflate(data: Uint8Array): Promise<Uint8Array> {
  if (typeof DecompressionStream === "undefined") throw new Error("This device can't read compressed codes. Export the wallet as plain text instead.");
  const stream = new Blob([data as BlobPart]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Collects the parts of a BBQr code, in any order. */
export class BbqrCollector {
  private parts = new Map<number, string>();
  private header: { encoding: string; type: string; total: number } | null = null;

  /** Take one scanned part. Null when it isn't BBQr. */
  receive(text: string): { progress: number; done: boolean } | null {
    const t = text.trim();
    if (!isBbqr(t)) return null;
    const [encoding, type] = [t[2], t[3]];
    const total = parseInt(t.slice(4, 6), 36);
    const index = parseInt(t.slice(6, 8), 36);
    if (!total || total > MAX_PARTS || index >= total) throw new Error("That code is damaged. Scan it again.");
    // A different code came into view: start over with it.
    if (this.header && (this.header.encoding !== encoding || this.header.type !== type || this.header.total !== total)) this.parts.clear();
    this.header = { encoding, type, total };
    this.parts.set(index, t.slice(8));
    return { progress: this.parts.size / total, done: this.parts.size === total };
  }

  /** The file's type letter (U text, J JSON, P PSBT, T transaction…) and its bytes. */
  async result(): Promise<{ type: string; data: Uint8Array }> {
    const h = this.header;
    if (!h || this.parts.size !== h.total) throw new Error("Not every part has been scanned yet");
    const joined = Array.from({ length: h.total }, (_, i) => this.parts.get(i) ?? "");
    // Each part decodes on its own (they're split on whole bytes).
    const chunks = joined.map((p) => (h.encoding === "H" ? hex(p) : base32(p)));
    const bytes = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of chunks) {
      bytes.set(c, at);
      at += c.length;
    }
    return { type: h.type, data: h.encoding === "Z" ? await inflate(bytes) : bytes };
  }
}

/** The text of a scanned BBQr wallet export (text or JSON). */
export function bbqrText(r: { type: string; data: Uint8Array }): string {
  if (r.type !== "U" && r.type !== "J") throw new Error("That code isn't a wallet export. On the device, export the wallet's descriptor.");
  return new TextDecoder().decode(r.data).trim();
}
