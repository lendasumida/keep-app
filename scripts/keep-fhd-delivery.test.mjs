import test from 'node:test'
import assert from 'node:assert/strict'
import * as page from './keep-fhd-delivery.mjs'
import {fragment} from './keep-fhd-channel.mjs'

async function loadProbe(t) {
  let Probe
  for(const [name,value] of Object.entries({
    AudioWorkletProcessor:class {},sampleRate:48000,currentFrame:48000,
    registerProcessor:(_,probe)=>{Probe=probe}
  })) {
    globalThis[name]=value
    t.after(()=>delete globalThis[name])
  }
  await import(`./keep-fhd-worklet.mjs?test=${encodeURIComponent(t.name)}`)
  return Probe
}

test('worklet: tom inválido mantém início, sem ID fabricado, duplicação ou saída audível',async t=>{
  const Probe=await loadProbe(t)
  const seen=[],probe=new Probe()
  probe.port={postMessage:t=>seen.push(t)}
  const output=new Float32Array(128)
  const pcm=new Float32Array(128)
  pcm.fill(.35,96)
  for(let i=0;i<375;i++) {
    probe.process([[pcm]],[[output]])
    if (i===31) pcm.fill(0)
    globalThis.currentFrame+=128
  }
  assert.deepEqual(seen,[{time:1.002,id:null}])
  assert.ok(output.every(x=>x===0))
})

test('worklet sem saída: progresso distingue falta de entrada, silêncio e sinal sem publicar amostras',async t=>{
  const Probe=await loadProbe(t)
  const seen=[],probe=new Probe({processorOptions:{progress:true}})
  probe.port={postMessage:m=>seen.push(m)}
  const pcm=new Float32Array(128)
  for (let i=0;i<=1125;i++) {
    if (i===750) pcm[5]=-.01
    probe.process(i<375?[[]]:[[pcm]],[])
    globalThis.currentFrame+=128
  }
  assert.deepEqual(seen,[
    {type:'progress',blocks:375,inputFrames:0,signalBlocks:0},
    {type:'progress',blocks:750,inputFrames:48000,signalBlocks:0},
    {type:'progress',blocks:1125,inputFrames:96000,signalBlocks:375}
  ])
})

test('worklet: diferencia piloto, símbolo e CRC sem inventar ID',async t=>{
  const Probe=await loadProbe(t)
  for (const [tones,reason] of [
    [[1,1,1,1,1,1],'pilot'],[[0,0,1,1,1,1],'symbol'],[[0,1,1,1,1,1],'crc']
  ]) {
    const probe=new Probe({processorOptions:{progress:true}}),seen=[]
    probe.port={postMessage:m=>seen.push(m)}
    const pcm=Float32Array.from({length:6*576},(_,i)=>
      .55*Math.cos(2*Math.PI*(1000+500*tones[Math.floor(i/576)])*i/48000))
    probe.process([[pcm]],[[new Float32Array(pcm.length)]])
    assert.deepEqual(seen,[{time:1,id:null,reason}])
  }
})

function browser(fail=false) {
  const events=[], dom={}, ws={}, pc={}, context={state:'running'},port={}
  const sink={paused:true,volume:1,muted:false,srcObject:null,
    async play(){
      if (!this.muted || this.volume!==0 || !this.srcObject) throw Error('unsafe')
      this.paused=false
    },
    pause(){this.paused=true;this.onpause?.()},
    remove(){events.push('removed')}}
  const api={
    location:{host:'127.0.0.1:8080',protocol:'http:'},
    document:{visibilityState:'visible',querySelector:sel=>dom[sel]??={getContext:()=>({})},
      createElement:name=>name==='audio'?sink:null,body:{append(){}}},
    addEventListener(){},removeEventListener(){},
    AudioContext:class {
      constructor(){
        return Object.assign(context,{
          audioWorklet:{addModule:async()=>{if(fail)throw Error('privado')}},
          resume(){events.push('resume')},close:async()=>{events.push('audio-closed')},
          createGain(){return {gain:{set value(n){events.push(`gain:${n}`)}},connect(){events.push('destination')}}},
          createMediaStreamSource(stream){context.stream=stream;return {connect(){events.push('source')}}}
        })
      }
    },
    MediaStream:class {},
    AudioWorkletNode:class {
      constructor(_,name,options){
        port.progress=options?.processorOptions?.progress
        port.outputs=options?.numberOfOutputs??1
      }
      port=port
      connect(){events.push('probe')}
    },
    RTCPeerConnection:class {constructor(){return Object.assign(pc,{close(){events.push('pc-closed')}})}},
    WebSocket:class {
      constructor(){
        queueMicrotask(()=>ws.onopen())
        return Object.assign(ws,{readyState:1,send:s=>events.push(JSON.parse(s).type),close(){events.push('ws-closed')}})
      }
    }
  }
  return {api,pc,ws,dom,events,port,context,sink}
}

for(const rejected of [true,false]) test(`elemento mudo: ${rejected?'recusa':'parada'} interrompe a sessão e libera a trilha`,async()=>{
  const {api,pc,context,sink,dom,events,port}=browser()
  if (rejected) sink.play=async()=>{throw Error('private.local')}
  context.baseLatency=.012
  await page.start(api)
  pc.ontrack({track:{kind:'audio'}})
  port.onmessage({data:{id:null,time:1,reason:'symbol'}})
  port.onmessage({data:{id:null,time:1,reason:'private.local'}})
  await new Promise(resolve=>setImmediate(resolve))
  if (!rejected) {
    assert.equal(sink.srcObject,context.stream)
    assert.ok(!sink.paused && sink.muted && sink.volume===0)
    sink.pause()
  }
  const text=dom['#report'].textContent,r=JSON.parse(text)
  assert.equal(r.phase,'failed')
  assert.equal(r.sync.status,'inconclusiva')
  assert.equal(r.playback.play,rejected?'rejected':'paused')
  assert.equal(r.playback.baseMs,12)
  assert.equal(r.playback.outputMs,null)
  assert.equal(r.playback.invalid.symbol,1)
  assert.equal(r.playback.invalid.other,1)
  assert.equal(sink.srcObject,null)
  assert.equal(events.filter(e=>e==='removed').length,1)
  assert.doesNotMatch(text,/private/)
})

test('gesto, sonda terminal sem saída audível e encerramento único em falha',async()=>{
  const {api,pc,ws,dom,events,port,sink}=browser()
  const ready=page.start(api)
  assert.deepEqual(events,['resume'])
  await ready
  pc.ontrack({track:{kind:'audio'}})
  assert.ok(events.includes('start') && events.includes('source'))
  assert.equal(port.outputs,0)
  assert.ok(!events.includes('destination') && !events.includes('probe'))
  assert.ok(sink.muted && sink.volume===0 && !sink.paused)
  await ws.onmessage({data:new ArrayBuffer(1)})
  const final=dom['#report'].textContent
  assert.equal(JSON.parse(final).phase,'failed')
  assert.equal(JSON.parse(final).fhd.status,'inconclusiva')
  ws.onclose()
  assert.equal(dom['#report'].textContent,final)
  assert.deepEqual(events.filter(x=>x.endsWith('closed')).sort(),['audio-closed','pc-closed','ws-closed'])
})

test('falha antes de start ainda encerra o único WS e deixa motivo fixo sem dados brutos',async()=>{
  const {api,dom,events}=browser(true)
  await page.start(api)
  const result=dom['#report'].textContent
  assert.equal(JSON.parse(result).phase,'failed')
  assert.doesNotMatch(result,/privado/)
  assert.ok(events.includes('stop') && !events.includes('start'))
})

function entry(t,role='viewer') {
  t.mock.timers.enable({apis:['setTimeout']})
  const {api,context,dom,events,pc}=browser()
  const sent=[],sockets=[],ends=[]
  const invite={role,key:'teste',end:failed=>ends.push(failed)}
  api.location={host:'test-only.trycloudflare.com',protocol:'https:'}
  const listeners=new Map()
  api.addEventListener=(name,cb)=>listeners.set(name,cb)
  api.removeEventListener=name=>listeners.delete(name)
  api.emit=name=>listeners.get(name)?.()
  api.WebSocket=class {
    constructor(){
      sockets.push(this)
      this.readyState=0
    }
    open(){this.readyState=1;this.onopen?.()}
    send(text){sent.push(JSON.parse(text))}
    close(){this.readyState=3}
  }
  const flush=()=>new Promise(resolve=>setImmediate(resolve))
  return {api,context,dom,events,pc,sockets,ends,sent,invite,flush,start:()=>page.start(api,invite)}
}

for(const pair of [false,true]) test(`T9 convite de seis minutos: ${pair?'entrada tardia preserva o tempo de mídia':'expira sem pareamento'}`,async t=>{
  const s=entry(t,pair?'light':'viewer'),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  t.mock.timers.tick(359999)
  assert.deepEqual(s.ends,[])
  if (pair) {
    await ws.onmessage({data:'{"type":"ready"}'})
    assert.equal(s.sent.at(-1).type,'ready')
    t.mock.timers.tick(259999)
    assert.deepEqual(s.ends,[])
  }
  t.mock.timers.tick(1)
  assert.deepEqual(s.ends,[true])
  assert.equal(s.sent.at(-1).failure.code,'timeout')
  assert.match(s.dom['#progress'].textContent,pair?/limite de tempo/:/convite expirado/)
})

