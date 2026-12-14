// B1 somente. Um pacote por unidade de acesso; ordem de rede, sem AVCC.
function unpack(buffer) {
  if (!(buffer instanceof ArrayBuffer) || buffer.byteLength <= 12 ||
      buffer.byteLength > 12 + 2*1024*1024) throw Error()
  const view = new DataView(buffer)
  const flag = view.getUint8(1)
  if (flag > 1) throw Error()
  return {epoch:view.getUint8(0), key:flag === 1, seq:view.getUint16(2),
    ptsUs:Number(view.getBigUint64(4)), bytes:new Uint8Array(buffer,12)}
}

// O Rust já validou as referências e o recorte pelo active_sps.
function annexB(bytes, key, codec) {
  let sps = false, pps = false, picture = false
  for (let i=0; i+3<bytes.length; i++) {
    if (bytes[i] || bytes[i+1] || bytes[i+2] !== 1) continue
    const type = bytes[i+3] & 31
    if (codec && !key && (type === 7 || type === 8)) return false
    if (type === 7) {
      if (codec && codec !== 'avc1.' + Array.from(bytes.subarray(i+4,i+7),
        b=>b.toString(16).padStart(2,'0')).join('')) return false
      sps = true
    }
    if (type === 8) pps = sps
    if (type >= 1 && type <= 5) {
      if (key ? type !== 5 || !pps : type !== 1) return false
      picture = true
    }
    i += 3
  }
  return picture
}

// B3. O chamador desenha sincronamente e confirma com true. O ACK mede
// desenho em rAF, não a saída física do monitor nem o callback do decoder.
export function createContinuousDecoder({draw,onEvent = ()=>{},onCapacity,remote=false},api = globalThis) {
  let active
  const full=r=>r.pending.length>=4 || r.decoder?.decodeQueueSize>=4
  function release() {
    const r = active
    active = undefined
    if (!r) return
    if (r.raf !== undefined) api.cancelAnimationFrame(r.raf)
    r.next?.frame.close()
    if (r.decoder && r.decoder.state !== 'closed') r.decoder.close()
  }
  function present(r,at) {
    if (active !== r) return
    const {frame,meta} = r.next
    r.raf = r.next = undefined
    let reason='video.draw'
    try {
      if (api.document?.hidden || draw(frame,meta,at) !== true) return r.reject(reason)
      reason='video.present'
      onEvent({...meta,type:'presented',at})
      r.presented(meta.seq,meta.ptsUs)
    } catch { r.reject(reason) } finally { frame.close() }
  }
  function output(r,frame) {
    if (r !== active) return frame.close()
    try {
      const meta = r.pending.shift()
      if (!meta) throw Error()
      const {width,height} = frame.visibleRect??{}
      const wrongTime = frame.timestamp !== meta.ptsUs
      if (wrongTime || width !== 1920 || height !== 1080 ||
          frame.displayWidth !== width || frame.displayHeight !== height) {
        frame.close()
        return r.reject(wrongTime?'video.timestamp':'video.size')
      }
      onEvent({...meta,type:'decoded',width,height,at:performance.now()})
      if (r.next) {
        onEvent({...r.next.meta,type:'skipped'})
        r.next.frame.close()
      }
      r.next = {frame,meta}
      r.raf ??= api.requestAnimationFrame(at=>present(r,at))
      if (onCapacity) onCapacity()
    } catch {
      if (r.next?.frame !== frame) frame.close()
      r.reject('video.output')
    }
  }
  function configure(r) {
    r.decoder = new api.VideoDecoder({
      output:f=>output(r,f),
      error:()=>{ if (active === r) r.reject('video.decoder') }
    })
    if (onCapacity) r.decoder.ondequeue=()=>{if (active===r) onCapacity()}
    r.decoder.configure(r.config)
  }
  async function accept({epoch,codec},hooks) {
    const config = {codec,codedWidth:1920,codedHeight:1080,optimizeForLatency:true}
    const r = active = {epoch,codec,config,pending:[],...hooks}
    const {supported} = await api.VideoDecoder.isConfigSupported(config)
    if (!supported || active !== r || typeof draw !== 'function') return false
    configure(r)
    return active === r
  }
  // Mesma época de transporte, outra cadeia de referência. Invalidar também
  // o desenho pendente e as closures do decoder que podem executar mais tarde.
  function discardChain({epoch,codec,config,reject,presented}) {
    release()
    return active = {epoch,codec,config,reject,presented,pending:[]}
  }
  function onGap(epoch,requested=true) {
    if (active?.epoch !== epoch) return
    if (active.decoder) discardChain(active)
    if (requested) onEvent({type:'need_idr',epoch,at:performance.now()})
  }
  function onFrame({epoch,seq,ptsUs,key,bytes}) {
    let r = active
    if (!r || r.epoch !== epoch) return
    try {
      if (!annexB(bytes,key,r.codec)) return r.reject('video.bitstream')
      // Um salto diretamente para chave não dispara need_idr na remontagem.
      if (r.lastSeq !== undefined && seq !== r.lastSeq+1) r = discardChain(r)
      if (!r.decoder) {
        if (!key) return
        configure(r)
      }
      if (full(r)) return r.reject('video.queue')
      r.lastSeq = seq
      const meta = {epoch,seq,ptsUs,key}
      r.pending.push(meta)
      const queue=r.pending.length
      if (!remote) onEvent({...meta,type:'received',queue,at:performance.now()})
      r.decoder.decode(new api.EncodedVideoChunk({
        type:key ? 'key' : 'delta',timestamp:ptsUs,data:bytes
      }))
      // Na T9 só houve admissão se o WebCodecs aceitou a chamada.
      if (remote) onEvent({...meta,type:'received',queue,at:performance.now()})
    } catch { r.reject('video.decode') }
  }
  return {accept,onFrame,release,onGap,get blocked(){return !!(onCapacity && active && full(active))}}
}

