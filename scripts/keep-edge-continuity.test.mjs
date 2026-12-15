import { test } from "node:test";
import assert from "node:assert/strict";
import { createTimeline, selectsLight, playerModule, playableTime, instrument } from "./keep-edge-continuity.cjs";

const event = (kind, at, seq, extra = {}) => ({ kind, at, seq, ...extra });
function run(rows, start, end) {
  const timeline = createTimeline();
  for (const row of rows) timeline.record(row);
  return timeline.summarize(start, end);
}

function measured(rows, end = 500) {
  const t = createTimeline({ verifyRtp: true });
  for (const row of rows) t.record({ generation: 1, ...row });
  return t.summarize(0, end);
}

// A lost first packet can still anchor the stream. The next timestamps wrap
// to small positive values and must be compared on the sender's 90 kHz clock.
const origin = 0xfffff800;
const anchor = event("rtpAnchor", 24, null, { ptsUs: 1_000_000, rtpTimestamp: origin });
const data = event("draw", 100, 10, { epoch: 7, ptsUs: 1_033_334 });
const hide = event("hide", 140, null, { epoch: 7 });
const rtp = (at, seq, delta, generation = 1) =>
  event("native", at, seq, { rtpTimestamp: (origin + delta) >>> 0, generation });

test("a stale or equal native capture cannot hide a 250 ms return gap across RTP wrap", () => {
  const s = measured([data, hide, rtp(155, 50, 0), rtp(189, 51, 3000),
    rtp(350, 52, 18000), anchor]);
  assert.equal(s.maxGapMs, 250);
  assert.equal(s.gapsAtLeast250, 1);
  assert.equal(s.returnMs, 210);
  assert.equal(s.staleNative, 2);
  assert.equal(s.unverifiedNative, 0);
  assert.equal(s.fallbackCount, 1);
  assert.deepEqual(s.presented, { main: 1, light: 1 });
  assert.equal(s.incomplete, false);
});

test("only the first advancing native capture completes the return after a late callback", () => {
  const s = measured([anchor, event("show", 99), data, hide, rtp(155, 50, 0),
    rtp(110, 49, 0), rtp(189, 51, 6000), rtp(425, 52, 27000)]);
  assert.equal(s.returnMs, 49);
  assert.equal(s.maxGapMs, 236);
  assert.equal(s.staleNative, 1);
  assert.deepEqual(s.presented, { main: 1, light: 2 });
  assert.equal(s.incomplete, false);
  const stalled = measured([anchor, data, hide, rtp(173, 51, 3000)], 350);
  assert.equal(stalled.returnMs, null);
  assert.equal(stalled.fallbackCount, 0);
  assert.equal(stalled.maxGapMs, 250);
  assert.equal(stalled.incomplete, true);
});

test("a lost callback between the hidden and visible video cannot prove a return gap", () => {
  const begin = [anchor, event("show", 99), data, rtp(130, 40, 0)]
  const s = measured([...begin, hide, rtp(350, 42, 12000)]);
  assert.equal(s.incomplete, true);
  assert.equal(s.nativeMissed, 1);
  assert.equal(s.returnMs, null);
  assert.equal(s.maxUnobservedMs, 250);
  assert.equal(s.gapsAtLeast250, 0);
  const visible = measured([...begin, rtp(135, 42, 3000), hide, rtp(350, 43, 12000)]);
  assert.equal(visible.incomplete, false);
  assert.equal(visible.returnMs, 210);
  assert.equal(visible.gapsAtLeast250, 1);
  const late = measured([...begin, { ...hide, at: 355 }, rtp(410, 42, 12000)]);
  assert.equal(late.gapsAtLeast250, 1);
  assert.equal(late.maxGapMs, 255);
});

test("a missing callback after a stale return is not proof of the time the image advanced", () => {
  const s = measured([anchor, data, hide, rtp(155, 50, 3000), rtp(350, 52, 12000)]);
  assert.equal(s.incomplete, true);
  assert.equal(s.nativeMissed, 1);
  assert.equal(s.returnMs, null);
  assert.equal(s.maxUnobservedMs, 250);
  assert.equal(s.gapsAtLeast250, 0);
  const late = measured([anchor, data, hide, rtp(350, 50, 3000), rtp(450, 52, 12000)]);
  assert.equal(late.gapsAtLeast250, 1);
  assert.equal(late.maxGapMs, 250);
});

