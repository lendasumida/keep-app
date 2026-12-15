"use strict";

// One invocation is one trial. Pair runs always start warm, even if a
// preceding cold run left KEEP_TEST_COLD and KEEP_ROUTE_ONLY in the shell.
function phasePlan(env, sample) {
  function milliseconds(value, fallback, min, max, name) {
    if (value === undefined) return fallback;
    if (!/^\d+$/.test(value) || Number(value) < min || Number(value) > max) throw Error("invalid-test-" + name);
    return Number(value);
  }
  const recovery = milliseconds(env.KEEP_TEST_RECOVERY_MS, 3000, 2000, 120000, "recovery-ms");
  const faultDrainMs = milliseconds(env.KEEP_TEST_FAULT_DRAIN_MS, 30000, 0, 30000, "fault-drain-ms");
  const pair = env.KEEP_TEST_PHASES === "pair";
  if (env.KEEP_TEST_PHASES !== undefined && !pair) throw Error("invalid-test-phases");
  const network = env.KEEP_TEST_NET === "1";
  const routeOnly = !pair && env.KEEP_ROUTE_ONLY === "1";
  const cold = network && !pair && env.KEEP_TEST_COLD === "1";
  const effects = ["LOSS_EVERY", "REORDER_EVERY", "RTT_MS", "JITTER_MS", "UPLOAD_KBPS", "OPEN_KBPS"];
  const device = env.KEEP_TEST_DEVICE;
  if (device !== undefined && (!require("./keep-edge-device.cjs").modes.includes(device) ||
      !cold || !routeOnly || env.KEEP_TEST_KBPS !== "40000" ||
      effects.some(key => key !== "RTT_MS" && Number(env["KEEP_TEST_" + key]) > 0))) {
    throw Error("invalid-test-device");
  }
  if (!network && effects.some(key => Number(env["KEEP_TEST_" + key]) > 0)) throw Error("missing-network-proxy");
  if (env.KEEP_TEST_IMPAIRMENT !== undefined) {
    if (!network || (routeOnly && !cold)) throw Error("invalid-test-impairment");
    require("./keep-edge-net.cjs").scenario(env);
  }
  if (routeOnly && !cold && Number(env.KEEP_TEST_UPLOAD_KBPS) > 0 && !Number(env.KEEP_TEST_OPEN_KBPS)) {
    throw Error("missing-upload-cap");
  }
  const phases = routeOnly ? ["start"] : ["start", "light", "auto"];
  if (!routeOnly && !pair) phases.push("loss", "recovered");
  if (cold) phases.unshift("limitedJoin");
  const durationMs = phase => phase === "loss" || phase === "recovered" ? recovery : sample;
  return { phases, routeOnly, durationMs, faultDrainMs, ...(device && { device }) };
}

function counterDelta(start, end) {
  return Number.isSafeInteger(start) && Number.isSafeInteger(end) && start >= 0 && end >= start ? end - start : null;
}

function networkReport({ before, after, exposure, limited }) {
  const { elapsedMs, config } = exposure;
  const rate = bytes => Number.isSafeInteger(bytes) && bytes >= 0 && Number.isFinite(elapsedMs) && elapsedMs > 0
    ? bytes * 8 / elapsedMs : null;
  // The token bucket governs admission. Propagation can move confirmed sends
  // across a boundary, so show both rates on the simulator's monotonic clock.
  const admittedKbps = rate(counterDelta(before?.bytes, after?.bytes));
  const sentKbps = rate(exposure.sentBytes);
  const networkWindow = { ...exposure, admittedKbps, sentKbps };
  const kbps = admittedKbps === null ? null : Math.round(admittedKbps);
  const lost = counterDelta(before?.dropped, after?.dropped);
  const losses = Object.fromEntries(["video", "audio", "data", "other"]
    .map(key => [key, counterDelta(before?.losses?.[key], after?.losses?.[key])]));
  const counts = Object.values(losses);
  const cap = limited ? config?.kbps : config?.openKbps;
  // An uncapped phase does not exercise competing uploads. A missing or
  // partial cap in a phase that requested one must never qualify instead.
  if (exposure.complete && (before?.kbps !== cap || after?.kbps !== cap ||
      !Number.isFinite(exposure.cappedMs) || !Number.isFinite(exposure.limitedMs) ||
      Math.abs(exposure.cappedMs - (cap ? elapsedMs : 0)) > 0.001 ||
      Math.abs(exposure.limitedMs - (limited ? elapsedMs : 0)) > 0.001)) {
    networkWindow.complete = false;
    networkWindow.missing = ["bandwidth"];
  }
  const inconclusive = !networkWindow.complete;
  let failure;
  if (inconclusive) failure = "inconclusive-network-window";
  else if (counts.includes(null) || counts.reduce((a, b) => a + b, 0) !== lost) {
    failure = "invalid-loss-count";
  } else if (!kbps || (after.kbps !== null && admittedKbps > after.kbps + 100)) failure = "invalid-network-rate";
  return { kbps, lost, losses, networkWindow, inconclusive, failure };
}

module.exports = { phasePlan, networkReport, counterDelta };
