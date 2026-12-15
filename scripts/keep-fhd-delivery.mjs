import {bindFhdChannels} from './keep-fhd-channel.mjs'
import {createContinuousDecoder} from './keep-fhd-decoder.mjs'
import {collector,probeClock,sampleTime,trickle} from './keep-fhd-sync.mjs'
import {calibration,playout} from './keep-fhd-playout.mjs'
import {lightMeter,coordinator,cadence} from './keep-fhd-dual.mjs'

const audioStream=stats=>{
  const streams=[...stats.values()].filter(s=>s.type==='inbound-rtp' && s.kind==='audio')
  if (streams.length!==1) return null
  const s=streams[0],codec=stats.get(s.codecId)
  if (codec?.mimeType?.toLowerCase()!=='audio/opus' || codec.clockRate!==48000 ||
      !Number.isFinite(s.timestamp)) return null
  return s
}
const audioStats=(s,identity)=>{
  if (!s || s.timestamp<=identity.time) return null
  if (identity.id!==s.id || identity.ssrc!==s.ssrc) identity.generation++
  Object.assign(identity,{id:s.id,ssrc:s.ssrc,time:s.timestamp})
  return {generation:identity.generation,statsMs:s.timestamp,packetsReceived:s.packetsReceived??null,
    packetsLost:s.packetsLost??null,concealedSamples:s.concealedSamples??null,
    totalSamplesReceived:s.totalSamplesReceived??null,
    jitterBufferDelay:s.jitterBufferDelay??null,jitterBufferEmittedCount:s.jitterBufferEmittedCount??null}
}

// Mesma leitura Opus, bases independentes das janelas de aceite. Uma
// correção tardia de packetsLost não apaga a compensação medida em amostras.
function audioProgress() {
  let last,readAt,report,breaks=0
  const bases=new Map()
  const count=x=>Number.isSafeInteger(x) && x>=0
  const round=x=>Math.round(x*100)/100
  function observe(a,now) {
    const valid=a && a.timestamp>=0 && typeof a.id==='string' && a.id && count(a.ssrc)
    let broken=last && (!valid || a.id!==last.id || a.ssrc!==last.ssrc ||
      a.timestamp<=last.time || a.timestamp-last.time>2000)
    if (broken) bases.clear()
    report={}
    function delta(name,span,value,scale=1,reset=false) {
      const base=bases.get(name)
      if (!Number.isSafeInteger(value) || (name!=='audioLost' && value<0)) {
        if (bases.delete(name)) broken=true
      } else if (!base || reset || value<base.last) {
        if (base) broken=true
        bases.set(name,{time:a.timestamp,first:value,last:value})
      } else {
        base.last=value
        report[name]=round((value-base.first)/scale)
        report[span]=round(a.timestamp-base.time)
      }
    }
    if (valid) {
      const total=a.totalSamplesReceived,plc=a.concealedSamples
      const consistent=!count(total) || plc<=total
      delta('audioPackets','audioSpanMs',a.packetsReceived)
      delta('audioLost','audioLossSpanMs',a.packetsLost)
      delta('audioConcealedMs','audioPlcSpanMs',consistent?plc:null,48)
      // Ambos os contadores precisam ser contínuos para subtrair o PLC.
      const useful=consistent && count(total) && count(plc)?total-plc:null
      delta('audioUsefulMs','audioUsefulSpanMs',useful,48,plc<last?.plc || total<last?.total)
      last={time:a.timestamp,id:a.id,ssrc:a.ssrc,plc,total}
      readAt=now
    } else last=undefined
    if (broken) breaks++
  }
  function snapshot(now) {
    if (last) {
      return {...report,audioBreaks:breaks,audioAgeMs:round(now-readAt)}
    }
    if (breaks) return {audioBreaks:breaks}
  }
  return {observe,snapshot}
}

