import test from 'node:test'
import assert from 'node:assert/strict'
import { qualifyWindow, startProbe } from './keep-browser.mjs'

function series(total) {
  return Array.from({length:61}, (_,i) => ({
    ms:i*1000, currentTime:i, visible:true, generation:1, senderGeneration:73, profile:'Main',
    packetsLost:0, framesDropped:0,
    width:1920, height:1080, videoWidth:1920, videoHeight:1080,
    framesDecoded:Math.floor(i*total/60), freezeCount:0, totalFreezesDuration:0, incompatible:0,
    presentation:{incomplete:false, pauses:0, count:57},
  }))
}

test('limites usam tempo real sem arredondamento', () => {
  assert.equal(qualifyWindow(series(3420),60).status,'aprovada')
  assert.equal(qualifyWindow(series(3419),60).status,'reprovada')
  assert.equal(qualifyWindow(series(1710),30).status,'aprovada')
  const rows = series(3420)
  rows[60].ms += 10
  assert.equal(qualifyWindow(rows,60).status,'reprovada')
})

test('não une intervalos descontínuos nem aprova contagem incompleta', () => {
  for (const change of [{visible:false},{generation:2},{profile:'Light'},{videoWidth:960},
    {framesDecoded:null},{framesDecoded:1},{ms:0},{freezeCount:undefined},{incompatible:null}]) {
    const rows = series(3600)
    Object.assign(rows[25],change)
    assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
  }
  assert.equal(qualifyWindow(series(3600).slice(1),60).status,'inconclusiva')
  const rows = series(3600)
  rows.splice(20,4)
  assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
  const changed = series(3600)
  changed[10].codec='video/VP8'
  assert.equal(qualifyWindow(changed,60).status,'inconclusiva')
})

for (const key of ['packetsLost','framesDropped']) {
  test(`${key} ausente invalida a janela`, () => {
    const rows = series(3600)
    delete rows[30][key]
    assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
  })
  test(`${key} pode aumentar, mas reset intermediário invalida a janela`, () => {
    const rows = series(3600)
    rows[60][key] = 2
    assert.equal(qualifyWindow(rows,60).status,'aprovada')
    rows[29][key] = 1
    assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
  })
}

test('geração do emissor deve ser válida e contínua independentemente do observador', () => {
  for (const senderGeneration of [undefined,null,'73',-1,1.5,Number.MAX_SAFE_INTEGER+1]) {
    const rows = series(3600).map(row=>({...row,senderGeneration}))
    assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
  }
  const rows = series(3600)
  rows[30].senderGeneration = 74
  assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
})

test('duração de congelamentos ausente torna a janela inconclusiva', () => {
  const rows = series(3600)
  delete rows[30].totalFreezesDuration
  assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
})

test('reset intermediário da duração invalida até uma janela com extremos iguais', () => {
  const rows = series(3600)
  rows[29].totalFreezesDuration = 0.5
  assert.equal(qualifyWindow(rows,60).status,'inconclusiva')
})

test('duração zero é válida e aumento reprova mesmo sem aumento de freezeCount', () => {
  const rows = series(3600)
  assert.equal(qualifyWindow(rows,60).status,'aprovada')
  rows[60].totalFreezesDuration = 0.5
  assert.equal(qualifyWindow(rows,60).status,'reprovada')
})

test('reprova 540p, congelamento e incompatibilidade; callbacks são independentes', () => {
  for (const change of [{width:960,videoWidth:960,height:540,videoHeight:540},
    {freezeCount:1},{incompatible:1}]) {
    const rows = series(3600)
    Object.assign(rows[60],change)
    assert.equal(qualifyWindow(rows,60).status,'reprovada')
  }
  const rows = series(3420)
  rows[2].presentation.incomplete = true
  const q = qualifyWindow(rows,60)
  assert.equal(q.status,'aprovada')
  assert.equal(q.decodedFps,57)
  assert.deepEqual(q.presentation,{valid:false, pauses:null})
})

