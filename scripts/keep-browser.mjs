import { observeReceiver } from './keep-receiver.mjs'
import { qualifyFhdRun, splitFhdWindows } from './keep-fhd-metrics.mjs'

function delta(rows, key) {
  if (rows.some((r,i) => !Number.isFinite(r[key]) || r[key] < 0 ||
      (i && r[key] < rows[i-1][key]))) return null
  return rows.at(-1)[key] - rows[0][key]
}

const validGeneration = value => Number.isSafeInteger(value) && value >= 0

export function qualifyWindow(rows, fps) {
  const first = rows[0], last = rows.at(-1)
  const duration = last?.ms - first?.ms
  const unknown = reason => ({status:'inconclusiva', decodedFps:null, reason,
    presentation:{valid:false, pauses:null}})
  if (![30,60].includes(fps) || !(duration >= 60_000) ||
      rows.some((r,i) => !Number.isFinite(r.ms) ||
        (i && (r.ms <= rows[i-1].ms || r.ms - rows[i-1].ms > 2000))))
    return unknown('tempo insuficiente ou descontínuo')
  if (rows.some(r => r.visible !== true || !validGeneration(r.generation) ||
      !validGeneration(r.senderGeneration) ||
      r.generation !== first.generation || !['Main','Light'].includes(r.profile) ||
      r.profile !== first.profile || r.senderGeneration !== first.senderGeneration ||
      r.codec !== first.codec || r.fmtp !== first.fmtp || r.stale))
    return unknown('visibilidade, geração, codec ou estado do emissor')
  if (rows.some(r => !(r.width > 0 && r.height > 0) || r.width !== r.videoWidth ||
      r.height !== r.videoHeight || !Number.isFinite(r.currentTime)))
    return unknown('formato ausente ou divergente')
  const frames = delta(rows,'framesDecoded'), freezes = delta(rows,'freezeCount')
  const freezeDuration = delta(rows,'totalFreezesDuration')
  if (frames === null || freezes === null || freezeDuration === null ||
      delta(rows,'packetsLost') === null || delta(rows,'framesDropped') === null ||
      delta(rows,'incompatible') === null || delta(rows,'currentTime') === null)
    return unknown('contador ausente ou reiniciado')
  const decodedFps = 1000 * frames / duration
  const intervals = rows.slice(1)
  const valid = intervals.every(({presentation:p}) =>
    p?.incomplete === false && p.count > 0 && Number.isInteger(p.pauses))
  const presentation = {valid, pauses:valid ?
    intervals.reduce((n,r)=>n+r.presentation.pauses,0) : null}
  const reject = reason => ({status:'reprovada', decodedFps, reason, presentation})
  if (last.incompatible > 0 || rows.some(r => r.rtpPt != null && r.rtpPt !== r.boundPt))
    return reject('pacote incompatível ou PT divergente')
  if (freezes || last.currentTime === first.currentTime || freezeDuration > 0)
    return reject('congelamento')
  if (rows.some(r => r.mainCompatible === false)) return reject('SPS/formato principal incompatível')
  if (first.profile !== 'Main' || rows.some(r => r.width !== 1920 || r.height !== 1080))
    return reject('sem principal 1920×1080 sustentado')
  if (decodedFps < fps * .95) return reject('cadência insuficiente')
  return {status:'aprovada', decodedFps, reason:fps === 30 ? 'progresso parcial' : '1080p60', presentation}
}

// Único PT H.264 da bancada. Não reter a descrição nem parâmetros livres.
function filteredOffer(sdp) {
  const line = /^a=fmtp:102[ \t]+(.+)$/im.exec(sdp)?.[1]
  const fields = line?.split(';').map(s=>s.trim().toLowerCase()) ?? []
  const profileLevelId = fields.find(s=>/^profile-level-id=[a-f0-9]{6}$/.test(s))?.slice(-6)
  if (!profileLevelId || !fields.includes('packetization-mode=1')) return null
  return {profileLevelId, mode:1, asymmetry:fields.includes('level-asymmetry-allowed=1')}
}

