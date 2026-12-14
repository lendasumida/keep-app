import test from 'node:test'
import assert from 'node:assert/strict'
import { fragment, createReceiver, bindFhdChannels } from './keep-fhd-channel.mjs'
import * as decoder from './keep-fhd-decoder.mjs'

const au = (seq, key = seq === 0) => ({
  epoch:7, seq, ptsUs:100+seq, key, bytes:Uint8Array.of(0xaa,0xbb,0xcc)
})
const parts = (seq, key) => fragment(au(seq,key),28)
function setup(remote=false) {
  const frames = [], requests = [],gaps=[]
  const rx = createReceiver({epoch:7, limit:28, remote, onFrame:f=>frames.push(f),
    needIdr:epoch=>requests.push(epoch),onKeyGap:epoch=>gaps.push(epoch)})
  return {...rx, frames, requests,gaps}
}

test('vetor em ordem de rede idêntico ao Rust, inclusive último fragmento', () => {
  const frame = {...au(0), epoch:0x01020304, seq:0x05060708, ptsUs:0x0001020304050607}
  assert.deepEqual(fragment(frame,28), [
    Uint8Array.of(1,1,1,2,3,4,5,6,7,8,0,1,2,3,4,5,6,7,0,0,0,2,0,0,0,3,0xaa,0xbb),
    Uint8Array.of(1,1,1,2,3,4,5,6,7,8,0,1,2,3,4,5,6,7,0,1,0,2,0,0,0,3,0xcc)
  ])
})

test('limites numéricos e de mensagem antes da fragmentação', () => {
  for (const limit of [undefined, NaN, -1, 26, 27.5, 2**32])
    assert.throws(()=>fragment(au(0),limit))
  for (const invalid of [{ptsUs:2**53},{ptsUs:-1},{seq:2**32},{epoch:-1},{seq:0.1},
    {key:1},{bytes:new Uint8Array()},{bytes:new Uint8Array(2097153)}])
    assert.throws(()=>fragment({...au(0), ...invalid},16384))
  assert.throws(()=>fragment({...au(0),bytes:new Uint8Array(65536)},27))
  for (const limit of [0,65536,Infinity]) {
    const frame = {...au(0),bytes:new Uint8Array(2097152)}
    const packets = fragment(frame,limit)
    assert.equal(packets.length,129)
    assert.equal(Math.max(...packets.map(p=>p.length)),16384)
  }
})

test('inversão e repetição; quadro seguinte completo espera o anterior', () => {
  const {pushFragment:push,frames,requests} = setup()
  const [a,b] = parts(0)
  assert.equal(push(b,0),'waiting')
  assert.equal(push(b,1),'waiting')
  for (const p of parts(1)) assert.equal(push(p,2),'waiting')
  assert.deepEqual(push(a,3),au(0))
  assert.deepEqual(frames,[au(0),au(1)])
  push(a,4)
  assert.equal(frames.length,2)
  assert.deepEqual(requests,[])
})

test('cabeçalho impossível ou época errada não aloca nem envenena o quadro válido', () => {
  const {pushFragment:push,frames} = setup()
  const [a,b] = parts(0)
  for (const [pos,value] of [[0,2],[1,2],[5,6],[10,1],[19,2],[21,3],[22,255],[23,33],[25,0]]) {
    const bad = a.slice()
    bad[pos] = value
    assert.equal(push(bad,0),'rejected')
  }
  for (const bad of [a.slice(0,27), new Uint8Array(29), b.slice(0,26), 'bad'])
    assert.equal(push(bad,0),'rejected')
  push(a,1)
  push(b,2)
  assert.deepEqual(frames,[au(0)])
})

