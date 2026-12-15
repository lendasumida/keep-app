import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { edgePairs } from './keep-edge-pairs.mjs'

const privateData = 'internal.example.invalid/path'
function setResume(release, ms) {
  release.recovery.resumeMs = ms
  for (const point of release.continuity) point.visibleMs = ms + release.recovery.sustainedMs
}

function trial(n, arm, rtt = 60, change = () => {}) {
  const text = n % 2 === 0
  const first = [1, 2, 5, 6, 9, 10].includes(n) ? 'ref' : 'exp'
  const order = n * 4 + (arm === first ? 0 : 1) + (rtt === 100 ? 2 : 0)
  const params = { KEEP_SAMPLE_MS: '60000', KEEP_ROUTE_ONLY: '1', KEEP_TEST_COLD: '1', KEEP_TEST_GOP: '1',
    KEEP_TEST_RTT_MS: String(rtt), KEEP_TEST_NET: '1', KEEP_TEST_PROBE: arm === 'ref' ? '0' : '1',
    KEEP_TEST_PREPARE: '1', KEEP_TEST_CAPACITY: '1', KEEP_TEST_EVENTS: privateData,
    ...(text && { KEEP_TEST_PATTERN: 'text' }) }
  const meta = { app: 'a'.repeat(40), scripts: 'b'.repeat(40), player: 'c'.repeat(40),
    exe: 'd'.repeat(64), sha256: { [privateData]: 'e'.repeat(64) },
    start: new Date(1700000000000 + order * 200000).toISOString(), cold: '1', rtt: String(rtt), len: '60000' }
  function phase(cold) {
    const stats = { visibleMs: 60000, maxGapMs: 50, gapsAtLeast250: 0, nativeMissed: 0,
      incomplete: false, fallbackCount: 0, hiddenMainCount: 0, switches: 1, switchesPerMinute: 1,
      firstFrameMs: 8, joinMs: cold ? 1090 : null, peakPlayableMs: 12, flashFrames: 0 }
    const viewer = fps => ({ pair: 'host/srflx', height: fps === 60 ? 1080 : 540,
      fps, presentedFps: fps - 0.25, stable: { ...stats } })
    return { phase: cold ? 'limitedJoin' : 'start', peakReservedKbps: 44000,
      continuity: [{ ...stats }, { ...stats }], failures: [],
      networkWindow: { complete: true, elapsedMs: 60000, sentPackets: 123, sentBytes: 12345678,
        cappedMs: cold ? 60000 : 0, limitedMs: cold ? 60000 : 0, cappedPackets: cold ? 123 : 0,
        config: { kbps: 3500, openKbps: null, rtt, jitterMs: 0, lossEvery: 0, reorderEvery: 0,
          reorderMs: 15, uploadKbps: 0, uploadPeriodMs: 1000, uploadMs: 150 } },
      ...(cold ? { limitedJoin: [viewer(60), viewer(30)] } : { results: [viewer(60), viewer(60)],
        released: true, recovery: { complete: true, resumeMs: arm === 'ref' ? 11000 : n * 1000, sustainedMs: 60000 } }) }
  }
  const cold = phase(true), release = phase(false)
  setResume(release, release.recovery.resumeMs)
  change({ cold, release, params, meta })
  const lines = ['EDGE-ICE A Host/Host generation=7', 'EDGE-ICE B Host/Srflx generation=4',
    privateData + '/' + order, 'EDGE ' + JSON.stringify(cold), 'EDGE ' + JSON.stringify(release),
    'test result: ok. 1 passed; 0 failed']
  if (arm === 'exp') lines.unshift('EDGE-ROUTE {"event":"probe-finish","generation":4,"queueBytes":843,"side":"host"}')
  meta.params = Object.entries(params).map(([Name, Value]) => ({ Name, Value }))
  return { label: 'ac-' + arm + '-' + (text ? 't' : 'm') + rtt + '-' + n,
    log: Buffer.from(lines.join('\n'), 'utf16le'), metadata: Buffer.from(JSON.stringify(meta)) }
}

