import { test } from "node:test";
import assert from "node:assert/strict";
import proxy from "./keep-edge-net.cjs";
import { phasePlan, networkReport, counterDelta } from "./keep-edge-windows.cjs";

test("ordinary, route-only and cold phases retain their original durations", () => {
  const ordinary = phasePlan({}, 4000);
  assert.deepEqual(ordinary.phases, ["start", "light", "auto", "loss", "recovered"]);
  assert.deepEqual(ordinary.phases.map(ordinary.durationMs), [4000, 4000, 4000, 3000, 3000]);
  assert.equal(ordinary.faultDrainMs, 30000);
  const cold = phasePlan({ KEEP_ROUTE_ONLY: "1", KEEP_TEST_COLD: "1", KEEP_TEST_NET: "1" }, 60000);
  assert.deepEqual(cold.phases, ["limitedJoin", "start"]);
  assert.equal(cold.routeOnly, true);
  assert.deepEqual(phasePlan({ KEEP_TEST_COLD: "1", KEEP_ROUTE_ONLY: "1" }, 4000).phases, ["start"]);
});

test("pair is hot and three independent runs cannot inherit a previous phase", () => {
  const env = { KEEP_TEST_PHASES: "pair", KEEP_TEST_NET: "1", KEEP_TEST_COLD: "1", KEEP_ROUTE_ONLY: "1" };
  for (let n = 0; n < 3; n++) {
    const plan = phasePlan(env, 60000);
    assert.deepEqual(plan.phases, ["start", "light", "auto"]);
    assert.deepEqual(plan.phases.map(plan.durationMs), [60000, 60000, 60000]);
    assert.equal(plan.routeOnly, false);
  }
});

test("recovery duration covers both fault phases and zero only disables post-failure waiting", () => {
  for (const ms of [2000, 60000, 120000]) {
    const plan = phasePlan({ KEEP_TEST_RECOVERY_MS: String(ms), KEEP_TEST_FAULT_DRAIN_MS: "0" }, 4000);
    assert.deepEqual(plan.phases.map(plan.durationMs), [4000, 4000, 4000, ms, ms]);
    assert.equal(plan.faultDrainMs, 0);
  }
  for (const invalid of ["", "0", "1999", "2000.5", "-3000", "2e3", "120001"]) {
    assert.throws(() => phasePlan({ KEEP_TEST_RECOVERY_MS: invalid }, 4000), /invalid-test-recovery-ms/);
  }
  assert.throws(() => phasePlan({ KEEP_TEST_PHASES: "other" }, 4000), /invalid-test-phases/);
  assert.throws(() => phasePlan({ KEEP_TEST_FAULT_DRAIN_MS: "-1" }, 4000), /invalid-test-fault-drain-ms/);
});

test("reject a requested network effect without a simulator or any applicable phase", () => {
  for (const name of ["LOSS_EVERY", "REORDER_EVERY", "RTT_MS", "JITTER_MS", "UPLOAD_KBPS", "OPEN_KBPS"]) {
    assert.throws(() => phasePlan({ ["KEEP_TEST_" + name]: "10" }, 4000), /missing-network-proxy/);
  }
  const upload = { KEEP_TEST_NET: "1", KEEP_TEST_UPLOAD_KBPS: "2000", KEEP_ROUTE_ONLY: "1" };
  assert.throws(() => phasePlan(upload, 4000), /missing-upload-cap/);
  assert.deepEqual(phasePlan({ ...upload, KEEP_TEST_OPEN_KBPS: "15000" }, 4000).phases, ["start"]);
  assert.deepEqual(phasePlan({ ...upload, KEEP_TEST_COLD: "1" }, 4000).phases, ["limitedJoin", "start"]);
});

// Simulate the public snapshot/window contract only. No sockets, timers or browser.
function sample(cap, rate, limited = true) {
  const losses = { video: 1, audio: 2, data: 3, other: 4 };
  const before = { kbps: cap, bytes: 1024, dropped: 10, losses };
  const after = { kbps: cap, bytes: 1024 + rate * 1000 / 8, dropped: 12, losses: { ...losses, data: 5 } };
  const exposure = {
    complete: true, missing: [], elapsedMs: 1000, sentBytes: 150000,
    config: { kbps: limited ? cap : 3500, openKbps: limited ? null : cap },
    cappedMs: cap ? 1000 : 0, limitedMs: limited ? 1000 : 0
  };
  return { before, after, exposure, limited };
}