test('conflito no corpo ou nos metadados corta deltas e coalesce o pedido de IDR', () => {
  for (const pos of [17,26]) {
    const {pushFragment:push,frames,requests,close} = setup()
    const [a,b] = parts(0)
    push(a,0)
    const conflict = a.slice()
    conflict[pos]++
    assert.equal(push(conflict,1),'need_idr')
    push(b,2)
    for (const p of parts(1)) push(p,3)
    assert.deepEqual(frames,[])
    assert.deepEqual(requests,[7])
    for (const p of parts(2,true)) push(p,4)
    assert.deepEqual(frames,[au(2,true)])
    assert.equal(push(parts(4)[0],5),'need_idr')
    assert.deepEqual(requests,[7,7])
    close()
  }
})

test('quinto quadro simultâneo rompe a cadeia sem entregar atrasados', () => {
  const {pushFragment:push,frames,requests,close} = setup()
  for (let i=0;i<4;i++) assert.equal(push(parts(i)[0],i),'waiting')
  assert.equal(push(parts(4)[0],4),'need_idr')
  for (let i=0;i<5;i++) push(parts(i)[1],5)
  assert.deepEqual(frames,[])
  assert.deepEqual(requests,[7])
  close()
})

test('T9 recuperação: IDR seguinte substitui uma ou quatro AUs incompletas desde o primeiro fragmento',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const n of [1,4]) for(const inverted of [false,true]) {
    const {pushFragment:push,frames,requests,gaps,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    for(let seq=1;seq<=n;seq++) push(parts(seq)[0],seq)
    const key=parts(n+1,true)
    if(inverted) key.reverse()
    push(key[0],5)
    assert.deepEqual(gaps,[7])
    push(key[0],6)
    for(let seq=1;seq<=n;seq++) push(parts(seq)[1],7)
    for(const p of parts(n+2)) push(p,8)
    assert.deepEqual(frames,[au(0)])
    push(key[1],104)
    t.mock.timers.tick(1000)
    assert.deepEqual(frames,[au(0),au(n+1,true),au(n+2)])
    assert.deepEqual(requests,[])
    close()
  }
})

test('T9 recuperação: delta ultrapassa a chave sem autorizar um delta órfão',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,frames,requests,close}=setup(true)
  for(const p of parts(0)) push(p,0)
  for(const p of parts(3)) push(p,1)
  const [a,b]=parts(2,true)
  push(b,2)
  for(const p of parts(4)) push(p,3)
  assert.deepEqual(frames,[au(0)])
  push(a,4)
  t.mock.timers.tick(1000)
  assert.deepEqual(frames,[au(0),au(2,true),au(3),au(4)])
  assert.deepEqual(requests,[7])
  close()
})

test('T9 recuperação: chave e ambos os deltas sobrevivem às 720 permutações dos seis fragmentos',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  function* orders(rest) {
    if (!rest.length) yield []
    for(const p of rest) for(const tail of orders(rest.filter(x=>x!==p))) yield [p,...tail]
  }
  const group=[...parts(1,true),...parts(2),...parts(3)]
  let total=0,missed=0
  for(const packets of orders(group)) {
    const {pushFragment:push,frames,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    packets.forEach((p,i)=>push(p,i+1))
    if(frames.length!==4) missed++
    assert.deepEqual(frames,[au(0),au(1,true),au(2),au(3)].slice(0,frames.length))
    total++
    close()
  }
  assert.deepEqual([total,missed],[720,0])
})

test('T9 recuperação: inversão curta não quebra a cadeia, ausência real pede chave sem renovar a espera',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  let now=0
  t.mock.method(performance,'now',()=>now)
  const {pushFragment:push,frames,requests,close}=setup(true)
  const tick=ms=>{now+=ms;t.mock.timers.tick(ms)}
  const send=(seq,key)=>{for(const p of parts(seq,key))push(p,now)}
  send(0)
  send(2)
  tick(8)
  send(1)
  tick(20)
  assert.deepEqual([frames,requests],[[au(0),au(1),au(2)],[]])
  send(4)
  tick(8)
  send(4)
  assert.deepEqual(requests,[])
  tick(8)
  assert.deepEqual(requests,[7])
  send(3)
  assert.equal(frames.length,3)
  send(5,true)
  tick(600)
  assert.deepEqual(frames,[au(0),au(1),au(2),au(5,true)])
  assert.deepEqual(requests,[7])
  close()
})

