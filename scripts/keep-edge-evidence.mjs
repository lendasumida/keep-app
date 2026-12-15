// Bancada local. node scripts/keep-edge-evidence.mjs <a.log> <b.log> ...
// node scripts/keep-edge-evidence.mjs --dir <pasta>
// stdout recebe uma linha JSON. Em caso de erro, a saída é genérica e o
// processo retorna 1. --dir lê apenas pares <rótulo>.log e <rótulo>.log.json.
// sources acompanha runs, com índices a partir de 1. A referência group em
// summary aponta para groups, também a partir de 1. A ausência de origem
// confiável deixa o log isolado e sem veredito de aprovação.
// Cada linha da tabela cobre uma fase do mesmo braço. failed conta falhas
// de qualidade observadas. processFailed conta testes que falharam mesmo
// que outra fase tenha sido a causa. inconclusive inclui pilotos curtos,
// cobertura parcial e metadados ausentes. As contagens podem se sobrepor.
// probeBytesPerRun soma eventos concluídos por execução, e se repete nas
// suas fases. Não somar entre fases nem inferir zero se o evento faltou.
import { createHash } from 'node:crypto'
import { readFileSync, readdirSync, lstatSync, openSync, readSync, closeSync } from 'node:fs'
import { join, win32 } from 'node:path'
import { continuityVerdict, trialSummary } from './keep-fhd-metrics.mjs'
import { edgeReport } from './keep-edge-report.mjs'

function checkedLabel(label) {
  if (typeof label !== 'string' || label.length > 48 || /^(con|nul|aux|prn|com[0-9]|lpt[0-9])$/.test(label) ||
      !/^[a-z][a-z0-9]{0,15}(?:[-_][a-z0-9]{1,16})*$/.test(label)) throw Error('invalid-label')
  return label
}

function disk(path, read) {
  const entry = lstatSync(path, { throwIfNoEntry: false })
  if (!entry) return null
  if (!entry.isFile()) throw Error('invalid-file')
  return read(path)
}

function text(bytes) {
  if (Buffer.isBuffer(bytes)) bytes = bytes.toString(bytes[1] === 0 || bytes[0] === 255 ? 'utf16le' : 'utf8')
  return typeof bytes === 'string' ? bytes.replace(/^\ufeff/, '') : ''
}

function metadataOf(bytes) {
  if (bytes && typeof bytes === 'object' && !Buffer.isBuffer(bytes)) return bytes
  try { return JSON.parse(text(bytes)) ?? {} } catch { return {} }
}

function generations(log) {
  // Não atribuir bytes ao espectador por posição, nem em trocas de geração.
  const byRole = { A: new Set(), B: new Set() }
  for (const [, role, id] of log.matchAll(/^EDGE-ICE ([AB]) [^\r\n]*\bgeneration=(\d+)\s*$/gm)) {
    if (Number.isSafeInteger(Number(id))) byRole[role].add(Number(id))
  }
  const one = set => set.size === 1 ? set.values().next().value : null
  const A = one(byRole.A), B = one(byRole.B)
  return { A: byRole.B.has(A) ? null : A, B: byRole.A.has(B) ? null : B }
}

function sourceSettings(metadata) {
  const { cold, len, rtt } = metadataOf(metadata)
  const number = v => typeof v === 'string' && /^\d{1,8}$/.test(v) ? Number(v) : null
  return { cold: cold === '0' || cold === '1' ? cold === '1' : null, sampleMs: number(len), rttMs: number(rtt) }
}

function sha256(bytes) {
  if (bytes == null) return null
  const hash = createHash('sha256')
  if (typeof bytes === 'string' || Buffer.isBuffer(bytes)) hash.update(bytes)
  else for (const chunk of bytes) hash.update(chunk)
  return hash.digest('hex')
}

// Os eventos podem ocupar vários MB por tentativa. Só o hash é exportado.
function* blocks(path) {
  const fd = openSync(path, 'r')
  try {
    const chunk = Buffer.allocUnsafe(65536)
    for (let n; (n = readSync(fd, chunk)) > 0;) yield chunk.subarray(0, n)
  } finally {
    closeSync(fd)
  }
}

function paths(args) {
  const scan = args[0] === '--dir'
  if (scan) {
    if (args.length !== 2 || !args[1]) throw Error('invalid-directory')
    const files = new Set(readdirSync(args[1], { withFileTypes: true })
      .filter(entry => entry.isFile()).map(entry => entry.name))
    args = Array.from(files).filter(name => name.endsWith('.log') && files.has(name + '.json'))
      .sort().map(name => join(args[1], name))
  }
  if (!args.length) throw Error('no-logs')
  const paths = args.map(path => {
    if (!path.endsWith('.log')) throw Error('invalid-log')
    return { path, label: checkedLabel(win32.basename(path, '.log')) }
  })
  // A ordem explícita é preservada. Ao enumerar a pasta, use o início real,
  // não a data de cópia dos arquivos nem a ordenação lexical de p2 e p11.
  for (const entry of paths) {
    entry.metadata = disk(entry.path + '.json', readFileSync)
    const start = Date.parse(metadataOf(entry.metadata).start)
    entry.order = Number.isFinite(start) ? start : Infinity
  }
  return scan ? paths.sort((a, b) => a.order - b.order) : paths
}

function* files(args) {
  for (const { path, label, metadata } of paths(args)) {
    const events = path.slice(0, -4) + '.events.jsonl'
    yield { label, metadata, log: disk(path, readFileSync), events: disk(events, blocks) }
  }
}

