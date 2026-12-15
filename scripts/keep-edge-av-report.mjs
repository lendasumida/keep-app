// node scripts/keep-edge-av-report.mjs <ensaio.av.json>
// Entrada local com o objeto EDGE-AV emitido por edge_av_two_viewers.
// inputSha256 identifica o JSON lido. Os commits do app e do player ficam
// no registro da execução. O áudio avaliado termina no grafo silencioso do Edge.
// Os campos de captura e sincronismo estão em ms, salvo indicação explícita.
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { continuityVerdict } from './keep-fhd-metrics.mjs'
import { hostTraffic } from './keep-edge-wire.mjs'

const count = n => Number.isSafeInteger(n) && n >= 0
const positive = n => Number.isFinite(n) && n > 0
const numbers = (obj, names) => Object.fromEntries(names.split(' ').map(key =>
  [key, Number.isFinite(obj?.[key]) ? obj[key] : null]))
const three = rows => Array.isArray(rows) && rows.length === 3 ? rows : []
const offsets = 'expected pairs p95Ms maxMs driftMs amplitudeMs firstMs lastMs minOffsetMs maxOffsetMs'
const cadence = 'durationMs decodedFps presentedFps distinctFps transportFps distinctFrames repeats'
const gaps = 'maxGapMs transportMaxGapMs distinctMaxGapMs'
const networkRates = 'admittedKbps sentKbps sentWireKbps offeredKbps offeredWireKbps'

function origin(s, limited) {
  const metrics = numbers(s, 'width height fps audioRate channels markers captures pilotHz pilotDurationMs ' +
    'captureGaps maxCaptureGapUs uncertainHeaders pendingHeaders mainFrames lightFrames expiredAudio failedAudio')
  const complete = Object.values(metrics).every(count) && s.hardware === true && s.clockValid === true &&
    s.width === 1920 && s.height === 1080 && s.fps === 60 && s.mainFrames > 0 &&
    Array.isArray(s.light) && s.light.length === 3 && s.light[0] === 960 && s.light[1] === 540 && s.light[2] === 30 &&
    (!limited || s.lightFrames > 0) && s.audioRate === 48000 && s.channels === 2 &&
    s.continuityPilot === 'source' && s.pilotHz === 375 && s.pilotDurationMs === 180000 &&
    s.markers === 180 && s.captures >= s.markers && s.captureGaps === 0 && s.maxCaptureGapUs < 250000
  return { ...metrics, complete, hardware: s?.hardware === true, clockValid: s?.clockValid === true }
}