test('T9 recuperação: a inversão vencida ainda permite a chave atrasada antes do prazo do delta',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,frames,requests,close}=setup(true)
  for(const p of parts(0))push(p,0)
  for(const p of parts(2))push(p,1)
  assert.deepEqual(requests,[])
  for(const p of parts(1,true))push(p,45)
  assert.deepEqual(frames,[au(0),au(1,true),au(2)])
  assert.deepEqual(requests,[7])
  close()
})

test('T9 recuperação: perder um delta adiantado não vence a chave nem renova o prazo dela',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const finish of [101,139,140]) {
    const {pushFragment:push,frames,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    for(const p of parts(3)) push(p,1)
    const [a,b]=parts(2,true)
    push(a,40)
    push(b,finish)
    for(const p of parts(4)) push(p,finish+1)
    assert.deepEqual(frames,finish<140?[au(0),au(2,true)]:[au(0)])
    close()
  }
})

test('T9 recuperação: a quinta AU não expulsa a chave em curso nem solta deltas sem base',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,frames,close}=setup(true)
  for(const p of parts(0)) push(p,0)
  push(parts(1)[0],1)
  const [a,b]=parts(2,true)
  push(a,2)
  for(let i=3;i<=6;i++)for(const p of parts(i))push(p,10*i)
  push(b,71)
  for(const p of parts(7))push(p,72)
  assert.deepEqual(frames.slice(0,2),[au(0),au(2,true)])
  assert(!frames.some(f=>f.seq>=6))
  close()
})

test('T9 recuperação: delta e chave concorrentes na mesma posição invalidam ambas as ordens',()=>{
  for(const inverted of [false,true]) {
    const {pushFragment:push,frames,close}=setup(true)
    for(const p of parts(0))push(p,0)
    for(const p of parts(3))push(p,1)
    const [a,b]=parts(2,true),bad=parts(2,false)[0]
    for(const p of inverted?[a,bad]:[bad,a])push(p,2)
    push(b,3)
    for(const p of parts(4))push(p,4)
    assert.deepEqual(frames,[au(0)])
    close()
  }
})

test('T9 recuperação: encerrar em onKeyGap impede até chave com um único fragmento',()=>{
  const frames=[]
  const rx=createReceiver({epoch:7,limit:512,remote:true,onFrame:f=>frames.push(f),onKeyGap:()=>rx.close()})
  for(const f of [au(0),au(2,true)]) rx.pushFragment(fragment(f,512)[0],0)
  assert.deepEqual(frames,[au(0)])
  assert.equal(rx.expire(101),'waiting')
})

test('T9 recuperação: quatro deltas antes do IDR não deixam uma âncora sem fragmentos',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,frames,close}=setup(true)
  for(const p of parts(0)) push(p,0)
  for(let i=2;i<=5;i++) for(const p of parts(i)) push(p,i-1)
  const [a,b]=parts(1,true)
  push(a,6)
  push(b,7)
  for(const p of parts(6,true)) push(p,8)
  assert.deepEqual(frames.filter(f=>f.key).map(f=>f.seq),[0,1,6])
  assert.ok(!frames.some(f=>f.seq===5),'a fila comporta a chave mais três deltas')
  close()
})

test('T9 recuperação: a repetição de 500 ms aguarda a chave em curso, preservando o prazo dela',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  let now=0
  t.mock.method(performance,'now',()=>now)
  for(const lost of [false,true]) {
    const {pushFragment:push,frames,requests,close}=setup(true)
    const tick=ms=>{now+=ms;t.mock.timers.tick(ms)}
    for(const p of parts(0)) push(p,now)
    tick(1)
    push(parts(3)[0],now)
    tick(495)
    const [a,b]=parts(4,true)
    push(a,now)
    tick(5)
    assert.deepEqual(requests,[7])
    if(!lost) push(b,now)
    tick(95)
    assert.deepEqual(requests,lost?[7,7]:[7])
    assert.deepEqual(frames,lost?[au(0)]:[au(0),au(4,true)])
    close()
  }
})