function sample(rtt = 60) {
  return Array.from({ length: 10 }, (_, i) => [trial(i + 1, 'ref', rtt), trial(i + 1, 'exp', rtt)]).flat()
}

test('ordena inícios reais por conteúdo e separa os dois RTTs sem expor dados privados', () => {
  const report = edgePairs([...sample(60), ...sample(100)].reverse(), 'ac')
  for (const rtt of [60, 100]) {
    const s = report.byRtt[rtt]
    assert.equal(s.matched, 10)
    assert.equal(s.alternating, true)
    assert.equal(s.complete, true)
    assert.deepEqual(s.pairs.map(p => p.first), ['ref', 'ref', 'exp', 'exp', 'ref', 'ref', 'exp', 'exp', 'ref', 'ref'])
    assert.deepEqual(s.exp.resumeMs, { count: 10, failed: 0, inconclusive: 0, median: 5500, p95: 10000, worst: 10000 })
    assert.deepEqual(s.delta.resumeMs, { count: 10, missing: 0, median: -5500, p95: -1000, worst: -1000 })
    assert.equal(s.ref.limitedJoin.B.joinMs.median, 1090)
    assert.equal(s.exp.limitedJoin.B.presentedFps.worst, 29.75)
    assert.equal(s.exp.start.A.decodedFps.worst, 60)
    assert.equal(s.exp.start.B.peakPlayableMs.median, 12)
    assert.equal(s.exp.start.B.switchesPerMinute.median, 1)
    assert.equal(s.exp.probeBytes.B.median, 843)
    assert.equal(s.ref.probeBytes.B.count, 0)
    assert.equal(s.delta.probeBytes.B.missing, 10)
  }
  assert.deepEqual(report.version.app, 'a'.repeat(40))
  assert.doesNotMatch(JSON.stringify(report), /internal|unsafe|srflx|2023-|generation|audioStart|syncMs/)
})


test('a distribuição só credita o minuto sustentado e separa falha observada de lacuna de evidência', () => {
  const rows = sample()
  rows[1] = trial(1, 'exp', 60, ({ release }) => setResume(release, 30000))
  rows[3] = trial(2, 'exp', 60, ({ release }) => setResume(release, 30001))
  rows[5] = trial(3, 'exp', 60, ({ release }) => { release.recovery.sustainedMs = 59999 })
  rows[7] = trial(4, 'exp', 60, ({ release }) => { release.results[1].presentedFps = 56.9 })
  rows[9] = trial(5, 'exp', 60, ({ cold }) => { delete cold.networkWindow })
  rows[11] = trial(6, 'exp', 60, ({ release }) => { delete release.recovery })
  rows[13] = trial(7, 'exp', 60, ({ cold }) => {
    cold.continuity[1].flashFrames = 3
    cold.continuity[1].maxGapMs = 250
    cold.continuity[1].gapsAtLeast250 = 1
    cold.failures.push('visible-gap', 'flashed-FHD-on-limited-link')
  })
  rows[18] = trial(10, 'ref', 60, ({ release }) => { release.failures.push('late-resume-start') })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.complete, false)
  assert.deepEqual(s.exp.resumeMs, { count: 5, failed: 3, inconclusive: 2, median: 9000, p95: 30000, worst: 30000 })
  assert.equal(s.ref.resumeMs.failed, 1)
  assert.equal(s.exp.limitedJoin.B.flashFrames.worst, 3)
  assert.equal(s.exp.limitedJoin.B.maxGapMs.worst, 250)
  assert.equal(s.exp.start.B.presentedFps.worst, 56.9)
  assert.deepEqual(s.delta.resumeMs, { count: 4, missing: 6, median: -2500, p95: 19000, worst: 19000 })
  assert.equal(s.exp.flashAttempts, 1)
  assert.equal(s.exp.gapAttempts, 1)
  assert.equal(s.exp.failedAttempts, 4)
})