test("unverified return stays inconclusive without inventing a display or a measured gap", () => {
  for (const rows of [
    [data, hide, rtp(166, 1, 6000)],
    [anchor, data, hide, event("native", 166, 1)],
    [anchor, { ...data, ptsUs: undefined }, hide, rtp(166, 1, 6000)],
    [anchor, data, hide, rtp(166, 1, 0x80000000)],
    [anchor, data, hide, rtp(166, 1, -1)],
    [anchor, data, hide, rtp(166, 1, 6000, 2)],
    [anchor, data, hide, { ...anchor, rtpTimestamp: 157 }, rtp(166, 1, 6000)],
    [anchor, data, hide, { ...rtp(166, 1, 6000), rtpTimestamp: -1 }],
  ]) {
    const s = measured(rows);
    assert.equal(s.incomplete, true);
    assert.equal(s.unverifiedNative, 1);
    assert.equal(s.fallbackCount, 0);
    assert.equal(s.returnMs, null);
    assert.equal(s.presented.light, 0);
    assert.equal(s.gapsAtLeast250, 0);
    assert.equal(s.maxUnobservedMs, 400);
  }
});

test("a new data epoch reuses the RTP clock but a new peer requires its own anchor", () => {
  const latest = event("draw", 210, 1, { epoch: 8, ptsUs: 1_100_000 });
  const s = measured([anchor, data, hide, rtp(169, 100, 6000),
    event("show", 209, null, { epoch: 8 }), latest, event("hide", 230, null, { epoch: 8 }),
    rtp(265, 101, 9000), { ...anchor, at: 268, generation: 2, rtpTimestamp: 20, ptsUs: 1_133_334 },
    rtp(280, 102, 12000), event("native", 300, 1, { generation: 2, rtpTimestamp: 20 })]);
  assert.equal(s.fallbackCount, 2);
  assert.equal(s.staleNative, 1);
  assert.equal(s.returnMs, 70);
  assert.equal(s.incomplete, false);
});

test("three adjacent AV windows count 10,258 unique frames once, including late callbacks", () => {
  const timeline = createTimeline();
  let seq = 0;
  const late = [];
  for (const [minute, frames] of [3420, 3419, 3419].entries()) {
    for (let n = 1; n <= frames; n++) {
      const at = minute * 60000 + n * 60000 / frames;
      timeline.record(event("decoded", at, ++seq));
      const frame = event("draw", at, seq);
      if (n === frames) late.push(frame);
      else timeline.record(frame);
    }
  }
  for (const frame of late) timeline.record(frame);
  const windows = [0, 60000, 120000].map(at => timeline.summarize(at, at + 60000, { excludeStart: true }));
  assert.deepEqual(windows.map(w => w.presented.main), [3420, 3419, 3419]);
  assert.deepEqual(windows.map(w => w.decodedMain), [3420, 3419, 3419]);
  assert.ok(windows.every(w => w.visibleMs === 60000));
  assert.equal(timeline.summarize(60000, 120000).presented.main, 3420);
  const gap = createTimeline();
  gap.record(event("native", 60000, 1));
  gap.record(event("native", 60250, 2));
  const next = gap.summarize(60000, 120000, { excludeStart: true });
  assert.equal(next.presented.light, 1);
  assert.equal(next.gaps[0].ms, 250);
});

test("troca_e_cauda_sem_quadro", () => {
  const rows = [event("native", 0, 1), event("native", 33, 2), event("ready", 40), event("decoded", 80, 1)];
  const tail = run(rows, 0, 303);
  assert.equal(tail.maxGapMs, 270);
  assert.equal(tail.gapsAtLeast250, 1);
  assert.equal(tail.incomplete, true);
  const full = run([...rows, event("draw", 303, 1)], 0, 303);
  assert.equal(full.maxGapMs, 270);
  assert.equal(full.gapsAtLeast250, 1);
  assert.equal(full.incomplete, false);
  assert.equal(full.switchMs, 263);
  assert.equal(full.presented.main, 1);
  assert.equal(full.presented.light, 2);
  assert.equal(full.switches, 1);
});

