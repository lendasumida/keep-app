import test from 'node:test'
import assert from 'node:assert/strict'
import { edgeReport, readEdgeReport } from './keep-edge-report.mjs'

const secret = 'private.example/unsafe'
const passed = 'test result: ok. 1 passed; 0 failed; 0 ignored'
const edge = value => 'EDGE ' + JSON.stringify(value)
const wire = (text, encoding) => Buffer.from('\ufeff' + text, encoding)

function metadata(id, sample = 60000) {
  return { app: 'a'.repeat(40), player: 'b'.repeat(40), exe: 'C'.repeat(64),
    scripts: 'e'.repeat(40), sha256: { [secret]: 'd'.repeat(64) }, start: new Date(1700000000000 + id * 1000).toISOString(),
    params: Object.entries({ KEEP_SAMPLE_MS: sample, KEEP_ROUTE_ONLY: 1, KEEP_TEST_COLD: 1,
      KEEP_TEST_NET: 1, KEEP_TEST_RTT_MS: 100, KEEP_TEST_REFERENCE: 1, KEEP_TEST_GOP: 1,
      KEEP_TEST_EVENTS: secret }).map(([Name, value]) => ({ Name, Value: String(value) })) }
}

function phase(cold, duration = 60000) {
  const stats = { maxGapMs: 70, incomplete: false, nativeMissed: 0, fallbackCount: 0,
    hiddenMainCount: 0, visibleMs: duration, switches: 1, switchesPerMinute: 1, flashFrames: 0 }
  const viewer = light => ({ height: light ? 540 : 1080, pair: 'host/host', fps: light ? 29.6 : 59.7,
    presentedFps: light ? 29.5 : 59.5, stable: { ...stats }, elapsed: duration })
  const resumeMs = cold ? 0 : 9000
  const visible = { ...stats, visibleMs: duration + resumeMs }
  return { phase: cold ? 'limitedJoin' : 'start', reference: true, peakReservedKbps: 44000,
    networkWindow: { complete: true, elapsedMs: duration, sentPackets: 10000, sentBytes: duration * 275,
      cappedMs: cold ? duration : 0, limitedMs: cold ? duration : 0, cappedPackets: cold ? 10000 : 0,
      config: { rtt: 100, kbps: 3500, openKbps: null, jitterMs: 0, lossEvery: 0,
      reorderEvery: 0, reorderMs: 15, uploadKbps: 0, uploadPeriodMs: 1000, uploadMs: 150 }, sentKbps: 2200 },
    failures: [], inconclusive: false, continuity: [{ ...visible }, { ...visible, joinMs: cold ? 1300 : null }],
    ...(cold ? { limitedJoin: [viewer(false), viewer(true)] } : { results: [viewer(false), viewer(false)],
      released: true, recovery: { complete: duration >= 60000, resumeMs, sustainedMs: duration } }) }
}

function trial(id, edit = () => {}, duration = 60000) {
  const cold = phase(true, duration), release = phase(false, duration), meta = metadata(id, duration)
  edit(cold, release, meta)
  return { log: [edge(cold), edge(release), passed].join('\r\n'), metadata: meta }
}

test('UTF-16LE e UTF-8 preservam as falhas em referência e separam a transição da janela estável', () => {
  const pilot = trial(1, cold => {
    cold.failures = ['visible-gap']
    Object.assign(cold.continuity[1], { maxGapMs: 306.6, fallbackReason: 'lag', switchesPerMinute: 3.5 })
  }, 16000)
  const probe = (generation, queueBytes) => 'EDGE-ROUTE ' + JSON.stringify({
    event: 'probe-finish', side: 'host', generation, queueBytes })
  const log = [probe(2, 123), probe(1, 100), probe(2, 456), edge({ status: [], peakReservedKbps: 49500 }), pilot.log].join('\n')
  for (const encoding of ['utf8', 'utf16le']) {
    const { runs: [run] } = edgeReport([{ log: wire(log, encoding), metadata: wire(JSON.stringify(pilot.metadata), encoding) }])
    assert.equal(run?.test, 'ok')
    assert.deepEqual(run.failures, ['visible-gap'])
    assert.equal(run.peakReservedKbps, 49500)
    assert.deepEqual(run.probeBytes, { 1: 100, 2: 579 })
    const { A, B, networkWindow, pilot: diagnostic } = run.phases[0]
    assert.equal(diagnostic, true)
    assert.equal(networkWindow.config.rtt, 100)
    assert.equal(A.profile, 'main')
    assert.equal(B.profile, 'light')
    assert.equal(B.continuity.joinMs, 1300)
    assert.equal(B.continuity.switchesPerMinute, 3.5)
    assert.equal(B.continuity.fallbackReason, 'lag')
    assert.equal(B.continuity.maxGapMs, 306.6)
    assert.equal(B.window.maxGapMs, 70)
    assert.equal(B.window.decodedFps, 29.6)
    assert.equal(B.window.presentedFps, 29.5)
  }
})

test('separa tráfego agregado da fase e da janela estável, sem copiar campos livres', () => {
  const before = {
    sentPackets: 10, sentBytes: 1000, sentWireBytes: 1280, unsupported: 0, sendErrors: 0,
    receivedPackets: 4, receivedBytes: 800, receivedWireBytes: 912,
  }
  const after = { ...before, sentPackets: 1010, sentBytes: 501000, sentWireBytes: 529280,
    receivedPackets: 104, receivedBytes: 10800, receivedWireBytes: 13712, arbitrary: secret }
  const t = trial(1, (cold, release) => {
    cold.hostWire = { before, after, elapsedUs: 60000000 }
    cold.phaseWire = { before, after, elapsedUs: 62000000 }
    release.phaseWire = { before, after, elapsedUs: 69000000 }
  })
  const { phases } = edgeReport([t]).runs[0]
  assert.equal(phases[0].hostWire?.elapsedMs, 60000)
  assert.equal(phases[0].phaseWire?.elapsedMs, 62000)
  assert.equal(phases[0].hostWire?.sentWireBytes, 528000)
  assert.equal(phases[0].hostWire?.receivedWireBytes, 12800)
  assert.equal(phases[1].hostWire, null)
  assert.equal(phases[1].phaseWire?.elapsedMs, 69000)
  assert.ok(!JSON.stringify(phases).includes(secret))
})

test('preserva em cada janela a carga nos dois sentidos com cabeçalhos IPv4 e UDP', () => {
  const t = trial(1, (cold, release) => {
    Object.assign(cold.networkWindow, { sentBytes: 2800, sentPackets: 4, sentWireBytes: 2912,
      returnPath: { sentBytes: 300, sentPackets: 2, sentWireBytes: 356 } })
    Object.assign(release.networkWindow, { sentBytes: 11000, sentPackets: 10, sentWireBytes: 11280,
      returnPath: { sentBytes: 500, sentPackets: 3, sentWireBytes: 584 } })
  })
  const [first, next] = edgeReport([t]).runs[0].phases.map(p => p.networkWindow)
  assert.equal(first.sentBytes, 2800)
  assert.equal(first.sentPackets, 4)
  assert.equal(first.sentWireBytes, 2912)
  assert.equal(first.returnPath.sentBytes, 300)
  assert.equal(first.returnPath.sentPackets, 2)
  assert.equal(first.returnPath.sentWireBytes, 356)
  assert.equal(next.sentWireBytes, 11280)
  assert.equal(next.returnPath.sentWireBytes, 584)
})

