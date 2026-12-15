import test from 'node:test'
import assert from 'node:assert/strict'
import { edgeAvReport, readEdgeAv } from './keep-edge-av-report.mjs'
import { audioPlayout } from './keep-fhd-metrics.mjs'
import { sourceReferences, syncResult } from './keep-fhd-sync.mjs'

// Mesmas três janelas e relógio de saída estimado de keep-edge-av.test.mjs.
// Só intervalos em memória, com 40 ms de som após a imagem e 485 ms de captura a desenho.
function trial(limited = true) {
  const markers = [], pulses = [], drawings = new Map()
  for (let id = 1; id <= 180; id++) {
    const at = id * 1000 - 500, ptsUs = at * 1000
    markers.push({ id, at, ptsUs, captureMs: at - 485 })
    pulses.push({ id, ms: at + 40 })
    drawings.set(ptsUs, at)
  }
  const { reason, ...sync } = syncResult({ markers, drawings, pulses, start: 0, end: 180000,
    boundaries: [0, 60000, 120000, 180000], references: sourceReferences(1), captureGaps: 0, captureClock: 'shared' })
  function view(role, light) {
    const fps = light ? 30 : 60
    return { role, profile: light ? 'light' : 'main', firstFrameMs: 800, fallbackCount: 0,
      hiddenMainCount: 0, switches: light ? 0 : 1, ...(light && { flashFrames: 0 }), incomplete: false,
      maxGapMs: 90, transportMaxGapMs: 80, distinctMaxGapMs: 90, sync: structuredClone(sync),
      windows: Array.from({length: 3}, () => ({ durationMs: 60000, incomplete: false, nativeMissed: 0,
        audioPackets: 3000, proofs: 120, opposite: 0, packetsLost: 0, concealedSamples: 0,
        decodedFps: fps, presentedFps: fps, transportFps: fps, distinctFps: fps, distinctFrames: 60 * fps,
        repeats: 0, regressions: 0, unreadable: 0, maxGapMs: 45, transportMaxGapMs: 40, distinctMaxGapMs: 45 })),
      audio: audioPlayout({ continuityPilot: 'source', sampleRate: 48000, complete: true, packetsLost: 0,
        concealedSamples: 0, boundaries: [0, 2880000, 5760000, 8640000], spans: [[0, 8640000]] }),
      diagnostics: { continuityPilot: 'source', output: 'none', physicalOutputVerified: false, outputClock: 'estimated',
        failure: null, clockFailure: null, stampFailure: null, inputFrames: 8640000, clocksBracketed: true,
        maxClockSkewMs: 4, maxStampSkewMs: 5, clockUncertaintyMs: 1, audioPlayoutDelayMs: 540,
        captureClockValid: true, maxCaptureGapUs: 22000, expectedSourcePulses: 180, sourcePulseMs: 72 } }
  }
  const source = { hardware: true, width: 1920, height: 1080, fps: 60, light: [960,540,30], audioRate: 48000,
    channels: 2, markers: 180, captures: 450, continuityPilot: 'source', pilotHz: 375, pilotDurationMs: 180000,
    clockValid: true, captureGaps: 0, maxCaptureGapUs: 22000, uncertainHeaders: 1, pendingHeaders: 2,
    mainFrames: 11600, lightFrames: 5800, expiredAudio: 0, failedAudio: 0 }
  const before = { sentPackets: 0, receivedPackets: 0, sentBytes: 0, receivedBytes: 0, sentWireBytes: 0,
    receivedWireBytes: 0, unsupported: 0, sendErrors: 0 }
  return { scenario: limited ? 'limitedJoin' : 'start', sampledPeakReservedKbps: 42000, source,
    results: [view('A', false), view('B', limited)],
    hostWire: { before, elapsedUs: 180000000, after: { ...before, sentPackets: 360000, sentBytes: 360000000,
      sentWireBytes: 370080000, receivedPackets: 18000, receivedBytes: 1800000, receivedWireBytes: 2304000 }},
    ...(limited && { network: { rttMs: 0, limitedKbps: 3500, admittedKbps: 2200, sentKbps: 2190,
      sentWireKbps: 2250, offeredKbps: 2400, offeredWireKbps: 2470, dropped: 321 } }) }
}

test('os perfis dependem do cenário e a captura usa marcadores completos, sem saída física', () => {
  for (const limited of [false, true]) {
    const r = edgeAvReport(trial(limited))
    assert.equal(r.verdict, 'aprovado')
    assert.equal(r.A.profile, 'main')
    assert.equal(r.B.profile, limited ? 'light' : 'main')
    assert.equal(r.B.requirements.flash, limited ? 'aprovado' : undefined)
    assert.equal(r.B.windows[2].distinctFps, limited ? 30 : 60)
    assert.equal(r.B.sync.pairs, 180)
    assert.equal(r.B.sync.windows[1].p95Ms, 40)
    assert.equal(r.A.capture.p95, 485)
    assert.equal(r.A.audio.playedSamples, 8640000)
    assert.equal(r.physicalOutputVerified, false)
    assert.equal(r.source.pendingHeaders, 2)
    assert.equal(r.hostWire.sentWireKbps, 16448)
  }
})