test('ausência de um braço não descarta evidência do outro nem cria delta', () => {
  const s = edgePairs([trial(2, 'ref'), trial(1, 'exp'), trial(1, 'ref')], 'ac').byRtt[60]
  assert.equal(s.matched, 1)
  assert.equal(s.ref.resumeMs.count, 2)
  assert.equal(s.exp.resumeMs.count, 1)
  assert.equal(s.delta.resumeMs.count, 1)
  assert.equal(s.complete, false)
  assert.equal(s.pairs[1].exp, 'missing')
  assert.equal(s.pairs[2].ref, 'missing')
})

test('não combina intervenções, taxas, manifestos, fontes, RTTs ou padrões divergentes', () => {
  for (const edit of [
    ({ meta }) => { meta.player = 'f'.repeat(40) },
    ({ meta }) => { meta.scripts = 'b'.repeat(39) + '1' },
    ({ meta }) => { meta.app = '0'.repeat(40) },
    ({ meta }) => { meta.exe = '0'.repeat(64) },
    ({ meta }) => { meta.sha256.other = '9'.repeat(64) },
    ({ params }) => { params.KEEP_TEST_PROBE = '0' },
    ({ params }) => { params.KEEP_TEST_WARM_RTP = '0' },
    ({ params }) => { params.KEEP_TEST_PATTERN = 'text' },
    ({ params }) => { params.KEEP_TEST_RTT_MS = '100' },
    ({ params }) => { params.KEEP_TEST_PREPARE = '0' },
    ({ params }) => { params.KEEP_TEST_COLD = '0' },
    ({ meta }) => { meta.rtt = '100' },
    ({ meta, params }) => { meta.len = params.KEEP_SAMPLE_MS = '20000' }
  ]) {
    const rows = sample()
    rows[1] = trial(1, 'exp', 60, edit)
    const s = edgePairs(rows, 'ac').byRtt[60]
    assert.equal(s.matched, 9, edit.toString())
    assert.equal(s.complete, false)
    assert.equal(s.delta.resumeMs.count, 9)
    assert.equal(s.pairs[0].exp, 'invalid')
  }
})

test('a alternância vem do início real por trecho e não dos nomes dos arquivos', () => {
  const rows = sample()
  rows[4] = trial(3, 'ref', 60, ({ meta }) => {
    meta.start = new Date(Date.parse(meta.start) - 400000).toISOString()
  })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.pairs[2].first, 'ref')
  assert.equal(s.alternating, false)
  assert.equal(s.complete, false)
  assert.equal(s.matched, 10)
})

test('a transição visível e a duração do processo também delimitam a independência', () => {
  for (const source of ['visible', 'libtest']) {
    const ref = trial(1, 'ref', 60, ({ cold, release }) => {
      if (source === 'visible') {
        cold.continuity[1].visibleMs = 65538
        release.continuity[1].visibleMs = 82258
      }
    })
    if (source === 'libtest') ref.log = Buffer.concat([ref.log,
      Buffer.from('; 0 ignored; 739 filtered out; finished in 151.95s\r\n', 'utf16le')])
    const at = Date.parse(JSON.parse(ref.metadata).start)
    const exp = delta => trial(1, 'exp', 60, ({ meta }) => { meta.start = new Date(at + delta).toISOString() })
    assert.equal(edgePairs([ref, exp(144000)], 'ac').byRtt[60].matched, 0, source)
    assert.equal(edgePairs([ref, exp(152000)], 'ac').byRtt[60].matched, 1, source)
  }
})