for (const event of ['accepted','lag','private','close','timeout']) test(`T9 confirmação do relatório: ${event}`,t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const ws={},progress={},ends=[]
  page.confirmReport(ws,progress,failed=>ends.push(failed))
  const waiting=progress.textContent
  if (event==='close') ws.onclose()
  else if (event==='timeout') t.mock.timers.tick(2000)
  else ws.onmessage({data:JSON.stringify(event==='accepted'?{type:event}:{type:'stop',reason:event})})
  assert.deepEqual(ends,[event!=='accepted'])
  assert.match(waiting,/confirmando/i)
  assert.match(progress.textContent,event==='accepted'?/concluída/i:event==='lag'?/host\.lag/:/interrompid|sem confirmação/i)
  assert.doesNotMatch(progress.textContent,/private/)
  ws.onclose?.()
  t.mock.timers.tick(3000)
  assert.equal(ends.length,1)
})

for (const ready of [false,true]) test(`T9 entrada: encerramento autenticado ${ready?'após':'antes de'} ready`,async t=>{
  const s=entry(t,'light'),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  if (ready) await ws.onmessage({data:'{"type":"ready"}'})
  await ws.onmessage({data:'{"type":"stop","reason":"entry","detail":"private"}'})
  ws.onclose?.()
  assert.deepEqual(s.ends,[true])
  assert.equal(s.sent.at(-1).failure.code,'host.entry')
  assert.match(s.dom['#progress'].textContent,/entrada/i)
  assert.doesNotMatch(s.dom['#progress'].textContent,/private|sinalização/)
  assert.deepEqual(s.sent.map(m=>m.type),ready?['start','ready','stop']:['start','stop'])
})

test('T9 entrada: ocultar e voltar durante a preparação impede o pareamento',async t=>{
  const s=entry(t),module=Promise.withResolvers()
  s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){super();this.audioWorklet.addModule=()=>module.promise}
  }
  const pending=s.start()
  s.api.document.visibilityState='hidden'
  s.api.emit('visibilitychange')
  s.api.document.visibilityState='visible'
  module.resolve()
  await s.flush()
  s.sockets[0]?.open()
  await pending
  assert.equal(s.sent[0]?.failure?.code,'hidden')
  assert.deepEqual(s.ends,[true])
  assert(s.events.includes('audio-closed'))
})

test('T9 entrada: Android só conta os 42 s da primeira imagem após sua oferta',async t=>{
  const s=entry(t,'light'),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  const receive=m=>ws.onmessage({data:JSON.stringify(m)})
  await receive({type:'ready'})
  t.mock.timers.tick(43000)
  assert.deepEqual(s.ends,[])
  Object.assign(s.pc,{setRemoteDescription(){},createAnswer(){return {type:'answer',sdp:'v=0'}},
    setLocalDescription(){}})
  await receive({type:'offer',sdp:{type:'offer',sdp:'v=0'}})
  t.mock.timers.tick(41999)
  assert.deepEqual(s.ends,[])
  t.mock.timers.tick(1)
  assert.equal(s.sent.at(-1).failure.code,'no-image')
})

for (const [code,change] of [
  ['audio.context',s=>{s.api.AudioContext=class {constructor(){throw Error('private')}}}],
  ['audio.resume',s=>{s.api.AudioContext=class extends s.api.AudioContext {
      constructor(){super();this.resume=async()=>{throw Error('private')}}
    }}],
  ['audio.module',s=>{s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){super();this.audioWorklet.addModule=async()=>{throw Error('private')}}
  }}],
  ['audio.node',s=>{s.api.AudioWorkletNode=class {constructor(){throw Error('private')}}}],
  ['audio.state',s=>{s.context.state='suspended'}],
  ['entry.canvas',s=>{s.dom.canvas={getContext:()=>null}}],
  ['entry.peer',s=>{s.api.RTCPeerConnection=class {constructor(){throw Error('private')}}}],
  ['hidden',s=>{s.api.document.visibilityState='hidden'}]
]) test(`T9 entrada: ${code} é autenticado sem iniciar sessão`,async t=>{
  const s=entry(t)
  change(s)
  const pending=s.start()
  await s.flush()
  s.sockets[0].open()
  await pending
  assert.deepEqual(s.sent,[{type:'start',role:'viewer',key:'teste',failure:{code,image:false}}])
  assert(s.dom['#progress'].textContent.includes(code))
  assert.doesNotMatch(s.dom['#report'].textContent,/private|teste/)
  assert.deepEqual(s.ends,[true])
  assert.equal(s.sockets[0].readyState,3)
})

test('T9 entrada: módulo transitório e WSS indisponível na primeira tentativa, um único convite',async t=>{
  const s=entry(t,'light'),paths=[]
  s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){
      super()
      this.audioWorklet.addModule=async path=>{
        if(paths.push(path)===1) throw Error('private')
      }
    }
  }
  const pending=s.start()
  await s.flush()
  s.sockets[0].onerror()
  await s.flush()
  assert.equal(s.sockets.length,2)
  assert.equal(s.sockets[0].readyState,3)
  s.sockets[1].open()
  await pending
  assert.equal(new Set(paths).size,2)
  assert.equal(paths.length,2)
  assert.deepEqual(s.sent,[{type:'start',role:'light',key:'teste'}])
  assert.deepEqual(s.ends,[])
  s.sockets[1].onclose()
  assert.equal(s.sockets.length,2)
  assert.deepEqual(s.ends,[true])
})

for(const timeout of [true,false]) test(`T9 entrada: WSS ${timeout?'lento':'recusado'} não culpa áudio`,async t=>{
  const s=entry(t),pending=s.start()
  for(let i=0;i<2;i++){
    await s.flush()
    if(timeout) t.mock.timers.tick(5000)
    else s.sockets[i]?.onerror()
  }
  await pending
  assert(s.dom['#progress'].textContent.includes(timeout?'signal.timeout':'signal.open'))
  assert.equal(s.sockets.length,2)
  assert(s.sockets.every(ws=>ws.readyState===3))
  assert.deepEqual(s.sent,[])
  assert.deepEqual(s.ends,[true])
  assert(s.events.includes('audio-closed'))
})

test('T9 entrada: prazo único do módulo, rejeição tardia não repete nem reabre',async t=>{
  const s=entry(t),module=Promise.withResolvers()
  let loads=0
  s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){super();this.audioWorklet.addModule=()=>{loads++;return module.promise}}
  }
  const pending=s.start()
  await s.flush()
  t.mock.timers.tick(8000)
  await s.flush()
  s.sockets[0].open()
  await pending
  module.reject(Error('private'))
  await s.flush()
  assert.equal(s.sent[0].failure.code,'audio.module.timeout')
  assert.equal(loads,1)
  assert.deepEqual(s.ends,[true])
})

test('T9 entrada: contexto suspenso na espera não confirma a entrada',async t=>{
  const s=entry(t),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  s.context.state='suspended'
  await ws.onmessage({data:'{"type":"ready"}'})
  assert.deepEqual(s.sent.map(m=>m.type),['start','stop'])
  assert.equal(s.sent[1].failure.code,'audio.state')
  assert.deepEqual(s.ends,[true])
})

for(const before of [true,false]) test(`T9 entrada: suspensão breve ${before?'durante WSS':'aguardando o outro'} preserva a primeira falha`,async t=>{
  const s=entry(t),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  if (!before) {ws.open();await pending}
  s.context.state='suspended'
  s.context.onstatechange()
  s.context.state='running'
  if (before) {ws.open();await pending}
  assert.deepEqual(s.sent.map(m=>m.type),before?['start']:['start','stop'])
  assert.equal(s.sent.at(-1).failure?.code,'audio.state')
  assert.deepEqual(s.ends,[true])
  assert(s.events.includes('audio-closed'))
})

test('T9 entrada: sair durante a preparação libera áudio e não abre WSS depois',async t=>{
  const s=entry(t)
  s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){super();this.resume=()=>new Promise(()=>{})}
  }
  const pending=s.start()
  s.api.emit('pagehide')
  t.mock.timers.tick(8000)
  await pending
  assert.deepEqual(s.ends,[true])
  assert.equal(s.sockets.length,0)
  assert(s.events.includes('audio-closed'))
})

test('T9 entrada: retomada pendente por 8 s é distinta do módulo indisponível',async t=>{
  const s=entry(t)
  s.api.AudioContext=class extends s.api.AudioContext {
    constructor(){super();this.resume=()=>new Promise(()=>{})}
  }
  const pending=s.start()
  await s.flush()
  t.mock.timers.tick(8000)
  await s.flush()
  s.sockets[0].open()
  await pending
  assert.equal(s.sent[0].failure.code,'audio.resume.timeout')
})

test('origem diferente de loopback não inicializa áudio nem sinalização',async()=>{
  const {api,dom,events}=browser()
  api.location.host='localhost:8080'
  await page.start(api)
  assert.deepEqual(events,[])
  assert.equal(JSON.parse(dom['#report'].textContent).phase,'failed')
})

