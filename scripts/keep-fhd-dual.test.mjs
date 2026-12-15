import test from 'node:test'
import assert from 'node:assert/strict'
import * as dual from './keep-fhd-dual.mjs'
import * as metrics from './keep-fhd-metrics.mjs'
import {syncResult} from './keep-fhd-sync.mjs'

test('T9 parcial: saída do decoder antes do primeiro desenho não some nem vira apresentação',()=>{
  const p=dual.cadence()
  p.decode(100)
  const row=p.snapshot(700)
  assert.equal(row.decoded,1)
  assert.equal(row.maxDecodePauseMs,600)
  assert.equal(row.presented,0)
  assert.equal(row.presentedFps,undefined)
  assert.equal(row.maxPauseMs,undefined)
})

test('T9 parcial: reinício isolado de descartes RTP invalida só o delta de descartes',()=>{
  const p=dual.cadence()
  p.draw(0,0)
  for(const [i,framesDropped] of [3,8,4].entries())
    p.rtp({generation:1,ms:i*500,framesDecoded:30+i*15,framesDropped})
  const row=p.snapshot(1000)
  assert.equal(row.rtpDropped,undefined)
  assert.equal(row.decodedFps,30)
})

test('T9 leve: recepção e reparos sem framesDecoded não viram zero decodificado',()=>{
  const p=dual.cadence()
  for(let i=0;i<=5;i++) p.rtp({generation:1,ms:1e9+i*500,framesDecoded:null,
    framesReceived:20+i*15,packetsLost:i,nackCount:2*i,pliCount:i})
  const r=p.snapshot(2500)
  assert.deepEqual([r?.rtpReceived,r?.rtpReceivedMs,r?.rtpLost,r?.nacks,r?.plis],[75,2500,5,10,5])
  assert.equal(r.decoded,undefined)
  assert.equal(r.decodedMs,undefined)
  assert.equal(r.decodedFps,undefined)
  assert.equal(r.presented,0)
  assert.equal(r.presentedFps,undefined)
  p.rtp({generation:1,ms:1e9+3000,framesReceived:110,framesDecoded:0})
  assert.equal(p.snapshot(3000).decoded,undefined)
  p.rtp({generation:1,ms:1e9+3500,framesReceived:125,framesDecoded:0})
  const end=p.snapshot(3500)
  assert.deepEqual([end.decoded,end.decodedMs,end.decodedFps,end.rtpReceivedMs],[0,500,0,3500])
})

test('T9 leve: uma omissão ou regressão reinicia apenas o contador afetado com duração própria',()=>{
  const p=dual.cadence()
  const read=(ms,received,nacks,drops)=>p.rtp({generation:2,ms,framesDecoded:ms*.03,
    framesReceived:received,nackCount:nacks,framesDropped:drops})
  read(0,undefined,2,5)
  read(500,30,3,8)
  read(1000,45,null,1)
  const reset=p.snapshot(1000)
  assert.deepEqual([reset.rtpReceived,reset.rtpReceivedMs,reset.nacks,reset.rtpDropped],
    [15,500,undefined,undefined])
  read(1500,60,6,1)
  assert.equal(p.snapshot(1500).nacks,undefined)
  read(2000,75,9,3)
  const r=p.snapshot(2000)
  assert.deepEqual([r.nacks,r.nacksMs,r.rtpDropped,r.rtpDroppedMs,r.rtpBreaks],[3,500,2,1000,1])
  assert.deepEqual([r.rtpReceived,r.rtpReceivedMs,r.decoded,r.decodedMs],[45,1500,60,2000])
})

test('T9 leve: invalidar todas as bases RTP ao perder a continuidade da leitura',()=>{
  for(const gap of [{ms:400},{ms:2501},{ms:1000,generation:2},null]) {
    const p=dual.cadence()
    const row={generation:1,framesDecoded:10,framesReceived:12,nackCount:1}
    p.rtp({...row,ms:0})
    p.rtp({...row,ms:500,framesDecoded:24,framesReceived:27})
    p.rtp(gap && {...row,framesDecoded:42,framesReceived:50,...gap})
    const r=p.snapshot(2600)
    assert.equal(r?.decoded,undefined)
    assert.equal(r?.rtpReceived,undefined)
    assert.equal(r?.nacksMs,undefined)
  }
})