test("exact thresholds, no invented frames and no double counting", () => {
  const rows = [event("native", 0, 1), event("native", 135, 1), event("native", 150, 2),
    event("native", 400, 3), event("draw", 410, 2, { epoch: 4 }), event("ack", 420, 2),
    event("draw", 432, 2, { epoch: 4 }), event("draw", 460, 2, { epoch: 5 })];
  const s = run(rows, 0, 500);
  assert.equal(s.gapsOver150, 1);
  assert.equal(s.gapsAtLeast250, 1);
  assert.equal(s.maxGapMs, 250);
  assert.deepEqual(s.presented, { main: 2, light: 3 });
  assert.equal(s.switchesPerMinute, 120);
  assert.equal(s.firstFrameMs, 0);
  const empty = run([], 1000, 1300);
  assert.equal(empty.firstFrameMs, null);
  assert.equal(empty.maxGapMs, 300);
  assert.equal(empty.incomplete, true);
  assert.equal(empty.presentedFps, null);
});

test("real visibility, jumps in native counters, and callback order", () => {
  const s = run([event("native", 0, 1), event("hidden", 30), event("draw", 550, 1),
    event("visible", 1100), event("native", 1160, 19), event("native", 1190, 21)], 0, 1220);
  assert.deepEqual(s.presented, { main: 0, light: 3 });
  assert.equal(s.incomplete, true);
  assert.equal(s.nativeMissed, 1);
  assert.equal(s.maxGapMs, 60);
  assert.equal(s.visibleMs, 150);
  assert.equal(s.switches, 0);
  const sorted = run([event("draw", 110, 2), event("native", 90, 8)], 70, 140);
  assert.equal(sorted.maxGapMs, 30);
  assert.equal(sorted.switches, 1);
});

test("a failed attempt cannot hide a gap between technologies or an unfinished return", () => {
  const base = [event("native", 0, 9), event("limit", 4), event("ready", 28, null, {epoch: 6}),
    event("draw", 40, 2, {epoch: 6}), event("fallback", 64, null, {reason: "stall", epoch: 6})];
  const old = run([...base, event("native", 310, 9)], 0, 320);
  assert.equal(old.flashFrames, 1);
  assert.equal(old.maxGapMs, 280);
  assert.equal(old.incomplete, true);
  assert.equal(old.fallbackReason, "stall");
  const recovered = run([...base, event("native", 320, 10), event("release", 323),
    event("ready", 350), event("draw", 420, 1, {epoch: 7})], 0, 450);
  assert.equal(recovered.maxGapMs, 280);
  assert.equal(recovered.switches, 3);
  assert.equal(recovered.flashFrames, 1);
  assert.equal(recovered.resumeMs, 97);
  assert.equal(recovered.returnMs, 256);
  assert.equal(recovered.incomplete, false);
});

test("window boundaries retain predecessor without counting it as a new frame", () => {
  const s = run([event("native", 0, 3), event("native", 12, 4), event("draw", 270, 2)], 150, 300);
  assert.equal(s.maxGapMs, 258);
  assert.equal(s.firstFrameMs, 120);
  assert.equal(s.switches, 1);
  assert.equal(s.presented.light, 0);
  assert.equal(s.presented.main, 1);
});

test("only decoded contiguous media still available to draw is playable", () => {
  const head = { frame: true, seq: 10, ptsUs: 80000, due: 10, arrived: 0 };
  const two = { ...head, seq: 11, ptsUs: 96000, due: 26 };
  const three = { ...head, seq: 12, ptsUs: 112000, due: 42 };
  assert.equal(playableTime([head, two, three], 15), 43);
  assert.equal(playableTime([head, two, { ...three, due: 75 }], 15), 43);
  assert.equal(playableTime([head, {...two, frame: false}, three], 15), 0);
  assert.equal(playableTime([head, three], 15), 0);
  assert.equal(playableTime([head, two, three], 220), 0);
  assert.equal(playableTime([], 30), 0);
});

