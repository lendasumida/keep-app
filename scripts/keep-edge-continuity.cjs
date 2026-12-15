"use strict";

// Only local timestamps from a single page. Raw records may arrive out of order
// because the native presentation can precede its requestVideoFrameCallback.
function createTimeline() {
  const events = [];
  function record(event) {
    if (!Number.isFinite(event.at) || event.at < 0) throw new TypeError("invalid media clock");
    events.push({ ...event });
  }

  function summarize(startMs, endMs, { excludeStart = false } = {}) {
    if (!(Number.isFinite(startMs) && Number.isFinite(endMs) && endMs > startMs)) {
      throw new RangeError("invalid media window");
    }
    const rows = events.filter(row => row.at <= endMs).sort((a, b) => a.at - b.at);
    const presented = { main: 0, light: 0 };
    const decoded = new Set();
    let last, firstFrameMs = null, switchMs = null, returnMs = null, resumeAt;
    let exposedMain = false, hiddenMainCount = 0, firstMinute;
    let fallbackReason = null, offeredAt, returningAt, releasedAt, limited = false;
    let awaitLight = false, hidden = false, segment = startMs, visibleMs = 0, native, nativeMissed = 0;
    let maxGapMs = 0, gapsOver150 = 0, gapsAtLeast250 = 0, switches = 0, flashFrames = 0;
    let pending, playableUntil, peakPlayableMs = 0, fallbackCount = 0;
    let generation = 0, currentEpoch = -1, retiredEpoch = -1, canvasVisible = false;
    let maxUnobservedMs = 0;
    const gaps = [];
    const drawn = new Map();
    function gap(until) {
      if (until < startMs || hidden) return;
      const from = last?.at ?? segment;
      const ms = until - from;
      maxGapMs = Math.max(maxGapMs, ms);
      if (ms > 150) {
        gapsOver150++;
        if (gaps.length < 32) gaps.push({ from, ms, profile: last?.profile ?? null });
      }
      if (ms >= 250) gapsAtLeast250++;
    }
    for (const row of rows) {
      const { kind, at, epoch, seq } = row;
      // Adjacent AV windows count (start, end]. Earlier rows still establish
      // the visible profile, predecessor, and any gap crossing the boundary.
      const inWindow = excludeStart ? at > startMs : at >= startMs;
      if (row.generation != null) {
        if (row.generation < generation) continue;
        if (row.generation !== generation) {
          generation = row.generation;
          drawn.clear();
          native = pending = offeredAt = playableUntil = undefined;
          currentEpoch = retiredEpoch = -1;
          canvasVisible = exposedMain = false;
          resumeAt = undefined;
        }
      }
      if (epoch != null) {
        if (epoch < currentEpoch) continue;
        if (epoch <= retiredEpoch && ["draw", "decoded", "ready", "show"].includes(kind)) continue;
        if (kind === "ready" || kind === "offer" || kind === "draw") currentEpoch = epoch;
      }
      if (kind === "hidden" && !hidden) {
        gap(at);
        visibleMs += Math.max(0, at - segment);
        hidden = true;
        last = native = pending = returningAt = offeredAt = releasedAt = playableUntil = resumeAt = undefined;
        exposedMain = false;
      } else if (kind === "visible" && hidden) {
        hidden = false;
        segment = Math.max(startMs, at);
      }
      if (kind === "limit") {
        limited = true;
        awaitLight = !!row.hot;
      }
      if (kind === "release") {
        limited = false;
        releasedAt = at;
        resumeAt = firstMinute = undefined;
      }
      if (hidden) continue;
      if (kind === "show") canvasVisible = true;
      if (kind === "hide") {
        if (exposedMain && inWindow) hiddenMainCount++;
        canvasVisible = exposedMain = false;
        resumeAt = undefined;
        if (last?.profile === "main") returningAt ??= at;
      }
      if (kind === "native" && canvasVisible) continue;
      if (kind === "ready") {
        pending = epoch ?? 0;
        offeredAt = at;
      }
      if (kind === "decoded" && inWindow) decoded.add(generation + "/" + (epoch ?? 0) + "/" + seq);
      if (Number.isFinite(row.playableMs)) {
        playableUntil = at + Math.max(0, row.playableMs);
        if (inWindow) peakPlayableMs = Math.max(peakPlayableMs, row.playableMs);
      }
      if (kind === "reject" || kind === "fallback" || kind === "stop") {
        if (epoch != null && pending != null && pending !== epoch) continue;
        if (last?.profile === "main" && last.epoch != null && epoch != null && epoch !== last.epoch) continue;
        if (inWindow && (!fallbackReason || kind !== "stop" && row.reason)) fallbackReason = row.reason ?? kind;
        if (epoch != null) retiredEpoch = Math.max(retiredEpoch, epoch);
        resumeAt = undefined;
        if (last?.profile === "main") returningAt ??= at;
        pending = offeredAt = playableUntil = undefined;
      }
      if (kind !== "native" && kind !== "draw") continue;
      if (!Number.isSafeInteger(seq) || seq < 0) throw new RangeError("invalid frame count");
      const profile = kind === "draw" ? "main" : "light";
      let uncertain = false;
      if (profile === "main") {
        if (seq <= (drawn.get(epoch ?? 0) ?? -1)) continue;
        drawn.set(epoch ?? 0, seq);
        if (inWindow && limited && !awaitLight) flashFrames++;
        if (inWindow && offeredAt !== undefined) switchMs = at - offeredAt;
        exposedMain = true;
        // A flash can precede a successful return in the very same phase.
        // Keep the release timestamp, and start again on the first real draw.
        if (inWindow && releasedAt >= startMs &&
            (resumeAt === undefined || last.epoch !== epoch || at - last.at >= 250)) resumeAt = at;
        // A failure after a whole minute is separate from time to recovery.
        if (resumeAt !== undefined && at - resumeAt >= 60000 && (!firstMinute || firstMinute.at === resumeAt)) {
          firstMinute = { at: resumeAt, elapsed: resumeAt - releasedAt, sustained: at - resumeAt };
        }
        pending = offeredAt = undefined;
      } else {
        if (native !== undefined && seq <= native) continue;
        if (inWindow && native !== undefined && last?.profile === "light" && seq > native + 1) {
          nativeMissed += seq - native - 1;
          maxUnobservedMs = Math.max(maxUnobservedMs, at - last.at);
          uncertain = true;
        }
        if (inWindow && last?.profile === "main") fallbackCount++;
        exposedMain = false;
        resumeAt = undefined;
        native = seq;
        awaitLight = false;
        if (returningAt !== undefined && inWindow) returnMs = at - returningAt;
        returningAt = undefined;
      }
      if (inWindow) {
        if (!uncertain) gap(at);
        if (last && last.profile !== profile) switches++;
        firstFrameMs ??= at - startMs;
        presented[profile]++;
      }
      last = { profile, at, epoch };
    }
    if (!hidden) {
      visibleMs += endMs - segment;
      gap(endMs);
    }
    const frames = presented.main + presented.light;
    const running = resumeAt !== undefined && endMs - last.at < 250;
    const resumeMs = firstMinute?.elapsed ?? (running ? resumeAt - releasedAt : null);
    const sustainedMs = firstMinute?.sustained ?? (running ? last.at - resumeAt : 0);
    return { maxGapMs, maxUnobservedMs, gapsOver150, gapsAtLeast250, gaps, firstFrameMs, switchMs, resumeMs, returnMs,
      flashFrames, switches, switchesPerMinute: visibleMs ? switches * 60000 / visibleMs : null,
      fallbackCount, hiddenMainCount, fallbackReason, sustainedMs, presented, decodedMain: decoded.size, nativeMissed, visibleMs,
      presentedFps: frames && visibleMs ? frames * 1000 / visibleMs : null,
      playableMs: playableUntil == null ? null : Math.max(0, playableUntil - endMs), peakPlayableMs,
      incomplete: !frames || nativeMissed > 0 || pending !== undefined || returningAt !== undefined ||
        (releasedAt >= startMs && !running && !firstMinute) };
  }
  return { record, summarize };
}

