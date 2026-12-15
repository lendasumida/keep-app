"use strict";

// O arquivo local é fixo. As opções do ensaio não selecionam código nem URL.
function installEdgeAv(page, options) {
  const worklet = require("node:fs").readFileSync(require.resolve("./keep-fhd-worklet.mjs"), "utf8");
  return page.evaluate(installReceiver, { options, worklet });
}

// Serializada por page.evaluate. Não pode depender do escopo do Node.
function installReceiver({options, worklet}) {
  if (options?.enabled !== true || globalThis.location?.origin !== "https://keep.test" ||
      globalThis.keepEdgeAv || (options.physicalOutput !== undefined && options.physicalOutput !== false) ||
      Object.keys(options).some(k => !["enabled", "references", "physicalOutput"].includes(k))) return false;
  const ranges = options.references;
  const id = n => Number.isInteger(n) && n >= 1 && n <= 511;
  if (!Array.isArray(ranges) || ranges.length !== 3 || ![...ranges].every((r, i) =>
    Array.isArray(r) && r.length === 2 && id(r[0]) && id(r[1]) && r[1] >= r[0] &&
    (!i || r[0] === ranges[i-1][1]+1)) || ranges[2][1]-ranges[0][0]+1 < 180) return false;
  const counters = {unreadable: 0, regressions: 0, repeats: 0};
  const data = {references: ranges.map(r => [...r]), images: [], visual: [], pulses: [], clock: [], counters,
    output: null, attached: false, complete: false, failure: null,
    spans: [], weak: [], inputFrames: 0, timings: []};
  let lastSeq, lastId, nonce = 0, closed = false;
  const scratch = document.createElement("canvas");
  scratch.width = 60;
  scratch.height = 1;
  const g = scratch.getContext("2d", {willReadFrequently: true});
  if (!g) return false;
  g.imageSmoothingEnabled = false;

  // 60 células em preto e branco, amostradas no centro da faixa do gerador.
  // Ler uma única linha reduzida. Não conservar a imagem ou registrar pixels.
  function marker(source, width, height) {
    if (!((width === 1920 && height === 1080) || (width === 960 && height === 540))) return;
    g.drawImage(source, 0, 0, width, width/30, 0, 0, 60, 1);
    const pixels = g.getImageData(0, 0, 60, 1).data;
    function code(first, end) {
      let value = 0;
      for (let i = first*4; i < end*4; i += 4) {
        const light = (pixels[i] + 2*pixels[i+1] + pixels[i+2]) / 4;
        if (pixels[i+3] !== 255 || (light > 80 && light < 175)) return NaN;
        value = value*2 + Number(light >= 175);
      }
      return value;
    }
    if (code(0, 8) !== 0xa6 || code(55, 60) !== 0x15) return;
    const word = code(8, 23), seq = code(23, 55);
    if (!Number.isInteger(word) || !Number.isInteger(seq)) return;
    let crc = word;
    for (let bit = 8; bit >= 0; bit--) if (crc & (64 << bit)) crc ^= 0x43 << bit;
    if (!crc) return {id: word >>> 6, seq};
  }
  function observe(source, width, height, ms) {
    if (closed || document.hidden || source?.hidden ||
        source.checkVisibility?.({checkOpacity: true, checkVisibilityCSS: true}) === false) return;
    let frame;
    try { frame = marker(source, width, height); } catch { /* leitura indisponível */ }
    // Conservar só a sequência óptica e a hora local até o fechamento das
    // janelas. Quadros neutros e repetições também fazem parte da cadência.
    data.images.push({ms, seq: frame?.seq ?? null});
    if (!frame || !Number.isFinite(ms) || ms < 0) { counters.unreadable++; return; }
    if (frame.seq < lastSeq) { counters.regressions++; return; }
    if (frame.seq === lastSeq) { counters.repeats++; return; }
    lastSeq = frame.seq;
    // Vários desenhos do mesmo flash formam um só evento. Uma nova borda
    // depois do fundo neutro é outra ocorrência, inclusive com ID repetido.
    if (frame.id && frame.id !== lastId) data.visual.push({...frame, ms});
    lastId = frame.id;
  }
  function draw(canvas) {
    observe(canvas, canvas.width, canvas.height, performance.now());
  }
  function native(video, meta) {
    observe(video, video.videoWidth, video.videoHeight, meta?.presentationTime);
  }
  async function bounded(promise) {
    let timer;
    try {
      return await Promise.race([promise, new Promise((_, reject) => {
        timer = setTimeout(reject, 1000);
      })]);
    } finally { clearTimeout(timer); }
  }
  async function calibrate() {
    let samples = 0, best;
    for (let i = 0; i < 6 && !closed; i++) {
      const request = {type: "av_clock", nonce: ++nonce, t0Ms: performance.now()};
      let response;
      try { response = await bounded(globalThis.keepAvClock(request)); } catch { break; }
      const t3Ms = performance.now();
      if (response?.type !== "av_clock" || response.nonce !== request.nonce) continue;
      const {recvQpcUs, sendQpcUs} = response;
      if (![recvQpcUs, sendQpcUs].every(n => Number.isSafeInteger(n) && n >= 0) ||
          sendQpcUs < recvQpcUs) continue;
      const rttMs = t3Ms - request.t0Ms - (sendQpcUs - recvQpcUs)/1000;
      if (!Number.isFinite(rttMs) || rttMs < 0) continue;
      samples++;
      if (!best || rttMs < best.rttMs) best = {t0Ms: request.t0Ms, t3Ms, recvQpcUs, sendQpcUs, rttMs};
    }
    if (best && !closed) data.clock.push(best);
    return {samples, rttMs: best?.rttMs ?? null};
  }
  let ctx, source, probe, track, flushed;
  const fail = reason => { data.failure ??= reason; return false; };
  const count = n => Number.isSafeInteger(n) && n >= 0;
  function batch(m) {
    if (m.invalid !== false || ![m.fromFrame, m.untilFrame, m.inputFrames].every(count) ||
        m.untilFrame <= m.fromFrame || m.inputFrames > m.untilFrame-m.fromFrame ||
        (data.untilFrame !== undefined && m.fromFrame !== data.untilFrame) ||
        !Array.isArray(m.spans) || (m.weak !== undefined && !Array.isArray(m.weak))) return fail("render");
    data.fromFrame ??= m.fromFrame;
    data.untilFrame = m.untilFrame;
    data.inputFrames += m.inputFrames;
    let previous = m.fromFrame, signal = 0;
    for (const span of m.spans) {
      if (!Array.isArray(span) || span.length !== 2 || !count(span[0]) || !count(span[1]) ||
          span[0] < previous || span[1] <= span[0] || span[1] > m.untilFrame) return fail("render");
      const last = data.spans.at(-1);
      if (last?.[1] === span[0]) last[1] = span[1];
      else data.spans.push([...span]);
      previous = span[1];
      signal += span[1] - span[0];
    }
    if (signal > m.inputFrames) fail("render");
    previous = m.fromFrame;
    for (const range of m.weak ?? []) {
      if (!Array.isArray(range) || range.length !== 3 || !range.every(count) ||
          range[0] < previous || range[1] <= range[0] || range[1] > m.untilFrame || !range[2]) return fail("render");
      data.weak.push([...range]);
      previous = range[1];
    }
    data.timings.push({ms: performance.now(), currentTime: ctx.currentTime, state: ctx.state});
  }
  function onmessage({data: m}) {
    if (!checkSink()) return;
    if (m?.type === "done") return flushed?.();
    if (m?.type === "render") return batch(m);
    const observedMs = performance.now();
    let stamp = null;
    try {
      const {contextTime, performanceTime} = ctx.getOutputTimestamp();
      stamp = {contextTime, performanceTime};
    } catch { /* O pulso sem relógio deve continuar na contagem. */ }
    data.pulses.push({id: id(m?.id) ? m.id : null, time: m?.time, observedMs, stamp});
  }
  async function closeAudio() {
    if (probe) {
      probe.port.onmessage = null;
      probe.disconnect();
    }
    source?.disconnect();
    if (ctx && ctx.state !== "closed") {
      ctx.onstatechange = null;
      ctx.onsinkchange = null;
      await ctx.close();
    }
  }
  function checkSink() {
    try { if (ctx.sinkId?.type === "none") return true; }
    catch { /* Sem confirmação, interromper o grafo. */ }
    data.attached = false;
    data.output = null;
    flushed?.();
    void closeAudio().catch(() => fail("sink"));
    return fail("sink");
  }
  async function attach(pc, stream) {
    if (closed || track) return fail("track");
    try {
      const tracks = stream?.getAudioTracks?.();
      if (tracks?.length !== 1 || tracks[0].kind !== "audio" || tracks[0].readyState !== "live" ||
          !pc?.getReceivers?.().some(r => r.track === tracks[0])) return fail("track");
      track = tracks[0];
      // Não há fallback do sink silencioso para um dispositivo físico.
      if (!("sinkId" in AudioContext.prototype)) return fail("sink");
      ctx = new AudioContext({sampleRate: 48000, sinkId: {type: "none"}});
      if (!checkSink()) return false;
      ctx.onsinkchange = checkSink;
      if (ctx.sampleRate !== 48000) {
        await closeAudio();
        return fail("sink");
      }
      // No Edge, o carregador do worklet pode ignorar a interceptação da página.
      const url = URL.createObjectURL(new Blob([worklet], {type: "text/javascript"}));
      try {
        await bounded(ctx.audioWorklet.addModule(url));
      } finally {
        URL.revokeObjectURL(url);
      }
      if (data.failure || !checkSink()) return false;
      if (ctx.state !== "running") await bounded(ctx.resume());
      if (data.failure || !checkSink()) return false;
      if (closed || ctx.state !== "running" || track.readyState !== "live") throw Error();
      data.sampleRate = ctx.sampleRate;
      source = ctx.createMediaStreamSource(new MediaStream([track]));
      probe = new AudioWorkletNode(ctx, "keep-pulse", {
        numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1],
        channelCount: 1, channelCountMode: "explicit", processorOptions: {edgeAv: true}
      });
      probe.port.onmessage = onmessage;
      probe.onprocessorerror = () => fail("processor");
      ctx.onstatechange = () => { if (!closed && ctx.state !== "running") fail("clock"); };
      source.connect(probe);
      probe.connect(ctx.destination);
      data.output = "none";
      data.attached = true;
      return true;
    } catch {
      await closeAudio();
      return fail("audio");
    }
  }
  function snapshot() {
    return {...counters, visibleMarkers: data.visual.length, pulses: data.pulses.length, bursts: data.clock.length,
      attached: data.attached, failure: data.failure, inputFrames: data.inputFrames};
  }
  async function finish() {
    if (closed) return data;
    closed = true;
    if (data.attached && checkSink()) {
      if (track.readyState !== "live" || ctx.state !== "running") fail("clock");
      try {
        const done = new Promise(resolve => { flushed = resolve; });
        probe.port.postMessage({type: "finish"});
        await bounded(done);
        data.complete = !data.failure && data.untilFrame > data.fromFrame;
      } catch { fail("flush"); }
      await closeAudio();
    }
    return data;
  }
  globalThis.keepEdgeAv = {draw, native, attach, calibrate, snapshot, finish};
  return true;
}

