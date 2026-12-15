import { sameDeliveryCounters, validDeliveryCounters } from './keep-delivery.mjs'

const count = x => Number.isSafeInteger(x) && x >= 0
const time = x => Number.isFinite(x) && x >= 0
const dimensions = ['sourceWidth','sourceHeight','width','height','videoWidth','videoHeight']

// Em RTP, ms é o timestamp de getStats e não tem a base de performance.now().
// Em dados, a própria leitura local fecha os lotes de saída e de apresentação.
const observed = r => r?.via === 'rtp' ? r.observedMs : r?.ms
const fullMinute = (a,b) => b-a >= 60_000
const continuous = (a,b) => b > a && b-a <= 2000
const audioFields=['statsMs','packetsLost','totalSamplesReceived','concealedSamples']

// Uma entrada por tentativa, inclusive null quando não houve retorno.
export function trialSummary(values) {
  const sorted=values.filter(time).sort((a,b)=>a-b)
  const n=sorted.length,mid=Math.floor(n/2)
  return {count:n,failed:values.length-n,
    median:n ? n%2 ? sorted[mid] : (sorted[mid-1]+sorted[mid])/2 : null,
    p95:sorted[Math.ceil(.95*n)-1]??null,max:sorted.at(-1)??null}
}

const verdict=(failed,complete)=>failed?'reprovado':complete?'aprovado':'inconclusivo'

export function withinSyncLimits(summary,checkAmplitude=true) {
  return summary.p95Ms<=100 && summary.maxMs<=200 && summary.driftMs<=50 &&
    (!checkAmplitude || summary.amplitudeMs<=50)
}

// Intervalos [início,fim) de amostras por canal na linha do tempo de saída.
// Não converter pacotes, amplitude ou silêncio intencional em lacunas. O
// observador precisa ter acompanhado a reprodução inclusive durante as pausas.
export function audioPlayout({sampleRate,boundaries,spans,weak=[],complete,packetsLost,concealedSamples,
  continuityPilot:pilot}={}) {
  // Um piloto introduzido após a captura encobre interrupções anteriores
  // à mistura. Atestar a origem separadamente da medição das amostras.
  const continuityPilot=pilot==='source'?'source':null
  const unknown={verdict:'inconclusivo',continuityPilot,maxGapMs:null,gaps:null,windows:[]}
  if (complete!==true || !count(sampleRate) || !sampleRate ||
      !Array.isArray(boundaries) || boundaries.length!==4 || ![...boundaries].every(count) ||
      boundaries.some((n,i)=>i && n<=boundaries[i-1]) || !Array.isArray(spans) || !Array.isArray(weak)) return unknown
  let weakEnd=0
  for (const range of weak) {
    if (!Array.isArray(range) || range.length!==3 || ![...range].every(count) ||
        range[0]<weakEnd || range[1]<=range[0] || !range[2]) return unknown
    weakEnd=range[1]
  }
  const start=boundaries[0],end=boundaries[3]
  const windows=boundaries.slice(1).map((until,i)=>({
    durationMs:1000*(until-boundaries[i])/sampleRate,gapSamples:0,uncertainAudio:false
  }))
  let previous=0,last=start,gaps=0,gapSamples=0,maxGapSamples=0,weakIndex=0,failed=false
  function gap(until) {
    if (until<=last) return
    gaps++
    gapSamples+=until-last
    maxGapSamples=Math.max(maxGapSamples,until-last)
    // Resíduo medido por RMS pode deslocar cada borda em até um bloco
    // menos uma amostra. Silêncio digital contínuo tem bordas exatas.
    let margin=0,zeroStart=last,zeros=0
    while (weakIndex<weak.length && weak[weakIndex][1]<=last) weakIndex++
    for (let i=weakIndex;i<weak.length && weak[i][0]<until;i++) {
      const [from,to,size]=weak[i]
      margin=Math.max(margin,2*(size-1))
      zeros=Math.max(zeros,from-zeroStart)
      zeroStart=to
    }
    const proven=10*Math.max(zeros,until-zeroStart,until-last-margin)>=sampleRate
    const uncertain=!proven && 10*(until-last+margin)>=sampleRate
    if (proven) failed=true
    for (const [i,w] of windows.entries()) {
      const overlap=Math.max(0,Math.min(until,boundaries[i+1])-Math.max(last,boundaries[i]))
      w.gapSamples+=overlap
      if (overlap && uncertain) w.uncertainAudio=true
    }
  }
  for (const span of spans) {
    if (!Array.isArray(span) || span.length!==2 || !count(span[0]) || !count(span[1]) ||
        span[0]<previous || span[1]<=span[0]) return unknown
    previous=span[1]
    if (span[1]<=start || span[0]>=end) continue
    gap(span[0])
    last=Math.min(end,span[1])
  }
  gap(end)
  const covered=continuityPilot==='source' && windows.every(w=>w.durationMs>=60000) &&
    Number.isSafeInteger(packetsLost) && count(concealedSamples)
  const uncertainAudio=windows.some(w=>w.uncertainAudio)
  return {verdict:verdict(failed,covered && !uncertainAudio),uncertainAudio,continuityPilot,windows,sampleRate,
    gaps,gapSamples,playedSamples:end-start-gapSamples,maxGapSamples,maxGapMs:1000*maxGapSamples/sampleRate,
    packetsLost,concealedSamples}
}

