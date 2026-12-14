// B2: uma AU Annex B por sequência. Todos os inteiros em ordem de rede.
const HEADER = 26, MESSAGE = 16384, FRAME = 2097152
const IDR_RETRY_MS = 500
const REORDER_MS = 12
const u32 = n => Number.isInteger(n) && n >= 0 && n <= 0xffffffff

function ceiling(value) {
  // SCTP sinaliza ilimitado com 0; a API também pode apresentar Infinity.
  if (value === 0 || value === Infinity) return MESSAGE
  if (!u32(value) || value <= HEADER) throw RangeError('SCTP')
  return Math.min(MESSAGE,value)
}

export function fragment({epoch,seq,ptsUs,key,bytes},limit) {
  const size = ceiling(limit)-HEADER
  if (!u32(epoch) || !u32(seq) || typeof key !== 'boolean' ||
      !Number.isSafeInteger(ptsUs) || ptsUs < 0 || !(bytes instanceof Uint8Array) ||
      !bytes.length || bytes.length > FRAME) throw RangeError('AU')
  const count = Math.ceil(bytes.length/size)
  if (count > 65535) throw RangeError('fragmentos')
  return Array.from({length:count},(_,i)=>{
    const part = bytes.subarray(i*size,(i+1)*size)
    const packet = new Uint8Array(HEADER+part.length)
    const view = new DataView(packet.buffer)
    packet[0] = 1
    packet[1] = Number(key)
    view.setUint32(2,epoch)
    view.setUint32(6,seq)
    view.setBigUint64(10,BigInt(ptsUs))
    view.setUint16(18,i)
    view.setUint16(20,count)
    view.setUint32(22,bytes.length)
    packet.set(part,HEADER)
    return packet
  })
}

function parse(packet,epoch,limit) {
  if (packet instanceof ArrayBuffer) packet = new Uint8Array(packet)
  if (!(packet instanceof Uint8Array) || packet.length <= HEADER || packet.length > limit) return
  const v = new DataView(packet.buffer,packet.byteOffset,packet.length)
  if (packet[0] !== 1 || packet[1] > 1 || v.getUint32(2) !== epoch) return
  const seq = v.getUint32(6), ptsUs = Number(v.getBigUint64(10))
  const index = v.getUint16(18), count = v.getUint16(20), total = v.getUint32(22)
  const size = limit-HEADER, offset = index*size
  if (!Number.isSafeInteger(ptsUs) || !total || total > FRAME || index >= count ||
      count !== Math.ceil(total/size) || packet.length !== HEADER+Math.min(size,total-offset)) return
  return {seq,ptsUs,key:packet[1]===1,index,count,total,offset,part:packet.subarray(HEADER)}
}

