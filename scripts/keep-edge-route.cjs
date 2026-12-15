// Local peers for rtc_fhd_edge_test.rs. No camera, microphone, display capture or live room.
// KEEP_TEST_STUN=1 adds the app's public STUN discovery servers.
// KEEP_TEST_NET=1 uses a test-only local NAT and limits B to 3.5 Mbps in Auto.
// KEEP_TEST_COLD=1 also limits B from its very first packet through the initial trial.
// KEEP_TEST_DEVICE=light|no-codecs|slow-decoder isolates a cold B on a 40000 kbps route-only trial.
// KEEP_TEST_GOP=1 sends moving H.264 sequences and enables periodic feedback.
// KEEP_TEST_AUDIO_PILOT=1 measures internal Opus playout on two muted, local receivers.
// KEEP_TEST_PATTERN=text with GOP=1 adds KEEP and a proportionally matched moving bar.
// KEEP_TEST_RTT_MS sets the second peer's round-trip propagation delay with KEEP_TEST_NET=1.
// KEEP_TEST_TRACE=1 records startup and observes retries for up to 30s after an unexpected fallback.
const fs = require("node:fs");
const path = require("node:path");
const { stripTypeScriptTypes } = require("node:module");
const readline = require("node:readline");
const web = process.env.KEEP_WEB_TEST;
const { createTimeline, selectsLight, playerModule, playableTime, instrument } = require("./keep-edge-continuity.cjs");
const { chromium } = require(require.resolve("@playwright/test", { paths: [web] }));
const write = data => process.stdout.write(JSON.stringify(data) + "\n");
const sample = Number(process.env.KEEP_SAMPLE_MS ?? 4000);

// The RTP payloader drops standalone H.264 filler NALs. A filler payload
// in an SEI before the slice survives packetization, so the limited link
// carries the selected fallback rate. Keep each SEI inside a single RTP
// packet. A fragmented SEI before a tiny slice can strand a reordered
// packet until the next IDR. The production encoder does not add this load.
function lightPayload(frame, bytes = 8333) {
  const raw = Buffer.from(frame);
  if (process.env.KEEP_TEST_LOAD !== "1") return raw;
  const slice = raw.findIndex((value, i) =>
    [1, 5].includes(value & 31) && raw[i - 1] === 1 && raw[i - 2] === 0 && raw[i - 3] === 0);
  const pos = slice - (raw[slice - 4] === 0 ? 4 : 3);
  if (pos < 0 || raw.length > Math.min(8250, bytes - 8)) return raw;
  const parts = [raw.subarray(0, pos)];
  // 1200 B MTU - 12 B RTP + 4 B Annex B start code. The old FU-A
  // packetization carried 1186 bytes after stripping the prefix and NAL
  // header. Preserve its packet count and the existing one-byte tolerance.
  let remaining = bytes - raw.length;
  const count = remaining <= 1192 ? 1 : Math.ceil((remaining - 5) / 1186);
  for (let i = count; i > 0; i--) {
    const budget = Math.floor(remaining / i);
    let size = budget - 8;
    while (size + Math.floor(size / 255) + 8 > budget) size--;
    const extended = Math.floor(size / 255);
    parts.push(Buffer.from([0, 0, 0, 1, 6, 3]), Buffer.alloc(extended, 255),
      Buffer.from([size % 255]), Buffer.alloc(size, 255), Buffer.from([128]));
    remaining -= 8 + extended + size;
  }
  return Buffer.concat([...parts, raw.subarray(pos)]);
}

function clipProfiles(mainKbps, lightKbps) {
  const moving = process.env.KEEP_TEST_GOP === "1";
  const requested = process.env.KEEP_TEST_PATTERN;
  if (requested !== undefined && (requested !== "text" || !moving)) throw Error("invalid-test-pattern");
  const profiles = [
    { width: 1920, height: 1080, framerate: 60, bitrate: mainKbps * 1000, codec: "avc1.42c02a", moving },
    { width: 960, height: 540, framerate: 30, bitrate: lightKbps * 1000, codec: "avc1.42c01f", moving }
  ];
  if (requested === "text") {
    const { textPattern } = require("./keep-edge-pattern.cjs");
    for (const profile of profiles) profile.pattern = textPattern(profile);
  }
  return profiles;
}