const count = n => Number.isSafeInteger(n) && n >= 0;
const list = value => Array.isArray(value) ? value : [];

// Mesma convenção (início, fim] do transporte. O maior número observado
// antes da janela fixa a referência. Um salto de sequência conta uma única
// imagem, mesmo que a origem tenha desenhado outros quadros nesse intervalo.
function imageWindow(images, start, end) {
  let distinctFrames = 0, repeats = 0, regressions = 0, unreadable = 0;
  let previousMs = -Infinity, highest, changed = start, distinctMaxGapMs = 0;
  let incomplete = !Number.isFinite(start) || !Number.isFinite(end) || end <= start;
  for (const row of list(images)) {
    const {ms, seq} = row ?? {};
    if (!Number.isFinite(ms) || ms < 0) { incomplete = true; continue; }
    if (ms > end) continue;
    const inside = ms > start;
    const bad = !count(seq) || seq > 0xffffffff || ms <= previousMs;
    previousMs = ms;
    if (bad || seq < highest) {
      if (inside) {
        if (bad) unreadable++;
        else regressions++;
      }
      // Uma leitura incerta não prova que a imagem anterior congelou.
      changed = ms;
      continue;
    }
    if (seq === highest) {
      if (inside) repeats++;
      continue;
    }
    if (inside) {
      distinctFrames++;
      distinctMaxGapMs = Math.max(distinctMaxGapMs, ms-changed);
    }
    highest = seq;
    changed = ms;
  }
  if (!distinctFrames && !repeats) incomplete = true;
  return {distinctFrames, repeats, regressions, unreadable,
    distinctMaxGapMs: incomplete ? null : Math.max(distinctMaxGapMs, end-changed),
    incomplete: incomplete || regressions > 0 || unreadable > 0};
}

