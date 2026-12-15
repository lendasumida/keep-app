// Isolated, test-only NAT for one Edge peer. It accepts packets only from the
// same NIC and the two local WebRTC ports identified during this test. Nothing
// here changes browser statistics, DTLS, ICE credentials or Keep's decisions.
const dgram = require("node:dgram");
const os = require("node:os");
const { once } = require("node:events");
const privateV4 = /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/;
const creditLimit = 12000, queueLimit = 24000;

// Optional presets for B only. Read and validate before opening any socket.
function scenario(env) {
  function integer(name, fallback, min, max) {
    const value = env["KEEP_TEST_" + name];
    if (value === undefined) return fallback;
    if (!/^\d+$/.test(value) || Number(value) < min || Number(value) > max) {
      const label = name === "RTT_MS" ? "rtt" : name.toLowerCase().replaceAll("_", "-");
      throw Error("invalid-test-" + label);
    }
    return Number(value);
  }
  const kbps = integer("KBPS", 3500, 1, 50000);
  const openKbps = integer("OPEN_KBPS", 0, 0, 50000) || null;
  const rtt = integer("RTT_MS", 0, 0, 500);
  const jitterMs = integer("JITTER_MS", 0, 0, rtt / 2);
  const lossEvery = integer("LOSS_EVERY", 0, 0, 1000000);
  const reorderEvery = integer("REORDER_EVERY", 0, 0, 1000000);
  if (lossEvery === 1 || reorderEvery === 1) throw Error("invalid-test-interval");
  if (!reorderEvery && env.KEEP_TEST_REORDER_MS !== undefined) throw Error("invalid-test-reorder");
  const reorderMs = integer("REORDER_MS", 15, 1, 500);
  const impairment = env.KEEP_TEST_IMPAIRMENT;
  if (impairment !== undefined && (impairment !== "limited" || (!lossEvery && !reorderEvery))) {
    throw Error("invalid-test-impairment");
  }
  const uploadKbps = integer("UPLOAD_KBPS", 0, 0, Math.min(kbps, openKbps ?? kbps));
  if (!uploadKbps && (env.KEEP_TEST_UPLOAD_MS !== undefined || env.KEEP_TEST_UPLOAD_PERIOD_MS !== undefined)) {
    throw Error("invalid-test-upload");
  }
  const uploadPeriodMs = integer("UPLOAD_PERIOD_MS", 1000, 2, 60000);
  const uploadMs = integer("UPLOAD_MS", 150, 1, 59999);
  if (uploadMs >= uploadPeriodMs) throw Error("invalid-test-upload-period");
  return { kbps, openKbps, rtt, jitterMs, lossEvery, reorderEvery, reorderMs,
    uploadKbps, uploadMs, uploadPeriodMs, ...(impairment && { impairment }) };
}

// Triangular one-way variation. Even at the maximum amplitude the slope
// never falls below -1, so the target delivery time cannot go backwards.
function jitterOffset({ jitterMs }, elapsedMs) {
  return jitterMs * (1 - Math.abs(elapsedMs % 1000 - 500) / 250);
}

// Integral of the competing rate since the beginning of the capped phase.
// Subtract two samples to charge all crossed boundaries even on a late tick.
function uploadBytes({ uploadKbps, uploadMs, uploadPeriodMs }, elapsedMs) {
  const activeMs = Math.floor(elapsedMs / uploadPeriodMs) * uploadMs + Math.min(elapsedMs % uploadPeriodMs, uploadMs);
  return activeMs * uploadKbps / 8;
}

function categories() {
  return { video: 0, audio: 0, data: 0, other: 0 };
}

function deliveryCounters() {
  return { sentBytes: 0, sentPackets: 0, sentWireBytes: 0, failedBytes: 0, failedPackets: 0,
    cancelledBytes: 0, cancelledPackets: 0 };
}

function counters() {
  return {
    ...deliveryCounters(), returnPath: deliveryCounters(), sent: categories(), offered: categories(),
    forcedLosses: categories(), queueLosses: categories(), oversizeLosses: categories(),
    droppedBytes: 0, held: categories(), reordered: categories(), cancelledQueuedBytes: 0,
    socketErrors: 0, sendErrors: 0, propagationMs: 0, jitterCount: 0, jitterSumMs: 0,
    jitterAbove: 0, jitterBelow: 0, limitedMs: 0, cappedMs: 0, cappedPackets: 0, elapsedMs: 0,
    uploadBytes: 0, uploadOffers: 0, uploadBusyBytes: 0
  };
}

