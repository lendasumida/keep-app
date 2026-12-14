// Local peers for rtc_fhd_edge_test.rs. No camera, microphone, display capture or live room.
// KEEP_TEST_STUN=1 adds the app's public STUN discovery servers.
// KEEP_TEST_NET=1 uses a test-only local NAT and limits B to 3.5 Mbps in Auto.
// KEEP_TEST_COLD=1 also limits B from its very first packet through the initial trial.
const fs = require("node:fs");
const path = require("node:path");
const { stripTypeScriptTypes } = require("node:module");
const readline = require("node:readline");
const web = process.env.KEEP_WEB_TEST;
const { chromium } = require(require.resolve("@playwright/test", { paths: [web] }));
const write = data => process.stdout.write(JSON.stringify(data) + "\n");
const sample = Number(process.env.KEEP_SAMPLE_MS ?? 4000);

// The RTP payloader drops standalone H.264 filler NALs. A filler payload
// in an SEI before the slice survives packetization, so the limited link
// really has to carry a 2 Mbps fallback stream. The image stays unchanged.
function lightPayload(frame) {
  const raw = Buffer.from(frame);
  if (process.env.KEEP_TEST_LOAD !== "1") return raw;
  const slice = raw.findIndex((value, i) =>
    (value & 31) === 5 && raw[i - 1] === 1 && raw[i - 2] === 0 && raw[i - 3] === 0);
  const pos = slice - (raw[slice - 4] === 0 ? 4 : 3);
  if (pos < 0 || raw.length > 8250) return raw;
  let size = 8333 - raw.length - 8;
  while (size + Math.floor(size / 255) + 8 + raw.length > 8333) size--;
  const sei = Buffer.concat([Buffer.from([0, 0, 0, 1, 6, 3]), Buffer.alloc(Math.floor(size / 255), 255),
    Buffer.from([size % 255]), Buffer.alloc(size, 255), Buffer.from([128])]);
  return Buffer.concat([raw.subarray(0, pos), sei, raw.subarray(pos)]);
}

// Real Annex B keyframes for the main and fallback decoders, generated entirely in memory.
async function keyframe({ width, height, framerate, bitrate, codec }) {
  const input = new Uint8Array(width * height * 3 / 2).fill(128);
  input.fill(54, 0, width * height);
  input.fill(126, 0, width * height / 2);
  let bytes;
  const encoder = new VideoEncoder({
    output: chunk => {
      const raw = new Uint8Array(chunk.byteLength);
      chunk.copyTo(raw);
      bytes = Array.from(raw);
    },
    error: error => { throw error; }
  });
  encoder.configure({ width, height, framerate, bitrate, codec, latencyMode: "realtime",
    hardwareAcceleration: "prefer-software", avc: { format: "annexb" } });
  const frame = new VideoFrame(input, { format: "I420", codedWidth: width, codedHeight: height,
    timestamp: 0, duration: Math.round(1e6 / framerate) });
  encoder.encode(frame, { keyFrame: true });
  frame.close();
  await encoder.flush();
  encoder.close();
  return bytes;
}