// Real Annex B pictures for the main and fallback decoders, generated entirely in memory.
async function sequence({ width, height, framerate, bitrate, codec, moving, pattern }) {
  const input = new Uint8Array(width * height * 3 / 2).fill(128);
  input.fill(54, 0, width * height);
  input.fill(126, 0, width * height / 2);
  const pictures = [];
  const encoder = new VideoEncoder({
    output: chunk => {
      const raw = new Uint8Array(chunk.byteLength);
      chunk.copyTo(raw);
      pictures.push(Array.from(raw));
    },
    error: error => { throw error; }
  });
  encoder.configure({ width, height, framerate, bitrate, codec, latencyMode: "realtime",
    hardwareAcceleration: "prefer-software", avc: { format: "annexb" } });
  const count = moving ? framerate / 2 : 1;
  for (let i = 0; i < count; i++) {
    if (pattern) {
      for (const [x, y, w, h, value] of pattern[i]) {
        for (let row = y; row < y + h; row++) input.fill(value, row * width + x, row * width + x + w);
      }
    } else if (moving) {
      const x = Math.round(width * i / count);
      for (let y = 32; y < 96; y++) {
        input.fill(126, y * width, (y + 1) * width);
        input.fill(218, y * width + x, y * width + x + 48);
      }
    }
    const frame = new VideoFrame(input, { format: "I420", codedWidth: width, codedHeight: height,
      timestamp: Math.round(i * 1e6 / framerate), duration: Math.round(1e6 / framerate) });
    encoder.encode(frame, { keyFrame: i === 0 });
    frame.close();
  }
  await encoder.flush();
  encoder.close();
  if (pictures.length !== count) throw Error("encoder-dropped-frame");
  return pictures;
}