const minutes=windows=>Array.isArray(windows) && windows.length===3 &&
  [...windows].every(w=>time(w?.durationMs) && w.durationMs>=60000)

function validPlayback(audio) {
  const {sampleRate,windows,gaps,gapSamples,playedSamples,maxGapSamples,maxGapMs}=audio??{}
  if (!minutes(windows) || audio.uncertainAudio!==false || !Number.isSafeInteger(audio.packetsLost) ||
      ![sampleRate,gaps,gapSamples,playedSamples,maxGapSamples,audio.concealedSamples].every(count) ||
      !sampleRate || !playedSamples || maxGapMs!==1000*maxGapSamples/sampleRate) return false
  let total=0,missing=0
  for (const w of windows) {
    const samples=Math.round(w.durationMs*sampleRate/1000)
    if (w.uncertainAudio!==false || !count(samples) || w.durationMs!==1000*samples/sampleRate ||
        !count(w.gapSamples) || w.gapSamples>samples) return false
    total+=samples
    missing+=w.gapSamples
  }
  if (!count(total) || missing!==gapSamples || total!==playedSamples+gapSamples) return false
  if (!gaps) return !maxGapSamples && !gapSamples
  return maxGapSamples>0 && maxGapSamples+gaps-1<=gapSamples && gapSamples<=gaps*maxGapSamples
}

function validDeviation(d) {
  const {minOffsetMs:low,maxOffsetMs:high,firstMs,lastMs}=d
  return [low,high,firstMs,lastMs].every(Number.isFinite) && low<=firstMs && firstMs<=high &&
    low<=lastMs && lastMs<=high && time(d.p95Ms) && d.p95Ms<=d.maxMs &&
    d.maxMs===Math.max(Math.abs(low),Math.abs(high)) && d.amplitudeMs===high-low &&
    d.driftMs===Math.abs(lastMs-firstMs)
}