// Interseção dos intervalos possíveis de performance.now() - QPC. O
// processamento no emissor não faz parte do atraso de ida e volta.
function clockMapping(bursts, start, end) {
  let low = -Infinity, high = Infinity, before = false, after = false;
  for (const item of list(bursts)) {
    const {t0Ms, t3Ms, recvQpcUs, sendQpcUs} = item ?? {};
    if (![t0Ms, t3Ms].every(Number.isFinite) || ![recvQpcUs, sendQpcUs].every(count) ||
        sendQpcUs < recvQpcUs || t3Ms < t0Ms) return null;
    low = Math.max(low, t0Ms-recvQpcUs/1000);
    high = Math.min(high, t3Ms-sendQpcUs/1000);
    before ||= sendQpcUs <= start;
    after ||= recvQpcUs >= end;
  }
  return before && after && high >= low
    ? {offsetMs: (low+high)/2, uncertaintyMs: (high-low)/2} : null;
}

function unique(rows, key) {
  const index = new Map();
  for (const row of list(rows)) {
    const value = row?.[key];
    if (count(value)) index.set(value, index.has(value) ? null : row);
  }
  return index;
}

// Reconferir os lotes ao consumir o relatório. O intervalo do contexto inclui
// também quanta sem canal. Só amostras de entrada podem conter sinal.
function rendered(receiver) {
  const {fromFrame, untilFrame, inputFrames, spans} = receiver;
  if (![fromFrame, untilFrame, inputFrames].every(count) || !inputFrames ||
      inputFrames > untilFrame-fromFrame || !Array.isArray(spans)) return false;
  let end = fromFrame, signal = 0;
  for (const span of spans) {
    if (!Array.isArray(span) || span.length !== 2 || !span.every(count) ||
        span[0] < end || span[1] <= span[0] || span[1] > untilFrame) return false;
    end = span[1];
    signal += end-span[0];
  }
  return signal <= inputFrames;
}