test('inícios simultâneos, cópias, sobreposição de minutos e índices repetidos perdem a independência', () => {
  for (const seconds of [0, 58, 119]) {
    const subset = [trial(1, 'ref'), trial(1, 'exp', 60, ({ meta }) => {
      meta.start = new Date(Date.parse(meta.start) - 200000 + seconds * 1000).toISOString()
    })]
    const s = edgePairs(subset, 'ac').byRtt[60]
    assert.equal(s.matched, 0)
    assert.equal(s.delta.resumeMs.count, 0)
    assert.equal(s.pairs[0].exp, 'invalid')
  }
  const copy = sample()
  copy[3].log = copy[1].log
  const s = edgePairs(copy, 'ac').byRtt[60]
  assert.equal(s.matched, 8)
  assert.equal(s.exp.resumeMs.count, 8)
  assert.equal(edgePairs([...sample(), trial(1, 'ref')], 'ac').byRtt[60].matched, 9)
})

test('uma versão diferente nos dois braços de um par não entra nas estatísticas da outra versão', () => {
  const rows = sample()
  for (const arm of ['exp', 'ref']) rows[arm === 'exp' ? 5 : 4] = trial(3, arm, 60, ({ meta }) => {
    meta.exe = '0'.repeat(64)
  })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.matched, 9)
  assert.equal(s.ref.resumeMs.count, 9)
  assert.equal(s.exp.resumeMs.count, 9)
})

test('um par sem manifesto correspondente fica inconclusivo sem esconder os outros', () => {
  const rows = sample()
  rows[3].metadata = Buffer.from('{')
  delete rows[5].metadata
  rows[7].metadata = Buffer.from('\ufeff' + rows[7].metadata.toString(), 'utf16le')
  rows[9].metadata = JSON.parse(rows[9].metadata)
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.matched, 8)
  assert.equal(s.complete, false)
  assert.equal(s.exp.resumeMs.count, 8)
})

test('não interpreta sinal ausente como zero nem rejeita valores negativos legítimos do delta', () => {
  const rows = sample()
  rows[5] = trial(3, 'exp', 60, ({ cold }) => { delete cold.continuity[1].flashFrames })
  rows[3] = trial(2, 'exp', 60, ({ cold }) => {
    cold.limitedJoin[1].presentedFps = 29
    cold.continuity[0].fallbackCount = 1
    cold.failures.push('peer-A-lost-FHD')
  })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.complete, false)
  assert.equal(s.exp.inconclusiveAttempts, 1)
  assert.equal(s.exp.affectedA, 1)
  assert.equal(s.exp.limitedJoin.B.flashFrames.missing, 1)
  assert.equal(s.delta.limitedJoin.B.presentedFps.worst, -0.75)
  assert.equal(s.delta.limitedJoin.B.presentedFps.p95, 0)
})

test('execuções incompletas contam como tentativas, sem fabricar uma recuperação', () => {
  const rows = sample()
  rows[1].log = Buffer.from('EDGE {"failure":"timeout-start"}\ntest result: FAILED')
  rows[3] = trial(2, 'exp', 60, ({ release }) => {
    release.results[1].stable.visibleMs = 59000
  })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.complete, false)
  assert.equal(s.exp.attempts, 10)
  assert.equal(s.exp.processFailed, 1)
  assert.equal(s.exp.resumeMs.count, 8)
  assert.equal(s.exp.resumeMs.inconclusive, 2)
  assert.equal(s.exp.resumeMs.failed, 0)
  assert.equal(s.delta.resumeMs.count, 8)
})

test('impede que um braço passivo com tráfego de sonda real conte como controle', () => {
  const rows = sample()
  rows[0].log = Buffer.concat([Buffer.from('EDGE-ROUTE {"event":"probe-finish","generation":7,"queueBytes":900,"side":"host"}\n', 'utf16le'), rows[0].log])
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.matched, 9)
  assert.equal(s.ref.attempts, 9)
  assert.equal(s.exp.attempts, 10)
})

test('o prefixo do recorte é literal e não permite nomes livres, curingas ou endereços', () => {
  for (const bad of ['.*', '22-', 'foo.bar', privateData, 'x'.repeat(49)]) {
    assert.throws(() => edgePairs([], bad))
  }
  const s = edgePairs([trial(1, 'exp'), trial(1, 'ref')], 'ac-v2').byRtt[60]
  assert.equal(s.ref.attempts, 0)
  assert.equal(s.exp.attempts, 0)
})

