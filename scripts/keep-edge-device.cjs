"use strict";

const modes = ["light", "no-codecs", "slow-decoder"];

// Re-validate the same counters when reading a saved run. Do not echo arbitrary page data.
function deviceWindow(mode, phase, raw) {
  const cold = phase === "limitedJoin";
  const slow = cold && mode === "slow-decoder";
  const expected = slow ? "delayed" : cold && mode === "no-codecs" ? "missing" : "native";
  const api = ["delayed", "missing", "native"].includes(raw?.api) ? raw.api : null;
  const active = typeof raw?.active === "boolean" ? raw.active : null;
  const number = n => Number.isFinite(n) && n >= 0 ? n : null;
  const atMs = number(raw?.atMs), maxHeldMs = number(raw?.maxHeldMs);
  const count = n => Number.isSafeInteger(n) ? number(n) : null;
  const checks = count(raw?.checks), conflicts = count(raw?.conflicts);
  const delayed = count(raw?.delayed), pending = count(raw?.pending);
  // A slow decoder must have held a finished frame for at least four 60 Hz
  // periods. The player may close it on its 200 ms deadline before our timer.
  const held = pending !== null && delayed > pending && maxHeldMs >= 4 * 1000 / 60;
  const complete = raw?.mode === mode && active === cold && api === expected && atMs != null &&
    checks > 0 && conflicts === 0 && (slow ? held
      : delayed === 0 && pending === 0 && maxHeldMs === 0);
  return { mode, active, atMs, api, checks, conflicts, delayed, pending, maxHeldMs, complete };
}

// Serialized into B's isolated page before the player is loaded. Native RTP
// decoding and the VideoEncoder used to generate the test clip are untouched.
function installDevice(mode) {
  const Native = window.VideoDecoder;
  if (typeof Native !== "function") throw Error("invalid-test-device");
  let active = true, checks = 0, conflicts = 0, delayed = 0, maxHeldMs = 0;
  const pending = new Map();
  function finish(timer, output) {
    const entry = pending.get(timer);
    if (!entry) return;
    pending.delete(timer);
    maxHeldMs = Math.max(maxHeldMs, performance.now() - entry.at);
    if (output) output(entry.frame);
    else { clearTimeout(timer); entry.frame.close(); }
  }
  function drain(owner) {
    for (const [timer, entry] of pending) if (!owner || owner === entry.owner) finish(timer);
  }
  class SlowDecoder extends Native {
    constructor(init) {
      const owner = {};
      super({ ...init, output(frame) {
        if (!active) return init.output(frame);
        const timer = setTimeout(() => finish(timer, init.output), 350);
        pending.set(timer, { owner, frame, at: performance.now() });
        delayed++;
      }, error(error) { drain(owner); init.error(error); } });
      this.owner = owner;
    }
    reset() { drain(this.owner); super.reset(); }
    close() { drain(this.owner); super.close(); }
  }

  if (mode === "no-codecs") window.VideoDecoder = undefined;
  if (mode === "slow-decoder") window.VideoDecoder = SlowDecoder;
  let atMs = performance.now();
  window.keepDevice = {
    get preference() { return active && mode === "light" ? "light" : "auto"; },
    observe(status) {
      if (status.direct !== true) return;
      const allowed = !active || mode === "slow-decoder";
      if (status.preference !== this.preference || (!allowed && status.full)) conflicts++;
      else if (status.full === allowed) checks++;
    },
    snapshot() {
      const decoder = window.VideoDecoder;
      const api = decoder === Native ? "native" : decoder === SlowDecoder ? "delayed" :
        decoder === undefined ? "missing" : null;
      return { mode, active, atMs, api, checks, conflicts, delayed, pending: pending.size, maxHeldMs };
    },
    release() {
      if (!active) return atMs;
      active = false;
      drain();
      if (mode !== "light") window.VideoDecoder = Native;
      checks = conflicts = delayed = maxHeldMs = 0;
      return atMs = performance.now();
    }
  };
}

module.exports = { modes, deviceWindow, installDevice };