// Scoped trials require evidence of the impairment AND its removal. A packet
// delayed before release can still arrive late and count as reordered. Only
// a new intentional hold or drop contradicts the release.
function limitedFaultGaps(config, limited, window) {
  const missing = [];
  const known = (group, active) => {
    const values = Object.keys(categories()).map(key => group?.[key]);
    return group?.other === 0 && values.every(v => Number.isSafeInteger(v) && v >= 0) && values.some(Boolean) === active;
  };
  // Loss is injected before enqueue, once per N eligible datagrams. A
  // window can straddle the counter's phase, hence floor or ceil. Holds
  // happen after dequeue, so their denominator is different.
  const dropping = limited && config.lossEvery > 0;
  let validLoss = known(window.forcedLosses, dropping);
  if (validLoss && dropping) {
    const kinds = ["audio", "video", "data"];
    const eligible = kinds.reduce((sum, k) => sum + window.offered?.[k], 0);
    const count = kinds.reduce((sum, k) => sum + window.forcedLosses[k], 0);
    const expected = eligible / config.lossEvery;
    validLoss = Number.isSafeInteger(eligible) && kinds.every(k => {
      const offered = window.offered[k];
      return Number.isSafeInteger(offered) && offered >= window.forcedLosses[k];
    }) && count >= Math.floor(expected) && count <= Math.ceil(expected);
  }
  if (!validLoss) missing.push("loss");
  const holding = limited && config.reorderEvery > 0;
  if (!known(window.held, holding) || (holding && !known(window.reordered, true))) missing.push("reorder");
  return missing;
}

// Only subtract known, cumulative fields. Pending bytes are instantaneous
// gauges and can legitimately go down between two reads.
function networkWindow(before, after) {
  const a = before?.simulation, b = after?.simulation;
  const invalid = { complete: false, missing: ["snapshots"] };
  if (!a?.config || !b?.config) return invalid;
  const config = {};
  for (const key of Object.keys(scenario({}))) {
    const value = b.config[key];
    if (value !== a.config[key] || !(Number.isFinite(value) || (key === "openKbps" && value === null))) return invalid;
    config[key] = value;
  }
  if (b.config.impairment !== a.config.impairment) return invalid;
  if (b.config.impairment !== undefined) {
    if (b.config.impairment !== "limited" || (!config.lossEvery && !config.reorderEvery)) return invalid;
    config.impairment = b.config.impairment;
  }
  function subtract(result, left, right) {
    for (const key of Object.keys(result)) {
      if (typeof result[key] === "object") {
        if (!subtract(result[key], left?.[key], right?.[key])) return false;
      } else {
        if (!Number.isFinite(left?.[key]) || !Number.isFinite(right?.[key])) return false;
        result[key] = right[key] - left[key];
        if (key !== "jitterSumMs" && result[key] < 0) return false;
      }
    }
    return true;
  }
  const delta = counters();
  if (!subtract(delta, a, b) || delta.elapsedMs <= 0) return invalid;
  const missing = [];
  if (!delta.sentPackets) missing.push("traffic");
  if (delta.cappedMs > 0 && !delta.cappedPackets) missing.push("bandwidth");
  if (config.jitterMs && (!delta.jitterAbove || !delta.jitterBelow)) missing.push("jitter");
  if (config.impairment === "limited") {
    missing.push(...limitedFaultGaps(config, delta.limitedMs > 0, delta));
  } else {
    if (config.lossEvery && !Object.values(delta.forcedLosses).some(Boolean)) missing.push("loss");
    if (config.reorderEvery && !Object.values(delta.reordered).some(Boolean)) missing.push("reorder");
  }
  if (config.uploadKbps && delta.cappedMs > 0 &&
      (!delta.uploadBytes || !delta.uploadOffers && !delta.uploadBusyBytes)) missing.push("upload");
  if (b.socketErrors || b.sendErrors || b.cancelledPackets || b.returnPath.cancelledPackets) missing.push("transport");
  return { ...delta, config, missing, complete: !missing.length };
}

