import assert from "node:assert/strict";
import { cleanAmount, toSats, fromSats, nextUnit, unitDigits } from "../src/amount.ts";
// sats
assert.equal(cleanAmount("12,345 sats", "sats"), "12345");
assert.equal(toSats("12,345", "sats", null), 12345);
assert.equal(toSats("", "sats", null), null);
assert.equal(toSats("007", "sats", null), 7);
// btc
assert.equal(cleanAmount("0.123456789", "btc"), "0.12345678");
assert.equal(toSats("0.001", "btc", null), 100000);
assert.equal(toSats(".5", "btc", null), 50000000);
assert.equal(toSats("1", "btc", null), 100000000);
assert.equal(fromSats(100000, "btc", null), "0.001");
assert.equal(fromSats(100000000, "btc", null), "1");
assert.equal(toSats("99999999", "btc", null), 21e14);
// fiat: 1 BTC = 135,780 CAD → $25 = 18,412 sats
assert.equal(toSats("25.00", "CAD", 135780), 18412);
assert.equal(toSats("25,5", "CAD", 135780), Math.round((25.5 / 135780) * 1e8));
assert.equal(cleanAmount("25.999", "CAD"), "25.99");
assert.equal(toSats("25", "CAD", null), null);
assert.equal(toSats("0.", "CAD", 135780), null);
assert.equal(fromSats(18412, "CAD", 135780), "25.00");
assert.equal(unitDigits("JPY"), 0);
assert.equal(cleanAmount("1500.7", "JPY"), "15007");
assert.equal(fromSats(100000, "JPY", 15000000), "15000");
// a round trip never drifts by more than a sat's worth
for (const s of [1, 999, 18412, 2100000, 123456789]) assert.equal(toSats(fromSats(s, "btc", null), "btc", null), s);
// cycling
const prices = { CAD: 135780, USD: 97000, EUR: null };
assert.equal(nextUnit("sats", ["CAD", "USD", "EUR"], prices), "btc");
assert.equal(nextUnit("btc", ["CAD", "USD", "EUR"], prices), "CAD");
assert.equal(nextUnit("CAD", ["CAD", "USD", "EUR"], prices), "USD");
assert.equal(nextUnit("USD", ["CAD", "USD", "EUR"], prices), "sats");
assert.equal(nextUnit("btc", [], {}), "sats");
assert.equal(nextUnit("GBP", ["CAD"], prices), "sats");
console.log("amount helpers ok");
