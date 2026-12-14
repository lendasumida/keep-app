import test from 'node:test'
import assert from 'node:assert/strict'
import { createDeliveryReader, readSender, summarizeDelivery } from './keep-delivery.mjs'

const counters = ['bytesReceived', 'framesDecoded', 'framesDropped', 'packetsLost',
  'freezeCount', 'totalFreezesDuration']
const rows = (frames = 3420) => Array.from({length:61}, (_,i) => ({
  ms:100+i*1000, generation:1, visible:true, codec:'video/VP9',
  width:1920, height:1080, videoWidth:1920, videoHeight:1080,
  bytesReceived:500+i*1e6, framesDecoded:500+Math.floor(i*frames/60),
  framesDropped:2, packetsLost:2, freezeCount:2, totalFreezesDuration:.5
}))

test('rate_thresholds', () => {
  assert.deepEqual(summarizeDelivery(rows(),60), {status:'aprovada',codec:'video/VP9',
    width:1920,height:1080,decodedFps:57,receivedKbps:8000,reason:'1080p60'})
  assert.equal(summarizeDelivery(rows(3419),60).status,'reprovada')
  assert.equal(summarizeDelivery(rows(1710),30).status,'parcial')
  assert.equal(summarizeDelivery(rows(1709),30).status,'reprovada')
  const light = rows(3600).map(r => ({...r,width:960,videoWidth:960,height:540,videoHeight:540}))
  assert.equal(summarizeDelivery(light,60).status,'reprovada')
  for (const key of ['freezeCount','totalFreezesDuration']) {
    const data = rows()
    data.at(-1)[key]++
    assert.equal(summarizeDelivery(data,60).status,'reprovada')
  }
})

test('continuity', () => {
  for (const change of [{generation:2},{codec:'video/H264'},{codec:'video/rtx'},
    {visible:false},{videoWidth:960},{height:540,videoHeight:540},{ms:100},
    ...Object.keys(rows()[0]).map(k => ({[k]:null})), ...counters.map(k => ({[k]:0}))]) {
    const data = rows()
    Object.assign(data[30],change)
    assert.equal(summarizeDelivery(data,60).status,'inconclusiva',JSON.stringify(change))
  }
  for (const data of [[],rows().slice(1),rows().filter((_,i) => i!==2 && i!==3)])
    assert.equal(summarizeDelivery(data,60).status,'inconclusiva')
})

function fixture() {
  const page = Object.assign(new EventTarget(),{hidden:false})
  const track = {kind:'video',id:'private-track'}
  const video = {videoWidth:1920,videoHeight:1080,srcObject:{getVideoTracks:()=>[track]}}
  const codec = {type:'codec',mimeType:'video/H264',payloadType:118,
    sdpFmtpLine:'profile-level-id=42e01f;private-value'}
  const stream = {type:'inbound-rtp',kind:'video',id:'private-stream',trackIdentifier:'private-track',
    codecId:'private-codec',ssrc:123456789,frameWidth:1920,frameHeight:1080}
  const stats = new Map([
    ['repair',{...stream,codecId:'rtx'}],['rtx',{type:'codec',mimeType:'video/rtx'}],
    ['audio',{...stream,kind:'audio'}],['private-stream',stream],['private-codec',codec],
    ['ice',{type:'local-candidate',address:'private-address'}]
  ])
  const pc = Object.assign(new EventTarget(),{getStats:async()=>stats})
  const set = row => {
    stream.timestamp = row.ms
    for (const k of counters) stream[k] = row[k]
  }
  set(rows()[0])
  return {pc,video,page,stats,stream,codec,set}
}

test('T9 leve: contadores opcionais vêm da trilha principal sem copiar identificadores',async()=>{
  const {pc,video,page,stream}=fixture()
  Object.assign(stream,{framesReceived:52,nackCount:2,pliCount:1})
  const reader=createDeliveryReader(pc,video,page)
  const row=await reader.sample(true)
  assert.deepEqual([row.framesReceived,row.nackCount,row.pliCount],[52,2,1])
  assert.doesNotMatch(JSON.stringify(row),/private|ssrc/i)
  stream.framesReceived=-1
  assert.equal((await reader.sample(true)).framesReceived,null)
  assert.equal((await reader.sample()).nackCount,undefined)
  reader.stop()
})

