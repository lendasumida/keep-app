import test from "node:test";
import assert from "node:assert/strict";
import pilot from "./keep-edge-audio.cjs";
import fs from "node:fs";
import vm from "node:vm";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const entrySource = fs.readFileSync(require.resolve("./keep-edge-route.cjs"), "utf8");
function entry(env, launch = true) {
  const launches = [], messages = [], target = { exports: {} };
  function load(name) {
    if (name === "@playwright/test") return { chromium: { launch(options) {
      launches.push(options);
      throw Error("test-stop");
    } } };
    return require(name);
  }
  load.resolve = name => name;
  load.main = launch ? target : undefined;
  vm.runInNewContext(entrySource, { module: target, require: load, setTimeout: fn => queueMicrotask(fn),
    process: { env, stdout: { write: str => messages.push(JSON.parse(str)) } } });
  return { launches, messages, route: target.exports };
}

test("synthetic observation uses the fixed local module without a network route", async () => {
  const watcher = pilot.createPilot({ KEEP_TEST_AUDIO_PILOT: "1" });
  const source = fs.readFileSync(require.resolve("./keep-fhd-worklet.mjs"), "utf8");
  let calls = 0;
  const page = { evaluate(fn, params) {
    calls++;
    assert.equal(params.worklet, source);
    assert.equal(params.options.physicalOutput, false);
    assert.equal(params.options.enabled, true);
    return true;
  } };
  await watcher.install(page);
  assert.equal(calls, 1);
  await assert.rejects(watcher.install({ evaluate: async () => false }), /invalid-test-audio-pilot/);
});

function graph(changes = {}) {
  // 3 s at 48 kHz. The first 50 ms precede actual playout.
  return {
    output: "none", attached: true, complete: true, failure: null,
    sampleRate: 48000, fromFrame: 0, untilFrame: 144000, inputFrames: 144000,
    timings: Array.from({ length: 12 }, (_, i) => ({
      ms: 250 * (i + 1), currentTime: (i + 1) / 4, state: "running"
    })),
    spans: [[2400, 144000]], weak: [], ...changes
  };
}

const before = { muted: true, attached: true, at: 500, audio: 23, packetsLost: 1, concealedSamples: 960 };
const after = { muted: true, attached: true, at: 2998, audio: 145, packetsLost: 3, concealedSamples: 2880 };
const measure = (changes, end = after, completed = true) =>
  pilot.summarizePilot(graph(changes), before, end, completed);

test("the synthetic Opus observation counts post-start samples and separates loss from silence", async () => {
  const result = await measure();
  assert.equal(result.verdict, "aprovado");
  assert.equal(result.complete, true);
  assert.equal(result.continuityPilot, "internal-opus");
  assert.equal(result.internalOnly, true);
  assert.equal(result.physicalOutputVerified, false);
  assert.equal(result.observedMs, 2950);
  assert.equal(result.counterWindowMs, 2498);
  assert.equal(result.preRollMs, 450);
  assert.equal(result.firstSignalFrameMs, 50);
  assert.equal(result.startupVerdict, null);
  assert.equal(result.maxGapSamples, 0);
  assert.equal(result.gapSamples, 0);
  assert.equal(result.playedSamples, 141600);
  assert.equal(result.packetsLost, 2);
  assert.equal(result.concealedSamples, 1920);
  assert.equal(result.windows, undefined);
  for (const field of ["spans", "timings", "clock", "visual", "pulses", "images"]) {
    assert.equal(field in result, false);
  }
  const late = await measure({}, { ...after, packetsLost: 0 });
  assert.equal(late.packetsLost, -1);
  assert.equal(late.verdict, "aprovado");
});

test("one 4800-sample gap crossing a phase boundary is 100 ms, even if the video test failed", async () => {
  const spans = [[2400, 46000], [50800, 144000]];
  for (const completed of [true, false]) {
    const result = await measure({ spans }, after, completed);
    assert.equal(result.verdict, "reprovado");
    assert.equal(result.complete, completed);
    assert.equal(result.maxGapSamples, 4800);
    assert.equal(result.maxGapMs, 100);
    assert.equal(result.gaps, 1);
    assert.equal(result.gapSamples, 4800);
  }
});

