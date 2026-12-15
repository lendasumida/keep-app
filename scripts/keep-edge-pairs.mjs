// node scripts/keep-edge-pairs.mjs <pasta> <prefixo>
// Um par por índice e RTT. O delta é experimental menos referência, sempre
// entre as duas execuções do mesmo trecho. Só retornos válidos entram nos
// tempos. As demais distribuições descrevem também medidas que reprovaram.
// complete indica cobertura e alternância, sem julgar áudio ou sincronismo.
// Cada braço conserva observações sem par. delta usa apenas pares comparáveis.
// O prefixo seleciona <prefixo>-<exp|ref>-<m|t><60|100>-<1..10>.log e .log.json.
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { edgeEvidence } from './keep-edge-evidence.mjs'

const roles = ['A', 'B']
const fields = ['firstFrameMs', 'maxGapMs', 'gapsAtLeast250', 'switchesPerMinute',
  'peakPlayableMs', 'flashFrames', 'decodedFps', 'presentedFps']

// Os minutos estáveis podem omitir a transição, a partida e a drenagem.
// As janelas visíveis já incluem a transição. Não somar a retomada duas vezes.
function durationMs(log, phases, resumeMs) {
  const tail = Buffer.isBuffer(log)
    ? log.subarray(-4096).toString(log[1] === 0 || log[0] === 255 ? 'utf16le' : 'utf8')
    : String(log).slice(-4096)
  const elapsed = /^test result: [^\r\n]*finished in (\d+(?:\.\d+)?)s\s*$/m.exec(tail)
  const stable = phases.reduce((ms, p) =>
    ms + Math.max(p.A.window.durationMs, p.B.window.durationMs), resumeMs ?? 0)
  const visible = roles.map(role => phases.reduce((ms, p) =>
    ms + (p[role].continuity.visibleMs ?? 0), phases[0]?.[role].continuity.joinMs ?? 0))
  return Math.max(stable, ...visible, Number(elapsed?.[1] ?? 0) * 1000)
}

// A janela visível precisa conter a janela estável. Na retomada de B,
// também deve conter a espera e todo o trecho sustentado, ambos em ms.
function covers(visible, required) {
  return Number.isFinite(visible) && Number.isFinite(required) && required > 0 &&
    required - visible <= required * Number.EPSILON
}

function observed(viewer) {
  return covers(viewer?.continuity.visibleMs, viewer?.window.durationMs)
}

function readTrial(input, match) {
  const [, arm, pattern, rtt, number] = match
  const { runs: [run], sources: [source], groups, summary } = edgeEvidence([input])
  const start = started(input.metadata)
  const timings = groups.find(g => g.phase === 'start')?.B.resumeMs
  const phases = Object.fromEntries(run.phases.map(p => [p.phase, p]))
  const b = phases.start?.B
  const { resumeMs, sustainedMs } = b?.recovery ?? {}
  const required = Number.isFinite(resumeMs) && Number.isFinite(sustainedMs) ? resumeMs + sustainedMs : null
  const observedB = observed(phases.limitedJoin?.B) && observed(b) && covers(b.continuity.visibleMs, required)
  const recovery = timings?.failed ? 'failed' : timings?.count && observedB ? 'success' : 'inconclusive'
  const verifiedA = ['limitedJoin', 'start'].every(name => {
    const a = phases[name]?.A
    // A e B são amostrados em paralelo. A deve cobrir a retomada, sem
    // exigir o tempo extra até a coleta de B. Sem retorno, usar a janela de B.
    if (name === 'start' && !covers(a?.continuity.visibleMs, required ?? b?.continuity.visibleMs)) return false
    return observed(a) && !a.continuity.incomplete && !a.window.incomplete &&
      ['fallbackCount', 'hiddenMainCount', 'switches'].every(key => Number.isSafeInteger(a.continuity[key]))
  })
  const { KEEP_TEST_PROBE, KEEP_TEST_RTT_MS, KEEP_TEST_PATTERN, ...common } = run.params
  const issues = []
  if (run.failures.includes('invalid-metadata') || !run.version.manifest || !source.logSha256 ||
      !Number.isFinite(start)) issues.push('metadata')
  if (!source.cold || source.rttMs !== +rtt || source.sampleMs !== +common.KEEP_SAMPLE_MS ||
      source.sampleMs < 60000 || common.KEEP_ROUTE_ONLY !== '1' || common.KEEP_TEST_COLD !== '1' ||
      +KEEP_TEST_RTT_MS !== +rtt || run.network?.rtt !== +rtt || run.network.kbps !== 3500 ||
      run.network.openKbps || run.network.lossEvery || run.network.reorderEvery || run.network.jitterMs ||
      run.network.uploadKbps || common.KEEP_TEST_PHASES || common.KEEP_TEST_DEVICE) issues.push('scenario')
  if (KEEP_TEST_PROBE !== (arm === 'exp' ? '1' : '0') || common.KEEP_TEST_V1 === '1' ||
      common.KEEP_TEST_GOP !== '1' || common.KEEP_TEST_PREPARE === '0' || common.KEEP_TEST_CAPACITY === '0' ||
      KEEP_TEST_PATTERN !== (pattern === 't' ? 'text' : undefined)) issues.push('intervention')
  const activeProbe = [run.probeBytes, run.probeUnsentBytes, run.probeDecisions]
    .some(events => Object.keys(events).length)
  if (arm === 'ref' && (activeProbe || run.failures.includes('invalid-probe')))
    issues.push('active-control')
  const duration = durationMs(input.log, run.phases, timings?.median)
  const incomplete = run.incomplete || !verifiedA || recovery === 'inconclusive' || run.peakReservedKbps === null ||
    run.phases.some(p => roles.some(role => !p[role].direct ||
      !keys(p.phase).every(key => Number.isFinite(value(p[role], key))))) ||
    (arm === 'exp' && !Number.isFinite(run.probeBytes[source.generation.B]))
  const signature = JSON.stringify([run.version, common])
  return { arm, pattern, rtt: +rtt, number: +number, start, end: start + duration, signature, issues,
    run, source, phases, recovery, incomplete, verifiedA, resumeMs: recovery === 'success' ? timings.median : null,
    failed: summary.some(s => s.failed) || run.failures.includes('audio-pilot') }
}

