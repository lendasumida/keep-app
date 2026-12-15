import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import edge from './keep-edge-av.cjs'
import {audioPlayout,continuityVerdict} from './keep-fhd-metrics.mjs'

const references=[[1,60],[61,120],[121,180]]

function receiver(options={},globals={}) {
  let now=100,pixels
  const scratch={drawImage(source){pixels=source.pixels},getImageData(){return {data:pixels}}}
  const runtime=vm.createContext({location:{origin:'https://keep.test'},
    document:{hidden:false,createElement:()=>({getContext:()=>scratch})},
    performance:{now:()=>now},setTimeout,clearTimeout,...globals})
  const page={evaluate(fn,args){
    return vm.runInContext('('+fn.toString()+')',runtime)(args)
  }}
  const installed=edge.installEdgeAv(page,{enabled:true,references,...options})
  return {installed,meter:runtime.keepEdgeAv,at:ms=>{now=ms},runtime}
}

function stripe(seq,word=0) {
  const bits='10100110'+word.toString(2).padStart(15,'0')+seq.toString(2).padStart(32,'0')+'10101'
  return Uint8ClampedArray.from([...bits].flatMap(bit=>bit==='1'?[232,235,236,255]:[14,17,16,255]))
}

test('instalador serializável exige ativação, origem local e programação prévia de três janelas',()=>{
  assert.equal(receiver({enabled:false}).installed,false)
  assert.equal(receiver({enabled:'true'}).meter,undefined)
  assert.equal(receiver({}, {location:{origin:'https://other.test'}}).meter,undefined)
  assert.equal(receiver({references:[[1,60],[61,120],[121,179]]}).meter,undefined)
  assert.equal(receiver({workletUrl:'https://other.test/x.js'}).meter,undefined)
  assert.equal(receiver().installed,true)
})

test('canvas e RTP usam o primeiro desenho visível, conservam a sequência u32 e rejeitam CRC ruim',async()=>{
  const {meter,at}=receiver()
  assert.ok(meter)
  const canvas={width:1920,height:1080,pixels:stripe(9,67),hidden:true}
  const video={videoWidth:960,videoHeight:540,pixels:stripe(12,134)}
  meter.draw(canvas)
  canvas.hidden=false
  canvas.checkVisibility=()=>false
  meter.draw(canvas)
  canvas.checkVisibility=()=>true
  canvas.pixels=stripe(9,66)
  meter.draw(canvas)
  at(120)
  canvas.pixels=stripe(10,67)
  meter.draw(canvas)
  at(145)
  canvas.pixels=stripe(11,67)
  meter.draw(canvas)
  at(1110)
  meter.native(video,{presentationTime:1098})
  at(2100)
  video.pixels=stripe(0xffffffe0,0)
  meter.native(video,{presentationTime:2010})
  video.pixels=stripe(0xffffffff,134)
  meter.native(video,{presentationTime:2080})
  const result=structuredClone(await meter.finish())
  assert.deepEqual(result.visual,[
    {id:1,seq:10,ms:120},{id:2,seq:12,ms:1098},{id:2,seq:4294967295,ms:2080}
  ])
  assert.equal(result.counters.unreadable,1)
  assert.deepEqual(result.images.map(i=>i.seq),[null,10,11,12,0xffffffe0,0xffffffff])
  assert.doesNotMatch(JSON.stringify(result),/pixel|rgba|videoWidth|mediaStream/i)
})

test('a sequência óptica distingue trinta imagens de sessenta apresentações por segundo',async()=>{
  const {meter,at}=receiver()
  const canvas={width:1920,height:1080}
  for (let i=0;i<=3600;i++) {
    at(i*1000/60)
    canvas.pixels=stripe(50+2*Math.floor(i/2))
    meter.draw(canvas)
  }
  const {images}=await meter.finish()
  const result=edge.imageWindow?.(images,0,60000)
  assert.equal(result?.distinctFrames,1800)
  assert.equal(result.repeats,1800)
  assert.equal(result.incomplete,false)
  assert.ok(Math.abs(result.distinctMaxGapMs-1000/30)<1e-8)
})

test('repetições nas bordas preservam a pausa toda e referências incertas não geram imagens extras',()=>{
  const images=[{ms:59750,seq:51},{ms:59900,seq:51},{ms:60000,seq:51},{ms:60100,seq:51},
    {ms:60125,seq:54},{ms:60200,seq:57}]
  const previous=edge.imageWindow?.(images,59500,60000)
  const next=edge.imageWindow?.(images,60000,60300)
  assert.equal(previous?.distinctFrames,1)
  assert.deepEqual([previous.repeats,previous.distinctMaxGapMs],[2,250])
  assert.deepEqual([next.distinctFrames,next.repeats,next.distinctMaxGapMs],[2,1,375])
  const frozen=edge.imageWindow(images,59750,60100)
  assert.deepEqual([frozen.distinctFrames,frozen.repeats,frozen.distinctMaxGapMs],[0,3,350])
  for (const [seq,field] of [[null,'unreadable'],[45,'regressions']]) {
    const changed=structuredClone(images)
    changed[3].seq=seq
    const r=edge.imageWindow(changed,60000,60300)
    assert.equal(r[field],1)
    assert.equal(r.incomplete,true)
    assert.equal(r.distinctFrames,2)
    assert.ok(r.distinctMaxGapMs<250)
  }
  assert.equal(edge.imageWindow(undefined,0,60000).incomplete,true)
  assert.equal(edge.imageWindow([{ms:20,seq:1},{ms:20,seq:2}],0,60000).incomplete,true)
})