async function client({ late, stun, mapped, trace, av, audioPilot, margin, minJitter }) {
  const device = window.keepDevice;
  const routeEvents = [], media = [];
  const mark = (kind, extra = {}) => media.push({ kind, at: performance.now(), generation: window.keepGeneration, ...extra });
  window.keepRtpAnchor = ({ generation, ptsUs, rtpTimestamp }) => {
    if (generation === window.keepGeneration) mark("rtpAnchor", { ptsUs, rtpTimestamp });
  };
  window.keepMedia = (kind, { seq, ptsUs, epoch }, slots, completedMs) => {
    if (av && kind === "draw" && !canvas.hidden && !document.hidden) window.keepEdgeAv.draw(canvas);
    mark(kind, { seq, ptsUs, completedMs, epoch: epoch ?? lastReady?.epoch,
      playableMs: slots && window.keepPlayableTime(slots, performance.now()) });
  };
  document.addEventListener("visibilitychange", () => mark(document.hidden ? "hidden" : "visible"));
  const { bindFhdViewer } = await import("/fhdViewer");
  const { noteRelayCandidate } = await import("/route");
  const { CandidateQueue, DEFAULT_ICE_SERVERS } = await import("/rtc");
  const video = document.querySelector("video");
  if (av || audioPilot) video.muted = true;
  const canvas = document.querySelector("canvas");
  const iceServers = mapped ? [{ urls: mapped }] : stun ? DEFAULT_ICE_SERVERS : [];
  const pc = new RTCPeerConnection({ iceServers });
  const remoteRelays = new Set();
  const info = { proofAt: null, directNow: false, preference: "auto", checks: 0, direct: 0, proofs: 0, mdns: 0, srflx: 0, hello: 0, acks: 0, heldChecks: 0,
    earlyHello: 0, dropped: 0, stops: 0, reject: 0, needIdr: 0, full: 0 };
  const offered = [];
  const pending = [];
  // Observe the same stats snapshot that the player evaluates. Never log
  // actual transport IDs, endpoint addresses, ports or ICE credentials.
  const routeIssues = [];
  const getStats = pc.getStats.bind(pc);
  let selectedId, endpoints, observed;
  pc.getStats = async (...args) => {
    const stats = await getStats(...args);
    const t = [...stats.values()].find(row => row.type === "transport");
    const p = stats.get(t?.selectedCandidatePairId);
    const local = stats.get(p?.localCandidateId), remote = stats.get(p?.remoteCandidateId);
    const key = JSON.stringify([local, remote].map(c => [c?.candidateType, c?.address, c?.port, c?.usernameFragment]));
    observed = { changes: t?.selectedCandidatePairChanges, ice: t?.iceState,
      selected: p?.state, nominated: p?.nominated, changedPair: !!selectedId && selectedId !== p?.id,
      changedEndpoints: !!endpoints && endpoints !== key, pair: [local?.candidateType, remote?.candidateType] };
    if (p) { selectedId = p.id; endpoints = key; }
    return stats;
  };
  // Count actual display gaps as well as decodes. A paused native track may
  // leave the previous 540p picture visible while a Full HD retry is pending.
  const gaps = [];
  let lastFrame, lastReady, lastCheck;
  let nativeFrames = 0, maxResponseMs = 0;
  function nativeFrame(now, meta) {
    // The callback may run after the canvas has changed visibility. Sort the
    // actual presentation timestamp against show/hide before counting it.
    mark("native", { at: meta.presentationTime, seq: meta.presentedFrames, rtpTimestamp: meta.rtpTimestamp,
      ...(trace && { receiveMs: meta.receiveTime,
        processMs: meta.processingDuration == null ? undefined : meta.processingDuration * 1000 }) });
    if (canvas.hidden && !document.hidden) {
      if (av) window.keepEdgeAv.native(video, meta);
      nativeFrames++;
      const at = meta.presentationTime;
      if (lastFrame && meta.presentedFrames === lastFrame.count + 1 &&
          at - lastFrame.at >= 150 && gaps.length < 64) {
        gaps.push({ at, ms: Math.round(at - lastFrame.at), retry: lastReady?.epoch,
          sinceReadyMs: lastReady && Math.round(at - lastReady.at),
          firstDataMs: lastReady?.data, rejectMs: lastReady?.reject, stopMs: lastReady?.stop });
      }
      lastFrame = { at, count: meta.presentedFrames };
    } else lastFrame = null;
    video.requestVideoFrameCallback(nativeFrame);
  }
  video.requestVideoFrameCallback(nativeFrame);
  let hold = late;
  let interrupt = false;
  // Observe the real control messages. In the loss phase, discard only incoming
  // Full HD video on the second peer before it reaches the decoder.
  pc.addEventListener("datachannel", ({ channel }) => {
    channel.addEventListener("message", event => {
      if (channel.label === "keep-fhd-video-v1" && interrupt) {
        info.dropped++;
        event.stopImmediatePropagation();
      }
      if (typeof event.data !== "string") {
        if (lastReady && lastReady.data === undefined && event.data instanceof ArrayBuffer &&
            event.data.byteLength >= 26 && new DataView(event.data).getUint32(2) === lastReady.epoch) {
          lastReady.data = Math.round(performance.now() - lastReady.at);
        }
        return;
      }
      const message = JSON.parse(event.data);
      if (message.type === "route_check") {
        lastCheck = { round: message.round, at: performance.now(), proof: !!message.proof };
        if (message.proof) info.proofs++;
      }
      if (message.type === "stop") {
        if (message.epoch === lastReady?.epoch) lastReady.stop = Math.round(performance.now() - lastReady.at);
        info.stops++;
        info.stopReason = ["lag", "stall"].includes(message.reason) ? message.reason : "other";
        mark("stop", { epoch: message.epoch, reason: info.stopReason });
      }
      if (message.type === "hello") {
        info.hello++;
        mark("offer", { epoch: message.epoch });
        if (hold) info.earlyHello++;
      }
    });
  });
  const send = RTCDataChannel.prototype.send;
  RTCDataChannel.prototype.send = function (data) {
    if (typeof data === "string") {
      const message = JSON.parse(data);
      if (message.type === "ready") {
        lastReady = { epoch: message.epoch, at: performance.now() };
        mark("ready", lastReady);
      }
      if (["prepared", "fallback", "reject"].includes(message.type)) {
        mark(message.type, { epoch: message.epoch, seq: message.seq, reason: message.reason });
      }
      if (message.type === "presented") {
        if (lastReady?.epoch === message.epoch && lastReady.draw === undefined) {
          lastReady.drawAt = performance.now();
          lastReady.draw = Math.round(lastReady.drawAt - lastReady.at);
        }
        mark("ack", { epoch: message.epoch, seq: message.seq });
        info.acks++;
        lastFrame = null;
      }
      if (message.type === "reject") {
        if (message.epoch === lastReady?.epoch) lastReady.reject = Math.round(performance.now() - lastReady.at);
        info.reject++;
      }
      if (message.type === "need_idr") info.needIdr++;
      if (message.type === "route_status") {
        if (message.round === lastCheck?.round) {
          maxResponseMs = Math.max(maxResponseMs, Math.ceil(performance.now() - lastCheck.at));
        }
        info.directNow = message.direct === true && message.round === lastCheck?.round && lastCheck.proof;
        info.proofAt = info.directNow ? lastCheck.at : null;
        info.preference = message.preference;
        info.checks++;
        if (!message.direct && routeIssues.length < 8) {
          routeIssues.push({ ...observed, round: message.round, state: pc.connectionState });
        }
        if (message.direct) info.direct++;
        if (message.full) info.full++;
        if (hold && ++info.heldChecks === 3) {
          hold = false;
          for (const candidate of pending.splice(0)) sendToHost({ candidate });
        }
        if (device && info.directNow) {
          const result = send.call(this, data);
          device.observe(message);
          return result;
        }
      }
    }
    return send.call(this, data);
  };
  const view = bindFhdViewer(pc, { video, canvas, preference: device?.preference ?? "auto", remoteRelays, margin,
    isCurrent: () => true, onQuality: () => {},
    onRouteTrace: event => {
      if (trace) routeEvents.push({ ...event, generation: window.keepGeneration });
      if (event.event === "reject") mark("reject", { epoch: event.epoch, reason: event.outcome });
    } });
  let avAudio;
  pc.ontrack = event => {
    if (minJitter && event.track.kind === "video") {
      if ("jitterBufferTarget" in event.receiver) event.receiver.jitterBufferTarget = 0;
      mark(event.receiver.jitterBufferTarget === 0 ? "obs-jitter-zero" : "obs-jitter-unsupported");
    }
    if (event.streams[0]) video.srcObject = event.streams[0];
    if ((av || audioPilot) && event.track.kind === "audio") avAudio = window.keepEdgeAv.attach(pc, event.streams[0]);
  };
  pc.onicecandidate = ({ candidate }) => {
    if (!candidate) return;
    offered.push(candidate);
    if (candidate.address?.endsWith(".local")) info.mdns++;
    if (candidate.type === "srflx") info.srflx++;
    if (hold) pending.push(candidate.toJSON());
    else sendToHost({ candidate: candidate.toJSON() });
  };
  const queue = new CandidateQueue();
  window.signal = async data => {
    if (data.sdp) {
      for (const line of data.sdp.sdp.split(/\r?\n/)) noteRelayCandidate(line, remoteRelays);
      await pc.setRemoteDescription(data.sdp);
      const answer = await pc.createAnswer();
      await pc.setLocalDescription(answer);
      await queue.startViewer(pc, iceServers);
      // Hold only B's candidate announcements. ICE traffic and the Host run normally.
      await sendToHost({ sdp: late ? answer : pc.localDescription.toJSON() });
    } else if (data.candidate) {
      noteRelayCandidate(data.candidate.candidate, remoteRelays);
      await queue.add(data.candidate);
    }
  };
  window.preference = value => {
    const at = performance.now();
    if (device) {
      if (value !== "start") return at;
      view.setPreference("auto");
      return device.release();
    }
    interrupt = value === "loss";
    view.setPreference(value === "light" ? "light" : "auto");
    return at;
  };
  window.snapshot = async () => {
    const stats = await pc.getStats();
    const rows = Array.from(stats.values());
    const transport = rows.find(row => row.type === "transport");
    const pair = stats.get(transport?.selectedCandidatePairId);
    const local = stats.get(pair?.localCandidateId);
    const remote = stats.get(pair?.remoteCandidateId);
    const rtp = kind => rows.find(row => row.type === "inbound-rtp" && row.kind === kind);
    const inbound = rtp("video");
    return {
      ...(device && { device: device.snapshot() }),
      ...(trace && { nativeTiming: { delay: inbound?.jitterBufferDelay, target: inbound?.jitterBufferTargetDelay,
        minimum: inbound?.jitterBufferMinimumDelay, emitted: inbound?.jitterBufferEmittedCount } }),
      ...((av || audioPilot) && { attached: await avAudio, av: window.keepEdgeAv.snapshot(), muted: video.muted,
        packetsLost: rtp("audio")?.packetsLost, concealedSamples: rtp("audio")?.concealedSamples }),
      media: media.splice(0), routeTrace: trace ? routeEvents.splice(0) : undefined,
      trial: lastReady, rttMs: Math.round((pair?.currentRoundTripTime ?? 0) * 1000),
      pli: inbound?.pliCount ?? 0, nack: inbound?.nackCount ?? 0, keys: inbound?.keyFramesDecoded ?? 0,
      missing: inbound?.packetsLost ?? 0, lostAudio: rtp("audio")?.packetsLost ?? 0,
      ...info, gaps, nativeFrames, maxResponseMs, routeIssues, at: performance.now(), state: pc.connectionState, canvas: !canvas.hidden,
      width: canvas.hidden ? video.videoWidth : canvas.width,
      height: canvas.hidden ? video.videoHeight : canvas.height,
      decoded: rtp("video")?.framesDecoded ?? 0, audio: rtp("audio")?.packetsReceived ?? 0,
      pair: [local?.candidateType, remote?.candidateType].join("/"),
      samePort: offered.filter(c => c.protocol === "udp" && c.port === local?.port).map(c => c.type),
      signalled: pc.localDescription?.sdp.includes(".local ") ?? false
    };
  };
  window.cleanup = () => { queue.detach(); view.close(); device?.release(); pc.close(); };
}