// Iniciar os dois trabalhos no gesto do participante. O mapa de módulos do
// Worklet pode memorizar uma falha de carga: a segunda URL também é fixa.
async function activate(ctx,remote,cancel) {
  let timer,active=true,resumed=false
  async function resume() {
    try {await ctx.resume();resumed=true} catch {throw 'audio.resume'}
  }
  async function load() {
    const path='/keep-fhd-worklet.mjs'
    try {await ctx.audioWorklet.addModule(path)}
    catch {
      if (!remote || !active) throw 'audio.module'
      try {await ctx.audioWorklet.addModule(path+'?retry=1')}
      catch {throw 'audio.module'}
    }
  }
  try {
    const result=await Promise.race([Promise.all([resume(),load()]),cancel,
      new Promise((_,reject)=>{
        timer=setTimeout(()=>reject(!resumed?'audio.resume.timeout':'audio.module.timeout'),8000)
      })])
    return result?null:'hidden'
  } catch (code) {return code}
  finally {active=false;clearTimeout(timer)}
}

function interruption(reason) {
  if (reason==='entry') return ['A entrada dos participantes foi interrompida','host.entry']
  if (reason==='lag') return ['O emissor detectou atraso no vídeo Full HD','host.lag']
  if (reason==='stall') return ['O emissor deixou de receber confirmações do vídeo Full HD','host.stall']
  return ['O emissor encerrou o teste','host']
}

// O Host precisa reler o par ainda conectado ao receber o relatório.
export function confirmReport(ws,progress,finish) {
  progress.textContent='Confirmando a coleta…'
  const complete=error=>{
    clearTimeout(timer)
    ws.onclose=ws.onerror=ws.onmessage=null
    progress.textContent=error??'Coleta concluída'
    finish(!!error)
  }
  const lost=()=>complete('Coleta sem confirmação do emissor')
  ws.onclose=ws.onerror=lost
  ws.onmessage=({data})=>{
    if (data==='{"type":"accepted"}') return complete()
    let msg
    try {msg=JSON.parse(data)} catch {return lost()}
    if (msg?.type==='stop') complete(`Confirmação interrompida · ${interruption(msg.reason)[1]}`)
  }
  const timer=setTimeout(lost,2000)
}