test('calibração pelo pipe conserva só respostas da rodada, com tempos QPC válidos',async()=>{
  const {meter,at,runtime}=receiver()
  assert.ok(meter)
  runtime.keepAvClock=async({nonce,t0Ms})=>{
    at(t0Ms+4)
    return {type:'av_clock',nonce:nonce===1?999:nonce,
      recvQpcUs:1000*(t0Ms+1001),sendQpcUs:1000*(t0Ms+1002)}
  }
  const first=await meter.calibrate()
  assert.ok(first.samples>=3)
  assert.equal(first.rttMs,3)
  runtime.keepAvClock=async({nonce})=>({type:'av_clock',nonce,recvQpcUs:1000,sendQpcUs:500})
  assert.equal((await meter.calibrate()).samples,0)
  assert.equal((await meter.finish()).clock.length,1)
})

// Substitutos sem saída ou API de captura. Exercitam o vínculo da faixa, os
// limites do relógio e a tradução dos eventos gerados no worklet.
function audioReceiver(options={},unsupported=false,load=async()=>{}) {
  const track={kind:'audio',readyState:'live',id:'private-track'}
  const stream={getAudioTracks:()=>[track]},pc={getReceivers:()=>[{track}]}
  let node,ctx
  class Context {
    state='running'
    currentTime=3
    destination={}
    sampleRate=48000
    audioWorklet={addModule:async url=>{loaded.push(url);await load(url)}}
    constructor(args){this.target=args.sinkId;ctx=this}
    get sinkId(){return unsupported?'':this.target??''}
    getOutputTimestamp(){return {contextTime:3,performanceTime:3000}}
    createMediaStreamSource(){return {connect(){},disconnect(){}}}
    async close(){this.state='closed'}
  }
  class Node {
    constructor(){node=this}
    connect(){}
    disconnect(){}
    port={postMessage:({type})=>{if (type==='finish') node.port.onmessage({data:{type:'done'}})}}
  }
  const loaded=[],revoked=[],blobs=[]
  const URL={
    createObjectURL(blob){blobs.push(blob);return 'blob:https://keep.test/owned'},
    revokeObjectURL(url){revoked.push(url)}
  }
  const r=receiver(options,{AudioContext:Context,AudioWorkletNode:Node,MediaStream:class {},Blob,URL})
  return {...r,stream,pc,track,loaded,revoked,blobs,get ctx(){return ctx},emit:data=>node.port.onmessage({data})}
}

test('o módulo fixo usa só um Blob local e revoga sua URL inclusive quando o carregamento falha',async()=>{
  const expected=readFileSync(new URL('./keep-fhd-worklet.mjs',import.meta.url),'utf8')
  for(const reject of [false,true]){
    const r=audioReceiver({},false,async()=>{if(reject) throw Error('falha de carregamento')})
    assert.equal(await r.meter.attach(r.pc,r.stream),!reject)
    assert.deepEqual(r.loaded,['blob:https://keep.test/owned'])
    assert.deepEqual(r.revoked,r.loaded)
    assert.equal(r.blobs.length,1)
    assert.equal(r.blobs[0].type,'text/javascript')
    assert.equal(await r.blobs[0].text(),expected)
    if(reject){
      assert.equal(r.ctx.state,'closed')
      assert.equal(r.meter.snapshot().failure,'audio')
    }
    await r.meter.finish()
    assert.equal(r.revoked.length,1)
  }
})

test('o prazo de carregamento também revoga o Blob e encerra o contexto mudo',async()=>{
  const r=audioReceiver({},false,()=>new Promise(()=>{}))
  r.runtime.setTimeout=reject=>queueMicrotask(reject)
  assert.equal(await r.meter.attach(r.pc,r.stream),false)
  assert.deepEqual(r.revoked,['blob:https://keep.test/owned'])
  assert.equal(r.ctx.state,'closed')
  assert.equal(r.meter.snapshot().attached,false)
})

test('o instalador não aceita código nem endereço do chamador',()=>{
  for (const key of ['source','worklet','workletSource','workletUrl']) {
    assert.equal(receiver({[key]:'globalThis.runTest=true'}).installed,false)
  }
  assert.equal(receiver({workletUrl:'/keep-fhd-worklet.mjs'}).installed,false)
})

test('receptor recusa faixa avulsa, origens ambíguas e saída silenciosa indisponível',async()=>{
  for (const foreign of [[],[{}],[{},{}],[{kind:'audio',readyState:'live'}]]) {
    const r=audioReceiver()
    assert.equal(await r.meter.attach(r.pc,{getAudioTracks:()=>foreign}),false)
    assert.equal(r.ctx,undefined)
  }
  const r=audioReceiver({},true)
  assert.equal(await r.meter.attach(r.pc,r.stream),false)
  assert.equal((await r.meter.finish()).attached,false)
})

test('o receptor rejeita saídas físicas e opções de dispositivo antes de criar o grafo',()=>{
  for (const option of [{physicalOutput:true},{physicalOutput:'true'},{deviceId:'default'},
    {deviceId:''},{sinkId:'default'},{sinkId:{type:'none',deviceId:'x'}},{audio:{deviceId:'x'}}]) {
    const r=audioReceiver(option)
    assert.equal(r.installed,false,JSON.stringify(option))
    assert.equal(r.meter,undefined)
    assert.equal(r.ctx,undefined)
  }
})