async function viewer(browser, name, late, network, installAv, pilot, device) {
  if (pilot && installAv) throw Error("invalid-test-audio-pilot");
  const ctx = await browser.newContext({ serviceWorkers: "block", acceptDownloads: false });
  const page = await ctx.newPage();
  await page.addInitScript({ content: "window.keepPlayableTime = " + playableTime.toString() });
  await ctx.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== "https://keep.test") return route.abort();
    if (url.pathname === "/") return route.fulfill({ contentType: "text/html",
      body: "<!doctype html><video autoplay muted></video><canvas hidden></canvas>" });
    if (!playerModule(url.pathname)) return route.abort();
    const source = fs.readFileSync(path.join(web, "src", "app", url.pathname.slice(1) + ".ts"), "utf8");
    return route.fulfill({ contentType: "text/javascript", body: stripTypeScriptTypes(instrument(url.pathname, source)) });
  });
  await page.exposeFunction("sendToHost", data => {
    if (network) data = network.signal(data, true);
    if (data) write({ name, data });
  });
  await page.goto("https://keep.test/");
  if (device && name === "B" && !installAv) await page.evaluate(require("./keep-edge-device.cjs").installDevice, device);
  if (installAv) await installAv(page, name);
  if (pilot) await pilot.install(page);
  const margin = process.env.KEEP_TEST_MARGIN;
  if (margin !== undefined && !["control", "fixed", "adaptive"].includes(margin)) throw Error("invalid-margin");
  await page.evaluate(client, { late, margin, audioPilot: !!pilot,
    minJitter: !installAv && name === "B" && process.env.KEEP_TEST_MIN_JITTER === "1",
    trace: process.env.KEEP_TEST_TRACE === "1",
    stun: !installAv && !pilot && process.env.KEEP_TEST_STUN === "1", mapped: network?.url, av: !!installAv });
  return page;
}

