import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { edgeEvidence } from './keep-edge-evidence.mjs'
import { edgeReport } from './keep-edge-report.mjs'

const cli = fileURLToPath(new URL('./keep-edge-evidence.mjs', import.meta.url))
const run = (...args) => spawnSync(process.execPath, [cli, ...args], { encoding: 'utf8' })

test('CLI recusa rótulos com dados livres antes de exportar qualquer parte da lista', () => {
  for (const args of [[], ['--dir'], ['--dir', '.', 't2.log'], ['p1.log', 'do-not-print.me.log'],
    ['a'.repeat(64) + '.log'], ['10.0.0.1.log'], ['safe.log.json'], ['--dir', 'private.example.invalid']]) {
    const result = run(...args)
    assert.notEqual(result.status, 0)
    assert.equal(result.stderr, '')
    assert.deepEqual(JSON.parse(result.stdout), { error: 'invalid-evidence-input' })
  }
})

test('a CLI trata o log nomeado ausente como tentativa incompleta e oculta o diretório', () => {
  const result = run('private.example.invalid/pilot-03.log')
  assert.equal(result.status, 0)
  assert.equal(result.stderr, '')
  assert.doesNotMatch(result.stdout, /private|invalid[/\\]/)
  assert.equal(result.stdout.trim().split('\n').length, 1)
  const r = JSON.parse(result.stdout)
  assert.equal(r.runs[0].test, 'unknown')
  assert.equal(r.runs[0].incomplete, true)
  assert.equal(r.sources[0].label, 'pilot-03')
  assert.equal(r.sources[0].logSha256, null)
  assert.equal(r.sources[0].eventsSha256, null)
  assert.equal(r.sources[0].metadataSha256, null)
  assert.equal(r.summary[0].inconclusive, 1)
  assert.equal(r.summary[0].phase, null)
})