async function connect(pc,ws,events,prepare=()=>{},remote=false,references) {
  const message=m=>ws.onmessage({data:JSON.stringify(m)})
  const stats=new Map([
    ['t',{type:'transport',id:'t',dtlsState:'connected',selectedCandidatePairId:'p'}],
    ['p',{type:'candidate-pair',id:'p',transportId:'t',state:'succeeded',nominated:true,
      localCandidateId:'l',remoteCandidateId:'r'}],
    ['l',{type:'local-candidate',id:'l',transportId:'t',protocol:'udp',candidateType:'host',port:55432}],
    ['r',{type:'remote-candidate',id:'r',transportId:'t',protocol:'udp',candidateType:'host',
      address:'127.0.0.1',port:56321}]
  ])
  Object.assign(pc,{connectionState:'connected',iceConnectionState:'connected',getStats:async()=>stats,
    setRemoteDescription(){},createAnswer(){return {type:'answer',sdp:'v=0'}},
    setLocalDescription(){pc.onicecandidate({candidate:null})},addIceCandidate(){events.push('applied')}})
  if (remote) {
    await message({type:'ready'})
    Object.assign(stats.get('r'),{candidateType:'srflx',address:'8.8.8.8'})
    await message({type:'candidate',candidate:{candidate:'candidate:1 1 udp 500 8.8.8.8 56321 typ srflx'}})
  } else await message({type:'candidate',candidate:{candidate:'candidate:1 1 UDP 1 127.0.0.1 56321 typ host'}})
  await message({type:'offer',sdp:{type:'offer',sdp:'v=0'},references})
  if (remote) {
    await pc.onicecandidate({candidate:{candidate:'candidate:1 1 udp 500 1.1.1.1 55432 typ srflx'}})
    await message({type:'applied'})
  }
  prepare(stats)
  await message({type:'check',peerGeneration:5,round:1})
  return {stats,message}
}

for(const role of ['viewer','light']) test(`T9 primeira prova: ${role} confirma par transitório sem reiniciar a sessão`,async()=>{
  const {api,pc,ws,events}=browser()
  api.location={protocol:'https:',host:'test-only.trycloudflare.com'}
  await page.start(api,{role,key:'segredo',end(){}})
  try {
    await connect(pc,ws,events,stats=>{
      Object.assign(stats.get('t'),{timestamp:100,selectedCandidatePairChanges:1})
      Object.assign(stats.get('p'),{state:'in-progress',requestsSent:2,responsesReceived:1,consentRequestsSent:0})
      let reads=0
      pc.getStats=async()=>{
        if (++reads===2) {
          stats.get('t').timestamp=210
          Object.assign(stats.get('p'),{state:'succeeded',responsesReceived:2})
        }
        return stats
      }
    },true)
    assert.equal(events.filter(e=>e==='proof').length,1)
    assert.equal(events.filter(e=>e==='start').length,1)
    assert(!events.includes('stop'))
  } finally {ws.onclose()}
})

async function lightProbes(t) {
  const {api,pc,ws,events,dom}=browser()
  let now=10000,show
  t.mock.method(performance,'now',()=>now)
  const video={style:{},videoWidth:0,videoHeight:0,play:async()=>{},pause(){},
    requestVideoFrameCallback(fn){show=fn;return 1},cancelVideoFrameCallback(){}}
  const track={id:'synthetic',kind:'video'},proofs=[],stops=[]
  Object.assign(api.document,{hidden:false,createElement:()=>video,addEventListener(){},removeEventListener(){}})
  Object.assign(pc,{addEventListener(){},removeEventListener(){}})
  api.MediaStream=class {getVideoTracks(){return [track]}}
  api.location={protocol:'https:',host:'test-only.trycloudflare.com'}
  dom.canvas={getContext:()=>({clearRect(){},drawImage(){},
    getImageData:()=>({data:new Uint8ClampedArray(960*48*4)})}),replaceWith(){}}
  await page.start(api,{role:'light',key:'segredo',end(){}})
  t.after(()=>ws.onclose?.())
  ws.send=text=>{
    const msg=JSON.parse(text)
    if(msg.type==='proof') proofs.push(msg)
    if(msg.type==='stop') stops.push(msg)
  }
  const row={type:'inbound-rtp',kind:'video',id:'stream',trackIdentifier:track.id,codecId:'v',
    timestamp:now,framesReceived:1,framesDecoded:1,nackCount:0}
  const audio={type:'inbound-rtp',kind:'audio',id:'sound',ssrc:42,codecId:'o',timestamp:now,
    packetsReceived:40,packetsLost:0,totalSamplesReceived:48000,concealedSamples:0}
  const {message}=await connect(pc,ws,events,stats=>{
    stats.set('v',{type:'codec',mimeType:'video/H264',payloadType:102})
    stats.set('stream',row)
    stats.set('o',{type:'codec',mimeType:'audio/opus',clockRate:48000})
    stats.set('sound',audio)
    pc.ontrack({track})
  },true)
  function advance(frames=15) {
    now+=500
    row.timestamp=now
    row.framesReceived+=frames
    audio.timestamp=now
    audio.packetsReceived+=25
    audio.totalSamplesReceived+=24000
  }
  function firstImage() {
    Object.assign(video,{videoWidth:960,videoHeight:540})
    show(now,{mediaTime:0})
  }
  return {row,proofs,stops,pc,message,advance,firstImage,tick(ms){now+=ms}}
}

test('T9: as provas do leve carregam a recepção RTP antes de qualquer callback de vídeo',async t=>{
  const {row,proofs,stops,message,advance}=await lightProbes(t)
  for(let round=2;round<=5;round++) {
    advance(16)
    row.framesDecoded+=15
    row.nackCount++
    await message({type:'check',peerGeneration:5,round})
  }
  assert.equal(proofs.length,5)
  const p=proofs.at(-1).partial
  assert.deepEqual([p.callbacks,p.presented,p.decoded,p.rtpReceived,p.nacks],[0,0,60,64,4])
  assert.equal(p.maxPauseMs,undefined)
  assert.equal(p.presentedFps,undefined)
  delete row.framesDecoded
  advance()
  await message({type:'check',peerGeneration:5,round:6})
  const r=proofs.at(-1).partial
  assert.deepEqual([r.callbacks,r.rtpReceived,r.rtpReceivedMs,r.decoded],[0,79,2500,undefined])
  assert.deepEqual([r.audioPackets,r.audioSpanMs,r.audioUsefulMs],[125,2500,2500])
  await message({type:'stop',reason:'host'})
  assert.equal(stops.at(-1)?.partial.audioPackets,125)
  assert.doesNotMatch(JSON.stringify([...proofs,...stops].map(m=>m.partial)),/synthetic|stream|sound|codecId|address|ssrc/)
})

test('T9: falhas na conexão direta do celular conservam causas distintas e nenhum dado de rota',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  for (const code of ['transport.count','pair.identity','pair.state','signal-order','apply','video-attach','recheck','expired.check']) {
    const {api,pc,ws,dom}=browser(),sent=[]
    api.location={protocol:'https:',host:'test-only.trycloudflare.com'}
    await page.start(api,{role:'light',key:'segredo',end(){}})
    ws.send=text=>sent.push(JSON.parse(text))
    const message=m=>ws.onmessage({data:JSON.stringify(m)})
    await message({type:'ready'})
    const stats=new Map()
    if (code!=='transport.count') stats.set('t',{type:'transport',id:'t',dtlsState:'connected',selectedCandidatePairId:'p'})
    if (code==='pair.state') stats.set('p',{type:'candidate-pair',id:'p',transportId:'t',state:'in-progress',nominated:true})
    const renew=code==='recheck' || code==='expired.check'
    if (renew) {
      Object.assign(stats.get('t'),{timestamp:1,selectedCandidatePairChanges:1})
      stats.set('p',{type:'candidate-pair',id:'p',transportId:'t',state:'succeeded',nominated:true,
        localCandidateId:'l',remoteCandidateId:'r',requestsSent:2,consentRequestsSent:1,responsesReceived:2})
      stats.set('l',{type:'local-candidate',id:'l',transportId:'t',protocol:'udp',candidateType:'host',port:55432})
      stats.set('r',{type:'remote-candidate',id:'r',transportId:'t',protocol:'udp',candidateType:'srflx',
        address:'8.8.8.8',port:53333})
    }
    Object.assign(pc,{connectionState:'connected',iceConnectionState:'connected',
      setRemoteDescription(){},createAnswer:()=>({type:'answer',sdp:'v=0'}),setLocalDescription(){},
      addIceCandidate(){if(code==='apply') throw Error('segredo')},getStats:async()=>stats})
    await message({type:'offer',sdp:{type:'offer',sdp:'v=0'}})
    await message({type:'state',localPair:false,peerGeneration:5})
    if (code==='signal-order') await message({type:'segredo'})
    else if (code==='video-attach') pc.ontrack({track:{kind:'video'}})
    else {
      const candidate={candidate:'candidate:1 1 udp 500 8.8.8.8 53333 typ srflx'}
      await message({type:'candidate',candidate})
      await pc.onicecandidate({candidate})
      await message({type:'applied'})
      if (code!=='apply') await message({type:'check',peerGeneration:5,round:1})
      if (renew) {
        if (code==='expired.check') now+=1500
        stats.get('t').timestamp++
        Object.assign(stats.get('p'),{state:'in-progress',requestsSent:3,consentRequestsSent:2})
        let reads=0
        pc.getStats=async()=>{if(reads++) throw Error('segredo');return stats}
        await message({type:'check',peerGeneration:5,round:2})
      }
    }
    const stop=sent.at(-1)
    assert.equal(stop.type,'stop')
    assert.equal(stop.failure?.code,code)
    assert(dom['#progress'].textContent.includes(code))
    assert.doesNotMatch(JSON.stringify(stop),/segredo|8\.8\.8|53333|candidate:|sdp/)
    assert.equal(stop.report,undefined)
    assert.equal(sent.filter(x=>x.type==='proof').length,renew?1:0)
  }
})