export function edgeEvidence(inputs) {
  const sources = []
  function* collect() {
    for (const { label, log, metadata, events } of inputs) {
      const decoded = text(log)
      sources.push({ index: sources.length + 1, label: checkedLabel(label), ...sourceSettings(metadata),
        generation: generations(decoded), logSha256: sha256(log),
        metadataSha256: typeof metadata === 'string' || Buffer.isBuffer(metadata) ? sha256(metadata) : null,
        eventsSha256: sha256(events) })
      yield { log: decoded, metadata }
    }
  }
  const report = edgeReport(collect())
  const summary = report.groups.map((g, i) => row(report.runs, sources, g, i + 1))
  for (const run of report.runs) {
    if (!run.failures.includes('invalid-metadata')) continue
    // edgeReport exclui estes dados dos grupos. Conservar as observações de
    // cada log sem associá-las a outro ensaio ou certificar uma retomada.
    const phases = new Set()
    for (const p of run.phases) {
      // O formato anterior ao plano de fases só gravava a duração global.
      // As fases esperadas pelo padrão moderno podem nunca ter existido.
      if ((run.params.KEEP_SAMPLE_MS && sources[run.index - 1].logSha256) ||
          p.transitionMs !== null || p.A.window.decodedFps !== null || p.B.window.decodedFps !== null ||
          p.A.continuity.maxGapMs !== null || p.B.continuity.maxGapMs !== null) phases.add(p.phase)
    }
    if (!phases.size) phases.add(null)
    for (const phase of phases) summary.push(row(report.runs, sources, { phase, runs: [run.index] }, null))
  }
  return { ...report, sources, summary }
}

// Distribuições descritivas contêm as medições disponíveis, inclusive as
// falhas. Para tempos de retorno vale a classificação original do grupo.
function distribution(values, fps = false) {
  const { count, median, p95, max } = trialSummary(values)
  const min = () => values.reduce((low, v) => v == null ? low : Math.min(low, v), Infinity)
  return { count, missing: values.length - count, median, p95, worst: fps && count ? min() : max }
}

function total(values) {
  const known = values.filter(v => Number.isSafeInteger(v) && v >= 0)
  return { sum: known.length ? known.reduce((a, b) => a + b, 0) : null, missing: values.length - known.length }
}

function viewer(samples, role, assessment) {
  const data = samples.map(({ phase }) => phase[role])
  const probe = samples.map(({ run, source }) => run.probeBytes[source.generation[role]])
  const result = { profile: data[0].profile, verdict: assessment?.verdict ?? 'inconclusivo',
    decodedFps: distribution(data.map(v => v.window.decodedFps), true),
    presentedFps: distribution(data.map(v => v.window.presentedFps), true),
    probeBytesPerRun: { ...distribution(probe), ...total(probe) } }
  for (const key of ['maxGapMs', 'gapsAtLeast250', 'firstFrameMs', 'switchesPerMinute', 'peakPlayableMs', 'flashFrames']) {
    result[key] = distribution(data.map(v => v.continuity[key]))
  }
  for (const key of ['joinMs', 'returnMs', 'resumeMs']) if (assessment?.[key]) result[key] = assessment[key]
  return result
}

function phaseFailed({ run, phase }) {
  if (!phase) return false
  if (phase.failures.some(f => ['peer-A-lost-FHD', 'visible-gap', 'wrong-profile', 'cadence',
    'flashed-FHD-on-limited-link'].includes(f) || /^(late-resume|interrupted-FHD|timeout)-/.test(f))) return true
  return ['A', 'B'].some(role => {
    const v = phase[role]
    const c = { ...v.continuity }
    if (role === 'A' || !['light', 'limitedJoin'].includes(phase.phase)) delete c.flashFrames
    const measured = role === 'B' && phase.released && !phase.pilot
    return continuityVerdict({ ...c, role, profile: v.profile, scenario: phase.phase, version: run.version.app,
      windows: [v.window], reservedKbps: run.peakReservedKbps,
      ...(measured && { recovery: v.recovery }) }).verdict === 'reprovado'
  })
}

function row(runs, sources, entry, group) {
  const samples = entry.runs.map(index => {
    const run = runs[index - 1]
    return { run, source: sources[index - 1], phase: run.phases.find(p => p.phase === entry.phase) }
  })
  const { run, phase } = samples[0]
  const result = { group, phase: entry.phase, runs: entry.runs, version: run.version, arm: run.params,
    network: run.network, pilot: phase?.pilot ?? null, attempts: samples.length,
    failed: samples.filter(phaseFailed).length,
    processFailed: samples.filter(s => s.run.test === 'failed').length,
    inconclusive: samples.filter(s => group === null || s.phase.pilot || s.phase.incomplete || s.phase.inconclusive).length }
  if (phase) {
    for (const key of ['hostWire', 'phaseWire']) {
      const metric = name => distribution(samples.map(s => s.phase[key]?.[name] ?? null))
      const issues = name => total(samples.map(s => s.phase.wireIssues[key][name]))
      result[key] = {
        sentWireKbps: metric('sentWireKbps'), receivedWireKbps: metric('receivedWireKbps'),
        sendErrors: issues('sendErrors'), unsupported: issues('unsupported'),
      }
    }
    result.losses = { total: total(samples.map(s => s.phase.lost)) }
    for (const key of ['data', 'video', 'audio', 'other']) {
      result.losses[key] = total(samples.map(s => s.phase.losses[key]))
    }
    for (const role of ['A', 'B']) result[role] = viewer(samples, role, entry[role])
  }
  return result
}

if (import.meta.main) {
  try {
    const result = edgeEvidence(files(process.argv.slice(2)))
    process.stdout.write(JSON.stringify(result) + '\n')
  } catch {
    process.exitCode = 1
    process.stdout.write('{"error":"invalid-evidence-input"}\n')
  }
}
