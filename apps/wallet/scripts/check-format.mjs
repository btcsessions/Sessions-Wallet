import assert from "node:assert/strict";
import { compactNumber, shortValue } from "../src/compact.ts";
import { heldBy } from "../src/hold.ts";
// Four digits at most, cut and never rounded up.
assert.equal(compactNumber(1_459_140_000), "1.459B");
assert.equal(compactNumber(1_000_000), "1M");
assert.equal(compactNumber(1_240_000), "1.24M");
assert.equal(compactNumber(1_005_000), "1.005M");
assert.equal(compactNumber(1_999_999), "1.999M");
assert.equal(compactNumber(25_000_000), "25M");
assert.equal(compactNumber(25_990_000), "25.99M");
assert.equal(compactNumber(125_560_000), "125.5M");
assert.equal(compactNumber(999_999_999), "999.9M");
// Small tiles: under a million sats reads in full.
assert.equal(shortValue(999_999, "sats", null, "CAD"), null);
assert.deepEqual(shortValue(1_240_000, "sats", null, "CAD"), { value: "1.24M", suffix: "sats" });
assert.deepEqual(shortValue(1_459_140_000, "sats", null, "CAD"), { value: "1.459B", suffix: "sats" });
// BTC: under one bitcoin in full, above it four decimals, cut.
assert.equal(shortValue(4_250_000, "btc", null, "CAD"), null);
assert.deepEqual(shortValue(1_459_140_000, "btc", null, "CAD"), { value: "14.5914", suffix: "BTC" });
assert.deepEqual(shortValue(100_000_000, "btc", null, "CAD"), { value: "1", suffix: "BTC" });
// Money: under a million in full, above it shortened with the currency's sign.
assert.equal(shortValue(100_000_000, "fiat", 135_780, "CAD"), null);
const big = shortValue(1_459_140_000, "fiat", 135_780, "CAD").value;
assert.ok(/1\.981M/.test(big) && /\$/.test(big), big);
assert.equal(shortValue(1_459_140_000, "fiat", null, "CAD"), null);
console.log("format helpers ok");

// RoboSats: a bond is held, then let go. The history must not call that "failed".
{
  const holds = [{ sats: 4269, from: 1000, until: 9000, kind: "bond", open: false }];
  const pay = (over) => ({ direction: "outgoing", method: "bolt11", status: "failed", amountSat: 4269, timestamp: 1200, ...over });
  assert.equal(heldBy(pay({}), holds)?.kind, "bond");
  assert.equal(heldBy(pay({ status: "pending" }), holds)?.kind, "bond");
  // Really sent (a lost bond): not a hold, it reads as sent.
  assert.equal(heldBy(pay({ status: "complete" }), holds), null);
  // Another amount, another time, another kind of payment: an ordinary failure stays "Failed".
  assert.equal(heldBy(pay({ amountSat: 4270 }), holds), null);
  assert.equal(heldBy(pay({ timestamp: 9001 }), holds), null);
  assert.equal(heldBy(pay({ timestamp: 999 }), holds), null);
  assert.equal(heldBy(pay({ direction: "incoming" }), holds), null);
  assert.equal(heldBy(pay({ method: "bitcoinAddress" }), holds), null);
  assert.equal(heldBy(pay({}), []), null);
}
