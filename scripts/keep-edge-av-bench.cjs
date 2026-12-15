"use strict";


// Private child of edge_av_two_viewers. No browser code is loaded by the
// ordinary Edge test, a standalone import, or the pure --self-test branch.
const references = [[1, 60], [61, 120], [121, 180]];
const blockMs = 60000;
const expectedPilot = "source";
const receiverOptions = { enabled: true, physicalOutput: false, references };

function authorized(env, init) {
  return env.KEEP_TEST_AV === "1" && env.KEEP_TEST_AV_TONES === "1" && env.KEEP_TEST_AV_PILOT === "1" &&
    env.KEEP_TEST_STUN !== "1" && env.KEEP_AV_DEVICE_ID === undefined &&
    init?.type === "av_init" && init.continuityPilot === expectedPilot && Object.keys(init).length === 4 &&
    typeof init.limited === "boolean" && /^[a-f0-9]{32}$/.test(init.nonce) &&
    init.nonce === env.KEEP_AV_BENCH_NONCE;
}

function browserOptions(inherited) {
  // The browser, HTML video, worklet output and AudioContext sink all stay silent.
  const env = { ...inherited };
  for (const key of ["KEEP_TEST_AV", "KEEP_TEST_AV_TONES", "KEEP_TEST_AV_PILOT", "KEEP_AV_BENCH_NONCE"]) delete env[key];
  return { channel: "msedge", headless: true, timeout: 15000, env,
    args: ["--mute-audio", "--autoplay-policy=no-user-gesture-required",
      "--disable-background-networking", "--disable-sync", "--disable-breakpad", "--disable-crash-reporter"] };
}

function requests(write) {
  const waiting = new Map();
  let closed = false;
  const key = row => [row.type, row.name, row.nonce].join("/");
  return {
    ask(row) {
      const k = key(row);
      if (closed || waiting.has(k)) throw Error("invalid-request");
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          waiting.delete(k);
          reject(Error("reply-timeout"));
        }, row.type === "av_clock" ? 1200 : 10000);
        waiting.set(k, value => {
          clearTimeout(timer);
          waiting.delete(k);
          if (value) resolve(value); else reject(Error("pipe-closed"));
        });
        write(row);
      });
    },
    accept(row) {
      const answer = waiting.get(key(row));
      if (!answer) return false;
      answer(row);
      return true;
    },
    close() {
      closed = true;
      for (const answer of waiting.values()) answer();
    }
  };
}

function delta(before, after, key) {
  const a = before[key], b = after[key];
  // Late packets can lower the cumulative RTP loss counter.
  return Number.isSafeInteger(a) && Number.isSafeInteger(b) &&
    (key === "packetsLost" || b >= a) ? b - a : null;
}

function profileMatches(light, row) {
  return row.state === "connected" && row.canvas === !light &&
    row.width === (light ? 960 : 1920) && row.height === (light ? 540 : 1080);
}

function videoWindow(light, before, after, stable, pictures = {}) {
  const durationMs = after.at - before.at;
  const decoded = light ? delta(before, after, "decoded") : stable.decodedMain;
  const presented = light ? stable.presented.light : stable.presented.main;
  const opposite = light ? stable.presented.main : stable.presented.light;
  const fps = frames => frames == null || durationMs <= 0 ? null : 1000 * frames / durationMs;
  const audioPackets = delta(before, after, "audio");
  const proofs = delta(before, after, "proofs");
  const { distinctFrames, repeats, unreadable, regressions } = pictures;
  const confirmed = !stable.nativeMissed && pictures.incomplete === false && unreadable === 0 &&
    regressions === 0 && distinctFrames + repeats === presented && Number.isFinite(pictures.distinctMaxGapMs);
  const distinctMaxGapMs = confirmed ? pictures.distinctMaxGapMs : null;
  const transportFps = fps(presented), distinctFps = confirmed ? fps(distinctFrames) : null;
  return {
    durationMs, decodedFps: fps(decoded), transportFps, distinctFps, distinctFrames,
    presentedFps: confirmed && durationMs > 0 ? Math.min(transportFps, distinctFps) : null,
    repeats, unreadable, regressions, distinctMaxGapMs, transportMaxGapMs: stable.maxGapMs,
    maxGapMs: Math.max(stable.maxGapMs, confirmed ? distinctMaxGapMs : 0),
    nativeMissed: stable.nativeMissed, opposite,
    incomplete: !confirmed || stable.incomplete || durationMs < blockMs || stable.visibleMs !== durationMs ||
      !profileMatches(light, after) || !!opposite || !proofs || !audioPackets,
    audioPackets, proofs, packetsLost: delta(before, after, "packetsLost"),
    concealedSamples: delta(before, after, "concealedSamples")
  };
}