// Usar o início real para ordenar e excluir sobreposições, sem publicá-lo.
function started(meta) {
  if (Buffer.isBuffer(meta)) meta = meta.toString(meta[1] === 0 || meta[0] === 255 ? 'utf16le' : 'utf8')
  if (typeof meta === 'string') {
    try { meta = JSON.parse(meta.replace(/^\ufeff/, '')) } catch { return NaN }
  }
  return Date.parse(meta?.start)
}

function checkTrials(trials) {
  for (const t of trials) {
    if (trials.some(u => t !== u && t.rtt === u.rtt && t.number === u.number && t.arm === u.arm))
      t.issues.push('duplicate')
    if (trials.some(u => t !== u && (t.start === u.start || (t.source.logSha256 && t.source.logSha256 === u.source.logSha256) ||
        (t.start < u.end && u.start < t.end)))) t.issues.push('dependent')
  }
  // O primeiro par íntegro define a versão, sem usar a qualidade como critério.
  const clean = trials.filter(t => !t.issues.length)
  const baseline = clean.find(t => clean.some(u => t.arm !== u.arm && t.signature === u.signature &&
    t.rtt === u.rtt && t.number === u.number && t.pattern === u.pattern)) ?? clean[0]
  for (const t of clean) if (t.signature !== baseline.signature) t.issues.push('different-settings')
  return baseline?.run.version ?? null
}

// Os deltas podem ser negativos. trialSummary trata valores negativos como
// tentativas sem medição. Aqui o p95 segue o mesmo posto superior com sinal.
function stats(samples, fps) {
  const values = samples.filter(Number.isFinite).sort((a, b) => a - b)
  const n = values.length, mid = Math.floor(n / 2)
  return { count: n, missing: samples.length - n,
    median: n ? n % 2 ? values[mid] : (values[mid - 1] + values[mid]) / 2 : null,
    p95: values[Math.ceil(n * .95) - 1] ?? null, worst: values.at(fps ? 0 : -1) ?? null }
}

function keys(phase) {
  return phase === 'limitedJoin' ? ['joinMs', ...fields] : fields
}

function value(viewer, key) {
  return viewer?.[key.endsWith('Fps') ? 'window' : 'continuity'][key]
}

function difference(exp, ref) {
  return Number.isFinite(exp) && Number.isFinite(ref) ? exp - ref : null
}