async function forwardSignal(pages, network, message) {
  const data = network && message.to === "B" ? network.signal(message.data, false) : message.data;
  if (data) await pages[message.to === "A" ? 0 : 1].evaluate(value => signal(value), data);
}

async function measurePhases(pages, network, { phases, routeOnly, durationMs, faultDrainMs, device }, pilot) {
  const { networkReport, counterDelta } = require("./keep-edge-windows.cjs");
  const trace = process.env.KEEP_TEST_TRACE === "1";
  const timelines = pages.map(() => createTimeline({ verifyRtp: true }));
  const reference = process.env.KEEP_TEST_REFERENCE === "1";
  const allFailures = new Set();
  const file = process.env.KEEP_TEST_EVENTS;
  if (file) fs.writeFileSync(file, "", { flag: "wx" });
  function record(i, events) {
    if (file && events.length) fs.appendFileSync(file, JSON.stringify({ viewer: i, events }) + "\n");
    for (const event of events) timelines[i].record(event);
  }
  const snapshot = () => Promise.all(pages.map(async (page, i) => {
    const { media, ...status } = await page.evaluate(() => snapshot());
    record(i, media);
    return status;
  }));
  const valid = (row, full) => row.state === "connected" && row.canvas === full &&
    row.width === (full ? 1920 : 960) && row.height === (full ? 1080 : 540);
  const pause = () => new Promise(resolve => setTimeout(resolve, 250));
  let started = false;
  let previousDrops = 0, previousA;
  for (const phase of phases) {
    const failures = new Set();
    function networkSnapshot() {
      try { return network?.snapshot(); }
      catch (error) {
        if (error.message === "test-net-udp-failure") {
          write({ phase, inconclusive: true, failures: [error.message], load: error.snapshot });
        }
        throw error;
      }
    }
    const cold = phase === "limitedJoin";
    const limited = network && (cold || phase === "light");
    const releasing = phase === "auto" || phase === "recovered" ||
      phase === "start" && phases.includes("limitedJoin");
    write({ wirePhase: phase });
    // Bracket the simulator change with the viewer's own monotonic clock.
    const marks = await Promise.all(pages.map(page => page.evaluate(() => performance.now())));
    if (network) network.limit(limited);
    const changed = await pages[1].evaluate(value => preference(value), limited ? "auto" : phase);
    // Player loss and device effects end inside B, after the simulator switch.
    if (phase === "recovered" || (releasing && (!network || device))) marks[1] = changed;
    if (limited || releasing) record(1, [{ kind: limited ? "limit" : "release", at: marks[1], hot: phase === "light" }]);
    const full = !cold && phase !== "light" && phase !== "loss";
    const duration = durationMs(phase);
    const requested = Date.now();
    let transitionMs;
    let baseline;
    let before;
    let previous = 0, previousLight;
    function evidence(rows) {
      const continuity = rows.map((row, i) => {
        const t = timelines[i], begin = i ? marks[i] : previousA ?? marks[i];
        // Resolve the first visible frame after ordering late callbacks, and
        // keep A under observation between two adjacent simulator phases.
        const joinMs = phase === phases[0] ? t.summarize(begin, row.at).firstFrameMs : null;
        const start = joinMs != null && begin + joinMs < row.at ? begin + joinMs : begin;
        const transition = t.summarize(start, row.at, { excludeStart: !i && previousA != null });
        return { ...transition, joinMs };
      });
      if (cold) pilot?.coldJoin(marks, continuity);
      if (continuity[0].fallbackCount || continuity[0].hiddenMainCount) failures.add("peer-A-lost-FHD");
      if (limited && continuity[1].flashFrames > 0) failures.add("flashed-FHD-on-limited-link");
      if (continuity.some(s => s.maxGapMs >= 250)) failures.add("visible-gap");
      if (continuity.some(s => s.incomplete)) failures.add("incomplete-coverage");
      const measured = { continuity };
      if (device) {
        const proof = require("./keep-edge-device.cjs").deviceWindow(device, phase, rows[1].device);
        if (rows[0].device || (cold ? proof.atMs > marks[1] : proof.atMs !== marks[1])) proof.complete = false;
        measured.deviceWindow = proof;
        if (!proof.complete) failures.add("inconclusive-device-window");
      }
      if (!releasing) return measured;
      const { resumeMs, sustainedMs } = continuity[1];
      const late = resumeMs == null ? rows[1].at - marks[1] >= 30000 : resumeMs > 30000;
      if (late) failures.add("late-resume-" + phase);
      const complete = late || sustainedMs >= 60000;
      return { ...measured, released: true, resumeMs, recovery: { resumeMs, sustainedMs, complete } };
    }
    function interruptedReport(rows, failure, extra = {}) {
      failures.add(failure);
      write({ phase, reference, incomplete: true, ...evidence(rows), ...extra, failures: [...failures] });
      throw Error(failure);
    }
    while (true) {
      await pause();
      const rows = await snapshot();
      pilot?.observe(rows);
      const [a, b] = rows;
      // B discards fragments only in "loss". Include its transition to RTP
      // even if no further fragments arrive during the stable window.
      const drops = counterDelta(previousDrops, b.dropped);
      if (Date.now() - previous > (trace ? 200 : 5000)) {
        write({ phase, status: rows, network: networkSnapshot() });
        previous = Date.now();
      }
      if (started && !valid(a, true)) {
        write({ phase, status: rows });
        interruptedReport(rows, "peer-A-lost-FHD");
      }
      if (!baseline) {
        if (Date.now() - requested > (routeOnly && !network ? 12000 : 35000)) {
          const missingDrops = phase === "loss" && !drops;
          if (missingDrops) failures.add("missing-player-drops");
          interruptedReport(rows, "timeout-" + phase, { proof: b.directNow, playerDrops: drops,
            ...(missingDrops && { inconclusive: true }) });
        }
        if (cold) {
          const qualified = selectsLight(b, previousLight, device === "light" ? "light" : "auto");
          previousLight = b;
          if (!qualified) continue;
        }
        if (!valid(a, true) || !valid(b, full) || (phase === "loss" && !drops)) continue;
        if (phase === "start" && rows.some(row => !row.mdns || !row.proofs)) throw Error("missing-mDNS-or-proof");
        if (b.earlyHello || b.heldChecks !== 3) throw Error("unconfirmed-late-path");
        baseline = rows;
        pilot?.start(rows);
        transitionMs = Date.now() - requested;
        before = networkSnapshot();
        write({ wireStart: phase });
        started = true;
        continue;
      }
      const interrupted = rows.some((row, i) => (i === 0 || full) &&
        (row.trial?.epoch !== baseline[i].trial?.epoch || row.trial?.stop != null || row.trial?.reject != null));
      if (interrupted || (!valid(b, full) && !limited)) {
        write({ phase, status: rows });
        if (trace && faultDrainMs) {
          // Preserve the failure even if a later attempt succeeds.
          const end = Date.now() + faultDrainMs;
          while (Date.now() < end) {
            await pause();
            const status = await snapshot();
            pilot?.observe(status);
            write({ phase, status, network: networkSnapshot() });
          }
        }
        interruptedReport(rows, (interrupted ? "interrupted-FHD-" : "unexpected-B-state-") + phase);
      }
      if (limited && (cold ? b.acks : b.acks - baseline[1].acks) > 0) failures.add("flashed-FHD-on-limited-link");
      if (rows.some((row, i) => row.at - baseline[i].at < duration)) continue;
      const after = networkSnapshot();
      const measured = evidence(rows);
      const { continuity, recovery } = measured;
      // A snapshot can land just before the draw that completes a minute.
      // Allow one more sample without counting a frozen tail.
      if (recovery && !recovery.complete && duration >= 60000 && recovery.resumeMs != null &&
          b.at - marks[1] - recovery.resumeMs < 60250 && continuity[1].maxGapMs < 250) continue;
      if (recovery && !recovery.complete && duration >= 60000) failures.add("incomplete-coverage");
      const { failure: networkFailure, ...traffic } = network
        ? networkReport({ before, after, exposure: network.window(before, after), limited }) : {};
      const results = rows.map((row, i) => {
        const prev = baseline[i];
        const elapsed = row.at - prev.at;
        const stable = timelines[i].summarize(prev.at, row.at, { excludeStart: true });
        const light = i === 1 && !full;
        const frames = light ? row.decoded - prev.decoded : stable.decodedMain;
        const presented = light ? stable.presented.light : stable.presented.main;
        const fps = frames >= 0 && stable.visibleMs > 0 && (!light || stable.visibleMs === elapsed)
          ? frames * 1000 / stable.visibleMs : null;
        return { height: row.height, frames, stable, presentedFps: stable.visibleMs ? presented * 1000 / stable.visibleMs : null,
          elapsed: Math.floor(elapsed), fps,
          maxResponseMs: row.maxResponseMs, nativeFrames: row.nativeFrames - prev.nativeFrames,
          gaps: row.gaps.slice(prev.gaps.length).filter(gap => gap.at - gap.ms >= prev.at),
          audio: row.audio - prev.audio, pair: row.pair, proofs: row.proofs - prev.proofs, dropped: row.dropped - prev.dropped,
          nack: row.nack - prev.nack, pli: row.pli - prev.pli, keys: row.keys - prev.keys, missing: row.missing - prev.missing,
          ...(pilot && { concealedSamples: counterDelta(prev.concealedSamples, row.concealedSamples) }),
          lostAudio: row.lostAudio - prev.lostAudio };
      });
      if (networkFailure) failures.add(networkFailure);
      for (const [i, result] of results.entries()) {
        const { incomplete, visibleMs, presented, nativeMissed } = result.stable;
        if (incomplete || visibleMs < duration || result.fps == null || result.presentedFps == null) {
          failures.add("incomplete-coverage");
        }
        if (duration < 60000 || visibleMs < duration) continue;
        const light = i === 1 && !full;
        const best = light ? presented.light + nativeMissed : presented.main;
        const floor = light ? 28.5 : 57;
        if ((result.fps != null && result.fps < floor) || 1000 * best / visibleMs < floor) failures.add("cadence");
      }
      if (!valid(b, full)) failures.add("wrong-profile");
      for (const failure of failures) allFailures.add(failure);
      const report = { phase, ...measured, ...traffic, playerDrops: drops, transitionMs, reference,
        ...(measured.deviceWindow?.complete === false && { inconclusive: true }),
        failures: [...failures], load: after };
      if (cold) write({ ...report, limitedJoin: results, initialFullFrames: continuity[1].flashFrames });
      else write({ ...report, results });
      if (networkFailure) throw Error(networkFailure);
      if (results.some(row => !row.audio || !row.frames || !row.proofs)) throw Error("no-media-or-proof-" + phase);
      previousA = a.at;
      previousDrops = b.dropped;
      break;
    }
  }
  if (allFailures.size && !reference) throw Error([...allFailures][0]);
}