test('uma violação visível ou de reserva continua reprovada com sinal de aprovação anterior', () => {
  for (const [field, change] of [
    ['cadence', b => { b.windows[0].decodedFps = 28.49 }],
    ['continuity', b => { b.distinctMaxGapMs = b.maxGapMs = 250 }],
    ['flash', b => { b.flashFrames = 1 }],
    ['audio', b => { b.audio.maxGapSamples = 4800 }],
    ['sync', b => { b.sync.p95Ms = 101 }],
  ]) {
    const data = trial()
    change(data.results[1])
    const r = edgeAvReport(data)
    assert.equal(r.B.requirements[field], 'reprovado', field)
    assert.equal(r.A.verdict, 'aprovado')
    assert.equal(r.verdict, 'reprovado')
  }
  const d = trial()
  d.sampledPeakReservedKbps = 50001
  assert.equal(edgeAvReport(d).A.requirements.budget, 'reprovado')
})

test('não aprova execução sem origem, rede, duração ou vínculo de perfil', () => {
  for (const change of [
    d => { d.scenario = 'outro' }, d => { d.scenario = 'start' }, d => { delete d.source },
    d => { d.source.mainFrames = 1 }, d => { d.source.lightFrames = 1 },
    d => { d.source.clockValid = false }, d => { d.source.markers-- }, d => { d.source.continuityPilot = 'other' },
    d => { d.network.limitedKbps = 0 }, d => { delete d.network }, d => { d.hostWire.after.unsupported++ },
    d => { delete d.sampledPeakReservedKbps }, d => { d.results.pop() }, d => { d.results.reverse() },
    d => { d.results[1].profile = 'main' }, d => { d.results[0].windows.pop() },
    d => { d.results[0].windows[1].durationMs-- }, d => { d.results[1].windows[2].proofs = 0 },
    d => { d.results[1].windows[2].opposite++ }, d => { d.results[1].windows[1] = null },
    d => { delete d.results[1].diagnostics }, d => { d.results[1].diagnostics.physicalOutputVerified = true },
    d => { d.results[1].sync.capture.count-- }, d => { d.results[0].sync.pairs-- },
    d => { delete d.results[0].audio.windows }, d => { delete d.results[0].firstFrameMs },
    d => { d.results[1].diagnostics.sourcePulseMs = 1 },
  ]) {
    const d = trial()
    change(d)
    assert.equal(edgeAvReport(d).verdict, 'inconclusivo', String(change))
  }
})

test('reconfere a origem dos dados sem mascarar falhas dos receptores', () => {
  const d = trial()
  d.source.clockValid = false
  d.results[1].audio = { verdict: 'reprovado' }
  const r = edgeAvReport(d)
  assert.equal(r.A.requirements.capture, 'inconclusivo')
  assert.equal(r.A.requirements.audio, 'aprovado')
  assert.equal(r.B.requirements.audio, 'reprovado')
  assert.equal(r.verdict, 'reprovado')
  const mixed = trial()
  mixed.source.maxCaptureGapUs++
  assert.equal(edgeAvReport(mixed).B.requirements.capture, 'inconclusivo')
})

test('um bloco de um segundo de UDP não comprova os três minutos de tráfego', () => {
  const d = trial()
  d.hostWire.elapsedUs = 1000000
  const short = edgeAvReport(d)
  assert.equal(short.verdict, 'inconclusivo')
  assert.equal(short.A.verdict, 'aprovado')
  assert.equal(short.hostWire.elapsedMs, 1000)
  d.hostWire.elapsedUs = 179850000
  assert.equal(edgeAvReport(d).verdict, 'aprovado')
})

test('a leitura aceita apenas um arquivo e remove identificadores, campos livres e métricas textuais', () => {
  const d = trial(), secret = 'secret-identifier'
  d.source.free = d.network.debug = d.results[0].windows[2].proofs = d.results[0].sync.capture.median = secret
  d.results[1].diagnostics.outputClock = secret
  const bytes = Buffer.from(JSON.stringify(d))
  const r = readEdgeAv(['captura.av.json'], () => bytes)
  assert.match(r.inputSha256, /^[a-f0-9]{64}$/)
  assert.doesNotMatch(JSON.stringify(r), /secret-identifier/)
  assert.equal(r.verdict, 'inconclusivo')
  for (const args of [[], ['a.json','b.json']]) assert.throws(() => readEdgeAv(args, () => bytes))
  assert.throws(() => readEdgeAv(['captura.av.json'], () => Buffer.from('{')))
})
