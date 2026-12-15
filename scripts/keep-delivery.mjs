const counters = ['bytesReceived','framesDecoded','framesDropped','packetsLost',
  'freezeCount','totalFreezesDuration']
const codecs = ['video/H264','video/VP8','video/VP9','video/AV1','video/H265']
const count = x => Number.isSafeInteger(x) && x >= 0
const dimension = x => count(x) && x > 0 ? x : null
const number = x => Number.isFinite(x) && x >= 0 ? x : null
const counter = (key,x) => key === 'totalFreezesDuration' ? number(x) : count(x) ? x : null

export function sameDeliveryCounters(a,b) {
  return counters.every(key => a[key] === b[key])
}

export function validDeliveryCounters(row,prev) {
  return counters.every(k => counter(k,row[k]) !== null && (!prev || row[k] >= prev[k]))
}

export function summarizeDelivery(rows, fps) {
  const unknown = reason => ({status:'inconclusiva',codec:null,width:null,height:null,
    decodedFps:null,receivedKbps:null,reason})
  if (!Array.isArray(rows) || rows.length < 2 || ![30,60].includes(fps))
    return unknown('janela ou alvo ausente')
  const first = rows[0], last = rows.at(-1)
  for (const [i,row] of rows.entries()) {
    const prev = rows[i-1]
    if (!row || number(row.ms) === null || (prev && (row.ms <= prev.ms || row.ms-prev.ms > 2000)))
      return unknown('leitura ausente ou descontínua')
    if (row.visible !== true || !count(row.generation) || row.generation !== first.generation ||
        !codecs.includes(row.codec) || row.codec !== first.codec || row.rtpPt !== first.rtpPt)
      return unknown('visibilidade, geração ou codec')
    if (!dimension(row.width) || !dimension(row.height) || row.width !== row.videoWidth ||
        row.height !== row.videoHeight || row.width !== first.width || row.height !== first.height)
      return unknown('formato ausente, alterado ou divergente')
    if (!validDeliveryCounters(row,prev))
      return unknown('contador ausente ou reiniciado')
  }
  const ms = last.ms-first.ms
  if (ms < 60_000) return unknown('menos de 60 s')
  const {codec,width,height} = first
  const decodedFps = 1000*(last.framesDecoded-first.framesDecoded)/ms
  const receivedKbps = 8*(last.bytesReceived-first.bytesReceived)/ms
  const result = (status,reason) => ({status,codec,width,height,decodedFps,receivedKbps,reason})
  if (last.freezeCount > first.freezeCount || last.totalFreezesDuration > first.totalFreezesDuration)
    return result('reprovada','congelamento')
  if (width !== 1920 || height !== 1080) return result('reprovada','sem 1920×1080')
  if (decodedFps < fps*.95) return result('reprovada','cadência insuficiente')
  return fps === 30 ? result('parcial','1080p30') : result('aprovada','1080p60')
}

// Só ignorar reparo identificado. Um segundo fluxo sem codec não é desambiguável.
function primary(stats,type,trackId) {
  let selected
  for (const stream of stats.values()) {
    if (stream.type !== type || stream.kind !== 'video') continue
    if (trackId && stream.trackIdentifier && stream.trackIdentifier !== trackId) continue
    const entry = stats.get(stream.codecId)
    if (entry?.type !== 'codec' || typeof entry.mimeType !== 'string') return null
    if (/^video\/(?:rtx|red|ulpfec|flexfec-03)$/i.test(entry.mimeType)) continue
    const codec = codecs.find(c => c.toLowerCase() === entry.mimeType.toLowerCase())
    if (selected || !codec) return null
    const pt = entry.payloadType
    selected = {stream,codec,rtpPt:count(pt) && pt <= 127 ? pt : null}
  }
  return selected
}

function soleVideoReceiver(pc,track) {
  try {
    const receivers = pc.getReceivers().filter(r => r.track.kind === 'video')
    return receivers.length === 1 && receivers[0].track === track ? receivers[0] : null
  } catch {
    return null
  }
}

let nextGeneration = 0

// Uma instância por conexão. Apenas a impressão efêmera fica entre leituras.
export function createDeliveryReader(pc,video,page = document) {
  let generation = 0, previous, stopped = false, busy = false
  const boundary = () => { generation = ++nextGeneration; previous = undefined }
  page.addEventListener('visibilitychange',boundary)
  pc.addEventListener('connectionstatechange',boundary)
  function stop() {
    stopped = true
    boundary()
    page.removeEventListener('visibilitychange',boundary)
    pc.removeEventListener('connectionstatechange',boundary)
  }
  async function sample(repair=false,stats) {
    if (stopped) return null
    if (busy) { boundary(); return null }
    busy = true
    const start = generation
    try {
      const tracks = video.srcObject?.getVideoTracks()
      if (tracks?.length !== 1 || !tracks[0].id) { boundary(); return null }
      const track = tracks[0]
      const receiver = soleVideoReceiver(pc,track)
      const selected = primary(stats??await pc.getStats(),'inbound-rtp',track.id)
      if (!selected?.stream.id || !selected.stream.codecId) { boundary(); return null }
      const {stream:s,codec,rtpPt} = selected
      const identity = JSON.stringify([track.id,s.id,s.ssrc,s.codecId,codec,rtpPt])
      const digest = await crypto.subtle.digest('SHA-256',new TextEncoder().encode(identity))
      const current = video.srcObject?.getVideoTracks()
      const unbound = !s.trackIdentifier && (!receiver || current?.[0] !== track ||
        soleVideoReceiver(pc,track) !== receiver)
      if (unbound || start !== generation || current?.length !== 1 || current[0].id !== track.id) {
        boundary()
        return null
      }
      const key = new Uint8Array(digest).join('.')
      if (previous !== key) boundary()
      previous = key
      const row = {ms:number(s.timestamp),generation,visible:page.hidden === false,
        codec,rtpPt,width:dimension(s.frameWidth),height:dimension(s.frameHeight),
        videoWidth:dimension(video.videoWidth),videoHeight:dimension(video.videoHeight)}
      for (const k of counters) row[k] = counter(k,s[k])
      if (repair) for (const k of ['framesReceived','nackCount','pliCount']) row[k]=counter(k,s[k])
      return row
    } catch {
      boundary()
      return null
    } finally {
      busy = false
    }
  }
  return {sample,stop}
}

export async function readSender(pc) {
  try {
    const stats = await pc.getStats()
    const selected = primary(stats,'outbound-rtp')
    if (!selected) return null
    const {stream:s,codec,rtpPt} = selected
    const source = stats.get(s.mediaSourceId)
    const capture = source?.type === 'media-source' && source.kind === 'video'
      ? {width:dimension(source.width),height:dimension(source.height),fps:number(source.framesPerSecond)}
      : null
    const output = {width:dimension(s.frameWidth),height:dimension(s.frameHeight),
      fps:number(s.framesPerSecond),codec,rtpPt}
    const reason = s.qualityLimitationReason
    return {capture,output,qualityLimitationReason:
      ['none','cpu','bandwidth','other'].includes(reason) ? reason : null}
  } catch {
    return null
  }
}