async function measure(pages, network, plan, pilot) {
  let complete = false, audioPilot;
  try {
    await measurePhases(pages, network, plan, pilot);
    complete = true;
  } finally {
    if (pilot) {
      audioPilot = await pilot.finish(pages, complete);
      write({ audioPilot });
    }
  }
  if (audioPilot && process.env.KEEP_TEST_REFERENCE !== "1" &&
      audioPilot.some(row => row.verdict !== "aprovado")) throw Error("audio-pilot");
  write({ done: true });
}

async function run() {
  if (!Number.isInteger(sample) || sample < 2000 || sample > 120000) throw Error("invalid-sample");
  const plan = require("./keep-edge-windows.cjs").phasePlan(process.env, sample);
  const mainKbps = Number(process.env.KEEP_TEST_MAIN_KBPS ?? 12000);
  const lightKbps = Number(process.env.KEEP_TEST_LIGHT_KBPS ?? 2000);
  if (!Number.isInteger(mainKbps) || mainKbps < 4320 || mainKbps > 20000) throw Error("invalid-test-main-kbps");
  if (![1500, 2000].includes(lightKbps)) throw Error("invalid-test-light-kbps");
  const enabled = process.env.KEEP_TEST_AUDIO_PILOT;
  const pilot = enabled === undefined || enabled === "0" ? null
    : require("./keep-edge-audio.cjs").createPilot(process.env);
  const profiles = clipProfiles(mainKbps, lightKbps);
  const padLight = frame => lightPayload(frame, Math.floor(lightKbps * 125 / 30));
  const browser = await chromium.launch({ channel: "msedge", headless: true, timeout: 15000,
    args: ["--mute-audio", ...(pilot ? ["--autoplay-policy=no-user-gesture-required"] : []),
      "--disable-background-networking", "--disable-sync", "--disable-breakpad",
      "--disable-crash-reporter"] });
  let network;
  try {
    if (process.env.KEEP_TEST_NET === "1") network = await require("./keep-edge-net.cjs")();
    const pages = await Promise.all([viewer(browser, "A", false, undefined, undefined, pilot),
      viewer(browser, "B", true, network, undefined, pilot, plan.device)]);
    const [[big, ...mainDeltas], [small, ...lightDeltas]] = await Promise.all(
      pages.map((page, i) => page.evaluate(sequence, profiles[i]))
    );
    const base64 = bytes => Buffer.from(bytes).toString("base64");
    write({ boot: true, ...(pilot && { audioPilot: "internal-opus" }), big: base64(big), small: base64(padLight(small)),
      mainDeltas: mainDeltas.map(base64), lightDeltas: lightDeltas.map(padLight).map(base64) });
    const measurement = measure(pages, network, plan, pilot).catch(error => {
      const reason = /^[a-zA-Z0-9-]+$/.test(error.message) ? error.message : error.name;
      write({ failure: reason });
    });
    let generations = [];
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const message = JSON.parse(line);
      if (message.finish) break;
      if (message.videoClock) {
        const page = pages[generations.indexOf(message.videoClock.generation)];
        if (page) await page.evaluate(value => window.keepRtpAnchor(value), message.videoClock);
        continue;
      }
      if (message.generations) {
        generations = message.generations;
        await Promise.all(pages.map((page, i) => page.evaluate(g => { window.keepGeneration = g; }, message.generations[i])));
        continue;
      }
      await forwardSignal(pages, network, message);
    }
    await Promise.all(pages.map(page => page.evaluate(() => cleanup())));
    await browser.close();
    await measurement;
  } finally {
    network?.close();
    await browser.close();
  }
}

module.exports = { chromium, viewer, forwardSignal, write, measure };
if (require.main === module) run().catch(error => {
  const configError = /^(invalid-test-[a-z-]+|missing-network-proxy|missing-upload-cap)$/.test(error.message);
  write({ failure: configError ? error.message : error.name || "error" });
  process.exitCode = 1;
});