function filteredAnswer(answer) {
  if (!answer || !/^[a-f0-9]{6}$/i.test(answer.profileLevelId) || answer.mode !== 1) return null
  const {profileLevelId,mode,asymmetry,maxFs,maxMbps,maxRecvLevel} = answer
  return {profileLevelId,mode,asymmetry:asymmetry === true,
    maxFs:Number.isInteger(maxFs) ? maxFs : null,
    maxMbps:Number.isInteger(maxMbps) ? maxMbps : null,
    maxRecvLevel:/^[a-f0-9]{4}$/i.test(maxRecvLevel) ? maxRecvLevel : null}
}

function windowSummary(rows, fps) {
  const last = rows.at(-1)
  const result = qualifyWindow(rows,fps)
  if (result.status === 'aprovada' && rows.some(r => !r.offer || !r.answer ||
      r.rtpPt !== 102 || r.codec?.toLowerCase() !== 'video/h264' ||
      !r.mainCompatible || !r.mainSps || !r.sps || !r.format || !r.mainFormat)) {
    result.status = 'inconclusiva'
    result.reason = 'negociação ou SPS incompleto'
  }
  const change = key => result.decodedFps === null ? null : delta(rows,key)
  return {...last.snapshot, ...result, durationMs:delta(rows,'ms'),
    framesDecoded:change('framesDecoded'), packetsLost:change('packetsLost'),
    framesDropped:change('framesDropped'), freezeCount:change('freezeCount'),
    totalFreezesDuration:change('totalFreezesDuration')}
}