test('a variação assinada, as perdas, a reordenação e a disputa de upload sobrevivem ao resumo', () => {
  const t = trial(2, cold => Object.assign(cold.networkWindow, {
    propagationMs: 419, jitterCount: 8, jitterSumMs: -1.25, jitterAbove: 3, jitterBelow: 5,
    uploadBytes: 1500, uploadOffers: 6, uploadBusyBytes: 903.25,
    sent: { video: 3, audio: 2, data: 1, other: 2 },
    forcedLosses: { video: 0, audio: 1, data: 2, other: 0 }, queueLosses: { video: 1 },
    held: { data: 5 }, reordered: { video: 0, audio: 0, data: 3, other: 1 }
  }))
  const w = edgeReport([t]).runs[0].phases[0].networkWindow
  assert.deepEqual([w.propagationMs, w.jitterCount, w.jitterSumMs, w.jitterAbove, w.jitterBelow], [419, 8, -1.25, 3, 5])
  assert.deepEqual([w.uploadBytes, w.uploadOffers, w.uploadBusyBytes], [1500, 6, 903.25])
  assert.deepEqual(w.sent, { video: 3, audio: 2, data: 1, other: 2 })
  assert.deepEqual(w.forcedLosses, { video: 0, audio: 1, data: 2, other: 0 })
  assert.equal(w.queueLosses.video, 1)
  assert.equal(w.held.data, 5)
  assert.deepEqual(w.reordered, { video: 0, audio: 0, data: 3, other: 1 })
})

test('campos de rede ausentes ou inválidos ficam desconhecidos e chaves externas não são exportadas', () => {
  const t = trial(3, cold => Object.assign(cold.networkWindow, {
    [secret]: 123, sentWireBytes: -2, jitterSumMs: secret, jitterCount: '4', uploadOffers: {},
    returnPath: { [secret]: 555, sentBytes: secret, sentWireBytes: 0 },
    forcedLosses: { [secret]: 333, video: -1, audio: secret, data: 0 },
    reordered: { [secret]: 444, video: false, audio: [secret] }
  }))
  const r = edgeReport([t])
  const [w, old] = r.runs[0].phases.map(p => p.networkWindow)
  assert.equal(JSON.stringify(r).includes(secret), false)
  assert.equal(w.sentWireBytes, null)
  assert.equal(w.returnPath.sentBytes, null)
  assert.equal(w.returnPath.sentWireBytes, 0)
  assert.deepEqual(w.forcedLosses, { video: null, audio: null, data: 0, other: null })
  assert.deepEqual(w.reordered, { video: null, audio: null, data: null, other: null })
  assert.deepEqual([w.jitterSumMs, w.jitterCount, w.uploadOffers], [null, null, null])
  assert.equal(old.sentWireBytes, null)
  assert.equal(old.returnPath.sentWireBytes, null)
  assert.equal(old.forcedLosses.audio, null)
  assert.equal(old.jitterSumMs, null)
  assert.equal(old.uploadBusyBytes, null)
})

test('não expõe caminhos, campos extras, valores livres, erros nem SHAs inválidos', () => {
  const bad = trial(1, (cold, release, meta) => {
    meta.app = secret
    meta.params.push({ Name: 'KEEP_TEST_PROBE', Value: secret })
    Object.assign(cold.continuity[1], { joinMs: secret, fallbackReason: secret })
    cold.networkWindow.config.extra = secret
    cold.failures = [secret]
    release.recovery.sustainedMs = secret
  })
  bad.log += '\n' + edge({ failure: secret }) + '\nEDGE {broken ' + secret
  const report = edgeReport([bad, { log: edge({ phase: secret, failures: [secret] }) }])
  assert.equal(report.runs.length, 2)
  assert.equal(report.runs[0].version.app, null)
  assert.equal(report.runs[0].incomplete, true)
  assert.ok(report.runs[0].failures.includes('unknown-failure'))
  assert.equal(report.runs[1].test, 'unknown')
  assert.equal(JSON.stringify(report).includes(secret), false)
  const missing = readEdgeReport([secret])
  assert.equal(missing.runs[0].incomplete, true)
  assert.equal(JSON.stringify(missing).includes(secret), false)
})
function group(report, phase) {
  const match = report.groups.find(g => g.phase === phase)
  assert.ok(match, 'fase ausente')
  return match
}

test('três janelas completas avaliam A e B separadamente, sem inferir áudio ou sincronismo', () => {
  const report = edgeReport([trial(1), trial(2, cold => {
    Object.assign(cold.continuity[1], { maxGapMs: 250, flashFrames: 2 })
  }), trial(3)])
  const cold = group(report, 'limitedJoin')
  assert.deepEqual(cold.runs, [1, 2, 3])
  assert.equal(cold.A.requirements.continuity, 'aprovado')
  assert.equal(cold.A.requirements.flash, undefined)
  assert.equal(cold.B.requirements.flash, 'reprovado')
  assert.equal(cold.B.requirements.cadence, 'aprovado')
  assert.equal(cold.B.requirements.continuity, 'reprovado')
  assert.equal(cold.B.verdict, 'reprovado')
  const { A, B } = group(report, 'start')
  assert.equal(A.requirements.recovery, undefined)
  assert.equal(B.requirements.recovery, 'aprovado')
  assert.equal(B.requirements.audio, 'inconclusivo')
  assert.equal(B.requirements.sync, 'inconclusivo')
  assert.equal(B.requirements.budget, 'aprovado')
  assert.equal(B.verdict, 'inconclusivo')
})

test('não junta repetições, versões, controles ou pilotos para atingir três minutos', () => {
  const report = edgeReport([trial(1), trial(2), trial(1),
    trial(3, (a, b, meta) => { meta.exe = '1'.repeat(64) }),
    trial(4, (a, b, meta) => meta.params.push({ Name: 'KEEP_TEST_FLIGHT', Value: '1' })),
    trial(5, undefined, 18000), trial(6, undefined, 18000), trial(7, undefined, 18000)])
  const groups = report.groups.filter(g => g.phase === 'start')
  assert.equal(groups.length, 4)
  assert.equal(report.runs[2].duplicateOf, 1)
  assert.deepEqual(groups[0].runs, [1, 2])
  for (const g of groups) {
    assert.equal(g.B.requirements.cadence, 'inconclusivo')
    assert.equal(g.B.requirements.recovery, 'inconclusivo')
  }
})

