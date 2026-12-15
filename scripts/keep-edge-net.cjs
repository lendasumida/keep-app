// Isolated, test-only NAT for one Edge peer. It accepts packets only from the
// same NIC and the two local WebRTC ports identified during this test. Nothing
// here changes browser statistics, DTLS, ICE credentials or Keep's decisions.
const dgram = require("node:dgram");
const os = require("node:os");
const { once } = require("node:events");
const privateV4 = /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/;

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

module.exports = async function network() {
  // Optional symmetric propagation delay, in addition to queueing at the bottleneck.
  const rtt = Number(process.env.KEEP_TEST_RTT_MS ?? 0);
  if (!Number.isInteger(rtt) || rtt < 0 || rtt > 500) throw Error("invalid-test-rtt");
  const entry = Object.values(os.networkInterfaces()).flat().find(row =>
    row.family === "IPv4" && !row.internal && privateV4.test(row.address));
  if (!entry) throw Error("no-local-ipv4-for-test");
  const { address } = entry;
  const sockets = [];
  const socket = async () => {
    const udp = dgram.createSocket("udp4");
    sockets.push(udp);
    udp.bind(0, address);
    await once(udp, "listening");
    return udp;
  };
  const stun = await socket();
  const hostSide = await socket();
  const viewerSide = await socket();
  let hostPort, viewerPort;
  const externalPort = hostSide.address().port;
  const internalPort = viewerSide.address().port;
  let closed = false;
  const delayed = new Set();
  function deliver(udp, packet, port) {
    if (!rtt) return udp.send(packet, port, address);
    const timer = setTimeout(() => {
      delayed.delete(timer);
      if (!closed) udp.send(packet, port, address);
    }, rtt / 2);
    delayed.add(timer);
  }
  stun.on("message", (packet, from) => {
    if (from.address !== address || (viewerPort && from.port !== viewerPort) ||
        packet.length < 20 || packet.readUInt16BE(0) !== 1 || packet.readUInt32BE(4) !== 0x2112a442) return;
    viewerPort = from.port;
    const reply = bindingResponse(packet, address, externalPort);
    // Reproduce the race between the first check and a delayed STUN reply.
    const timer = setTimeout(() => {
      delayed.delete(timer);
      if (!closed) stun.send(reply, viewerPort, address);
    }, 650);
    delayed.add(timer);
  });

  let limited = false;
  let bytes = 0, dropped = 0, queued = 0, tokens = 0, last = 0;
  let offeredBytes = 0, returnBytes = 0, peakQueue = 0, packets = 0;
  const losses = { video: 0, audio: 0, data: 0, other: 0 };
  function recordLoss(packet) {
    // Only count the outer datagram headers. The local host uses PT 102
    // for H.264 and 111 for Opus. DTLS application data also carries control.
    const pt = packet.length >= 12 && (packet[0] >> 6) === 2 ? packet[1] & 127 : -1;
    if (pt === 102) losses.video++;
    else if (pt === 111) losses.audio++;
    else if (packet[0] === 23) losses.data++;
    else losses.other++;
    dropped++;
  }
  const queue = [];
  const bytesPerMs = 3500 / 8;
  const send = packet => {
    bytes += packet.length;
    deliver(viewerSide, packet, viewerPort);
  };
  function drain() {
    const now = performance.now();
    tokens = Math.min(12000, tokens + (now - last) * bytesPerMs);
    last = now;
    while (queue.length && (!limited || tokens >= queue[0].length)) {
      const packet = queue.shift();
      tokens -= packet.length;
      queued -= packet.length;
      send(packet);
    }
  }
  const timer = setInterval(() => { if (queue.length) drain(); }, 2);
  hostSide.on("message", (packet, from) => {
    if (from.address !== address || from.port !== hostPort || !viewerPort) return;
    offeredBytes += packet.length;
    packets++;
    if (!limited) return send(packet);
    if (queued + packet.length > 24000) return recordLoss(packet);
    queue.push(packet);
    queued += packet.length;
    peakQueue = Math.max(peakQueue, queued);
    drain();
  });
  viewerSide.on("message", (packet, from) => {
    if (from.address === address && from.port === viewerPort && hostPort) {
      returnBytes += packet.length;
      deliver(hostSide, packet, hostPort);
    }
  });

  return {
    url: "stun:" + address + ":" + stun.address().port,
    limit(value) { limited = value; drain(); },
    snapshot() {
      // IPv4 on the local proxy. Count all outbound UDP datagrams, including
      // SRTP/DTLS, audio, control and 20 + 8 bytes of IP / UDP headers.
      return { bytes, dropped, losses: { ...losses }, rtt, kbps: limited ? 3500 : null, queued, peakQueue,
        offeredBytes, wireBytes: offeredBytes + packets * 28, returnBytes };
    },
    // Restrict signaling to the two mapped endpoints, so no direct shortcut
    // between local processes can bypass the bandwidth limit.
    signal(data, toHost) {
      if (data.sdp) {
        data.sdp.sdp = data.sdp.sdp.split("\n").filter(line =>
          !/^a=(candidate:|end-of-candidates)/.test(line)).join("\n");
        return data;
      }
      if (!data.candidate?.candidate) return null;
      const fields = data.candidate.candidate.split(/\s+/);
      if (fields[1] !== "1" || fields[2].toLowerCase() !== "udp" || fields[4] !== address) return null;
      if (toHost) {
        return fields[7] === "srflx" && Number(fields[5]) === externalPort ? data : null;
      }
      if (fields[7] !== "host" || hostPort) return null;
      hostPort = Number(fields[5]);
      fields[5] = String(internalPort);
      data.candidate.candidate = fields.join(" ");
      return data;
    },
    close() {
      closed = true;
      clearInterval(timer);
      for (const timeout of delayed) clearTimeout(timeout);
      for (const udp of sockets) udp.close();
    }
  };
};
