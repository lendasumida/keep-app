import { test } from "node:test";
import assert from "node:assert/strict";
import dgram from "node:dgram";
import os from "node:os";
import { EventEmitter } from "node:events";
import network from "./keep-edge-net.cjs";

test("the baseline stays 3500 kbps in the limited phase and uncapped on release", () => {
  for (const rtt of [0, 60, 100]) {
    const config = network.scenario({ KEEP_TEST_RTT_MS: String(rtt) });
    assert.equal(config.rtt, rtt);
    assert.equal(config.kbps, 3500);
    assert.equal(config.openKbps, null);
    assert.equal(config.jitterMs + config.reorderEvery + config.lossEvery + config.uploadKbps, 0);
  }
});

test("refuse invalid rates, jitter, intervals and ambiguous options without echoing values", () => {
  for (const env of [
    { RTT_MS: "501" }, { RTT_MS: "-1" }, { RTT_MS: "1.5" },
    { KBPS: "0" }, { KBPS: "50001" }, { OPEN_KBPS: "-1" }, { OPEN_KBPS: "50001" },
    { KBPS: "private-value" }, { KBPS: "1e3" }, { KBPS: "" },
    { JITTER_MS: "1" }, { RTT_MS: "60", JITTER_MS: "31" },
    { REORDER_EVERY: "1" }, { REORDER_EVERY: "1000001" }, { REORDER_MS: "10" },
    { REORDER_EVERY: "2", REORDER_MS: "0" }, { REORDER_EVERY: "2", REORDER_MS: "501" },
    { LOSS_EVERY: "1" }, { LOSS_EVERY: "-1" }, { LOSS_EVERY: "1000001" },
    { IMPAIRMENT: "limited" }, { IMPAIRMENT: "limited", LOSS_EVERY: "0", REORDER_EVERY: "0" },
    { IMPAIRMENT: "", LOSS_EVERY: "2" }, { IMPAIRMENT: "all", REORDER_EVERY: "2" },
    { UPLOAD_KBPS: "3501" }, { OPEN_KBPS: "2000", UPLOAD_KBPS: "2500" },
    { UPLOAD_MS: "100" }, { UPLOAD_PERIOD_MS: "1000" },
    { UPLOAD_KBPS: "1000", UPLOAD_MS: "0" },
    { UPLOAD_KBPS: "1000", UPLOAD_MS: "10", UPLOAD_PERIOD_MS: "10" },
    { UPLOAD_KBPS: "1000", UPLOAD_PERIOD_MS: "60001" }
  ]) {
    const variables = Object.fromEntries(Object.entries(env).map(([key, value]) => ["KEEP_TEST_" + key, value]));
    assert.throws(() => network.scenario(variables), /^Error: invalid-test-[a-z-]+$/, JSON.stringify(env));
  }
});

test("jitter has zero time average over each second and never schedules a newer packet earlier", () => {
  const config = network.scenario({ KEEP_TEST_RTT_MS: "60", KEEP_TEST_JITTER_MS: "10" });
  const offsets = [0, 250, 500, 750, 1000].map(ms => network.jitterOffset(config, ms));
  assert.deepEqual(offsets, [-10, 0, 10, 0, -10]);
  const boundary = network.scenario({ KEEP_TEST_RTT_MS: "500", KEEP_TEST_JITTER_MS: "250" });
  for (const settings of [config, boundary]) {
    let last = -Infinity, sum = 0;
    for (let ms = 0; ms < 2000; ms++) {
      const delta = network.jitterOffset(settings, ms);
      const due = ms + settings.rtt / 2 + delta;
      assert.ok(due >= ms && due >= last);
      last = due;
      sum += delta;
    }
    assert.ok(Math.abs(sum) < 1e-8);
  }
});

test("upload budget integrates whole bursts and partial ones across idle time", () => {
  const config = network.scenario({ KEEP_TEST_UPLOAD_KBPS: "2000", KEEP_TEST_UPLOAD_MS: "20",
    KEEP_TEST_UPLOAD_PERIOD_MS: "100" });
  const bytes = [0, 0.5, 20, 80, 100, 101, 220, 500001].map(ms => network.uploadBytes(config, ms));
  assert.deepEqual(bytes, [0, 125, 5000, 5000, 5000, 5250, 15000, 25000250]);
  assert.equal(network.uploadBytes(network.scenario({}), 1000), 0);
});

