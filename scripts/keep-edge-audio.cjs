"use strict";

const count = n => Number.isSafeInteger(n) && n >= 0;

// Clock samples come from the same page as its first visible video frame.
// Keep absolute times local. The interpolation is diagnostic, not the basis
// of a pass or failure. Only observations bracketing onset decide that.
function signalTiming(summary, timings, frame, fromFrame, baselineMs, cold) {
  if (!count(frame)) return;
  summary.firstSignalFrameMs = (frame - fromFrame) / 48;
  const signal = frame / 48000;
  const start = timings.findLast(t => t.ms <= baselineMs);
  const end = timings.find(t => t.ms >= baselineMs);
  // RTP counter deltas cover only [before.at, after.at]. This estimate
  // describes how much earlier the observed pilot started in the graph.
  if (start && end && end.ms >= start.ms) {
    const fraction = end.ms === start.ms ? 0 : (baselineMs - start.ms) / (end.ms - start.ms);
    const baseline = start.currentTime + fraction * (end.currentTime - start.currentTime);
    summary.preRollMs = Math.max(0, (baseline - signal) * 1000);
  }
  if (!cold || !Number.isFinite(cold.mark) || cold.mark < 0) return;
  const left = timings.findLast(t => t.currentTime <= signal);
  const right = timings.find(t => t.currentTime > signal);
  if (!left || !right || right.ms <= left.ms) return;
  const fraction = (signal - left.currentTime) / (right.currentTime - left.currentTime);
  summary.firstSignalMs = left.ms - cold.mark + fraction * (right.ms - left.ms);
  if (summary.firstVisibleMs === null) return;
  const image = cold.mark + summary.firstVisibleMs;
  summary.audioStartDelayMs = summary.firstSignalMs - summary.firstVisibleMs;
  summary.audioStartMinMs = left.ms - image;
  summary.audioStartMaxMs = right.ms - image;
  if (summary.audioStartMinMs > 100) summary.startupVerdict = "reprovado";
  else if (summary.audioStartMaxMs <= 100) summary.startupVerdict = "aprovado";
}

