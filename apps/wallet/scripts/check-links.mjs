// Every address the hardware comparison page opens must be on the app's list of
// addresses it may open, or the button does nothing on a phone (as in 0.1.111).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const cap = JSON.parse(readFileSync(new URL("../src-tauri/capabilities/default.json", import.meta.url), "utf8"));
const allow = cap.permissions.find((p) => p.identifier === "opener:allow-open-url").allow.map((a) => a.url);
// The plugin matches the whole address against each pattern; ours all end in one "*".
const allowed = (url) => allow.some((p) => p.endsWith("*") && !p.slice(0, -1).includes("*") && url.startsWith(p.slice(0, -1)));
const src = readFileSync(new URL("../src/hw/compare.ts", import.meta.url), "utf8");
const links = [...src.matchAll(/"(https:\/\/[^"]+)"/g)].map((m) => m[1]);
assert.ok(links.length >= 7, `expected the buy links in hw/compare.ts, found ${links.length}`);
for (const url of links) assert.ok(allowed(url), `${url} is not under opener:allow-open-url in capabilities/default.json`);
// A look-alike host must not pass.
assert.ok(!allowed("https://seedsigner.com.example.org/"));
assert.ok(!allowed("https://seedsigner.com"), "a bare site with no closing slash would be refused by the app");
console.log(`links ok (${links.length})`);