// Replace the OS and timers only. The NAT binding, signaling, queue, counters
// and propagation run through the same handlers as in the local Edge bench.
const address = "10.1.2.3";
const host = { address, port: 40100 }, viewer = { address, port: 40200 };
const counts = { video: 0, audio: 0, data: 0, other: 0 };
const candidate = (port, type = "host", ip = address) =>
  ({ candidate: { candidate: ["candidate:1", 1, "UDP", 123, ip, port, "typ", type].join(" ") } });
function packet(kind = "video", size = 1000) {
  const bytes = Buffer.alloc(size);
  bytes[0] = kind === "data" ? 23 : kind === "other" ? 1 : 128;
  bytes[1] = kind === "audio" ? 111 : 102;
  return bytes;
}
function manualClock(t) {
  let now = 0;
  const timeouts = [];
  t.mock.method(performance, "now", () => now + 1000);
  t.mock.method(globalThis, "setInterval", () => ({}));
  t.mock.method(globalThis, "clearInterval", () => {});
  t.mock.method(globalThis, "setTimeout", (callback, ms) => {
    // Match Node's truncation of fractional delays, and let the test choose
    // when the event loop runs callbacks that are already due.
    const timer = { due: now + Math.max(1, Math.trunc(ms)), callback, active: true };
    timeouts.push(timer);
    return timer;
  });
  t.mock.method(globalThis, "clearTimeout", timer => { if (timer) timer.active = false; });
  const active = () => timeouts.filter(timer => timer.active);
  return {
    active, at(ms) { now = ms; },
    run(ms, reverse = false) {
      now = ms;
      const due = active().filter(timer => timer.due <= ms).sort((a, b) => a.due - b.due);
      for (const timer of reverse ? due.reverse() : due) {
        timer.active = false;
        timer.callback();
      }
    }
  };
}
function mockNetwork(t, failBind = -1, clock) {
  const sockets = [];
  if (!clock) {
    t.mock.timers.enable({ apis: ["setInterval", "setTimeout", "Date"], now: 1000 });
    t.mock.method(performance, "now", () => Date.now());
  }
  t.mock.method(os, "networkInterfaces", () =>
    ({ local: [{ address, family: "IPv4", internal: false }] }));
  t.mock.method(dgram, "createSocket", () => {
    const index = sockets.length, udp = new EventEmitter();
    sockets.push(udp);
    udp.address = () => ({ address, port: 40000 + index });
    udp.bind = () => queueMicrotask(() => index === failBind ?
      udp.emit("error", Error("bind-failed")) : udp.emit("listening"));
    udp.setRecvBufferSize = size => { udp.receiveSize = size; };
    udp.getRecvBufferSize = () => udp.receiveSize ?? 65536;
    udp.sent = [];
    udp.send = (bytes, port, ip, done) => {
      assert.ok(!udp.closed && ip === address && port === (index === 1 ? host.port : viewer.port));
      udp.sent.push({ at: performance.now() - 1000, bytes, done });
      if (!udp.defer) done?.(null, bytes.length);
    };
    udp.close = () => {
      if (udp.closed) throw Error("double-close");
      udp.closed = true;
    };
    return udp;
  });
  return sockets;
}
async function bench(t, env = {}, clock) {
  const sockets = mockNetwork(t, -1, clock);
  const net = await network(env);
  const [stun, front, back] = sockets;
  const bind = Buffer.alloc(20);
  bind.writeUInt16BE(1);
  bind.writeUInt32BE(0x2112a442, 4);
  stun.emit("message", bind, viewer);
  const offered = net.signal(candidate(host.port), false);
  assert.ok(offered.candidate.candidate.split(" ")[5] === String(back.address().port));
  assert.ok(net.signal(candidate(front.address().port, "srflx"), true));
  const offer = (bytes, from = host) => front.emit("message", bytes, from);
  const reply = (bytes, from = viewer) => back.emit("message", bytes, from);
  t.after(() => { if (!stun.closed) net.close(); });
  return { net, sockets, bind, stun, offer, reply, out: back.sent, back: front.sent,
    tick: ms => t.mock.timers.tick(ms) };
}