test('T9 leve: distinguir recepção, pedidos de reparo e decodificação sem cruzar gerações',()=>{
  const p=dual.cadence()
  const first={generation:1,ms:0,framesReceived:100,framesDecoded:90,packetsLost:1,nackCount:3,pliCount:1}
  p.rtp(first)
  p.rtp({...first,ms:1000,framesReceived:125,framesDecoded:108,packetsLost:4,nackCount:5,pliCount:2})
  const row=p.snapshot(1000)
  assert.deepEqual([row.rtpReceived,row.decoded,row.rtpLost,row.nacks,row.plis],[25,18,3,2,1])
  p.rtp({...first,generation:2,ms:1500})
  assert.equal(p.snapshot(1500).rtpReceived,undefined)
  p.rtp({...first,generation:2,ms:2000,framesReceived:114,framesDecoded:102,packetsLost:0,pliCount:null})
  const changed=p.snapshot(2000)
  assert.deepEqual([changed.rtpReceived,changed.decoded,changed.rtpLost,changed.plis],[14,12,undefined,undefined])
})

test('T9 parcial: leve mede apresentações distintas e deltas RTP sem fabricar FPS em reinício',()=>{
  const p=dual.cadence()
  assert.equal(p.snapshot(0),undefined)
  p.draw(100,0)
  p.rtp({generation:1,ms:200,framesDecoded:10,framesDropped:3})
  p.draw(120,0)
  p.draw(150,33333)
  p.rtp({generation:1,ms:700,framesDecoded:25,framesDropped:5})
  const row=p.snapshot(600)
  assert.equal(row.decodedFps,30)
  assert.equal(row.presentedFps,2)
  assert.equal(row.maxPauseMs,450)
  assert.equal(row.rtpDropped,2)
  assert.equal(row.presented,2)
  assert.equal(row.skipped,undefined)
  p.rtp({generation:2,ms:1200,framesDecoded:2})
  assert.equal(p.snapshot(1100).decodedFps,undefined)
  assert.equal(p.snapshot(1100).rtpDropped,undefined)
  p.rtp(null)
  assert.equal(p.snapshot(1600).decodedFps,undefined)
  p.rtp({generation:3,ms:1800,framesDecoded:400})
  p.rtp({generation:3,ms:2300,framesDecoded:414})
  const resumed=p.snapshot(2350)
  assert.equal(resumed.decodedFps,28)
  assert.equal(resumed.decodedMs,500)
  assert.equal(resumed.decoded,14)
  assert.equal(resumed.rtpDropped,undefined)
})

test('principal só conclui após saída confirmada e progresso dos dois fluxos',()=>{
  assert.equal(typeof dual.coordinator,'function')
  const messages=[],c=dual.coordinator('viewer',m=>messages.push(m))
  const progress=(seconds,frames,packets)=>c.sample(seconds,frames,packets)
  assert.throws(()=>c.command({type:'departed'}))
  progress(4,240,200)
  assert.equal(messages.length,0)
  progress(5,300,250)
  progress(30,1800,1500)
  assert.deepEqual(messages.map(m=>m.type),['join','armed'])
  for(let index=0;index<=3;index++) {
    c.command({type:'measure',index})
    assert.equal(c.take(),index)
    c.ack(index)
  }
  assert.throws(()=>c.command({type:'departed',commonMs:[60001,59999,60002],peakKbps:20000}))
  c.command({type:'departed',commonMs:[60001,60001,60002],peakKbps:20000})
  progress(215,13000,11000)
  assert.throws(()=>progress(218,13000,11150))
  assert.notEqual(messages.at(-1).type,'verified')
})