test('T7 Prflx: relatório distingue perda de cada porta no primeiro desafio ou na renovação',async()=>{
  for (const [id,side] of [['l','local'],['r','remote']]) for (const round of [1,2]) {
    const {api,pc,ws,dom,events}=browser()
    await page.start(api)
    const {stats,message}=await connect(pc,ws,events,s=>{
      Object.assign(s.get('l'),{candidateType:'prflx',address:'private.local'})
      if (round===1) delete s.get(id).port
    })
    if (round===2) {
      delete stats.get(id).port
      await message({type:'check',peerGeneration:5,round})
    }
    const text=dom['#report'].textContent
    const {transport,fhd,sync}=JSON.parse(text)
    assert.deepEqual(transport.ice.validation,{localType:'prflx',remoteType:'host',failed:[`${side}.port.missing`]})
    assert.equal(transport.ice.phase,'refused')
    assert.deepEqual([fhd.status,sync.status],['inconclusiva','inconclusiva'])
    assert.equal(events.filter(e=>e==='proof').length,round-1)
    assert.ok(events.includes('stop') && events.includes('pc-closed') && events.includes('ws-closed'))
    assert.doesNotMatch(text,/private|127\.0|56321|55432|candidate|address|sdp/i)
  }
})

test('T7: página confirma por estatísticas e encerra sem registrar a rota se o par mudar',async()=>{
  const {api,pc,ws,dom,events}=browser()
  await page.start(api)
  const {stats,message}=await connect(pc,ws,events)
  assert.deepEqual(events.slice(-3),['answer','applied','proof'])
  stats.get('l').port++
  await message({type:'check',peerGeneration:5,round:2})
  assert.equal(events.filter(e=>e==='proof').length,1)
  const text=dom['#report'].textContent
  const report=JSON.parse(text)
  assert.equal(report.phase,'failed')
  assert.equal(report.transport.ice.phase,'refused')
  assert.deepEqual(report.transport.ice.validation.failed,['local.port.changed'])
  assert.doesNotMatch(text,/127\.0|56321|5543[23]|candidate|address|sdp/i)
})

test('T7: um hello sem prova local não autoriza o decoder',async t=>{
  const {dom,replies}=await playback(t,{unproved:true})
  assert.ok(!replies.some(m=>m.type==='ready'))
  assert.equal(JSON.parse(dom['#report'].textContent).phase,'failed')
})

async function sampleTick(t) {
  t.mock.timers.tick(500)
  await new Promise(resolve=>setImmediate(resolve))
}

test('T7: a própria leitura da medição revoga um par divergente',async t=>{
  const {dom,stats}=await playback(t)
  stats.get('r').port++
  await sampleTick(t)
  assert.equal(JSON.parse(dom['#report'].textContent).phase,'failed')
})

for (const samples of [0,undefined]) test(`T7: amostras ${samples} e sinal no worklet antes de recusa`,async t=>{
  const {dom,stats,port,pc,events}=await playback(t)
  const audio=(await pc.getStats()).get('a')
  if (samples===undefined) delete audio.totalSamplesReceived
  else audio.totalSamplesReceived=samples
  stats.set('a',audio)
  stats.set('o',{mimeType:'audio/opus',clockRate:48000})
  pc.getStats=async()=>stats
  // Falhar na primeira leitura ou após uma válida com o mesmo timestamp.
  if (samples===undefined) await sampleTick(t)
  if (port.progress) port.onmessage({data:{type:'progress',blocks:375,inputFrames:24000,
    signalBlocks:12,extra:'private.local'}})
  port.onmessage({data:{time:1,id:1}})
  port.onmessage({data:{time:1,id:null}})
  stats.get('p').state='in-progress'
  await sampleTick(t)
  const text=dom['#report'].textContent,report=JSON.parse(text)
  assert.equal(report.phase,'failed')
  assert.equal(report.transport.ice.inspection,'validate')
  assert.equal(report.transport.ice.pairState,'in-progress')
  assert.equal(report.transport.ice.reason,'selection')
  assert.equal(events.filter(e=>e==='proof').length,1)
  assert.equal(report.audio?.packetsReceived,50)
  assert.equal(report.audio.totalSamplesReceived,samples??null)
  assert.deepEqual(report.audioProbe,{progress:{blocks:375,inputFrames:24000,signalBlocks:12},
    pulses:2,identified:1,timed:1})
  assert.equal(report.sync.status,'inconclusiva')
  assert.doesNotMatch(text,/private|127\.0|56321|55432|candidate|address|sdp|ssrc/i)
})

for (const beforeReady of [false,true]) test(`T7: getStats recusado durante ${beforeReady?'aceite':'medição'} revoga a prova`,async t=>{
  const {pc,dom,events,replies}=await playback(t,{beforeReady})
  if (!beforeReady) {
    pc.getStats=async()=>{throw Error('private.local')}
    await sampleTick(t)
  } else assert.ok(!replies.some(m=>m.type==='ready'))
  const text=dom['#report'].textContent,report=JSON.parse(text)
  assert.equal(report.phase,'failed')
  assert.equal(report.transport.ice.phase,'refused')
  assert.equal(report.transport.ice.inspection,'validate')
  assert.equal(report.transport.ice.pairState,'unread')
  assert.equal(report.transport.ice.reason,'stats')
  assert.equal(report.transport.ice.validation,null)
  assert.equal(events.filter(e=>e==='proof').length,1)
  assert.equal(report.fhd.status,'inconclusiva')
  assert.doesNotMatch(text,/private|127\.0|56321|55432|candidate|address|sdp|ssrc/i)
})

async function playback(t,{remote=false,invalidAt,loss=false,lossAt=75000,pulses=false,unproved=false,beforeReady=false,offset,slowAt=Infinity,
    references=[[30,89],[90,149],[150,209]],
    changeAt=Infinity,receiver={jitterBufferTarget:null},missing=[],noInitialClock=false,startAtGap=false,deferVideo=false}={}) {
  t.mock.timers.enable({apis:['setTimeout']})
  let now=1000,hooks,paint
  t.mock.method(performance,'now',()=>now)
  const {api,pc,ws,dom,events,port,context}=browser()
  const audioNow=()=>now-.34*Math.max(0,now-1000-slowAt)
  Object.defineProperty(context,'currentTime',{get:()=>noInitialClock && now===1500?undefined:audioNow()/1000})
  context.getOutputTimestamp=()=>now===invalidAt?null:{contextTime:context.currentTime,performanceTime:now}
  const replies=[],stops=[],held=[],proofs=[]
  let decoder,drawFailed=false
  Object.assign(api,{
    VideoDecoder:class {
      static async isConfigSupported(){return {supported:true}}
      constructor(h){hooks=h;decoder=this}
      configure(){}
      decode(chunk){
        const frame={visibleRect:{width:1920,height:1080},timestamp:chunk.timestamp,
          displayWidth:1920,displayHeight:1080,close(){}}
        if (remote && chunk.timestamp>1000000) held.push(frame)
        else hooks.output(frame)
      }
      close(){events.push('decoder-closed')}
    },
    EncodedVideoChunk:class {constructor(c){Object.assign(this,c)}},
    requestAnimationFrame(f){paint=f; return 1},
    cancelAnimationFrame(){paint=null}
  })
  dom.canvas={getContext:()=>({drawImage(){if(drawFailed) throw Error('private.local')}})}
  if (remote) api.location={protocol:'https:',host:'test-only.trycloudflare.com'}
  await page.start(api,remote?{role:'viewer',key:'segredo',end(){}}:null)
  if (remote) ws.send=text=>{
    const m=JSON.parse(text)
    if(m.type==='stop') stops.push(m)
    if(m.type==='proof') proofs.push(m)
  }
  pc.ontrack({track:{kind:'audio'},receiver})
  const {stats,message}=unproved?{}:await connect(pc,ws,events,undefined,remote,remote?undefined:references)
  pc.getStats=async()=>{
    if (beforeReady) throw Error('private.local')
    const lost=loss && now>=lossAt ? 20 : 0
    return new Map([...stats,['a',{type:'inbound-rtp',id:'a',ssrc:now-1000>=changeAt?6:5,kind:'audio',
      codecId:'o',timestamp:now,packetsReceived:Math.trunc(now/20)-lost,packetsLost:lost,
      jitterBufferDelay:now*48*.04,jitterBufferEmittedCount:now*48,
      totalSamplesReceived:now*48,concealedSamples:lost*960}],['o',{mimeType:'audio/opus',clockRate:48000}]])
  }
  pc.sctp={maxMessageSize:16384}
  const control={label:'keep-fhd-control-v1',readyState:'open',ordered:true,maxRetransmits:null,
    maxPacketLifeTime:null,send:s=>replies.push(JSON.parse(s))}
  const video={...control,label:'keep-fhd-video-v1',ordered:false,maxRetransmits:0}
  pc.ondatachannel({channel:control})
  pc.ondatachannel({channel:video})
  const hello={type:'hello',version:1,format:'annex-b',codec:'avc1.42c02a',
    epoch:7,maxMessage:16384,maxFrame:2097152}
  await control.onmessage({data:JSON.stringify(hello)})
  if (unproved || beforeReady) return {dom,replies,events}
  const state={type:'state',lab:{mode:'Data',epoch:7,ackAgeMs:21,presentedSeq:0,queued:0,buffered:0},
    peerGeneration:5,mainFormat:[1920,1080,60],mainSps:[66,192,42],source:'FhdPattern',
    sourceWidth:1920,sourceHeight:1080,incompatible:0,hardware:true,localPair:true}
  await ws.onmessage({data:JSON.stringify(state)})
  const present=()=>{
    const draw=paint
    paint=null
    draw?.(now-30)
  }
  const frame=seq=>{
    const bytes=Uint8Array.from(seq?[0,0,1,65,184]:[0,0,1,103,66,192,42,0,0,1,104,206,0,0,1,101,184])
    video.onmessage({data:fragment({epoch:7,seq,key:seq===0,ptsUs:Math.round(now*1000),bytes},16384)[0].buffer})
    present()
  }
  if (!deferVideo) frame(startAtGap?3:0)
  const tick=ms=>{now+=ms;t.mock.timers.tick(ms)}
  if (remote) {
    assert.equal(replies.at(-1)?.type,deferVideo?'ready':startAtGap?'need_idr':'presented')
    return {held,decoder,get hooks(){return hooks},stops,replies,dom,present,tick,video,control,message,proofs,pc,failDraw(){drawFailed=true},
      push(seq){tick(1);frame(seq)}}
  }
  return {dom,ws,events,hooks,video,stats,port,pc,receiver,context,tick,present,replies,async advance(seconds=210){
    for (let i=1;i<=seconds*60;i++){
      now=1000+i*1000/60
      if (offset) t.mock.timers.tick(Math.floor(i*1000/60)-Math.floor((i-1)*1000/60))
      frame(i)
      if (pulses && !(i%60)) {
        const id=i/60
        if (port.progress) port.onmessage({data:{type:'progress',blocks:id*375,inputFrames:id*48000,signalBlocks:id*25}})
        await ws.onmessage({data:JSON.stringify({type:'flash',id,ptsUs:now*1000})})
        if (!missing.includes(id)) port.onmessage({data:{id,time:(audioNow()+(offset?.(id,receiver)??0))/1000}})
      }
      if (!(i%30)) {
        await message({type:'check',peerGeneration:5,round:i/30+1})
        state.lab.presentedSeq=replies.at(-1).seq
        await ws.onmessage({data:JSON.stringify(state)})
        if (offset) await new Promise(resolve=>setImmediate(resolve))
        else await sampleTick(t)
      }
    }
  }}
}