export async function start(api=window,invite=null) {
  const doc=api.document
  const report=doc.querySelector('#report'),progress=doc.querySelector('#progress')
  const remote=!!invite
  const role=invite?.role??api.location.hash?.slice(1)
  const light=role==='light',dual=light || role==='viewer'
  const stats=remote?cadence():null
  const opus=remote?audioProgress():null
  const meter=light?lightMeter(stats):collector(dual,remote),pulses=[],markers=[],identity={generation:0}
  const audioProbe={progress:null,pulses:0,identified:0,timed:0}
  const clock=probeClock()
  const playback={play:'unattached',clock:clock.report,invalid:{pilot:0,symbol:0,crc:0,rate:0,other:0}}
  let sink,tune,queue,references
  let ws,pc,release,ctx,probe,source,timer,deadline,wait,state,stateMs,audio,done=false
  let stage='Web Audio',hidden=false,drawn,reconstructed,ice
  const render=data=>{report.textContent=JSON.stringify(data,null,2)}
  function send(msg) {
    if (remote && (msg.type==='proof' || msg.type==='stop')) {
      const now=performance.now()
      let partial=(light?meter:stats).snapshot(now)
      if (!light) {
        const progress=meter.counters(now)
        if (!partial && (progress.reassembled || progress.needIdr)) partial={elapsedMs:0,presented:0}
        if (partial) Object.assign(partial,progress,{
          queueDrops:queue.report.discarded,maxWaitMs:queue.report.maxWaitMs
        })
      }
      const audioRow=opus.snapshot(now)
      if (partial || audioRow) msg.partial=Object.assign(partial??{elapsedMs:0},audioRow)
    }
    ws.send(JSON.stringify(msg))
  }
  const pair=dual?coordinator(role,send):null
  let frames=0,ending=false,started=false,ready=!remote
  let cancelPreparation
  const cancelled=new Promise(resolve=>{cancelPreparation=resolve})
  const visible=()=>doc.visibilityState==='visible'
  function finish(reason,code='probe') {
    if (done) return
    done=true
    cancelPreparation()
    if (!reason && (playback.play!=='started' || sink?.paused)) reason='áudio sem reprodução'
    const latency=s=>Number.isFinite(s) && s>=0?1000*s:null
    playback.baseMs=latency(ctx?.baseLatency)
    playback.outputMs=latency(ctx?.outputLatency)
    ice?.close()
    clearTimeout(deadline)
    clearTimeout(wait)
    clearTimeout(timer)
    const {fhd,diagnostics}=meter.result()
    if (reason) {
      fhd.status='inconclusiva'
      fhd.reason=reason
    }
    diagnostics.reconstructed=reconstructed??null
    const lab=state?.lab
    const transport={ice:ice?.diagnostics??null,iceChecks:state?.iceChecks??null,
      iceProofs:state?.iceProofs??null,iceFiltered:state?.iceFiltered??null,
      localPair:state?.localPair??null,mode:lab?.mode??null,epoch:lab?.epoch??null,
      peerGeneration:state?.peerGeneration??null,sent:lab?.sent??null,drops:lab?.drops??null,
      delays:lab?.delays??null,reason:lab?.reason??null,ackAgeMs:lab?.ackAgeMs??null,
      presentedSeq:lab?.presentedSeq??null,incompatible:state?.incompatible??null,
      chargedKbps:state?.chargedKbps??null,commonKbps:state?.commonKbps??null,
      hardware:state?.hardware??null,mainFormat:state?.mainFormat??null,mainSps:state?.mainSps??null,
      encoded:state?.encoded??null,sourceDrops:state?.sourceDrops??null}
    const sync=meter.sync(markers,pulses,hidden || !!reason || !!clock.report.failure,references)
    if (!reason && clock.report.failure) sync.reason='relógio de áudio inconsistente'
    const show=phase=>render({phase,stage,...(light?{light:fhd}:{fhd}),sync,dual:pair?.report,
      calibration:tune?.report??null,playout:queue?.report??null,
      diagnostics,transport,audioProbe,playback,audio:audio?{...audio,drops:state?.audioDrops??null}:null})
    show(reason?'failed':remote?'confirming':'complete')
    // O texto de etapa pode mudar durante um await. Usar apenas categorias
    // produzidas pela bancada, nunca o erro bruto do navegador ou a mensagem.
    const diag=ice?.diagnostics
    const failedValidation=['transport','selection','route','local','remote','changed'].includes(diag?.reason)
    const failure=remote && reason?{
      code:diag?.phase!=='refused'?code:failedValidation?diag.validation?.failed[0]??diag.reason:diag.reason,
      pairState:diag?.pairState,localType:diag?.validation?.localType,remoteType:diag?.validation?.remoteType,
      image:meter.firstImage!=null
    }:undefined
    progress.textContent=failure?`${reason} · ${failure.code}`:reason??(remote?'Coleta sem confirmação do emissor':'Coleta concluída')
    if (ws?.readyState===1) {
      const summary=remote && !reason?{video:fhd,sync,
        clockFailure:clock.report.failure,maxSkewMs:clock.report.maxSkewMs,
        valid:!hidden && !clock.report.failure && state?.hardware===true && state.localPair===true &&
          state.audioDrops===0 && state.incompatible===0 && (light || state.lab?.mode==='Data' &&
          pair.report.after?.frames>0 && pair.report.after.packets>0)}:undefined
      try {
        // Antes do primeiro envio o Host não conhece o papel. Autenticar a
        // interrupção sem oferecer uma sessão nem expor a chave no relatório.
        if (remote && !started) send({type:'start',role,key:invite.key,failure})
        else send({type:'stop',reason:reason?code:'complete',report:summary,failure})
      } catch { /* já fechado */ }
    }
    api.removeEventListener('visibilitychange',visibility)
    api.removeEventListener('pagehide',leave)
    if (sink) {
      sink.onpause=sink.onerror=null
      sink.pause()
      sink.srcObject=null
      sink.remove()
    }
    release?.()
    const close=()=>{
      clearTimeout(wait)
      pc?.close()
      ws?.close()
    }
    if (remote && !reason && ws?.readyState===1) {
      confirmReport(ws,progress,failed=>{
        show(failed?'failed':'complete')
        close()
        invite.end(failed)
      })
    } else {
      if (remote && !reason) show('failed')
      close()
      invite?.end(true)
    }
    if (ctx) {
      ctx.onstatechange=null
      ctx.close().catch(()=>{})
    }
  }
  const failedAt=code=>finish(`falha: ${stage}`,remote?code:'probe')
  const fail=()=>failedAt('probe')
  function hostStop(reason) {
    finish(...interruption(reason))
  }
  const leave=()=>finish('página fechada','pagehide')
  function visibility() {
    if (!visible()) {
      hidden=true
      if (remote && !started) return cancelPreparation()
      finish('aba oculta',remote?'hidden':'probe')
    }
  }
  async function readStats() {
    try {return await pc.getStats()} catch {return null}
  }
  let sampled=false
  function beforeSample(stats) {
    // A primeira imagem só agenda a coleta. Até ela ocorrer, aproveitar
    // a prova, inclusive se a imagem chegar durante o getStats. Uma prova
    // enfileirada atrás de record já não deve consumir a mesma leitura.
    if (sampled) return
    opus.observe(audioStream(stats),performance.now())
    if (light) return meter.beforeSample(stats)
  }
  function record(stats,index) {
    sampled=true
    const stream=stats && audioStream(stats)
    const observed=audioStats(stream,identity)
    if (observed) audio=observed
    if (!dual) ice.validate(pc,stats,state?.peerGeneration)
    const ms=performance.now()
    opus?.observe(stream,ms)
    const clockValid=clock.sample(ms,ctx)
    const reading=meter.sample({ms,stateMs,state,visible:visible(),audio:observed,index})
    const result=windows=>({windows,observed,ms,clockValid})
    return light?reading.then(result):result(reading)
  }
  async function sample() {
    try {
      if (ending || done) return
      if (light && !ice.proved) {
        if (performance.now()-meter.firstImage>10000) return fail()
        timer=setTimeout(sample,250)
        return
      }
      const index=pair?.take()
      let reading
      if (dual) {
        reading=await ice.sample(pc,()=>state?.peerGeneration,stats=>record(stats,index))
      } else {
        const stats=await readStats()
        if (done) return
        reading=record(stats,index)
      }
      if (done) return
      const {windows,observed,ms,clockValid}=reading
      tune?.sample({elapsed:ms-meter.firstImage,audio:observed,clockValid,
        offsets:(from,to,diag)=>meter.offsets(markers,pulses,from,to,diag)})
      if (tune?.report.reason==='generation') return finish('mudança da geração de áudio','playback')
      const seconds=Math.floor((ms-meter.firstImage)/1000)
      stage=seconds<30?'aquecimento':'medição'
      progress.textContent=`${stage} · ${seconds} s · ${windows}/3 janelas`
      if (pair) {
        if (index!==undefined) pair.ack(index)
        pair.sample((ms-meter.firstImage)/1000,frames,observed?.packetsReceived)
      } else if (windows===3) return finish()
      if (!ending) timer=setTimeout(sample,500)
    } catch {failedAt('sample')}
  }

  render({phase:'starting'})
  if (remote ? !dual || api.location.protocol!=='https:' || !/^[a-z0-9-]+\.trycloudflare\.com$/.test(api.location.host)
    : api.location.protocol!=='http:' || !/^127\.0\.0\.1:\d+$/.test(api.location.host))
    return finish('origem inválida')
  progress.textContent=stage
  if (remote) {
    api.addEventListener('pagehide',leave)
    api.addEventListener('visibilitychange',visibility)
    visibility()
  }
  let prep='audio.context'
  async function prepare() {
    // O gesto vale nesta tarefa. Carregar o worklet antes do upgrade: a
    // bancada fecha o listener assim que aceita o único WebSocket.
    ctx=new api.AudioContext({sampleRate:48000})
    prep=await activate(ctx,remote,cancelled)
    if (done || prep) return
    prep='audio.node'
    // Consumir a trilha sem enviar sinal ao dispositivo de saída.
    probe=new api.AudioWorkletNode(ctx,'keep-pulse',{
      numberOfInputs:1,numberOfOutputs:0,processorOptions:{progress:true}
    })
    // Uma suspensão observada entre leituras também invalida a base de tempo.
    const checkActive=()=>{
      if (done || ctx.state==='running') return
      clock.sample(performance.now(),ctx)
      if (!ready && started) finish('áudio indisponível','audio.state')
    }
    ctx.onstatechange=checkActive
    probe.port.onmessage=({data})=>{
      if (done) return
      checkActive()
      if (data.type==='progress') {
        const {blocks,inputFrames,signalBlocks}=data
        if ([blocks,inputFrames,signalBlocks].every(n=>Number.isSafeInteger(n) && n>=0) &&
            signalBlocks<=blocks) audioProbe.progress={blocks,inputFrames,signalBlocks}
        return
      }
      let ms=null
      const observedMs=performance.now()
      try {
        if (ctx.state==='running') ms=sampleTime(data.time,ctx.getOutputTimestamp?.(),observedMs)
      } catch { /* manter a falha vinculada a este ID */ }
      pulses.push({id:data.id,ms,observedMs})
      audioProbe.pulses++
      if (Number.isInteger(data.id) && data.id>0 && data.id<=511) {
        audioProbe.identified++
        if (Number.isFinite(ms)) audioProbe.timed++
      } else {
        const key=['pilot','symbol','crc','rate'].includes(data.reason)?data.reason:'other'
        playback.invalid[key]++
      }
    }
    probe.onprocessorerror=()=>{
      if (remote && !started) prep='audio.processor'
      else finish('falha na sonda de áudio',remote?'audio.processor':'probe')
    }
    prep=ctx.state==='running'?null:'audio.state'
  }
  try {await prepare()} catch { /* a etapa em prep identifica a recusa */ }
  if (done) return
  if (remote) progress.textContent='Conectando ao teste…'
  // Uma reabertura é segura somente aqui: nenhum quadro foi enviado.
  for (let attempt=0;;attempt++) {
    let code='signal.open'
    try {
      ws=new api.WebSocket(`${remote?'wss':'ws'}://${api.location.host}/ws`)
      await new Promise((resolve,reject)=>{
        wait=setTimeout(()=>{code='signal.timeout';reject()},5000)
        ws.onopen=resolve
        ws.onerror=ws.onclose=reject
      })
      if (done) return
      if (ws.readyState!==1) throw Error()
      break
    } catch {
      if (done) return
      if (ws) {
        ws.onopen=ws.onclose=ws.onerror=null
        ws.close()
        ws=undefined
      }
      if (!remote) return fail()
      if (attempt) return finish(prep?`falha: Web Audio · ${prep}; sem conexão`:'falha de conexão',code)
    } finally {clearTimeout(wait)}
  }
  let entryCode='entry.canvas'
  try {
    if (hidden || !visible()) return finish('aba oculta',remote?'hidden':'probe')
    if (prep || ctx.state!=='running' || (remote && clock.report.failure)) return failedAt(prep??'audio.state')
    ws.onerror=ws.onclose=()=>finish(`sinalização interrompida: ${stage}`,'signal')
    if (!remote) {
      api.addEventListener('pagehide',leave)
      api.addEventListener('visibilitychange',visibility)
    }
    function expectImage() {
      wait=setTimeout(()=>finish(`sem primeira imagem: ${stage}`,'no-image'),42000)
    }
    function begin() {
      clearTimeout(wait)
      stage='conexão'
      progress.textContent=stage
      deadline=setTimeout(()=>finish('limite de tempo','timeout'),260000)
      if (!remote) expectImage()
    }
    if (!remote) begin()
    else {
      progress.textContent='Aguardando o outro participante…'
      wait=setTimeout(()=>finish('convite expirado','timeout'),360000)
    }
    stage='conexão'
    const canvas=doc.querySelector('canvas'),g=light?null:canvas.getContext('2d',{alpha:false})
    if (!light && !g) return failedAt(entryCode)
    if (canvas.style) canvas.style.maxWidth='100%'
    canvas.oncontextlost=()=>finish('contexto de desenho perdido','playback')
    entryCode='entry.peer'
    pc=new api.RTCPeerConnection({iceServers:remote?[{urls:'stun:stun.cloudflare.com:3478'}]:[]})
    function firstImage() {
      clearTimeout(wait)
      timer=setTimeout(sample,500)
    }
    if (light) {
      release=meter.release
      pc.ondatachannel=fail
    } else {
    let lastDraw,undrawnKey
    const player=createContinuousDecoder({
      remote,
      onCapacity:remote?()=>queue.resume():undefined,
      draw(frame) {
        if (done || !visible() || g.isContextLost?.()) return false
        g.drawImage(frame,0,0)
        drawn={width:frame.displayWidth,height:frame.displayHeight}
        return true
      },
      onEvent(e) {
        if (done) return
        if (e.type==='decoded') stats?.decode(e.at)
        if (e.type!=='presented') return meter.event(e)
        const first=meter.firstImage==null
        const now=performance.now()
        lastDraw=now
        if (e.seq>=undrawnKey) undrawnKey=undefined
        stats?.draw(now,e.ptsUs)
        meter.event({...e,...drawn},now)
        frames++
        if (first) firstImage()
      }
    },api)
    queue=playout(player,why=>finish('limite da fila de vídeo',remote?`queue.${why}`:'playback'),
      remote?()=>lastDraw:undefined)
    release=bindFhdChannels(pc,{
      remote,blocked:()=>player.blocked,
      onGap(epoch,requested) {
        // A perda do sucessor não cancela a chave entre a remontagem e o
        // desenho. A substituição por outra cadeia ainda invalida a anterior.
        if (requested && undrawnKey!==undefined)
          return meter.event({type:'need_idr',epoch,at:performance.now()})
        undrawnKey=undefined
        queue.reset()
        player.onGap(epoch,requested)
      },
      release(reason) {
        lastDraw=undrawnKey=undefined
        queue.reset()
        player.release()
        // Antes de hello, retire() também libera a época vazia. Depois do
        // aceite, deixar uma rejeição síncrona informar a causa mais específica.
        if (!done && (reconstructed!=null || (remote && reason!=='channel.epoch')))
          queueMicrotask(()=>{
            if (remote && reason?.startsWith('host.')) return hostStop(reason.slice(5))
            finish('canal de dados encerrado',remote?reason:'transport')
          })
      },
      async accept(msg,hooks) {
        if (!ice.proved) {
          finish('sem par local confirmado','transport')
          return false
        }
        try {
          if (dual) await ice.sample(pc)
          else ice.validate(pc,await readStats())
        } catch {
          finish('prova local recusada','transport')
          return false
        }
        reconstructed=0
        const reject=(code='video.config')=>{
          hooks.reject()
          meter.event({type:'error',epoch:msg.epoch})
          finish('falha WebCodecs ou desenho',remote?code:'playback')
        }
        try {
          if (await player.accept(msg,{...hooks,reject})) return true
        } catch { /* configuração recusada */ }
        reject()
        return false
      },
      onFrame(frame) {
        reconstructed++
        if (remote && frame.key) undrawnKey=frame.seq
        meter.reassembled(frame,performance.now())
        queue.push(frame,tune?.report.delayMs??0)
      }
    })
    }
    pc.ontrack=({track})=>{
      if (!done && light && track.kind==='video') {
        try {meter.attach(api,pc,track,canvas,firstImage,()=>failedAt('video-play'))}
        catch {failedAt('video-attach')}
        return
      }
      if (done || track.kind!=='audio') return
      if (source) return finish('troca de trilha de áudio')
      try {
        if (!light) tune=calibration()
        const stream=new api.MediaStream([track])
        source=ctx.createMediaStreamSource(stream)
        source.connect(probe)
        track.onended=()=>finish('áudio interrompido')
        // No Chromium, só conectar a sonda pode manter a trilha remota em silêncio.
        sink=doc.createElement('audio')
        sink.muted=true
        sink.volume=0
        doc.body.append(sink)
        sink.srcObject=stream
        const stop=why=>{
          if (done) return
          playback.play=why
          finish('falha na reprodução silenciada','playback')
        }
        sink.onpause=()=>stop('paused')
        sink.onerror=()=>stop('error')
        playback.play='pending'
        sink.play().then(()=>{if (!done) playback.play='started'},()=>stop('rejected'))
      } catch {finish('falha na trilha de áudio')}
    }
    pc.onconnectionstatechange=()=>{
      if (['failed','disconnected','closed'].includes(pc.connectionState) ||
          (ice?.proved && pc.connectionState!=='connected')) finish('transporte interrompido','transport')
    }
    ice=trickle(send,c=>pc.addIceCandidate(c),fail,dual,remote)
    pc.onicecandidate=async({candidate})=>{
      if (!done) try {await ice.local(candidate)} catch {failedAt('local-candidate')}
    }
    pc.onicegatheringstatechange=()=>{
      if (pc.iceGatheringState==='complete') void pc.onicecandidate({candidate:null})
    }
    pc.oniceconnectionstatechange=()=>{
      if (['failed','disconnected','closed'].includes(pc.iceConnectionState) ||
          (ice.proved && !['connected','completed'].includes(pc.iceConnectionState)))
        finish('transporte interrompido','transport')
    }
    let offered=false
    ws.onmessage=async({data})=>{
      if (done) return
      let operation='signal-order'
      try {
        if (typeof data!=='string') return fail()
        const msg=JSON.parse(data)
        if (remote && msg.type==='stop') return hostStop(msg.reason)
        if (!ready) {
          if (msg.type!=='ready') return fail()
          if (!visible()) return visibility()
          if (ctx.state!=='running' || clock.report.failure) return finish('áudio indisponível','audio.state')
          ready=true
          if (light) meter.begin(performance.now())
          begin()
          return send({type:'ready'})
        }
        if (msg.type==='offer' && !offered) {
          if (msg.sdp?.type!=='offer' || /^\s*a=candidate:/im.test(msg.sdp.sdp)) return fail()
          // Sinalização da bancada local, antes do primeiro marcador. O
          // emissor antigo sem plano continua fornecendo só o diagnóstico.
          if (!remote && !markers.length && !pulses.length) references=msg.references
          offered=true
          if (remote) expectImage()
          stage='negociação'
          operation='offer'
          await pc.setRemoteDescription(msg.sdp)
          operation='answer'
          const answer=await pc.createAnswer()
          await pc.setLocalDescription(answer)
          if (!done) await ice.answer(answer)
        } else if (msg.type==='candidate') {
          operation='remote-candidate'
          await ice.remote(msg.candidate)
        } else if (msg.type==='applied') {
          operation='apply'
          await ice.confirm()
        } else if (msg.type==='check') {
          operation='check'
          if (ending) return fail()
          if (!ice.diagnostics.checks) {
            const transport=pc.sctp?.transport?.iceTransport ?? pc.getReceivers?.()[0]?.transport?.iceTransport
            transport?.addEventListener('selectedcandidatepairchange',()=>{
              finish('mudança do par local','transport')
            })
          }
          await ice.check(pc,msg,remote && !sampled?beforeSample:undefined)
        } else if (msg.type==='flash') markers.push({at:performance.now(),ptsUs:msg.ptsUs,id:msg.id,seq:msg.seq})
        else if (pair && ['measure','leave','departed','done'].includes(msg.type)) {
          operation='boundary'
          if (remote && msg.type==='measure' && msg.index===3) references=msg.references
          if (pair.command(msg)) {
            ending=true
            clearTimeout(timer)
            await ice.settle(pc,state?.peerGeneration)
            finish()
          }
        }
        else if (msg.type==='state') {
          if (dual && state && state.peerGeneration!==msg.peerGeneration) return failedAt('generation')
          state=msg
          stateMs=performance.now()
          if (remote && ['lag','stall'].includes(msg.lab?.reason)) return hostStop(msg.lab.reason)
          if (msg.lab?.reason) return finish('retorno ao RTP','transport')
          if (meter.firstImage==null) {
            stage=msg.localPair?`vídeo: ${msg.lab?.mode??'aguardando'}`:remote?'conexão direta':'par local'
            progress.textContent=stage
          }
        } else if (msg.type==='stop') {
          const known=['sem par local confirmado','candidato local não confirmado','falha do encoder',
            'par local recusado','prova local recusada',
            'falha ao iniciar pipeline ou Host','limite de tempo','relógio de áudio interrompido']
          finish(known.includes(msg.reason)?msg.reason:`emissor interrompido: ${stage}`)
        } else failedAt('signal-order')
      } catch {failedAt(operation)}
    }
    started=true
    send(dual?{type:'start',role,key:invite?.key}:{type:'start'})
  } catch {failedAt(started?'signal':entryCode)}
}

if (typeof window!=='undefined' && document.querySelector('#start')) {
  const button=document.querySelector('#start')
  button.onclick=()=>{
    button.disabled=true
    void start()
  }
  button.disabled=false
}