// Synthetic source only. The waveform goes from libopus to a receiver worklet
// with an explicitly silent sink. It never measures capture, A/V sync or speakers.
async function summarizePilot(receiver, before, after, completed, cold) {
  const { audioPlayout } = await import("./keep-fhd-metrics.mjs");
  const { probeClock } = await import("./keep-fhd-sync.mjs");
  const delta = key => {
    const a = before?.[key], b = after?.[key];
    // A late packet can reduce cumulative RTP loss.
    return Number.isSafeInteger(a) && Number.isSafeInteger(b) &&
      (key === "packetsLost" || (a >= 0 && b >= a)) ? b - a : null;
  };
  const packetsLost = delta("packetsLost"), concealedSamples = delta("concealedSamples");
  const audioPackets = delta("audio");
  const counterWindowMs = Number.isFinite(before?.at) && Number.isFinite(after?.at) &&
    before.at >= 0 && after.at > before.at ? after.at - before.at : null;
  const summary = { internalOnly: true, continuityPilot: "internal-opus", physicalOutputVerified: false,
    counterWindowMs, preRollMs: null, firstSignalFrameMs: null, firstSignalMs: null,
    firstVisibleMs: Number.isFinite(cold?.firstVisibleMs) && cold.firstVisibleMs >= 0 ? cold.firstVisibleMs : null,
    audioStartDelayMs: null, audioStartMinMs: null, audioStartMaxMs: null, startupVerdict: cold ? "inconclusivo" : null,
    packetsLost, concealedSamples, audioPackets, complete: false, verdict: "inconclusivo",
    observedMs: null, maxGapMs: null, maxGapSamples: null, gapSamples: null, playedSamples: null };
  const { sampleRate, fromFrame, untilFrame, inputFrames, spans, weak, timings } = receiver ?? {};
  const unknown = reason => ({ ...summary, reason });
  if (!receiver || receiver.failure) {
    const reasons = ["audio", "track", "sink", "processor", "render", "clock", "flush"];
    return unknown(reasons.includes(receiver?.failure) ? receiver.failure : "receiver");
  }
  if (receiver.output !== "none") return unknown("sink");
  if (receiver.attached !== true || receiver.complete !== true || sampleRate !== 48000 ||
      !count(fromFrame) || !count(untilFrame) || !count(inputFrames) || !inputFrames ||
      inputFrames > untilFrame - fromFrame || !Array.isArray(spans)) return unknown("render");
  if (!Array.isArray(timings) || timings.length < 2 ||
      ![before, after].every(row => row?.muted === true && row.attached === true &&
        Number.isFinite(row.at) && row.at >= 0) || after.at <= before.at) return unknown("coverage");

  let signal = 0;
  for (const span of spans) {
    if (!Array.isArray(span) || span.length !== 2 || !span.every(count) ||
        span[0] < fromFrame || span[1] > untilFrame) return unknown("render");
    signal += span[1] - span[0];
  }
  if (signal > inputFrames) return unknown("render");
  const clock = probeClock({ gapLimitMs: 100 });
  let timely = true;
  for (const [i, t] of timings.entries()) {
    const prev = timings[i - 1];
    // The existing worklet batches about 250 ms at a time.
    if (!clock.sample(t?.ms, t) || t.ms < 0 || (i && t.ms < prev.ms)) return unknown("clock");
    if (i && (t.ms - prev.ms >= 350 || (t.currentTime - prev.currentTime) * 1000 >= 350)) timely = false;
  }
  const anchor = timings.findLast(t => t.ms <= before.at);
  const last = timings.at(-1);
  if (!anchor || last.ms < after.at ||
      Math.abs(last.currentTime * sampleRate - untilFrame) >= sampleRate / 10) return unknown("coverage");
  // Ignore pre-roll only up to the first observed signal, never later than
  // the first video baseline. No reset on rate, profile or network changes.
  const baseline = Math.floor(anchor.currentTime * sampleRate);
  const start = Math.min(spans[0]?.[0] ?? baseline, baseline);
  const length = untilFrame - start;
  if (start < fromFrame || length < 3 || length < (after.at - before.at) * 48) return unknown("coverage");
  // audioPlayout partitions its input in three, but measures gaps across
  // boundaries. Only the continuous aggregate belongs in this diagnostic.
  const metric = audioPlayout({ sampleRate, spans, weak, complete: true, packetsLost, concealedSamples,
    boundaries: [start, start + Math.floor(length / 3), start + Math.floor(length * 2 / 3), untilFrame] });
  if (!count(metric.maxGapSamples)) return unknown("render");
  if (timely) signalTiming(summary, timings, spans[0]?.[0], fromFrame, before.at, cold);
  const { maxGapSamples, maxGapMs, gapSamples, gaps, playedSamples, uncertainAudio } = metric;
  // Late polling cannot certify continuous coverage. A measured gap at
  // the worklet is still a failure when its sample clock remained valid.
  const complete = completed === true && timely && audioPackets > 0 && packetsLost !== null && concealedSamples !== null;
  const verdict = metric.verdict === "reprovado" ? "reprovado"
    : complete && !uncertainAudio ? "aprovado" : "inconclusivo";
  const reason = verdict === "reprovado" ? "gap" : !completed ? "interrupted"
    : !timely ? "clock" : !complete ? "counters" : uncertainAudio ? "uncertain" : null;
  return { ...summary, complete, verdict, reason, sampleRate, observedMs: length / 48,
    maxGapSamples, maxGapMs, gapSamples, gaps, playedSamples, uncertainAudio };
}

function createPilot(env) {
  if (env.KEEP_TEST_AUDIO_PILOT !== "1" || env.KEEP_TEST_STUN === "1") throw Error("invalid-test-audio-pilot");
  const { installEdgeAv } = require("./keep-edge-av.cjs");
  const worklet = require("node:fs").readFileSync(require.resolve("./keep-fhd-worklet.mjs"), "utf8");
  let first, last, cold;
  const counters = rows => rows.map(({ attached, muted, at, audio, packetsLost, concealedSamples }) =>
    ({ attached, muted, at, audio, packetsLost, concealedSamples }));
  return {
    async install(page) {
      await page.context().route("https://keep.test/keep-fhd-worklet.mjs", route =>
        route.fulfill({ contentType: "text/javascript", body: worklet }));
      // Reuse the A/V receiver's accepted ID range and silent sink guards.
      // No markers are generated, observed or credited in this audio-only test.
      const ok = await page.evaluate(installEdgeAv, { enabled: true, physicalOutput: false,
        references: [[1, 60], [61, 120], [121, 180]] });
      if (!ok) throw Error("invalid-test-audio-pilot");
    },
    coldJoin(marks, continuity) {
      cold = marks.map((mark, i) => ({ mark, firstVisibleMs: continuity[i]?.joinMs }));
    },
    start(rows) { first ??= counters(rows); },
    observe(rows) { last = counters(rows); },
    finish(pages, completed) {
      return Promise.all(pages.map(async (page, i) => {
        const receiver = await page.evaluate(() => window.keepEdgeAv.finish()).catch(() => null);
        const result = await summarizePilot(receiver, first?.[i], last?.[i], completed, cold?.[i]);
        return { role: i ? "B" : "A", ...result };
      }));
    }
  };
}

module.exports = { createPilot, summarizePilot };