// Ao reler um relatório JSON, um rótulo de aprovação desacompanhado das
// medições necessárias não constitui evidência.
function mediaVerdicts(audio,sync,diagnostics) {
  const edge=diagnostics!==undefined
  const receiver=!edge || (diagnostics?.continuityPilot==='source' && diagnostics.output==='none' &&
    diagnostics.failure===null && diagnostics.physicalOutputVerified===false)
  const steady=receiver && (!edge || (diagnostics.clockFailure===null &&
    time(diagnostics.maxClockSkewMs) && diagnostics.maxClockSkewMs<100))
  const sourcePilot=steady && audio?.continuityPilot==='source' && (!edge ||
    (count(diagnostics.inputFrames) && diagnostics.inputFrames>=audio.playedSamples))
  const timed=steady && (!edge || (diagnostics.outputClock==='estimated' && diagnostics.stampFailure===null &&
    time(diagnostics.maxStampSkewMs) && diagnostics.maxStampSkewMs<100))
  const common=receiver && (!edge || (diagnostics.captureClockValid===true && diagnostics.clocksBracketed===true &&
    time(diagnostics.clockUncertaintyMs) && count(diagnostics.maxCaptureGapUs) && diagnostics.maxCaptureGapUs<250000))
  const interruption=time(audio?.maxGapMs) && audio.maxGapMs>=100 ||
    count(audio?.sampleRate) && audio.sampleRate>0 && count(audio.maxGapSamples) &&
    audio.maxGapSamples*10>=audio.sampleRate
  const planned=minutes(sync?.windows) && count(sync.expected) && sync.expected>=180 &&
    sync.windows.every(w=>count(w.expected) && w.expected>0) &&
    sync.windows.reduce((n,w)=>n+w.expected,0)===sync.expected
  const visual=planned && [sync.missingVideo,sync.unseen,sync.outside,sync.irregular].every(n=>n===0)
  const paired=visual && sync.status==='aprovada' && sync.pairs===sync.expected &&
    [sync.missingAudio,sync.absent,sync.duplicates,sync.untimed,sync.audioOutside,sync.unmatched].every(n=>n===0) &&
    validDeviation(sync) && sync.windows.every(w=>w.pairs===w.expected && validDeviation(w)) &&
    sync.firstMs===sync.windows[0].firstMs && sync.lastMs===sync.windows[2].lastMs &&
    sync.minOffsetMs===Math.min(...sync.windows.map(w=>w.minOffsetMs)) &&
    sync.maxOffsetMs===Math.max(...sync.windows.map(w=>w.maxOffsetMs))
  const exceeded=sync?.verdict==='aprovado' && [sync.p95Ms,sync.maxMs,sync.driftMs,sync.amplitudeMs].every(time) &&
    !withinSyncLimits(sync)
  const capture=sync?.capture
  const captured=visual && sync.captureGaps===0 && capture?.count===sync.expected && capture.failed===0 &&
    [capture.median,capture.p95,capture.max].every(time) && capture.median<=capture.p95 && capture.p95<=capture.max
  return {
    audio:verdict(audio?.verdict==='reprovado' || (interruption && audio?.uncertainAudio!==true),
      sourcePilot && validPlayback(audio) && audio.verdict==='aprovado'),
    sync:verdict(sync?.verdict==='reprovado' || exceeded,timed && paired && sync.verdict==='aprovado'),
    capture:verdict(false,common && captured && capture.verdict==='aprovado')
  }
}

function imageCoverage(w) {
  return count(w.distinctFrames) && count(w.repeats) && w.regressions===0 && w.unreadable===0 &&
    w.distinctFps===1000*w.distinctFrames/w.durationMs &&
    w.transportFps===1000*(w.distinctFrames+w.repeats)/w.durationMs && w.presentedFps===w.distinctFps &&
    time(w.transportMaxGapMs) && time(w.distinctMaxGapMs) &&
    w.maxGapMs===Math.max(w.transportMaxGapMs,w.distinctMaxGapMs)
}

