import test from 'node:test'
import assert from 'node:assert/strict'
import { compareRuns } from './keep-regression.mjs'

const a = {version:'A',source:'cena-1',captureWidth:1920,captureHeight:1080,
  requestedFps:60,receiver:'Chromium',receiverVersion:'150',route:'direct',
  viewers:1,capKbps:32000,windows:Array.from({length:3}, () =>
    ({status:'aprovada',codec:'video/H264',rtpPt:101,boundPt:101,width:1920,height:1080}))}
const b = {...a,version:'B',windows:a.windows.map(w => ({...w,rtpPt:120,boundPt:120}))}

test('PT vinculado diferente e mudança de negociação ou entrega são resultados', () => {
  assert.deepEqual(compareRuns(a,b),{comparable:true,differences:[],reason:null})
  const windows = b.windows.map(w => ({...w,status:'reprovada',width:960,height:540,
    profile:'Light',fmtp:'profile-level-id=42e01f',decodedFps:30}))
  assert.equal(compareRuns(a,{...b,windows}).comparable,true)
})

test('lista cada condição divergente e rejeita rota desconhecida', () => {
  assert.equal(compareRuns(a,{...b,route:'ND'}).comparable,false)
  const changes = {source:'outra',captureWidth:1280,captureHeight:720,requestedFps:30,
    receiver:'outro',receiverVersion:'151',route:'relay',viewers:2,capKbps:8000}
  for (const [key,value] of Object.entries(changes))
    assert.equal(compareRuns(a,{...b,[key]:value}).comparable,false,key)
  assert.deepEqual(compareRuns(a,{...b,...changes}).differences.sort(),Object.keys(changes).sort())
})

test('ausência dos dois lados não comprova equivalência', () => {
  for (const key of Object.keys(a)) {
    for (const value of [null,undefined,' nd ','',NaN,0]) {
      const result = compareRuns({...a,[key]:value},{...b,[key]:value})
      assert.equal(result.comparable,false,key)
      assert.deepEqual(result.differences,[key])
      assert.ok(result.reason)
    }
  }
})

test('exige três janelas conclusivas, inclusive quando reprovadas por desempenho', () => {
  for (const windows of [b.windows.slice(1),Array(3),[...b.windows,null],
    ...[null,{}, {status:'inconclusiva'}].map(w => [w,...b.windows.slice(1)])])
    assert.equal(compareRuns(a,{...b,windows}).comparable,false)
})