test("a 4799-sample gap remains below the threshold and a trailing gap is preserved", async () => {
  const result = await measure({ spans: [[2400, 46000], [50799, 141600]] });
  assert.equal(result.verdict, "aprovado");
  assert.equal(result.gaps, 2);
  assert.equal(result.maxGapSamples, 4799);
  assert.equal(result.gapSamples, 7199);
  assert.equal(result.maxGapMs, 4799 / 48);
  const cut = await measure({ spans: [[2400, 139200]] });
  assert.equal(cut.verdict, "reprovado");
});

test("a weak edge near 100 ms or incomplete coverage cannot certify the observation", async () => {
  const weak = await measure({ spans: [[2400, 46000], [50800, 144000]], weak: [[46000, 46128, 128]] });
  assert.equal(weak.uncertainAudio, true);
  assert.equal(weak.verdict, "inconclusivo");
  assert.equal((await measure({}, after, false)).verdict, "inconclusivo");
  for (const change of [{ output: "default" }, { attached: false }, { complete: false },
    { sampleRate: 44100 }, { failure: "processor" }, { inputFrames: 5 },
    { spans: [[2400, 144001]] }, { timings: graph().timings.slice(0, -1) },
    { timings: graph().timings.slice(2) }, { timings: graph().timings.filter(t => t.ms !== 1000) }]) {
    assert.equal((await measure(change)).verdict, "inconclusivo", JSON.stringify(change));
  }
  for (const change of [{ muted: false }, { audio: 23 }, { packetsLost: undefined },
    { concealedSamples: 100 }, { at: 3200 }]) {
    assert.equal((await measure({}, { ...after, ...change })).verdict, "inconclusivo");
  }
});

test("startup exclusion cannot skip a long silence already inside the measured phase", async () => {
  const result = await measure({ spans: [[36000, 144000]] });
  assert.equal(result.verdict, "reprovado");
  assert.equal(result.maxGapSamples, 12000);
});

test("a local pilot requires explicit opt-in and no outside STUN server, with browser mute preserved", async () => {
  const standard = entry({ KEEP_TEST_AV_PILOT: "1" });
  assert.ok(standard.launches[0].args.includes("--mute-audio"));
  assert.ok(!standard.launches[0].args.includes("--autoplay-policy=no-user-gesture-required"));
  const enabled = entry({ KEEP_TEST_AUDIO_PILOT: "1" });
  assert.ok(enabled.launches[0].args.includes("--mute-audio"));
  assert.ok(enabled.launches[0].args.includes("--autoplay-policy=no-user-gesture-required"));
  for (const env of [{ KEEP_TEST_AUDIO_PILOT: "1", KEEP_TEST_STUN: "1" }, { KEEP_TEST_AUDIO_PILOT: "on" }]) {
    const rejected = entry(env);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(rejected.launches.length, 0);
    assert.equal(rejected.messages[0].failure, "invalid-test-audio-pilot");
  }
});

test("the pilot observer retains the first baseline and isolates each receiver", async () => {
  const watcher = pilot.createPilot({ KEEP_TEST_AUDIO_PILOT: "1" });
  watcher.start([before, before]);
  watcher.start([after, after]);
  watcher.observe([after, after]);
  const page = receiver => ({ evaluate: async () => receiver });
  const results = await watcher.finish([page(graph()), page(graph({ spans: [[2400, 139000]] }))], true);
  assert.deepEqual(results.map(v => [v.role, v.verdict, v.packetsLost, v.maxGapSamples]),
    [["A", "aprovado", 2, 0], ["B", "reprovado", 2, 5000]]);
  const interrupted = await watcher.finish([page(null), page({ failure: "sensitive-content" })], false);
  assert.ok(interrupted.every(v => v.verdict === "inconclusivo"));
  assert.ok(!JSON.stringify(interrupted).includes("sensitive-content"));
});

test("an unusable graph explains missing coverage without returning a browser exception", async () => {
  assert.equal((await measure({ output: "default" })).reason, "sink");
  assert.equal((await measure({ failure: "processor" })).reason, "processor");
  assert.equal((await measure({ failure: "private error" })).reason, "receiver");
  assert.equal((await measure({ timings: graph().timings.slice(0, -1) })).reason, "coverage");
  assert.equal((await measure({}, { ...after, concealedSamples: undefined })).reason, "counters");
  assert.equal((await measure({}, after, false)).reason, "interrupted");
});