test("reserve room for host and return datagrams before emulating the link", async t => {
  const { net, sockets } = await bench(t);
  assert.deepEqual(sockets.map(udp => udp.getRecvBufferSize()), [65536, 524288, 524288]);
  assert.deepEqual(net.snapshot().simulation.receiveSocketBytes, [524288, 524288]);
  net.close();
});

for (const rtt of [0, 60, 100]) {
  test("baseline NAT and legacy snapshot with RTT " + rtt, async t => {
    const { net, stun, offer, reply, out, back, tick } = await bench(t, { KEEP_TEST_RTT_MS: String(rtt) });
    assert.equal(net.snapshot().kbps, null);
    net.limit(true);
    offer(packet());
    reply(packet("other", 40));
    if (rtt) {
      tick(rtt / 2 - 1);
      assert.equal(out.length + back.length, 0);
      tick(1);
    }
    assert.deepEqual([out[0].at, back[0].at], [rtt / 2, rtt / 2]);
    const { simulation, ...legacy } = net.snapshot();
    assert.deepEqual(legacy, { bytes: 1000, dropped: 0, losses: counts, rtt, kbps: 3500,
      queued: 0, peakQueue: 1000, offeredBytes: 1000, wireBytes: 1028, returnBytes: 40 });
    assert.equal(simulation.sentBytes, 1000);
    assert.equal(simulation.sentWireBytes, 1028);
    assert.equal(simulation.returnPath.sentBytes, 40);
    net.limit(false);
    assert.equal(net.snapshot().kbps, null);
    tick(649 - rtt / 2);
    assert.equal(stun.sent.length, 0);
    tick(1);
    assert.equal(stun.sent[0].at, 650);
    assert.equal(stun.sent[0].bytes.readUInt16BE(), 0x0101);
  });
}

test("reject invalid options before bind and release all sockets if setup fails", async t => {
  const sockets = mockNetwork(t, 2);
  await assert.rejects(network({ KEEP_TEST_KBPS: "0" }), /invalid-test-kbps/);
  assert.equal(sockets.length, 0);
  await assert.rejects(network({}), /^Error: test-net-bind-failure$/);
  assert.equal(sockets.length, 3);
  assert.ok(sockets.every(socket => socket.closed));
});

test("signaling and packet filters admit only the two mapped local peers", async t => {
  const { net, stun, bind, offer, reply, out, back, tick } = await bench(t, { KEEP_TEST_LOSS_EVERY: "2" });
  const other = { address: "10.1.2.4", port: host.port };
  assert.equal(net.signal(candidate(40101), false), null);
  assert.equal(net.signal(candidate(40002, "srflx"), true), null);
  assert.equal(net.signal(candidate(40001, "srflx", other.address), true), null);
  assert.equal(net.signal(candidate(40001), true), null);
  assert.equal(net.signal({ candidate: { candidate: "candidate:1 1" } }, true), null);
  const sdp = net.signal({ sdp: { sdp: "v=0\na=candidate:1 1 UDP\na=end-of-candidates\na=sendrecv" } }, true);
  assert.equal(sdp.sdp.sdp, "v=0\na=sendrecv");
  stun.emit("message", bind, other);
  stun.emit("message", bind, host);
  offer(packet(), other);
  offer(packet(), viewer);
  reply(packet(), { ...other, port: viewer.port });
  reply(packet(), host);
  offer(packet());
  reply(packet());
  tick(650);
  assert.deepEqual([stun.sent.length, out.length, back.length], [1, 1, 1]);
  assert.equal(net.snapshot().offeredBytes, 1000);
  assert.equal(net.snapshot().returnBytes, 1000);
  assert.equal(net.snapshot().dropped, 0);
});

test("near-threshold cap and the limited cap each drain at their own rate", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_OPEN_KBPS: "15000", KEEP_TEST_KBPS: "4000" });
  assert.equal(net.snapshot().kbps, 15000);
  for (let i = 0; i < 30; i++) offer(packet());
  assert.equal(net.snapshot().queued, 18000);
  tick(4);
  assert.equal(net.snapshot().queued, 11000);
  net.limit(true);
  tick(4);
  assert.equal(net.snapshot().kbps, 4000);
  assert.equal(net.snapshot().queued, 9000);
  net.limit(false);
  tick(4);
  assert.equal(net.snapshot().kbps, 15000);
  assert.equal(net.snapshot().queued, 1000);
});