test('a CLI exige diretório e prefixo e não revela o caminho no erro nem na saída parcial', () => {
  const cli = fileURLToPath(new URL('./keep-edge-pairs.mjs', import.meta.url))
  const invoke = (...args) => spawnSync(process.execPath, [cli, ...args], { encoding: 'utf8' })
  for (const args of [[], [privateData, 'ac'], ['.', '.*']]) {
    const result = invoke(...args)
    assert.notEqual(result.status, 0)
    assert.equal(result.stderr, '')
    assert.deepEqual(JSON.parse(result.stdout), { error: 'invalid-pair-input' })
  }
  const empty = invoke('.', 'no-trials')
  assert.equal(empty.status, 0)
  assert.equal(JSON.parse(empty.stdout).byRtt[60].complete, false)
  assert.ok(!empty.stdout.includes(process.cwd()))
})

test('a ordem entre os braços não pode intercalar pares do mesmo trecho', () => {
  const rows = sample()
  rows[1] = trial(1, 'exp', 60, ({ meta }) => { meta.start = new Date(Date.parse(meta.start) + 1800000).toISOString() })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.matched, 10)
  assert.equal(s.alternating, false)
  assert.equal(s.complete, false)
})

test('os deltas individuais só existem se as duas retomadas sustentadas passaram', () => {
  const rows = [trial(1, 'exp'), trial(1, 'ref'), trial(2, 'ref'),
    trial(2, 'exp', 60, ({ release }) => setResume(release, 31000))]
  const { pairs } = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(pairs[0].deltaResumeMs, -10000)
  assert.equal(pairs[1].deltaResumeMs, null)
  assert.equal(pairs[1].exp, 'failed')
  assert.equal(pairs[2].deltaResumeMs, null)
})

test('retomada exige exposição limitada e tempo visível suficiente para a espera e o período sustentado', () => {
  for (const edit of [
    ({ cold }) => { cold.continuity[1].visibleMs = 59999 },
    ({ cold }) => { delete cold.continuity[1].visibleMs },
    ({ release }) => { release.continuity[1].visibleMs = 30000 },
    ({ release }) => { release.continuity[1].visibleMs = 60999.999 },
    ({ release }) => { delete release.continuity[1].visibleMs },
    ({ release }) => { release.recovery.sustainedMs = 60001 },
    ({ release }) => { release.results[1].stable.visibleMs = 61001 }
  ]) {
    const rows = sample()
    rows[1] = trial(1, 'exp', 60, edit)
    const s = edgePairs(rows, 'ac').byRtt[60]
    assert.equal(s.complete, false, edit.toString())
    assert.equal(s.exp.resumeMs.count, 9)
    assert.equal(s.exp.resumeMs.inconclusive, 1)
    assert.equal(s.exp.resumeMs.failed, 0)
    assert.equal(s.delta.resumeMs.count, 9)
    assert.equal(s.pairs[0].deltaResumeMs, null)
  }
})

test('arredondamento numérico na soma e o restante da janela observada não invalidam o minuto', () => {
  const rows = sample()
  rows[1] = trial(1, 'exp', 60, ({ release }) => { release.continuity[1].visibleMs = 60999.99999999999 })
  rows[3] = trial(2, 'exp', 60, ({ release }) => {
    release.recovery = { complete: true, resumeMs: 21891.5, sustainedMs: 60343.5 }
    release.continuity[0].visibleMs = 82285.4
    release.continuity[1].visibleMs = 82258.70000000298
    release.results[0].stable.visibleMs = 60164.3
    release.results[1].stable.visibleMs = 60164.10000000149
  })
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.complete, true)
  assert.equal(s.exp.resumeMs.count, 10)
  assert.equal(s.exp.resumeMs.worst, 21891.5)
})