export function createDecodeSession(send, api = globalThis) {
  let active, stopped = false, next = 1, lastPts = -1

  function release() {
    const decoder = active?.decoder
    active = undefined
    if (decoder && decoder.state !== 'closed') decoder.close()
  }
  function close() {
    stopped = true
    release()
  }
  function fail(stage) {
    if (stopped) return
    close()
    send({type:'error', stage})
  }

  async function configure({epoch, codec}) {
    if (active || epoch !== next || epoch > 2 || !/^avc1\.[\da-f]{6}$/i.test(codec)) throw Error()
    const run = {epoch, seq:0, frames:[], accepting:false}
    active = run
    if (typeof api.VideoDecoder !== 'function' ||
        typeof api.VideoDecoder.isConfigSupported !== 'function' ||
        typeof api.EncodedVideoChunk !== 'function') return fail('api')
    const config = {codec, codedWidth:1920, codedHeight:1080}
    let stage = 'support'
    try {
      const {supported} = await api.VideoDecoder.isConfigSupported(config)
      if (!supported) return fail(stage)
      if (stopped) return
      stage = 'configure'
      run.decoder = new api.VideoDecoder({
        error:() => fail('decode'),
        output(frame) {
          try {
            if (run !== active || run.frames.length >= run.seq) return fail('decode')
            const {width, height} = frame.visibleRect
            run.frames.push([frame.timestamp, width, height, frame.displayWidth, frame.displayHeight])
          } catch {
            fail('decode')
          } finally {
            frame.close()
          }
        }
      })
      run.decoder.configure(config)
      run.accepting = true
      send({type:'ready', epoch})
    } catch {
      fail(stage)
    }
  }

  function decodeAccessUnit({epoch, seq, ptsUs, key, bytes}) {
    const run = active
    if (!run?.accepting || epoch !== run.epoch || seq !== run.seq ||
        seq >= (epoch === 1 ? 180 : 1) || (!seq && !key) ||
        !Number.isSafeInteger(ptsUs) || ptsUs <= lastPts || !annexB(bytes,key)) return false
    run.seq++
    lastPts = ptsUs
    try {
      run.decoder.decode(new api.EncodedVideoChunk({
        type:key ? 'key' : 'delta', timestamp:ptsUs, data:bytes
      }))
      return !stopped
    } catch {
      fail('decode')
      return false
    }
  }

  async function receive(data) {
    if (stopped) return
    try {
      if (typeof data !== 'string') {
        if (!decodeAccessUnit(unpack(data))) fail('transfer')
        return
      }
      if (data.length > 65536 || new TextEncoder().encode(data).length > 65536) throw Error()
      const msg = JSON.parse(data)
      if (msg.type === 'configure') return await configure(msg)
      const run = active
      if (msg.type !== 'flush' || !run?.accepting || msg.epoch !== run.epoch) throw Error()
      run.accepting = false
      try {
        await run.decoder.flush()
      } catch {
        return fail('flush')
      }
      if (stopped) return
      release()
      next++
      send({type:'result', epoch:run.epoch, frames:run.frames})
    } catch {
      fail('transfer')
    }
  }
  return {receive, decodeAccessUnit, close}
}

if (globalThis.document?.body?.dataset.mode === 'decode') {
  const socket = new WebSocket(`ws://${location.host}/ws`)
  socket.binaryType = 'arraybuffer'
  const lab = createDecodeSession(msg => {
    if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(msg))
  })
  socket.onmessage = event => lab.receive(event.data)
  socket.onclose = lab.close
  socket.onerror = lab.close
}