test("cold join keeps first image and signal clocks distinct from stabilized RTP counters", async () => {
  // The local page mark is at 100 ms. The 375 ms signal is bracketed by 250 and 500 ms.
  const cold = firstVisibleMs => pilot.summarizePilot(
    graph({ spans: [[18000, 144000]] }), before, after, true, { mark: 100, firstVisibleMs });
  const late = await cold(30);
  assert.equal(late.startupVerdict, "reprovado");
  assert.equal(late.firstVisibleMs, 30);
  assert.equal(late.firstSignalFrameMs, 375);
  assert.equal(late.firstSignalMs, 275);
  assert.equal(late.audioStartDelayMs, 245);
  assert.equal(late.audioStartMinMs, 120);
  assert.equal(late.audioStartMaxMs, 370);
  assert.equal(late.preRollMs, 125);
  assert.equal(late.counterWindowMs, 2498);
  assert.equal(late.maxGapSamples, 0);
  const ambiguous = await cold(100);
  assert.equal(ambiguous.audioStartDelayMs, 175);
  assert.equal(ambiguous.startupVerdict, "inconclusivo");
  const early = await cold(300);
  assert.equal(early.audioStartDelayMs, -25);
  assert.equal(early.startupVerdict, "aprovado");
  assert.equal(early.audioStartMaxMs, 100);
});

test("cold join does not extrapolate an unobserved clock or assume an image from a missing frame", async () => {
  const cold = { mark: 25, firstVisibleMs: 250 };
  const result = await pilot.summarizePilot(graph(), before, after, true, cold);
  assert.equal(result.firstSignalMs, null);
  assert.equal(result.audioStartDelayMs, null);
  assert.equal(result.startupVerdict, "inconclusivo");
  assert.equal(result.firstVisibleMs, 250);
  assert.equal(result.preRollMs, 450);
  const absentImage = await pilot.summarizePilot(graph({ spans: [[18000, 144000]] }),
    before, after, true, { mark: 25, firstVisibleMs: null });
  assert.equal(absentImage.firstVisibleMs, null);
  assert.equal(absentImage.audioStartDelayMs, null);
  assert.equal(absentImage.startupVerdict, "inconclusivo");
  const interrupted = await pilot.summarizePilot(null, undefined, after, false, cold);
  assert.equal(interrupted.counterWindowMs, null);
  assert.equal(interrupted.firstVisibleMs, 250);
  assert.equal(interrupted.firstSignalFrameMs, null);
  assert.equal(interrupted.startupVerdict, "inconclusivo");
});

test("each viewer compares the cold signal only with its own first visible frame", async () => {
  const watcher = pilot.createPilot({ KEEP_TEST_AUDIO_PILOT: "1" });
  watcher.start([before, before]);
  watcher.observe([after, after]);
  watcher.coldJoin([100, 150], [{ joinMs: 30 }, { joinMs: 250 }]);
  const page = { evaluate: async () => graph({ spans: [[18000, 144000]] }) };
  const rows = await watcher.finish([page, page], true);
  assert.deepEqual(rows.map(row => [row.firstVisibleMs, row.firstSignalMs, row.startupVerdict]),
    [[30, 275, "reprovado"], [250, 225, "aprovado"]]);
  assert.deepEqual(rows.map(row => row.verdict), ["aprovado", "aprovado"]);
});

test("a proven gap is retained when the wall-clock coverage is incomplete", async () => {
  const missing = graph().timings.filter(t => t.ms !== 1000);
  const result = await measure({ spans: [[2400, 46000], [50800, 144000]], timings: missing });
  assert.equal(result.complete, false);
  assert.equal(result.verdict, "reprovado");
  assert.equal(result.maxGapSamples, 4800);
});

