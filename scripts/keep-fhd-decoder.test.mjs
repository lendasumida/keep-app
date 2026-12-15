import test from 'node:test'
import assert from 'node:assert/strict'
import { createDecodeSession } from './keep-fhd-decoder.mjs'

const key = Uint8Array.of(0,0,0,1,0x67,0x42,0xc0,0x2a,0x80,0,0,1,0x68,0xc0,0,0,1,0x65,0xaa)
const delta = Uint8Array.of(0,0,1,0x41,0x80)
const configure = epoch => JSON.stringify({type:'configure',epoch,codec:'avc1.42c02a'})
const flush = epoch => JSON.stringify({type:'flush',epoch})

function packet(epoch, seq, pts, bytes = seq ? delta : key) {
  const buffer = new ArrayBuffer(12 + bytes.length)
  const header = new DataView(buffer)
  header.setUint8(0, epoch)
  header.setUint8(1, seq ? 0 : 1)
  header.setUint16(2, seq)
  header.setBigUint64(4, BigInt(pts))
  new Uint8Array(buffer, 12).set(bytes)
  return buffer
}

// Simulação da API externa: retém todas as saídas até a drenagem.
function setup(fault) {
  const responses = [], decoders = [], probes = [], closed = []
  class VideoDecoder {
    static async isConfigSupported(config) {
      probes.push(config)
      return {supported:fault !== 'support'}
    }
    constructor({output, error}) {
      this.output = output
      this.error = error
      this.chunks = []
      this.flushes = 0
      decoders.push(this)
    }
    configure(config) {
      if (fault === 'configure') throw Error()
      this.config = config
    }
    decode(chunk) {
      if (fault === 'decode') throw Error()
      this.chunks.push(chunk)
    }
    async flush() {
      this.flushes++
      if (fault === 'flush') throw Error()
      for (const {timestamp} of this.chunks) {
        const visibleRect = fault === 'output' ? null : {width:1920,height:1080}
        this.output({timestamp:timestamp+1, visibleRect, displayWidth:1920, displayHeight:1078,
          close:() => closed.push(timestamp)})
      }
    }
    close() { this.closed = true }
  }
  class EncodedVideoChunk {
    constructor(init) { Object.assign(this, init) }
  }
  const lab = createDecodeSession(msg => responses.push(msg), {VideoDecoder, EncodedVideoChunk})
  return {lab, responses, decoders, probes, closed}
}

test('espera SPS, PPS e IDR em ordem e descarta delta órfão sem alimentar o decoder', async () => {
  const {lab, decoders} = setup()
  await lab.receive(configure(1))
  const first = {epoch:1, seq:0, ptsUs:11, key:true, bytes:key}
  for (const bytes of [delta, key.slice(9), key.slice(0,14), key.slice(14),
    Uint8Array.of(...key.slice(14), ...key.slice(0,14))]) {
    assert.equal(lab.decodeAccessUnit({...first,key:bytes !== delta,bytes}), false)
  }
  assert.equal(lab.decodeAccessUnit(first), true)
  assert.equal(decoders[0].chunks.length, 1)
})