async function client({ late, stun, mapped }) {
  const { bindFhdViewer } = await import("/fhdViewer");
  const { noteRelayCandidate } = await import("/route");
  const { CandidateQueue, DEFAULT_ICE_SERVERS } = await import("/rtc");
  const video = document.querySelector("video");
  const canvas = document.querySelector("canvas");
  const iceServers = mapped ? [{ urls: mapped }] : stun ? DEFAULT_ICE_SERVERS : [];
  const pc = new RTCPeerConnection({ iceServers });
  const remoteRelays = new Set();
  const info = { checks: 0, direct: 0, proofs: 0, mdns: 0, srflx: 0, hello: 0, acks: 0, heldChecks: 0,
    earlyHello: 0, dropped: 0, stops: 0, reject: 0, needIdr: 0, full: 0 };
  const offered = [];
  const pending = [];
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
      if (typeof event.data !== "string") return;
      const message = JSON.parse(event.data);
      if (message.type === "route_check" && message.proof) info.proofs++;
      if (message.type === "stop") {
        info.stops++;
        info.stopReason = ["lag", "stall"].includes(message.reason) ? message.reason : "other";
      }
      if (message.type === "hello") {
        info.hello++;
        if (hold) info.earlyHello++;
      }
    });
  });
  const send = RTCDataChannel.prototype.send;
  RTCDataChannel.prototype.send = function (data) {
    if (typeof data === "string") {
      const message = JSON.parse(data);
      if (message.type === "presented") info.acks++;
      if (message.type === "reject") info.reject++;
      if (message.type === "need_idr") info.needIdr++;
      if (message.type === "route_status") {
        info.checks++;
        if (message.direct) info.direct++;
        if (message.full) info.full++;
        if (hold && ++info.heldChecks === 3) {
          hold = false;
          for (const candidate of pending.splice(0)) sendToHost({ candidate });
        }
      }
    }
    return send.call(this, data);
  };
  const view = bindFhdViewer(pc, { video, canvas, preference: "auto", remoteRelays,
    isCurrent: () => true, onQuality: () => {} });
  pc.ontrack = event => { if (event.streams[0]) video.srcObject = event.streams[0]; };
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
    interrupt = value === "loss";
    view.setPreference(value === "light" ? "light" : "auto");
  };
  window.snapshot = async () => {
    const stats = await pc.getStats();
    const rows = Array.from(stats.values());
    const transport = rows.find(row => row.type === "transport");
    const pair = stats.get(transport?.selectedCandidatePairId);
    const local = stats.get(pair?.localCandidateId);
    const remote = stats.get(pair?.remoteCandidateId);
    const rtp = kind => rows.find(row => row.type === "inbound-rtp" && row.kind === kind);
    return {
      ...info, at: performance.now(), state: pc.connectionState, canvas: !canvas.hidden,
      width: canvas.hidden ? video.videoWidth : canvas.width,
      height: canvas.hidden ? video.videoHeight : canvas.height,
      decoded: rtp("video")?.framesDecoded ?? 0, audio: rtp("audio")?.packetsReceived ?? 0,
      pair: [local?.candidateType, remote?.candidateType].join("/"),
      samePort: offered.filter(c => c.protocol === "udp" && c.port === local?.port).map(c => c.type),
      signalled: pc.localDescription?.sdp.includes(".local ") ?? false
    };
  };
  window.cleanup = () => { queue.detach(); view.close(); pc.close(); };
}

async function viewer(browser, name, late, network) {
  const ctx = await browser.newContext({ serviceWorkers: "block", acceptDownloads: false });
  const page = await ctx.newPage();
  await ctx.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== "https://keep.test") return route.abort();
    if (url.pathname === "/") return route.fulfill({ contentType: "text/html",
      body: "<!doctype html><video autoplay muted></video><canvas hidden></canvas>" });
    if (!/^\/(fhd(Viewer|Receiver|Playback|Route|Evidence)|route|rtc)$/.test(url.pathname)) return route.abort();
    const source = fs.readFileSync(path.join(web, "src", "app", url.pathname.slice(1) + ".ts"), "utf8");
    return route.fulfill({ contentType: "text/javascript", body: stripTypeScriptTypes(source) });
  });
  await page.exposeFunction("sendToHost", data => {
    if (network) data = network.signal(data, true);
    if (data) write({ name, data });
  });
  await page.goto("https://keep.test/");
  await page.evaluate(client, { late, stun: process.env.KEEP_TEST_STUN === "1", mapped: network?.url });
  return page;
}