test("upload bursts consume tokens only in capped phases without creating datagrams", async t => {
  const { net, offer, out, tick } = await bench(t, { KEEP_TEST_KBPS: "4000", KEEP_TEST_UPLOAD_KBPS: "4000",
    KEEP_TEST_UPLOAD_MS: "10", KEEP_TEST_UPLOAD_PERIOD_MS: "20" });
  net.limit(true);
  for (let i = 0; i < 30; i++) offer(packet());
  tick(10);
  assert.equal(net.snapshot().queued, 18000);
  assert.equal(net.snapshot().simulation.uploadBytes, 5000);
  net.limit(true);
  tick(10);
  assert.equal(net.snapshot().queued, 13000);
  tick(10);
  assert.equal(net.snapshot().queued, 13000);
  assert.equal(net.snapshot().simulation.uploadBytes, 10000);
  net.limit(false);
  tick(40);
  assert.equal(out.length, 30);
  const { simulation, bytes, wireBytes, queued } = net.snapshot();
  assert.deepEqual([simulation.uploadBytes, bytes, wireBytes, queued], [10000, 30000, 30840, 0]);
  net.limit(true);
  tick(2);
  assert.equal(net.snapshot().simulation.uploadBytes, 11000);
  assert.equal(out.length, 30);
});

test("jitter changes the outbound delay around the baseline while the return stays fixed", async t => {
  const { net, offer, out, reply, back, tick } = await bench(t,
    { KEEP_TEST_RTT_MS: "60", KEEP_TEST_JITTER_MS: "10" });
  offer(packet());
  reply(packet());
  tick(20);
  assert.equal(out.length, 1);
  assert.equal(back.length, 0);
  tick(10);
  tick(470);
  offer(packet());
  tick(39);
  assert.equal(out.length, 1);
  tick(1);
  assert.deepEqual([out[0].at, back[0].at, out[1].at], [20, 30, 540]);
  assert.equal(net.snapshot().simulation.jitterCount, 2);
  assert.equal(net.snapshot().simulation.jitterSumMs, 0);
});

test("distinguish intentional holds from packets actually overtaken and cancel pending holds", async t => {
  const { net, sockets, offer, out, tick } = await bench(t,
    { KEEP_TEST_REORDER_EVERY: "2", KEEP_TEST_REORDER_MS: "12" });
  const inputs = [packet(), packet("other"), packet("audio"), packet("data"), packet(), packet("audio")];
  inputs.slice(0, 4).forEach(bytes => offer(bytes));
  assert.deepEqual(out.map(row => inputs.indexOf(row.bytes)), [0, 1, 3]);
  tick(12);
  assert.deepEqual(out.map(row => inputs.indexOf(row.bytes)), [0, 1, 3, 2]);
  offer(inputs[4]);
  tick(12);
  offer(inputs[5]);
  assert.deepEqual(net.snapshot().simulation.held, { ...counts, video: 1, audio: 1 });
  assert.deepEqual(net.snapshot().simulation.reordered, { ...counts, audio: 1 });
  offer(packet());
  net.close();
  net.close();
  tick(700);
  assert.ok(sockets.every(socket => socket.closed));
  assert.equal(out.length, 6);
});