// This experiment fixes B at 3.5 Mbps. It never inherits a separate
// jitter, loss, reorder or upload experiment from the calling shell.
function fixedNetwork(create) {
  return create({});
}

function networkSummary(before, after, stats) {
  const config = stats?.config;
  if (!stats?.complete || !(stats.elapsedMs > 0) || !Number.isFinite(stats.elapsedMs) ||
      Math.abs(stats.limitedMs - stats.elapsedMs) > 0.001 || !Number.isFinite(stats.limitedMs) ||
      before.rtt !== 0 || after.rtt !== 0 || before.kbps !== 3500 || after.kbps !== 3500 ||
      config?.kbps !== 3500 || config.openKbps !== null || config.rtt !== 0 || config.jitterMs !== 0 ||
      config.lossEvery !== 0 || config.reorderEvery !== 0 || config.uploadKbps !== 0) throw Error("network");
  const rate = bytes => {
    if (!Number.isSafeInteger(bytes) || bytes <= 0) throw Error("network");
    return bytes * 8 / stats.elapsedMs;
  };
  const admittedKbps = rate(delta(before, after, "bytes"));
  const dropped = delta(before, after, "dropped");
  if (dropped === null || admittedKbps > 3600) throw Error("network");
  return { rttMs: config.rtt, limitedKbps: config.kbps, admittedKbps, dropped,
    sentKbps: rate(stats.sentBytes), sentWireKbps: rate(stats.sentWireBytes),
    offeredKbps: rate(delta(before, after, "offeredBytes")),
    offeredWireKbps: rate(delta(before, after, "wireBytes")) };
}