test('distingue falta de cobertura e atrasos dos retornos completos, inclusive depois da terceira observação', () => {
  const trials = [17000, 10000, 21000, 12000, 31000, null, 5000].map((resumeMs, i) =>
    trial(i, (cold, release) => {
      release.recovery.resumeMs = resumeMs
      for (const point of release.continuity) point.visibleMs = release.recovery.sustainedMs + (resumeMs ?? 0)
      if (i === 6) Object.assign(release.recovery, { complete: false, sustainedMs: 1000 })
      if (i === 5) release.results[1].fps = 56
    }))
  const { A, B } = group(edgeReport(trials), 'start')
  assert.deepEqual(B.resumeMs, { count: 4, failed: 2, inconclusive: 1, median: 14500, p95: 21000, max: 21000 })
  assert.equal(B.requirements.recovery, 'reprovado')
  assert.equal(B.requirements.cadence, 'reprovado')
  assert.equal(A.requirements.cadence, 'aprovado')
})

test('interrupção sem janela final continua contabilizada e pico alto derruba o orçamento', () => {
  const failed = trial(3, (cold, release) => {
    release.failures = ['timeout-start', 'late-resume-start']
    release.incomplete = true
    release.peakReservedKbps = 51000
    release.recovery = { complete: true, resumeMs: null, sustainedMs: 0 }
    delete release.results
  })
  const { A, B } = group(edgeReport([trial(1), trial(2), failed]), 'start')
  assert.equal(A.requirements.budget, 'reprovado')
  assert.equal(B.requirements.cadence, 'inconclusivo')
  assert.equal(B.resumeMs.failed, 1)
  assert.equal(B.requirements.recovery, 'reprovado')
})
test('uma fase repetida no mesmo log nunca preenche os três postos', () => {
  const repeated = trial(1)
  const [cold, start] = repeated.log.split('\r\n')
  repeated.log = [cold, start, start, start, passed].join('\n')
  const report = edgeReport([repeated])
  assert.equal(report.runs[0].incomplete, true)
  assert.equal(report.runs[0].phases.length, 4)
  const release = group(report, 'start')
  assert.deepEqual(release.runs, [1])
  assert.equal(release.B.requirements.recovery, 'inconclusivo')
  assert.equal(release.B.resumeMs.count, 0)
})

test('faltas na fase, na rede ou no fim do arquivo impedem contar um retorno', () => {
  const truncated = trial(1)
  truncated.log = truncated.log.split('\r\n')[0]
  const report = edgeReport([truncated, trial(2, (cold, release) => { release.incomplete = true }),
    trial(3, (cold, release) => { release.networkWindow.config.rtt = 60 }), trial(4)])
  assert.equal(report.runs[0].test, 'unknown')
  assert.ok(report.runs[0].failures.includes('incomplete-sequence'))
  const release = group(report, 'start')
  assert.equal(release.B.resumeMs.inconclusive, 3)
  assert.equal(release.B.resumeMs.count, 1)
  assert.equal(release.B.requirements.recovery, 'inconclusivo')
})

test('avalia perda de A isoladamente e conta tentativas sem retorno no perfil leve', () => {
  const warm = [1, 2, 3].map(id => {
    const meta = metadata(id)
    meta.params.push({ Name: 'KEEP_TEST_PHASES', Value: 'pair' })
    const start = phase(false), light = phase(true), auto = phase(false)
    delete start.released
    delete start.recovery
    start.continuity[0].joinMs = id * 100
    if (id === 2) start.continuity[0].hiddenMainCount = 1
    light.phase = 'light'
    light.results = light.limitedJoin
    delete light.limitedJoin
    if (id === 1) light.failures = ['timeout-light']
    else light.continuity[1].returnMs = 100 * id
    auto.phase = 'auto'
    return { log: [edge(start), edge(light), edge(auto), passed].join('\n'), metadata: meta }
  })
  const report = edgeReport(warm)
  assert.equal(group(report, 'start').A.requirements.continuity, 'reprovado')
  assert.equal(group(report, 'start').B.requirements.continuity, 'aprovado')
  assert.equal(group(report, 'start').B.requirements.recovery, undefined)
  assert.equal(group(report, 'start').A.joinMs.median, 200)
  assert.deepEqual(group(report, 'light').B.returnMs,
    { count: 2, failed: 1, inconclusive: 0, median: 250, p95: 300, max: 300 })
})

test('manifestos distinguem variantes com os mesmos commits e ignoram ordem e caixa do hash', () => {
  function variant(id, guard, prepare, reverse = false) {
    return trial(id, (cold, release, meta) => {
      if (!prepare) meta.params.push({ Name: 'KEEP_TEST_PREPARE', Value: '0' })
      const files = [[secret, 'a'.repeat(64)], ['fhdViewer.ts', (guard ? 'b' : 'c').repeat(64)]]
      meta.sha256 = Object.fromEntries(reverse ? files.reverse().map(([k, v]) => [k, v.toUpperCase()]) : files)
    })
  }
  const report = edgeReport([variant(1, false, false), variant(2, true, false), variant(3, true, true),
    variant(4, false, true), variant(5, true, true, true)])
  assert.deepEqual(report.groups.filter(g => g.phase === 'start').map(g => g.runs), [[1], [2], [3, 5], [4]])
  assert.match(report.runs[0].version.manifest, /^[a-f0-9]{64}$/)
  assert.equal(JSON.stringify(report).includes(secret), false)
})

test('sem entradas SHA256 válidas o ensaio não qualifica nem se mistura a outra variante', () => {
  const report = edgeReport([1, 2, 3].map(i => trial(i, (a, b, meta) => {
    meta.sha256 = i === 1 ? undefined : { [secret]: 'invalid' }
  })))
  assert.ok(report.runs.every(run => run.incomplete && run.version.manifest === null))
  assert.ok(report.groups.every(g => g.runs.length === 1 && g.B.requirements.cadence === 'inconclusivo'))
})

test('um leitor pode liberar cada buffer antes de entregar a próxima execução', () => {
  function* logs() {
    const first = trial(1)
    const log = Buffer.from(first.log)
    yield { log, metadata: first.metadata }
    log.fill(0)
    yield trial(2)
  }
  assert.deepEqual(edgeReport(logs()).runs.map(run => run.test), ['ok', 'ok'])
  assert.equal(readEdgeReport(new Set([secret])).runs.length, 1)
})

test('padrão de texto e decisões de sonda reconhecem somente os rótulos seguros, sem cobrar duas vezes', () => {
  const probe = (event, generation, outcome) => 'EDGE-ROUTE ' + JSON.stringify({
    event, generation, outcome, side: 'host', queueBytes: 42 })
  const input = trial(1, (cold, release, meta) => {
    meta.params.push({ Name: 'KEEP_TEST_PATTERN', Value: 'text' })
    cold.failures.push('invalid-test-pattern')
  })
  input.log = [probe('probe-finish', 2, 'Confirmed elapsed=500'),
    probe('probe-decision', 2, 'Confirmed covers=true elapsed=500'),
    probe('probe-decision', 2, 'Unknown covers=false elapsed=501'),
    probe('probe-decision', 1, 'Limited covers=false elapsed=502'),
    probe('probe-decision', 1, 'Revoked covers=true elapsed=503'),
    probe('probe-decision', 1, 'Confirmed covers=true elapsed=504 ' + secret), input.log].join('\n')
  const { runs: [run] } = edgeReport([input])
  assert.equal(run.params.KEEP_TEST_PATTERN, 'text')
  assert.ok(run.failures.includes('invalid-test-pattern'))
  assert.deepEqual(run.probeBytes, { 2: 42 })
  assert.deepEqual(run.probeDecisions, { 1: { Limited: 1, Revoked: 1 }, 2: { Confirmed: 1, Unknown: 1 } })
  assert.equal(JSON.stringify(run).includes(secret), false)
})

