// Run after every build (`npm run build`): the built stylesheet must carry
// `backdrop-filter` both plain (Chromium: Android, Windows) and with the
// -webkit- prefix (WebKit: macOS, iOS, Linux), once for each blur in
// src/styles/app.css.
//
// Until 0.1.77 app.css wrote the plain rule and then the prefixed one, and
// the minifier kept only the last: no blur behind the tab bar or the top
// bar on Android. app.css now writes the plain rule alone, and the build
// (vite.config.ts `cssTarget`) adds the prefixed one.
import { readdirSync, readFileSync } from "node:fs";

const src = readFileSync(new URL("../src/styles/app.css", import.meta.url), "utf8");
if (/-webkit-backdrop-filter/.test(src)) {
  console.error("check-css: app.css must not write -webkit-backdrop-filter itself (the build adds it; written by hand, the plain rule is dropped).");
  process.exit(1);
}
const wanted = (src.match(/^\s*backdrop-filter:/gm) ?? []).length;
const dir = new URL("../dist/assets/", import.meta.url);
const built = readdirSync(dir)
  .filter((f) => f.endsWith(".css"))
  .map((f) => readFileSync(new URL(f, dir), "utf8"))
  .join("\n");
const plain = (built.match(/(?<![-\w])backdrop-filter:/g) ?? []).length;
const prefixed = (built.match(/-webkit-backdrop-filter:/g) ?? []).length;
if (plain < wanted || prefixed < wanted) {
  console.error(`check-css: app.css has ${wanted} backdrop-filter rules; the build has ${plain} plain and ${prefixed} -webkit- ones. Both must be there for every rule.`);
  process.exit(1);
}
console.log(`check-css: ${wanted} backdrop-filter rules, plain and -webkit- in the build.`);