async function measure({ views, rpc, network, write, pause, now, aggregate }) {
  const { createTimeline, selectsLight } = require("./keep-edge-continuity.cjs");
  const { imageWindow } = require("./keep-edge-av.cjs");
  const timelines = views.map(() => createTimeline());
  if (network) timelines[1].record({ kind: "limit", at: 0, hot: false });
  const light = i => !!network && i === 1;
  const all = action => Promise.all(views.map(action));
  const snapshots = async () => {
    const rows = await all(async (view, i) => {
      const { media, ...row } = await view.snapshot();
      if (!row.muted || row.attached === false || row.av.failure ||
          ["disconnected", "failed", "closed"].includes(row.state)) throw Error("receiver");
      for (const event of media) timelines[i].record(event);
      return row;
    });
    write({ type: "av_alive" });
    return rows;
  };
  async function calibrate() {
    const rounds = await all(view => view.calibrate());
    if (rounds.some(round => !round.samples)) throw Error("clock");
  }

  // Do not arm the source until both tracks, private routes and decoders are
  // live. Include the entire visible startup in the continuity/flash totals.
  const expires = now() + 45000;
  const join = await snapshots();
  let previous = join, warmup = join, ready = 0;
  while (ready < 4) {
    if (now() >= expires) throw Error("startup");
    await pause(250);
    const rows = await snapshots();
    const stable = rows.every((row, i) => row.attached && row.av.attached &&
      row.av.inputFrames > 0 && row.proofs > 0 && row.audio > previous[i].audio &&
      (light(i) ? selectsLight(row, previous[i]) :
        profileMatches(false, row) && row.acks > previous[i].acks));
    if (stable && !ready) warmup = rows;
    ready = stable ? ready + 1 : 0;
    previous = rows;
  }
  // Verify that each silent worklet is still consuming its track. The
  // browser batches several render quanta, independently of our snapshots.
  if (!previous.every((row, i) => row.av.inputFrames > warmup[i].av.inputFrames)) throw Error("receiver");
  await calibrate();
  const arm = await rpc.ask({ type: "av_arm" });
  const lead = (arm.startQpcUs - arm.sendQpcUs) / 1000;
  if (!(lead > 0 && lead <= 2000)) throw Error("schedule");
  await pause(lead);

  // A/V uses the exact pre-programmed QPC boundaries. Video and cumulative
  // RTP counters bracket three adjacent windows on each page's own clock.
  const start = await snapshots();
  const cuts = [start];
  const proxy = network?.snapshot();
  let before = start;
  for (const _ of references) {
    let remaining = blockMs, after;
    do {
      await pause(Math.max(1, Math.min(1000, Math.ceil(remaining))));
      after = await snapshots();
      remaining = blockMs - Math.min(...after.map((row, i) => row.at - before[i].at));
    } while (remaining > 0);
    cuts.push(after);
    before = after;
  }
  const proxyEnd = network?.snapshot();
  await pause(1500); // Drain the last marker and the trailing playout interval.
  await calibrate();
  const tail = await snapshots();
  const observations = await all(view => view.finish());
  if (observations.some(row => row.output !== "none")) throw Error("receiver");
  const { source } = await rpc.ask({ type: "av_source" });
  if (source?.continuityPilot !== expectedPilot) throw Error("receiver");
  const results = await all(async (_, i) => {
    // Delay all three summaries until the final drain. A late native callback
    // belongs to its presentation time, even when received in the next block.
    const windows = cuts.slice(1).map((rows, n) => {
      const from = cuts[n][i], to = rows[i];
      const stable = timelines[i].summarize(from.at, to.at, { excludeStart: true });
      return videoWindow(light(i), from, to, stable, imageWindow(observations[i].images, from.at, to.at));
    });
    const stats = await aggregate({ source, receiver: observations[i], expectedPilot,
      packetsLost: delta(start[i], before[i], "packetsLost"),
      concealedSamples: delta(start[i], before[i], "concealedSamples") });
    const { reason, ...sync } = stats.sync;
    const { firstFrameMs } = timelines[i].summarize(join[i].at, tail[i].at);
    const first = join[i].at + (firstFrameMs ?? 0);
    const full = timelines[i].summarize(first, tail[i].at);
    const pictures = imageWindow(observations[i].images, first, tail[i].at);
    const distinctMaxGapMs = pictures.incomplete || full.nativeMissed ? null : pictures.distinctMaxGapMs;
    return {
      role: i ? "B" : "A", profile: light(i) ? "light" : "main", windows,
      transportMaxGapMs: full.maxGapMs, distinctMaxGapMs,
      maxGapMs: Math.max(full.maxGapMs, distinctMaxGapMs ?? 0),
      firstFrameMs, switches: full.switches,
      fallbackCount: full.fallbackCount, hiddenMainCount: full.hiddenMainCount,
      switchesPerMinute: full.switchesPerMinute, maxUnobservedMs: full.maxUnobservedMs,
      peakPlayableMs: full.peakPlayableMs, ...(light(i) && { flashFrames: full.flashFrames }),
      incomplete: pictures.incomplete || full.incomplete || firstFrameMs == null || full.visibleMs !== tail[i].at - first ||
        windows.some(w => w.incomplete),
      audio: stats.audio, sync, diagnostics: { ...stats.diagnostics,
        expectedSourcePulses: 180, sourcePulseMs: 72 }
    };
  });
  if (!network) return { results };
  return { results, network: networkSummary(proxy, proxyEnd, network.window(proxy, proxyEnd)) };
}

