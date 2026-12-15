import test from 'node:test'
import assert from 'node:assert/strict'
import * as lab from './keep-fhd-playout.mjs'

function session() {
  const tune=lab.calibration()
  let elapsed=0,wait=0
  function until(end,offset=163,change={}) {
    while (elapsed<end) {
      elapsed+=500
      wait+=24000*(elapsed<=10000 ? .06 : .02)
      const audio={generation:1,packetsReceived:elapsed/20,packetsLost:0,
        totalSamplesReceived:elapsed*48,concealedSamples:0,statsMs:elapsed,
        jitterBufferDelay:wait,jitterBufferEmittedCount:elapsed*48,...change}
      tune.sample({elapsed,audio,offsets:()=>Array.isArray(offset)?offset:Array(5).fill(offset)})
    }
    return tune.report
  }
  return {until,tune}
}

test('compensa só o residual estável, sem depender de API opcional ou das janelas de prova',()=>{
  for (const [offset,want] of [[163,133],[50,0],[-160,0],[220,150],[1000,0],
    [[160,160,160,160],0],[[160,160,160,160,191],0],[[140,163,164,161,167],133]]) {
    const {until}=session()
    assert.equal(until(27500,offset).delayMs,0)
    assert.equal(until(28000,offset).delayMs,want)
    assert.equal(until(60000,-100).delayMs,want)
  }
})

test('espera até mais um segundo por pares, sem esquecer perda nem aceitar leituras tardias',()=>{
  for (const mode of ['healthy','loss','late','unstable']) {
    const {until}=session()
    const missing=[130,130,130,130]
    until(28000,mode==='unstable'?[130,130,130,130,190]:missing)
    const change=mode==='loss'?{packetsLost:1}:{}
    until(28500,missing,change)
    const report=until(29000,mode==='late'?missing:130,change)
    assert.equal(report.delayMs,mode==='healthy'?100:0)
    assert.equal(until(30000,180,change).delayMs,mode==='healthy'?100:0)
  }
})

test('coleta atrasada aos 29,3 s não pode decidir como se ainda fossem 29 s',()=>{
  const {until,tune}=session()
  until(10000,163)
  until(21000,130)
  until(28500,[])
  tune.sample({elapsed:29300,audio:{generation:1,statsMs:29300,packetsReceived:1465,
    packetsLost:0,totalSamplesReceived:1406400,concealedSamples:0},
    offsets:()=>[130,130,130,130,130]})
  assert.equal(tune.report.delayMs,0)
  assert.equal(tune.report.reason,'too-late')
})

test('observa espera incremental em três trechos e usa o desvio do último',()=>{
  const {until}=session()
  assert.equal(until(10000).baseline.bufferMs,60)
  assert.equal(until(21000,100).middle.bufferMs,20)
  assert.equal(until(28000,136).delayMs,106)
})

test('distingue instabilidade de referências insuficientes e não compensa',()=>{
  for(const [offset,reason] of [[[132,132,132,132,163],'unstable'],[400,'unstable'],[[],'references']]) {
    const {until}=session()
    const r=until(29000,offset)
    assert.equal(r.reason,reason)
    assert.equal(r.delayMs,0)
  }
})

test('sem contador de espera válido, mede pelos pulsos e relata buffer desconhecido',()=>{
  for(const change of [{jitterBufferDelay:undefined},{jitterBufferEmittedCount:0}]) {
    const {until}=session()
    const r=until(28000,163,change)
    assert.equal(r.final.bufferMs,null)
    assert.equal(r.delayMs,133)
  }
})

test('geração diferente, amostras paradas ou perda recente bloqueiam espera',()=>{
  for(const change of [{generation:2},{totalSamplesReceived:1008000},{packetsLost:1},{concealedSamples:960}]) {
    const {until}=session()
    until(21000)
    assert.equal(until(28000,163,change).delayMs,0)
  }
})