// A primeira parte de cada AU estabelece a cadeia. Uma lacuna de AUs inteiras
// custa um IDR; as partes das quatro AUs abertas podem chegar em qualquer ordem.
export function createReceiver({epoch,limit,remote=false,onFrame = ()=>{},needIdr = ()=>{},
  onKeyGap = ()=>{},onInvalid = ()=>{},blocked = ()=>false}) {
  if (!u32(epoch)) throw RangeError('época')
  limit = ceiling(limit)
  const pending = new Map(), retired = new Map()
  let lastPts = -1, lastSeq = -1, highest = -1, highestPts = -1, stopped = false
  let retryTimer, retryAt, inversion, anchor, brokenTail=false

  function cancelInversion() {
    if (!inversion) return
    clearTimeout(inversion.timer)
    inversion=undefined
  }
  function clear() {
    cancelInversion()
    anchor=undefined
    brokenTail=false
    for (const f of pending.values()) clearTimeout(f.timer)
    pending.clear()
    retired.clear()
  }
  function close() {
    stopped = true
    cancelRetry()
    clear()
    return 'rejected'
  }
  function invalid() {
    close()
    if (remote) onInvalid()
    return 'rejected'
  }
  function cancelRetry() {
    clearTimeout(retryTimer)
    retryAt = undefined
  }
  // Um prazo por cadeia quebrada. Deltas não o adiam; mesmo que o IDR
  // inteiro se perca, o próximo pedido independe da chegada de pacotes.
  function requestIdr(nowMs) {
    // A chave em curso já atende ao pedido. Se falhar, o próprio prazo
    // de 100 ms retoma a repetição, sem interromper a escrita no Host.
    if (stopped || anchor!==undefined || (retryAt !== undefined && nowMs < retryAt)) return
    clearTimeout(retryTimer)
    retryAt = nowMs + IDR_RETRY_MS
    retryTimer = setTimeout(()=>requestIdr(Math.max(retryAt,performance.now())),IDR_RETRY_MS)
    needIdr(epoch)
  }
  function discard(seq) {
    clearTimeout(pending.get(seq).timer)
    pending.delete(seq)
    if (seq===anchor) anchor=undefined
  }
  // A T9 não recebe em ordem. Perder uma posição não vence posições mais
  // novas nem as lacunas onde ainda pode chegar uma chave. Guardar só os
  // números e PTS dos quatro descartes mais recentes, sem bytes de mídia.
  function retire({seq,ptsUs}) {
    cancelInversion()
    if (pending.has(seq)) discard(seq)
    retired.set(seq,ptsUs)
    if (retired.size>4) retired.delete(Math.min(...retired.keys()))
  }
  function lost(nowMs,au) {
    if (!remote) clear()
    else {
      retire(au)
      if (anchor!==undefined) {
        brokenTail=true
        return 'waiting'
      }
    }
    requestIdr(nowMs)
    return 'need_idr'
  }
  function expire(nowMs) {
    let result='waiting'
    for (const f of pending.values()) if (nowMs>=f.deadline) result=lost(nowMs,f.au)
    if (inversion && nowMs>=inversion.deadline) {
      cancelInversion()
      if (anchor!==undefined) {
        brokenTail=true
        return 'waiting'
      }
      // Só uma chave ainda pode aproveitar o sucessor, até o prazo original.
      requestIdr(nowMs)
      return 'need_idr'
    }
    return result
  }
  function checkOrder(nowMs) {
    // A inversão é do primeiro fragmento que ultrapassou a posição ausente.
    // Nem completar a chave nem receber outra AU renova esse prazo.
    if (brokenTail || (anchor===undefined && retryAt!==undefined)) return
    const base=anchor??lastSeq
    if (base<0) return requestIdr(nowMs)
    let missing=base+1
    while (pending.has(missing)) missing++
    if (missing>highest) return cancelInversion()
    if (anchor===undefined && (highest-base>pending.size+1 || blocked())) {
      // Não aposentar posições ainda não vistas. Somente uma chave pode
      // reabrir a cadeia, aproveitando o que ainda estiver dentro do prazo.
      cancelInversion()
      return requestIdr(nowMs)
    }
    let deadline=Infinity
    for (const [seq,f] of pending) {
      if (seq>missing) deadline=Math.min(deadline,f.arrived+REORDER_MS)
    }
    if (inversion?.deadline===deadline) return
    cancelInversion()
    if (!Number.isFinite(deadline)) return
    const timer=setTimeout(()=>expire(Math.max(deadline,performance.now())),Math.max(0,deadline-nowMs))
    inversion={deadline,timer}
    if (deadline<=nowMs) expire(nowMs)
  }
  function drain(nowMs) {
    let first
    while (pending.size && !stopped) {
      // A T8 admite AUs em ordem; na T9, nunca usar a ordem de chegada
      // para deduzir o predecessor de um delta.
      if (remote && retryAt!==undefined && anchor===undefined) break
      const seq=remote ? anchor??lastSeq+1 : pending.keys().next().value
      const f=pending.get(seq)
      if (!f || f.remaining) break
      discard(seq)
      const frame = f.au
      if (frame.ptsUs <= lastPts) return invalid()
      lastPts = frame.ptsUs
      lastSeq = seq
      if (frame.key) cancelRetry()
      first ??= frame
      onFrame(frame)
      if (seq === 0xffffffff) close()
      if (!stopped && brokenTail) requestIdr(nowMs)
    }
    return first ?? 'waiting'
  }
  function admitRemote(p,nowMs) {
    const {seq,key,ptsUs}=p
    if (seq<=lastSeq) return ptsUs>lastPts ? invalid() : 'rejected'
    if (ptsUs<=lastPts) return invalid()
    if (seq>highest && ptsUs<=highestPts) return invalid()
    for (const [id,pts] of retired) {
      if (id===seq) return ptsUs>pts ? invalid() : 'rejected'
      if (seq<id ? ptsUs>=pts : ptsUs<=pts) return invalid()
    }
    if (retired.size===4 && seq<Math.min(...retired.keys())) return 'rejected'
    for (const {au} of pending.values()) {
      if (seq<au.seq ? ptsUs>=au.ptsUs : ptsUs<=au.ptsUs) return invalid()
    }
    if (anchor!==undefined && seq<anchor) return 'rejected'
    if (key) {
      // Priorizar a chave nova, até se quatro predecessoras ficaram
      // incompletas. Conservar os deltas posteriores e seus prazos.
      cancelInversion()
      for (const id of pending.keys()) if (id<seq) discard(id)
      for (const id of retired.keys()) if (id<seq) retired.delete(id)
      brokenTail=retired.size!==0
    }
    if (seq>highest) {
      highest=seq
      highestPts=ptsUs
    }
    if (pending.size===4) {
      // Liberar uma única vaga, nunca a da chave residente. Uma chave
      // ultrapassada ainda pode aproveitar os deltas à sua direita.
      const oldest=Math.min(...[...pending.keys()].filter(id=>id!==anchor))
      if (!key && seq<oldest) return lost(nowMs,p)
      const victim=pending.get(oldest).au
      if (!key) lost(nowMs,victim)
      else {
        retire(victim)
        brokenTail=true
      }
    }
  }
  function pushFragment(bytes,nowMs) {
    if (stopped || !Number.isFinite(nowMs) || nowMs < 0) return 'rejected'
    expire(nowMs)
    if (stopped) return 'rejected'
    const p = parse(bytes,epoch,limit)
    if (!p) return 'rejected'
    const {seq,ptsUs,key,index,count,total,offset,part} = p
    let f = pending.get(seq)
    if (!f) {
      // Preservar também o maior PTS observado antes do descarte: pode
      // haver reinício mesmo sem uma única entrega nesta época.
      if (remote) {
        const refused=admitRemote(p,nowMs)
        if (refused) return refused
      } else {
        if (seq <= highest) {
          const newer = seq <= lastSeq ? ptsUs > lastPts : ptsUs > highestPts
          return newer ? close() : 'rejected'
        }
        const gap = seq !== highest+1
        highest = seq
        highestPts = Math.max(highestPts,ptsUs)
        if (pending.size === 4) return lost(nowMs)
        if (gap && key) {
          clear()
          if (lastSeq>=0 && retryAt===undefined) onKeyGap(epoch)
        }
        if (!key && (gap || (!pending.size && (retryAt !== undefined || lastSeq < 0)))) return lost(nowMs)
      }
      if (stopped) return 'rejected'
      f = {au:{epoch,seq,ptsUs,key,bytes:new Uint8Array(total)}, seen:new Uint8Array(count),
        remaining:count, arrived:nowMs, deadline:nowMs+100}
      pending.set(seq,f)
      // Se o callback atrasar, coalescer a partir do pedido efetivo.
      f.timer = setTimeout(()=>expire(Math.max(f.deadline,performance.now())),100)
      if (remote) {
        // Publicar somente a âncora que já ocupa uma vaga. Os callbacks
        // podem encerrar a época sincronamente e cancelar todos os prazos.
        if (key) {
          anchor=seq
          if (lastSeq>=0 && (seq!==lastSeq+1 || retryAt!==undefined)) onKeyGap(epoch)
          // A resposta começou. Uma falha desta chave é uma perda nova,
          // não uma repetição do pedido que a originou.
          cancelRetry()
        }
        if (stopped) return 'rejected'
        checkOrder(nowMs)
        if (stopped || !pending.has(seq)) return 'rejected'
      }
    }
    if (f.au.ptsUs !== ptsUs || f.au.key !== key || f.au.bytes.length !== total ||
        (f.seen[index] && !part.every((b,i)=>b === f.au.bytes[offset+i])))
      return lost(nowMs,f.au)
    if (f.seen[index]) return 'waiting'
    f.au.bytes.set(part,offset)
    f.seen[index] = 1
    f.remaining--
    return drain(nowMs)
  }
  return {pushFragment,expire,close}
}