async function run() {
  const readline = require("node:readline");
  const { setTimeout: wait } = require("node:timers/promises");
  const input = readline.createInterface({ input: process.stdin, terminal: false });
  const lines = input[Symbol.asyncIterator]();
  const stop = new AbortController();
  let browser, network, rpc, write, report;
  let pages = [];
  try {
    const init = JSON.parse((await lines.next()).value);
    if (!authorized(process.env, init)) throw Error("authorization");
    const shared = require("./keep-edge-route.cjs");
    const { installEdgeAv, aggregateEdgeAv } = require("./keep-edge-av.cjs");
    write = shared.write;
    rpc = requests(write);
    const install = async (page, name) => {
      await page.exposeFunction("keepAvClock", request => {
        if (request?.type !== "av_clock" || !Number.isSafeInteger(request.nonce) ||
            request.nonce < 1 || request.nonce > 12) throw Error("clock-probe");
        return rpc.ask({ type: "av_clock", name, nonce: request.nonce });
      });
      const ok = await installEdgeAv(page, receiverOptions);
      if (!ok) throw Error("install");
    };
    browser = await shared.chromium.launch(browserOptions(process.env));
    if (init.limited) {
      network = await fixedNetwork(require("./keep-edge-net.cjs"));
      network.limit(true); // B only, before any offer, until the browser exits.
    }
    pages = await Promise.all([shared.viewer(browser, "A", false, undefined, install),
      shared.viewer(browser, "B", true, network, install)]);
    const views = pages.map(page => ({
      snapshot: () => page.evaluate(() => window.snapshot()),
      calibrate: () => page.evaluate(() => window.keepEdgeAv.calibrate()),
      finish: () => page.evaluate(() => window.keepEdgeAv.finish())
    }));
    const receive = async () => {
      for await (const line of lines) {
        const message = JSON.parse(line);
        if (rpc.accept(message)) continue;
        if (!["A", "B"].includes(message.to) || !message.data) throw Error("unexpected-command");
        await shared.forwardSignal(pages, network, message);
      }
      throw Error("eof");
    };
    write({ type: "av_boot", continuityPilot: expectedPilot });
    report = await Promise.race([receive(), measure({ views, rpc, network, write,
      pause: ms => wait(ms, undefined, { signal: stop.signal }), now: () => performance.now(),
      aggregate: aggregateEdgeAv })]);
  } catch (error) {
    // Never echo exceptions, browser logs, private clock data or signal payloads.
    const stage = ["receiver", "startup", "clock", "schedule", "network", "install",
      "unexpected-command", "eof", "reply-timeout"].includes(error.message) ? error.message : "edge";
    write?.({ type: "av_failure", stage });
    throw error;
  } finally {
    stop.abort();
    rpc?.close();
    input.close();
    process.stdin.destroy();
    network?.close();
    await Promise.allSettled(pages.map(page => page.evaluate(async () => {
      try { await window.keepEdgeAv.finish(); } finally { window.cleanup(); }
    })));
    await browser?.close();
  }
  write({ type: "av_result", data: report });
}