for(const limit of [64,16384]) test(`T9 parcial: identifica recusa local no hello com limite ${limit}`,async t=>{
  const s=entry(t),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  await ws.onmessage({data:'{"type":"ready"}'})
  s.pc.sctp={maxMessageSize:limit}
  const replies=[]
  const control={label:'keep-fhd-control-v1',readyState:'open',ordered:true,maxRetransmits:null,
    maxPacketLifeTime:null,send:text=>replies.push(JSON.parse(text))}
  s.pc.ondatachannel({channel:control})
  s.pc.ondatachannel({channel:{...control,label:'keep-fhd-video-v1',ordered:false,maxRetransmits:0}})
  const hello={type:'hello',epoch:1,version:limit===64?1:2,format:'annex-b',maxFrame:2097152,
    codec:'avc1.42c02a',maxMessage:16384}
  await control.onmessage({data:JSON.stringify(hello)})
  assert.deepEqual(replies,[{type:'reject',epoch:1}])
  assert.equal(s.sent.at(-1).failure?.code,'channel.reject')
  assert.deepEqual(s.ends,[true])
})

test('T9 parcial: falha do canal antes do hello não é confundida com falta de imagem',async t=>{
  const s=entry(t),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  await ws.onmessage({data:'{"type":"ready"}'})
  const channel={label:'keep-fhd-control-v1'}
  s.pc.ondatachannel({channel})
  channel.onerror(Error('private'))
  await Promise.resolve()
  assert.equal(s.sent.at(-1).failure?.code,'channel.control.error')
  assert.equal(s.sent.at(-1).partial,undefined)
  assert.deepEqual(s.ends,[true])
})

test('T9 parcial: áudio sem primeira AU no PC não inicia as janelas nem inventa imagens',async t=>{
  const s=await playback(t,{remote:true,deferVideo:true})
  for(let round=2;round<=3;round++) {
    s.tick(500)
    await s.message({type:'check',peerGeneration:5,round})
  }
  const p=s.proofs.at(-1).partial
  assert.deepEqual([p?.audioPackets,p?.audioUsefulMs,p?.audioSpanMs],[25,500,500])
  assert.equal(p.elapsedMs,0)
  assert.equal(p.decoded,undefined)
  assert.equal(p.presentedFps,undefined)
  assert.equal(p.maxPauseMs,undefined)
  s.video.onclose()
  await Promise.resolve()
  assert.equal(s.stops[0].partial.audioPackets,25)
  assert.equal(s.stops[0].report,undefined)
})

for (const role of ['viewer','light']) for (const order of ['antes da','durante a','depois da'])
  test(`T9 transição: ${role}, primeira imagem ${order} leitura da prova`,async t=>{
    const light=role==='light'
    const s=light?await lightProbes(t):await playback(t,{remote:true,deferVideo:true})
    const check=round=>s.message({type:'check',peerGeneration:5,round})
    const advance=()=>light?s.advance():s.tick(500)
    function first() {
      if (light) return s.firstImage()
      s.push(0)
      s.hooks.output(s.held.shift())
      s.present()
    }
    for (const round of [2,3]) {
      advance()
      await check(round)
    }
    assert.equal(s.proofs.at(-1).partial.audioLost,0)
    advance()
    const data=await s.pc.getStats()
    Object.assign(data.get(light?'sound':'a'),{packetsLost:5,concealedSamples:4800})
    const started=Promise.withResolvers(),pending=Promise.withResolvers()
    s.pc.getStats=()=>{started.resolve();return pending.promise}
    if (order==='antes da') first()
    const proof=check(4)
    await started.promise
    if (order==='durante a') first()
    s.tick(5)
    pending.resolve(data)
    await proof
    if (order==='depois da') first()
    s.tick(15)
    await s.message({type:'stop',reason:'host'})
    assert.equal(s.stops[0].failure.image,true)
    for (const {partial:p} of [s.proofs.at(-1),s.stops[0]]) {
      if (light) assert.deepEqual([p.rtpReceived,p.rtpReceivedMs],[45,1500])
      assert.deepEqual([p.audioLost,p.audioConcealedMs,p.audioBreaks],[5,100,0])
    }
    assert(s.stops[0].partial.audioAgeMs<=16)
    assert.equal(s.stops[0].report,undefined)
  })

test('T9 transição: a primeira coleta periódica assume antes da prova enfileirada',async t=>{
  const s=await playback(t,{remote:true,deferVideo:true})
  s.tick(500)
  await s.message({type:'check',peerGeneration:5,round:2})
  s.push(0)
  s.hooks.output(s.held.shift())
  s.present()
  s.tick(500)
  await s.message({type:'check',peerGeneration:5,round:3})
  const p=s.proofs.at(-1).partial
  assert.deepEqual([p.audioPackets,p.audioSpanMs,p.audioBreaks],[25,501,0])
  await s.message({type:'stop',reason:'host'})
})

test('T9 parcial: localizar perda e compensação no mesmo trecho de áudio entre duas provas',async t=>{
  const s=await playback(t,{remote:true,loss:true,lossAt:2000})
  const {partialSeries,verdict}=await import('./keep-fhd-remote-run.mjs')
  const series=partialSeries()
  for(let round=2;round<=4;round++) {
    s.tick(500)
    await new Promise(resolve=>setImmediate(resolve))
    await s.message({type:'check',peerGeneration:5,round})
    series.add({role:'viewer',...s.proofs.at(-1).partial})
  }
  const [base,lost,later]=series.rows.viewer
  assert.equal(base.audioLost,undefined)
  assert.deepEqual([lost.audioSpanMs,lost.audioPackets,lost.audioLost,lost.audioConcealedMs,
    lost.audioUsefulMs,lost.audioAgeMs],[500,5,20,400,100,0])
  assert.deepEqual([later.audioSpanMs,later.audioPackets,later.audioLost,later.audioConcealedMs,
    later.audioUsefulMs,later.audioBreaks],[1000,30,20,400,600,0])
  s.tick(50)
  s.video.onclose()
  await Promise.resolve()
  assert.equal(s.stops[0].partial.audioAgeMs,50)
  assert.doesNotMatch(JSON.stringify(series.rows),/ptsUs|timestamp|statsMs|ssrc|codecId|generation|address/i)
  assert.equal(verdict([lost,later],true),'inconclusiva')
})