// One timer for both directions and STUN. Insert after equal deadlines to
// preserve submission order, even if Node truncates delays or wakes up late.
function propagationQueue(dispatch) {
  const queue = [];
  let timer, armed;
  function flush() {
    const now = performance.now();
    while (queue.length && queue[0].due <= now) dispatch(queue.shift());
    if (armed === queue[0]) return;
    if (timer) clearTimeout(timer);
    armed = queue[0];
    if (!armed) return;
    const wake = setTimeout(() => {
      if (timer !== wake) return;
      clearTimeout(wake);
      timer = armed = undefined;
      flush();
    }, Math.max(1, Math.ceil(armed.due - performance.now())));
    timer = wake;
  }
  return {
    add(item) {
      let lo = 0, hi = queue.length;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (queue[mid].due <= item.due) lo = mid + 1;
        else hi = mid;
      }
      queue.splice(lo, 0, item);
      flush();
    },
    close() {
      if (timer) clearTimeout(timer);
      timer = armed = undefined;
      queue.length = 0;
    }
  };
}

// Only inspect outer datagram headers. PT 102 = H.264, PT 111 = Opus.
// Encrypted DTLS application data includes both video and control.
function category(packet) {
  const pt = packet.length >= 12 && (packet[0] >> 6) === 2 ? packet[1] & 127 : -1;
  if (pt === 102) return "video";
  if (pt === 111) return "audio";
  return packet[0] === 23 ? "data" : "other";
}

function bindingResponse(request, address, port) {
  const packet = Buffer.alloc(32);
  packet.writeUInt16BE(0x0101, 0);
  packet.writeUInt16BE(12, 2);
  request.copy(packet, 4, 4, 20); // STUN magic cookie and transaction ID.
  packet.writeUInt16BE(0x0020, 20); // XOR-MAPPED-ADDRESS, IPv4.
  packet.writeUInt16BE(8, 22);
  packet[25] = 1;
  packet.writeUInt16BE(port ^ 0x2112, 26);
  address.split(".").forEach((octet, i) => packet[28 + i] = Number(octet) ^ packet[4 + i]);
  return packet;
}