test('T9 recuperação: a perda do próprio IDR solicitado não espera a repetição da cadeia anterior',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  let now=0
  t.mock.method(performance,'now',()=>now)
  const tick=ms=>{now+=ms;t.mock.timers.tick(ms)}
  const {pushFragment:push,requests,frames,close}=setup(true)
  for(const p of parts(0)) push(p,now)
  tick(1)
  push(parts(3)[0],now)
  tick(19)
  const [a,b]=parts(4,true)
  push(a,now)
  tick(99)
  assert.deepEqual(requests,[7])
  tick(1)
  push(b,now)
  assert.deepEqual(requests,[7,7])
  tick(400)
  assert.deepEqual(requests,[7,7])
  for(const p of parts(5,true)) push(p,now)
  tick(600)
  assert.deepEqual(frames,[au(0),au(5,true)])
  assert.deepEqual(requests,[7,7])
  close()
})

test('T9 recuperação: inversão do sucessor vence 12 ms após ultrapassagem, mesmo durante a chave',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const finish of [3,30]) {
    const {pushFragment:push,expire,requests,frames,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    const [a,b]=parts(1,true)
    push(a,1)
    for(const p of parts(3)) push(p,2)
    if(finish===3) push(b,3)
    expire(13)
    assert.deepEqual(requests,[])
    expire(14)
    if(finish===30) push(b,30)
    assert.deepEqual(requests,[7])
    for(const p of parts(2)) push(p,95)
    assert.deepEqual(frames,[au(0),au(1,true)])
    close()
  }
})

test('T9 recuperação: uma segunda lacuna exige IDR mas não aposenta a posição da chave independente',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const at of [12,13]) {
    const {pushFragment:push,frames,requests,close}=setup(true)
    for(const [seq,ms] of [[0,0],[2,1],[4,at],[1,14],[3,15]])
      for(const p of parts(seq,seq<=1)) push(p,ms)
    assert.deepEqual(requests,[7])
    assert.deepEqual(frames,[au(0),au(1,true),au(2),au(3),au(4)])
    close()
  }
})

test('T9 recuperação: conflito, expiração aos 100 ms e encerramento não ressuscitam a chave',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const reason of ['conflict','deadline','close']) {
    const {pushFragment:push,frames,requests,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    push(parts(1)[0],1)
    const [a,b]=parts(2,true)
    push(a,10)
    if(reason==='conflict') {
      const bad=a.slice()
      bad[26]++
      push(bad,11)
    }
    if(reason==='close') close()
    push(a,109)
    push(b,110)
    for(const p of parts(3)) push(p,111)
    assert.deepEqual(frames,[au(0)])
    assert.deepEqual(requests,reason==='close'?[]:[7])
    close()
    t.mock.timers.tick(1000)
    assert.deepEqual(requests,reason==='close'?[]:[7])
  }
})

test('T9 recuperação: deltas desde a sequência zero nunca chegam ao consumidor sem IDR',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,frames,requests,close}=setup(true)
  for(let i=0;i<=3;i++) for(const p of parts(i,i===3)) push(p,i)
  assert.deepEqual(frames,[au(3,true)])
  assert.deepEqual(requests,[7])
  close()
})

test('T9 recuperação: só a posição vencida fica indisponível, inclusive se a chave anterior chegar depois',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,expire,frames,close}=setup(true)
  for(const p of parts(0)) push(p,0)
  push(parts(3)[0],1)
  for(const p of parts(5)) push(p,55)
  expire(101)
  for(const p of parts(3,true)) push(p,102)
  for(const p of parts(2,true)) push(p,103)
  for(const p of parts(3)) push(p,104)
  for(const p of parts(4,true)) push(p,105)
  assert.deepEqual(frames,[au(0),au(2,true),au(4,true),au(5)])
  close()
})