test("stable light selection needs recent proof, actual progress and Auto, no stop required", () => {
  const row = { at: 3600, height: 540, width: 960, state: "connected", canvas: false, nativeFrames: 16,
    decoded: 20, proofAt: 2600, preference: "auto", directNow: true, stops: 0 };
  const prev = { ...row, nativeFrames: 14, decoded: 18 };
  assert.equal(selectsLight(row, prev), true);
  const manual = { ...row, preference: "light" };
  assert.equal(selectsLight(manual, prev, "light"), true);
  assert.equal(selectsLight(row, prev, "light"), false);
  assert.equal(selectsLight({ ...manual, proofAt: 2100 }, prev, "light"), false);
  for (const delta of [{proofAt: null}, {proofAt: 2100}, {proofAt: 4500}, {directNow: false}, {preference: "light"},
    { state: "checking" }, {nativeFrames: 14}, {decoded: 18}, {canvas: true}]) {
    assert.equal(selectsLight({...row, ...delta}, prev), false);
  }
});

test("the local module list remains closed", () => {
  for (const path of ["/rtc", "/route", "/fhdViewer", "/fhdReceiver", "/fhdPlayback", "/fhdRoute", "/fhdEvidence", "/fhdCapacity", "/fhdMargin"]) {
    assert.equal(playerModule(path), true);
  }
  for (const path of ["/", "/fhdViewer.ts", "/../rtc", "//fhdRoute", "/fhdSecret", "/rtc/child", "/index"]) {
    assert.equal(playerModule(path), false);
  }
});

test("a missing draw observer or duplicated decoder anchor invalidates the bench", () => {
  assert.throws(() => instrument("/fhdViewer", "renamed"), /invalid-bench-anchor/);
  assert.throws(() => instrument("/fhdPlayback", "slot.frame = frame; slot.frame = frame;"), /invalid-bench-anchor/);
  assert.equal(instrument("/rtc", "untouched"), "untouched");
});

test("a hot drop counts a new flash only after falling back to light", () => {
  const s = run([event("draw", 0, 1), event("limit", 1, null, { hot: true }),
    event("draw", 2, 2), event("native", 30, 9), event("draw", 90, 3)], 1, 120);
  assert.equal(s.flashFrames, 1);
});

test("an earlier release does not measure an unrelated recovery or lose the cause of a local rejection", () => {
  const events = [event("native",0,1),event("release",10),event("draw",100,0,{epoch:1}),
    event("reject",120,0,{epoch:1,reason:"expired"}),event("reject",121,0,{epoch:1}),
    event("stop",126,0,{epoch:1,reason:"other"}),event("native",150,2),event("draw",260,0,{epoch:2})];
  assert.equal(run(events,0,114).resumeMs,90);
  const later = run(events,115,300);
  assert.equal(later.resumeMs,null);
  assert.equal(later.fallbackReason,"expired");
  assert.equal(later.returnMs,30);
});

test("missed callbacks are an uncertain bound, not a confirmed pause", () => {
  const s = run([event("native",0,1), event("native",300,10)],0,320);
  assert.equal(s.maxGapMs,20);
  assert.equal(s.maxUnobservedMs,300);
  assert.equal(s.nativeMissed,8);
  assert.equal(s.gapsAtLeast250,0);
  assert.equal(s.incomplete,true);
});

test("a late native callback captured under the canvas cannot end a visual fallback", () => {
  const events=[event("draw",0,1,{epoch:2}),event("show",0),event("hide",202,{epoch:2}),
    event("native",170,22),event("native",270,23),event("stop",280,0,{epoch:2,reason:"lag"})];
  const s=run(events,0,310);
  assert.equal(s.maxGapMs,270);
  assert.equal(s.returnMs,68);
  assert.equal(s.fallbackCount,1);
  assert.equal(s.fallbackReason,"lag");
  assert.equal(s.presented.light,1);
});