test('T9 parcial: perda da leitura de áudio interrompe a série até duas leituras novas',async t=>{
  const s=await playback(t,{remote:true})
  const read=s.pc.getStats
  let absent=false
  s.pc.getStats=async()=>{
    const stats=await read()
    if (absent) stats.delete('a')
    return stats
  }
  const rows=[]
  for(let round=2;round<=6;round++) {
    absent=round===4
    s.tick(500)
    await new Promise(resolve=>setImmediate(resolve))
    await s.message({type:'check',peerGeneration:5,round})
    rows.push(s.proofs.at(-1).partial)
  }
  assert.deepEqual(rows.map(p=>p.audioSpanMs),[undefined,500,undefined,undefined,500])
  assert.equal(rows[2].audioLost,undefined)
  assert.equal(rows[4].audioPackets,25)
  assert.equal(rows[4].audioBreaks,1)
  assert.deepEqual(s.stops,[])
})

async function audioProofs(t,changes) {
  const s=await playback(t,{remote:true}),read=s.pc.getStats
  let change
  s.pc.getStats=async()=>{
    const stats=await read()
    Object.assign(stats.get('a'),change)
    return stats
  }
  const rows=[]
  for(const [i,values] of changes.entries()) {
    change=values
    s.tick(500)
    await new Promise(resolve=>setImmediate(resolve))
    await s.message({type:'check',peerGeneration:5,round:i+2})
    rows.push(s.proofs.at(-1).partial)
  }
  assert.deepEqual(s.stops,[])
  s.video.onclose()
  await Promise.resolve()
  return {rows,stop:s.stops[0].partial}
}

test('T9 áudio: correção tardia das perdas não oculta 100 ms de compensação',async t=>{
  const {rows:[,corrected],stop}=await audioProofs(t,[
    {packetsLost:2},{packetsLost:1,concealedSamples:4800},{packetsLost:3,concealedSamples:4800}
  ])
  assert.deepEqual([corrected.audioPackets,corrected.audioLost,corrected.audioConcealedMs,
    corrected.audioUsefulMs,corrected.audioBreaks],[25,undefined,100,400,1])
  assert.deepEqual([stop.audioLost,stop.audioLossSpanMs,stop.audioConcealedMs,
    stop.audioPlcSpanMs,stop.audioUsefulMs,stop.audioUsefulSpanMs],[2,500,100,1000,900,1000])
})

test('T9 áudio: PLC ausente não descarta a perda medida nem inventa amostras úteis',async t=>{
  const {rows:[,missing,base],stop}=await audioProofs(t,[
    {},{packetsLost:4,concealedSamples:undefined},{packetsLost:4,concealedSamples:3840},
    {packetsLost:5,concealedSamples:4800}
  ])
  assert.deepEqual([missing.audioPackets,missing.audioLost,missing.audioLossSpanMs,
    missing.audioConcealedMs,missing.audioUsefulMs],[25,4,500,undefined,undefined])
  assert.equal(base.audioPlcSpanMs,undefined)
  assert.deepEqual([stop.audioPackets,stop.audioLost,stop.audioSpanMs,stop.audioLossSpanMs,
    stop.audioConcealedMs,stop.audioPlcSpanMs,stop.audioUsefulMs],[75,5,1500,1500,20,500,480])
})

test('T9 áudio: relógio reiniciado recupera só as parciais abaixo da marca de aceite anterior',async t=>{
  const {rows:[,reset,first],stop}=await audioProofs(t,[
    {timestamp:1e9},{timestamp:50},{timestamp:550},{timestamp:1050}
  ])
  assert.equal(reset.audioSpanMs,undefined)
  assert.deepEqual([first.audioPackets,first.audioSpanMs,first.audioBreaks],[25,500,1])
  assert.deepEqual([stop.audioPackets,stop.audioSpanMs,stop.audioBreaks],[50,1000,1])
})

test('T9 parcial: troca da trilha interrompe a medição sem atravessar gerações no stop',async t=>{
  const s=await playback(t,{remote:true,changeAt:1500})
  for(let round=2;round<=4;round++) {
    s.tick(500)
    await new Promise(resolve=>setImmediate(resolve))
    if (!s.stops.length) await s.message({type:'check',peerGeneration:5,round})
  }
  assert.equal(s.stops.length,1)
  assert.equal(s.stops[0].partial.audioBreaks,1)
  assert.equal(s.stops[0].partial.audioPackets,undefined)
})

test('T9 parcial: uma recusa síncrona de decode não entra na cadência de admissões',async t=>{
  const s=await playback(t,{remote:true})
  s.push(1)
  s.tick(30)
  s.decoder.decode=()=>{throw Error('private')}
  s.push(2)
  await Promise.resolve()
  assert.equal(s.stops[0].failure.code,'video.decode')
  const p=s.stops[0].partial
  assert.deepEqual([p.reassembled,p.decoderInputs,p.decoded,p.presented],[3,2,1,1])
  assert.equal(p.maxInputPauseMs,31)
  assert.doesNotMatch(JSON.stringify(p),/private|ptsUs|epoch|seq/)
})

test('T9 parcial: prova preserva cadência, descarte antes do desenho e pausa em curso mesmo sem stop',async t=>{
  const s=await playback(t,{remote:true})
  assert.equal(s.proofs[0].partial,undefined)
  s.push(1)
  s.push(2)
  s.hooks.output(s.held.shift())
  s.hooks.output(s.held.shift())
  s.present()
  s.tick(498)
  await s.message({type:'check',peerGeneration:5,round:2})
  const p=s.proofs.at(-1).partial
  assert.equal(p.elapsedMs,500)
  assert.equal(p.decodedFps,4)
  assert.equal(p.presentedFps,2)
  assert.equal(p.skipped,1)
  assert.equal(p.maxPauseMs,498)
  assert.equal(p.maxDecodePauseMs,498)
  assert.equal(p.maxToDrawMs,0)
  assert.equal(p.peakDecoderQueue,2)
  assert.deepEqual([p.reassembled,p.decoderInputs,p.maxInputPauseMs,p.maxReassemblyPauseMs],[3,3,498,498])
  assert.deepEqual(s.stops,[])
  s.tick(100)
  s.video.onclose()
  await Promise.resolve()
  assert.equal(s.stops[0].partial.maxPauseMs,598)
  assert.equal(s.stops[0].partial.decoded,3)
  assert.equal(s.stops[0].partial.presented,2)
  assert.equal(s.stops[0].report,undefined)
  assert.doesNotMatch(JSON.stringify(s.stops),/ptsUs|address|candidate|key|port|ssrc/i)
})

for (const reason of ['lag','stall','private']) test(`T9 interrupção: leve antes da oferta recebe ${reason} sem confundir com perda do WSS`,async t=>{
  const s=entry(t,'light'),pending=s.start()
  await s.flush()
  const ws=s.sockets[0]
  ws.open()
  await pending
  await ws.onmessage({data:'{"type":"ready"}'})
  await ws.onmessage({data:JSON.stringify({type:'stop',reason})})
  ws.onclose()
  const stop=s.sent.at(-1)
  assert.equal(stop.failure.code,reason==='private'?'host':`host.${reason}`)
  assert.equal(stop.failure.image,false)
  assert.equal(stop.report,undefined)
  assert.deepEqual(s.ends,[true])
  if (reason!=='private') assert.match(s.dom['#progress'].textContent,/Full HD/)
  assert.doesNotMatch(s.dom['#progress'].textContent,/private|sinalização interrompida/)
})

for (const source of ['control','state','stop']) test(`T9 interrupção: PC recebe o motivo por ${source} e preserva o primeiro erro`,async t=>{
  const s=await playback(t,{remote:true})
  if (source==='control') await s.control.onmessage({data:'{"type":"stop","epoch":7,"reason":"lag"}'})
  if (source==='state') await s.message({type:'state',peerGeneration:5,lab:{reason:'lag'}})
  if (source==='stop') await s.message({type:'stop',reason:'lag'})
  await Promise.resolve()
  s.video.onclose()
  await s.message({type:'stop',reason:'private'})
  assert.deepEqual(s.stops.map(m=>m.failure.code),['host.lag'])
  assert.equal(s.stops[0].partial.presented,1)
  assert.equal(s.stops[0].report,undefined)
  assert.match(s.dom['#progress'].textContent,/atraso.*Full HD/i)
  assert.doesNotMatch(JSON.stringify(s.stops),/private|segredo/)
})

for(const [code,trigger] of [
  ['channel.stop',s=>s.control.onmessage({data:JSON.stringify({type:'stop',epoch:7})})],
  ['channel.video.close',s=>s.video.onclose()],
  ['channel.video.error',s=>s.video.onerror(Error('private'))],
  ['channel.control.close',s=>s.control.onclose()],
  ['channel.control.error',s=>s.control.onerror(Error('private'))],
  ['channel.protocol',s=>s.control.onmessage({data:'private'})],
  ['channel.send',s=>{s.control.send=()=>{throw Error('private')};s.push(1);s.hooks.output(s.held.shift());s.present()}]
]) test(`T9 parcial: ${code} conserva causa inicial sem texto bruto`,async t=>{
  const s=await playback(t,{remote:true})
  await trigger(s)
  s.video.onclose()
  await Promise.resolve()
  assert.deepEqual(s.stops.map(m=>m.failure.code),[code])
  assert.equal(s.stops[0].partial.presented,code==='channel.send'?2:1)
  assert.equal(s.stops[0].partial.presentedFps,undefined)
  assert.doesNotMatch(JSON.stringify(s.stops),/private|segredo/)
})