// O chamador da bancada fornece a verificação assíncrona do decoder.
// O aceite é local a este par de canais e nunca autoriza a trilha RTP.
export function bindFhdChannels(pc,{accept,onFrame,remote=false,blocked,release = ()=>{},onGap = ()=>{}}) {
  let control, video, receiver, waiting, current, closed = false, latest = -1
  function retire(reason) {
    current = undefined
    waiting = undefined
    receiver?.close()
    receiver = undefined
    release(reason)
  }
  function close(reason='channel.protocol') {
    if (closed) return
    closed = true
    retire(reason)
  }
  function send(msg,limit) {
    const text = JSON.stringify(msg)
    if (control.readyState !== 'open' || new TextEncoder().encode(text).length > limit) {
      close('channel.send')
      return false
    }
    try { control.send(text); return true } catch { close('channel.send'); return false }
  }
  async function receive({data}) {
    if (closed || typeof data !== 'string' || data.length > 512) return close()
    let msg, local
    try {
      msg = JSON.parse(data)
      local = ceiling(pc.sctp.maxMessageSize)
    } catch { return close() }
    if (!u32(msg?.epoch)) return close()
    const {epoch} = msg
    if (msg.type === 'stop') {
      if (epoch === current)
        retire(['lag','stall'].includes(msg.reason)?`host.${msg.reason}`:'channel.stop')
      return
    }
    if (msg.type !== 'hello') return close()
    if (epoch <= latest) return
    retire('channel.epoch')
    latest = epoch
    current = epoch
    // DCEP e o hello não têm ordenação entre streams. Reter no máximo
    // a oferta mais recente enquanto o segundo canal é anunciado.
    if (!video || video.readyState === 'connecting') {
      waiting = ()=>negotiate(msg,local,data)
      return
    }
    return negotiate(msg,local,data)
  }
  async function negotiate(msg,local,data) {
    const {epoch,codec,maxMessage} = msg
    if (closed || epoch !== current) return
    const valid = control.ordered && control.maxRetransmits === null &&
      control.maxPacketLifeTime === null && video.readyState === 'open' &&
      !video.ordered && video.maxRetransmits === 0 && video.maxPacketLifeTime === null &&
      msg.version === 1 && msg.format === 'annex-b' && msg.maxFrame === FRAME &&
      typeof codec === 'string' && /^avc1\.[0-9a-f]{6}$/.test(codec) &&
      u32(maxMessage) && maxMessage > HEADER && maxMessage <= MESSAGE &&
      new TextEncoder().encode(data).length <= maxMessage
    const limit = valid ? Math.min(local,maxMessage) : local
    function reject() {
      if (current !== epoch) return
      retire('channel.reject')
      send({type:'reject',epoch},limit)
    }
    if (!valid) return reject()
    const reply = {...msg,maxMessage:limit,type:'ready'}
    if (new TextEncoder().encode(JSON.stringify(reply)).length > limit) return reject()
    function presented(seq,ptsUs) {
      if (receiver && current === epoch) send({type:'presented',epoch,seq,ptsUs},limit)
    }
    let accepted = false
    try { accepted = await accept({...reply,type:'hello'},{reject,presented}) } catch { /* recusa */ }
    if (closed || current !== epoch) return
    if (accepted !== true) return reject()
    if (send(reply,limit)) receiver = createReceiver({epoch,limit,remote,blocked,onFrame,
      onInvalid:()=>close(),
      onKeyGap:epoch=>onGap(epoch,false),
      needIdr:epoch=>{
        if (send({type:'need_idr',epoch},limit)) onGap(epoch,true)
      }})
  }
  pc.ondatachannel = ({channel})=>{
    if (closed) return
    if (channel.label === 'keep-fhd-control-v1' && !control) {
      control = channel
      control.onmessage = receive
    } else if (channel.label === 'keep-fhd-video-v1' && !video) {
      video = channel
      video.binaryType = 'arraybuffer'
      video.onmessage = ({data})=>receiver?.pushFragment(data,performance.now())
    } else return close()
    const kind=channel===video?'video':'control'
    channel.onclose=()=>close(`channel.${kind}.close`)
    channel.onerror=()=>close(`channel.${kind}.error`)
    if (channel === video) {
      video.onopen = ()=>{
        const start = waiting
        waiting = undefined
        return start?.()
      }
      if (video.readyState === 'open') return video.onopen()
    }
  }
  return close
}