test("ignore retired epochs and permit a fresh sequence on a new generation", () => {
  const events=[event("draw",1,2,{epoch:1,generation:1}),
    event("ready",50,null,{epoch:3,generation:1}),
    event("draw",60,3,{epoch:2,generation:1}),
    event("draw",90,0,{epoch:3,generation:1}),
    event("stop",100,0,{epoch:2,generation:1}),
    event("ready",130,null,{epoch:1,generation:2}),
    event("draw",140,0,{epoch:1,generation:2}),
    event("draw",150,4,{epoch:3,generation:1})];
  const s=run(events,0,170);
  assert.equal(s.presented.main,3);
  assert.equal(s.incomplete,false);
  assert.equal(s.maxGapMs,89);
  assert.equal(run(events,0,72).incomplete,true);
});

test("a failed preparation never counts as an exposed Main, but a hide with no native callback does", () => {
  const events = [event("native", 0, 1), event("ready", 10, null, {epoch: 1}),
    event("fallback", 15, null, {epoch: 1}), event("native", 34, 2),
    event("show", 44, null, {epoch: 2}), event("draw", 44, 1, {epoch: 2})];
  const entry = run(events, 0, 60);
  assert.deepEqual([entry.fallbackCount, entry.hiddenMainCount], [0, 0]);
  events.push(event("hide", 77, null, {epoch: 2}), event("hide", 80, null, {epoch: 2}));
  const interrupted = run(events, 0, 100);
  assert.deepEqual([interrupted.fallbackCount, interrupted.hiddenMainCount], [0, 1]);
  events.push(event("native", 122, 3));
  const restored = run(events, 0, 130);
  assert.deepEqual([restored.fallbackCount, restored.hiddenMainCount], [1, 1]);
  assert.equal(run(events, 90, 130).hiddenMainCount, 0);
});

test("resume anchors to the first drawing of the uninterrupted run, never to a flash or ACK", () => {
  const events = [event("native", 10, 1), event("release", 30),
    event("show", 90, null, {epoch: 1}), event("draw", 90, 1, {epoch: 1}),
    event("ack", 95, 1, {epoch: 1}), event("hide", 132, null, {epoch: 1}),
    event("native", 190, 2)];
  assert.equal(run(events, 30, 210).resumeMs, null);
  events.push(event("show", 260, null, {epoch: 2}));
  for (let n = 0; n <= 3600; n++) {
    events.push(event("draw", 260 + n * 1000 / 60, n, {epoch: 2}));
    events.push(event("ack", 265 + n * 1000 / 60, n, {epoch: 2}));
  }
  const stable = run(events, 30, 60280);
  assert.equal(stable.resumeMs, 230);
  assert.equal(stable.sustainedMs, 60000);
  assert.equal(stable.incomplete, false);
  assert.equal(run(events, 200, 60280).resumeMs, null);
  // A later fall remains a failure of continuity, without erasing the
  // independently completed first minute of recovery.
  events.push(event("hide", 60300, null, {epoch: 2}), event("native", 60600, 3));
  const after = run(events, 30, 60680);
  assert.equal(after.resumeMs, 230);
  assert.equal(after.sustainedMs, 60000);
  assert.equal(after.maxGapMs, 340);
  assert.equal(after.fallbackCount, 2);
});

test("a new epoch, an actual 250 ms gap or hiding interrupts the qualified recovery", () => {
  const events = [event("release", 1), event("draw", 20, 1, {epoch: 1}),
    event("draw", 269.9, 2, {epoch: 1}), event("draw", 519.9, 3, {epoch: 1}),
    event("draw", 550, 4, {epoch: 1}), event("draw", 600, 1, {epoch: 2}),
    event("hide", 650, null, {epoch: 2})];
  assert.equal(run(events, 0, 270).resumeMs, 19);
  const resumed = run(events, 0, 570);
  assert.equal(resumed.resumeMs, 518.9);
  assert.ok(Math.abs(resumed.sustainedMs - 30.1) < .001);
  assert.equal(run(events, 0, 620).resumeMs, 599);
  assert.equal(run(events, 0, 680).resumeMs, null);
});