test("the cap applies to admission on either phase, including the exact 100 kbps allowance", () => {
  for (const [cap, limited] of [[2000, true], [3500, true], [4500, true], [15000, false]]) {
    const report = networkReport(sample(cap, cap + 100, limited));
    assert.equal(report.kbps, cap + 100);
    assert.equal(report.networkWindow.sentKbps, 1200);
    assert.equal(report.inconclusive, false);
    assert.equal(report.failure, undefined);
    assert.equal(networkReport(sample(cap, cap + 100.2, limited)).failure, "invalid-network-rate");
  }
  assert.equal(networkReport(sample(null, 50000, false)).failure, undefined);
  assert.equal(networkReport(sample(null, 0, false)).failure, "invalid-network-rate");
});

test("never borrow exposure from cumulative counters, player drops or a previous phase", () => {
  for (const missing of ["loss", "reorder", "upload", "jitter", "traffic", "transport", "bandwidth", "snapshots"]) {
    const args = sample(3500, 2000);
    args.after.simulation = { forcedLosses: { data: 100 }, reordered: { data: 25 }, uploadOffers: 5 };
    args.exposure = { complete: false, missing: [missing] };
    const report = networkReport(args);
    assert.equal(report.failure, "inconclusive-network-window");
    assert.equal(report.inconclusive, true);
    assert.deepEqual(report.networkWindow.missing, [missing]);
    assert.equal(report.networkWindow.sentKbps, null);
  }
  const wrongCap = sample(3500, 2000);
  wrongCap.exposure.cappedMs = 0;
  assert.equal(networkReport(wrongCap).failure, "inconclusive-network-window");
  const absent = networkReport({ exposure: proxy.window(undefined, undefined), limited: false });
  assert.equal(absent.inconclusive, true);
  assert.equal(absent.kbps, null);
  assert.equal(absent.lost, null);
});

test("proxy deltas distinguish previous faults, queue overflow and actual exposure in this window", () => {
  // Use the real, pure window calculation. Do not instantiate a proxy.
  const args = sample(3500, 2000);
  const config = proxy.scenario({ KEEP_TEST_LOSS_EVERY: "100", KEEP_TEST_REORDER_EVERY: "80",
    KEEP_TEST_UPLOAD_KBPS: "2000" });
  const counts = () => ({ video: 0, audio: 0, data: 0, other: 0 });
  const sent = { sentBytes: 0, sentPackets: 0, sentWireBytes: 0, failedBytes: 0, failedPackets: 0,
    cancelledBytes: 0, cancelledPackets: 0 };
  const before = args.before.simulation = {
    ...sent, config, returnPath: { ...sent }, sent: counts(), offered: counts(), queueLosses: counts(),
    oversizeLosses: counts(), forcedLosses: { ...counts(), data: 3 }, held: { ...counts(), data: 6 },
    reordered: { ...counts(), data: 2 }, droppedBytes: 0, cancelledQueuedBytes: 0, socketErrors: 0,
    sendErrors: 0, propagationMs: 0, jitterCount: 0, jitterSumMs: 0, jitterAbove: 0, jitterBelow: 0,
    limitedMs: 500, cappedMs: 500, cappedPackets: 5, elapsedMs: 600, uploadBytes: 10000,
    uploadOffers: 3, uploadBusyBytes: 0
  };
  const after = args.after.simulation = {
    ...before, limitedMs: 1500, cappedMs: 1500, elapsedMs: 1600, cappedPackets: 205,
    sentPackets: 200, sentBytes: 250000, sentWireBytes: 255600, sent: { ...counts(), data: 200 },
    queueLosses: { ...counts(), data: 2 }, held: { ...counts(), data: 7 }, uploadBytes: 47500
  };
  const report = () => networkReport({ ...args, exposure: proxy.window(args.before, args.after) });
  assert.deepEqual(report().networkWindow.missing, ["loss", "reorder", "upload"]);
  assert.equal(report().failure, "inconclusive-network-window");
  after.forcedLosses = { ...counts(), data: 4 };
  after.queueLosses.data--;
  after.reordered = { ...counts(), data: 3 };
  after.uploadOffers++;
  const result = report();
  assert.equal(result.failure, undefined);
  assert.equal(result.networkWindow.forcedLosses.data, 1);
  assert.equal(result.networkWindow.queueLosses.data, 1);
  assert.equal(result.networkWindow.sentKbps, 2000);
});

test("player drops include the transition while loss accounting stays per proxy window", () => {
  const args = sample(3500, 2000);
  const report = networkReport(args);
  assert.equal(report.lost, 2);
  assert.deepEqual(report.losses, { video: 0, audio: 0, data: 2, other: 0 });
  assert.equal(counterDelta(10, 10), 0);
  assert.equal(counterDelta(10, 55), 45);
  assert.equal(counterDelta(10, 9), null);
  args.after.dropped++;
  assert.equal(networkReport(args).failure, "invalid-loss-count");
  args.after.dropped--;
  args.after.losses.audio--;
  args.after.losses.data++;
  assert.equal(networkReport(args).failure, "invalid-loss-count");
});