// Não cria oferta nem resposta. Exercita os handlers da página sem abrir sockets.
test('somente o botão encerra manualmente; falhas e timeout usam códigos fixos', async t => {
  const button = {}, output = {}
  const video = { async play() { throw new Error('private') } }
  let socket, pc, timeout, hide
  const sent = []
  const globals = {
    document: Object.assign(new EventTarget(), { querySelector: key => ({ button, video, output })[key] ?? {} }),
    location: { host: 'localhost' },
    addEventListener: (_, fn) => { hide = fn },
    MediaStream: class { addTrack() {} },
    RTCPeerConnection: class {
      constructor() { pc = this }
      close() { this.closed = true }
      async getStats() { throw new Error('private') }
    },
    WebSocket: class {
      static OPEN = 1
      readyState = 1
      constructor() { socket = this }
      send(text) { sent.push(JSON.parse(text)) }
      close() { this.closed = true }
    },
  }
  for (const [key, value] of Object.entries(globals)) {
    const old = Object.getOwnPropertyDescriptor(globalThis, key)
    t.after(() => old ? Object.defineProperty(globalThis, key, old) : delete globalThis[key])
    Object.defineProperty(globalThis, key, { value, configurable: true })
  }
  t.mock.method(globalThis, 'setTimeout', fn => { timeout = fn })
  for (const [reason, trigger] of [
    ['manual', () => button.onclick()],
    ['timeout', () => timeout()],
    ['pagehide', () => hide()],
    ['transport', () => { pc.connectionState = 'failed'; pc.onconnectionstatechange() }],
    ['signal', () => socket.onerror()],
    ['playback', () => pc.ontrack({ track: { kind: 'video' } })],
    ['probe', () => socket.onmessage({ data: '{"type":"state"}' })],
  ]) {
    await startProbe(video)
    trigger()
    await new Promise(resolve => setImmediate(resolve))
    button.onclick()
    const summary = sent.shift()
    assert.equal(summary.type, 'report')
    assert.equal(summary.report.phase, reason === 'manual' ? 'manual' : 'failed')
    assert.doesNotMatch(JSON.stringify(summary), /private/)
    assert.deepEqual(sent.splice(0), [{ type: 'stop', reason }])
    assert.ok(pc.closed && socket.closed && video.srcObject === null)
    assert.doesNotMatch(output.textContent, /private/)
  }
})

async function collectMain(t, firstTimestamp) {
  let tick, socket, callback, second = 0
  const pre = {}, output = {}, button = {}
  const video = Object.assign(new EventTarget(), {
    videoWidth:1920,videoHeight:1080,readyState:4,
    requestVideoFrameCallback(fn) { callback = fn; return 1 }, cancelVideoFrameCallback() {},
  })
  const doc = Object.assign(new EventTarget(), {hidden:false, querySelector:k=>({pre,output,button})[k]})
  for (const [key,value] of Object.entries({
    document:doc, location:{host:'localhost'}, addEventListener(){}, MediaStream:class {},
    WebSocket:class { static OPEN=1; readyState=1; constructor(){socket=this} send(){} close(){} },
    RTCPeerConnection:class {
      close(){}
      async getStats(){
        const timestamp = 1_700_000_000_000 + second*1000
        const videoTime = second === 31 ? firstTimestamp(timestamp) : timestamp
        return new Map([
          ['c',{type:'codec',mimeType:'video/H264',payloadType:102}],
          ['v',{type:'inbound-rtp',kind:'video',id:'v',codecId:'c',timestamp:videoTime,
            frameWidth:1920,frameHeight:1080,framesDecoded:57*second,bytesReceived:second*100000,
            packetsLost:0,framesDropped:0,freezeCount:0,totalFreezesDuration:0}],
          ['o',{type:'codec',mimeType:'audio/opus',clockRate:48000}],
          ['a',{type:'inbound-rtp',kind:'audio',id:'a',ssrc:1,codecId:'o',timestamp,packetsReceived:50*second,
            packetsLost:0,totalSamplesReceived:48000*second,concealedSamples:0}],
        ])
      }
    },
  })) {
    const old = Object.getOwnPropertyDescriptor(globalThis,key)
    t.after(()=>old ? Object.defineProperty(globalThis,key,old) : delete globalThis[key])
    Object.defineProperty(globalThis,key,{value,configurable:true})
  }
  t.mock.method(globalThis,'setInterval',fn=>{tick=fn;return 0})
  t.mock.method(globalThis,'setTimeout',()=>0)
  t.mock.method(performance,'now',()=>second*1000)
  await startProbe(video)
  for (second=1;second<=211;second++) {
    video.currentTime=second
    socket.onmessage({data:JSON.stringify({type:'state',requestedFps:60,profile:'Main',generation:7,
      boundPt:102,mainSps:[66,192,42],mainFormat:[1920,1080,60],mainCompatible:true,incompatible:0,
      source:'FhdPattern',sourceWidth:1920,sourceHeight:1080})})
    await new Promise(resolve=>setImmediate(resolve))
    for (let ms = second*1000-960; ms <= second*1000; ms += 40)
      callback(ms,{mediaTime:ms/1000,expectedDisplayTime:ms,presentedFrames:ms/40})
    await tick()
  }
  return JSON.parse(pre.textContent)
}

test('Main: 100 ms de atraso na primeira resposta não transforma 3420 quadros em 60,1 s em 57 FPS', async t => {
  const report = await collectMain(t, timestamp => timestamp-100)
  assert.equal(report.fhd.status,'reprovada')
  assert.equal(report.windows[0].durationMs,60100)
  assert.equal(report.fhd.windows[0].decodedFps,3420000/60100)
  assert.equal(report.fhd.windows[0].presentedFps,25)
})