function header(seq,white) {
  const pixels=new Uint8ClampedArray(544*4)
  if (white) pixels.fill(240,0,32*4)
  for (let i=0;i<32;i++) if ((seq>>>i)&1) pixels.fill(240,(32+i*16)*4,(48+i*16)*4)
  return pixels
}

// Primeiras 48 linhas do padrão da origem, reduzido para 960×540.
function strip(seq,motion=seq) {
  const pixels=new Uint8ClampedArray(960*48*4)
  for (let x=0;x<960;x++) {
    const bit=x<32?seq%60<6:x<544 && (seq>>>(Math.floor(x/16)-2))&1
    const gray=bit?235:16
    pixels.set([gray,gray,gray,255],x*4)
    const d=(x+960-(motion%240)*4)%960
    pixels.set(d<24?[235,235,235,255]:d%64<32?[24,68,112,255]:[186,112,0,255],(32*960+x)*4)
  }
  for (let y=1;y<48;y++) if (y!==32) {
    const begin=y<32?0:32*960*4
    pixels.copyWithin(y*960*4,begin,begin+960*4)
  }
  return pixels
}

function mobile(t) {
  let callback,pixels,now=0
  t.mock.method(performance,'now',()=>now)
  const video={style:{},videoWidth:960,videoHeight:540,play:async()=>{},
    requestVideoFrameCallback(fn){callback=fn;return 1},cancelVideoFrameCallback(){},pause(){}}
  const doc=Object.assign(new EventTarget(),{createElement:()=>video})
  const canvas={replaceWith(){},getContext:()=>({clearRect(){},drawImage(){},
    getImageData:(_,y,w,h)=>({data:h===1?pixels.subarray(16*960*4,(16*960+w)*4):pixels})})}
  const progress=dual.cadence(),meter=dual.lightMeter(progress)
  meter.attach({document:doc,MediaStream:class {}},new EventTarget(),{},canvas,()=>{},()=>assert.fail('vídeo'))
  t.after(()=>meter.release())
  function show(ms,seq,mediaTime=0,width=960,image=strip(seq)) {
    now=ms
    video.videoWidth=width
    pixels=image
    if (seq==null) pixels.fill(128)
    callback(ms,{mediaTime,presentedFrames:seq})
  }
  return {show,progress,meter}
}

test('Android T9: um centro alterado não cria quadro, linha cinza isolada não apaga os demais',t=>{
  const {show,meter}=mobile(t)
  show(0,20)
  const repeat=strip(20)
  repeat[(16*960+40)*4]=240
  show(16,20,0,960,repeat)
  const damaged=strip(22)
  damaged.fill(128,16*960*4,17*960*4)
  show(34,22,0,960,damaged)
  const row=meter.snapshot(50)
  assert.deepEqual([row.presented,row.repeats,row.unreadable],[2,1,0])
})

test('Android T9: posições intermediárias ou seis votos contra três não duplicam os 15 FPS',t=>{
  const {show,meter}=mobile(t)
  for(let i=0;i<=30;i++) {
    const seq=16+4*Math.floor(i/2),repeat=i%2
    const image=strip(seq,seq+repeat*.5)
    if(repeat) for(const y of [8,16]) for(const x of [37,40,43]) image.fill(235,(y*960+x)*4,(y*960+x)*4+3)
    show(i*1000/30,seq,0,960,image)
  }
  const row=meter.snapshot(1000)
  assert.deepEqual([row.presented,row.badHeader,row.presentedFps],[16,15,undefined])
  for(const seq of [80,81]) show(1070,seq,0,960,strip(seq,80.5))
  assert.equal(meter.snapshot(1070).badMotion,2)
})

test('Android T9: uma colisão da barra a cada 240 imagens não trava as leituras seguintes',t=>{
  const {show,meter}=mobile(t)
  show(0,16)
  show(33,65536,0,960,strip(65536,16))
  show(66,256,0,960,strip(256,16))
  for(let i=1;i<=29;i++) show(66+i*33,16+i*2)
  const r=meter.snapshot(1033)
  assert.deepEqual([r.presented,r.unreadable,r.regressions,r.impossible],[30,2,0,2])
  assert.equal(r.presentedFps,undefined)
})