test('somente a faixa WebRTC entra no grafo em memória com sink none confirmado',async()=>{
  for (const physicalOutput of [undefined,false]) {
    const r=audioReceiver({physicalOutput})
    assert.equal(await r.meter.attach(r.pc,r.stream),true)
    assert.equal(r.ctx.sinkId?.type,'none')
    r.at(3075)
    r.emit({type:'render',fromFrame:0,untilFrame:200,inputFrames:200,
      spans:[[0,200]],invalid:false})
    r.emit({type:'render',fromFrame:200,untilFrame:400,inputFrames:180,
      spans:[[200,280],[300,400]],invalid:false})
    r.emit({id:1,time:3})
    const report=structuredClone(await r.meter.finish())
    assert.deepEqual(report.spans,[[0,280],[300,400]])
    assert.equal(report.inputFrames,380)
    assert.equal(report.output,'none')
    assert.equal(report.complete,true)
    assert.equal(report.pulses[0].stamp.performanceTime,3000)
    assert.equal(r.ctx.state,'closed')
    assert.equal(r.track.readyState,'live')
    assert.doesNotMatch(JSON.stringify(report),/private-track|sdp|candidate|pcm/i)
  }
})

test('a perda do sink silencioso encerra a observação, inclusive durante a preparação',async()=>{
  for (const when of ['load','event','batch','finish']) {
    const r=audioReceiver()
    const attached=r.meter.attach(r.pc,r.stream)
    if (when==='load') r.ctx.target=''
    assert.equal(await attached,when!=='load',when)
    if (when!=='load') {
      r.emit({type:'render',fromFrame:0,untilFrame:100,inputFrames:100,spans:[[0,100]],invalid:false})
      r.ctx.target=''
      if (when==='event') r.ctx.onsinkchange?.()
      if (when==='batch')
        r.emit({type:'render',fromFrame:100,untilFrame:200,inputFrames:100,spans:[[100,200]],invalid:false})
      if (when!=='finish') assert.equal(r.ctx.state,'closed',when)
    }
    const report=await r.meter.finish()
    assert.equal(report.failure,'sink',when)
    assert.equal(report.complete,false,when)
    assert.equal(r.ctx.state,'closed',when)
  }
})

test('uma quebra de observação não vira lacuna fictícia de reprodução',async()=>{
  const r=audioReceiver()
  assert.equal(await r.meter.attach(r.pc,r.stream),true)
  r.emit({type:'render',fromFrame:0,untilFrame:100,inputFrames:100,spans:[[0,100]],invalid:false})
  r.emit({type:'render',fromFrame:200,untilFrame:300,inputFrames:100,spans:[[200,300]],invalid:false})
  const report=await r.meter.finish()
  assert.equal(report.complete,false)
  assert.equal(report.failure,'render')
})

function run() {
  // Deslocamento performance.now() - QPC de -4000 ms com erro de até 1 ms.
  // A saída começa 540 ms depois da origem. Sem alinhar as fronteiras,
  // o último ID chega fora da medição e a primeira lacuna é inventada.
  const source={references,continuityPilot:'source',boundariesQpcUs:[10000000,70000000,130000000,190000000],
    clockValid:true,captureGaps:0,maxCaptureGapUs:20000,markers:[],captures:[]}
  const clock=[5000,192000].map(q=>({t0Ms:q-4001,t3Ms:q-3999,
    recvQpcUs:q*1000,sendQpcUs:q*1000,rttMs:2}))
  const receiver={references,clock,sampleRate:48000,output:'none',attached:true,complete:true,
    fromFrame:0,untilFrame:8832000,inputFrames:8640000,spans:[[96000,8736000]],
    visual:[],pulses:[],timings:Array.from({length:737},(_,i)=>({
      ms:4540+i*250,currentTime:i/4,state:'running'}))}
  for (let i=0;i<180;i++) {
    const id=i+1,seq=630+60*i,atQpcUs=10500000+i*1000000
    source.markers.push({id,atQpcUs})
    source.captures.push({id,seq:seq-1,captureQpcUs:atQpcUs+1000},{id,seq,captureQpcUs:atQpcUs+15000})
    receiver.visual.push({id,seq,ms:7000+i*1000})
    const time=2.5+i,ms=7040+i*1000
    receiver.pulses.push({id,time,observedMs:ms+80,stamp:{contextTime:time,performanceTime:ms}})
  }
  return {source,receiver,expectedPilot:'source',packetsLost:12,concealedSamples:11520}
}

test('agregação usa a sequência WGC exata e o relógio de saída, preservando as duas bordas',async()=>{
  const input=run()
  const result=await edge.aggregateEdgeAv(input)
  assert.equal(result?.sync.verdict,'aprovado')
  const {sync,audio,diagnostics}=result
  assert.deepEqual([sync.pairs,sync.p95Ms,sync.firstMs,sync.lastMs],[180,40,40,40])
  assert.deepEqual([sync.capture.verdict,sync.capture.count,sync.capture.p95],['aprovado',180,485])
  assert.equal(diagnostics.clockUncertaintyMs,1)
  assert.equal(diagnostics.outputClock,'estimated')
  assert.equal(diagnostics.physicalOutputVerified,false)
  assert.deepEqual([audio.continuityPilot,diagnostics.continuityPilot],['source','source'])
  assert.equal(diagnostics.audioPlayoutDelayMs,540)
  assert.deepEqual([audio.verdict,audio.gaps,audio.playedSamples,audio.concealedSamples],
    ['aprovado',0,8640000,11520])
  assert.doesNotMatch(JSON.stringify(result),/QpcUs|ptsUs|seq"|stamp"|pixels|spans|timings|trackId/)
})

