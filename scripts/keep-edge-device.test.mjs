import test from "node:test";
import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";
import devices from "./keep-edge-device.cjs";

class Native {
  constructor({ output, error }) { this.emit = output; this.fail = error; }
  reset() {}
  close() {}
}

function page(mode) {
  let now = 1;
  const window = { VideoDecoder: Native, VideoEncoder: class {}, RTCPeerConnection: class {} };
  const timers = new Map(), before = { ...window };
  assert.equal(typeof devices.installDevice, "function");
  runInNewContext("(" + devices.installDevice + ")(mode)", {
    mode, window, performance: { now: () => now },
    setTimeout(fn, delay) { timers.set(fn, now + delay); return fn; },
    clearTimeout(fn) { timers.delete(fn); }
  });
  const device = window.keepDevice;
  return { window, device, before,
    evidence: phase => devices.deviceWindow(mode, phase, device.snapshot()),
    tick(ms) {
      now += ms;
      for (const [fn, due] of timers) if (due <= now) { timers.delete(fn); fn(); }
    }
  };
}

for (const mode of ["light", "no-codecs"]) {
  test(mode + " is isolated and needs matching route responses before and after release", () => {
    const { window, device, before, tick, evidence } = page(mode);
    const preference = mode === "light" ? "light" : "auto";
    assert.equal(device.preference, preference);
    assert.equal(window.VideoDecoder, mode === "light" ? Native : undefined);
    assert.equal(window.VideoEncoder, before.VideoEncoder);
    assert.equal(window.RTCPeerConnection, before.RTCPeerConnection);
    device.observe({ preference, direct: false, full: false });
    assert.equal(evidence("limitedJoin").complete, false);
    device.observe({ preference, direct: true, full: false });
    assert.equal(evidence("limitedJoin").complete, true);
    tick(100);
    const at = device.release();
    assert.equal(at, 101);
    assert.equal(device.preference, "auto");
    assert.equal(window.VideoDecoder, Native);
    assert.equal(evidence("start").complete, false);
    device.observe({ preference: "auto", direct: true, full: true });
    assert.equal(evidence("start").complete, true);
    assert.equal(evidence("start").atMs, at);
    assert.equal(evidence("limitedJoin").complete, false);
  });
}

test("a contradictory direct response invalidates a manual window", () => {
  const { device, evidence } = page("light");
  device.observe({ preference: "auto", direct: true, full: true });
  device.observe({ preference: "light", direct: true, full: false });
  assert.equal(evidence("limitedJoin").complete, false);
});

test("slow decoder needs a real held frame, delays output and frees pending frames per decoder", () => {
  const { window, device, tick, evidence } = page("slow-decoder");
  const shown = [], closed = [];
  const frame = id => ({ id, close: () => closed.push(id) });
  const decoder = () => new window.VideoDecoder({ output: f => shown.push(f.id), error() {} });
  const first = decoder(), second = decoder();
  device.observe({ preference: "auto", direct: true, full: true });
  assert.equal(evidence("limitedJoin").complete, false);
  first.emit(frame(1));
  second.emit(frame(2));
  tick(250);
  first.reset();
  assert.deepEqual(shown, []);
  assert.deepEqual(closed, [1]);
  assert.equal(evidence("limitedJoin").complete, true);
  assert.equal(evidence("limitedJoin").pending, 1);
  tick(250);
  assert.deepEqual(shown, [2]);
  second.emit(frame(3));
  second.close();
  const third = decoder();
  third.emit(frame(4));
  third.fail();
  first.emit(frame(5));
  device.release();
  assert.equal(window.VideoDecoder, Native);
  assert.deepEqual(closed, [1, 3, 4, 5]);
  first.emit(frame(6));
  assert.deepEqual(shown, [2, 6]);
  tick(500);
  assert.deepEqual(shown, [2, 6]);
  device.observe({ preference: "auto", direct: true, full: true });
  assert.equal(evidence("start").complete, true);
  assert.equal(evidence("start").pending, 0);
  assert.equal(evidence("start").delayed, 0);
});

test("slow evidence requires a completed hold of at least four 60 Hz frame periods", () => {
  const held = { mode: "slow-decoder", active: true, api: "delayed", checks: 1, conflicts: 0,
    atMs: 15, delayed: 1, pending: 0, maxHeldMs: 135 };
  const valid = fields => devices.deviceWindow("slow-decoder", "limitedJoin", { ...held, ...fields }).complete;
  assert.equal(valid({ maxHeldMs: 0.01 }), false);
  assert.equal(valid({ maxHeldMs: 66.6 }), false);
  assert.equal(valid({ pending: 1 }), false);
  assert.equal(valid({ maxHeldMs: 66.7 }), true);
  assert.equal(valid({ delayed: 2, pending: 1 }), true);
});
