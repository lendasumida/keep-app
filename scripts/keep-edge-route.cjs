// Local peers for rtc_fhd_edge_test.rs. No camera, microphone, display capture or live room.
// KEEP_TEST_STUN=1 adds the app's public STUN discovery servers.
const fs = require("node:fs");
const path = require("node:path");
const { stripTypeScriptTypes } = require("node:module");
const readline = require("node:readline");
const web = process.env.KEEP_WEB_TEST;
const { chromium } = require(require.resolve("@playwright/test", { paths: [web] }));
const write = data => process.stdout.write(JSON.stringify(data) + "\n");
const sample = Number(process.env.KEEP_SAMPLE_MS ?? 4000);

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

async function client({ late, stun }) {
  const { bindFhdViewer } = await import("/fhdViewer");
  const { noteRelayCandidate } = await import("/route");
  const video = document.querySelector("video");
  const canvas = document.querySelector("canvas");
  const iceServers = stun ? (await import("/rtc")).DEFAULT_ICE_SERVERS : [];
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
  const early = [];
  window.signal = async data => {
    if (data.sdp) {
      for (const line of data.sdp.sdp.split(/\r?\n/)) noteRelayCandidate(line, remoteRelays);
      await pc.setRemoteDescription(data.sdp);
      for (const c of early.splice(0)) await pc.addIceCandidate(c);
      const answer = await pc.createAnswer();
      await pc.setLocalDescription(answer);
      // Hold only B's candidate announcements. ICE traffic and the Host run normally.
      await sendToHost({ sdp: late ? answer : pc.localDescription.toJSON() });
    } else if (data.candidate) {
      noteRelayCandidate(data.candidate.candidate, remoteRelays);
      if (pc.remoteDescription) await pc.addIceCandidate(data.candidate);
      else early.push(data.candidate);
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
  window.cleanup = () => { view.close(); pc.close(); };
}

async function viewer(browser, name, late) {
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
  await page.exposeFunction("sendToHost", data => write({ name, data }));
  await page.goto("https://keep.test/");
  await page.evaluate(client, { late, stun: process.env.KEEP_TEST_STUN === "1" });
  return page;
}

async function measure(pages) {
  const routeOnly = process.env.KEEP_ROUTE_ONLY === "1";
  const snapshot = () => Promise.all(pages.map(page => page.evaluate(() => snapshot())));
  const valid = (row, full) => row.state === "connected" && row.canvas === full &&
    row.width === (full ? 1920 : 960) && row.height === (full ? 1080 : 540);
  const pause = () => new Promise(resolve => setTimeout(resolve, 250));
  let started = false;
  for (const phase of routeOnly ? ["start"] : ["start", "light", "auto", "loss", "recovered"]) {
    await pages[1].evaluate(value => preference(value), phase);
    const full = phase !== "light" && phase !== "loss";
    const duration = phase === "loss" || phase === "recovered" ? 3000 : sample;
    const requested = Date.now();
    let baseline;
    let previous = 0;
    while (true) {
      await pause();
      const rows = await snapshot();
      const [a, b] = rows;
      if (Date.now() - previous > 5000) {
        write({ phase, status: rows });
        previous = Date.now();
      }
      if (started && !valid(a, true)) {
        write({ phase, status: rows });
        throw Error("peer-A-lost-FHD");
      }
      if (!baseline) {
        if (Date.now() - requested > (routeOnly ? 12000 : 30000)) throw Error("timeout-" + phase);
        if (!valid(a, true) || !valid(b, full) || (phase === "loss" && !b.dropped)) continue;
        if (phase === "start" && rows.some(row => !row.mdns || !row.proofs)) throw Error("missing-mDNS-or-proof");
        if (b.earlyHello || b.heldChecks !== 3) throw Error("unconfirmed-late-path");
        baseline = rows;
        started = true;
        continue;
      }
      if (!valid(b, full)) {
        write({ phase, status: rows });
        throw Error("unexpected-B-state-" + phase);
      }
      if (rows.some((row, i) => row.at - baseline[i].at < duration)) continue;
      const results = rows.map((row, i) => {
        const prev = baseline[i];
        const elapsed = row.at - prev.at;
        const field = row.canvas ? "acks" : "decoded";
        const frames = row[field] - prev[field];
        return { height: row.height, frames, elapsed: Math.round(elapsed), fps: +(frames * 1000 / elapsed).toFixed(2),
          audio: row.audio - prev.audio, pair: row.pair, proofs: row.proofs - prev.proofs, dropped: row.dropped - prev.dropped };
      });
      write({ phase, results });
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
  try {
    const pages = await Promise.all([viewer(browser, "A", false), viewer(browser, "B", true)]);
    const [big, small] = await Promise.all([
      pages[0].evaluate(keyframe, { width: 1920, height: 1080, framerate: 60, bitrate: 12000000, codec: "avc1.42c02a" }),
      pages[1].evaluate(keyframe, { width: 960, height: 540, framerate: 30, bitrate: 2000000, codec: "avc1.42c01f" })
    ]);
    write({ boot: true, big: Buffer.from(big).toString("base64"), small: Buffer.from(small).toString("base64") });
    const measurement = measure(pages).catch(error => {
      const reason = /^[a-zA-Z0-9-]+$/.test(error.message) ? error.message : error.name;
      write({ failure: reason });
    });
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const message = JSON.parse(line);
      if (message.finish) break;
      await pages[message.to === "A" ? 0 : 1].evaluate(data => signal(data), message.data);
    }
    await Promise.all(pages.map(page => page.evaluate(() => cleanup())));
    await browser.close();
    await measurement;
  } finally {
    await browser.close();
  }
}

run().catch(error => {
  write({ failure: error.name || "error" });
  process.exitCode = 1;
});