test('a origem da portadora precisa coincidir com a programação e incluir a captura',async()=>{
  for (const [expected,actual] of [
    ['source',undefined],[undefined,'source'],['source','post-capture'],['post-capture','source'],
    ['post-capture','post-capture'],[true,true],['private-pilot','private-pilot']
  ]) {
    const input=run()
    input.expectedPilot=expected
    input.source.continuityPilot=actual
    const {audio,sync,diagnostics}=await edge.aggregateEdgeAv(input)
    assert.deepEqual([audio.verdict,sync.verdict],['inconclusivo','inconclusivo'])
    assert.deepEqual([audio.continuityPilot,diagnostics.continuityPilot],[null,null])
    assert.doesNotMatch(JSON.stringify({audio,diagnostics}),/private-pilot/)
  }
})

test('agregação separa ausência ou ambiguidade da captura do erro A/V local',async()=>{
  for (const change of [
    ({source})=>{delete source.clockValid},
    ({source})=>{source.clockValid=false},
    ({source})=>{delete source.captureGaps},
    ({source})=>{source.captureGaps=1},
    ({source})=>{delete source.maxCaptureGapUs},
    ({source})=>{source.maxCaptureGapUs=250000},
    ({source})=>{source.captures[1].id=2},
    ({source})=>{delete source.captures[1].id},
    ({source})=>source.captures.splice(1,1),
    ({source})=>source.captures.push(source.captures[1]),
    ({receiver})=>receiver.clock.pop(),
    ({receiver})=>{receiver.clock[1].t3Ms+=100;receiver.clock[1].t0Ms+=100}
  ]) {
    const sample=run()
    change(sample)
    const report=await edge.aggregateEdgeAv(sample)
    assert.equal(report?.sync.capture.verdict,'inconclusivo')
    assert.equal(report.sync.verdict,'aprovado')
  }
})

test('relógio da saída e renderização precisam cobrir os três minutos medidos',async()=>{
  for (const mutate of [
    r=>{r.timings=[r.timings[0],{ms:4600,currentTime:0,state:'running'}]},
    r=>{r.timings=[r.timings[0],{ms:4600,currentTime:.06,state:'running'}]},
    r=>{r.timings=r.timings.slice(9)},
    r=>{r.timings=r.timings.slice(0,-9)},
    r=>{r.timings=[r.timings[0],r.timings.at(-1)]},
    r=>{r.timings.splice(200,1)},
    r=>{r.output='default'},
    r=>{delete r.output},
    r=>{for (const t of r.timings) t.ms+=3000},
    r=>{for (const t of r.timings) t.currentTime+=3},
    r=>{r.inputFrames=0},
    r=>{r.inputFrames--},
    r=>{r.inputFrames=r.untilFrame+1},
    r=>{r.spans.push([r.untilFrame,r.untilFrame+1]);r.inputFrames++},
    r=>{r.spans.push([r.untilFrame-1,r.untilFrame-1])}
  ]) {
    const input=run()
    mutate(input.receiver)
    const report=await edge.aggregateEdgeAv(input)
    assert.deepEqual([report.sync.verdict,report.audio.verdict],
      ['inconclusivo','inconclusivo'],String(mutate))
  }
})

test('agregação não aprova perda de ID, duplicata, programação alterada ou relógio de saída suspenso',async()=>{
  for (const mutate of [
    ({receiver})=>receiver.visual.shift(),
    ({receiver})=>receiver.visual.push(receiver.visual[0]),
    ({receiver})=>receiver.pulses.pop(),
    ({receiver})=>receiver.pulses.push(receiver.pulses[0]),
    ({receiver})=>{receiver.pulses[0].stamp=null},
    ({receiver})=>{receiver.references=[[2,61],[62,121],[122,181]]},
    ({receiver})=>{receiver.timings.at(-1).state='suspended'},
    ({source})=>source.markers.pop()
  ]) {
    const sample=run()
    mutate(sample)
    const result=await edge.aggregateEdgeAv(sample)
    assert.equal(result?.sync.verdict,'inconclusivo')
  }
})

test('a ordem por ID precisa avançar nas amostras, carimbos, tempo e sequência óptica',async()=>{
  const reversed=run()
  for (const list of [reversed.source.markers,reversed.source.captures,
    reversed.receiver.pulses,reversed.receiver.visual]) list.reverse()
  const valid=await edge.aggregateEdgeAv(reversed)
  assert.deepEqual([valid.audio.verdict,valid.sync.verdict,valid.sync.capture.verdict],
    ['aprovado','aprovado','aprovado'])
  for (const shift of [1000,2000]) {
    const sample=run(),r=sample.receiver,p=r.pulses[20]
    p.time+=shift/1000
    p.observedMs+=shift
    p.stamp.contextTime+=shift/1000
    p.stamp.performanceTime+=shift
    r.visual[20].ms+=shift
    const {audio,sync}=await edge.aggregateEdgeAv(sample)
    assert.deepEqual([audio.verdict,sync.verdict,sync.capture.verdict],
      ['inconclusivo','inconclusivo','inconclusivo'])
  }
  for (const mutate of [
    r=>{r.visual[20].seq=r.visual[21].seq+1},
    r=>{r.visual[20].ms=r.visual[21].ms},
    r=>{r.pulses[20].time=r.pulses[21].time},
    r=>{r.pulses[20].observedMs=r.pulses[21].observedMs},
    r=>{r.pulses[20].stamp.contextTime=r.pulses[21].stamp.contextTime},
    r=>{r.pulses[20].stamp.performanceTime=r.pulses[21].stamp.performanceTime}
  ]) {
    const input=run()
    mutate(input.receiver)
    assert.equal((await edge.aggregateEdgeAv(input)).sync.verdict,'inconclusivo',String(mutate))
  }
})

