const counters = [
  'bytesReceived', 'packetsReceived', 'packetsLost', 'framesReceived', 'framesDecoded',
  'framesDropped', 'freezeCount', 'totalFreezesDuration', 'jitterBufferDelay',
  'jitterBufferEmittedCount', 'callbacks', 'pauses',
];

const audioCounters = ['jitterBufferDelay', 'jitterBufferEmittedCount', 'packetsLost',
  'packetsDiscarded', 'concealedSamples', 'concealmentEvents',
  'insertedSamplesForDeceleration', 'removedSamplesForAcceleration'];

function videoFormat(stats, stream) {
  const selected = stream.codecId && stats.get?.(stream.codecId);
  const codec = selected?.type === 'codec' && /^video\/(?:H264|VP8|VP9|AV1|H265)$/i.test(selected.mimeType)
    ? selected.mimeType : null;
  // Não exportar a linha SDP livre nem identificadores da sessão.
  const fmtp = codec && typeof selected.sdpFmtpLine === 'string'
    ? selected.sdpFmtpLine.split(';').map(x => x.trim()).filter(x =>
      (codec.toLowerCase() === 'video/h264' && /^max-recv-level=[0-9a-f]{4}$/i.test(x)) ||
      /^(?:profile-level-id=[0-9a-f]{6}|packetization-mode=[012]|level-asymmetry-allowed=[01]|(?:max-fs|max-mbps|profile-id|level-idx|tier)=\d{1,9})$/i.test(x)
    ).join(';') || null : null;
  const dimension = x => Number.isSafeInteger(x) && x > 0 ? x : null;
  return { codec, fmtp, width: dimension(stream.frameWidth), height: dimension(stream.frameHeight) };
}

function distribution(gaps, incomplete) {
  if (!gaps.length && !incomplete) return null;
  gaps.sort((a,b) => a-b);
  const percentile = p => incomplete ? null : gaps[Math.ceil(gaps.length*p)-1];
  return {
    fps: incomplete ? null : gaps.length*1000/gaps.reduce((a,b)=>a+b,0),
    count:gaps.length, p50Ms:percentile(.5), p95Ms:percentile(.95), p99Ms:percentile(.99),
    pauses:incomplete ? null : gaps.filter(ms=>ms>100).length, incomplete,
  };
}

export function summarizeReceiver(rows) {
  const intervals = [];
  const audioIntervals = [];
  let visibleMs = 0;
  for (let i = 1; i < rows.length; i++) {
    const a = rows[i - 1], b = rows[i];
    let audio;
    const audioMs = b.audio?.timestamp - a.audio?.timestamp;
    if (Number.isFinite(audioMs) && audioMs > 0 && Number.isSafeInteger(b.audio.generation) &&
        a.audio.generation === b.audio.generation) {
      audio = { ms: audioMs, generation: b.audio.generation, visible: b.visible };
      for (const key of audioCounters) {
        const x = a.audio[key], y = b.audio[key];
        audio[key] = Number.isFinite(x) && x >= 0 && Number.isFinite(y) && y >= x ? y - x : null;
      }
      audio.bufferMs = audio.jitterBufferEmittedCount > 0 && audio.jitterBufferDelay !== null
        ? 1000 * audio.jitterBufferDelay / audio.jitterBufferEmittedCount : null;
      audioIntervals.push(audio);
    }
    const ms = b.ms - a.ms;
    if (!Number.isSafeInteger(b.generation) || typeof b.visible !== 'boolean' ||
        (b.profile !== 'Main' && b.profile !== 'Light') ||
        !(ms > 0 && Number.isFinite(ms)) || a.generation !== b.generation ||
        a.profile !== b.profile || a.visible !== b.visible) continue;
    if (b.visible) visibleMs += ms;
    const interval = { ms, generation: b.generation, profile: b.profile, visible: b.visible };
    for (const key of counters) {
      interval[key] = Number.isFinite(a[key]) && a[key] >= 0 && Number.isFinite(b[key]) && b[key] >= a[key]
        ? b[key] - a[key] : null;
    }
    for (const key of ['codec','fmtp','width','height','presentation']) interval[key] = b[key] ?? null;
    interval.decodedFps = interval.framesDecoded === null ? null : 1000*interval.framesDecoded/ms;
    if (audio) interval.audio = audio;
    intervals.push(interval);
  }
  return { visibleMs, intervals, audioIntervals };
}