test('Android T9: após recuperar 500 ms, retoma só com imagens coerentes e sem completar a borda perdida',t=>{
  const {show,meter}=mobile(t)
  show(10000,512)
  show(10033,544)
  assert.equal(meter.snapshot(10033).presented,1)
  for(let i=1;i<=90;i++) show(10033+i*1000/30,544+i*2)
  const row=meter.snapshot(13033)
  assert.deepEqual([row.presented,row.impossible,row.regressions],[91,1,0])
  assert.equal(row.presentedFps,undefined)
  const f=dual.flashes(true)
  const markers=[540,600,660,720].map(seq=>({seq,ptsUs:seq*1000}))
  f.observe(strip(512),10000)
  for(let i=0;i<=90;i++) f.observe(strip(544+i*2),10033+i*1000/30)
  assert.deepEqual([...f.drawings(markers).values()].map(Number.isFinite),[false,true,true,true])
})

test('Android T9: repetição, salto incoerente ou leitura nula não comprovam a nova referência',t=>{
  const {show,meter}=mobile(t)
  show(10000,512)
  for(const [i,seq] of [544,544,590,null,592].entries()) show(10033+33*i,seq)
  assert.equal(meter.snapshot(10170).presented,1)
  show(10200,594)
  assert.equal(meter.snapshot(10200).presented,2)
  show(10233,596)
  assert.equal(meter.snapshot(10233).presented,3)
})

test('Android T9: leitura acima do teto temporal interrompe a confirmação da nova referência',()=>{
  const f=dual.flashes(true)
  f.begin(0)
  f.observe(strip(560),11000)
  f.observe(strip(596),11033)
  f.observe(strip(8276,596),11066)
  assert.equal(f.observe(strip(598),11099),undefined)
  assert.equal(f.observe(strip(600),11132),600)
  assert(!Number.isFinite(f.drawings([{seq:600,ptsUs:1234}]).get(1234)))
})

test('Android T9: primeira leitura com dois bits alterados não antecipa a origem nem bloqueia as próximas',t=>{
  const {show,meter}=mobile(t)
  // O relógio da página já avançou três minutos aguardando o outro participante.
  meter.begin(180000)
  show(190000,8192,0,960,strip(8192,512))
  show(190033,8194,0,960,strip(8194,514))
  for(let i=0;i<90;i++) show(190066+i*1000/30,516+i*2)
  const row=meter.snapshot(193066)
  assert.deepEqual([row.presented,row.impossible,row.regressions],[90,2,0])
})

test('Android T9: após lacuna ou pixel ilegível, sequência regressiva não fornece borda A/V',()=>{
  for(const gap of [false,true]) {
    const f=dual.flashes(true)
    f.observe(strip(62),0)
    if(!gap) f.observe(null,20)
    f.observe(strip(58),gap?250:33)
    f.observe(strip(60),gap?283:66)
    assert(!Number.isFinite(f.drawings([{seq:60,ptsUs:1234}]).get(1234)))
  }
})

test('Android T9: a barra móvel confirma cada fase inclusive na volta e rejeita bit inteiro trocado',t=>{
  const {show,meter}=mobile(t)
  for (let i=0;i<240;i++) show(i*33,i)
  assert.equal(meter.snapshot(7900).presented,240)
  for (let i=0;i<32;i++) show(8000+i*33,256,0,960,strip((256^(1<<i))>>>0,256))
  const row=meter.snapshot(9100)
  assert.deepEqual([row.presented,row.unreadable],[240,32])
  assert.equal(row.badMotion,32)
})