module.exports = async function network(env = process.env) {
  const config = scenario(env);
  const { rtt, jitterMs, lossEvery, reorderEvery, uploadKbps } = config;
  const entry = Object.values(os.networkInterfaces()).flat().find(row =>
    row.family === "IPv4" && !row.internal && privateV4.test(row.address));
  if (!entry) throw Error("no-local-ipv4-for-test");
  const { address } = entry;
  const sockets = [];
  const stats = counters();
  function resetMarkers() {
    if (env.KEEP_TEST_TRACE === "1") stats.videoMarkers = { inMs: [], outMs: [] };
  }
  resetMarkers();
  function traceMarker(field, packet, kind) {
    const list = stats.videoMarkers?.[field];
    if (list && list.length < 8 && kind === "video" && (packet[1] & 128)) {
      list.push(performance.now() - phaseStart);
    }
  }
  let ready = false, closed = false, closedAt;
  function fail(reason) {
    if (closed) return;
    stats[reason]++;
    if (ready) close();
  }
  function closeSockets() {
    for (const udp of sockets) {
      try { udp.close(); } catch { /* A failed bind may already have closed it. */ }
    }
  }
  const socket = async () => {
    const udp = dgram.createSocket("udp4");
    sockets.push(udp);
    // Keep an error listener after listening. Never pass OS error messages,
    // which may contain addresses and ports, to the inherited stderr.
    udp.on("error", () => fail("socketErrors"));
    udp.bind(0, address);
    await once(udp, "listening");
    if (stats.socketErrors) throw Error("test-net-bind-failure");
    return udp;
  };
  let stun, hostSide, viewerSide;
  try {
    stun = await socket();
    hostSide = await socket();
    viewerSide = await socket();
    // A burst of three 20 Mbps frames can overrun a 64 KiB OS receive
    // socket before the simulated link even sees it. Only size these
    // sockets. Keep the measured bottleneck, token and queue limits intact.
    stats.receiveSocketBytes = [hostSide, viewerSide].map(udp => {
      udp.setRecvBufferSize(512 * 1024);
      return udp.getRecvBufferSize();
    });
  } catch {
    closeSockets();
    throw Error("test-net-bind-failure");
  }
  let hostPort, viewerPort;
  const externalPort = hostSide.address().port;
  const internalPort = viewerSide.address().port;
  const started = performance.now();
  let limited = false, kbps = config.openKbps, phaseStart = started;
  let tokens = kbps ? creditLimit : 0, last = kbps ? started : 0;
  let bytes = 0, dropped = 0, queued = 0, offeredBytes = 0, returnBytes = 0, peakQueue = 0, packets = 0;
  const losses = categories();
  let eligible = 0, holdEligible = 0, sequence = 0, highestSent = 0, lastBaseDue = 0;
  const faultsActive = () => limited || config.impairment !== "limited";
  const queue = [], pending = new Set();
  const propagation = propagationQueue(item => {
    const { udp, packet, port, path, kind, id, offset, enqueued } = item;
    const now = performance.now();
    // Compare dispatches directly because OS callbacks can complete out of order.
    if (path === stats) {
      traceMarker("outMs", packet, kind);
      if (id < highestSent) stats.reordered[kind]++;
      else highestSent = id;
    }
    function complete(error) {
      if (!pending.delete(item)) return;
      if (error) {
        if (path) {
          path.failedPackets++;
          path.failedBytes += packet.length;
        }
        return fail("sendErrors");
      }
      if (!path) return; // The synthetic STUN reply is outside the media budget.
      path.sentPackets++;
      path.sentBytes += packet.length;
      path.sentWireBytes += packet.length + 28;
      if (path === stats) {
        stats.sent[kind]++;
        stats.propagationMs += now - enqueued;
        if (offset > 0) stats.jitterAbove++;
        if (offset < 0) stats.jitterBelow++;
      }
    }
    try { udp.send(packet, port, address, complete); }
    catch { complete(true); }
  });
  function deliver(item) {
    if (closed) return;
    pending.add(item);
    propagation.add(item);
  }
  stun.on("message", (packet, from) => {
    if (closed || from.address !== address || (viewerPort && from.port !== viewerPort) ||
        packet.length < 20 || packet.readUInt16BE(0) !== 1 || packet.readUInt32BE(4) !== 0x2112a442) return;
    viewerPort = from.port;
    // Reproduce the race between the first check and a delayed STUN reply.
    deliver({ udp: stun, port: viewerPort, packet: bindingResponse(packet, address, externalPort),
      due: performance.now() + 650 });
  });
  function recordLoss(packet, kind, cause) {
    cause[kind]++;
    losses[kind]++;
    stats.droppedBytes += packet.length;
    dropped++;
  }
  function send(packet) {
    const enqueued = performance.now(), kind = category(packet);
    const offset = jitterMs ? jitterOffset(config, enqueued - started) : 0;
    if (kbps) stats.cappedPackets++;
    if (jitterMs) {
      stats.jitterCount++;
      stats.jitterSumMs += offset;
    }
    bytes += packet.length;
    lastBaseDue = Math.max(lastBaseDue, enqueued + rtt / 2 + offset);
    let due = lastBaseDue;
    if (reorderEvery && faultsActive() && kind !== "other" && ++holdEligible % reorderEvery === 0) {
      stats.held[kind]++;
      due += config.reorderMs;
    }
    deliver({ udp: viewerSide, packet, port: viewerPort, path: stats, kind,
      id: ++sequence, offset, enqueued, due });
  }
  function phaseUpload(now) {
    return kbps && uploadKbps ? uploadBytes(config, now - phaseStart) : 0;
  }
  function exposure(now) {
    return {
      elapsedMs: now - started,
      limitedMs: stats.limitedMs + (limited ? now - phaseStart : 0),
      cappedMs: stats.cappedMs + (kbps ? now - phaseStart : 0),
      uploadBytes: stats.uploadBytes + phaseUpload(now)
    };
  }
  function refill(now) {
    const competing = phaseUpload(now) - phaseUpload(last);
    const available = tokens + (now - last) * (kbps ?? config.kbps) / 8;
    tokens = Math.min(creditLimit, available - competing);
    if (queue.length && competing) stats.uploadBusyBytes += Math.min(creditLimit, available) - tokens;
    last = now;
  }
  function drain(now = performance.now()) {
    refill(now);
    while (queue.length && (!kbps || tokens >= queue[0].length)) {
      const packet = queue.shift();
      tokens -= packet.length;
      queued -= packet.length;
      send(packet);
    }
  }
  const timer = setInterval(() => { if (queue.length) drain(); }, 2);
  hostSide.on("message", (packet, from) => {
    if (closed || from.address !== address || from.port !== hostPort || !viewerPort) return;
    offeredBytes += packet.length;
    packets++;
    const kind = category(packet);
    traceMarker("inMs", packet, kind);
    stats.offered[kind]++;
    if (lossEvery && faultsActive() && kind !== "other" && ++eligible % lossEvery === 0) {
      return recordLoss(packet, kind, stats.forcedLosses);
    }
    if (!kbps) return send(packet);
    const now = performance.now();
    // A late tick must not cause a false overflow. Refill once at the arrival
    // time, limited to one burst, then admit against the remaining backlog.
    drain(now);
    if (closed) {
      // A synchronous failure while sending an older packet also cancels
      // the pending admission of this datagram, already included in offers.
      stats.cancelledPackets++;
      stats.cancelledBytes += packet.length;
      stats.cancelledQueuedBytes += packet.length;
      return;
    }
    if (packet.length > creditLimit) return recordLoss(packet, kind, stats.oversizeLosses);
    if (queued + packet.length > queueLimit) return recordLoss(packet, kind, stats.queueLosses);
    if (uploadKbps && (now - phaseStart) % config.uploadPeriodMs < config.uploadMs) stats.uploadOffers++;
    queue.push(packet);
    queued += packet.length;
    peakQueue = Math.max(peakQueue, queued);
    drain(now);
  });
  viewerSide.on("message", (packet, from) => {
    if (!closed && from.address === address && from.port === viewerPort && hostPort) {
      returnBytes += packet.length;
      deliver({ udp: hostSide, packet, port: hostPort, path: stats.returnPath, due: performance.now() + rtt / 2 });
    }
  });

  function close() {
    if (closed) return;
    closedAt = performance.now();
    closed = true;
    clearInterval(timer);
    propagation.close();
    stats.cancelledQueuedBytes = queued;
    stats.cancelledBytes += queued;
    stats.cancelledPackets += queue.length;
    for (const { path, packet } of pending) {
      if (!path) continue;
      path.cancelledPackets++;
      path.cancelledBytes += packet.length;
    }
    pending.clear();
    queue.length = queued = 0;
    closeSockets();
  }
  function snapshot() {
    const simulation = structuredClone(stats);
    Object.assign(simulation, exposure(closedAt ?? performance.now()));
    simulation.uploadBytes = Math.floor(simulation.uploadBytes);
    simulation.config = { ...config };
    simulation.pendingBytes = bytes - stats.sentBytes - stats.failedBytes - stats.cancelledBytes + stats.cancelledQueuedBytes;
    const back = simulation.returnPath;
    back.pendingBytes = returnBytes - back.sentBytes - back.failedBytes - back.cancelledBytes;
    const result = { bytes, dropped, losses: { ...losses }, rtt, kbps, queued, peakQueue,
      offeredBytes, wireBytes: offeredBytes + packets * 28, returnBytes, simulation };
    if (stats.socketErrors || stats.sendErrors) {
      throw Object.assign(Error("test-net-udp-failure"), { snapshot: result });
    }
    return result;
  }
  ready = true;
  return {
    url: "stun:" + address + ":" + stun.address().port,
    limit(value) {
      if (closed) return;
      const now = performance.now();
      if (value !== limited) {
        refill(now);
        Object.assign(stats, exposure(now));
        phaseStart = now;
        resetMarkers();
        limited = value;
        kbps = limited ? config.kbps : config.openKbps;
      }
      drain(now);
    },
    snapshot, window: networkWindow,
    // Restrict signaling to the two mapped endpoints, so no direct shortcut
    // between local processes can bypass the bandwidth limit.
    signal(data, toHost) {
      if (closed) return null;
      if (data.sdp) {
        data.sdp.sdp = data.sdp.sdp.split("\n").filter(line =>
          !/^a=(candidate:|end-of-candidates)/.test(line)).join("\n");
        return data;
      }
      if (!data.candidate?.candidate) return null;
      const fields = data.candidate.candidate.split(/\s+/);
      if (fields[1] !== "1" || fields[2]?.toLowerCase() !== "udp" || fields[4] !== address) return null;
      if (toHost) {
        return fields[7] === "srflx" && Number(fields[5]) === externalPort ? data : null;
      }
      if (fields[7] !== "host" || hostPort) return null;
      hostPort = Number(fields[5]);
      fields[5] = String(internalPort);
      data.candidate.candidate = fields.join(" ");
      return data;
    },
    close
  };
};

Object.assign(module.exports, { scenario, jitterOffset, uploadBytes, limitedFaultGaps, window: networkWindow });