function viewer(row, role, scenario, source, reservedKbps) {
  const limited = scenario === 'limitedJoin' && role === 'B'
  const profile = limited ? 'light' : 'main'
  if (!scenario || row?.role !== role || row.profile !== profile)
    return { verdict: 'inconclusivo', profile: null, requirements: {} }

  const { audio, sync, diagnostics: d } = row
  const windows = three(row.windows).map(w => ({ ...w, incomplete: w?.incomplete !== false ||
    w.opposite !== 0 || w.nativeMissed !== 0 || !count(w.proofs) || !w.proofs || !count(w.audioPackets) || !w.audioPackets }))
  // O mesmo encoder pode atender A e B. Comparar cada receptor com o
  // total produzido pelo seu perfil, sem somar as cópias do mesmo quadro.
  const produced = limited ? source.lightFrames : source.mainFrames
  if (!count(produced) || !windows.every(w => count(w.distinctFrames)) ||
      windows.reduce((total, w) => total + w.distinctFrames, 0) > produced) {
    for (const w of windows) w.incomplete = true
  }
  const scheduled = d?.expectedSourcePulses === 180 && d.sourcePulseMs === 72
  const planned = sync?.expected === 180 && three(sync.windows).every(w => w?.expected === 60)
  const captureClockValid = d?.captureClockValid === true && source.clockValid && source.captureGaps === 0 &&
    source.markers === 180 && source.captures >= source.markers && d.maxCaptureGapUs === source.maxCaptureGapUs
  const complete = count(row.switches) && count(row.hiddenMainCount) && count(row.fallbackCount) &&
    Number.isFinite(row.firstFrameMs) && row.firstFrameMs >= 0 && row.incomplete === false &&
    row.maxGapMs === Math.max(row.transportMaxGapMs, row.distinctMaxGapMs)
  // local_host(false) cria só conexões locais sem TURN ou publicação na VPS.
  // A reserva é amostrada. As taxas UDP independentes não entram nesse teto.
  const { verdict, requirements } = continuityVerdict({
    version: 'EDGE-AV', scenario, profile, role, windows, incomplete: !complete,
    ...numbers(row, gaps + ' fallbackCount hiddenMainCount switches'),
    ...(limited && { flashFrames: row.flashFrames }),
    reservedKbps, relayKbps: 0, vpsKbps: 0,
    audio: audio?.sampleRate === 48000 || audio?.verdict === 'reprovado' ? audio : null,
    sync: planned || sync?.verdict === 'reprovado' ? sync : null,
    diagnostics: scheduled ? { ...d, captureClockValid } : null,
  })
  return {
    verdict, requirements, profile,
    ...numbers(row, gaps + ' firstFrameMs switches switchesPerMinute fallbackCount hiddenMainCount peakPlayableMs' +
      (limited ? ' flashFrames' : '')),
    windows: windows.map(w => ({ ...numbers(w, cadence + ' ' + gaps +
      ' unreadable regressions nativeMissed opposite proofs audioPackets packetsLost concealedSamples'), incomplete: w.incomplete })),
    audio: numbers(audio, 'sampleRate playedSamples gaps gapSamples maxGapMs packetsLost concealedSamples'),
    sync: { ...numbers(sync, offsets + ' missingAudio missingVideo absent duplicates untimed unseen outside audioOutside unmatched irregular'),
      windows: three(sync?.windows).map(w => numbers(w, offsets + ' durationMs')) },
    capture: numbers(sync?.capture, 'count failed median p95 max'),
    diagnostics: { ...numbers(d, 'clockUncertaintyMs maxClockSkewMs maxStampSkewMs audioPlayoutDelayMs inputFrames'),
      estimatedClock: d?.outputClock === 'estimated', silentSink: d?.output === 'none', sourceProgrammed: scheduled,
      clocksBracketed: d?.clocksBracketed === true, captureClockValid },
  }
}

export function edgeAvReport(data) {
  const scenario = ['limitedJoin', 'start'].includes(data?.scenario) ? data.scenario : null
  const limited = scenario === 'limitedJoin'
  const source = origin(data?.source, limited)
  const network = limited ? numbers(data.network, 'rttMs limitedKbps dropped ' + networkRates) : null
  const validLink = limited ? network.rttMs === 0 && network.limitedKbps === 3500 &&
    count(network.dropped) && network.admittedKbps <= 3600 && networkRates.split(' ').every(k => positive(network[k])) :
    data?.network === undefined
  const hostWire = hostTraffic(data?.hostWire)
  const peak = data?.sampledPeakReservedKbps
  const sampledPeakReservedKbps = count(peak) && peak > 0 ? peak : null
  const rows = Array.isArray(data?.results) && data.results.length === 2 ? data.results : []
  const A = viewer(rows[0], 'A', scenario, source, sampledPeakReservedKbps)
  const B = viewer(rows[1], 'B', scenario, source, sampledPeakReservedKbps)
  const failed = [A, B].some(v => v.verdict === 'reprovado')
  // O Host abre e fecha os contadores no primeiro health após cada fronteira.
  // Um ciclo de 200 ms limita a diferença de duração. A taxa usa o tempo observado.
  const wireCovered = !!hostWire && Math.abs(hostWire.elapsedMs - 180000) <= 200
  const complete = source.complete && validLink && wireCovered && [A, B].every(v => v.verdict === 'aprovado')
  return { scenario, verdict: failed ? 'reprovado' : complete ? 'aprovado' : 'inconclusivo',
    physicalOutputVerified: false, source, network, hostWire, wireCovered, sampledPeakReservedKbps, A, B }
}

export function readEdgeAv(args, read = readFileSync) {
  if (args.length !== 1 || !args[0] || args[0] === '-') throw Error('invalid-av-input')
  const bytes = read(args[0])
  const data = JSON.parse(bytes.toString('utf8').replace(/^\uFEFF/, ''))
  return { inputSha256: createHash('sha256').update(bytes).digest('hex'), ...edgeAvReport(data) }
}

if (import.meta.main) {
  try {
    process.stdout.write(JSON.stringify(readEdgeAv(process.argv.slice(2))) + '\n')
  } catch {
    process.exitCode = 1
    process.stdout.write('{"error":"invalid-av-input"}\n')
  }
}
