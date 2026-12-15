// Bancada silenciosa. node scripts/keep-edge-report.mjs <log> ... > relatorio.json
// readEdgeReport(paths) lê apenas cada arquivo indicado e o seu <log>.json.
// edgeReport([{ log, metadata }]) aceita texto, Buffer ou metadata já decodificada.
// runs segue a ordem de entrada, com índices a partir de 1. Cada fase distingue
// a continuidade desde a mudança da janela estável usada para calcular a cadência.
// "ok" é o resultado do processo. Referência pode terminar com falhas de qualidade.
// Os bytes são a soma de probe-finish por geração. A reserva é um pico amostrado.
// groups referencia runs por índice e avalia os requisitos por espectador.
// Cada fase exige três inícios distintos, com os mesmos parâmetros e SHAs.
// version.manifest é o SHA-256 dos pares nome/hash ordenados por nome.
// probeDecisions conta apenas decisões finais, separadas do custo da sonda.
// O piloto interno de áudio tem veredito agregado por execução. Não comprova
// captura ou sincronismo. B.resumeMs separa falhas
// e observações incompletas da mediana, p95 por posto superior e pior sucesso.
// joinMs mede a entrada. returnMs mede a volta ao leve em B durante light/loss.
// Grupos pilot preservam esses dois tempos como diagnóstico. Somente resumeMs
// exige 60 s contínuos com decodificação e apresentação em ao menos 57 fps.
// Um índice duplicateOf indica nova leitura do mesmo início, fora dos grupos.
import { hostTraffic, hostIssues } from './keep-edge-wire.mjs'
import { continuityVerdict, trialSummary } from './keep-fhd-metrics.mjs'
import { readFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import windows from './keep-edge-windows.cjs'
import net from './keep-edge-net.cjs'
import devices from './keep-edge-device.cjs'

const phases = ['limitedJoin', 'start', 'light', 'auto', 'loss', 'recovered']
const reasons = new Set(['lag', 'stall', 'stop', 'reject', 'fallback', 'other', 'hidden',
  'decoder', 'timeout', 'route', 'capacity', 'queue', 'late', 'budget', 'unsupported'])
const flags = new Set(['peer-A-lost-FHD', 'visible-gap', 'incomplete-coverage', 'cadence',
  'wrong-profile', 'flashed-FHD-on-limited-link', 'missing-player-drops', 'missing-mDNS-or-proof',
  'unconfirmed-late-path', 'test-net-udp-failure', 'inconclusive-network-window',
  'invalid-test-impairment', 'invalid-test-device', 'inconclusive-device-window', 'invalid-loss-count', 'invalid-network-rate', 'invalid-test-pattern', 'audio-pilot',
  ...phases.flatMap(p => ['late-resume-', 'timeout-', 'interrupted-FHD-', 'unexpected-B-state-',
    'no-media-or-proof-'].map(prefix => prefix + p))])
const flag = value => flags.has(value) ? value : 'unknown-failure'
const numeric = value => Number.isFinite(value) && value >= 0 ? value : null
const pick = (obj, keys) => Object.fromEntries(keys.map(k => [k, numeric(obj?.[k])]))
const array = value => Array.isArray(value) ? value : []
const networkKeys = Object.keys(net.scenario({}))

function decode(data) {
  if (Buffer.isBuffer(data)) data = data.toString(data[1] === 0 || data[0] === 0xff ? 'utf16le' : 'utf8')
  return typeof data === 'string' ? data.replace(/^\ufeff/, '') : ''
}
function json(text) {
  try { return JSON.parse(text) } catch { return null }
}

// Do not copy paths, error strings, arbitrary environment variables or raw events.
const numbers = ['KEEP_SAMPLE_MS', 'KEEP_ROUTE_ONLY', ...[
  'COLD', 'NET', 'LOAD', 'GOP', 'STUN', 'PROBE', 'FLIGHT', 'PREPARE', 'WARM_RTP', 'CAPACITY', 'V1',
  'TRACE', 'REFERENCE', 'MIN_JITTER', 'RECOVERY_MS', 'FAULT_DRAIN_MS', 'MAIN_RAMP', 'MAIN_KBPS', 'CONFIGURED_KBPS',
  'LIGHT_KBPS', 'AUDIO_PILOT', 'KBPS', 'OPEN_KBPS', 'RTT_MS', 'JITTER_MS', 'LOSS_EVERY', 'REORDER_EVERY',
  'REORDER_MS', 'UPLOAD_KBPS', 'UPLOAD_MS', 'UPLOAD_PERIOD_MS'
].map(name => 'KEEP_TEST_' + name)]
function digest(files) {
  if (!files || typeof files !== 'object' || Array.isArray(files)) return null
  const pairs = Object.keys(files).sort()
    .filter(k => k.length > 0 && typeof files[k] === 'string' && /^[a-f0-9]{64}$/i.test(files[k]))
    .map(k => [k, files[k].toLowerCase()])
  return pairs.length && pairs.length === Object.keys(files).length ? createHash('sha256').update(JSON.stringify(pairs)).digest('hex') : null
}

function settings(metadata) {
  const meta = typeof metadata === 'string' || Buffer.isBuffer(metadata) ? json(decode(metadata)) : metadata
  const version = { manifest: digest(meta?.sha256) }
  for (const k of ['app', 'player', 'scripts', 'exe']) {
    const value = meta?.[k]
    version[k] = typeof value === 'string' && value.length === (k === 'exe' ? 64 : 40) &&
      /^[a-f0-9]+$/i.test(value) ? value.toLowerCase() : null
  }
  const env = {}
  let invalid = !version.app || !version.player || !version.exe || !version.scripts
  for (const item of array(meta?.params)) {
    const name = item?.Name, value = item?.Value
    if (typeof name !== 'string' || ['KEEP_TEST_EVENTS', 'KEEP_TEST_SCRIPTS'].includes(name)) continue
    if (Object.hasOwn(env, name)) invalid = true
    if ((numbers.includes(name) && typeof value === 'string' && /^\d{1,8}$/.test(value)) ||
        (name === 'KEEP_TEST_DEVICE' && devices.modes.includes(value)) ||
        (name === 'KEEP_TEST_PATTERN' && value === 'text') ||
        (name === 'KEEP_TEST_IMPAIRMENT' && value === 'limited') ||
        (name === 'KEEP_TEST_PHASES' && value === 'pair') ||
        (name === 'KEEP_TEST_MARGIN' && ['control', 'fixed', 'adaptive'].includes(value))) env[name] = value
    else if (name.startsWith('KEEP_')) invalid = true
  }
  const params = Object.fromEntries(Object.keys(env).sort().map(k => [k, env[k]]))
  const start = typeof meta?.start === 'string' ? Date.parse(meta.start) : NaN
  let plan, network
  try {
    plan = windows.phasePlan(params, Number(params.KEEP_SAMPLE_MS))
    if (params.KEEP_TEST_NET === '1') network = net.scenario(params)
  } catch { invalid = true }
  return { version, params, start, plan, network,
    invalid: invalid || !Number.isFinite(start) || !(Number(params.KEEP_SAMPLE_MS) >= 2000) }
}

function viewer(row, i, profile, cold) {
  const c = row.continuity?.[i]
  const result = (cold ? row.limitedJoin : row.results)?.[i]
  const stable = result?.stable
  const continuity = { ...pick(c, ['joinMs', 'firstFrameMs', 'switchMs', 'returnMs', 'maxGapMs',
    'gapsOver150', 'gapsAtLeast250', 'maxUnobservedMs', 'nativeMissed', 'flashFrames', 'switches',
    'switchesPerMinute', 'fallbackCount', 'hiddenMainCount', 'peakPlayableMs', 'visibleMs',
    'staleNative', 'unverifiedNative']),
    presented: pick(c?.presented, ['main', 'light']),
    fallbackReason: c?.fallbackReason == null ? null : reasons.has(c.fallbackReason) ? c.fallbackReason : 'other',
    incomplete: c?.incomplete !== false || c?.nativeMissed !== 0 || numeric(c?.maxGapMs) === null ||
      c?.unverifiedNative !== undefined && c.unverifiedNative !== 0 }
  const window = { ...pick(result, ['height', 'frames', 'presentedFps', 'elapsed', 'proofs', 'dropped', 'lostAudio', 'concealedSamples']),
    ...pick(stable, ['maxGapMs', 'nativeMissed', 'gapsOver150', 'gapsAtLeast250', 'staleNative', 'unverifiedNative']),
    durationMs: numeric(stable?.visibleMs), decodedFps: numeric(result?.fps),
    incomplete: stable?.incomplete !== false || stable?.nativeMissed !== 0 ||
      (stable?.unverifiedNative !== undefined && stable.unverifiedNative !== 0) ||
      [result?.fps, result?.presentedFps, stable?.maxGapMs].some(n => numeric(n) === null) ||
      result?.height !== (profile === 'main' ? 1080 : 540) }
  const direct = typeof result?.pair === 'string' && /^(host|srflx|prflx)\/(host|srflx|prflx)$/.test(result.pair)
  return { profile, continuity, window, direct }
}

// Valores da janela do simulador de B. Não inferir cabeçalhos nem completar
// contadores de execuções antigas com zeros. A soma de desvios tem sinal.
const trafficKeys = ['sentBytes', 'sentPackets', 'sentWireBytes']
const packetKinds = ['audio', 'video', 'data', 'other']
const byKind = ['sent', 'offered', 'forcedLosses', 'queueLosses', 'oversizeLosses', 'held', 'reordered']

function networkStats(w) {
  if (!w) return null
  return {
    ...pick(w, ['elapsedMs', 'admittedKbps', 'sentKbps', 'limitedMs', 'cappedMs', 'cappedPackets',
      ...trafficKeys, 'droppedBytes', 'propagationMs', 'jitterCount', 'jitterAbove', 'jitterBelow',
      'uploadBytes', 'uploadOffers', 'uploadBusyBytes']),
    jitterSumMs: Number.isFinite(w.jitterSumMs) ? w.jitterSumMs : null,
    returnPath: pick(w.returnPath, trafficKeys),
    ...Object.fromEntries(byKind.map(k => [k, pick(w[k], packetKinds)])),
    config: { ...pick(w.config, networkKeys), ...(w.config?.impairment === 'limited' && { impairment: 'limited' }) },
    missing: array(w.missing).filter(k => ['snapshots', 'traffic', 'bandwidth', 'jitter', 'loss', 'reorder', 'upload', 'transport'].includes(k)),
    complete: w.complete === true && (w.missing === undefined || Array.isArray(w.missing) && w.missing.length === 0)
  }
}

// Stored windows contain only the deltas calculated by net.window.
// Check actual traffic and the requested effects again before crediting exposure.
function checkNetworkWindow(w, raw, config, phase, visibleMs) {
  if (!w?.complete) return
  const limited = phase === 'limitedJoin' || phase === 'light'
  const cap = limited ? config.kbps : config.openKbps
  const positive = n => Number.isSafeInteger(n) && n > 0
  const observed = counts => packetKinds.some(k => positive(counts[k]))
  const covered = (ms, active) => ms !== null && Math.abs(ms - (active ? w.elapsedMs : 0)) <= 0.001
  // The browser measures the full visible minute. The proxy is read separately
  // in the same sampling cycle (250 ms); its own cap must span its entire clock.
  if (!(w.elapsedMs > 0) || visibleMs !== null && Math.abs(w.elapsedMs - visibleMs) > 250 ||
      raw.config?.impairment !== config.impairment ||
      Object.entries(config).some(([k, v]) => raw.config?.[k] !== v)) w.missing.push('snapshots')
  if (!positive(w.sentBytes) || !positive(w.sentPackets)) w.missing.push('traffic')
  if (!covered(w.cappedMs, cap) || !covered(w.limitedMs, limited) ||
      (cap ? !positive(w.cappedPackets) : w.cappedPackets !== 0)) w.missing.push('bandwidth')
  if (config.jitterMs && !(positive(w.jitterAbove) && positive(w.jitterBelow))) w.missing.push('jitter')
  if (config.impairment === 'limited') {
    w.missing.push(...net.limitedFaultGaps(config, limited, w))
  } else {
    if (config.lossEvery && !observed(w.forcedLosses)) w.missing.push('loss')
    if (config.reorderEvery && !observed(w.reordered)) w.missing.push('reorder')
  }
  if (config.uploadKbps && cap && !(w.uploadBytes > 0 && (positive(w.uploadOffers) || w.uploadBusyBytes > 0)))
    w.missing.push('upload')
  if (raw.socketErrors || raw.sendErrors || raw.cancelledPackets || raw.returnPath?.cancelledPackets)
    w.missing.push('transport')
  w.complete = !w.missing.length
}

function confirmedLight(previous, phase, plan, deviceWindow) {
  const prior = { start: 'limitedJoin', auto: 'light', recovered: 'loss' }[phase]
  if (!prior || previous?.phase !== prior || previous.inconclusive || !previous.networkWindow?.complete) return false
  const { A, B, failures, playerDrops, deviceWindow: initial } = previous
  if (B.window.incomplete || B.continuity.incomplete || !(B.window.durationMs >= plan.durationMs(prior))) return false
  if (failures.includes('timeout-' + prior) || failures.includes('unexpected-B-state-' + prior) ||
      (failures.includes('wrong-profile') && A.window.height === 1080)) return false
  if (prior === 'loss' && (failures.includes('missing-player-drops') ||
      !Number.isSafeInteger(playerDrops) || playerDrops <= 0)) return false
  return !deviceWindow || (initial?.complete === true && deviceWindow.complete &&
    deviceWindow.atMs - initial.atMs >= Math.max(B.window.durationMs, B.window.elapsed ?? 0))
}

// A janela visível inclui a transição e a medição estável. A espera até
// o primeiro desenho sustentado só é medida nas fases de retomada.
function checkCoverage(viewer, recoveryMs) {
  const { continuity, window } = viewer
  const required = Math.max(window.durationMs ?? 0, recoveryMs ?? 0)
  if (!(continuity.visibleMs > 0) || !Number.isFinite(required) ||
      required - continuity.visibleMs > required * Number.EPSILON) continuity.incomplete = true
}

function summarize(row, { plan, network }, previous) {
  const phase = row.phase, cold = phase === 'limitedJoin'
  const light = cold || phase === 'light' || phase === 'loss'
  const released = row.released === true || ['auto', 'recovered'].includes(phase) ||
    (phase === 'start' && plan?.phases.includes('limitedJoin'))
  const A = viewer(row, 0, 'main', cold)
  const B = viewer(row, 1, light ? 'light' : 'main', cold)
  if (released) B.recovery = { ...pick(row.recovery, ['resumeMs', 'sustainedMs']),
    complete: row.recovery?.complete === true &&
      (row.recovery.resumeMs === null || numeric(row.recovery.resumeMs) !== null) }
  const { resumeMs, sustainedMs } = B.recovery ?? {}
  const recoveryMs = Number.isFinite(resumeMs) && Number.isFinite(sustainedMs) ? resumeMs + sustainedMs : null
  // A e B são consultados em paralelo. A precisa cobrir a retomada,
  // sem exigir o tempo extra até a coleta de B.
  checkCoverage(A, released ? recoveryMs ?? B.continuity.visibleMs : null)
  checkCoverage(B, recoveryMs)
  const w = row.networkWindow
  const networkWindow = networkStats(w)
  if (network) checkNetworkWindow(networkWindow, w, network, phase, B.window.durationMs)
  const duration = plan?.durationMs(phase), pilot = !(duration >= 60000)
  const failures = array(row.failures).map(flag)
  const deviceWindow = plan?.device && devices.deviceWindow(plan.device, phase, row.deviceWindow)
  if (deviceWindow) {
    const unproven = failures.includes('inconclusive-device-window')
    deviceWindow.complete &&= row.deviceWindow?.complete === true && !unproven
    if (!deviceWindow.complete && !unproven) failures.push('inconclusive-device-window')
  }
  // Crediting a return requires the preceding light window in this trial.
  // Keep A's failures and B's new stable cadence independent of that proof.
  if (network && released) B.recovery.exposureConfirmed = confirmedLight(previous, phase, plan, deviceWindow)
  for (const v of [A, B]) if (!(v.window.durationMs >= duration)) v.window.incomplete = true
  const partial = [A, B].some(v => v.continuity.incomplete || v.window.incomplete) ||
    B.recovery?.exposureConfirmed === false || (released && !pilot && !B.recovery.complete)
  // Older pilots had no network window. Their measured entry/fallback
  // times remain diagnostic even though the run cannot qualify.
  const legacyPilot = Boolean(pilot && network && !w)
  const badNetwork = failures.some(f => ['inconclusive-network-window', 'invalid-loss-count',
    'invalid-network-rate', 'test-net-udp-failure'].includes(f))
  const inconclusive = row.incomplete === true || row.inconclusive === true || badNetwork ||
    failures.includes('inconclusive-device-window') || failures.includes('unknown-failure') ||
    (!partial && failures.includes('incomplete-coverage')) ||
    Boolean(network && !legacyPilot && !networkWindow?.complete)
  return { phase, pilot, released, reference: row.reference === true, incomplete: legacyPilot || partial || inconclusive, inconclusive,
    failures, ...pick(row, ['transitionMs', 'peakReservedKbps', 'lost', 'playerDrops']),
    hostWire: hostTraffic(row.hostWire), phaseWire: hostTraffic(row.phaseWire),
    wireIssues: { hostWire: hostIssues(row.hostWire), phaseWire: hostIssues(row.phaseWire) },
    losses: pick(row.losses, packetKinds), networkWindow, ...(deviceWindow && { deviceWindow }), A, B }
}

// The in-memory pilot covers the run, including transitions. Keep it
// separate from the three-window capture and marker measurements.
function pilotFor(blocks, role, reports) {
  const pair = blocks[0]
  const unknown = { internalOnly: true, physicalOutputVerified: false, verdict: 'inconclusivo' }
  if (blocks.length !== 1 || !Array.isArray(pair) || pair.length !== 2 ||
      ['A', 'B'].some(key => pair.filter(r => r?.role === key).length !== 1)) return unknown
  const p = pair.find(r => r.role === role)
  if (p.internalOnly !== true || p.physicalOutputVerified !== false ||
      p.continuityPilot !== 'internal-opus') return unknown
  const count = n => Number.isSafeInteger(n) && n >= 0
  const { playedSamples: played, gapSamples: gaps, maxGapSamples: peak } = p
  const valid = p.sampleRate === 48000 && [played, gaps, peak, p.gaps].every(count) &&
    Number.isSafeInteger(played + gaps) && p.observedMs === (played + gaps) / 48 &&
    p.maxGapMs === 1000 * peak / 48000 && (p.gaps === 0 ? !peak && !gaps :
      peak > 0 && peak + p.gaps - 1 <= gaps && gaps <= p.gaps * peak)
  // O contador começa na primeira linha de base e termina na última
  // leitura. As fases seguintes já incluem a espera durante cada troca.
  const spans = reports.map((r, i) => i ? r[role].continuity.visibleMs : r[role].window.durationMs)
  const minimum = spans.reduce((sum, ms) => sum + ms, 0)
  const complete = valid && p.complete === true && p.uncertainAudio === false &&
    Number.isFinite(p.counterWindowMs) && p.counterWindowMs > 0 && p.observedMs >= p.counterWindowMs &&
    Number.isFinite(minimum) && minimum > 0 && spans.every(ms => ms > 0) &&
    minimum - p.counterWindowMs <= spans.length * minimum * Number.EPSILON &&
    p.audioPackets > 0 && count(p.audioPackets) && Number.isSafeInteger(p.packetsLost) &&
    count(p.concealedSamples) && played > 0
  const verdict = p.verdict === 'reprovado' || (valid && peak >= 4800) ? 'reprovado'
    : complete && p.verdict === 'aprovado' ? 'aprovado' : 'inconclusivo'
  const timing = Object.fromEntries(['firstSignalMs', 'firstVisibleMs', 'audioStartDelayMs',
    'audioStartMinMs', 'audioStartMaxMs'].map(k => [k, Number.isFinite(p[k]) ? p[k] : null]))
  const { audioStartMinMs: lo, audioStartMaxMs: hi, audioStartDelayMs: when } = timing
  const bounded = [lo, hi, when, timing.firstVisibleMs, timing.firstSignalMs].every(Number.isFinite) &&
    lo <= when && when <= hi
  const startupVerdict = p.startupVerdict === null ? null
    : bounded && p.startupVerdict === 'aprovado' && hi <= 100 ? 'aprovado'
    : bounded && lo > 100 ? 'reprovado' : 'inconclusivo'
  const reason = ['audio', 'track', 'sink', 'processor', 'render', 'clock', 'flush', 'coverage',
    'receiver', 'gap', 'interrupted', 'counters', 'uncertain'].includes(p.reason) ? p.reason : null
  return { ...unknown, ...timing, startupVerdict, ...pick(p, ['playedSamples', 'maxGapSamples', 'gapSamples', 'gaps',
    'maxGapMs', 'observedMs', 'sampleRate', 'concealedSamples', 'audioPackets',
    'counterWindowMs', 'preRollMs', 'firstSignalFrameMs']),
    packetsLost: Number.isSafeInteger(p.packetsLost) ? p.packetsLost : null, complete, verdict, reason }
}

function parse({ log, metadata }, index) {
  const config = settings(metadata)
  const { version, params, network, invalid, plan, start } = config
  const failures = new Set(), reports = [], probeBytes = {}, probeDecisions = {}
  const pilotBlocks = [], probeUnsentBytes = {}
  let peakReservedKbps = null, test = 'unknown'
  if (invalid) failures.add('invalid-metadata')
  if (!version.manifest) failures.add('missing-manifest')
  for (const line of decode(log).split(/\r?\n/)) {
    if (/^test result: ok\. 1 passed; 0 failed\b/.test(line)) test = 'ok'
    if (/^test result: FAILED\b/.test(line)) test = 'failed'
    const route = line.startsWith('EDGE-ROUTE ')
    if (!route && !line.startsWith('EDGE ')) continue
    const row = json(line.slice(route ? 11 : 5))
    if (!row || typeof row !== 'object') { failures.add('malformed-record'); continue }
    if (route) {
      if (row.side !== 'host') continue
      const { generation, queueBytes } = row
      if (row.event === 'probe-decision' && Number.isSafeInteger(generation) && generation >= 0 &&
          typeof row.outcome === 'string') {
        const match = /^(Confirmed|Unknown|Limited|Revoked) covers=(?:true|false) elapsed=\d+$/.exec(row.outcome)
        if (match) {
          const counts = probeDecisions[generation] ??= {}
          counts[match[1]] = (counts[match[1]] ?? 0) + 1
        }
      } else if (['probe-finish', 'probe-unsent'].includes(row.event)) {
        const totals = row.event === 'probe-unsent' ? probeUnsentBytes : probeBytes
        if ([generation, queueBytes].every(n => Number.isSafeInteger(n) && n >= 0))
          totals[generation] = (totals[generation] ?? 0) + queueBytes
        else failures.add('invalid-probe')
      }
      continue
    }
    if (numeric(row.peakReservedKbps) !== null) peakReservedKbps = Math.max(peakReservedKbps ?? 0, row.peakReservedKbps)
    if ('failure' in row) {
      failures.add('bench-error')
      failures.add(flag(row.failure))
    }
    if ('audioPilot' in row && !row.boot) pilotBlocks.push(row.audioPilot)
    if ('status' in row || !('phase' in row)) continue
    if (!phases.includes(row.phase)) { failures.add('invalid-phase'); continue }
    if ('deviceWindow' in row && !plan?.device) failures.add('invalid-metadata')
    if ('networkWindow' in row && !network) failures.add('invalid-metadata')
    const report = summarize(row, config, reports.at(-1))
    reports.push(report)
    for (const reason of report.failures) failures.add(reason)
  }
  const missing = plan?.phases.join() !== reports.map(r => r.phase).join()
  if (missing) failures.add('incomplete-sequence')
  for (const phase of plan?.phases ?? []) {
    if (!reports.some(r => r.phase === phase)) reports.push(summarize({ phase, incomplete: true }, config))
  }
  const broken = failures.has('invalid-metadata') || !version.manifest || missing || test !== 'ok' ||
    ['invalid-phase', 'malformed-record', 'bench-error', 'invalid-probe'].some(k => failures.has(k))
  if (broken) for (const report of reports) report.inconclusive = true
  let audioPilot
  if (params.KEEP_TEST_AUDIO_PILOT === '1') {
    audioPilot = { A: pilotFor(pilotBlocks, 'A', reports), B: pilotFor(pilotBlocks, 'B', reports) }
    for (const pilot of Object.values(audioPilot)) {
      if (pilot.verdict === 'reprovado') failures.add('audio-pilot')
      if (pilot.verdict === 'inconclusivo') failures.add('inconclusive-audio-pilot')
    }
  }
  const incomplete = broken || reports.some(r => r.incomplete) || failures.has('inconclusive-audio-pilot')
  return { start, run: { index, version, params, network, test, incomplete, failures: [...failures],
    peakReservedKbps, probeBytes, probeUnsentBytes, probeDecisions, ...(audioPilot && { audioPilot }), phases: reports } }
}

const worst = states => states.includes('reprovado') ? 'reprovado' :
  states.every(s => s === 'aprovado') ? 'aprovado' : 'inconclusivo'

function distribution(trials) {
  const inconclusive = trials.filter(t => t === undefined).length
  return { ...trialSummary(trials.filter(t => t !== undefined)), inconclusive }
}

function assess(entries, role) {
  // Use every attempt. A fourth (or later) observation is assessed with
  // the preceding two. A duplicate start can never fill a missing slot.
  const stable = entries.map(({ report }) => {
    const w = report[role].window
    return { ...w, incomplete: w.incomplete || report.inconclusive || report.pilot }
  })
  const assessments = entries.map(({ run, report }, i) => {
    const { phase, released, A, B } = report
    const { profile, continuity: c, recovery } = report[role]
    const offset = Math.max(0, i - 2)
    const direct = A.direct && B.direct
    const { requirements } = continuityVerdict({
      version: run.version.app, scenario: phase, role, profile, ...c,
      windows: stable.slice(offset, offset + 3),
      reservedKbps: run.peakReservedKbps, relayKbps: direct ? 0 : null, vpsKbps: direct ? 0 : null,
      ...(role === 'B' && released && { released, recovery })
    })
    if (role !== 'B' || !['limitedJoin', 'light'].includes(phase)) delete requirements.flash
    if (role === 'A' && report.failures.includes('peer-A-lost-FHD')) requirements.continuity = 'reprovado'
    if (requirements.flash === 'aprovado' && c.incomplete) requirements.flash = 'inconclusivo'
    if (role === 'B' && report.failures.includes('flashed-FHD-on-limited-link')) requirements.flash = 'reprovado'
    if (role === 'B' && report.failures.includes('wrong-profile')) requirements.cadence = 'reprovado'
    if (role === 'B' && released) {
      // Only this trial's stable window qualifies its return. An explicit
      // failure takes precedence over missing evidence in another field.
      const w = stable[i]
      const slow = w.durationMs >= 60000 && [w.decodedFps, w.presentedFps].some(n => n !== null && n < 57)
      if (report.failures.includes('wrong-profile') || report.failures.includes('late-resume-' + phase) ||
          slow || w.maxGapMs >= 250) {
        requirements.recovery = 'reprovado'
      } else if (requirements.recovery === 'aprovado' &&
          (recovery.exposureConfirmed === false || w.incomplete || c.incomplete || !(w.durationMs >= 60000))) {
        requirements.recovery = 'inconclusivo'
      }
    }
    return requirements
  })
  const requirements = {}
  const covered = stable.length >= 3 && stable.every(w => !w.incomplete && w.durationMs >= 60000)
  for (const key of new Set(assessments.flatMap(Object.keys))) {
    const state = worst(assessments.map(a => a[key]))
    requirements[key] = state === 'aprovado' && !covered ? 'inconclusivo' : state
  }
  const result = { profile: entries[0].report[role].profile, requirements, verdict: worst(Object.values(requirements)) }
  const { phase } = entries[0].report
  const first = entries[0].run.phases[0].phase === phase
  function timings(field) {
    return distribution(entries.map(({ report }, i) => {
      const { continuity, recovery } = report[role]
      const state = assessments[i].recovery
      if (field === 'resumeMs') {
        if (state === 'reprovado') return null
        return state === 'aprovado' ? recovery.resumeMs : undefined
      }
      if (continuity[field] === null && report.failures.includes('timeout-' + phase)) return null
      if (report.inconclusive || continuity.incomplete) return undefined
      return continuity[field] ?? undefined
    }))
  }
  if (first) result.joinMs = timings('joinMs')
  if (role === 'B' && ['light', 'loss'].includes(phase)) result.returnMs = timings('returnMs')
  if (requirements.recovery) result.resumeMs = timings('resumeMs')
  return result
}

export function edgeReport(inputs) {
  const runs = [], byPhase = new Map(), seen = new Map()
  for (const input of inputs) {
    const { run, start } = parse(input, runs.length + 1)
    runs.push(run)
    if (run.failures.includes('invalid-metadata')) continue
    if (seen.has(start)) { run.duplicateOf = seen.get(start); continue }
    seen.set(start, run.index)
    const included = new Set()
    for (const report of run.phases) {
      if (included.has(report.phase)) continue
      included.add(report.phase)
      const key = JSON.stringify([run.version, run.params, report.phase, run.version.manifest ? null : run.index])
      if (!byPhase.has(key)) byPhase.set(key, [])
      byPhase.get(key).push({ run, report })
    }
  }
  const groups = Array.from(byPhase.values(), entries => ({
    phase: entries[0].report.phase, pilot: entries[0].report.pilot, runs: entries.map(e => e.run.index),
    A: assess(entries, 'A'), B: assess(entries, 'B')
  }))
  return { runs, groups }
}

function read(path) {
  try { return readFileSync(path) } catch { return null }
}
function* files(paths) {
  for (const path of paths) yield { log: read(path), metadata: read(path + '.json') }
}
export function readEdgeReport(paths) {
  return edgeReport(files(paths))
}

if (import.meta.main) {
  const paths = process.argv.slice(2)
  if (paths.length) console.log(JSON.stringify(readEdgeReport(paths), null, 2))
  else { console.error('Uso: node scripts/keep-edge-report.mjs <log> ...'); process.exitCode = 2 }
}