test('ausência de prova sobre A não é ausência de queda nem invalida o relógio de B', () => {
  for (const key of ['fallbackCount', 'hiddenMainCount', 'switches', 'visibleMs']) {
    const rows = sample()
    rows[1] = trial(1, 'exp', 60, ({ cold }) => { delete cold.continuity[0][key] })
    rows[3] = trial(2, 'exp', 60, ({ release }) => { delete release.continuity[0][key] })
    const s = edgePairs(rows, 'ac').byRtt[60]
    assert.equal(s.complete, false, key)
    assert.equal(s.exp.inconclusiveAttempts, 2)
    assert.equal(s.exp.affectedA, null)
    assert.equal(s.exp.unverifiedA, 2)
    assert.equal(s.ref.affectedA, 0)
    assert.equal(s.exp.resumeMs.count, 10)
  }
})

test('o controle não pode emitir probe-finish nem com zero bytes', () => {
  const rows = sample()
  rows[0].log = Buffer.concat([Buffer.from('EDGE-ROUTE {"event":"probe-finish","generation":4,"queueBytes":0,"side":"host"}\n', 'utf16le'), rows[0].log])
  const s = edgePairs(rows, 'ac').byRtt[60]
  assert.equal(s.complete, false)
  assert.equal(s.matched, 9)
  assert.equal(s.pairs[0].ref, 'invalid')
})

test('a comparação exige GOP ativo em todas as entradas, inclusive em texto', () => {
  for (const n of [1, 2]) {
    for (const edit of [({ params }) => { delete params.KEEP_TEST_GOP }, ({ params }) => { params.KEEP_TEST_GOP = '0' }]) {
      const s = edgePairs([trial(n, 'ref', 60, edit), trial(n, 'exp', 60, edit)], 'ac').byRtt[60]
      assert.equal(s.matched, 0)
      assert.equal(s.pairs[n - 1].exp, 'invalid')
      assert.equal(s.pairs[n - 1].ref, 'invalid')
    }
  }
})

test('a cobertura de A inclui a espera de B, sem exigir que as amostras terminem juntas', () => {
  for (const visibleMs of [60164.3, 82234.9, 82235, 82285.4]) {
    const rows = sample(100)
    rows[3] = trial(2, 'exp', 100, ({ release }) => {
      release.recovery = { complete: true, resumeMs: 21891.5, sustainedMs: 60343.5 }
      release.results[0].stable.visibleMs = 60164.3
      release.results[1].stable.visibleMs = 60164.1
      release.continuity[0].visibleMs = visibleMs
      release.continuity[1].visibleMs = 82258.7
    })
    const s = edgePairs(rows, 'ac').byRtt[100]
    const covered = visibleMs >= 82235
    assert.equal(s.complete, covered, String(visibleMs))
    assert.equal(s.exp.unverifiedA, covered ? 0 : 1)
    assert.equal(s.exp.affectedA, covered ? 0 : null)
    assert.equal(s.exp.inconclusiveAttempts, covered ? 0 : 1)
    assert.equal(s.exp.resumeMs.count, 10)
    assert.equal(s.pairs[1].deltaResumeMs, 10891.5)
  }
})

test('decisão ou reserva de sonda sem envio também contamina o controle', () => {
  for (const record of [
    { event: 'probe-decision', generation: 4, outcome: 'Unknown covers=false elapsed=100' },
    { event: 'probe-unsent', generation: 7, queueBytes: 77051 },
    { event: 'probe-unsent', generation: 4, queueBytes: 0 }
  ]) {
    const rows = sample()
    const line = 'EDGE-ROUTE ' + JSON.stringify({ ...record, side: 'host' }) + '\n'
    rows[0].log = Buffer.concat([Buffer.from(line, 'utf16le'), rows[0].log])
    const s = edgePairs(rows, 'ac').byRtt[60]
    assert.equal(s.matched, 9, record.event)
    assert.equal(s.ref.attempts, 9)
    assert.equal(s.exp.attempts, 10)
    assert.deepEqual(s.pairs[0].issues, ['ref-active-control'])
    assert.equal(s.pairs[0].deltaResumeMs, null)
  }
})