test('o veredito reconfere a cadência óptica e os diagnósticos da bancada Edge',async()=>{
  const measured=await edge.aggregateEdgeAv(run())
  const windows=Array.from({length:3},()=>({durationMs:60000,incomplete:false,
    decodedFps:60,presentedFps:60,distinctFps:60,distinctFrames:3600,transportFps:60,
    repeats:0,unreadable:0,regressions:0,transportMaxGapMs:20,distinctMaxGapMs:20,maxGapMs:20}))
  const evidence={...measured,windows,maxGapMs:20,distinctMaxGapMs:20,transportMaxGapMs:20,
    version:'local',scenario:'start',profile:'main',incomplete:false,reservedKbps:40000,relayKbps:0,vpsKbps:0}
  assert.equal(continuityVerdict(evidence).verdict,'aprovado')
  for (const bad of [{failure:'sink'},{output:'default'},{captureClockValid:false},{clockFailure:'inactive'},
    {stampFailure:'skew'},{maxClockSkewMs:100},{maxStampSkewMs:101},{clocksBracketed:false},
    {maxCaptureGapUs:250000},{inputFrames:0},{physicalOutputVerified:true},{outputClock:'unavailable'}]) {
    const result=continuityVerdict({...evidence,diagnostics:{...measured.diagnostics,...bad}})
    assert.equal(result.verdict,'inconclusivo',JSON.stringify(bad))
  }
  for (const bad of [{distinctFps:30,distinctFrames:1800,repeats:1800},{distinctFrames:1799},
    {repeats:10},{distinctMaxGapMs:250},{unreadable:1},{regressions:1},{transportFps:undefined}]) {
    const changed=structuredClone(evidence)
    Object.assign(changed.windows[1],bad)
    const result=continuityVerdict(changed)
    assert.notEqual(result.verdict,'aprovado',JSON.stringify(bad))
    if (bad.distinctFps===30 || bad.distinctMaxGapMs===250) assert.equal(result.verdict,'reprovado')
  }
})

test('agregação conta uma interrupção entre janelas e separa cauda não observada',async()=>{
  const sample=run()
  sample.receiver.spans=[[96000,2973600],[2978400,8736000]]
  const report=await edge.aggregateEdgeAv(sample)
  assert.equal(report?.audio.verdict,'reprovado')
  assert.deepEqual([report.audio.gaps,report.audio.maxGapMs],[1,100])
  assert.equal(report.sync.verdict,'aprovado')
  sample.receiver.untilFrame=8735999
  assert.equal((await edge.aggregateEdgeAv(sample)).audio.verdict,'inconclusivo')
})

function delayClocks(delay) {
  const input=run()
  const {timings,pulses,visual}=input.receiver
  for (const t of timings) if (t.currentTime>=92) t.ms+=delay
  for (let i=90;i<pulses.length;i++) {
    pulses[i].stamp.performanceTime+=delay
    pulses[i].observedMs+=delay
    visual[i].ms+=delay
  }
  return input
}

test('um salto comum ao áudio e à imagem não encobre perda de cobertura do relógio',async()=>{
  for (const delay of [99,100,150]) {
    const {audio,sync,diagnostics}=await edge.aggregateEdgeAv(delayClocks(delay))
    const expected=delay<100?'aprovado':'inconclusivo'
    assert.equal(audio.verdict,expected,String(delay))
    assert.equal(sync.verdict,expected,String(delay))
    assert.equal(sync.pairs,180)
    assert.equal(sync.p95Ms,40)
    assert.equal(sync.capture.verdict,'aprovado')
    assert.equal(diagnostics.maxClockSkewMs,delay)
    assert.equal(diagnostics.clockFailure,delay<100?null:'skew')
  }
})

test('falha de relógio não apaga uma lacuna medida ou uma violação de sincronismo',async()=>{
  for (const metric of ['audio','sync']) {
    const input=delayClocks(150)
    if (metric==='audio') input.receiver.spans=[[96000,2973600],[2978400,8736000]]
    else input.receiver.visual[30].ms+=300
    const {audio,sync}=await edge.aggregateEdgeAv(input)
    assert.equal(audio.verdict,metric==='audio'?'reprovado':'inconclusivo')
    assert.equal(sync.verdict,metric==='sync'?'reprovado':'inconclusivo')
    if (metric==='audio') assert.deepEqual([audio.gaps,audio.maxGapSamples,audio.maxGapMs],[1,4800,100])
    else assert.equal(sync.maxMs,260)
  }
})

test('um carimbo antigo ou incompatível invalida o pareamento sem criar pausa na portadora',async()=>{
  for (const mutate of [
    r=>{r.pulses[0].observedMs+=20},
    r=>{r.pulses[0].stamp.contextTime+=.1},
    r=>{const {pulses,visual}=delayClocks(150).receiver;Object.assign(r,{pulses,visual})}
  ]) {
    const input=run()
    mutate(input.receiver)
    const {sync,audio}=await edge.aggregateEdgeAv(input)
    assert.equal(sync.verdict,'inconclusivo',String(mutate))
    assert.deepEqual([audio.verdict,audio.gaps],['aprovado',0])
  }
})