test('T9 recuperação: expirar o prefixo não reinicia os 100 ms dos sucessores nem reabre posição descartada',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  for(const ms of [154,155]) {
    const {pushFragment:push,expire,frames,close}=setup(true)
    for(const p of parts(0)) push(p,0)
    for(const p of parts(2)) push(p,1)
    for(const p of parts(5)) push(p,55)
    expire(101)
    for(const p of parts(2,true)) push(p,102)
    for(const p of parts(4,true)) push(p,ms)
    for(const p of parts(5)) push(p,ms+1)
    assert.deepEqual(frames,ms===154?[au(0),au(4,true),au(5)]:[au(0),au(4,true)])
    close()
  }
})

test('T9 recuperação: PTS da chave deve superar inclusive o da AU abandonada',()=>{
  const {pushFragment:push,frames,close}=setup(true)
  for(const p of parts(0)) push(p,0)
  push(fragment({...au(1),ptsUs:102},28)[0],1)
  for(const p of parts(2,true)) push(p,2)
  for(const p of parts(4,true)) push(p,3)
  assert.deepEqual(frames,[au(0)])
  close()
})

test('lacuna e IDR parcial vencido: deltas não bloqueiam nem multiplicam pedidos', t => {
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,expire,frames,requests} = setup()
  for (const p of parts(0)) push(p,0)
  push(parts(2)[0],1)
  const [a,b] = parts(3,true)
  push(a,2)
  assert.equal(expire(102),'need_idr')
  push(b,103)
  for (let seq=4;seq<=400;seq++) for (const p of parts(seq)) push(p,100+seq)
  assert.deepEqual(frames,[au(0)])
  assert.deepEqual(requests,[7])
  for (const p of parts(401)) push(p,501)
  assert.deepEqual(requests,[7,7])
  for (const p of parts(402,true)) push(p,502)
  for (const p of parts(403)) push(p,503)
  t.mock.timers.tick(3000)
  assert.deepEqual(requests,[7,7])
  assert.deepEqual(frames,[au(0),au(402,true),au(403)])
})

test('IDR totalmente perdido: repete sem tráfego, close cancela repetição e remontagem', t => {
  t.mock.timers.enable({apis:['setTimeout']})
  const {pushFragment:push,close,requests,frames} = setup()
  for (const p of parts(0,false)) push(p,0)
  t.mock.timers.tick(499)
  assert.deepEqual(requests,[7])
  t.mock.timers.tick(1)
  assert.deepEqual(requests,[7,7])
  t.mock.timers.tick(500)
  assert.deepEqual(requests,[7,7,7])
  push(parts(1,true)[0],1000)
  close()
  t.mock.timers.tick(4000)
  assert.deepEqual(requests,[7,7,7])
  assert.deepEqual(frames,[])
})

test('limite exato de 2 MiB e PTS máximo seguro preservados na remontagem inversa', () => {
  const frame = {...au(0),ptsUs:Number.MAX_SAFE_INTEGER,bytes:new Uint8Array(2097152)}
  frame.bytes[0] = 13
  frame.bytes[2097151] = 27
  const receiver = createReceiver({epoch:7,limit:0})
  let result
  for (const packet of fragment(frame,16384).reverse()) result = receiver.pushFragment(packet,0)
  assert.deepEqual(result,frame)
})

test('perda: 100 ms desde o primeiro fragmento, sem renovar em duplicata', () => {
  const {pushFragment:push,expire,frames,requests,close} = setup()
  const [a,b] = parts(0)
  push(a,10)
  push(a,109)
  assert.deepEqual(requests,[])
  assert.equal(expire(110),'need_idr')
  push(b,111)
  push(a,112)
  assert.deepEqual(requests,[7])
  assert.deepEqual(frames,[])
  close()
})

test('temporizador expira mesmo sem novos pacotes', async () => {
  const {pushFragment:push,requests,close} = setup()
  push(parts(0)[1],performance.now())
  await new Promise(resolve=>setTimeout(resolve,150))
  assert.deepEqual(requests,[7])
  close()
})