// Pure contract checks, including when the environment contains both opt-ins.
function selfTest() {
  const test = require("node:test");
  const assert = require("node:assert/strict");

  test("legacy entry stays muted without A/V modules even when both opt-ins leak", async () => {
    const source = require("node:fs").readFileSync(require.resolve("./keep-edge-route.cjs"), "utf8");
    const launches = [], entry = { exports: {} };
    const fakeRequire = name => {
      if (["./keep-edge-continuity.cjs", "./keep-edge-windows.cjs"].includes(name)) return require(name);
      if (["node:fs", "node:path", "node:module", "node:readline"].includes(name)) return {};
      if (name !== "@playwright/test") throw Error("unexpected legacy import");
      return { chromium: { launch(options) { launches.push(options); throw Error("stub"); } } };
    };
    fakeRequire.main = entry;
    fakeRequire.resolve = name => name;
    const env = { KEEP_TEST_AV: "1", KEEP_TEST_AV_TONES: "1", KEEP_TEST_AV_PILOT: "1", KEEP_TEST_AV_LIMITED: "1" };
    require("node:vm").runInNewContext(source, { module: entry, require: fakeRequire,
      process: { env, stdout: { write() {} } } });
    assert.equal(launches.length, 1);
    assert.ok(launches[0].args.includes("--mute-audio"));
    let settings;
    const page = { addInitScript() {}, exposeFunction() {}, goto() {}, evaluate(_, params) { settings = params; } };
    const stub = { newContext: () => ({ route() {}, newPage: () => page }) };
    await entry.exports.viewer(stub, "A", false);
    assert.equal(settings.av, false);
  });

  test("Edge only observes input, always silences the worklet and forbids a physical sink", () => {
    const options = browserOptions({});
    assert.ok(options.args.includes("--mute-audio"));
    assert.equal(options.ignoreDefaultArgs, undefined);
    assert.equal(receiverOptions.physicalOutput, false);
    const source = require("node:fs").readFileSync(require.resolve("./keep-fhd-worklet.mjs"), "utf8");
    let Probe;
    const messages = [];
    const globals = { currentFrame: 0, sampleRate: 48000, registerProcessor(name, ctor) { Probe = ctor; },
      AudioWorkletProcessor: class { port = { postMessage: message => messages.push(message) }; } };
    require("node:vm").runInNewContext(source, globals);
    const probe = new Probe({ processorOptions: { edgeAv: true } });
    const input = new Float32Array(128).fill(0.003);
    const out = new Float32Array(128).fill(1);
    probe.process([[input]], [[out]]);
    assert.ok(out.every(value => value === 0));
    probe.port.onmessage({ data: { type: "finish" } });
    assert.equal(messages[0].inputFrames, 128);
    assert.equal(messages[0].spans[0][1], 128);
  });

  function fixture(origin) {
    const end = origin + 181000;
    const source = { references, continuityPilot: "source", boundariesQpcUs: [0, 60, 120, 180].map(s => origin * 1000 + s * 1e6),
      markers: [], captures: [], clockValid: true, captureGaps: 0, maxCaptureGapUs: 17000 };
    const receiver = { references, output: "none", attached: true, complete: true, sampleRate: 48000,
      visual: [], pulses: [], fromFrame: 0, untilFrame: end * 48, inputFrames: end * 48,
      clock: [origin - 500, end].map(ms => ({ t0Ms: ms - 1, t3Ms: ms + 1,
        recvQpcUs: ms * 1000, sendQpcUs: ms * 1000 })),
      timings: Array.from({ length: Math.ceil(end / 250) + 1 }, (_, i) => Math.min(end, i * 250))
        .map(ms => ({ ms, currentTime: ms / 1000, state: "running" })),
      spans: [[(origin + 50) * 48, (origin + 180050) * 48]] };
    for (let id = 1; id <= 180; id++) {
      const at = origin + 1000 * id - 500, seq = id * 60;
      source.markers.push({ id, atQpcUs: at * 1000 });
      source.captures.push({ id, seq, captureQpcUs: (at + 10) * 1000 });
      receiver.visual.push({ id, seq, ms: at + 35 });
      const time = (at + 50) / 1000;
      receiver.pulses.push({ id, time, observedMs: at + 130, stamp: { contextTime: time, performanceTime: at + 50 } });
    }
    return { source, receiver };
  }

  test("the source stays silent if either receiver stops processing before arming", async () => {
    for (const stalled of [0, 1]) {
      let now = 100, arms = 0;
      const views = [0, 1].map(i => ({
        async snapshot() {
          return { at: now, media: [], state: "connected", muted: true, attached: true,
            av: { attached: true, inputFrames: i === stalled ? (now === 100 ? 0 : 128) : now * 48 },
            canvas: true, width: 1920, height: 1080, proofs: now, audio: now, acks: now };
        },
        async calibrate() { return { samples: 6 }; }
      }));
      const rpc = { ask() { arms++; throw Error("armed"); } };
      await assert.rejects(measure({ views, rpc, write() {}, pause: ms => { now += ms; },
        now: () => now }), /receiver/);
      assert.equal(arms, 0);
    }
  });

  test("three 60 s windows, two calibrations per viewer and one protected lifetime", async () => {
    for (const [limited, repeated] of [[false, false], [true, false], [false, true]]) {
      let now = 100, armed, ended;
      const calls = [[], []];
      const views = calls.map((log, i) => {
        const light = !!i && limited;
        let seq = 0, late;
        const images = [];
        return {
          async snapshot() {
            const media = late ? [late] : [];
            if (!seq && !light) media.push({ kind: "show", at: now });
            const target = Math.floor(now * (light ? 30 : 60) / 1000);
            while (seq < target) {
              const at = ++seq * 1000 / (light ? 30 : 60);
              if (!light) media.push({ kind: "decoded", at, seq });
              media.push({ kind: light ? "native" : "draw", at, seq });
            }
            if (light) late = media.pop();
            for (const event of media) if (event.kind === "native" || event.kind === "draw") {
              images.push({ ms: event.at, seq: repeated && i ? Math.floor(event.seq / 2) : event.seq });
            }
            return { at: now, media, state: "connected", muted: true, attached: true,
              av: { attached: true, inputFrames: now * 48 }, canvas: !light,
              width: light ? 960 : 1920, height: light ? 540 : 1080,
              proofs: now, packetsLost: 0, concealedSamples: 0, audio: now, decoded: seq,
              nativeFrames: seq, acks: seq, directNow: true, preference: "auto", proofAt: now };
          },
          async calibrate() { log.push(now); return { samples: 6 }; },
          async finish() { log.push("finish"); return { private: 123456, output: "none", images }; }
        };
      });
      const rpc = { ask(row) {
        if (row.type === "av_arm") {
          armed = now + 2000;
          return { startQpcUs: armed * 1000, sendQpcUs: now * 1000 };
        }
        assert.equal(row.type, "av_source");
        ended = now;
        return { source: fixture(armed).source };
      } };
      const network = limited ? { snapshot() { return { rtt: 0, kbps: 3500, bytes: now * 400,
        offeredBytes: now * 450, wireBytes: now * 500, dropped: 9,
        simulation: { elapsedMs: now } }; },
        window(a, b) {
          const elapsedMs = b.simulation.elapsedMs - a.simulation.elapsedMs;
          return { complete: true, elapsedMs, limitedMs: elapsedMs, sentBytes: elapsedMs * 390,
            sentWireBytes: elapsedMs * 410, config: { kbps: 3500, rtt: 0, openKbps: null,
              jitterMs: 0, lossEvery: 0, reorderEvery: 0, uploadKbps: 0 } };
        }
      } : null;
      const report = await measure({ views, rpc, network, write() {}, pause: ms => { now += ms; },
        now: () => now, aggregate: async ({ source, receiver, expectedPilot }) => {
          assert.equal(receiver.private, 123456);
          assert.equal(expectedPilot, "source");
          return require("./keep-edge-av.cjs").aggregateEdgeAv({ source, expectedPilot, receiver: fixture(armed).receiver,
            packetsLost: 0, concealedSamples: 0 });
        } });
      assert.equal(report.results[1].profile, limited ? "light" : "main");
      assert.equal(report.results[0].profile, "main");
      if (limited) assert.deepEqual(report.network, { rttMs: 0, limitedKbps: 3500, admittedKbps: 3200,
        sentKbps: 3120, offeredKbps: 3600, offeredWireKbps: 4000, sentWireKbps: 3280, dropped: 0 });
      assert.doesNotMatch(JSON.stringify(report), /private|QpcUs|seq"|stamp"|reason"|captures"|visual"|pulses"|images"/);
      for (const [i, row] of report.results.entries()) {
        assert.equal(row.windows.length, 3);
        assert.equal(row.fallbackCount, 0);
        assert.equal(row.hiddenMainCount, 0);
        assert.ok(row.windows.every(w => w.durationMs >= 60000 && !w.incomplete));
        assert.ok(row.windows.every(w => w.transportFps === (limited && i ? 30 : 60)));
        assert.ok(row.windows.every(w => w.presentedFps === ((limited || repeated) && i ? 30 : 60)));
        assert.ok(row.windows.every(w => w.distinctFps === w.presentedFps &&
          w.repeats === (repeated && i ? 1800 : 0)));
        assert.equal(row.diagnostics.output, "none");
        assert.equal(row.diagnostics.continuityPilot, "source");
        assert.equal(row.audio.continuityPilot, "source");
        assert.equal(row.diagnostics.expectedSourcePulses, 180);
        assert.equal(row.diagnostics.sourcePulseMs, 72);
        assert.equal(row.sync.pairs, 180);
        assert.equal(row.sync.p95Ms, 15);
        assert.equal(row.sync.capture.p95, 25);
        assert.equal(row.audio.verdict, "aprovado");
        assert.equal(row.diagnostics.physicalOutputVerified, false);
        assert.ok(calls[i][0] < armed && calls[i][1] >= armed + 180000 && calls[i][1] <= ended);
        assert.equal(calls[i][2], "finish");
      }
    }
  });

  test("the fixed A/V limit uses an empty scenario environment", async () => {
    const result = await fixedNetwork(async env => {
      assert.deepEqual(env, {});
      return { fixed: true };
    });
    assert.equal(result.fixed, true);
    const before = { bytes: 0, offeredBytes: 0, wireBytes: 0, dropped: 0, kbps: 3500, rtt: 0 };
    const after = { ...before, bytes: 350000, offeredBytes: 400000, wireBytes: 450000 };
    const window = { complete: true, elapsedMs: 1000, limitedMs: 1000, sentBytes: 340000,
      sentWireBytes: 375000, config: { kbps: 3500, rtt: 0, openKbps: null,
        jitterMs: 0, lossEvery: 0, reorderEvery: 0, uploadKbps: 0 } };
    assert.equal(networkSummary(before, after, window).sentKbps, 2720);
    for (const change of [{ complete: false }, { sentBytes: 0 }, { limitedMs: 900 },
      { config: { ...window.config, jitterMs: 4 } }, { config: { ...window.config, lossEvery: 100 } }])
      assert.throws(() => networkSummary(before, after, { ...window, ...change }), /network/);
  });

  test("requires a private pipe handshake, all three opt-ins and no public STUN", () => {
    const nonce = "a".repeat(32);
    const env = { KEEP_TEST_AV: "1", KEEP_TEST_AV_TONES: "1", KEEP_TEST_AV_PILOT: "1", KEEP_AV_BENCH_NONCE: nonce };
    const init = { type: "av_init", nonce, limited: true, continuityPilot: "source" };
    assert.equal(authorized(env, init), true);
    for (const change of [{ KEEP_TEST_AV: "" }, { KEEP_TEST_AV_TONES: "0" }, { KEEP_TEST_AV_PILOT: undefined },
      { KEEP_TEST_AV_PILOT: "0" }, { KEEP_TEST_AV_PILOT: "true" },
      { KEEP_TEST_STUN: "1" }, { KEEP_AV_DEVICE_ID: "other" }, { KEEP_AV_BENCH_NONCE: "" }]) {
      assert.equal(authorized({ ...env, ...change }, init), false);
    }
    for (const change of [{ type: "offer" }, { nonce: "b".repeat(32) }, { limited: 1 },
      { continuityPilot: "post-capture" }, { continuityPilot: undefined }, { deviceId: "other" },
      { physicalOutput: true }, { env: {} }]) {
      assert.equal(authorized(env, { ...init, ...change }), false);
    }
  });

  test("identical clock probes from different receivers cannot cross", async () => {
    const sent = [], rpc = requests(message => sent.push(message));
    const a = rpc.ask({ type: "av_clock", name: "A", nonce: 1 });
    const b = rpc.ask({ type: "av_clock", name: "B", nonce: 1 });
    assert.equal(rpc.accept({ ...sent[1], nonce: 2 }), false);
    assert.ok(rpc.accept({ ...sent[1], recvQpcUs: 200 }));
    assert.ok(rpc.accept({ ...sent[0], recvQpcUs: 100 }));
    assert.equal((await a).recvQpcUs, 100);
    assert.equal((await b).recvQpcUs, 200);
    assert.equal(rpc.accept(sent[0]), false);
    const orphan = rpc.ask({ type: "av_source" });
    rpc.close();
    await assert.rejects(orphan);
  });

  test("counts visible profile and decoded cadence separately, without raw events", () => {
    const before = { at: 12, decoded: 11, audio: 2, proofs: 1, packetsLost: 4, concealedSamples: 8 };
    const after = { at: 60012, decoded: 1811, audio: 3002, proofs: 5, packetsLost: 3,
      concealedSamples: 15, width: 960, height: 540, canvas: false, state: "connected" };
    const stable = { decodedMain: 3480, presented: { main: 0, light: 1710 }, maxGapMs: 244,
      visibleMs: 60000, incomplete: false, gaps: [{ at: 1234 }], flashFrames: 0 };
    const pictures = { distinctFrames: 1710, distinctMaxGapMs: 245, repeats: 0,
      regressions: 0, unreadable: 0, incomplete: false };
    const light = videoWindow(true, before, after, stable, pictures);
    assert.equal(light.decodedFps, 30);
    assert.equal(light.presentedFps, 28.5);
    assert.equal(light.transportMaxGapMs, 244);
    assert.equal(light.maxGapMs, 245);
    assert.equal(light.durationMs, 60000);
    assert.equal(light.incomplete, false);
    assert.equal(light.packetsLost, -1);
    assert.equal(light.concealedSamples, 7);
    assert.ok(!("gaps" in light));
    const main = videoWindow(false, before, { ...after, canvas: true, width: 1920, height: 1080 },
      { ...stable, presented: { main: 3420, light: 0 } }, { ...pictures, distinctFrames: 3420 });
    assert.equal(main.decodedFps, 58);
    assert.equal(main.presentedFps, 57);
    assert.equal(main.incomplete, false);
    assert.equal(videoWindow(true, before, after, stable).incomplete, true);
    assert.equal(videoWindow(true, before, after, stable, { ...pictures, distinctFrames: 1709 }).incomplete, true);
    assert.equal(videoWindow(true, before, after, stable, { ...pictures, regressions: 1 }).incomplete, true);
    const missed = videoWindow(true, before, after, { ...stable, nativeMissed: 2 },
      { ...pictures, distinctMaxGapMs: 300 });
    assert.equal(missed.distinctMaxGapMs, null);
    assert.equal(missed.incomplete, true);
    assert.equal(videoWindow(false, before, after, stable).incomplete, true);
    assert.equal(videoWindow(true, before, after, { ...stable, visibleMs: 59999 }).incomplete, true);
    assert.equal(videoWindow(true, before, { ...after, concealedSamples: 0 }, stable).concealedSamples, null);
    assert.equal(videoWindow(true, before, { ...after, packetsLost: null }, stable).packetsLost, null);
  });
}

if (require.main === module) {
  if (process.argv[2] === "--self-test") selfTest();
  else if (process.argv[2] === "--private-av" && !process.stdin.isTTY && !process.stdout.isTTY &&
      /^[a-f0-9]{32}$/.test(process.env.KEEP_AV_BENCH_NONCE)) {
    run().catch(() => { process.exitCode = 1; });
  } else process.exitCode = 1;
}