// Uma chamada por versão, cenário, receptor e perfil. maxGapMs no topo inclui
// transições e cauda fora das janelas estáveis. Usar taxas sem arredondar.
// Os picos de reserva são de vídeo em kbps. Registrar zero para uma via
// comprovadamente inativa, nunca para um contador que não foi observado.
export function continuityVerdict(evidence={}) {
  const {version,scenario,profile,maxGapMs,incomplete,reservedKbps,relayKbps,vpsKbps}=evidence
  const windows=Array.isArray(evidence.windows)?Array.from(evidence.windows):[]
  const optical=evidence.diagnostics!==undefined || windows.some(w=>w?.distinctFps!==undefined)
  const covered=minutes(windows) && windows.every(w=>w.incomplete===false &&
    (w.nativeMissed===undefined || w.nativeMissed===0) && (!optical || imageCoverage(w)))
  const floor=profile==='light'?28.5:profile==='main'?57:null
  const rates=windows.flatMap(w=>{
    const displayed=optical?[w?.presentedFps,w?.distinctFps,w?.transportFps]:[w?.presentedFps]
    // Um salto no contador nativo deixa apenas um limite inferior de apresentação.
    // Mesmo se todos os callbacks ausentes fossem imagens novas, caberia atingir o piso?
    if (profile==='light' && w?.nativeMissed!==undefined && w.nativeMissed!==0) {
      const missing=count(w.nativeMissed) && time(w.durationMs) && w.durationMs>0
        ? 1000*w.nativeMissed/w.durationMs : null
      return [w.decodedFps,...displayed.map(n=>time(n) && missing!==null ? n+missing : null)]
    }
    return [w?.decodedFps,...displayed]
  })
  const protectA=evidence.role==='A'
  const droppedA=protectA && (evidence.fallbackCount>0 || evidence.hiddenMainCount>0 || evidence.switches>1)
  const observedA=!protectA || (evidence.fallbackCount===0 && evidence.hiddenMainCount===0)
  const gaps=[maxGapMs,...windows.map(w=>w?.maxGapMs)]
  if (optical) {
    gaps.push(evidence.transportMaxGapMs,evidence.distinctMaxGapMs)
    for (const w of windows) gaps.push(w?.transportMaxGapMs,w?.distinctMaxGapMs)
  }
  const limits=[[reservedKbps,50000],[relayKbps,8000],[vpsKbps,15000]]
  const requirements={
    cadence:verdict(floor!==null && rates.some(n=>time(n) && n<floor),
      covered && floor!==null && rates.every(time)),
    continuity:verdict(droppedA || gaps.some(n=>time(n) && n>=250),
      observedA && covered && incomplete===false && gaps.every(time)),
    budget:verdict(limits.some(([n,max])=>time(n) && n>max),limits.every(([n])=>time(n))),
    ...mediaVerdicts(evidence.audio,evidence.sync,evidence.diagnostics)
  }
  if ('flashFrames' in evidence || (scenario==='limitedJoin' && profile==='light'))
    requirements.flash=verdict(count(evidence.flashFrames) && evidence.flashFrames>0,count(evidence.flashFrames))
  const release=evidence.released===true || ['release','auto','recovered'].includes(scenario)
  if ('recovery' in evidence || (release && evidence.role!=='A')) {
    const {resumeMs,sustainedMs,complete}=evidence.recovery??{}
    const measured=complete===true && (resumeMs===null || (time(resumeMs) && time(sustainedMs)))
    requirements.recovery=verdict(measured && (resumeMs===null || resumeMs>30000 || sustainedMs<60000),measured)
  }
  const states=Object.values(requirements)
  return {version,scenario,profile,requirements,
    verdict:verdict(states.includes('reprovado'),version && scenario && states.every(s=>s==='aprovado'))}
}

// Opus sem DTX: cada pacote cobre 20 ms. Conferir também amostras úteis
// (excluir PLC) e perdas nas duas vias de vídeo.
// O relógio RTP de áudio só é comparado com ele próprio.
function audioContinuity(rows,run) {
  const first=rows[0].audio,last=rows.at(-1).audio
  let maxAudioGapMs=0
  // Só déficits consecutivos do mesmo indicador formam uma sequência.
  // Perda e PLC podem descrever os mesmos blocos: usar o máximo, não a soma.
  function observe(key,deficit,timed=false) {
    if (deficit<=0) {
      run[key]=0
      return
    }
    const gap=run[key]+deficit
    maxAudioGapMs=Math.max(maxAudioGapMs,gap)
    // Variação sub-2 ms do relógio pode completar uma borda, mas não
    // prolonga a sequência através de uma leitura de cadência nominal.
    run[key]=timed && deficit<2?deficit:gap
  }
  for (let i=1;i<rows.length;i++) {
    const a=rows[i-1].audio,b=rows[i].audio
    const elapsed=b.statsMs-a.statsMs
    observe('packets',elapsed-20*(b.packetsReceived-a.packetsReceived),true)
    const samples=b.totalSamplesReceived-a.totalSamplesReceived
    const concealed=b.concealedSamples-a.concealedSamples
    observe('samples',elapsed-(samples-concealed)/48,true)
    observe('lost',20*(b.packetsLost-a.packetsLost))
    observe('plc',concealed/48)
  }
  return {maxAudioGapMs,audioPacketsLost:last.packetsLost-first.packetsLost,
    concealedSamples:last.concealedSamples-first.concealedSamples,
    totalSamplesReceived:last.totalSamplesReceived-first.totalSamplesReceived}
}