test("limited faults stop on release even under an open cap, without cancelling an older hold", async t => {
  const { net, offer, tick, out } = await bench(t, { KEEP_TEST_IMPAIRMENT: "limited",
    KEEP_TEST_OPEN_KBPS: "15000", KEEP_TEST_LOSS_EVERY: "4", KEEP_TEST_REORDER_EVERY: "2" });
  const batch = () => { for (const kind of ["video", "audio", "data", "video"]) offer(packet(kind)); };
  batch();
  assert.equal(out.length, 4);
  tick(20);
  net.limit(true);
  const before = net.snapshot();
  batch();
  tick(20);
  const stressed = net.window(before, net.snapshot());
  assert.equal(stressed.config.impairment, "limited");
  assert.deepEqual(stressed.forcedLosses, { ...counts, video: 1 });
  assert.deepEqual(stressed.held, { ...counts, audio: 1 });
  assert.deepEqual(stressed.reordered, { ...counts, audio: 1 });
  assert.equal(stressed.complete, true);

  const late = packet("audio");
  offer(late);
  const release = net.snapshot();
  assert.equal(release.simulation.pendingBytes, 1000);
  net.limit(false);
  batch();
  tick(20);
  const after = net.snapshot();
  assert.equal(out.at(-1).bytes, late);
  assert.equal(after.simulation.pendingBytes, 0);
  assert.equal(after.dropped, 1);
  const clean = net.window(release, after);
  assert.equal(clean.limitedMs, 0);
  assert.equal(clean.cappedMs, 20);
  assert.equal(clean.sentPackets, 5);
  assert.deepEqual(clean.forcedLosses, counts);
  assert.deepEqual(clean.held, counts);
  assert.deepEqual(clean.reordered, { ...counts, audio: 1 });
  assert.equal(clean.complete, true);

  for (const key of ["forcedLosses", "held"]) {
    const altered = structuredClone(after);
    altered.simulation[key].video++;
    assert.equal(net.window(release, altered).complete, false, key);
  }
  delete after.simulation.config.impairment;
  assert.deepEqual(net.window(release, after).missing, ["snapshots"]);
});

for (const [fault, counter] of [["LOSS", "forcedLosses"], ["REORDER", "reordered"]]) {
  test(fault + " alone counts only eligible traffic in the constrained phase", async t => {
    const { net, offer, tick } = await bench(t, { KEEP_TEST_IMPAIRMENT: "limited",
      ["KEEP_TEST_" + fault + "_EVERY"]: "2" });
    offer(packet());
    tick(20);
    net.limit(true);
    const before = net.snapshot();
    offer(packet());
    net.limit(true);
    offer(packet("audio"));
    offer(packet("data"));
    tick(20);
    const affected = net.window(before, net.snapshot());
    assert.equal(affected.complete, true);
    assert.deepEqual(affected[counter], { ...counts, audio: 1 });
    net.limit(false);
    const clear = net.snapshot();
    for (let i = 0; i < 3; i++) offer(packet());
    tick(20);
    const free = net.window(clear, net.snapshot());
    assert.deepEqual(free[counter], counts);
    assert.equal(free.complete, true);
    assert.equal(free.sentPackets, 3);
  });
}

test("limited faults must actually occur inside the constrained window", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_IMPAIRMENT: "limited",
    KEEP_TEST_LOSS_EVERY: "100", KEEP_TEST_REORDER_EVERY: "40" });
  net.limit(true);
  const before = net.snapshot();
  offer(packet());
  tick(20);
  assert.deepEqual(net.window(before, net.snapshot()).missing, ["loss", "reorder"]);
  net.limit(false);
  const open = net.snapshot();
  offer(packet());
  tick(20);
  assert.equal(net.window(open, net.snapshot()).complete, true);
});

test("classify queue overflow and deterministic loss separately without disclosing traffic", async t => {
  const { net, offer, reply, out, back } = await bench(t, { KEEP_TEST_LOSS_EVERY: "2", UNUSED: "private-value" });
  for (const kind of ["video", "other", "audio", "video", "data", "audio", "video"]) offer(packet(kind));
  reply(packet("audio"));
  assert.deepEqual([out.length, back.length], [4, 1]);
  net.limit(true);
  for (let i = 0; i < 37; i++) offer(packet("other"));
  const snap = net.snapshot();
  assert.equal(snap.peakQueue, 24000);
  assert.deepEqual(snap.losses, { video: 1, audio: 1, data: 1, other: 1 });
  assert.equal(snap.dropped, 4);
  assert.deepEqual(snap.simulation.forcedLosses, { ...counts, video: 1, audio: 1, data: 1 });
  assert.deepEqual(snap.simulation.queueLosses, { ...counts, other: 1 });
  assert.deepEqual(snap.simulation.offered, { video: 3, audio: 2, data: 1, other: 38 });
  assert.ok(!/10\.1\.2\.3|40100|40200|private-value|candidate|stun|Buffer/.test(JSON.stringify(snap)));
  snap.simulation.forcedLosses.audio = 0;
  snap.simulation.config.kbps = 1;
  assert.equal(net.snapshot().simulation.forcedLosses.audio, 1);
  assert.equal(net.snapshot().kbps, 3500);
});