test("the actual worklet silences the output and counts a dropped 100 ms of internal pilot", async () => {
  const messages = [];
  let Probe;
  const globals = { currentFrame: 0, sampleRate: 48000,
    registerProcessor(_name, ctor) { Probe = ctor; },
    AudioWorkletProcessor: class { port = { postMessage: message => messages.push(message) }; }
  };
  vm.runInNewContext(fs.readFileSync(require.resolve("./keep-fhd-worklet.mjs"), "utf8"), globals);
  const probe = new Probe({ processorOptions: { edgeAv: true } });
  const input = new Float32Array(128), output = new Float32Array(128);
  for (; globals.currentFrame < 144000; globals.currentFrame += 128) {
    for (let n = 0; n < 128; n++) {
      const t = globals.currentFrame + n;
      input[n] = t >= 46000 && t < 50800 ? 0 : 0.003 * Math.sin(2 * Math.PI * (n + 0.5) / 128);
    }
    output.fill(1);
    probe.process([[input]], [[output]]);
    assert.ok(output.every(v => v === 0));
  }
  probe.port.onmessage({ data: { type: "finish" } });
  const batches = messages.filter(row => row.type === "render");
  const result = await measure({
    spans: batches.flatMap(row => row.spans), weak: batches.flatMap(row => row.weak ?? []),
    inputFrames: batches.reduce((total, row) => total + row.inputFrames, 0)
  });
  assert.equal(result.maxGapSamples, 4800);
  assert.equal(result.verdict, "reprovado");
});

test("the Edge phase runner flushes both pilots before done and rejects a gap outside reference runs", async () => {
  function fixture(receiver, cold = false, light = false) {
    const timeline = cold ? [{ ...before, at: 250, audio: 10 }, before, after] : [before, after];
    let frame = 1;
    const state = vm.createContext({
      performance: { now: () => 1 }, preference: () => 2,
      window: { keepEdgeAv: { finish: async () => receiver } },
      snapshot() {
        const row = timeline.shift();
        const media = [];
        for (; frame * 100 < row.at; frame++) {
          for (const kind of light ? ["native"] : ["decoded", "draw"]) {
            media.push({ kind, at: frame * 100, seq: frame, epoch: 1 });
          }
        }
        return { ...row, media, mdns: 1, proofs: frame, heldChecks: 3, trial: { epoch: 1 },
          state: "connected", canvas: !light, width: light ? 960 : 1920, height: light ? 540 : 1080, dropped: 0,
          preference: "auto", directNow: true, proofAt: row.at - 1, decoded: frame,
          keys: 1, nack: 0, pli: 0, gaps: [], missing: 0, lostAudio: row.packetsLost, nativeFrames: light ? frame : 0 };
      }
    });
    return { evaluate: async (fn, arg) => vm.runInContext("(" + fn.toString() + ")", state)(arg) };
  }
  const plan = { phases: ["start"], routeOnly: true, durationMs: () => 2000 };
  for (const mode of ["ok", "reject", "reference"]) {
    const { route, messages } = entry({ KEEP_TEST_REFERENCE: mode === "reference" ? "1" : "0" }, false);
    const pages = [fixture(graph()), fixture(graph(mode === "ok" ? {} : { spans: [[2400, 139200]] }))];
    const result = route.measure(pages, undefined, plan, pilot.createPilot({ KEEP_TEST_AUDIO_PILOT: "1" }));
    if (mode === "reject") await assert.rejects(result, /audio-pilot/);
    else await result;
    const report = messages.find(row => row.audioPilot);
    assert.equal(report.audioPilot[0].verdict, "aprovado");
    assert.equal(report.audioPilot[1].verdict, mode === "ok" ? "aprovado" : "reprovado");
    assert.equal(messages.find(row => row.results).results[1].concealedSamples, 1920);
    assert.equal(!!messages.at(-1).done, mode !== "reject");
    assert.equal(report.audioPilot[1].startupVerdict, null);
  }

  const { route, messages } = entry({ KEEP_TEST_REFERENCE: "1" }, false);
  await route.measure([fixture(graph(), true), fixture(graph({ spans: [[18000, 144000]] }), true, true)],
    undefined, { ...plan, phases: ["limitedJoin"] }, pilot.createPilot({ KEEP_TEST_AUDIO_PILOT: "1" }));
  const join = messages.find(row => row.limitedJoin);
  const [a, b] = messages.find(row => row.audioPilot).audioPilot;
  assert.equal(a.startupVerdict, "inconclusivo");
  assert.equal(b.firstVisibleMs, join.continuity[1].joinMs);
  assert.equal(b.firstVisibleMs, 99);
  assert.equal(b.firstSignalMs, 374);
  assert.equal(b.audioStartDelayMs, 275);
  assert.equal(b.startupVerdict, "reprovado");
});