async function measure(pages, network) {
  const routeOnly = process.env.KEEP_ROUTE_ONLY === "1";
  const snapshot = () => Promise.all(pages.map(page => page.evaluate(() => snapshot())));
  const valid = (row, full) => row.state === "connected" && row.canvas === full &&
    row.width === (full ? 1920 : 960) && row.height === (full ? 1080 : 540);
  const pause = () => new Promise(resolve => setTimeout(resolve, 250));
  let started = false;
  const phases = routeOnly ? ["start"] : ["start", "light", "auto", "loss", "recovered"];
  if (network && process.env.KEEP_TEST_COLD === "1") phases.unshift("limitedJoin");
  for (const phase of phases) {
    const cold = phase === "limitedJoin";
    const limited = network && (cold || phase === "light");
    if (network) network.limit(limited);
    await pages[1].evaluate(value => preference(value), limited ? "auto" : phase);
    const full = !cold && phase !== "light" && phase !== "loss";
    const duration = phase === "loss" || phase === "recovered" ? 3000 : sample;
    const requested = Date.now();
    let baseline;
    let before;
    let previous = 0;
    while (true) {
      await pause();
      const rows = await snapshot();
      const [a, b] = rows;
      if (Date.now() - previous > 5000) {
        write({ phase, status: rows, network: network?.snapshot() });
        previous = Date.now();
      }
      if (started && !valid(a, true)) {
        write({ phase, status: rows });
        throw Error("peer-A-lost-FHD");
      }
      if (!baseline) {
        if (Date.now() - requested > (routeOnly && !network ? 12000 : 35000)) throw Error("timeout-" + phase);
        if (cold && (!b.stops || !b.proofs)) continue;
        if (!valid(a, true) || !valid(b, full) || (phase === "loss" && !b.dropped)) continue;
        if (phase === "start" && rows.some(row => !row.mdns || !row.proofs)) throw Error("missing-mDNS-or-proof");
        if (b.earlyHello || b.heldChecks !== 3) throw Error("unconfirmed-late-path");
        baseline = rows;
        before = network?.snapshot();
        started = true;
        continue;
      }
      if (!valid(b, full)) {
        write({ phase, status: rows });
        throw Error("unexpected-B-state-" + phase);
      }
      if (limited && b.acks !== baseline[1].acks) throw Error("flashed-FHD-on-limited-link");
      if (rows.some((row, i) => row.at - baseline[i].at < duration)) continue;
      const results = rows.map((row, i) => {
        const prev = baseline[i];
        const elapsed = row.at - prev.at;
        const field = row.canvas ? "acks" : "decoded";
        const frames = row[field] - prev[field];
        return { height: row.height, frames, elapsed: Math.round(elapsed), fps: +(frames * 1000 / elapsed).toFixed(2),
          audio: row.audio - prev.audio, pair: row.pair, proofs: row.proofs - prev.proofs, dropped: row.dropped - prev.dropped };
      });
      const after = network?.snapshot();
      const kbps = after && Math.round((after.bytes - before.bytes) * 8 / results[1].elapsed);
      const lost = after && after.dropped - before.dropped;
      if (cold) {
        write({ phase, limitedJoin: results, kbps, lost, initialFullFrames: baseline[1].acks });
        if (results[0].fps < 57 || results[1].fps < 28.5) throw Error("limited-join-cadence");
      } else {
        write({ phase, results, kbps, lost });
      }
      if (network && (!kbps || (limited && kbps > 3600))) throw Error("invalid-network-rate");
      if (results.some(row => !row.audio || !row.frames || !row.proofs)) throw Error("no-media-or-proof-" + phase);
      break;
    }
  }
  write({ done: true });
}

async function run() {
  if (!Number.isInteger(sample) || sample < 2000 || sample > 120000) throw Error("invalid-sample");
  const browser = await chromium.launch({ channel: "msedge", headless: true, timeout: 15000,
    args: ["--mute-audio", "--disable-background-networking", "--disable-sync", "--disable-breakpad",
      "--disable-crash-reporter"] });
  let network;
  try {
    if (process.env.KEEP_TEST_NET === "1") network = await require("./keep-edge-net.cjs")();
    const pages = await Promise.all([viewer(browser, "A", false), viewer(browser, "B", true, network)]);
    const [big, small] = await Promise.all([
      pages[0].evaluate(keyframe, { width: 1920, height: 1080, framerate: 60, bitrate: 12000000, codec: "avc1.42c02a" }),
      pages[1].evaluate(keyframe, { width: 960, height: 540, framerate: 30, bitrate: 2000000, codec: "avc1.42c01f" })
    ]);
    write({ boot: true, big: Buffer.from(big).toString("base64"), small: lightPayload(small).toString("base64") });
    const measurement = measure(pages, network).catch(error => {
      const reason = /^[a-zA-Z0-9-]+$/.test(error.message) ? error.message : error.name;
      write({ failure: reason });
    });
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const message = JSON.parse(line);
      if (message.finish) break;
      const data = network && message.to === "B" ? network.signal(message.data, false) : message.data;
      if (data) await pages[message.to === "A" ? 0 : 1].evaluate(value => signal(value), data);
    }
    await Promise.all(pages.map(page => page.evaluate(() => cleanup())));
    await browser.close();
    await measurement;
  } finally {
    network?.close();
    await browser.close();
  }
}

run().catch(error => {
  write({ failure: error.name || "error" });
  process.exitCode = 1;
});