test('expiração atrasada conta os 500 ms desde o pedido efetivo de IDR', t => {
  t.mock.timers.enable({apis:['setTimeout']})
  let now = 0
  t.mock.method(performance,'now',()=>now)
  const sent = []
  const rx = createReceiver({epoch:7,limit:28,needIdr:()=>sent.push(performance.now())})
  rx.pushFragment(parts(0)[0],now)
  // O laço de eventos só processa o prazo de 100 ms aos 700 ms.
  now = 700
  t.mock.timers.tick(700)
  assert.deepEqual(sent,[700])
  now = 701
  rx.pushFragment(parts(1)[0],now)
  assert.deepEqual(sent,[700])
  now = 1199
  t.mock.timers.tick(499)
  rx.pushFragment(parts(2)[0],now)
  assert.deepEqual(sent,[700])
  now = 1200
  t.mock.timers.tick(1)
  assert.deepEqual(sent,[700,1200])
  rx.close()
})

test('reinício depois de expirar a primeira AU encerra a época; duplicata tardia não', t => {
  t.mock.timers.enable({apis:['setTimeout']})
  for (const ptsUs of [200,100]) {
    const {pushFragment:push,expire,frames,close} = setup()
    push(parts(0)[0],0)
    expire(100)
    for (const p of fragment({...au(0),ptsUs},28)) push(p,101)
    const next = {...au(1,true),ptsUs:201}
    for (const p of fragment(next,28)) push(p,102)
    assert.deepEqual(frames,ptsUs === 200 ? [] : [next])
    close()
  }
})

test('reinício, repetição de PTS e overflow exigem época nova', () => {
  for (const bad of [{...au(0),ptsUs:200},{...au(1),ptsUs:100}]) {
    const {pushFragment:push,frames} = setup()
    for (const frame of [au(0),bad,au(2,true)]) for (const p of fragment(frame,28)) push(p,0)
    assert.deepEqual(frames,[au(0)])
  }
  const {pushFragment:push,frames} = setup()
  for (const frame of [au(0xffffffff,true),au(0)]) for (const p of fragment(frame,28)) push(p,0)
  assert.deepEqual(frames,[au(0xffffffff,true)])
})

const hello = {type:'hello', version:1, format:'annex-b', codec:'avc1.42c02a',
  epoch:7, maxMessage:16384, maxFrame:2097152}
function session({accept = async()=>true, limit = 512, videoOptions = {}, player} = {}) {
  const pc = {sctp:{maxMessageSize:limit}}
  const frames = [], replies = []
  const control = {label:'keep-fhd-control-v1', readyState:'open', ordered:true,
    maxRetransmits:null, maxPacketLifeTime:null, send:s=>replies.push(JSON.parse(s))}
  const video = {...control,label:'keep-fhd-video-v1', ordered:false, maxRetransmits:0,
    ...videoOptions}
  const close = bindFhdChannels(pc,player ?? {accept,onFrame:f=>frames.push(f)})
  pc.ondatachannel({channel:control})
  pc.ondatachannel({channel:video})
  const offer = msg => control.onmessage({data:JSON.stringify(msg)})
  const send = frame => video.onmessage?.({data:fragment(frame,512)[0].buffer})
  return {send,offer,frames,replies,close}
}

function playback(draw = ()=>true) {
  const chunks = [], frames = [], callbacks = new Map(), events = []
  let apiHooks, closed = 0, id = 0
  const api = {
    VideoDecoder:class {
      static async isConfigSupported(c) {return {supported:c.codec === hello.codec}}
      constructor(hooks) {apiHooks = hooks}
      configure() {}
      decode(chunk) {chunks.push(chunk)}
      close() {closed++}
    },
    EncodedVideoChunk:class {constructor(c){Object.assign(this,c)}},
    requestAnimationFrame(fn) {callbacks.set(++id,fn); return id},
    cancelAnimationFrame(i) {callbacks.delete(i)}
  }
  const player = decoder.createContinuousDecoder({draw,onEvent:e=>events.push(e)},api)
  const s = session({player})
  const push = (seq,key = seq === 0) => s.send({...au(seq,key),bytes:Uint8Array.from(key ?
    [0,0,1,103,66,192,42,0,0,1,104,206,0,0,1,101,184] : [0,0,1,65,184])})
  function output(seq,hooks = apiHooks) {
    const f = {timestamp:100+seq,visibleRect:{width:1920,height:1080},
      displayWidth:1920,displayHeight:1080,count:0,close(){this.count++}}
    frames.push(f)
    hooks.output(f)
  }
  function paint() {
    for (const [id,fn] of [...callbacks]) {callbacks.delete(id); fn(123)}
  }
  return {...s,push,output,paint,frames,chunks,events,closed:()=>closed,hooks:()=>apiHooks}
}