test("closing retires timers, queued packets and late messages in both directions", async t => {
  const { net, sockets, stun, bind, offer, reply, tick } = await bench(t,
    { KEEP_TEST_RTT_MS: "100", KEEP_TEST_UPLOAD_KBPS: "1000" });
  net.limit(true);
  for (let i = 0; i < 20; i++) offer(packet());
  reply(packet("audio"));
  assert.equal(net.snapshot().queued, 8000);
  net.close();
  const snap = net.snapshot();
  assert.equal(snap.queued, 0);
  net.limit(false);
  offer(packet());
  reply(packet());
  stun.emit("message", bind, viewer);
  tick(2000);
  assert.deepEqual(net.snapshot(), snap);
  assert.ok(sockets.every(socket => socket.closed && !socket.sent.length));
});

test("fractional delays cannot reverse packets at 524.9 and 525.1 ms", async t => {
  const clock = manualClock(t);
  const { net, out, offer, sockets } = await bench(t, { KEEP_TEST_RTT_MS: "60", KEEP_TEST_JITTER_MS: "10" }, clock);
  sockets[2].defer = true;
  for (let i = 0; i < 10; i++) {
    const start = 1000 * i, first = packet(), second = packet("audio");
    clock.at(start + 524.9);
    offer(first);
    clock.at(start + 525.1);
    offer(second);
    clock.run(start + 563.5);
    assert.equal(out.length, 2 * i);
    clock.run(start + 565, true);
    assert.equal(out.length, 2 * i + 2);
    assert.ok(out.at(-2).bytes === first && out.at(-1).bytes === second);
    out.at(-1).done(null, 1000);
    out.at(-2).done(null, 1000);
  }
  assert.deepEqual(net.snapshot().simulation.reordered, counts);
  assert.equal(net.snapshot().simulation.sentPackets, 20);
});

test("late or stale callbacks cannot bypass deadlines, ties or real holds", async t => {
  const clock = manualClock(t);
  const { net, offer, out, sockets } = await bench(t,
    { KEEP_TEST_RTT_MS: "60", KEEP_TEST_REORDER_EVERY: "2", KEEP_TEST_REORDER_MS: "12" }, clock);
  const initial = clock.active()[0];
  const input = [packet(), packet("audio"), packet("other"), packet("data"), packet("video")];
  sockets[2].defer = true;
  input.forEach(bytes => offer(bytes));
  assert.equal(clock.active().length, 1);
  const early = clock.active()[0];
  clock.at(29);
  early.callback();
  assert.equal(out.length, 0);
  clock.run(45, true);
  initial.callback();
  early.callback();
  assert.deepEqual(out.map(item => input.indexOf(item.bytes)), [0, 2, 3, 1, 4]);
  assert.equal(net.snapshot().simulation.sentBytes, 0);
  out.toReversed().forEach(item => item.done(null, item.bytes.length));
  const { sentBytes, reordered } = net.snapshot().simulation;
  assert.equal(sentBytes, 5000);
  assert.deepEqual(reordered, { ...counts, audio: 1 });
  net.close();
  assert.equal(clock.active().length, 0);
});

test("an overtaking control datagram counts even if no newer eligible packet follows", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_REORDER_EVERY: "2" });
  offer(packet());
  offer(packet("data"));
  offer(packet("other"));
  tick(16);
  assert.deepEqual(net.snapshot().simulation.reordered, { ...counts, data: 1 });
});

test("a datagram above burst capacity cannot wedge the FIFO", async t => {
  const { net, offer, out, tick } = await bench(t);
  net.limit(true);
  offer(packet("data", 12001));
  offer(packet("video", 12000));
  offer(packet("audio", 500));
  tick(2);
  const { simulation, queued, losses, offeredBytes } = net.snapshot();
  assert.deepEqual(out.map(row => row.bytes.length), [12000, 500]);
  assert.equal(queued, 0);
  assert.deepEqual(losses, { ...counts, data: 1 });
  assert.deepEqual(simulation.oversizeLosses, losses);
  assert.equal(simulation.droppedBytes, 12001);
  assert.equal(offeredBytes, simulation.sentBytes + simulation.droppedBytes);
});