function summary(rows, arm) {
  function metric(get, fps = false) {
    return stats(rows.map(p => {
      if (arm) return get(p[arm])
      return difference(get(p.exp), get(p.ref))
    }), fps)
  }
  const resumeMs = metric(t => t.resumeMs)
  if (arm) {
    resumeMs.failed = rows.filter(p => p[arm].recovery === 'failed').length
    resumeMs.inconclusive = resumeMs.missing - resumeMs.failed
    delete resumeMs.missing
  }
  const result = { resumeMs, probeBytes: {}, peakReservedKbps: metric(t => t.run.peakReservedKbps) }
  if (arm) {
    const trials = rows.map(p => p[arm])
    result.attempts = trials.length
    result.failedAttempts = trials.filter(t => t.failed).length
    result.inconclusiveAttempts = trials.filter(t => t.incomplete).length
    result.processFailed = trials.filter(t => t.run.test === 'failed').length
    result.unverifiedA = trials.filter(t => !t.verifiedA).length
    result.affectedA = trials.filter(t => t.run.failures.includes('peer-A-lost-FHD') ||
      t.run.phases.some(p => p.A.continuity.fallbackCount > 0 || p.A.continuity.hiddenMainCount > 0 ||
        p.A.continuity.switches > 1)).length || (result.unverifiedA ? null : 0)
    result.flashAttempts = trials.filter(t => t.phases.limitedJoin?.B.continuity.flashFrames > 0 ||
      t.run.failures.includes('flashed-FHD-on-limited-link')).length
    result.gapAttempts = trials.filter(t => t.run.phases.some(p => p.B.continuity.maxGapMs >= 250 ||
      p.B.window.maxGapMs >= 250)).length
  }
  for (const role of roles) {
    result.probeBytes[role] = metric(t => t.run.probeBytes[t.source.generation[role]])
    for (const phase of ['limitedJoin', 'start']) {
      const metrics = (result[phase] ??= {})[role] = {}
      for (const key of keys(phase)) {
        metrics[key] = metric(t => value(t.phases[phase]?.[role], key), key.endsWith('Fps'))
      }
    }
  }
  return result
}

function scenario(entries) {
  const pairs = []
  for (let number = 1; number <= 10; number++) {
    const pair = entries.filter(t => t.number === number)
    const { pattern } = pair[0] ?? {}
    const slot = { number, pattern, first: null, issues: [] }
    for (const t of pair) {
      if (pattern !== t.pattern) t.issues.push('different-pattern')
      if (t.issues.length) slot.issues.push(...t.issues.map(name => t.arm + '-' + name))
      else slot[t.arm] = t
    }
    if (slot.ref && slot.exp) slot.first = pair[0].arm
    pairs.push(slot)
  }
  const matched = pairs.filter(p => p.exp && p.ref)
  const alternating = ['m', 't'].every(pattern => {
    const series = matched.filter(p => p.pattern === pattern)
      .sort((a, b) => a[a.first].start - b[b.first].start)
    return series.length === 5 && series.every((p, i) => {
      const prior = series[i - 1]
      return !prior || (p.first !== prior.first && p[p.first].start > Math.max(prior.ref.start, prior.exp.start))
    })
  })
  const status = (p, arm) => p[arm]?.recovery ?? (p.issues.some(x => x.startsWith(arm + '-')) ? 'invalid' : 'missing')
  return { matched: matched.length, alternating, complete: alternating &&
      entries.every(t => !t.incomplete),
    pairs: pairs.map(p => ({ number: p.number, pattern: p.pattern ?? null, first: p.first,
      ref: status(p, 'ref'), exp: status(p, 'exp'), issues: p.issues,
      deltaResumeMs: difference(p.exp?.resumeMs, p.ref?.resumeMs) })),
    ref: summary(pairs.filter(p => p.ref), 'ref'), exp: summary(pairs.filter(p => p.exp), 'exp'),
    delta: summary(matched) }
}

function selector(prefix) {
  if (typeof prefix !== 'string' || prefix.length > 36 || !/^[a-z][a-z0-9]{0,15}(?:[-_][a-z0-9]{1,16})*$/.test(prefix))
    throw Error('invalid-prefix')
  return new RegExp('^' + prefix + '-(exp|ref)-([mt])(60|100)-(10|[1-9])$')
}

export function edgePairs(inputs, prefix) {
  const selected = selector(prefix)
  const trials = []
  for (const input of inputs) {
    const match = selected.exec(input.label)
    if (match) trials.push(readTrial(input, match))
  }
  const order = t => Number.isFinite(t.start) ? t.start : Infinity
  trials.sort((a, b) => order(a) - order(b))
  return { version: checkTrials(trials), byRtt: Object.fromEntries(
    [60, 100].map(rtt => [rtt, scenario(trials.filter(t => t.rtt === rtt))])) }
}

function* files(directory, prefix) {
  const selected = selector(prefix)
  const entries = new Set(readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isFile()).map(entry => entry.name))
  for (const file of entries) {
    if (!file.endsWith('.log')) continue
    const label = file.slice(0, -4)
    if (selected.test(label)) yield { label, log: readFileSync(join(directory, file)),
      metadata: entries.has(file + '.json') ? readFileSync(join(directory, file + '.json')) : null }
  }
}

if (import.meta.main) {
  try {
    const [directory, prefix, extra] = process.argv.slice(2)
    if (!directory || extra !== undefined) throw Error('invalid-arguments')
    process.stdout.write(JSON.stringify(edgePairs(files(directory, prefix), prefix)) + '\n')
  } catch {
    process.exitCode = 1
    process.stdout.write('{"error":"invalid-pair-input"}\n')
  }
}