test('T9: rajada após a primeira imagem respeita quatro entradas, ordem e ACK só após desenho',async t=>{
  const s=await playback(t,{remote:true})
  for(let i=1;i<=7;i++) s.push(i)
  assert.deepEqual(s.stops,[])
  assert.equal(s.held.length,4)
  for(let i=1;i<=7;i++) {
    const frame=s.held.shift()
    assert.equal(frame.timestamp,1000000+i*1000)
    s.hooks.output(frame)
    await Promise.resolve()
    assert.equal(s.held.length,Math.min(4,7-i))
    assert.equal(s.replies.at(-1).seq,i-1)
    s.present()
    assert.equal(s.replies.at(-1).seq,i)
  }
  assert.deepEqual(s.stops,[])
})

test('T9: espera pela fila interna e cancela quadros comprimidos na lacuna',async t=>{
  const s=await playback(t,{remote:true})
  s.decoder.decodeQueueSize=4
  s.push(1)
  assert.deepEqual(s.stops,[])
  assert.equal(s.held.length,0)
  s.decoder.decodeQueueSize=3
  s.decoder.ondequeue()
  await Promise.resolve()
  assert.equal(s.held.length,1)
  for(let i=2;i<=6;i++) s.push(i)
  s.push(8)
  s.hooks.output(s.held.shift())
  s.tick(201)
  s.present()
  assert.equal(s.held.length,3)
  assert.equal(s.replies.at(-1).type,'need_idr')
  assert.deepEqual(s.stops,[])
})

test('T9 recuperação: só o desenho do IDR completo confirma a volta, inclusive com rAF antigo',async t=>{
  const s=await playback(t,{remote:true})
  const old=s.hooks
  s.push(1)
  old.output(s.held.shift())
  const bytes=new Uint8Array(18000).fill(0x55)
  bytes.set([0,0,1,65,184])
  const packets=(seq,key)=>fragment({epoch:7,seq,key,ptsUs:1000000+seq*1000,bytes},16384)
  s.video.onmessage({data:packets(2,false)[0]})
  bytes.set([0,0,1,103,66,192,42,0,0,1,104,206,0,0,1,101,184])
  const [a,b]=packets(3,true)
  s.video.onmessage({data:b})
  s.present()
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0])
  assert.equal(s.held.length,0)
  s.video.onmessage({data:a})
  assert.equal(s.held.length,1)
  old.error()
  s.hooks.output(s.held.shift())
  assert.equal(s.replies.at(-1).seq,0)
  s.present()
  assert.deepEqual(s.replies.at(-1),{type:'presented',epoch:7,seq:3,ptsUs:1003000})
  assert.deepEqual(s.stops,[])
})

function recoveryParts(seq,key=false) {
  const bytes=new Uint8Array(18000).fill(0x55)
  bytes.set(key?[0,0,1,103,66,192,42,0,0,1,104,206,0,0,1,101,184]:[0,0,1,65,184])
  return fragment({epoch:7,seq,key,ptsUs:1000000+seq*1000,bytes},16384)
}

test('T9 parcial: pedido de chave antes da primeira imagem aparece sem fabricar decodificações',async t=>{
  const s=await playback(t,{remote:true,startAtGap:true})
  s.tick(90)
  await s.message({type:'check',peerGeneration:5,round:2})
  const p=s.proofs.at(-1).partial
  assert.equal(p?.pendingIdrMs,90)
  assert.deepEqual([p.needIdr,p.reassembled,p.decoderInputs,p.presented],[1,0,0,0])
  assert.equal(p.decoded,undefined)
  assert.equal(p.maxPauseMs,undefined)
  assert.equal(p.maxInputPauseMs,undefined)
})

test('T9 parcial: remontar a chave encerra a espera mesmo com a saída do decoder pendente',async t=>{
  const s=await playback(t,{remote:true})
  const send=data=>s.video.onmessage({data})
  recoveryParts(3).forEach(send)
  assert.equal(s.replies.at(-1).type,'need_idr')
  s.tick(35)
  const [a,b]=recoveryParts(4,true)
  send(a)
  s.tick(20)
  await s.message({type:'check',peerGeneration:5,round:2})
  const first=s.proofs.at(-1).partial
  assert.equal(first.pendingIdrMs,55)
  assert.equal(first.idrAfterRequest,0)
  send(b)
  s.tick(125)
  await s.message({type:'check',peerGeneration:5,round:3})
  const next=s.proofs.at(-1).partial
  assert.deepEqual([next.reassembled,next.decoderInputs,next.decoded,next.presented],[2,2,1,1])
  assert.deepEqual([next.pendingIdrMs,next.lastIdrWaitMs,next.maxIdrWaitMs,next.idrAfterRequest],
    [undefined,55,55,1])
  assert.equal(next.maxDecodePauseMs,180)
  assert.deepEqual(s.stops,[])
})

for(const failure of ['expiração','conflito']) test(`T9 recuperação: ${failure} do delta não cancela o desenho da chave remontada`,async t=>{
  const s=await playback(t,{remote:true})
  const send=data=>s.video.onmessage({data})
  const [a,b]=recoveryParts(2,true),[delta]=recoveryParts(3)
  s.tick(1)
  send(delta)
  s.tick(39)
  send(a)
  s.tick(60)
  send(b)
  assert.equal(s.held.length,1)
  s.hooks.output(s.held.shift())
  if(failure==='conflito') {
    delta[26]^=1
    send(delta)
  }
  s.tick(5)
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0])
  s.present()
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0,2])
  assert.equal(s.replies.filter(m=>m.type==='need_idr').length,2)
  assert.deepEqual(s.stops,[])
})

for (const at of [99,101]) test(`T9 recuperação: chave em ${at} ms atravessa a quarta posição e chega ao ACK`,async t=>{
  const s=await playback(t,{remote:true})
  const send=data=>s.video.onmessage({data})
  const [a,b]=recoveryParts(5,true)
  let time=0
  const step=ms=>{s.tick(ms-time);time=ms}
  for(const [seq,ms] of [[2,33],[3,50],[4,67]]) {
    step(ms)
    recoveryParts(seq).forEach(send)
  }
  if(at===99) {step(at);send(a)}
  step(100)
  recoveryParts(6).forEach(send)
  if(at===101) {step(at);send(a)}
  step(102)
  send(b)
  for(const frame of s.held) {
    s.hooks.output(frame)
    s.present()
  }
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0,5,6])
  assert.deepEqual(s.stops,[])
})

for(const cause of ['prazo','pressão','conflito']) test(`T9 recuperação: ${cause} no quadro 62 preserva chave 65 e seus sucessores até o ACK`,async t=>{
  const s=await playback(t,{remote:true})
  let time=0
  const step=ms=>{s.tick(ms-time);time=ms}
  const send=data=>s.video.onmessage({data})
  for(const [seq,ms] of [[62,33],[63,50],[64,67],[66,100]]) {
    step(ms)
    recoveryParts(seq).forEach(send)
  }
  if(cause==='pressão') {
    step(117)
    recoveryParts(67).forEach(send)
  } else if(cause==='conflito') {
    step(117)
    const bad=recoveryParts(62)[0]
    bad[26]^=1
    send(bad)
  }
  const [a,b]=recoveryParts(65,true)
  step(cause==='prazo'?133:118)
  send(a)
  step(time+1)
  send(b)
  for(const frame of s.held) {
    s.hooks.output(frame)
    s.present()
  }
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),
    cause==='pressão'?[0,65,66,67]:[0,65,66])
  assert.deepEqual(s.stops,[])
})

test('T9 recuperação: PTS repetido na próxima chave retira a época e cancela o desenho pendente',async t=>{
  const s=await playback(t,{remote:true})
  s.push(1)
  s.hooks.output(s.held.shift())
  const partial=fragment({epoch:7,seq:2,ptsUs:1001000,key:true,bytes:new Uint8Array(17000)},16384)[0]
  s.video.onmessage({data:partial})
  s.present()
  await Promise.resolve()
  assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0])
  assert.deepEqual(s.stops.map(m=>m.failure.code),['channel.protocol'])
})

for(const code of ['video.timestamp','video.size','video.decoder','video.draw','queue.decoder','queue.frames'])
  test(`T9: ${code} encerra sem confirmar quadro nem expor o erro bruto`,async t=>{
    const s=await playback(t,{remote:true})
    s.push(1)
    if (code.startsWith('queue.')) {
      for(let i=2;i<=(code==='queue.frames'?17:5);i++) s.push(i)
      s.tick(201)
    } else if(code==='video.decoder') s.hooks.error(Error('private.local'))
    else {
      const frame=s.held.shift()
      if(code==='video.size') frame.displayWidth=1280
      if(code==='video.timestamp') frame.timestamp++
      if(code==='video.draw') s.failDraw()
      s.hooks.output(frame)
      s.present()
    }
    await Promise.resolve()
    assert.equal(s.stops.length,1)
    assert.equal(s.stops[0].failure.code,code)
    assert.equal(s.stops[0].failure.image,true)
    assert.equal(s.stops[0].report,undefined)
    assert(s.dom['#progress'].textContent.includes(code))
    assert.doesNotMatch(JSON.stringify(s.stops),/private|segredo|8\.8\.8|56321/)
    assert.deepEqual(s.replies.filter(m=>m.type==='presented').map(m=>m.seq),[0])
  })