test('sem carimbos de saída os índices do worklet ainda comprovam as lacunas do grafo',async()=>{
  for (const gap of [4799,4800]) {
    const input=run()
    input.receiver.spans=[[96000,2973600],[2973600+gap,8736000]]
    for (const p of input.receiver.pulses) p.stamp=null
    const {sync,audio,diagnostics}=await edge.aggregateEdgeAv(input)
    assert.equal(diagnostics.outputClock,'unavailable')
    assert.equal(diagnostics.stampFailure,'unavailable')
    assert.equal(sync.verdict,'inconclusivo')
    assert.equal(sync.capture.verdict,'aprovado')
    assert.equal(audio.verdict,gap===4800?'reprovado':'aprovado')
    assert.equal(audio.maxGapSamples,gap)
  }
})

test('um pulso declarado no meio de silêncio medido não pode formar um par',async()=>{
  const input=run()
  input.receiver.spans=[[96000,117600],[122400,8736000]]
  const {sync,audio}=await edge.aggregateEdgeAv(input)
  assert.equal(audio.verdict,'reprovado')
  assert.equal(sync.verdict,'inconclusivo')
  assert.equal(sync.pairs,179)
})

test('o receptor preserva intervalos RMS submersos e recusa uma falsa aprovação no limite',async()=>{
  const r=audioReceiver()
  assert.equal(await r.meter.attach(r.pc,r.stream),true)
  r.emit({type:'render',fromFrame:0,untilFrame:12288,inputFrames:12288,invalid:false,
    spans:[[0,512],[5120,12288]],weak:[[512,5120,128]]})
  assert.deepEqual(structuredClone((await r.meter.finish()).weak),[[512,5120,128]])
  const input=run()
  input.receiver.spans=[[96000,2973696],[2978304,8736000]]
  input.receiver.weak=[[2973696,2978304,128]]
  const {audio,sync}=await edge.aggregateEdgeAv(input)
  assert.equal(audio.uncertainAudio,true)
  assert.deepEqual(audio.windows.map(w=>w.uncertainAudio),[true,true,false])
  assert.equal(audio.verdict,'inconclusivo')
  assert.equal(sync.verdict,'aprovado')
  assert.equal(continuityVerdict({audio:{...audio,verdict:'aprovado'}}).requirements.audio,'inconclusivo')
})

test('fronteira fracionária de saída preserva a duração QPC sem arredondar o erro A/V',async()=>{
  const sample=run()
  for (const p of sample.receiver.pulses) p.stamp.performanceTime+=.01
  const {sync}=await edge.aggregateEdgeAv(sample)
  assert.deepEqual(sync.windows.map(w=>w.durationMs),[60000,60000,60000])
  assert.equal(sync.verdict,'aprovado')
  assert.ok(Math.abs(sync.p95Ms-40.01)<.000001)
})

test('não associa a uma captura anterior ao marcador nem aceita sequência visual repetida ou extra',async()=>{
  const sample=run()
  sample.source.captures[1].captureQpcUs=9000000
  assert.equal((await edge.aggregateEdgeAv(sample)).sync.capture.verdict,'inconclusivo')
  for (const mutate of [
    r=>r.visual.push({id:250,seq:250,ms:50750}),
    r=>r.visual.push({id:250,seq:250,ms:null}),
    r=>{r.visual[1].seq=r.visual[0].seq},
    r=>{r.timings[0].ms=null}
  ]) {
    const input=run()
    mutate(input.receiver)
    assert.equal((await edge.aggregateEdgeAv(input)).sync.verdict,'inconclusivo')
  }
})

test('relatório informa os limites da observação sem ecoar causas livres ou identificadores',async()=>{
  const sample=run()
  sample.receiver.failure='private-track'
  sample.receiver.counters={unreadable:2,regressions:3,repeats:4,peer:'private-peer'}
  sample.receiver.clock=[]
  const result=await edge.aggregateEdgeAv(sample)
  assert.equal(result.diagnostics.failure,'other')
  assert.equal(result.diagnostics.clocksBracketed,false)
  assert.deepEqual(result.diagnostics.video,{unreadable:2,regressions:3,repeats:4})
  assert.doesNotMatch(JSON.stringify(result),/private/)
})

// Trabalhar só com vetores de teste em memória. Nenhum dispositivo ou janela.
function worklet(enabled) {
  const messages=[]
  let Probe
  const runtime=vm.createContext({
    AudioWorkletProcessor:class {port={postMessage:m=>messages.push(structuredClone(m))}},
    sampleRate:48000,currentFrame:0,registerProcessor:(_,p)=>{Probe=p}
  })
  vm.runInContext(readFileSync(new URL('./keep-fhd-worklet.mjs',import.meta.url),'utf8'),runtime)
  const probe=new Probe({processorOptions:{edgeAv:enabled}})
  function tick(input) {
    const output=new Float32Array(128)
    probe.process([input?[input]:[]],[[output]])
    runtime.currentFrame+=128
    return output
  }
  return {tick,messages,flush:()=>probe.port.onmessage?.({data:{type:'finish'}})}
}