test('cobertura incompleta ou falha desconhecida não qualifica a retomada com duas janelas válidas', () => {
  for (const corrupt of [
    release => {
      Object.assign(release.continuity[1], { incomplete: true, nativeMissed: 2 })
      release.failures.push('incomplete-coverage')
    },
    release => { release.results[1].fps = null },
    release => { release.results[1].presentedFps = null },
    release => { release.results[1].stable.maxGapMs = null },
    release => { release.failures.push('incomplete-coverage') },
    release => { release.failures.push(secret) }
  ]) {
    const report = edgeReport([trial(1), trial(2, (_, release) => corrupt(release)), trial(3)])
    assert.equal(report.runs[1].incomplete, true)
    const { B } = group(report, 'start')
    assert.equal(B.requirements.recovery, 'inconclusivo')
    assert.equal(B.resumeMs.count, 2)
    assert.equal(B.resumeMs.inconclusive, 1)
    assert.equal(B.resumeMs.failed, 0)
  }
})

test('um minuto de retomada exige 57 fps decodificados e exibidos sem pausa de 250 ms', () => {
  const attempts = [trial(1), trial(2, (_, release) => { release.results[1].fps = 56.9 }),
    trial(3, (_, release) => { release.results[1].presentedFps = 56.9 }),
    trial(4, (_, release) => { release.results[1].stable.maxGapMs = 250 }),
    trial(5, (_, release) => {
      release.results[1].stable.maxGapMs = 300
      release.failures = ['incomplete-coverage']
      release.continuity[1].incomplete = true
    }), trial(6, (_, release) => {
      Object.assign(release.results[1], { fps: 57, presentedFps: 57 })
      release.results[1].stable.maxGapMs = 249
    })]
  const { A, B } = group(edgeReport(attempts), 'start')
  assert.equal(A.requirements.recovery, undefined)
  assert.equal(B.requirements.recovery, 'reprovado')
  assert.deepEqual(B.resumeMs, { count: 2, failed: 4, inconclusive: 0, median: 9000, p95: 9000, max: 9000 })
})

test('pilotos conservam os tempos observados de entrada e volta ao leve sem confirmar retomada', () => {
  const start = phase(false, 14000), light = phase(true, 14000), auto = phase(false, 14000)
  delete start.released
  delete start.recovery
  start.continuity[0].joinMs = 2300
  start.continuity[1].joinMs = 2410
  light.phase = 'light'
  light.results = light.limitedJoin
  delete light.limitedJoin
  light.continuity[1].returnMs = 202.5
  auto.phase = 'auto'
  auto.recovery = { complete: false, resumeMs: 10000, sustainedMs: 14000 }
  const meta = metadata(1, 14000)
  meta.params.push({ Name: 'KEEP_TEST_PHASES', Value: 'pair' })
  const report = edgeReport([{ log: [edge(start), edge(light), edge(auto), passed].join('\n'), metadata: meta }])
  assert.ok(report.groups.every(g => g.pilot))
  assert.equal(group(report, 'start').A.joinMs.median, 2300)
  assert.equal(group(report, 'start').B.joinMs.median, 2410)
  assert.equal(group(report, 'light').B.returnMs.median, 202.5)
  assert.equal(group(report, 'auto').B.resumeMs.count, 0)
  assert.equal(group(report, 'auto').B.resumeMs.inconclusive, 1)
})

test('pilotos anteriores à observação da rede preservam a entrada medida sem aprovar a cobertura', () => {
  const early = trial(1, (cold, release) => {
    delete cold.networkWindow
    delete release.networkWindow
    delete release.recovery
  }, 10000)
  const partial = trial(2, cold => {
    delete cold.networkWindow
    cold.continuity[1].incomplete = true
  }, 10000)
  const report = edgeReport([early, partial])
  const cold = group(report, 'limitedJoin')
  assert.ok(report.runs[0].incomplete)
  assert.equal(cold.B.joinMs.count, 1)
  assert.equal(cold.B.joinMs.median, 1300)
  assert.equal(cold.B.joinMs.inconclusive, 1)
  assert.equal(cold.B.requirements.cadence, 'inconclusivo')
})


test('um arquivo malformado ou o commit de scripts ausente não completam um grupo', () => {
  for (const change of [m => { m.sha256['viewer.ts'] = 'bad' }, m => { delete m.scripts }]) {
    const r = edgeReport([trial(1), trial(2, (_, __, meta) => change(meta)), trial(3)])
    assert.equal(r.runs[1].incomplete, true)
    assert.ok(r.groups.every(g => g.runs.length < 3))
    assert.ok(r.groups.filter(g => g.phase === 'start').every(g => g.B.requirements.recovery !== 'aprovado'))
  }
})

test('o perfil errado reprova a retomada mesmo com fps alto e uma rede contraditória não a comprova', () => {
  for (const wrong of [false, true]) {
    const r = edgeReport([trial(1), trial(2, (_, release) => {
      if (wrong) release.failures.push('wrong-profile')
      else release.networkWindow.missing = ['bandwidth']
    }), trial(3)])
    const { B } = group(r, 'start')
    assert.equal(B.requirements.recovery, wrong ? 'reprovado' : 'inconclusivo')
    assert.equal(B.resumeMs.count, 2)
    assert.equal(B.resumeMs[wrong ? 'failed' : 'inconclusive'], 1)
  }
})

const pilotMs = 60000 + 9000 + 60000
function pilotTrial(id, modify = () => {}, edit = () => {}) {
  const t = trial(id, (cold, release, meta) => {
    edit(cold, release)
    cold.limitedJoin[1].concealedSamples = 640
    meta.params.push({ Name: 'KEEP_TEST_AUDIO_PILOT', Value: '1' })
  })
  const row = role => ({ internalOnly: true, continuityPilot: 'internal-opus', physicalOutputVerified: false,
    role, verdict: 'aprovado', complete: true, uncertainAudio: false, sampleRate: 48000, observedMs: pilotMs,
    counterWindowMs: pilotMs, audioPackets: pilotMs / 20, packetsLost: -1, concealedSamples: 8,
    gaps: 0, gapSamples: 0, playedSamples: pilotMs * 48,
    maxGapSamples: 0, maxGapMs: 0, unknown: secret })
  const blocks = [[row('A'), row('B')]]
  modify(blocks)
  t.log = [edge({ boot: true, audioPilot: 'internal-opus' }), ...blocks.map(audioPilot => edge({ audioPilot })), t.log].join('\n')
  return t
}