test('diagnóstico local sem plano da origem não aprova A/V nem inventa a cobertura',async t=>{
  const {advance,dom}=await playback(t,{pulses:true,references:null})
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.fhd.status,'aprovada')
  assert.deepEqual([r.sync.status,r.sync.verdict,r.sync.expected],['inconclusiva','inconclusivo',null])
  assert.ok(r.sync.pairs>0)
})

test('diagnóstico local mede os 180 IDs previstos e mantém o primeiro pulso obrigatório',async t=>{
  const {advance,dom}=await playback(t,{pulses:true,missing:[30]})
  await advance()
  const {sync}=JSON.parse(dom['#report'].textContent)
  assert.deepEqual([sync.status,sync.expected,sync.pairs],['inconclusiva',180,179])
  assert.deepEqual(sync.windows.map(w=>w.pairs),[59,60,60])
})

for(const slowAt of [26000,45000]) test(`relógio lento a partir de ${slowAt} ms invalida só A/V mesmo com pares completos`,async t=>{
  const {advance,dom}=await playback(t,{pulses:true,offset:()=>130,slowAt})
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.fhd.status,'aprovada')
  assert.equal(r.sync.expected,180)
  assert.equal(r.sync.pairs,180)
  assert.equal(r.sync.status,'inconclusiva')
  assert.equal(r.playback.clock.failure,'skew')
  assert.equal(r.playback.clock.firstFailureMs,slowAt+500)
  assert.ok(r.playback.clock.maxSkewMs>50000)
  assert.equal(r.calibration.delayMs,slowAt===26000?0:100)
  assert.equal(r.calibration.reason,slowAt===26000?'clock':'compensated')
})

for(const lostInRun of [false,true]) test(`um pulso ausente no aquecimento; falta na prova=${lostInRun}`,async t=>{
  const {advance,dom}=await playback(t,{pulses:true,offset:()=>130,missing:lostInRun?[25,85]:[25]})
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.calibration.target,'default')
  assert.equal(r.calibration.delayMs,100)
  assert.equal(r.calibration.final.pairs,5)
  assert.equal(r.calibration.final.references.absent,1)
  assert.equal(r.fhd.status,'aprovada')
  assert.equal(r.sync.status,lostInRun?'inconclusiva':'aprovada')
  assert.equal(r.sync.missingAudio,lostInRun?1:0)
  assert.ok(r.sync.p95Ms<=50)
})

test('chave descontínua: primeiro fragmento cancela desenho e fila, só a nova chave recebe ACK',async t=>{
  const {advance,video,tick,present,replies,dom}=await playback(t,{pulses:true,offset:()=>130})
  await advance(29)
  const before=replies.length
  const bytes=new Uint8Array(17000)
  bytes.set([0,0,1,103,66,192,42,0,0,1,104,206,0,0,1,101,184])
  const parts=fragment({epoch:7,seq:1743,key:true,ptsUs:30050000,bytes},16384)
  tick(18) // Uma saída pronta para pintar, outras ainda na fila de espera.
  video.onmessage({data:parts[0].buffer})
  present()
  tick(40)
  present()
  assert.deepEqual(replies.slice(before),[])
  video.onmessage({data:parts[1].buffer})
  tick(101)
  present()
  assert.deepEqual(replies.slice(before),[{type:'presented',epoch:7,seq:1743,ptsUs:30050000}])
  video.onclose()
  await Promise.resolve()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.diagnostics.needIdr,0)
  assert.ok(r.playout.discarded>0)
})

for(const via of ['pulse','statechange','progress']) test(`suspensão breve observada via ${via} antes da primeira leitura veta A/V`,async t=>{
  const {advance,dom,context,port}=await playback(t,{pulses:true,offset:()=>130})
  context.state='suspended'
  if (via==='statechange') context.onstatechange?.()
  else if (via==='pulse') port.onmessage({data:{id:null,time:1}})
  else port.onmessage({data:{type:'progress',blocks:375,inputFrames:0,signalBlocks:0}})
  context.state='running'
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.fhd.status,'aprovada')
  assert.equal(r.sync.status,'inconclusiva')
  assert.equal(r.playback.clock.failure,'inactive')
  assert.equal(r.calibration.delayMs,0)
  assert.equal(r.calibration.reason,'clock')
})

test('ausência do relógio inicial não esconde troca da geração antes da prova',async t=>{
  const {advance,dom}=await playback(t,{changeAt:29000,pulses:true,offset:()=>130,noInitialClock:true})
  await advance(29)
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.phase,'failed')
  assert.equal(r.playback.clock.failure,'unavailable')
  assert.equal(r.calibration.reason,'generation')
  assert.equal(r.calibration.delayMs,0)
})

for(const changeAt of [29000,45000]) test(`troca de geração aos ${changeAt} ms invalida ajuste e sessão`,async t=>{
  const {advance,dom}=await playback(t,{changeAt,pulses:true,offset:()=>130})
  await advance(changeAt/1000)
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.phase,'failed')
  assert.equal(r.calibration.reason,'generation')
  assert.equal(r.calibration.delayMs,0)
  assert.equal(r.sync.status,'inconclusiva')
})

test('áudio padrão: nem lê nem altera o alvo e calibra a imagem a partir dos pulsos',async t=>{
  let accesses=0
  const receiver={
    get jitterBufferTarget(){accesses++;return 25},
    set jitterBufferTarget(v){accesses++}
  }
  const {advance,dom}=await playback(t,{receiver,pulses:true,offset:()=>136})
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(accesses,0)
  assert.equal(r.calibration.delayMs,106)
  assert.equal(r.calibration.target,'default')
  assert.equal(r.fhd.status,'aprovada')
  assert.equal(r.sync.status,'aprovada')
  assert.ok(r.sync.p95Ms<=50)
})

for(const shift of [false,true]) test(`três janelas medem a espera real sem recalibrar: mudança=${shift}`,async t=>{
  const {advance,dom}=await playback(t,{pulses:true,offset:id=>shift && id>90?220:130})
  await advance()
  const r=JSON.parse(dom['#report'].textContent)
  assert.equal(r.phase,'complete',r.fhd?.reason)
  assert.equal(r.calibration.target,'default')
  assert.equal(r.calibration.delayMs,100)
  assert.ok(r.diagnostics.maxToDrawMs>=100 && r.diagnostics.maxToDrawMs<150)
  assert.equal(r.fhd.status,'aprovada',r.fhd.reason)
  assert.equal(r.fhd.windows.length,3)
  assert.equal(r.sync.pairs,180)
  assert.deepEqual(r.sync.windows.map(w=>w.durationMs),[60000,60000,60000])
  assert.equal(r.sync.status,shift?'reprovada':'aprovada')
  assert.ok(shift?r.sync.p95Ms>100:r.sync.p95Ms<=50)
})

for (const [name,options,fhd,sync] of [
  ['perda de 20 entre 25 pacotes com pulsos intactos',{loss:true},'reprovada','aprovada'],
  ['timestamp inválido só no aquecimento',{invalidAt:5000},'aprovada','aprovada'],
  ['timestamp inválido dentro da janela',{invalidAt:85000},'aprovada','inconclusiva']
]) test(name,async t=>{
  const {advance,dom}=await playback(t,{...options,pulses:true})
  await advance()
  const report=JSON.parse(dom['#report'].textContent)
  assert.equal(report.fhd.status,fhd)
  assert.equal(report.sync.status,sync)
  assert.equal(report.audioProbe?.progress?.blocks,78750)
  assert.equal(report.audioProbe.pulses,210)
  assert.equal(report.audioProbe.timed,options.invalidAt?209:210)
  if (options.loss) {
    assert.equal(report.audio.packetsLost,20)
    assert.equal(report.fhd.windows[0].audioPackets,2980)
    assert.equal(report.fhd.windows[0].concealedSamples,19200)
  }
})

test('página simulada fecha três minutos com saída real do adaptador e sincronismo pendente',async t=>{
  const {advance,dom,events,ws}=await playback(t)
  await advance()
  ws.onclose()
  const text=dom['#report'].textContent
  const report=JSON.parse(text)
  assert.equal(report.phase,'complete',report.fhd?.reason)
  assert.equal(report.fhd.status,'aprovada',report.fhd.reason)
  assert.deepEqual(report.fhd.windows.map(w=>w.decoded),[3600,3600,3600])
  assert.equal(report.sync.status,'inconclusiva')
  assert.deepEqual(report.audioProbe,{progress:null,pulses:0,identified:0,timed:0})
  assert.ok(events.includes('stop') && events.includes('decoder-closed'))
  assert.ok(text.length<65536)
  assert.doesNotMatch(text,/ptsUs|candidate|ssrc|address|viewerId|sdp|token/i)
})

test('erro assíncrono WebCodecs encerra a sessão mesmo antes de chegar novo estado',async t=>{
  const {dom,hooks,events}=await playback(t)
  hooks.error()
  await Promise.resolve()
  const report=JSON.parse(dom['#report'].textContent)
  assert.equal(report.phase,'failed')
  assert.match(report.fhd.reason,/WebCodecs/)
  assert.ok(events.includes('stop') && events.includes('decoder-closed'))
})

test('fechamento inesperado do canal não espera a próxima amostra nem aprova o último lote',async t=>{
  const {dom,video,events}=await playback(t)
  video.onclose()
  await Promise.resolve()
  assert.equal(JSON.parse(dom['#report'].textContent).phase,'failed')
  assert.ok(events.includes('stop') && events.includes('decoder-closed'))
})
