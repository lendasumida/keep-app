import { test } from "node:test";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { createContext, runInContext, runInNewContext } from "node:vm";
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

test("limited-only faults need a simulator, a real effect and a constrained phase", () => {
  const env = { KEEP_TEST_NET: "1", KEEP_TEST_IMPAIRMENT: "limited", KEEP_TEST_LOSS_EVERY: "100" };
  for (const overrides of [{ KEEP_TEST_NET: "0" }, { KEEP_ROUTE_ONLY: "1", KEEP_TEST_OPEN_KBPS: "15000" },
    { KEEP_TEST_IMPAIRMENT: "always" }, { KEEP_TEST_LOSS_EVERY: "0" }]) {
    assert.throws(() => phasePlan({ ...env, ...overrides }, 60000), /missing-network-proxy|invalid-test-impairment/);
  }
  assert.deepEqual(phasePlan({ ...env, KEEP_ROUTE_ONLY: "1", KEEP_TEST_COLD: "1" }, 60000).phases,
    ["limitedJoin", "start"]);
  assert.deepEqual(phasePlan({ ...env, KEEP_TEST_PHASES: "pair", KEEP_TEST_LOSS_EVERY: "0",
    KEEP_TEST_REORDER_EVERY: "40" }, 60000).phases, ["start", "light", "auto"]);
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

// Exercise the actual reporting loop with two virtual page clocks. No browser,
// media capture, UDP sockets, operator environment or wall-clock timers.
async function reportedTrial({ dropA = false, loseA = false, releaseDelay = 0, lightFps, onEdge = false, device, skipEvidence, missingClock = false } = {}) {
  let now = 0, page, phase, begin = 0, drops = 0;
  const rows = [], entry = { exports: {} }, seq = [0, 0];
  const require = createRequire(import.meta.url);
  const imports = name => name === "@playwright/test" ? {} : require(name);
  imports.resolve = name => name;
  function snapshot() {
    const light = page && (phase === "loss" || device && phase === "auto");
    const first = now - begin === 250;
    const media = [];
    const generation = page + 1;
    if (!seq[page] && !(page && missingClock)) {
      media.push({ kind: "rtpAnchor", generation, at: 0, rtpTimestamp: 0, ptsUs: 0 });
    }
    const push = (kind, at, epoch = 2) => {
      const ptsUs = Math.round(at * 1000);
      media.push({ kind, at, epoch, generation, seq: ++seq[page],
        ...(kind === "draw" && { ptsUs }),
        ...(kind === "native" && { rtpTimestamp: Math.floor(ptsUs * 9 / 100) }) });
    };
    if (first && !page && phase === "start" && dropA) {
      push("show", 10, 1); push("draw", 10, 1); push("hide", 30, 1); push("native", 40, 1);
    }
    if (first && page && phase === "loss") { push("hide", begin + 1); drops++; }
    if (first && page && phase === "recovered") {
      push("show", begin + 12, 3); push("draw", begin + 12, 3);
      push("hide", begin + 26, 3); push("native", begin + 40, 3);
    }
    const recovery = page && (phase === "recovered" || device && phase === "start");
    const lost = !page && loseA && now >= 500;
    const epoch = recovery ? 4 : 2;
    const start = recovery ? begin + 125 + releaseDelay : onEdge ? 0 : 50;
    if (lost) push("hide", now - 50);
    if (!light && !lost && now >= start && now - 250 < start) push("show", start, epoch);
    const previousFrame = Math.floor((now - 250 - start) * 60 / 1000);
    for (let i = 1; i <= 15; i++) {
      const at = start + (previousFrame + i) * 1000 / 60;
      if (at < start || lost) continue;
      if (light && lightFps && (now - begin) === 1000 && i === 3) seq[page]++;
      else if (light) push("native", at);
      else { push("decoded", at, epoch); push("draw", at, epoch); }
    }
    const full = !light && !lost && now >= start;
    return { media, at: now, trial: { epoch, drawAt: start + 8 }, canvas: full, state: "connected",
      width: full ? 1920 : 960, height: full ? 1080 : 540, proofs: now, mdns: 1, heldChecks: 3,
      decoded: light && lightFps ? Math.floor(now * lightFps / 1000) : now,
      ...(device && page && { proofAt: now, directNow: true, preference: light ? "light" : "auto",
        device: { mode: device, active: light, atMs: begin, api: "native", checks: skipEvidence && light ? 0 : 3,
          delayed: 0, pending: 0, conflicts: 0, maxHeldMs: 0 } }),
      audio: now, nativeFrames: now, dropped: drops, gaps: [] };
  }
  runInNewContext(readFileSync(new URL("./keep-edge-route.cjs", import.meta.url), "utf8"), {
    module: entry, require: imports, Date: { now: () => now },
    setTimeout(callback, ms) { now += ms; callback(); },
    process: { env: { KEEP_TEST_REFERENCE: "1" }, stdout: { write(line) { rows.push(JSON.parse(line)); } } }
  });
  // Page.evaluate serializes the function and runs it in the page, with no
  // access to the runner's similarly named snapshot() closure.
  const context = createContext({ performance: { now: () => now }, snapshot,
    preference(value) { phase = value; if (value === "recovered" || device && value === "start") now += 5; return begin = now; } });
  const pages = [0, 1].map(i => ({ evaluate(fn, value) {
    page = i;
    return runInContext("(" + fn + ")", context)(value);
  } }));
  let proxySample, snapshots;
  const network = device && {
    limit(limited) { proxySample = sample(limited ? 40000 : null, 2000, limited); snapshots = 0; },
    snapshot() { return ++snapshots === 1 ? proxySample.before : proxySample.after; },
    window() { return proxySample.exposure; }
  };
  const plan = { device, phases: device ? ["limitedJoin", "start"] : ["start", "loss", "recovered"],
    durationMs: name => name === "recovered" || name === "loss" && lightFps ? 60000 : 2000 };
  let failure;
  try { await entry.exports.measure(pages, network, plan); } catch (error) { failure = error.message; }
  return { rows, failure };
}

test("reference runs retain A's pre-baseline fall and the time to first visible image", async () => {
  const { rows, failure } = await reportedTrial({ dropA: true });
  assert.equal(failure, undefined);
  const first = rows.find(row => row.results);
  assert.equal(first.continuity[0].joinMs, 10);
  assert.ok(first.failures.includes("peer-A-lost-FHD"));
  assert.equal(rows.at(-1).done, true);
});

test("the live measurement path disqualifies unanchored native recovery only for the affected viewer", async () => {
  const { rows, failure } = await reportedTrial({ missingClock: true });
  assert.equal(failure, undefined);
  const report = rows.find(row => row.phase === "loss" && row.results);
  assert.equal(report.continuity[0].incomplete, false);
  assert.equal(report.continuity[1].incomplete, true);
  assert.equal(report.continuity[1].returnMs, null);
  assert.ok(report.continuity[1].unverifiedNative > 0);
  assert.ok(report.failures.includes("incomplete-coverage"));
});

test("recovered measures from unblocking the viewer through the first real draw of a full minute", async () => {
  const { rows, failure } = await reportedTrial();
  assert.equal(failure, undefined);
  const report = rows.find(row => row.phase === "recovered" && row.results);
  assert.equal(report.released, true);
  assert.equal(report.resumeMs, 125);
  assert.equal(report.recovery.complete, true);
  assert.equal(report.recovery.resumeMs, 125);
  assert.ok(report.recovery.sustainedMs >= 60000);
  assert.deepEqual(report.failures, []);
  assert.equal(rows.find(r => r.phase === "start" && r.results).recovery, undefined);
});

test("even a reference timeout or post-admission A loss keeps the failing phase's summary", async () => {
  const { rows, failure } = await reportedTrial({ loseA: true });
  assert.equal(failure, "peer-A-lost-FHD");
  assert.equal(rows.at(-1).continuity[0].hiddenMainCount, 1);
  assert.ok(rows.at(-1).failures.includes(failure));
  assert.equal(rows.at(-1).incomplete, true);
});

test("a late return remains a failure when the reference run continues", async () => {
  const { rows, failure } = await reportedTrial({ releaseDelay: 30000 });
  assert.equal(failure, undefined);
  const last = rows.find(row => row.phase === "recovered" && row.results);
  assert.ok(last.failures.includes("late-resume-recovered"));
  assert.equal(last.recovery.resumeMs, 30125);
  assert.equal(last.recovery.complete, true);
});

test("a timed-out return records no qualifying draw despite an earlier flash", async () => {
  const { rows, failure } = await reportedTrial({ releaseDelay: 40000 });
  assert.equal(failure, "timeout-recovered");
  assert.equal(rows.at(-1).recovery.resumeMs, null);
  assert.ok(rows.at(-1).failures.includes("late-resume-recovered"));
  assert.equal(rows.at(-1).recovery.complete, true);
});

test("an incomplete native callback series cannot hide a proven low decode rate", async () => {
  const { rows, failure } = await reportedTrial({ lightFps: 28 });
  assert.equal(failure, undefined);
  const loss = rows.find(r => r.phase === "loss" && r.results);
  assert.equal(loss.results[1].stable.nativeMissed, 1);
  assert.equal(loss.results[1].fps, 28);
  assert.ok(loss.failures.includes("incomplete-coverage"));
  assert.ok(loss.failures.includes("cadence"));
});


test("a frame at the reference instant is not part of the next stable cadence window", async () => {
  const { rows } = await reportedTrial({ onEdge: true });
  const start = rows.find(row => row.phase === "start" && row.results);
  const first = start.results[0];
  assert.equal(first.frames, Math.round(first.elapsed * 60 / 1000));
  assert.equal(first.stable.presented.main, first.frames);
});

test("device trials are exclusive to cold B on a clean 40 Mbps path", () => {
  const env = { KEEP_TEST_NET: "1", KEEP_TEST_COLD: "1", KEEP_ROUTE_ONLY: "1",
    KEEP_TEST_KBPS: "40000", KEEP_TEST_DEVICE: "light" };
  for (const mode of ["light", "no-codecs", "slow-decoder"]) {
    const plan = phasePlan({ ...env, KEEP_TEST_DEVICE: mode }, 60000);
    assert.equal(plan.device, mode);
    assert.deepEqual(plan.phases, ["limitedJoin", "start"]);
  }
  for (const override of [{ KEEP_TEST_DEVICE: "" }, { KEEP_TEST_DEVICE: "bogus" },
    { KEEP_TEST_NET: "0" }, { KEEP_TEST_COLD: "0" }, { KEEP_ROUTE_ONLY: "0" },
    { KEEP_TEST_PHASES: "pair" }, { KEEP_TEST_KBPS: "3500" }, { KEEP_TEST_OPEN_KBPS: "40000" },
    { KEEP_TEST_LOSS_EVERY: "30" }, { KEEP_TEST_JITTER_MS: "3" }, { KEEP_TEST_REORDER_EVERY: "4" },
    { KEEP_TEST_UPLOAD_KBPS: "2500" }]) {
    assert.throws(() => phasePlan({ ...env, ...override }, 60000), /invalid-test-device/);
  }
});

test("manual B starts light and recovery starts at actual release in B after the network switch", async () => {
  const { rows, failure } = await reportedTrial({ device: "light" });
  assert.equal(failure, undefined);
  const cold = rows.find(row => row.limitedJoin);
  assert.equal(cold.deviceWindow.complete, true);
  assert.equal(cold.limitedJoin[0].height, 1080);
  assert.equal(cold.limitedJoin[1].height, 540);
  const released = rows.find(row => row.results);
  assert.equal(released.deviceWindow.active, false);
  assert.equal(released.deviceWindow.complete, true);
  assert.equal(released.resumeMs, 125);
});

test("a missing device observation cannot qualify even if the selected profile is correct", async () => {
  const { rows } = await reportedTrial({ device: "light", skipEvidence: true });
  const cold = rows.find(row => row.limitedJoin);
  assert.equal(cold.inconclusive, true);
  assert.ok(cold.failures.includes("inconclusive-device-window"));
  assert.equal(rows.find(row => row.results).deviceWindow.complete, true);
});