/** @param {HTMLVideoElement} video @returns {Promise<RTCPeerConnection>} */
export async function startProbe(video) {
  if (document.hidden) throw new Error('Abra a página em primeiro plano')
  const pc = new RTCPeerConnection({ iceServers: [] })
  const ws = new WebSocket(`ws://${location.host}/ws`)
  const pending = []
  const status = document.querySelector('output')
  const summary = document.querySelector('pre')
  const tracks = new MediaStream()
  video.muted = true
  video.playsInline = true
  video.srcObject = tracks
  let offered = false
  let stopped = false
  let timer, imageTimer, offer, sender, identity, updated, firstImage
  const report = {phase:'waiting', windows:[]}
  const render = () => {
    summary.textContent = JSON.stringify(report,null,2)
    // Bancada: devolver o resumo ao processo para registro.
    if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({type:'report', report, ua:navigator.userAgent}))
  }
  const fhdRows = []
  const observer = observeReceiver(pc,video,()=>sender?.profile,()=>{},document,sample,{fhd:true})
  function sample(row) {
    if (stopped || !sender) return
    const now = row.observedMs
    const {width,height,videoWidth,videoHeight,codec,rtpPt,visible} = row
    const snapshot = {...sender, width,height,videoWidth,videoHeight,codec,rtpPt,visible,
      audio:row.audioReceived === true}
    report.latest = {...snapshot, decoded:row.framesDecoded ?? null}
    if (firstImage === undefined && row.framesDecoded > 0 && videoWidth && videoHeight &&
        video.readyState >= 2) {
      clearTimeout(imageTimer)
      firstImage = now
      report.phase = 'warmup'
    }
    if (now-firstImage >= 30_000) {
      report.phase = 'measuring'
      // ms é a captura dos contadores RTP; observedMs é a conclusão de getStats.
      fhdRows.push({...row,...sender,snapshot,stale:now-updated > 2000,via:'rtp'})
      const windows = splitFhdWindows(fhdRows,firstImage)
      if (windows.length > report.windows.length)
        report.windows.push(windowSummary(windows.at(-1),sender.requestedFps))
      if (windows.length === 3) {
        report.fhd = qualifyFhdRun(windows,sender.requestedFps)
        return stop('Coleta concluída', 'complete')
      }
    }
    status.textContent = `${report.phase} · ${report.windows.length}/3 · ${sender.senderReason}`
    render()
  }
  const send = msg => ws.send(JSON.stringify(msg))
  function stop(message, reason) {
    if (stopped) return
    stopped = true
    clearTimeout(timer)
    clearTimeout(imageTimer)
    report.phase = reason === 'complete' ? 'complete' : reason === 'manual' ? 'manual' : 'failed'
    report.outcome = message
    render()
    observer.stop()
    fhdRows.length = 0
    status.textContent = message
    if (reason && ws.readyState === WebSocket.OPEN) send({ type: 'stop', reason })
    ws.close()
    pc.close()
    video.srcObject = null
  }
  document.querySelector('button').onclick = () => stop('Encerrado', 'manual')
  addEventListener('pagehide', () => stop('Página fechada', 'pagehide'), { once: true })
  ws.onclose = () => stop('Sinalização encerrada')
  ws.onerror = () => stop('Falha de sinalização', 'signal')
  pc.onconnectionstatechange = () => {
    if (pc.connectionState === 'failed') stop('Falha de transporte', 'transport')
  }
  pc.ontrack = ({ track }) => {
    tracks.addTrack(track)
    if (track.kind === 'video') video.play().catch(() => stop('Erro de reprodução', 'playback'))
  }
  pc.onicecandidate = ({ candidate }) => {
    if (!stopped && (candidate?.address === '127.0.0.1' || /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/.test(candidate?.address ?? '')) && candidate.protocol === 'udp') {
      send({ type: 'candidate', candidate })
    }
  }
  async function receive({ type, sdp, candidate, ...state }) {
    if (type === 'stop') return stop(state.reason)
    if (type === 'candidate') {
      // Bancada: o Firefox não aceita sdpMid vazio; usar o índice da linha.
      if (candidate && candidate.sdpMid === '') { candidate = {...candidate}; delete candidate.sdpMid }
      if (!pc.remoteDescription) pending.push(candidate)
      else await pc.addIceCandidate(candidate)
    } else if (type === 'offer' && !offered) {
      offered = true
      offer = filteredOffer(sdp.sdp)
      await pc.setRemoteDescription(sdp)
      for (const item of pending) await pc.addIceCandidate(item)
      const answer = await pc.createAnswer()
      await pc.setLocalDescription(answer)
      if (stopped) return
      send({ type: 'answer', sdp: answer })
      status.textContent = 'Resposta enviada'
      imageTimer = setTimeout(()=>stop('Sem imagem', 'no-image'), 30_000)
    } else if (type === 'state') {
      const answer = filteredAnswer(state.answer)
      const {requestedFps,boundPt,profile,generation,format,sps,mainFormat,source,sourceWidth,sourceHeight,
        mainSps,mainCompatible,packets,incompatible,reason} = state
      if (![30,60].includes(requestedFps)) throw new Error('cadência inválida')
      const senderGeneration = validGeneration(generation) ? generation : null
      const key = JSON.stringify([requestedFps,answer,boundPt,profile,senderGeneration,format,sps,
        mainFormat,mainSps,mainCompatible])
      if (key !== identity) observer.boundary()
      identity = key
      updated = performance.now()
      sender = {offer,requestedFps,answer,boundPt,profile,senderGeneration,format,source,sourceWidth,sourceHeight,
        sps,mainFormat,mainSps,mainCompatible,packets,incompatible,senderReason:reason}
      video.dispatchEvent(new CustomEvent('keep-state', { detail: state }))
    }
  }
  // Serializar inclusive os candidatos que chegam durante setRemoteDescription.
  let queue = Promise.resolve()
  ws.onmessage = ({ data }) => {
    queue = queue.then(() => !stopped && receive(JSON.parse(data)))
      .catch(() => stop('Erro de negociação ou estatísticas', 'probe'))
  }
  timer = setTimeout(() => stop('Limite de tempo', 'timeout'), 300_000)
  return pc
}

if (typeof document !== 'undefined') startProbe(document.querySelector('video')).catch(() => {
  document.querySelector('output').textContent = 'Falha ao iniciar. Mantenha a aba visível.'
})