test('Android T9: distinguir superfície sem imagem, preta e cabeçalho sem fase',t=>{
  const {show,meter}=mobile(t)
  const black=strip(20)
  for(let i=0;i<black.length;i+=4) black.set([0,0,0,255],i)
  show(0,20,0,960,new Uint8ClampedArray(black.length))
  show(33,20,0,960,black)
  const wrong=strip(60)
  for(let y=0;y<32;y++) for(let x=0;x<32;x++) wrong.set([0,0,0,255],(960*y+x)*4)
  show(66,60,0,960,wrong)
  const row=meter.snapshot(70)
  assert.deepEqual([row.transparent,row.noContrast,row.badPhase,row.presented],[1,1,1,0])
})

test('Android T9: uma borda não atravessa uma lacuna nem uma leitura de tamanho inválido',()=>{
  for (const gap of [false,true]) {
    const f=dual.flashes(true),markers=[{seq:60,ptsUs:1234}]
    f.observe(strip(58),100)
    if (!gap) f.observe(null,120)
    f.observe(strip(60),gap?350:134)
    assert(!Number.isFinite(f.drawings(markers).get(1234)))
    f.observe(strip(118),1100)
    f.observe(strip(120),1134)
    assert.equal(f.drawings([{seq:120,ptsUs:2345}]).get(2345),1134)
  }
})

test('Android T9: sonda ativa sem primeiro callback informa zero sem calcular FPS ou pausa',t=>{
  assert.equal(dual.lightMeter(dual.cadence()).snapshot(500),undefined)
  const {meter}=mobile(t)
  const row=meter.snapshot(500)
  assert.equal(row?.callbacks,0)
  assert.equal(row.presented,0)
  assert.equal(row.elapsedMs,0)
  assert.equal(row.callbackAgeMs,undefined)
  assert.equal(row.maxPauseMs,undefined)
  assert.equal(row.presentedFps,undefined)
  assert.equal(meter.firstImage,undefined)
})

test('Android T9: preservar contadores RTP medidos mesmo antes do primeiro callback',t=>{
  const {meter,progress}=mobile(t)
  progress.rtp({ms:0,generation:1,framesReceived:1,framesDecoded:1,nackCount:0})
  progress.rtp({ms:1000,generation:1,framesReceived:32,framesDecoded:31,nackCount:3})
  const row=meter.snapshot(1000)
  assert.deepEqual([row.callbacks,row.rtpReceived,row.decoded,row.nacks],[0,31,30,3])
  assert.equal(row.maxPauseMs,undefined)
})

test('Android T9: relógio imóvel não esconde 31 imagens distintas em um segundo',t=>{
  const {show,progress,meter}=mobile(t)
  for(let i=0;i<=30;i++) show(i*1000/30,i*2)
  const p=progress.snapshot(1000)
  assert.equal(p.presented,31)
  assert.equal(p.presentedFps,30)
  assert.equal(p.maxPauseMs,33.33)
  assert.equal(meter.snapshot(1000).mediaStalls,30)
  assert.equal(meter.snapshot(1000).callbacks,31)
})

test('Android T9: relógio avançando não duplica imagem, salto não inventa imagens intermediárias',t=>{
  const {show,progress,meter}=mobile(t)
  show(0,20,1)
  show(40,20,1.04)
  show(80,28,1.08)
  show(100,30,0)
  assert.equal(progress.snapshot(100).presented,3)
  assert.equal(progress.snapshot(100).maxPauseMs,80)
  const row=meter.snapshot(700)
  assert.equal(row.repeats,1)
  assert.equal(row.mediaStalls,1)
  assert.equal(row.callbackAgeMs,600)
  assert.equal(row.presentedFps,undefined)
  assert.equal(row.maxPauseMs,undefined)
})

test('Android T9: separar dimensões, imagem ilegível e regressão sem expor metadados',t=>{
  const {show,progress,meter}=mobile(t)
  show(0,10,0,640)
  show(30,null,.03)
  show(60,20,.06)
  show(90,18,.09)
  show(120,22,.12)
  assert.equal(progress.snapshot(120).presented,2)
  const row=meter.snapshot(120)
  assert.equal(row.callbacks,5)
  assert.equal(row.wrongSize,1)
  assert.equal(row.unreadable,1)
  assert.equal(row.regressions,1)
  assert.doesNotMatch(JSON.stringify(row),/ptsUs|seq|mediaTime|pixels|presentedFrames/i)
})