test('internal pilot is recorded once per trial, preserving gaps even in reference mode', () => {
  const t = pilotTrial(1, ([[, b]]) => Object.assign(b, { gaps: 1, gapSamples: 4800, playedSamples: pilotMs * 48 - 4800,
    maxGapSamples: 4800, maxGapMs: 100, verdict: 'reprovado' }))
  const { runs: [r], groups } = edgeReport([t])
  assert.equal(r.test, 'ok')
  assert.deepEqual(r.failures, ['audio-pilot'])
  assert.equal(r.audioPilot.A.packetsLost, -1)
  assert.equal(r.audioPilot.A.verdict, 'aprovado')
  assert.equal(r.audioPilot.B.verdict, 'reprovado')
  assert.equal(r.audioPilot.B.maxGapSamples, 4800)
  assert.equal(r.phases[0].B.window.concealedSamples, 640)
  assert.equal(JSON.stringify(r).includes(secret), false)
  assert.equal(groups[0].B.requirements.audio, 'inconclusivo')
})

test('missing, repeated, incomplete and inconsistent internal audio cannot pass', () => {
  const invalid = [blocks => blocks.pop(), blocks => blocks.push(blocks[0]),
    ([[, b]]) => { b.role = 'A' }, ([[, b]]) => { b.complete = false },
    ([[, b]]) => { b.physicalOutputVerified = true }, ([[, b]]) => { b.playedSamples = 4 },
    ([[, b]]) => { b.concealedSamples = null }, ([[, b]]) => { b.observedMs = 1 }]
  const { runs } = edgeReport(invalid.map((fn, i) => pilotTrial(i, fn)))
  for (const r of runs) {
    assert.ok(r.failures.includes('inconclusive-audio-pilot'))
    assert.equal(r.audioPilot.B.verdict, 'inconclusivo')
  }
  const normal = edgeReport([trial(90)]).runs[0]
  assert.equal(normal.audioPilot, undefined)
  assert.deepEqual(normal.failures, [])
})

test('o piloto cobre todo o intervalo positivo de contadores de cada receptor', () => {
  const observedMs = pilotMs + 1
  for (const counterWindowMs of [undefined, null, 0, -1, '129001', observedMs + 0.001, 142309.6, observedMs, pilotMs]) {
    const report = edgeReport([pilotTrial(1, ([[, b]]) => {
      Object.assign(b, { playedSamples: observedMs * 48, observedMs, counterWindowMs })
    })])
    const { A, B } = report.runs[0].audioPilot
    const valid = counterWindowMs === observedMs || counterWindowMs === pilotMs
    assert.equal(B.complete, valid, String(counterWindowMs))
    assert.equal(B.verdict, valid ? 'aprovado' : 'inconclusivo')
    assert.equal(A.verdict, 'aprovado')
  }
  const failed = edgeReport([pilotTrial(1, ([[, b]]) => Object.assign(b, { counterWindowMs: null,
    gaps: 1, gapSamples: 4800, playedSamples: pilotMs * 48 - 4800, maxGapSamples: 4800, maxGapMs: 100 }))])
  assert.equal(failed.runs[0].audioPilot.B.verdict, 'reprovado')
})

test('o piloto não aceita áudio e contadores truncados juntos, mesmo sem lacunas', () => {
  for (const counterWindowMs of [1000, 120000, 128999.99]) {
    const report = edgeReport([pilotTrial(1, ([[, b]]) => {
      const observedMs = Math.ceil(counterWindowMs)
      Object.assign(b, { playedSamples: observedMs * 48, audioPackets: Math.ceil(observedMs / 20), observedMs, counterWindowMs })
    })])
    const { A, B } = report.runs[0].audioPilot
    assert.equal(A.verdict, 'aprovado')
    assert.equal(B.verdict, 'inconclusivo', String(counterWindowMs))
    assert.equal(B.complete, false)
    assert.ok(report.runs[0].failures.includes('inconclusive-audio-pilot'))
  }
})

test('o mínimo do piloto soma a primeira janela estável e as fases visíveis de cada receptor', () => {
  const data = [
    pilotTrial(1, undefined, (cold, release) => {
      cold.continuity[1].visibleMs = 66500
      release.continuity[1].visibleMs = 69000.00000000001
      release.continuity[0].visibleMs = 69012
    }),
    pilotTrial(2, undefined, (cold, release) => {
      delete cold.limitedJoin[0].stable.visibleMs
      delete release.continuity[1].visibleMs
    })
  ]
  const { runs: [offset, missing] } = edgeReport(data)
  assert.equal(offset.audioPilot.A.verdict, 'inconclusivo')
  assert.equal(offset.audioPilot.B.verdict, 'aprovado')
  assert.equal(missing.audioPilot.A.verdict, 'inconclusivo')
  assert.equal(missing.audioPilot.B.verdict, 'inconclusivo')
})

test('startup estimates retain signed uncertainty without substituting for a measured gap', () => {
  const t = pilotTrial(4, ([[a, b]]) => {
    Object.assign(a, { preRollMs: 5400, firstSignalMs: 105, firstVisibleMs: 130,
      audioStartMinMs: -55, audioStartMaxMs: 15, audioStartDelayMs: -25, startupVerdict: 'aprovado' })
    Object.assign(b, { audioStartMinMs: 55, audioStartMaxMs: 145, startupVerdict: 'aprovado' })
  })
  const { runs: [{ audioPilot }] } = edgeReport([t])
  assert.equal(audioPilot.A.audioStartDelayMs, -25)
  assert.equal(audioPilot.A.startupVerdict, 'aprovado')
  assert.equal(audioPilot.B.startupVerdict, 'inconclusivo')
  assert.equal(audioPilot.B.verdict, 'aprovado')
})

test('canceled probe slots are accounted separately from accepted bytes', () => {
  const t = trial(6)
  const line = (event, queueBytes) => 'EDGE-ROUTE ' + JSON.stringify({ side: 'host', generation: 2, event, queueBytes })
  t.log += '\n' + line('probe-finish', 34000) + '\n' + line('probe-unsent', 8141)
  const r = edgeReport([t]).runs[0]
  assert.equal(r.probeUnsentBytes[2], 8141)
  assert.equal(r.probeBytes[2], 34000)
})

test('transport timestamps stay local and a missing comparison cannot establish continuity', () => {
  const report = edgeReport([1, 2, 3].map(id => trial(id, cold => {
    Object.assign(cold.continuity[1], { staleNative: 2, unverifiedNative: 1, rtpTimestamp: 1234567890 })
    Object.assign(cold.limitedJoin[1].stable, { staleNative: 1, unverifiedNative: 1 })
  })))
  const B = report.runs[0].phases[0].B
  assert.equal(B.continuity.staleNative, 2)
  assert.equal(B.continuity.unverifiedNative, 1)
  assert.equal(B.window.staleNative, 1)
  assert.equal(B.window.unverifiedNative, 1)
  assert.equal(B.continuity.incomplete, true)
  assert.equal(B.window.incomplete, true)
  assert.equal(group(report, 'start').B.resumeMs.count, 0)
  assert.ok(!JSON.stringify(report).includes('1234567890'))
})

function deviceTrial(id, edit = () => {}) {
  return trial(id, (cold, release, meta) => {
    meta.params.push({ Name: 'KEEP_TEST_DEVICE', Value: 'light' }, { Name: 'KEEP_TEST_KBPS', Value: '40000' })
    for (const phase of [cold, release]) {
      phase.networkWindow.config.kbps = 40000
      phase.deviceWindow = { mode: 'light', active: phase === cold, atMs: phase === cold ? 15 : 61000,
        api: 'native', checks: 118, conflicts: 0, delayed: 0, pending: 0, maxHeldMs: 0, complete: true, path: secret }
    }
    edit(cold, release, meta)
  })
}