// firstImageMs e presented[].ms pertencem à base local de observed().
// A última leitura é também a base da janela seguinte.
export function splitFhdWindows(rows, firstImageMs) {
  if (!Array.isArray(rows) || !time(firstImageMs)) return []
  const windows = []
  let start = rows.findIndex(r => time(observed(r)) && observed(r)-firstImageMs >= 30_000)
  if (start < 0) return []
  for (let i = start+1; i < rows.length && windows.length < 3; i++) {
    if (!fullMinute(observed(rows[start]),observed(rows[i]))) continue
    // Sem timestamp RTP em uma ponta, o minuto local só encerra a coleta.
    // Conservar a leitura inválida para que a pré-validação dê inconclusiva.
    if (time(rows[start].ms) && time(rows[i].ms) && !fullMinute(rows[start].ms,rows[i].ms)) continue
    windows.push(rows.slice(start,i+1))
    start = i
  }
  return windows
}

function complete(r,prev,displayKey) {
  if (!r || !time(r.ms) || !time(observed(r)) || r.visible !== true || r.stale ||
      !['rtp','data'].includes(r.via) || !count(r.generation) || !count(r.senderGeneration) ||
      !count(r.audio?.generation) || !count(r.audio.packetsReceived) ||
      !count(r.errors) || !count(r.incompatible) || typeof r.source !== 'string' ||
      !r.source || typeof r.codec !== 'string' || !r.codec ||
      dimensions.some(key => !count(r[key]) || !r[key]) || !Array.isArray(r.presented) ||
      !Array.isArray(r.mainFormat) || r.mainFormat.length !== 3 ||
      ![...r.mainFormat].every(n => count(n) && n > 0))
    return false
  const a=r.audio,b=prev?.audio
  if (!time(a.statsMs) || !Number.isSafeInteger(a.packetsLost) ||
      !count(a.totalSamplesReceived) || !count(a.concealedSamples) ||
      a.concealedSamples>a.totalSamplesReceived ||
      (b?.generation===a.generation && (!continuous(b.statsMs,a.statsMs) ||
        a.packetsReceived<b.packetsReceived || a.totalSamplesReceived<b.totalSamplesReceived ||
        a.concealedSamples<b.concealedSamples))) return false
  let previousMs = observed(prev)
  for (const p of r.presented) {
    if (!time(p?.ms) || !count(p[displayKey]) || p.ms < previousMs || p.ms > observed(r)) return false
    previousMs = p.ms
  }
  if (r.via === 'data') {
    if (!Array.isArray(r.decodedPtsUs)) return false
    for (const pts of r.decodedPtsUs) if (!count(pts)) return false
    return true
  }
  return ['Main','Light'].includes(r.profile) && typeof r.mainCompatible === 'boolean' &&
    Array.isArray(r.mainSps) && r.mainSps.length === 3 && [...r.mainSps].every(b => count(b) && b <= 255) &&
    validDeliveryCounters(r,prev?.via === 'rtp' && prev.generation === r.generation ? prev : null) &&
    [r.rtpPt,r.boundPt].every(pt => count(pt) && pt <= 127)
}