test('FSK de baixo nível com portadora de continuidade só entra no modo explícito da bancada',()=>{
  const off=worklet(false),on=worklet(true)
  // ID 1 com CRC-6 3 = 0x43. As cinco trincas valem 0,0,1,0,3.
  const hz=[1000,1500,1500,2000,1500,3000]
  const sine=(freq,i)=>Math.sin(2*Math.PI*freq*i/48000)
  for (let block=0;block<375;block++) {
    const samples=Float32Array.from({length:128},(_,i)=>{
      const n=128*block+i,t=n-24000,f=hz[Math.floor(t/576)]
      return .003*sine(375,n)+(f ? .025*sine(f,t) : 0)
    })
    assert.ok(off.tick(samples).every(x=>x===0))
    assert.ok(on.tick(samples).every(x=>x===0))
  }
  on.flush()
  const pulses=on.messages.filter(m=>'id' in m)
  assert.deepEqual(pulses.map(p=>p.id),[1])
  assert.ok(Math.abs(pulses[0].time-.5)<.0002)
  assert.deepEqual(off.messages,[])
  assert.doesNotMatch(JSON.stringify(on.messages),/pcm|pixels|buffer|Float32/)
})

function symbolWord(id) {
  let remainder=id<<6
  for (let bit=8;bit>=0;bit--) if (remainder&(64<<bit)) remainder^=0x43<<bit
  return (id<<6)|remainder
}

function symbolSample(word,age) {
  const s=Math.floor(age/576)
  const hz=s===0?1000:1500+500*((word>>((5-s)*3))&7)
  return .025*Math.sin(2*Math.PI*hz*age/48000)
}

test('FSK mantém os 180 IDs da origem ao cruzar blocos e sinaliza CRC trocado',()=>{
  const {tick,messages,flush}=worklet(true)
  for (let id=1;id<=181;id++) {
    const word=symbolWord(id)^(id===181?1:0)
    const delay=id%128
    for (let b=0;b<80;b++) {
      const samples=new Float32Array(128)
      for (let i=0;i<128;i++) {
        const age=b*128+i-delay
        samples[i]=.003*Math.sin(2*Math.PI*i/128)
        if (age<0 || age>=3456) continue
        samples[i]+=symbolSample(word,age)
      }
      tick(samples)
    }
  }
  flush()
  const ids=messages.filter(m=>'id' in m).map(m=>m.id)
  assert.deepEqual(ids,[...Array.from({length:180},(_,i)=>i+1),null])
})

test('180 pulsos com piloto na origem expõem interrupção de captura entre janelas mesmo com IDs completos',async()=>{
  const {tick,messages,flush}=worklet(true)
  const pilot=Float32Array.from({length:48000},(_,i)=>.003*Math.sin(2*Math.PI*i/128+.1))
  const samples=new Float32Array(48000)
  for (let id=-1;id<=182;id++) {
    if (id<1 || id>180) samples.fill(0)
    else {
      samples.set(pilot)
      const word=symbolWord(id)
      for (let n=0;n<3456;n++) samples[24000+n]+=symbolSample(word,n)
      // Queda de 25 ms antes da fronteira e 75 ms depois dela.
      // O vetor já representa a mistura capturada, sem repor a portadora.
      if (id===60) samples.fill(0,46800)
      if (id===61) samples.fill(0,0,3600)
    }
    for (let i=0;i<48000;i+=128) tick(samples.subarray(i,i+128))
  }
  flush()
  const input=run(),r=input.receiver
  const batches=messages.filter(m=>m.type==='render')
  assert.ok(batches.every(m=>!m.invalid))
  r.fromFrame=batches[0].fromFrame
  r.untilFrame=batches.at(-1).untilFrame
  r.inputFrames=batches.reduce((n,b)=>n+b.inputFrames,0)
  r.spans=batches.flatMap(m=>m.spans)
  r.timings=batches.map(({untilFrame})=>({ms:4540+untilFrame/48,currentTime:untilFrame/48000,state:'running'}))
  r.pulses=messages.filter(m=>'id' in m).map(({id,time})=>{
    const performanceTime=4540+1000*time
    return {id,time,observedMs:performanceTime+80,stamp:{contextTime:time,performanceTime}}
  })
  const {audio,sync}=await edge.aggregateEdgeAv(input)
  assert.deepEqual([audio.continuityPilot,audio.maxGapSamples,audio.verdict],['source',4800,'reprovado'])
  assert.deepEqual([sync.pairs,sync.verdict],[180,'aprovado'])
})

test('saída separa ausência de canal e silêncio no sinal de teste, incluindo a cauda',()=>{
  const {tick,flush,messages}=worklet(true)
  const tone=Float32Array.from({length:128},(_,i)=>.003*Math.sin(2*Math.PI*i/128))
  for (const input of [null,tone,tone,new Float32Array(128),tone,null]) tick(input)
  flush()
  const events=messages.filter(m=>m.type==='render')
  assert.equal(events.length,1)
  // Em cada retomada o primeiro valor é zero. Só o cruzamento entre
  // trechos confirmados (amostra 256) integra o sinal comprovado.
  assert.deepEqual(events[0],{type:'render',fromFrame:0,untilFrame:768,
    inputFrames:512,spans:[[129,384],[513,640]],invalid:false})
  assert.equal(messages.at(-1).type,'done')
})

test('silêncio digital de 4.799 ou 4.800 amostras conserva as duas bordas nas 128 posições do bloco',()=>{
  const errors={4799:[],4800:[]}
  for (const gap of [4799,4800]) for (let start=256;start<384;start++) {
    const {tick,flush,messages}=worklet(true)
    for (let block=0;block<50;block++) tick(Float32Array.from({length:128},(_,i)=>{
      const n=128*block+i
      return n>=start && n<start+gap?0:.003*Math.sin(2*Math.PI*n/128+.1)
    }))
    flush()
    const spans=messages[0].spans
    if (JSON.stringify(spans)!==JSON.stringify([[0,start],[start+gap,6400]]))
      errors[gap].push(start)
  }
  assert.deepEqual(errors,{4799:[],4800:[]})
})