test('contínuo: IDR após lacuna substitui quatro entradas sem saída e ignora callbacks antigos',async()=>{
  for (const direct of [false,true]) {
    const s = playback()
    await s.offer(hello)
    const old = s.hooks()
    s.push(0); s.output(0)
    for (let i=1;i<=4;i++) s.push(i)
    if (!direct) s.push(6)
    s.push(7,true)
    assert.equal(s.chunks.at(-1).timestamp,107)
    s.output(1,old); old.error()
    s.paint()
    assert.deepEqual(s.frames.map(f=>f.count),[1,1])
    assert.ok(!s.replies.some(m=>m.type==='reject' || m.type==='presented'))
    s.output(7); s.paint()
    assert.deepEqual(s.replies.at(-1),{type:'presented',epoch:7,seq:7,ptsUs:107})
    s.push(8); s.output(8); s.paint()
    assert.equal(s.replies.at(-1).seq,8)
    s.close()
    assert.equal(s.closed(),2)
    assert.deepEqual(s.frames.map(f=>f.count),[1,1,1,1])
  }
})

test('contínuo: só confirma desenho distinto no ciclo de apresentação e libera no stop',async()=>{
  const drawn = []
  const s = playback(f=>{drawn.push(f.timestamp); return true})
  await s.offer(hello)
  s.push(0); s.output(0)
  assert.equal(s.replies.length,1)
  s.push(1); s.output(1); s.paint(); s.paint()
  assert.deepEqual(drawn,[101])
  assert.deepEqual(s.replies.slice(1),[{type:'presented',epoch:7,seq:1,ptsUs:101}])
  assert.deepEqual(s.events.filter(e=>e.type==='decoded').map(e=>e.seq),[0,1])
  s.push(2); s.output(2)
  await s.offer({type:'stop',epoch:7})
  s.output(2); s.paint()
  assert.deepEqual(s.frames.map(f=>f.count),[1,1,1,1])
  assert.equal(s.closed(),1)
  assert.equal(s.replies.length,2)
  await s.offer({...hello,epoch:8})
  assert.equal(s.replies.at(-1).type,'ready')
})

test('contínuo: limita a quatro entradas sem saída e recusa desenho falho sem ack',async()=>{
  for (const overload of [false,true]) {
    const s = playback(()=>false)
    await s.offer(hello)
    if (overload) {
      for (let i=0;i<6;i++) s.push(i)
      assert.equal(s.chunks.length,4)
    } else {
      s.push(0); s.output(0); s.paint()
      assert.equal(s.frames[0].count,1)
    }
    assert.deepEqual(s.replies.slice(1),[{type:'reject',epoch:7}])
    assert.equal(s.closed(),1)
  }
})

test('contínuo: exige suporte, SPS negociado e chave real antes de decodificar',async()=>{
  for (const bad of ['support','codec','key']) {
    const s = playback()
    await s.offer(bad === 'support' ? {...hello,codec:'avc1.42c01f'} : hello)
    s.send({...au(0),bytes:bad === 'codec' ?
      Uint8Array.of(0,0,1,103,66,192,31,0,0,1,104,206,0,0,1,101,184) :
      Uint8Array.of(0,0,1,65,184)})
    assert.equal(s.replies.at(-1).type,'reject')
    assert.equal(s.chunks.length,0)
  }
})