test('Android T9: sem identificação visual, preservar só o FPS decodificado e não atribuir pausa',t=>{
  const {show,progress,meter}=mobile(t)
  show(0,null)
  progress.rtp({generation:1,ms:0,framesDecoded:10})
  show(500,null)
  progress.rtp({generation:1,ms:500,framesDecoded:25})
  assert.equal(meter.snapshot(500).decodedFps,30)
  assert.equal(meter.snapshot(500).presentedFps,undefined)
  show(550,20)
  show(1100,null)
  const row=meter.snapshot(1100)
  assert.equal(row.unreadable,3)
  assert.equal(row.presented,1)
  assert.equal(row.presentedFps,undefined)
  assert.equal(row.maxPauseMs,undefined)
})

test('Android T9: se os avisos voltam depois de uma lacuna, preservar a incerteza do parcial',t=>{
  const {show,meter}=mobile(t)
  show(0,0)
  show(33,2)
  show(600,36)
  const row=meter.snapshot(605)
  assert.equal(row.presented,3)
  assert.equal(row.presentedFps,undefined)
  assert.equal(row.maxPauseMs,undefined)
  assert.equal(row.callbackGaps,1)
})

test('leve: borda em quadro ímpar vincula o primeiro desenho ao PTS da origem',()=>{
  assert.equal(typeof dual.flashes,'function')
  const f=dual.flashes()
  f.observe(header(59,false),100)
  f.observe(header(61,true),134)
  f.observe(header(63,true),167)
  assert.equal(f.drawings([{seq:60,ptsUs:98765}]).get(98765),134)
})

test('leve: sem borda, cor ambígua ou sequência errada não inventa desenho',()=>{
  for(const [previous,seq,gray] of [[false,61,false],[true,66,false],[true,61,true]]) {
    const f=dual.flashes()
    if (previous) f.observe(header(59,false),100)
    const h=header(seq,true)
    if (gray) h.fill(120,32*4,48*4)
    f.observe(h,133)
    const markers=[{at:500,id:1,seq:60,ptsUs:900}]
    const r=syncResult({markers,drawings:f.drawings(markers),pulses:[],start:0,end:1000})
    assert.deepEqual([r.status,r.missingVideo,r.missingAudio],['inconclusiva',1,1])
  }
})

test('fronteiras comandadas preservam a mesma leitura entre janelas e exigem ordem',()=>{
  const rows=[0,1,2,3,4,5,6].map(i=>({ms:i*30500}))
  const segments=metrics.segments()
  rows.forEach((r,i)=>segments.add(r,i%2?undefined:i/2))
  assert.deepEqual(segments.windows, [rows.slice(0,3),rows.slice(2,5),rows.slice(4)])
  assert.throws(()=>metrics.segments().add(rows[0],1))
})

test('leve informa as durações realmente observadas mesmo se faltarem os pares A/V',async t=>{
  const {meter,show}=mobile(t)
  for (const [index,ms] of [1000,61001,121020,181030].entries()) {
    show(ms,20+index*2)
    await meter.sample({index,state:{},stateMs:ms,visible:true})
  }
  const sync=meter.sync([],[],false,[[1,60],[61,120],[121,180]])
  assert.deepEqual(sync.windows.map(w=>w.durationMs),[60001,60019,60010])
  assert.equal(sync.verdict,'inconclusivo')
})

test('sequência regressiva durante o flash invalida a associação já observada',()=>{
  const f=dual.flashes()
  f.observe(header(59,false),100)
  f.observe(header(61,true),134)
  f.observe(header(60,true),167)
  assert(!Number.isFinite(f.drawings([{seq:60,ptsUs:98765}]).get(98765)))
})