test("an overdue tick drains before admission, without hoarding idle credit", async t => {
  const clock = manualClock(t);
  const { net, offer, out } = await bench(t, { KEEP_TEST_KBPS: "4000" }, clock);
  net.limit(true);
  for (let i = 0; i < 36; i++) offer(packet());
  assert.equal(net.snapshot().queued, 24000);
  clock.at(20);
  offer(packet("data", 10000));
  assert.equal(net.snapshot().dropped, 0);
  assert.equal(net.snapshot().queued, 24000);
  assert.equal(out.length, 22);
  clock.at(1000);
  offer(packet("data", 12000));
  assert.equal(net.snapshot().queued, 24000);
  assert.equal(out.length, 34);
  offer(packet("audio"));
  assert.deepEqual(net.snapshot().simulation.queueLosses, { ...counts, audio: 1 });
});

test("the propagation ledger conserves both directions through close and late success", async t => {
  const { net, offer, reply, tick, sockets, out, back } = await bench(t, { KEEP_TEST_RTT_MS: "60" });
  net.limit(true);
  sockets[2].defer = sockets[1].defer = true;
  offer(packet());
  reply(packet("audio", 40));
  tick(30);
  out[0].done(null, 1000);
  for (let i = 0; i < 20; i++) offer(packet());
  reply(packet("audio", 50));
  const before = net.snapshot();
  assert.equal(before.simulation.sentBytes, 1000);
  assert.equal(before.simulation.pendingBytes, 12000);
  assert.equal(before.simulation.returnPath.pendingBytes, 90);
  net.close();
  back[0].done(null, 40);
  const after = net.snapshot();
  const s = after.simulation;
  assert.equal(s.cancelledQueuedBytes, 8000);
  assert.equal(s.cancelledBytes, 20000);
  assert.equal(s.pendingBytes + s.returnPath.pendingBytes, 0);
  assert.equal(s.returnPath.cancelledBytes, 90);
  assert.equal(after.offeredBytes, s.sentBytes + s.cancelledBytes + s.failedBytes + s.droppedBytes);
  assert.equal(after.bytes, s.sentBytes + s.cancelledBytes - s.cancelledQueuedBytes);
});

for (const index of [0, 1, 2]) {
  for (const type of ["socket", "callback"]) {
    test("sanitized " + type + " failure retires socket " + index + " and invalidates measurement", async t => {
      const { net, sockets, offer, reply, tick } = await bench(t);
      const failure = Error("private-value " + address + " " + host.port);
      const udp = sockets[index];
      if (type === "socket") udp.emit("error", failure);
      else {
        udp.defer = true;
        if (index === 0) tick(650);
        if (index === 1) reply(packet("audio"));
        if (index === 2) offer(packet());
        udp.sent[0].done(failure);
      }
      assert.ok(sockets.every(socket => socket.closed));
      assert.throws(() => net.snapshot(), error => {
        const metrics = error.snapshot.simulation;
        assert.equal(error.message, "test-net-udp-failure");
        assert.equal(metrics.socketErrors, type === "socket" ? 1 : 0);
        assert.equal(metrics.sendErrors, type === "callback" ? 1 : 0);
        if (type === "callback" && index === 2) assert.equal(metrics.failedBytes, 1000);
        if (type === "callback" && index === 1) assert.equal(metrics.returnPath.failedBytes, 1000);
        assert.ok(!/private-value|10\.1\.2\.3|40100/.test(JSON.stringify(error)));
        return true;
      });
    });
  }
}

