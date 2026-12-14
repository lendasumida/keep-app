import test from 'node:test'
import assert from 'node:assert/strict'
import { collect, recoveryMs } from './keep-video.mjs'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

test('coleta recusa passagem anterior sem apagar evidências', t => {
  const dir = mkdtempSync(join(tmpdir(),'keep-sentinel-'))
  t.after(() => rmSync(dir,{recursive:true}))
  const path = join(dir,'out.h264')
  writeFileSync(path,'sentinela')
  assert.throws(() => collect(dir,'movimento-60',60),{code:'EEXIST'})
  assert.equal(readFileSync(path,'utf8'),'sentinela')
})

const series = Array.from({ length: 1501 }, (_, ms) => ({
  ms, ssim: ms < 1000 ? 0.9 : 0.99, idr: false
}))
test('recuperação sustentada independe de IDR', () => {
  assert.equal(recoveryMs(series, 0, 0.98), 1000)
  assert.equal(recoveryMs([], 0, 0.98), null)
})
test('lacuna, queda transitória e fim antecipado interrompem a janela', () => {
  assert.equal(recoveryMs(series.filter(f => f.ms !== 1200), 0, 0.98), null)
  assert.equal(recoveryMs(series.map(f => f.ms === 1200 ? {...f, ssim: 0} : f), 0, 0.98), null)
  assert.equal(recoveryMs(series.slice(0, -1), 0, 0.98), null)
})