function contiguous(a,b,displayKey) {
  if (a.ms !== b.ms || observed(a) !== observed(b) || a.audio.packetsReceived !== b.audio.packetsReceived ||
      a.via !== b.via || a.presented.length !== b.presented.length ||
      !a.presented.every((p,i) => p.ms === b.presented[i].ms && p[displayKey] === b.presented[i][displayKey]))
    return false
  if (!audioFields.every(k=>a.audio[k]===b.audio[k])) return false
  if (a.via === 'rtp') return sameDeliveryCounters(a,b)
  return a.decodedPtsUs.length === b.decodedPtsUs.length &&
    a.decodedPtsUs.every((pts,i) => pts === b.decodedPtsUs[i])
}

// RTP: contadores cumulativos de getStats. Dados: somente PTS dos callbacks
// de saída no intervalo (nunca contadores da trilha leve). Não publicar os PTS.
export function qualifyFhdRun(windows, targetFps, remote=false) {
  return qualify(windows,targetFps,false,remote)
}

// Na dupla, a fronteira é sempre uma leitura iniciada após o comando do Host.
export function segments() {
  const windows=[]
  let current=[]
  function add(row,index) {
    if (windows.length===3) return
    if (index!==undefined && index!==(current.length?windows.length+1:0)) throw Error('ordem')
    if (current.length) {
      current.push(row)
      if (index!==undefined) windows.push(current)
    }
    if (index!==undefined) current=[row]
  }
  return {windows,add}
}

export function qualifyLightRun(windows,visual=false) {
  return qualify(windows,30,true,visual)
}

// Na T9 a cadência de apresentação também precisa atingir o piso do papel.
export function remoteCadence(window,light) {
  const min=light?28.5:57
  return window.decodedFps>=min && window.presentedFps>=min
}