test('device evidence is sanitized and both phases must be independently confirmed', () => {
  const { runs } = edgeReport([deviceTrial(1), deviceTrial(2, cold => { delete cold.deviceWindow }),
    deviceTrial(3, (_, release) => { release.deviceWindow.checks = 0 }),
    deviceTrial(4, cold => { cold.deviceWindow.complete = false }),
    deviceTrial(5, (_, release) => { release.deviceWindow.api = secret }),
    deviceTrial(6, (_, release, meta) => { meta.params.find(p => p.Name === 'KEEP_TEST_DEVICE').Value = secret })])
  assert.equal(runs[0].params.KEEP_TEST_DEVICE, 'light')
  assert.equal(runs[0].incomplete, false)
  assert.equal(runs[0].phases[1].deviceWindow.atMs, 61000)
  for (const run of runs.slice(1)) assert.equal(run.incomplete, true)
  assert.equal(runs[1].phases[0].inconclusive, true)
  assert.equal(runs[2].phases[1].inconclusive, true)
  assert.equal(JSON.stringify(runs).includes(secret), false)
})

test('device recovery needs an isolated link and proof of a light window on B', () => {
  for (const edit of [
    cold => { delete cold.networkWindow },
    cold => { cold.networkWindow.config.kbps = 3500 },
    cold => { cold.limitedJoin[1].height = 1080; cold.failures = ['wrong-profile'] },
    cold => { cold.limitedJoin[1].height = 1080 },
  ]) {
    const report = edgeReport([1, 2, 3].map(i => deviceTrial(i, edit)))
    const { A, B } = group(report, 'start')
    assert.equal(B.requirements.recovery, 'inconclusivo')
    assert.equal(B.resumeMs.inconclusive, 3)
    assert.equal(B.resumeMs.count, 0)
    assert.equal(A.requirements.cadence, 'aprovado')
  }
  const other = edgeReport([1, 2, 3].map(i => deviceTrial(i, cold => {
    cold.limitedJoin[0].height = 540
    cold.failures = ['wrong-profile']
  })))
  assert.equal(group(other, 'start').B.resumeMs.count, 3)
})

test('three restored viewers without proof of exposure cannot establish recovery', () => {
  const report = edgeReport([1, 2, 3].map(i => deviceTrial(i, cold => { delete cold.deviceWindow })))
  const { A, B } = group(report, 'start')
  assert.equal(B.requirements.recovery, 'inconclusivo')
  assert.deepEqual(B.resumeMs, { count: 0, failed: 0, inconclusive: 3, median: null, p95: null, max: null })
  assert.equal(A.requirements.cadence, 'aprovado')
  assert.ok(report.runs.every(run => run.phases[1].deviceWindow.complete))
})

test('device release must follow installation by at least the measured stable window on B', () => {
  const report = edgeReport([deviceTrial(1, (_, release) => { release.deviceWindow.atMs = 1 }),
    deviceTrial(2, (_, release) => { release.deviceWindow.atMs = 60014 }),
    deviceTrial(3, (cold, release) => {
      cold.limitedJoin[1].stable.visibleMs = cold.limitedJoin[1].elapsed = 60250
      release.deviceWindow.atMs = 60264
    })])
  assert.ok(report.runs.every(run => run.incomplete))
  const { B } = group(report, 'start')
  assert.equal(B.requirements.recovery, 'inconclusivo')
  assert.equal(B.resumeMs.inconclusive, 3)
  assert.equal(B.resumeMs.p95, null)
  const valid = edgeReport([1, 2, 3].map(i => deviceTrial(i, (_, release) => {
    release.deviceWindow.atMs = 60015
  })))
  assert.equal(group(valid, 'start').B.requirements.recovery, 'aprovado')
})

test('missing exposure removes only that success from p95 and preserves an observed late return', () => {
  const report = edgeReport([deviceTrial(1), deviceTrial(2, (cold, release) => {
    cold.deviceWindow.complete = false
    release.recovery.resumeMs = 28000
  }), deviceTrial(3, (cold, release) => {
    delete cold.deviceWindow
    release.recovery.resumeMs = 31000
  })])
  const { B } = group(report, 'start')
  assert.equal(B.requirements.recovery, 'reprovado')
  assert.deepEqual(B.resumeMs, { count: 1, failed: 1, inconclusive: 1, median: 9000, p95: 9000, max: 9000 })
})

test('orphan device observations never join the ordinary network group', () => {
  const trials = [1, 2, 3].map(i => deviceTrial(i, (_, release, meta) => {
    meta.params = meta.params.filter(p => p.Name !== 'KEEP_TEST_DEVICE')
  }))
  const report = edgeReport([...trials, trial(4)])
  for (const run of report.runs.slice(0, 3)) {
    assert.equal(run.incomplete, true)
    assert.ok(run.failures.includes('invalid-metadata'))
  }
  assert.deepEqual(group(report, 'start').runs, [4])
})

test('explicitly unproven exposure and inconsistent decoder holds override a positive raw flag', () => {
  const report = edgeReport([1, 2, 3].map(i => deviceTrial(i, (cold, release, meta) => {
    meta.params.find(p => p.Name === 'KEEP_TEST_DEVICE').Value = 'slow-decoder'
    cold.deviceWindow.mode = release.deviceWindow.mode = 'slow-decoder'
    Object.assign(cold.deviceWindow, { api: 'delayed', delayed: 1, pending: i === 2 ? 1 : 0,
      maxHeldMs: i === 1 ? 0.01 : 145 })
    if (i === 3) cold.failures.push('inconclusive-device-window')
  })))
  assert.ok(report.runs.every(run => !run.phases[0].deviceWindow.complete))
  assert.equal(group(report, 'start').B.resumeMs.inconclusive, 3)
})

test('o retorno só é creditado após a prova de rede e uma janela leve na mesma execução', () => {
  for (const edit of [
    cold => { delete cold.networkWindow },
    cold => { cold.networkWindow.config.rtt = 0 },
    cold => { cold.networkWindow.complete = false },
    cold => { cold.failures.push('inconclusive-network-window') },
    cold => { cold.limitedJoin[1].stable.visibleMs = 1 },
    cold => { cold.limitedJoin[1].height = 1080 },
    cold => { cold.continuity[1].incomplete = true }
  ]) {
    const report = edgeReport([1, 2, 3].map(id => trial(id, edit)))
    const { A, B } = group(report, 'start')
    assert.equal(B.requirements.recovery, 'inconclusivo', String(edit))
    assert.deepEqual(B.resumeMs, { count: 0, failed: 0, inconclusive: 3, median: null, p95: null, max: null })
    assert.equal(A.requirements.cadence, 'aprovado')
    assert.equal(B.requirements.cadence, 'aprovado')
  }
})