test('os hashes conferem os bytes originais, distinguem ausências e podem ler eventos em blocos', () => {
  function* input() {
    const log = Buffer.from('abc')
    yield { label: 'm1-pre', log, metadata: '{}', events: [Buffer.from('he'), Buffer.from('llo')] }
    log.fill(0)
    yield { label: 'm1-no', log: null, metadata: null, events: Buffer.alloc(0) }
  }
  const evidence = edgeEvidence(input())
  const [one, two] = evidence.sources
  assert.equal(one.index, 1)
  assert.equal(one.label, 'm1-pre')
  assert.equal(one.logSha256, 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')
  assert.equal(one.metadataSha256, '44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a')
  assert.equal(one.eventsSha256, '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824')
  assert.equal(two.index, 2)
  assert.equal(two.logSha256, null)
  assert.equal(two.eventsSha256, 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855')
  assert.throws(() => edgeEvidence([{ label: 'private/file' }]), /invalid-label/)
})

test('dados de origem sem manifestos ficam isolados e conservam os limites conhecidos', () => {
  const ingest = id => ({ label: 'v0-' + id,
    log: 'EDGE {"failure":"timeout-start"}\ntest result: FAILED',
    metadata: JSON.stringify({ app: 'b'.repeat(40), start: '2026-12-15T01:02:0' + id + 'Z',
      cold: '1', len: '60000', rtt: '60', other: 'sensitive.test' }) })
  const e = edgeEvidence([ingest(1), ingest(2)])
  assert.equal(e.runs[0].version.scripts, null)
  assert.equal(e.runs[0].version.manifest, null)
  assert.equal(e.groups.length, 0)
  assert.equal(e.sources[0].cold, true)
  assert.equal(e.sources[0].rttMs, 60)
  assert.equal(e.sources[0].sampleMs, 60000)
  assert.equal(e.summary.length, 2)
  assert.ok(e.summary.every(s => s.group === null && s.runs.length === 1 && s.inconclusive === 1))
  assert.equal(e.summary[0].processFailed, 1)
  assert.doesNotMatch(JSON.stringify(e), /sensitive/)
})

const secret = 'hidden.invalid/unsafe'
function trial(id, { gap = 54, fps = 60, arm = '1', resumeMs = 4200, duration = 60000,
  loss = 0, incomplete = false, failed = false, legacy = false, origin = 'a', truncated = false } = {}) {
  const stats = { maxGapMs: 26, nativeMissed: 0, visibleMs: duration, incomplete: false, flashFrames: 0,
    fallbackCount: 0, hiddenMainCount: 0, switches: 1, switchesPerMinute: 1, peakPlayableMs: 0 }
  const a = { height: 1080, pair: 'host/host', fps: 60, presentedFps: 60, stable: stats }
  const visible = { ...stats, visibleMs: duration + resumeMs }
  const row = { phase: 'start', released: true, peakReservedKbps: 44000, reference: true,
    continuity: [visible, { ...visible, joinMs: 700, maxGapMs: gap, fallbackReason: secret }],
    results: [a, { ...a, fps, presentedFps: fps - 0.25 }], incomplete,
    failures: gap >= 250 ? ['visible-gap'] : [],
    recovery: { resumeMs, sustainedMs: duration, complete: !incomplete },
    lost: loss, losses: { data: loss, video: 0, audio: 0, other: 0 }, private: secret }
  const metadata = JSON.stringify({ app: origin.repeat(40), player: 'b'.repeat(40), exe: 'c'.repeat(64),
    scripts: legacy ? undefined : 'd'.repeat(40), sha256: { [secret]: '1'.repeat(64) },
    start: new Date(1700000000000 + id * 60000).toISOString(),
    params: Object.entries({ KEEP_SAMPLE_MS: '' + duration, KEEP_ROUTE_ONLY: '1', KEEP_TEST_WARM_RTP: arm,
      KEEP_TEST_PROBE: '1', KEEP_TEST_TRACE: '1', KEEP_TEST_EVENTS: secret, NODE_PATH: secret })
      .map(([Name, Value]) => ({ Name, Value })) })
  const probe = (generation, queueBytes) => 'EDGE-ROUTE ' + JSON.stringify({
    side: 'host', event: 'probe-finish', generation, queueBytes })
  const log = Buffer.from(['\ufeffEDGE-ICE A Host/Host mdns=2 same_port=1 generation=5',
    'EDGE-ICE B Host/Srflx mdns=0 same_port=0 generation=12', probe(5, 10), probe(12, 7), probe(12, 24),
    secret, 'EDGE ' + JSON.stringify(row),
    truncated ? '' : failed ? 'test result: FAILED' : 'test result: ok. 1 passed; 0 failed'].join('\n'), 'utf16le')
  return { label: 'p-' + id, log, metadata, events: Buffer.from(secret) }
}

test('a tabela usa os mesmos grupos e vereditos e preserva a ordem dos argumentos sem repetir tentativas', () => {
  const trials = [trial(3), trial(1), trial(1), trial(2), trial(4, { arm: '0' }),
    trial(5, { legacy: true }), trial(6, { origin: 'd' }), trial(7, { duration: 10000 })]
  const expected = edgeReport(trials)
  const report = edgeEvidence(trials)
  assert.deepEqual(report.runs, expected.runs)
  assert.deepEqual(report.groups, expected.groups)
  assert.deepEqual(report.sources.map(s => s.label), ['p-3', 'p-1', 'p-1', 'p-2', 'p-4', 'p-5', 'p-6', 'p-7'])
  assert.equal(report.runs[2].duplicateOf, 2)
  assert.equal(report.summary.length, 5)
  const [one, control, other, pilot, old] = report.summary
  assert.deepEqual(one.runs, [1, 2, 4])
  assert.equal(one.B.verdict, 'inconclusivo')
  assert.equal(one.B.resumeMs.count, 3)
  assert.equal(control.arm.KEEP_TEST_WARM_RTP, '0')
  assert.equal(other.version.app, 'd'.repeat(40))
  assert.equal(pilot.pilot, true)
  assert.equal(pilot.inconclusive, 1)
  assert.equal(old.group, null)
  assert.equal(old.inconclusive, 1)
  assert.equal(old.B.presentedFps.count, 1)
  assert.equal(old.B.verdict, 'inconclusivo')
  assert.equal(old.B.resumeMs, undefined)
  assert.doesNotMatch(JSON.stringify(report), /hidden\.invalid|unsafe|NODE_PATH|Host\/Host|\/Srflx/)
})

test('descreve a carga de rede sem preencher janelas ou fases ausentes com zero', () => {
  const samples = [1, 2, 3].map(id => trial(id))
  for (const [index, t] of samples.entries()) {
    const before = { sentPackets: 0, receivedPackets: 0, sentBytes: 0, receivedBytes: 0,
      sentWireBytes: 0, receivedWireBytes: 0, unsupported: 0, sendErrors: 0 }
    const after = { ...before, sentPackets: 1000, sentBytes: 722000 + index * 75000,
      sentWireBytes: 750000 + index * 75000, receivedPackets: 50, receivedBytes: 6100,
      receivedWireBytes: 7500 }
    const sample = { before, after, elapsedUs: 60000000 }
    const phaseWire = { ...sample, after: { ...after, sendErrors: index } }
    t.log = t.log.toString('utf16le').replace('EDGE {', 'EDGE {' +
      JSON.stringify({ hostWire: sample, phaseWire }).slice(1, -1) + ',')
  }
  const { summary: [row] } = edgeEvidence(samples)
  assert.deepEqual(row.hostWire.sentWireKbps, { count: 3, missing: 0, median: 110, p95: 120, worst: 120 })
  assert.equal(row.hostWire.receivedWireKbps.median, 1)
  assert.equal(row.phaseWire.sentWireKbps.missing, 2)
  assert.equal(row.phaseWire.sentWireKbps.median, 100)
  assert.equal(row.phaseWire.sendErrors.sum, 3)
})

test('as lacunas incluem as trocas, p95 usa o posto superior e o pior fps é o menor valor', () => {
  const inputs = Array.from({ length: 20 }, (_, i) => trial(i, { gap: i === 0 ? 301 : i * 5,
    fps: i === 0 ? 55 : 59, loss: i === 0 ? 4 : 0 }))
  const { summary: [row] } = edgeEvidence(inputs)
  assert.equal(row.attempts, 20)
  assert.equal(row.failed, 1)
  assert.equal(row.inconclusive, 0)
  assert.equal(row.A.maxGapMs.worst, 26)
  assert.deepEqual(row.B.maxGapMs, { count: 20, missing: 0, median: 52.5, p95: 95, worst: 301 })
  assert.equal(row.B.presentedFps.worst, 54.75)
  assert.equal(row.B.decodedFps.worst, 55)
  assert.equal(row.B.decodedFps.median, 59)
  assert.equal(row.B.verdict, 'reprovado')
  assert.equal(row.losses.total.sum, 4)
  assert.equal(row.losses.data.sum, 4)
  assert.equal(row.losses.audio.sum, 0)
  assert.equal(row.A.probeBytesPerRun.sum, 200)
  assert.equal(row.B.probeBytesPerRun.sum, 620)
})

test('distingue retomada fracassada, processo interrompido e cobertura parcial sem diluir o p95', () => {
  const report = edgeEvidence([trial(1, { resumeMs: 2400 }), trial(2, { resumeMs: 3600 }),
    trial(3, { resumeMs: 30001 }), trial(4, { incomplete: true }), trial(5, { truncated: true }),
    trial(6, { failed: true })])
  const [row] = report.summary
  assert.equal(row.processFailed, 1)
  assert.equal(row.inconclusive, 3)
  assert.deepEqual(row.B.resumeMs, { count: 2, failed: 1, inconclusive: 3, median: 3000, p95: 3600, max: 3600 })
})

test('um registro antigo sem parâmetros conserva só as fases observadas, mesmo sem um perfil completo', () => {
  const source = trial(8, { gap: 290 })
  source.metadata = '{"len":"60000","cold":"1","rtt":"60"}'
  const e = edgeEvidence([source])
  assert.equal(e.summary.length, 1)
  assert.equal(e.summary[0].phase, 'start')
  assert.equal(e.summary[0].B.maxGapMs.worst, 290)
  assert.equal(e.summary[0].B.decodedFps.median, 60)
  assert.equal(e.summary[0].inconclusive, 1)
  assert.equal(e.summary[0].B.resumeMs, undefined)
})

test('uma geração ambígua ou a ausência de contador não vira atribuição ou custo zero', () => {
  const first = trial(10), second = trial(11)
  first.log = first.log.toString('utf16le') + '\nEDGE-ICE A Host/Host generation=12'
  second.log = second.log.toString('utf16le').replace(/^EDGE-ROUTE .+$/gm, '')
  const r = edgeEvidence([first, second])
  assert.equal(r.runs[0].probeBytes[12], 31)
  assert.equal(r.summary[0].B.probeBytesPerRun.missing, 2)
  assert.equal(r.summary[0].A.probeBytesPerRun.sum, null)
})

test('o modo em memória permite metadados já analisados sem inventar um hash de origem', () => {
  const m = trial(35)
  m.metadata = JSON.parse(m.metadata)
  const e = edgeEvidence([m])
  assert.equal(e.sources[0].metadataSha256, null)
  assert.equal(e.groups[0].phase, 'start')
})

test('um nome de dispositivo ou um segmento que se pareça com token não entra no índice', () => {
  for (const label of ['con', 'aux', 'prn', 'com6', 'lpt1', 'a-' + 'a'.repeat(40), 'p-3/manifest', 'p-a b']) {
    assert.throws(() => edgeEvidence([{ label, log: '' }]), /invalid-label/)
  }
})