function selectsLight(row, previous, expectedPreference = "auto") {
  return !!previous && row.state === "connected" && row.preference === expectedPreference && row.directNow === true &&
    Number.isFinite(row.proofAt) && row.at >= row.proofAt && row.at - row.proofAt < 1500 &&
    !row.canvas && row.height === 540 && row.width === 960 &&
    row.nativeFrames > previous.nativeFrames && row.decoded > previous.decoded;
}

function playerModule(path) {
  return /^\/(fhd(Viewer|Receiver|Playback|Route|Evidence|Capacity|Margin)|route|rtc)$/.test(path);
}

// Conservative duration of a contiguous decoded run. A lone output with no
// known duration has no confirmed runway. Never count compressed inputs.
function playableTime(slots, now) {
  const first = slots[0];
  if (!first?.frame || now - first.arrived > 200) return 0;
  let previous = first, duration = 0;
  for (const slot of slots.slice(1)) {
    const step = (slot.ptsUs - previous.ptsUs) / 1000;
    if (!slot.frame || slot.seq !== previous.seq + 1 || step <= 0 || step > 34 ||
        now - slot.arrived > 200 || slot.due < previous.due) break;
    duration = step;
    previous = slot;
  }
  if (!duration) return 0;
  const mediaEnd = first.due + (previous.ptsUs - first.ptsUs) / 1000 + duration;
  const playableEnd = Math.min(mediaEnd, previous.due + duration, previous.arrived + 200);
  return Math.max(0, playableEnd - Math.max(first.due, now));
}

// Inject passive observers only into modules served at keep.test. A changed
// anchor is an incompatible bench, never a reason to assume zero gaps.
function instrument(path, source) {
  source = source.replaceAll("\r\n", "\n");
  function after(text, callback) {
    if (source.split(text).length !== 2) throw Error("invalid-bench-anchor");
    source = source.replace(text, text + "\n" + callback);
  }
  if (path === "/fhdPlayback") {
    after("slot.frame = frame;", 'window.keepMedia("decoded", slot, slots);');
    const push = source.includes("function push(unit: AccessUnit, completedMs?: number) {")
      ? "function push(unit: AccessUnit, completedMs?: number) {" : "function push(unit: AccessUnit) {";
    const completed = push.includes("completedMs") ? ", undefined, completedMs" : "";
    after(push, 'window.keepMedia(unit.key ? "key" : "assembled", unit' + completed + ');');
    after("slots.length = queue.length = bytes = 0;", 'window.keepMedia("reset", {}, slots);');
    after("slots.shift();", 'window.keepMedia("consumed", latest, slots);');
  }
  if (path === "/fhdViewer") {
    after("if (canvas.hidden) return;\n    canvas.hidden = true;", 'window.keepMedia("hide", {});');
    after("canvas.hidden = false;", 'window.keepMedia("show", {epoch: run.epoch});');
    const send = 'if (!send({ type: "presented", epoch: run.epoch, seq, ptsUs }, run.limit)) return;';
    if (source.split(send).length !== 2) throw Error("invalid-draw-anchor");
    source = source.replace(send, 'window.keepMedia("draw", { epoch: run.epoch, seq, ptsUs });\n' + send);
  }
  return source;
}

module.exports = { createTimeline, selectsLight, playerModule, playableTime, instrument };