test('aceita um defeito exclusivo de A como isolado e mantém atrasos comprovados mesmo sem exposição', () => {
  const report = edgeReport([trial(1, cold => {
    cold.limitedJoin[0].height = 540
    cold.failures.push('peer-A-lost-FHD', 'incomplete-coverage')
  }), trial(2, (cold, next) => {
    delete cold.networkWindow
    next.recovery.resumeMs = 28000
  }), trial(3, (cold, next) => {
    delete cold.networkWindow
    next.recovery.resumeMs = 31000
  })])
  assert.equal(group(report, 'limitedJoin').A.requirements.continuity, 'reprovado')
  assert.equal(group(report, 'start').B.requirements.recovery, 'reprovado')
  assert.deepEqual(group(report, 'start').B.resumeMs,
    { count: 1, failed: 1, inconclusive: 1, median: 9000, p95: 9000, max: 9000 })
})

test('a declaração de exposição sozinha não prova o tráfego nem a duração do limite', () => {
  for (const bad of [
    { sentPackets: 0 }, { sentBytes: 0 }, { cappedPackets: 0 },
    { limitedMs: 59000 }, { cappedMs: 59000 }, { elapsedMs: 1, limitedMs: 1, cappedMs: 1 },
    { sentBytes: undefined }, { sentPackets: undefined }, { cappedMs: undefined },
    { socketErrors: 1 }, { returnPath: { cancelledPackets: 1 } }
  ]) {
    const report = edgeReport([1, 2, 3].map(id => trial(id, cold => Object.assign(cold.networkWindow, bad))))
    assert.ok(report.runs.every(run => !run.phases[0].networkWindow.complete), JSON.stringify(bad))
    assert.equal(group(report, 'limitedJoin').B.requirements.cadence, 'inconclusivo')
    assert.equal(group(report, 'start').B.resumeMs.inconclusive, 3)
  }
  const valid = edgeReport([1, 2, 3].map(id => trial(id, cold => {
    // Network snapshots and the browser callback use different clocks.
    Object.assign(cold.networkWindow, { elapsedMs: 59997, limitedMs: 59997, cappedMs: 59997 })
  })))
  assert.equal(group(valid, 'start').B.requirements.recovery, 'aprovado')
})

function hotTrial(id, edit = () => {}) {
  const meta = metadata(id)
  for (const p of meta.params) if (['KEEP_ROUTE_ONLY', 'KEEP_TEST_COLD'].includes(p.Name)) p.Value = '0'
  meta.params.push({ Name: 'KEEP_TEST_RECOVERY_MS', Value: '60000' })
  const start = phase(false), light = phase(true), auto = phase(false), loss = phase(true), recovered = phase(false)
  delete start.released
  delete start.recovery
  for (const row of [light, loss]) {
    row.results = row.limitedJoin
    delete row.limitedJoin
  }
  light.phase = 'light'
  auto.phase = 'auto'
  loss.phase = 'loss'
  loss.playerDrops = 7
  loss.networkWindow = phase(false).networkWindow
  recovered.phase = 'recovered'
  const rows = [start, light, auto, loss, recovered]
  edit(rows, meta)
  return { log: [...rows.map(edge), passed].join('\n'), metadata: meta }
}

test('A cobre a espera e o minuto de B sem exigir a mesma hora de coleta', () => {
  for (const visibleMs of [60164.3, 82234.99, 82235, 82285.4]) {
    const report = edgeReport([1, 2, 3].map(id => trial(id, (_, release) => {
      release.recovery = { complete: true, resumeMs: 21891.5, sustainedMs: 60343.5 }
      release.results[0].stable.visibleMs = 60164.3
      release.results[1].stable.visibleMs = 60164.1
      release.continuity[0].visibleMs = visibleMs
      release.continuity[1].visibleMs = 82258.7
    })))
    const { A, B } = group(report, 'start')
    assert.equal(A.requirements.continuity, visibleMs < 82235 ? 'inconclusivo' : 'aprovado')
    assert.equal(A.requirements.cadence, 'aprovado')
    assert.equal(B.requirements.recovery, 'aprovado')
    assert.equal(B.resumeMs.count, 3)
    assert.equal(report.runs[0].incomplete, visibleMs < 82235)
  }
})

test('B cobre espera e duração sustentada em retomadas frias e de dispositivo', () => {
  for (const make of [trial, deviceTrial]) {
    const report = edgeReport([60001, 68999.999, 68999.99999999999, 69000].map((visibleMs, id) =>
      make(id, (_, release) => { release.continuity[1].visibleMs = visibleMs })))
    const { A, B } = group(report, 'start')
    assert.equal(A.requirements.continuity, 'aprovado')
    assert.equal(B.requirements.continuity, 'inconclusivo')
    assert.equal(B.requirements.recovery, 'inconclusivo')
    assert.deepEqual(B.resumeMs, { count: 2, failed: 0, inconclusive: 2, median: 9000, p95: 9000, max: 9000 })
  }
})

test('queda e retomada têm coberturas próprias, inclusive após perda de fragmentos', () => {
  const report = edgeReport([1, 2, 3].map(id => hotTrial(id, ([start, light, auto, loss, recovered]) => {
    for (const row of [start, light, loss]) {
      for (const c of row.continuity) c.visibleMs = 60000
    }
    // A volta ao RTP pode terminar dentro da janela estável.
    light.continuity[1].returnMs = 170
    if (id === 1) delete light.continuity[1].visibleMs
    if (id === 2) loss.continuity[1].visibleMs = 59999
    if (id === 3) {
      auto.continuity[1].visibleMs = 60000
      recovered.continuity[0].visibleMs = 60000
    }
  })))
  assert.equal(group(report, 'start').B.requirements.continuity, 'aprovado')
  assert.equal(group(report, 'light').B.requirements.flash, 'inconclusivo')
  assert.equal(group(report, 'light').B.returnMs.count, 2)
  assert.equal(group(report, 'auto').B.resumeMs.inconclusive, 2)
  assert.equal(group(report, 'recovered').B.resumeMs.inconclusive, 1)
  assert.equal(group(report, 'recovered').A.requirements.continuity, 'inconclusivo')
})

test('cobertura incompleta não apaga lacuna, flash ou retomada tardia medidos', () => {
  const report = edgeReport([1, 2, 3].map(id => trial(id, (cold, release) => {
    Object.assign(cold.continuity[1], { visibleMs: 59999, flashFrames: 1, maxGapMs: 250 })
    release.recovery.resumeMs = 31000
  })))
  const { B } = group(report, 'limitedJoin')
  assert.equal(B.requirements.continuity, 'reprovado')
  assert.equal(B.requirements.flash, 'reprovado')
  assert.equal(group(report, 'start').B.resumeMs.failed, 3)
})

test('a queda de banda e a perda no player precisam de provas próprias para cada recuperação', () => {
  const report = edgeReport([hotTrial(1), hotTrial(2, rows => { rows[1].networkWindow.limitedMs = 0 }),
    hotTrial(3, rows => { rows[3].playerDrops = 0 })])
  assert.equal(group(report, 'start').B.requirements.recovery, undefined)
  for (const phase of ['auto', 'recovered']) {
    const { A, B } = group(report, phase)
    assert.equal(A.requirements.cadence, 'aprovado')
    assert.equal(B.requirements.recovery, 'inconclusivo')
    assert.deepEqual(B.resumeMs, { count: 2, failed: 0, inconclusive: 1, median: 9000, p95: 9000, max: 9000 })
  }
})