// Um receptor controlado por aba, uma trilha de vídeo. Chamar stop() antes do reload.
export function observeReceiver(pc, video, profile,
  persist = data => sessionStorage.setItem('keep-receiver', JSON.stringify(data)), page = document,
  onSample = () => {}, {fhd = false} = {}) {
  const rows = [];
  let generation = 1, inbound, previous, frame, busy = false, stopped = false;
  let audioGeneration = 0, audioId, audioSsrc;
  let callbacks = 0, pauses = 0, sampleFailures = 0;
  let lastDisplay, gaps = [], incomplete = false;
  let displays = [], visibilityChanged = false;
  function visibilityBoundary() {
    visibilityChanged = true;
    boundary();
  }
  function boundary() {
    audioId = undefined;
    videoBoundary();
  }
  function videoBoundary() {
    generation++;
    previous = undefined;
    lastDisplay = undefined;
    gaps = [];
    incomplete = false;
  }
  function presented(now, metadata) {
    if (stopped) return;
    if (!page.hidden) {
      if (fhd && displays) {
        if (displays.length >= 600) displays = null;
        else displays.push({ms:now, ptsUs:Number.isFinite(metadata?.mediaTime)
          ? Math.round(metadata.mediaTime*1e6) : null});
      }
      callbacks++;
      if (now - previous > 100) pauses++;
      previous = now;
      const time = metadata?.expectedDisplayTime, count = metadata?.presentedFrames;
      if (Number.isFinite(time) && Number.isSafeInteger(count)) {
        if (lastDisplay) {
          if (count !== lastDisplay.count + 1 || time <= lastDisplay.time || gaps.length >= 600)
            incomplete = true;
          else gaps.push(time-lastDisplay.time);
        }
        lastDisplay = { time, count };
      } else {
        if (lastDisplay) incomplete = true;
        lastDisplay = undefined;
      }
    }
    frame = video.requestVideoFrameCallback(presented);
  }
  async function sample() {
    if (busy || stopped) return;
    busy = true;
    const start = generation;
    try {
      const stats = await pc.getStats();
      if (stopped || start !== generation) return;
      const streams = [...stats.values()].filter(s => s.type === 'inbound-rtp' && s.kind === 'video');
      const row = { visible: !page.hidden, videoWidth: video?.videoWidth,
        videoHeight: video?.videoHeight, currentTime: video?.currentTime };
      if (fhd) {
        row.visible = page.hidden === false && !visibilityChanged;
        row.observedMs = performance.now();
        row.presented = frame !== undefined ? displays : null;
        row.errors = sampleFailures;
        displays = [];
        visibilityChanged = false;
      }
      const audio = [...stats.values()].filter(r => r.type === 'inbound-rtp' && r.kind === 'audio');
      const id = audio.length === 1 ? audio[0].id : undefined;
      if (id !== audioId || (fhd && id && audio[0].ssrc !== audioSsrc)) audioGeneration++;
      audioId = id;
      if (id) {
        row.audioReceived = audio[0].packetsReceived > 0;
        row.audio = { generation: audioGeneration, timestamp: audio[0].timestamp };
        if (fhd) {
          const s = audio[0], codec = stats.get?.(s.codecId);
          audioSsrc = s.ssrc;
          row.audio.packetsReceived = s.packetsReceived;
          // Só Opus a 48 kHz permite interpretar os blocos de 20 ms da bancada.
          if (codec?.mimeType?.toLowerCase() === 'audio/opus' && codec.clockRate === 48000) {
            row.audio.statsMs = s.timestamp;
            row.audio.totalSamplesReceived = s.totalSamplesReceived;
          }
        }
        for (const key of audioCounters) row.audio[key] = audio[0][key];
      }
      const s = streams.length === 1 ? streams[0] : undefined;
      const current = s && profile();
      if (!s || (current !== 'Main' && current !== 'Light')) {
        videoBoundary();
      } else {
        const format = videoFormat(stats,s);
        const pt = stats.get?.(s.codecId)?.payloadType;
        row.rtpPt = Number.isInteger(pt) && pt >= 0 && pt <= 127 ? pt : null;
        const identity = JSON.stringify([s.id,s.ssrc,s.codecId,current,format]);
        const last = rows.at(-1);
        if (inbound !== identity || !(s.timestamp > last?.ms) ||
            ['framesDecoded','bytesReceived','framesReceived'].some(k =>
              Number.isFinite(s[k]) && Number.isFinite(last?.[k]) && s[k] < last[k])) videoBoundary();
        inbound = identity;
        Object.assign(row, format, { ms: s.timestamp, generation, profile: current,
          presentation: row.visible ? distribution(gaps,incomplete) : null });
        gaps = [];
        incomplete = false;
        for (const key of counters) row[key] = s[key];
        if (frame !== undefined && row.visible) Object.assign(row, { callbacks, pauses });
      }
      rows.push(row);
      if (rows.length > 3601) rows.shift();
      onSample(row);
    } catch {
      sampleFailures++;
      boundary();
    } finally {
      busy = false;
    }
  }
  function stop() {
    if (stopped) return;
    stopped = true;
    clearInterval(timer);
    if (frame !== undefined) video.cancelVideoFrameCallback(frame);
    page.removeEventListener('visibilitychange', visibilityBoundary);
    pc.removeEventListener?.('connectionstatechange', boundary);
    page.defaultView?.removeEventListener('pagehide', stop);
    persist({ ...summarizeReceiver(rows), sampleFailures });
  }
  page.addEventListener('visibilitychange', visibilityBoundary);
  pc.addEventListener?.('connectionstatechange', boundary);
  page.defaultView?.addEventListener('pagehide', stop);
  frame = video?.requestVideoFrameCallback?.(presented);
  const timer = setInterval(sample, 1000);
  return { sample, stop, boundary };
}
