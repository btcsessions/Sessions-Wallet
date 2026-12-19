// The shared clock helper: times are printed by the device's own offset
// when it differs from the web view's. Run with: node --experimental-strip-types scripts/check-clock.mjs
import assert from "node:assert/strict";
import { clockShiftMinutes, local, setDeviceOffset } from "../src/clock.ts";

// The web view believes it is at UTC-5 (America/Winnipeg in summer time);
// the phone's clock is at UTC-6. Every printed time moves back an hour.
process.env.TZ = "Etc/GMT+5";
const at = new Date(Date.UTC(2026, 11, 19, 6, 52)); // 06:52 UTC
assert.equal(at.getHours(), 1); // the web view alone: 1:52, an hour late
setDeviceOffset(-360, at);
assert.equal(clockShiftMinutes(), -60);
assert.equal(local(at).getHours(), 0); // 12:52 a.m., as the phone's clock has it
assert.equal(local(at).getMinutes(), 52);
// The day follows too, either side of midnight.
assert.equal(local(new Date(Date.UTC(2026, 11, 19, 5, 30))).getDate(), 18);

// Agreeing clocks, or a system that can't be asked: nothing changes.
setDeviceOffset(-300, at);
assert.equal(clockShiftMinutes(), 0);
assert.equal(local(at), at);
setDeviceOffset(null, at);
assert.equal(local(at), at);
// Nonsense is ignored.
setDeviceOffset(99_999, at);
assert.equal(clockShiftMinutes(), 0);
setDeviceOffset(Number.NaN, at);
assert.equal(clockShiftMinutes(), 0);
console.log("clock helper ok");