test('contínuo: stop durante o aceite, saída tardia e lacuna não confirmam progresso',async()=>{
  const pending = playback()
  const offered = pending.offer(hello)
  await pending.offer({type:'stop',epoch:7})
  await offered
  assert.deepEqual(pending.replies,[])
  const s = playback()
  await s.offer(hello)
  s.push(0); s.output(0); s.paint()
  s.push(2); s.push(3); s.push(4,true)
  assert.deepEqual(s.chunks.map(c=>c.timestamp),[100,104])
  assert.equal(s.events.filter(e=>e.type==='need_idr').length,1)
  assert.deepEqual(s.replies.at(-1),{type:'need_idr',epoch:7})
  s.output(4); s.close(); s.paint()
  assert.equal(s.replies.filter(e=>e.type==='presented').length,1)
  assert.deepEqual(s.frames.map(f=>f.count),[1,1])
})

test('prontidão explícita, limite SCTP real, pedido de IDR e encerramento', async () => {
  let release
  const s = session({accept:()=>new Promise(resolve=>{ release=resolve })})
  const pending = s.offer(hello)
  s.send(au(0))
  assert.deepEqual(s.frames,[])
  assert.deepEqual(s.replies,[])
  release(true)
  await pending
  assert.deepEqual(s.replies,[{...hello,type:'ready',maxMessage:512}])
  s.send(au(0))
  s.send(au(2))
  s.send(au(3))
  assert.deepEqual(s.replies.slice(1),[{type:'need_idr',epoch:7}])
  s.close()
  s.send(au(4,true))
  assert.deepEqual(s.frames,[au(0)])
})

test('nega versão/formato/limites inválidos, vídeo confiável e recusa do decoder', async () => {
  for (const bad of [{version:2},{format:'avcc'},{maxFrame:2097153},{maxMessage:26},
    {maxMessage:65536},{codec:'vp8'}]) {
    const s = session()
    await s.offer({...hello,...bad})
    assert.equal(s.replies[0].type,'reject')
    s.send(au(0))
    assert.deepEqual(s.frames,[])
  }
  for (const options of [{videoOptions:{maxRetransmits:null}},{accept:async()=>false}]) {
    const s = session(options)
    await s.offer(hello)
    assert.equal(s.replies[0].type,'reject')
    s.send(au(0))
    assert.deepEqual(s.frames,[])
  }
})

test('SCTP de 64 bytes comporta reject, mas não ready', async () => {
  let attempts = 0
  const s = session({limit:64,accept:()=>{ attempts++; return true }})
  await s.offer({...hello,maxMessage:512})
  assert.deepEqual(s.replies,[{type:'reject',epoch:7}])
  assert.equal(attempts,0)
  s.send(au(0))
  assert.deepEqual(s.frames,[])
})

test('nova época invalida o aceite atrasado, pacotes e hello anteriores', async () => {
  let release
  const s = session({limit:0,accept:m=>m.epoch === 7 ? new Promise(r=>{release=r}) : true})
  const old = s.offer(hello)
  await s.offer({...hello,epoch:8})
  release(true)
  await old
  assert.deepEqual(s.replies,[{...hello,type:'ready',epoch:8}])
  await s.offer(hello)
  s.send(au(0))
  s.send({...au(0),epoch:8})
  assert.deepEqual(s.frames,[{...au(0),epoch:8}])
})

test('hello antes da abertura do vídeo espera o segundo canal', async () => {
  const pc = {sctp:{maxMessageSize:16384}}
  const replies = []
  bindFhdChannels(pc,{accept:()=>true})
  const control = {label:'keep-fhd-control-v1',readyState:'open',ordered:true,
    maxRetransmits:null,maxPacketLifeTime:null,send:text=>replies.push(JSON.parse(text))}
  pc.ondatachannel({channel:control})
  await control.onmessage({data:JSON.stringify(hello)})
  assert.deepEqual(replies,[])
  await pc.ondatachannel({channel:{...control,label:'keep-fhd-video-v1',ordered:false,maxRetransmits:0}})
  assert.deepEqual(replies,[{...hello,type:'ready'}])
})