test('Main: sem timestamp RTP na primeira base após aquecer, conclui como inconclusiva antes do timeout', async t => {
  const report = await collectMain(t, () => undefined)
  assert.equal(report.phase,'complete')
  assert.equal(report.windows.length,3)
  assert.equal(report.windows[0].status,'inconclusiva')
  assert.equal(report.windows[0].durationMs,null)
  assert.equal(report.windows[0].decodedFps,null)
  assert.equal(report.fhd.status,'inconclusiva')
  assert.deepEqual(report.fhd.windows,[])
})

test('Main: timestamp RTP nulo não representa o instante zero', async t => {
  const report = await collectMain(t, () => null)
  assert.equal(report.fhd.status,'inconclusiva')
  assert.equal(report.windows[0].durationMs,null)
})

test('Light a 30: três janelas após aquecimento, SPS principal incompatível e DOM preservado', async t => {
  let tick, socket, second = 0
  const sent = [], pre = {}, output = {}, button = {}, timers = new Map()
  const video = Object.assign(new EventTarget(), { videoWidth:960, videoHeight:540, readyState:4 })
  const doc = Object.assign(new EventTarget(), {hidden:false, querySelector:k=>({pre,output,button})[k]})
  for (const [key,value] of Object.entries({
    document:doc, location:{host:'localhost'}, addEventListener(){}, MediaStream:class {},
    WebSocket:class {
      static OPEN=1
      readyState=1
      constructor(){socket=this}
      send(text){sent.push(JSON.parse(text))}
      close(){this.onclose()}
    },
    RTCPeerConnection:class {
      close(){}
      async setRemoteDescription(){}
      async createAnswer(){return {type:'answer'}}
      async setLocalDescription(){}
      async getStats(){return new Map([
        ['private',{type:'codec',mimeType:'video/H264',payloadType:102}],
        ['v',{type:'inbound-rtp',kind:'video',id:'private',codecId:'private',timestamp:second*1000,
          frameWidth:960,frameHeight:540,framesDecoded:30*second,packetsReceived:second*100,
          packetsLost:second,framesDropped:0,freezeCount:0,totalFreezesDuration:0}],
      ])}
    },
  })) {
    const old = Object.getOwnPropertyDescriptor(globalThis,key)
    t.after(()=>old ? Object.defineProperty(globalThis,key,old) : delete globalThis[key])
    Object.defineProperty(globalThis,key,{value,configurable:true})
  }
  t.mock.method(globalThis,'setInterval',fn=>{tick=fn;return 0})
  t.mock.method(globalThis,'setTimeout',(fn,ms)=>{timers.set(ms,fn);return ms})
  t.mock.method(globalThis,'clearTimeout',ms=>timers.delete(ms))
  t.mock.method(performance,'now',()=>second*1000)
  await startProbe(video)
  const message = msg => socket.onmessage({data:JSON.stringify(msg)})
  message({type:'offer',sdp:{sdp:'a=fmtp:102 profile-level-id=42e02a;packetization-mode=1;level-asymmetry-allowed=1;secret=private\r\n'}})
  for (second=1;second<=211;second++) {
    video.currentTime=second
    message({type:'state',requestedFps:30,profile:'Light',generation:73,boundPt:102,
      answer:{profileLevelId:'42e01f',mode:1,asymmetry:true,secret:'private'}, reason:'principal incompatível',
      mainSps:[66,192,42],mainFormat:[1920,1080,30],mainCompatible:false,
      format:[960,540,30],sps:[66,192,31],packets:second*100,incompatible:0,secret:'private'})
    await new Promise(resolve=>setImmediate(resolve))
    await tick()
    assert.equal(timers.has(30000),false)
    if (second === 210) assert.equal(JSON.parse(pre.textContent).windows.length,2)
  }
  assert.deepEqual(sent.at(-1),{type:'stop',reason:'complete'})
  button.onclick()
  assert.doesNotMatch(pre.textContent,/private|secret|timestamp/)
  const result = JSON.parse(pre.textContent)
  assert.equal(result.phase,'complete')
  assert.equal(result.latest.senderGeneration,73)
  assert.equal(result.windows.length,3)
  for (const w of result.windows) {
    assert.equal(w.senderGeneration,73)
    assert.equal(w.offer.profileLevelId,'42e02a')
    assert.equal(w.requestedFps,30)
    assert.equal(w.mainSps[2],42)
    assert.equal(w.status,'reprovada')
    assert.match(w.reason,/SPS.*incompatível/)
    assert.equal(w.incompatible,0)
    assert.equal(w.decodedFps,30)
    assert.equal(w.packetsLost,60)
    assert.equal(w.durationMs,60000)
  }
  await startProbe(video)
  message({type:'offer',sdp:{sdp:''}})
  await new Promise(resolve=>setImmediate(resolve))
  timers.get(30000)()
  assert.deepEqual(sent.at(-1),{type:'stop',reason:'no-image'})
  assert.equal(JSON.parse(pre.textContent).phase,'failed')
  assert.deepEqual(JSON.parse(pre.textContent).windows,[])
})