function qualify(windows,targetFps,light,remote) {
  const displayKey=light && remote?'patternSeq':'ptsUs'
  const summaries = []
  const result = (status,reason) => ({status,reason,windows:summaries})
  const unknown = reason => result('inconclusiva',reason)
  const reject = reason => result('reprovada',reason)
  if (![30,60].includes(targetFps) || !Array.isArray(windows) || windows.length !== 3)
    return unknown('esperadas três janelas e alvo de 30 ou 60 FPS')

  // Uma interrupção na medição invalida o conjunto, mesmo se já havia erros.
  let boundary
  for (const rows of windows) {
    if (!Array.isArray(rows) || rows.length < 2) return unknown('janela ausente')
    for (const [i,row] of rows.entries()) {
      if (!complete(row,rows[i-1],displayKey)) return unknown('leitura oculta, ausente ou incompleta')
      if (i && (!continuous(rows[i-1].ms,row.ms) || !continuous(observed(rows[i-1]),observed(row))))
        return unknown('tempo descontínuo')
    }
    if (!fullMinute(rows[0].ms,rows.at(-1).ms) || !fullMinute(observed(rows[0]),observed(rows.at(-1))) ||
        (boundary && !contiguous(boundary,rows[0],displayKey)))
      return unknown('janelas curtas ou não contíguas')
    boundary = rows.at(-1)
  }
  const initial = windows[0][0]
  const {via,generation,senderGeneration} = initial
  const outputs = new Set(via === 'data' ? initial.decodedPtsUs : [])
  let lastOutputPts = via === 'data' ? initial.decodedPtsUs.at(-1) : undefined
  let lastDisplayId = initial.presented.at(-1)?.[displayKey]
  let lastDisplay = observed(initial)
  // A base já exclui o aquecimento. A fronteira compartilhada não gera
  // um intervalo extra nem interrompe o déficit ao mudar de minuto.
  const audioRun={packets:0,samples:0,lost:0,plc:0}
  let slow = false,audioGap=false,audioStopped=false,pause=false,frozen=false
  for (const rows of windows) {
    const first = rows[0], last = rows.at(-1)
    const durationMs = last.ms-first.ms
    const observedDurationMs = observed(last)-observed(first)
    let decoded = 0, presented = 0, maxPauseMs = 0
    for (const [i,r] of rows.entries()) {
      if (r.via !== via || r.generation !== generation || r.senderGeneration !== senderGeneration ||
          r.audio.generation !== initial.audio.generation)
        return reject('troca de via ou geração')
      if (r.source !== 'FhdPattern' || r.sourceWidth !== 1920 || r.sourceHeight !== 1080)
        return reject('sem origem nativa 1920×1080')
      if (r.mainFormat[0] !== 1920 || r.mainFormat[1] !== 1080)
        return reject('sem 1920×1080 no encoder principal')
      const [w,h]=light?[960,540]:[1920,1080]
      if (r.width !== w || r.height !== h || r.videoWidth !== w || r.videoHeight !== h)
        return reject(`sem ${w}×${h} decodificado e apresentado`)
      if (r.codec.toLowerCase() !== 'video/h264' || r.errors || r.incompatible)
        return reject('codec, erro de fluxo ou envio incompatível')
      if (light && (via!=='rtp' || r.profile!=='Light' || r.mainCompatible ||
          !Array.isArray(r.sps) || r.sps.join(',')!=='66,192,31' ||
          !Array.isArray(r.format) || r.format.join(',')!=='960,540,30'))
        return reject('perfil leve incompatível')
      if (via === 'rtp' && ((!light && (r.profile !== 'Main' || !r.mainCompatible)) ||
          r.mainSps.some((b,k) => b !== initial.mainSps[k]) ||
          r.rtpPt !== r.boundPt || r.rtpPt !== initial.rtpPt))
        return reject('perfil, SPS ou PT incompatível')
      if (!i) continue
      const prev = rows[i-1]
      if (r.audio.packetsReceived === prev.audio.packetsReceived) audioStopped=true
      if (via === 'data') {
        for (const pts of r.decodedPtsUs) {
          if (pts <= lastOutputPts) return reject('PTS de saída repetido ou regressivo')
          outputs.add(pts)
          lastOutputPts = pts
          decoded++
        }
      }
      for (const p of r.presented) {
        if (p[displayKey] <= lastDisplayId) return reject('imagem repetida ou regressiva')
        if (via === 'data' && !outputs.has(p.ptsUs)) return reject('desenho sem saída do decoder')
        maxPauseMs = Math.max(maxPauseMs,p.ms-lastDisplay)
        lastDisplay = p.ms
        lastDisplayId = p[displayKey]
        presented++
      }
      maxPauseMs = Math.max(maxPauseMs,observed(r)-lastDisplay)
    }
    if (via === 'rtp') {
      if (last.freezeCount > first.freezeCount || last.totalFreezesDuration > first.totalFreezesDuration)
        frozen=true
      decoded = last.framesDecoded-first.framesDecoded
    }
    const decodedFps = 1000*decoded/durationMs
    const continuity=audioContinuity(rows,audioRun)
    if (continuity.maxAudioGapMs>=100) audioGap=true
    const {source,sourceWidth,sourceHeight,width,height,videoWidth,videoHeight} = first
    summaries.push({via,generation,senderGeneration,source,sourceWidth,sourceHeight,
      mainFormat:[...first.mainFormat],width,height,videoWidth,videoHeight,durationMs,decoded,decodedFps,
      observedDurationMs,presented,presentedFps:1000*presented/observedDurationMs,maxPauseMs,
      audioPackets:last.audio.packetsReceived-first.audio.packetsReceived,...continuity})
    if (!presented || maxPauseMs >= 250) pause=true
    if (remote?!remoteCadence(summaries.at(-1),light):decodedFps < targetFps*.95) slow = true
  }
  if (audioStopped) return reject('áudio sem progresso')
  if (frozen) return reject('congelamento RTP')
  if (pause) return reject('pausa na apresentação')
  if (audioGap) return reject('interrupção de áudio')
  if (slow) return reject('cadência insuficiente em pelo menos uma janela')
  if (light) return result('aprovada','540p30')
  return targetFps === 30 ? result('parcial','1080p30') : result('aprovada','1080p60')
}