test('Annex B intacto, PTS em µs, evidência vem da saída e não da entrada; novo decoder no reinício', async () => {
  const {lab, responses, decoders, probes, closed} = setup()
  const pts = 0x0102030405
  await lab.receive(configure(1))
  assert.deepEqual(responses, [{type:'ready',epoch:1}])
  assert.equal(probes[0].codec, 'avc1.42c02a')
  assert.deepEqual(decoders[0].config, probes[0])
  assert.ok(!('description' in decoders[0].config))
  for (let i=0; i<180; i++) await lab.receive(packet(1,i,pts+i))
  assert.equal(decoders[0].flushes, 0)
  assert.equal(responses.length, 1)
  const chunks = decoders[0].chunks
  assert.deepEqual(chunks[0].data, key)
  assert.deepEqual(chunks[1].data, delta)
  assert.equal(chunks[0].type,'key')
  assert.equal(chunks[1].type,'delta')
  assert.equal(chunks[1].timestamp,pts+1)
  await lab.receive(flush(1))
  assert.equal(decoders[0].flushes, 1)
  assert.equal(decoders[0].closed, true)
  assert.equal(closed.length, 180)
  assert.equal(responses[1].frames.length, 180)
  assert.deepEqual(responses[1].frames[0], [pts+1,1920,1080,1920,1078])
  await lab.receive(configure(2))
  assert.deepEqual(responses[2], {type:'ready',epoch:2})
  assert.equal(lab.decodeAccessUnit({epoch:1,seq:0,ptsUs:pts+200,key:true,bytes:key}), false)
  assert.equal(lab.decodeAccessUnit({epoch:2,seq:0,ptsUs:pts+200,key:false,bytes:delta}), false)
  await lab.receive(packet(2,0,pts+200))
  await lab.receive(flush(2))
  assert.equal(decoders[1].chunks.length, 1)
  assert.equal(decoders[1].closed, true)
  assert.equal(closed.length, 181)
  assert.deepEqual(responses[3], {type:'result',epoch:2,frames:[[pts+201,1920,1080,1920,1078]]})
})

test('protocolo rejeita PTS repetido ou regressivo, lacuna, geração indevida e chave falsa', async () => {
  for (const next of [packet(1,1,42), packet(1,1,41), packet(1,2,43), packet(2,0,43),
    packet(1,1,43,key), configure(2), flush(2)]) {
    const {lab, responses, decoders} = setup()
    await lab.receive(configure(1))
    await lab.receive(packet(1,0,42))
    await lab.receive(next)
    assert.equal(responses.at(-1).type, 'error')
    assert.equal(decoders[0].chunks.length, 1)
    assert.equal(decoders[0].closed, true)
  }
})

test('limite de 2 MiB além do cabeçalho, texto separado e campos estritos', async () => {
  const bytes = new Uint8Array(2*1024*1024)
  bytes.set(key)
  const {lab, decoders} = setup()
  await lab.receive(configure(1))
  await lab.receive(packet(1,0,0,bytes))
  assert.equal(decoders[0].chunks[0].data.length, bytes.length)
  const badFlag = packet(1,0,1)
  new DataView(badFlag).setUint8(1,2)
  for (const bad of [new ArrayBuffer(12),badFlag,packet(1,0,2**53),
    packet(1,0,0,new Uint8Array(bytes.length+1)), ' '.repeat(65536)+flush(1)]) {
    const {lab, responses} = setup()
    await lab.receive(configure(1))
    await lab.receive(bad)
    assert.deepEqual(responses.at(-1), {type:'error',stage:'transfer'})
  }
})

test('B1: API WebCodecs ausente ou incompleta é distinta de codec sem suporte', async () => {
  for (const api of [{}, {VideoDecoder:class {},EncodedVideoChunk:class {}},
    {VideoDecoder:class {static isConfigSupported(){return {supported:true}}}}]) {
    const replies=[]
    const lab=createDecodeSession(msg=>replies.push(msg),api)
    await lab.receive(configure(1))
    assert.deepEqual(replies,[{type:'error',stage:'api'}])
  }
})

for (const fault of ['support','configure','decode','flush','output','callback']) {
  test(`falha terminal em ${fault} fecha recursos sem confirmação falsa`, async () => {
    const {lab, responses, closed, decoders} = setup(fault)
    await lab.receive(configure(1))
    await lab.receive(packet(1,0,42))
    if (fault === 'callback') decoders[0].error(Error())
    await lab.receive(flush(1))
    assert.deepEqual(responses.at(-1), {type:'error',
      stage:['callback','output'].includes(fault) ? 'decode' : fault})
    assert.ok(!responses.some(m => m.type === 'result'))
    if (fault !== 'support') assert.equal(decoders[0].closed,true)
    if (fault === 'output') assert.deepEqual(closed, [42])
  })
}