test('o recorte de pausas mantém fragmentos fracos nas duas bordas do lote de 250 ms',()=>{
  const limit=94*128
  for (const gap of [4799,4800]) for (const start of [limit-gap-1,limit+1]) {
    const {tick,flush,messages}=worklet(true)
    for (let block=0;block<145;block++) tick(Float32Array.from({length:128},(_,i)=>{
      const n=block*128+i
      return n>=start && n<start+gap?0:.003*Math.sin(2*Math.PI*n/128+.1)
    }))
    flush()
    const events=messages.filter(m=>m.type==='render')
    const spans=events.flatMap(m=>m.spans)
    assert.equal(events.every(m=>!m.invalid),true)
    assert.equal(spans.reduce((n,[a,b])=>n+b-a,0),145*128-gap)
    assert.equal(spans.some(([,end])=>end===start),true)
    assert.equal(spans.some(([begin])=>begin===start+gap),true)
  }
})

test('resíduo abaixo do limiar não aprova pausa de 4.800 amostras nas 128 fases',()=>{
  const errors=[]
  for (const residue of [1e-7,.00045]) for (let start=256;start<384;start++) {
    const {tick,flush,messages}=worklet(true)
    for (let b=0;b<50;b++) tick(Float32Array.from({length:128},(_,i)=>{
      const n=b*128+i
      return n>=start && n<start+4800?residue:.003*Math.sin(2*Math.PI*n/128+.1)
    }))
    flush()
    const {weak,spans}=messages[0]
    const audio=audioPlayout({sampleRate:48000,continuityPilot:'source',complete:true,
      spans:[...spans,[6400,8640000]],weak,boundaries:[0,2880000,5760000,8640000],
      packetsLost:0,concealedSamples:0})
    if (audio.verdict==='aprovado' || (audio.verdict==='inconclusivo' && !audio.uncertainAudio))
      errors.push([residue,start])
  }
  assert.equal(errors.length,0)
})

function mixedPause(start,duration,residue,edge=16,blocks=50) {
  const {tick,flush,messages}=worklet(true)
  for (let b=0;b<blocks;b++) tick(Float32Array.from({length:128},(_,i)=>{
    const n=b*128+i,at=n-start
    if (at<0 || at>=duration) return .003*Math.sin(2*Math.PI*n/128+.1)
    return at<edge || at>=duration-edge?residue:0
  }))
  flush()
  const events=messages.filter(m=>m.type==='render')
  const weak=events.flatMap(m=>m.weak??[])
  const spans=events.flatMap(m=>m.spans)
  const audio=audioPlayout({sampleRate:48000,continuityPilot:'source',complete:true,
    spans:[...spans,[blocks*128,8640000]],weak,boundaries:[0,2880000,5760000,8640000],
    packetsLost:0,concealedSamples:0})
  return {audio,weak}
}

test('silêncio misto com resíduo nas bordas do trecho forte mantém incerteza no limite',()=>{
  for (const residue of [1e-7,.00045]) {
    const {audio,weak}=mixedPause(276,4800,residue)
    assert.ok(weak.some(([a,b])=>a<=276 && b>=292))
    assert.ok(weak.some(([a,b])=>a<=5060 && b>=5076))
    assert.deepEqual([audio.verdict,audio.uncertainAudio],['inconclusivo',true])
    assert.equal(continuityVerdict({audio}).requirements.audio,'inconclusivo')
    assert.equal(mixedPause(276,4832,residue).audio.verdict,'reprovado')
    assert.equal(mixedPause(276,4300,residue).audio.verdict,'aprovado')
  }
})

test('as bordas fracas atravessam quanta e lotes sem misturar os cruzamentos normais',()=>{
  const errors=[]
  for (const start of Array.from({length:128},(_,i)=>256+i).concat([12022,12029,7235,7245])) {
    const blocks=start>384?145:50
    for (const residue of [1e-7,.00045]) {
      const {audio}=mixedPause(start,4800,residue,16,blocks)
      if (audio.verdict!=='inconclusivo' || !audio.uncertainAudio) errors.push([start,residue])
    }
    for (const gap of [4799,4800]) {
      const {audio}=mixedPause(start,gap,0,0,blocks)
      if (audio.maxGapSamples!==gap || audio.uncertainAudio ||
          audio.verdict!==(gap===4800?'reprovado':'aprovado')) errors.push([start,gap])
    }
  }
  assert.equal(errors.length,0,JSON.stringify(errors.slice(0,6)))
})

test('um resíduo curto junto aos zeros não é automaticamente um cruzamento da senoide',()=>{
  const errors=[]
  for (const start of [256,257,258,262,276,305,311,319,320,321,334,350,377,382,383]) {
    for (const residue of [1e-7,.00045]) for (const width of [1,2,4,7]) {
      const {audio}=mixedPause(start,4800,residue,width)
      if (audio.verdict==='aprovado') errors.push([start,residue,width])
    }
  }
  assert.equal(errors.length,0,JSON.stringify(errors.slice(0,6)))
})

test('fragmentos fracos repetidos não adiam indefinidamente o envio dos lotes',()=>{
  const {tick,messages}=worklet(true),block=new Float32Array(128)
  block[127]=.00001
  for (let i=0;i<200;i++) tick(block)
  assert.ok(messages.length>=2)
  assert.ok(messages.every(m=>m.spans.length===0))
})