// Recebe somente dados transitórios de uma página e da fonte correspondente.
// O relatório devolvido não contém eventos, IDs, origens de tempo nem mídia.
async function aggregateEdgeAv(input = {}) {
  const {syncResult, sampleTime, probeClock, sourceReferences} = await import("./keep-fhd-sync.mjs");
  const {audioPlayout, trialSummary} = await import("./keep-fhd-metrics.mjs");
  const source = input.source ?? {}, receiver = input.receiver ?? {};
  // A energia recebida não distingue um piloto capturado de um piloto
  // somado ao PCM depois da captura. Exigir programação e origem concordantes.
  const continuityPilot = input.expectedPilot === "source" && source.continuityPilot === "source"
    ? "source" : null;
  const qpc = list(source.boundariesQpcUs);
  const origin = qpc[0], schedule = [...list(source.markers)].sort((a,b) => a?.id-b?.id);
  const mapping = clockMapping(receiver.clock, origin, qpc[3]);
  let references;
  try {
    references = sourceReferences(source.references[0][0], source.references.map(([a,b]) => b-a+1));
  } catch { /* Sem programação válida a coleta será inconclusiva. */ }
  const planned = continuityPilot === "source" && !!references &&
    JSON.stringify(references) === JSON.stringify(source.references) &&
    JSON.stringify(references) === JSON.stringify(receiver.references) &&
    qpc.length === 4 && [...qpc].every((n,i) => count(n) && (!i || n > qpc[i-1])) &&
    schedule.length === references[2][1]-references[0][0]+1;
  const gapLimitMs = 100, batchMs = 250;
  const clock = probeClock({gapLimitMs}), timings = list(receiver.timings);
  const stampClock = probeClock({gapLimitMs});
  for (const t of timings) clock.sample(t?.ms, t);
  const first = timings[0], last = timings.at(-1);
  if (first) stampClock.sample(first.ms, first);
  const active = receiver.output === "none" && receiver.attached === true && receiver.complete === true &&
    !receiver.failure && receiver.sampleRate === 48000;
  const continuous = timings.length >= 2 && !clock.report.failure && timings.every((t,i) => {
    const prev = timings[i-1];
    return t.ms >= 0 && (!i || (t.ms >= prev.ms && t.ms-prev.ms < batchMs+gapLimitMs &&
      (t.currentTime-prev.currentTime)*1000 < batchMs+gapLimitMs));
  });
  const graph = active && rendered(receiver);
  const pulses = list(receiver.pulses).map(p => {
    const index = Math.round(p?.time*48000);
    const signal = graph && Number.isFinite(p?.time) && p.time > 0 &&
      receiver.spans.some(([from,until]) => from <= index && index < until);
    return {id: p?.id, observedMs: p?.observedMs, frame: signal ? index : null,
      contextTime: p?.stamp?.contextTime, performanceTime: p?.stamp?.performanceTime,
      ms: signal ? sampleTime(p.time, p.stamp, p.observedMs, gapLimitMs) : null};
  });
  const sounds = unique(pulses, "id"), video = unique(receiver.visual, "id");
  const captures = unique(source.captures, "seq"), visualSeq = unique(receiver.visual, "seq");
  const frameStarts = [], audioStarts = [], videoStarts = [];
  let missingStamp = false, audioOrder = true, videoOrder = true, lastFrame, lastStamp, lastImage;
  // Uma única translação por série. Atraso inicial não consome a última
  // referência e nenhuma correção é adicionada à diferença som - desenho.
  for (const m of schedule) {
    const elapsedMs = (m?.atQpcUs-origin)/1000;
    const p = sounds.get(m?.id), v = video.get(m?.id);
    // O índice do piloto no grafo continua disponível mesmo se não for
    // possível convertê-lo no instante de saída de getOutputTimestamp().
    if (count(p?.frame)) {
      if (p.frame <= lastFrame) audioOrder = false;
      lastFrame = p.frame;
      frameStarts.push(p.frame-elapsedMs*48);
      if (!Number.isFinite(p.ms)) missingStamp = true;
    }
    if (Number.isFinite(p?.ms)) {
      if (lastStamp && ["ms", "observedMs", "contextTime", "performanceTime"]
        .some(key => p[key] <= lastStamp[key])) audioOrder = false;
      lastStamp = p;
      stampClock.sample(p.ms, {currentTime: p.frame/48000, state: "running"});
      audioStarts.push(p.ms-elapsedMs);
    }
    if (Number.isFinite(v?.ms)) {
      if (lastImage && (v.ms <= lastImage.ms || v.seq <= lastImage.seq)) videoOrder = false;
      lastImage = v;
      videoStarts.push(v.ms-elapsedMs);
    }
  }
  const frameStart = trialSummary(frameStarts).median;
  const audioStart = trialSummary(audioStarts).median;
  const videoStart = trialSummary(videoStarts).median;
  const frameBoundaries = frameStart === null ? [] : qpc.map(q => Math.round(frameStart+(q-origin)*.048));
  // Quantizar somente a origem das fronteiras (<0,5 µs) para que somar e
  // subtrair 60.000 ms não encurte uma janela por erro de ponto flutuante.
  const wallStart = audioStart ?? videoStart;
  const boundaries = wallStart === null ? [] : qpc.map(q => Math.round(wallStart*1024)/1024+(q-origin)/1000);
  const covered = continuous && frameBoundaries.length === 4 &&
    (audioStart === null || (first.ms <= boundaries[0] && last.ms >= boundaries[3])) &&
    first.currentTime*48000 <= frameBoundaries[0] && last.currentTime*48000 >= frameBoundaries[3] &&
    last.currentTime > first.currentTime && last.ms > first.ms;
  const observed = planned && graph && audioOrder &&
    receiver.fromFrame <= frameBoundaries[0] && receiver.untilFrame >= frameBoundaries[3];
  const audio = audioPlayout({continuityPilot, sampleRate: receiver.sampleRate, boundaries: frameBoundaries,
    spans: receiver.spans, weak: receiver.weak, complete: observed, packetsLost: input.packetsLost,
    concealedSamples: input.concealedSamples});
  // Deriva de relógio não indica quantas amostras faltaram. Conservar
  // falhas comprovadas no grafo sem aprovar uma duração sem cobertura.
  if (!covered && audio.verdict === "aprovado") audio.verdict = "inconclusivo";
  const scheduledIds = new Set(schedule.map(m => m?.id));
  const extra = list(receiver.visual).some(v => !scheduledIds.has(v?.id) &&
    (!Number.isFinite(v?.ms) || (v.ms >= boundaries[0] && v.ms < boundaries[3])));
  const drawings = new Map();
  const markers = schedule.map(m => {
    const id = m?.id, ptsUs = m?.atQpcUs;
    const v = video.get(id), capture = captures.get(v?.seq);
    const marker = {id, ptsUs, at: videoStart+(ptsUs-origin)/1000};
    if (v && count(v.seq) && v.seq <= 0xffffffff && visualSeq.get(v.seq) === v && Number.isFinite(v.ms)) {
      drawings.set(ptsUs, v.ms);
      if (mapping && source.clockValid === true && count(capture?.captureQpcUs) &&
          capture.id === id && capture.captureQpcUs >= ptsUs) {
        const ms = capture.captureQpcUs/1000 + mapping.offsetMs;
        if (ms+mapping.uncertaintyMs <= v.ms) marker.captureMs = ms;
      }
    }
    return marker;
  });
  const sync = syncResult({references, markers, pulses, drawings, boundaries,
    start: boundaries[0], end: boundaries[3], invalid: !observed || extra || !videoOrder,
    captureGaps: source.captureGaps,
    captureClock: mapping && count(source.maxCaptureGapUs) && source.maxCaptureGapUs < 250000
      ? "shared" : undefined});
  if ((!covered || stampClock.report.failure) && sync.verdict === "aprovado") {
    sync.status = "inconclusiva";
    sync.verdict = "inconclusivo";
    sync.reason = "relógio de áudio sem cobertura";
  }
  const failures = ["audio", "track", "sink", "processor", "render", "clock", "flush"];
  const diagnostics = {continuityPilot, output: receiver.output === "none" ? "none" : null,
    failure: !receiver.failure ? null : failures.includes(receiver.failure) ? receiver.failure : "other",
    video: Object.fromEntries(["unreadable", "regressions", "repeats"].map(key =>
      [key, count(receiver.counters?.[key]) ? receiver.counters[key] : null])),
    physicalOutputVerified: false, outputClock: !active || audioStart === null ? "unavailable" : "estimated",
    clocksBracketed: !!mapping, clockUncertaintyMs: mapping?.uncertaintyMs ?? null,
    maxClockSkewMs: clock.report.maxSkewMs, clockFailure: clock.report.failure ?? (covered ? null : "coverage"),
    stampFailure: stampClock.report.failure ?? (missingStamp ? "unavailable" : null),
    maxStampSkewMs: stampClock.report.maxSkewMs,
    captureClockValid: source.clockValid === true,
    maxCaptureGapUs: count(source.maxCaptureGapUs) ? source.maxCaptureGapUs : null,
    audioPlayoutDelayMs: mapping && audioStart !== null ? audioStart-origin/1000-mapping.offsetMs : null,
    inputFrames: count(receiver.inputFrames) ? receiver.inputFrames : null};
  return {audio, sync, diagnostics};
}

module.exports = {installEdgeAv, aggregateEdgeAv, imageWindow};