test("window deltas require actual effects inside the selected interval", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_RTT_MS: "60", KEEP_TEST_JITTER_MS: "10",
    KEEP_TEST_LOSS_EVERY: "4", KEEP_TEST_REORDER_EVERY: "2", KEEP_TEST_UPLOAD_KBPS: "2000" });
  net.limit(true);
  const before = net.snapshot();
  for (let i = 0; i < 4; i++) offer(packet());
  tick(50);
  tick(450);
  offer(packet("data"));
  tick(60);
  const after = net.snapshot();
  const first = net.window(before, after);
  assert.equal(first.complete, true);
  assert.deepEqual(first.missing, []);
  assert.deepEqual([first.elapsedMs, first.cappedMs, first.limitedMs], [560, 560, 560]);
  assert.deepEqual([first.sentBytes, first.sentWireBytes, first.sentPackets], [4000, 4112, 4]);
  assert.equal(first.forcedLosses.video, 1);
  assert.equal(first.reordered.video, 1);
  assert.equal(first.uploadBytes, 37500);
  assert.equal(first.config.jitterMs, 10);
  offer(packet("audio", 60));
  tick(100);
  const second = network.window(after, net.snapshot());
  assert.equal(second.complete, false);
  assert.deepEqual(second.missing.sort(), ["jitter", "loss", "reorder", "upload"]);
  assert.equal(second.sentBytes, 60);
  assert.equal(second.sentWireBytes, 88);
  assert.deepEqual(second.forcedLosses, counts);
  assert.equal(network.window(after, before).complete, false);
  assert.equal(network.window(null, after).complete, false);
  assert.equal(network.window(before, before).complete, false);
});

test("a silent upload reservation alone does not show interference on real packets", async t => {
  const { net, offer, tick } = await bench(t,
    { KEEP_TEST_UPLOAD_KBPS: "1000", KEEP_TEST_UPLOAD_MS: "20", KEEP_TEST_UPLOAD_PERIOD_MS: "200" });
  net.limit(true);
  const before = net.snapshot();
  tick(100);
  offer(packet());
  tick(25);
  const result = net.window(before, net.snapshot());
  assert.equal(result.uploadBytes, 2500);
  assert.equal(result.complete, false);
  assert.deepEqual(result.missing, ["upload"]);
});

test("a synchronous failure while draining before admission still balances all offered bytes", async t => {
  const clock = manualClock(t);
  const { net, offer, sockets } = await bench(t, { KEEP_TEST_KBPS: "4000" }, clock);
  net.limit(true);
  for (let i = 0; i < 15; i++) offer(packet());
  sockets[2].send = () => { throw Error("private-value"); };
  clock.at(4);
  offer(packet("audio", 50));
  assert.throws(() => net.snapshot(), error => {
    const { offeredBytes, bytes, simulation: s } = error.snapshot;
    assert.equal(error.message, "test-net-udp-failure");
    assert.equal(offeredBytes, 15050);
    assert.equal(bytes, 13000);
    assert.equal(s.sentBytes, 12000);
    assert.equal(s.failedBytes, 1000);
    assert.equal(s.cancelledBytes, 2050);
    assert.equal(s.pendingBytes, 0);
    return true;
  });
});

test("exposure counts existing backlog that competes with a burst before the next offer", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_KBPS: "4000", KEEP_TEST_UPLOAD_KBPS: "2000" });
  net.limit(true);
  for (let i = 0; i < 20; i++) offer(packet());
  const before = net.snapshot();
  tick(12);
  const window = net.window(before, net.snapshot());
  assert.equal(window.sentBytes, 3000);
  assert.equal(window.uploadBusyBytes, 3000);
  assert.equal(window.cappedPackets, 3);
  assert.equal(window.complete, true);
});

test("a configured delay without a real inversion leaves reorder exposure inconclusive", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_REORDER_EVERY: "2" });
  const before = net.snapshot();
  offer(packet());
  offer(packet("audio"));
  tick(20);
  const window = net.window(before, net.snapshot());
  assert.deepEqual(window.held, { ...counts, audio: 1 });
  assert.deepEqual(window.reordered, counts);
  assert.deepEqual(window.missing, ["reorder"]);
  assert.equal(window.complete, false);
});


test("trace only counts the first eight video frame markers relative to each limit", async t => {
  const { net, offer, tick } = await bench(t, { KEEP_TEST_RTT_MS: "100", KEEP_TEST_TRACE: "1" });
  net.limit(true);
  const end = packet("video", 80);
  end[1] |= 128;
  offer(packet("video", 80));
  offer(packet("audio", 80));
  tick(7);
  for (let i = 0; i < 11; i++) offer(end);
  const timings = () => net.snapshot().simulation.videoMarkers;
  assert.deepEqual(timings().inMs, Array(8).fill(7));
  assert.deepEqual(timings().outMs, []);
  tick(50);
  assert.deepEqual(timings().outMs, Array(8).fill(57));
  net.limit(false);
  assert.deepEqual(timings(), { inMs: [], outMs: [] });
});