test('uma fase liberada ainda pode ter teto, perdas, reordenação, variação e upload', () => {
  function residual(mode, change) {
    return [1, 2, 3].map(id => (mode === 'start'
      ? trial(id, (cold, next, meta) => expose([cold, next], meta))
      : hotTrial(id, expose)))
    function expose(rows, meta) {
      for (const [name, value] of Object.entries({ OPEN_KBPS: 15000, LOSS_EVERY: 100,
        REORDER_EVERY: 40, JITTER_MS: 10, UPLOAD_KBPS: 2000 })) {
        meta.params.push({ Name: 'KEEP_TEST_' + name, Value: String(value) })
      }
      for (const row of rows) {
        const w = row.networkWindow
        Object.assign(w.config, { openKbps: 15000, lossEvery: 100, reorderEvery: 40, jitterMs: 10, uploadKbps: 2000 })
        Object.assign(w, { cappedMs: w.elapsedMs, cappedPackets: 10000,
          forcedLosses: { data: 30 }, reordered: { video: 15 }, jitterAbove: 42, jitterBelow: 29,
          uploadBytes: 20000, uploadOffers: 10, uploadBusyBytes: 0 })
        if (row.phase === mode) Object.assign(w, change)
      }
    }
  }
  for (const phase of ['start', 'auto']) {
    const { B } = group(edgeReport(residual(phase)), phase)
    assert.equal(B.requirements.recovery, 'aprovado')
    for (const change of [{ cappedMs: 0 }, { limitedMs: 60000 }, { forcedLosses: {} },
      { reordered: { video: 0 } }, { jitterBelow: 0 }, { uploadOffers: 0 }]) {
      const { B } = group(edgeReport(residual(phase, change)), phase)
      assert.equal(B.requirements.recovery, 'inconclusivo', JSON.stringify(change))
      assert.equal(B.resumeMs.inconclusive, 3)
    }
  }
})

test('perda e retenção limitadas exigem prova do efeito e da retirada em cada fase', () => {
  function exercise(change) {
    const trials = [1, 2, 3].map(id => trial(id, (cold, next, meta) => {
      for (const [name, value] of Object.entries({ IMPAIRMENT: 'limited', LOSS_EVERY: '100', REORDER_EVERY: '40' })) {
        meta.params.push({ Name: 'KEEP_TEST_' + name, Value: value })
      }
      const zero = { video: 0, audio: 0, data: 0, other: 0 }
      const a = cold.networkWindow, b = next.networkWindow
      for (const w of [a, b]) Object.assign(w.config, { impairment: 'limited', lossEvery: 100, reorderEvery: 40 })
      Object.assign(a, { offered: { ...zero, video: 1000, audio: 201, other: 400 },
        forcedLosses: { ...zero, video: 12 }, held: { ...zero, audio: 20 },
        reordered: { ...zero, audio: 18 } })
      // Um pacote já retido pode chegar tarde na janela seguinte.
      Object.assign(b, { forcedLosses: { ...zero }, held: { ...zero }, reordered: { ...zero, audio: 1 } })
      change?.(a, b, meta)
    }))
    return edgeReport(trials)
  }
  const report = exercise()
  assert.equal(group(report, 'start').B.requirements.recovery, 'aprovado')
  assert.equal(report.runs[0].params.KEEP_TEST_IMPAIRMENT, 'limited')
  assert.equal(report.runs[0].phases[1].networkWindow.config.impairment, 'limited')
  assert.equal(report.runs[0].phases[1].networkWindow.reordered.audio, 1)
  assert.equal(group(exercise(a => { a.forcedLosses.video = 13 }), 'start').B.requirements.recovery, 'aprovado')
  for (const change of [a => { a.forcedLosses.video = 1 }, a => { a.forcedLosses.video = 14 },
    a => { delete a.offered }, a => { a.offered.video = 1.5 },
    a => { Object.assign(a.forcedLosses, { video: 0, other: 12 }) },
    a => { Object.assign(a.held, { audio: 0, other: 20 }) },
    a => { Object.assign(a.reordered, { audio: 0, other: 18 }) },
    a => { a.forcedLosses.video = 0 }, a => { a.held.audio = 0 }, a => { a.reordered.audio = 0 },
    (_, b) => { b.forcedLosses.data = 1 }, (_, b) => { b.held.audio = 1 },
    (_, b) => { delete b.held.audio }, (_, b) => { delete b.forcedLosses }, (_, b) => { delete b.config.impairment },
    (_, b) => { b.config.impairment = secret }, (a, b, m) => { m.params = m.params.filter(p => p.Name !== 'KEEP_TEST_IMPAIRMENT') }]) {
    const changed = exercise(change)
    assert.equal(group(changed, 'start').B.requirements.recovery, 'inconclusivo', String(change))
    assert.equal(JSON.stringify(changed).includes(secret), false)
  }
})

test('um registro de rede não agrupa sem o respectivo simulador no manifesto', () => {
  const data = [1, 2, 3].map(id => hotTrial(id, (_, meta) => {
    meta.params = meta.params.filter(p => !['KEEP_TEST_NET', 'KEEP_TEST_RTT_MS'].includes(p.Name))
  }))
  const report = edgeReport(data)
  assert.equal(report.groups.length, 0)
  assert.ok(report.runs.every(r => r.failures.includes('invalid-metadata')))
})

test('a fase livre dispensa disputa sem teto e preserva um erro de rede registrado', () => {
  for (const reason of ['invalid-network-rate', 'invalid-loss-count', 'test-net-udp-failure']) {
    const report = edgeReport([1, 2, 3].map(id => trial(id, (cold, next, meta) => {
      meta.params.push({ Name: 'KEEP_TEST_UPLOAD_KBPS', Value: '2000' })
      cold.networkWindow.config.uploadKbps = next.networkWindow.config.uploadKbps = 2000
      Object.assign(cold.networkWindow, { uploadBytes: 1500, uploadOffers: 0, uploadBusyBytes: 725.5 })
      if (id === 2) cold.failures.push(reason)
    })))
    assert.deepEqual(group(report, 'start').B.resumeMs,
      { count: 2, failed: 0, inconclusive: 1, median: 9000, p95: 9000, max: 9000 }, reason)
  }
})

test('mensagens de falha de exposição não viram êxito com contadores contraditórios', () => {
  const report = edgeReport([hotTrial(1, rows => { rows[1].failures = ['timeout-light'] }),
    hotTrial(2, rows => { rows[1].failures = ['wrong-profile'] }),
    hotTrial(3, rows => { rows[1].failures = ['unexpected-B-state-light'] }),
    hotTrial(4, rows => { rows[3].failures = ['missing-player-drops'] }),
    hotTrial(5, rows => { rows[3].playerDrops = 0.1 })])
  const next = phase => group(report, phase).B.resumeMs
  assert.equal(next('auto').inconclusive, 3)
  assert.equal(next('recovered').inconclusive, 2)
  assert.equal(next('auto').failed + next('recovered').failed, 0)
})