function clock(t) {
  t.mock.timers.enable({apis:['setTimeout']})
  let now=0
  t.mock.method(performance,'now',()=>now)
  return ms=>{now+=ms;t.mock.timers.tick(ms)}
}

function queue() {
  const delivered=[],failures=[],gaps=[]
  const q=lab.playout({onFrame:f=>delivered.push(f.seq),onGap:e=>gaps.push(e)},
    why=>failures.push(why))
  const push=(seq,key=false,size=32)=>q.push({epoch:1,seq,key,ptsUs:seq*16667,bytes:new Uint8Array(size)},133)
  return {q,delivered,failures,gaps,push}
}

test('fila espera o prazo individual e cancela inclusive o próximo despertador',t=>{
  const tick=clock(t),{q,delivered,push}=queue()
  push(0,true)
  tick(17)
  push(1)
  tick(115)
  assert.equal(delivered.length,0)
  tick(1)
  assert.deepEqual(delivered,[0])
  tick(17)
  assert.deepEqual(delivered,[0,1])
  push(2)
  q.reset()
  tick(300)
  assert.deepEqual(delivered,[0,1])
})

test('lacuna e salto para chave descartam a cadeia anterior e não soltam deltas órfãos',t=>{
  const tick=clock(t),{q,delivered,gaps,push}=queue()
  push(0,true)
  push(1)
  push(4,true)
  assert.deepEqual(gaps,[1])
  tick(133)
  push(5)
  q.reset()
  push(6)
  push(7,true)
  tick(133)
  assert.deepEqual(delivered,[4,7])
})

for(const delay of [0,100,120,150]) test(`T9 recuperação: limitar só a espera da primeira chave, calibração ${delay} ms`,t=>{
  const tick=clock(t),released=[]
  let lastDraw
  const q=lab.playout({onFrame:f=>released.push([f.seq,performance.now()]),onGap(){}},assert.fail,()=>lastDraw)
  const push=(seq,key=false)=>q.push({epoch:1,seq,key,bytes:new Uint8Array(32)},delay)
  push(0,true)
  tick(delay)
  assert.deepEqual(released,[[0,delay]])
  lastDraw=delay
  tick(1)
  if(delay) push(1)
  q.reset(true)
  tick(155)
  push(14,true)
  tick(17)
  push(15)
  tick(27)
  assert.deepEqual(released.slice(0,2),[[0,delay],[14,delay+(delay?200:156)]])
  if(delay) {
    tick(delay-28)
    assert.equal(released.length,2)
    tick(1)
  }
  assert.deepEqual(released.at(-1),[15,delay+173+delay])
  assert.equal(q.report.discarded,delay?1:0)
})

test('T9 recuperação: chave consecutiva após silêncio longo também evita espera dupla',t=>{
  const tick=clock(t),sent=[]
  const q=lab.playout({onFrame:f=>sent.push([f.seq,performance.now()])},assert.fail,()=>sent.at(-1)?.[1])
  const key=seq=>q.push({epoch:1,seq,key:true,bytes:new Uint8Array(32)},150)
  key(0)
  tick(150)
  tick(156)
  key(1)
  tick(44)
  assert.deepEqual(sent,[[0,150],[1,350]])
  key(2)
  tick(149)
  assert.equal(sent.length,2)
  tick(1)
  assert.deepEqual(sent.at(-1),[2,500])
})

for (const limit of ['frames','bytes','age']) test(`fila recusa por ${limit} e não entrega resíduos`,t=>{
  const tick=clock(t),{push,failures,delivered}=queue()
  const n=limit==='frames'?12:limit==='bytes'?4:1
  for(let i=0;i<n;i++) push(i,i===0,limit==='bytes'?2097152:32)
  assert.deepEqual(failures,[])
  if (limit!=='age') push(n)
  tick(201)
  assert.deepEqual(failures,[limit])
  assert.deepEqual(delivered,[])
})