for (const scenario of ['multivídeo','divergente','indisponível','troca durante getStats','único']) {
  test(`sem trackIdentifier: receptor ${scenario}`, async () => {
    const {pc,video,page,stats,stream} = fixture()
    delete stream.trackIdentifier
    const [track] = video.srcObject.getVideoTracks()
    const receiver = {track}
    const other = {track:{kind:'video',id:'private-other'}}
    let receivers = [{track:{kind:'audio'}},receiver]
    if (scenario === 'multivídeo') receivers.push(other)
    if (scenario === 'divergente') receivers = [other]
    if (scenario !== 'indisponível') pc.getReceivers = () => receivers
    if (scenario === 'troca durante getStats') pc.getStats = async () => {
      receivers = [{track}]
      return stats
    }
    const reader = createDeliveryReader(pc,video,page)
    const sample = await reader.sample()
    reader.stop()
    if (scenario !== 'único') return assert.equal(sample,null)
    assert.equal(sample.codec,'video/H264')
    assert.doesNotMatch(JSON.stringify(sample),/private|123456789/)
  })
}

test('primary_codec: lê a trilha exibida e todos os contadores sem exportar IDs', async () => {
  const {pc,video,page,stats,stream,set} = fixture()
  stats.set('other',{...stream,trackIdentifier:'other'})
  const reader = createDeliveryReader(pc,video,page)
  const data = []
  for (const row of rows()) {
    set(row)
    const sample = await reader.sample()
    data.push(sample)
    for (const k of counters) assert.equal(sample[k],row[k])
    assert.equal(sample.rtpPt,118)
    assert.equal(sample.codec,'video/H264')
  }
  assert.equal(summarizeDelivery(data,60).status,'aprovada')
  assert.doesNotMatch(JSON.stringify(data),/private|123456789/)
  stats.set('duplicate',{...stream,id:'private-second'})
  assert.equal(await reader.sample(),null)
  stats.delete('duplicate')
  stats.delete('private-codec')
  assert.equal(await reader.sample(),null)
  stats.delete('private-stream')
  assert.equal(await reader.sample(),null)
  reader.stop()
})

test('reconexão, troca de RTP, aba oculta e erro de leitura quebram a geração', async () => {
  const {pc,video,page,stream,stats} = fixture()
  const reader = createDeliveryReader(pc,video,page)
  let previous = await reader.sample()
  for (const change of [()=>stream.ssrc++,()=>pc.dispatchEvent(new Event('connectionstatechange')),
    ()=>page.dispatchEvent(new Event('visibilitychange')),async()=>{
      pc.getStats = async()=>{throw Error('private')}
      assert.equal(await reader.sample(),null)
      pc.getStats = async()=>stats
    }]) {
    await change()
    stream.timestamp += 1000
    const next = await reader.sample()
    assert.notEqual(next.generation,previous.generation)
    previous = next
  }
  stream.framesDropped = 'private'
  assert.equal((await reader.sample()).framesDropped,null)
  reader.stop()
  assert.equal(await reader.sample(),null)
})

test('emissor: usa mediaSourceId e saída observada, sem inferir captura', async () => {
  const {pc,stats,stream} = fixture()
  const out = {...stream,type:'outbound-rtp',mediaSourceId:'private-source',framesPerSecond:30,
    frameWidth:960,frameHeight:540,qualityLimitationReason:'cpu'}
  stats.set('out',out)
  stats.set('private-source',{type:'media-source',kind:'video',width:1920,height:1080,framesPerSecond:60})
  const result = await readSender(pc)
  assert.deepEqual(result.capture,{width:1920,height:1080,fps:60})
  assert.deepEqual(result.output,{width:960,height:540,fps:30,codec:'video/H264',rtpPt:118})
  assert.equal(result.qualityLimitationReason,'cpu')
  assert.doesNotMatch(JSON.stringify(result),/private/)
  stats.delete('private-source')
  out.qualityLimitationReason = 'private'
  assert.equal((await readSender(pc)).capture,null)
  assert.equal((await readSender(pc)).qualityLimitationReason,null)
  stats.set('second',{...out})
  assert.equal(await readSender(pc),null)
})

test('leitores sucessivos não unem conexões; troca durante getStats invalida a amostra', async () => {
  const {pc,video,page,stats} = fixture()
  const first = createDeliveryReader(pc,video,page)
  const a = await first.sample()
  first.stop()
  const next = createDeliveryReader(pc,video,page)
  assert.notEqual((await next.sample()).generation,a.generation)
  pc.getStats = async () => {
    video.srcObject.getVideoTracks = () => [{id:'private-track'},{id:'other'}]
    return stats
  }
  assert.equal(await next.sample(),null)
  next.stop()
})
