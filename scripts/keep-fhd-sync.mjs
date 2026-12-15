import {qualifyFhdRun,splitFhdWindows,segments,trialSummary,withinSyncLimits} from './keep-fhd-metrics.mjs'

const port=n=>Number.isInteger(n) && n>0 && n<=65535
const publicV4=ip=>{
  const parts=ip.split('.').map(Number)
  if (parts.length!==4 || parts.join('.')!==ip || !parts.every(n=>Number.isInteger(n) && n>=0 && n<256)) return false
  const [a,b,c]=parts
  return a>0 && a<224 && a!==10 && a!==127 && !(a===100 && b>=64 && b<=127) &&
    !(a===169 && b===254) && !(a===172 && b>=16 && b<=31) &&
    !(a===192 && (b===168 || b===0 && [0,2].includes(c) || b===88 && c===99)) &&
    !(a===198 && (b===18 || b===19 || b===51 && c===100)) && !(a===203 && b===0 && c===113)
}
const refusal = (c,remote)=>{
  if (typeof c?.candidate !== 'string' || /[\r\n]/.test(c.candidate)) return 'syntax'
  const f=c.candidate.split(/\s+/)
  if (!/^candidate:.+/.test(f[0]) || f[1]!=='1' || f[6]!=='typ' ||
      !/^\d+$/.test(f[5]) || !port(+f[5])) return 'syntax'
  if (f[7]!== (remote?'srflx':'host')) return 'kind'
  if (f[2]?.toLowerCase()!=='udp') return 'protocol'
  if (/\.local\.?$/i.test(f[4])) return 'mdns'
  if (remote?!publicV4(f[4]):f[4]!=='127.0.0.1') return 'outside'
}
const icePort=c=>+c.candidate.split(/\s+/)[5]
function publicCandidate({candidate,sdpMid,sdpMLineIndex}) {
  const fields=candidate.split(/\s+/)
  if (!/^\d+$/.test(fields[3])) throw Error('prioridade inválida')
  return {candidate:`candidate:1 1 udp ${fields[3]} ${fields[4]} ${fields[5]} typ srflx raddr 0.0.0.0 rport 0`,
    sdpMid,sdpMLineIndex}
}
const connected=s=>s==='connected' || s==='completed'
const observed=kind=>kind==null?'missing':['host','prflx','srflx','relay'].includes(kind)?kind:'other'
const pairState=state=>state==null?'missing':
  ['frozen','waiting','in-progress','failed','succeeded'].includes(state)?state:'other'
const hidden=ip=>ip==null || ip==='' || (typeof ip==='string' && /\.local\.?$/i.test(ip))

const counter=n=>Number.isSafeInteger(n) && n>=0?n:null
function movement(before,after) {
  if (counter(before)===null || counter(after)===null) return 'unknown'
  return after===before?'same':after>before?'advanced':'regressed'
}

// Apenas no caminho de recusa. Comparar a leitura atual com a última prova,
// sem conservar o relatório RTCStats nem expor IDs, endereços ou contadores.
function pendingPair(t,p,stats,binding) {
  const key=binding?.key
  function identity(previous,id) {
    if (!previous || !id) return 'unknown'
    return previous===id?'same':'changed'
  }
  function candidate(side,id,expectedPort,kind) {
    const match=identity(key?.[side],id)
    if (match!=='same') return match
    const c=stats.get(id)
    if (!c || c.id!==id || !port(c.port) || !c.type || !c.transportId || !c.protocol ||
        !c.candidateType || (side==='remote' && !c.address)) return 'unknown'
    if (c.type!==`${side}-candidate` || c.transportId!==t.id || c.protocol!=='udp' ||
        c.candidateType!==kind || c.port!==expectedPort || c.relayProtocol!=null || c.deleted===true)
      return 'changed'
    if (key.remoteAddress) return c.address===key[`${side}Address`] && c.ip===key[`${side}Ip`]?'same':'changed'
    if (side==='remote') return c.address==='127.0.0.1' && (!c.ip || c.ip===c.address)?'same':'changed'
    return [c.address,c.ip].every(ip=>hidden(ip) || ip==='127.0.0.1')?'same':'changed'
  }
  const transport=identity(key?.transport,t.id)
  const pair=p.id===t.selectedCandidatePairId && p.transportId===t.id && p.type==='candidate-pair'
    ?identity(key?.pair,p.id):'unknown'
  const local=candidate('local',p.localCandidateId,key?.port,key?.kind)
  const remote=candidate('remote',p.remoteCandidateId,binding?.hostPort,key?.remoteKind??'host')
  const changes=transport==='same'?movement(key.changes,t.selectedCandidatePairChanges):'unknown'
  const prior=[transport,pair,local,remote,changes].every(x=>x==='same')?binding:null
  return {transport,pair,local,remote,changes,nominated:typeof p.nominated==='boolean'?p.nominated:null,
    requests:movement(prior?.requests,p.requestsSent),
    responses:movement(prior?.responses,p.responsesReceived),
    consent:movement(prior?.consent,p.consentRequestsSent)}
}

// BUNDLE exclusivo: a existência de um par bem-sucedido qualquer não prova
// qual transporte está em uso. IDs e endpoints nunca entram no diagnóstico.
function selected(pc,stats,{host,browser,binding,diagnostics,refuse,remote},allowPending=false) {
  const failed=[]
  const validation={localType:'unread',remoteType:'unread',failed}
  diagnostics.validation=validation
  const transports=[...stats.values()].filter(s=>s.type==='transport')
  if (transports.length!==1) {
    failed.push('transport.count')
    refuse('transport')
  }
  const [t]=transports
  if (!t.id || stats.get(t.id)?.id!==t.id) failed.push('transport.identity')
  if (t.dtlsState!=='connected') failed.push('transport.dtls')
  if (pc.sctp?.transport && pc.sctp.transport.state!=='connected') failed.push('transport.sctp')
  if (t.iceState!==undefined && !connected(t.iceState)) failed.push('transport.ice')
  if (pc.connectionState!=='connected') failed.push('pc.connection')
  if (!connected(pc.iceConnectionState)) failed.push('pc.ice')
  if (failed.length) refuse('transport')
  const p=stats.get(t.selectedCandidatePairId)
  diagnostics.pairState=pairState(p?.state)
  if (!p?.id || p.id!==t.selectedCandidatePairId) failed.push('pair.identity')
  if (p && p.type!=='candidate-pair') failed.push('pair.role')
  if (p && p.transportId!==t.id) failed.push('pair.transport')
  // Na entrada remota ainda não há uma prova anterior. Só a transição de
  // estado pode faltar: conferir também os dois candidatos antes de esperar.
  const pending=allowPending && remote && !binding && p?.state==='in-progress' &&
    p.nominated===true && Number.isFinite(t.timestamp) && t.timestamp>=0 &&
    counter(t.selectedCandidatePairChanges)!==null && counter(p.requestsSent)>0 &&
    counter(p.responsesReceived)!==null && counter(p.consentRequestsSent)!==null
  if (p && p.state!=='succeeded' && !pending) failed.push('pair.state')
  if (p && p.nominated!==true) failed.push('pair.nomination')
  if (failed.length) {
    if (p?.state==='in-progress') {
      const d=diagnostics.pendingPair=pendingPair(t,p,stats,binding)
      // Este retorno não é uma prova. Só autoriza uma segunda observação.
      if (allowPending && failed.length===1 && d.nominated &&
          d.requests==='advanced' && d.consent==='advanced' && d.responses==='same' &&
          Number.isFinite(binding?.timestamp) && Number.isFinite(t.timestamp) && t.timestamp>binding.timestamp)
        return {pending:true,timestamp:t.timestamp,requests:p.requestsSent,
          responses:p.responsesReceived,consent:p.consentRequestsSent}
    }
    refuse('selection')
  }
  const l=stats.get(p.localCandidateId),r=stats.get(p.remoteCandidateId)
  validation.localType=observed(l?.candidateType)
  validation.remoteType=observed(r?.candidateType)
  // Na T9, o Chrome pode descobrir o destino antes de aplicar o srflx.
  // Exigir abaixo o mesmo endereço e porta anunciados, inclusive para prflx.
  const destinations=remote?['srflx','prflx']:['host']
  for (const [side,c,id] of [['local',l,p.localCandidateId],['remote',r,p.remoteCandidateId]]) {
    if (!c?.id || c.id!==id) failed.push(`${side}.identity`)
    if (!c) continue
    if (c.type!==`${side}-candidate`) failed.push(`${side}.role`)
    if (c.transportId!==t.id) failed.push(`${side}.transport`)
    if (c.protocol!=='udp') failed.push(`${side}.protocol`)
    const types=side==='remote'?destinations:remote?['host','srflx','prflx']:['host','prflx']
    if (!types.includes(c.candidateType)) failed.push(`${side}.kind`)
    if (c.relayProtocol!=null) failed.push(`${side}.relay`)
    if (c.deleted===true) failed.push(`${side}.deleted`)
  }
  let reason=failed.length?'route':null
  // Registrar também erros posteriores, sem substituir a porta pela sinalizada.
  if (r) {
    if (r.address!==(remote?host.candidate.split(/\s+/)[4]:'127.0.0.1')) failed.push('remote.network')
    if (r.ip && r.ip!==r.address) failed.push('remote.ip')
    if (r.port==null) failed.push('remote.port.missing')
    else if (!port(r.port)) failed.push('remote.port.invalid')
    else if (r.port!==icePort(host)) failed.push('remote.port.mismatch')
    if (failed.length) reason??='remote'
  }
  if (l) {
    // O Chromium pode mostrar o socket anterior ao NAT; o Host exige os dois
    // endpoints públicos exatos. Fixar também a identidade vista neste lado.
    const mapped=remote && l.candidateType==='srflx'
    if (!remote || mapped) {
      const address=mapped?browser.candidate.split(/\s+/)[4]:'127.0.0.1'
      if (!hidden(l.address) && l.address!==address) failed.push('local.network')
      if (!hidden(l.ip) && l.ip!==address) failed.push('local.ip')
    }
    if (l.port==null) failed.push('local.port.missing')
    else if (!port(l.port)) failed.push('local.port.invalid')
    else if (browser && (!remote || mapped) && l.port!==icePort(browser)) failed.push('local.port.mismatch')
  }
  if (failed.length) refuse(reason??'local')
  const key={transport:t.id,pair:p.id,local:l.id,remote:r.id,kind:l.candidateType,
    port:l.port,changes:t.selectedCandidatePairChanges}
  if (remote) Object.assign(key,{remoteKind:r.candidateType,remoteAddress:r.address,remoteIp:r.ip,
    localAddress:l.address,localIp:l.ip})
  if (binding) {
    for (const field of Object.keys(key)) {
      if (key[field]===binding.key[field]) continue
      if (field==='remoteKind') failed.push('remote.kind')
      else failed.push(field==='port'?'local.port.changed':`${field}.changed`)
    }
    if (failed.length) refuse('changed')
  }
  return {pending,key,hostPort:r.port,receiverPort:remote?icePort(browser):l.port,timestamp:t.timestamp,
    requests:counter(p.requestsSent),responses:counter(p.responsesReceived),consent:counter(p.consentRequestsSent)}
}

export function trickle(send,apply,fail=()=>{},dual=false,remote=false) {
  if (remote && !dual) throw Error('modo inválido')
  const diagnostics={phase:'gathering',localSeen:0,hostSeen:0,submitted:0,released:0,checks:0,
    inspection:null,pairState:'unread',validation:null,pendingPair:null,
    refused:{syntax:0,kind:0,protocol:0,mdns:0,outside:0},reason:null}
  let browser,host,answered=false,complete=false,confirmed=false,timer,application
  let binding,busy=false,closed=false
  const inspect=(pc,stats,retry,prior=binding)=>
    selected(pc,stats,{host,browser,binding:prior,diagnostics,refuse,remote},retry)
  if (dual) Object.assign(diagnostics,{rechecks:0,reconfirmed:0})
  let tail=Promise.resolve()
  function serialize(work) {
    if (!dual) return work()
    const result=tail.then(work)
    tail=result.catch(()=>{closed=true})
    return result
  }
  async function observe(pc,generation,inspection) {
    begin(inspection)
    requireCurrent(pc,generation,inspection==='validate'?'sample':inspection)
    let stats
    try {stats=await pc.getStats()} catch {refuse('stats')}
    requireCurrent(pc,generation,'stats')
    if (!stats) refuse('stats')
    const first=inspect(pc,stats,true)
    if (!first.pending) return {stats,proof:first}
    return recheck(pc,generation,inspection,first,binding.at)
  }
  async function recheck(pc,generation,inspection,first,at) {
    diagnostics.rechecks++
    const deadline=Math.min(performance.now()+220,at+1500)
    if (deadline-performance.now()<=110) expired('recheck')
    function active() {
      if (closed) throw Error()
      if (binding) requireCurrent(pc,generation,'recheck')
      else if (pc.connectionState!=='connected' || !connected(pc.iceConnectionState)) expired('transport')
    }
    let timeout,stats
    try {
      stats=await Promise.race([
        new Promise((_,reject)=>{timeout=setTimeout(reject,deadline-performance.now())}),
        new Promise(resolve=>setTimeout(resolve,110)).then(()=>{
          if (performance.now()>=deadline) throw Error()
          active()
          return pc.getStats()
        })
      ])
    } catch {
      if (remote && performance.now()>=deadline) expired('recheck')
      refuse('recheck')
    }
    finally {clearTimeout(timeout)}
    active()
    if (performance.now()>=deadline) expired('recheck')
    if (!stats) refuse('stats')
    begin(inspection)
    // Comparar com a primeira leitura sem expor um vínculo provisório a proved.
    const proof=inspect(pc,stats,false,binding??first)
    if (!Number.isFinite(proof.timestamp) || proof.timestamp<=first.timestamp ||
        proof.requests===null || proof.consent===null ||
        !(proof.responses>first.responses && proof.requests>=first.requests &&
          proof.consent>=first.consent)) refuse('unconfirmed')
    diagnostics.reconfirmed++
    return {stats,proof}
  }
  function begin(inspection) {
    if (closed) throw Error()
    diagnostics.inspection=inspection
    diagnostics.pairState='unread'
    diagnostics.validation=null
    diagnostics.pendingPair=null
  }
  function refuse(reason) {
    if (closed) throw Error()
    closed=true
    clearTimeout(timer)
    diagnostics.phase='refused'
    diagnostics.reason=reason
    throw Error()
  }
  function expired(point) {
    refuse(remote?`expired.${point}`:'expired')
  }
  function requireCurrent(pc,generation,point) {
    if (closed) throw Error()
    if (!binding || binding.pc!==pc || binding.peerGeneration!==generation) expired('generation')
    if (pc.connectionState!=='connected' || !connected(pc.iceConnectionState)) expired('transport')
    if (!(performance.now()-binding.at<1500)) expired(point)
  }
  function advance() {
    if (closed || !answered || diagnostics.released) return
    if (remote && (!host || !browser)) return
    if (browser && !diagnostics.submitted) {
      clearTimeout(timer)
      diagnostics.submitted++
      diagnostics.phase='applying'
      send({type:'candidate',candidate:browser})
    }
    if (!host || !(browser?confirmed:complete)) return
    clearTimeout(timer)
    diagnostics.released++
    diagnostics.phase='checking'
    application=Promise.resolve(apply(host))
    return application
  }
  return {
    diagnostics,
    get proved() {return !!binding && !closed},
    validate(pc,stats,generation=binding?.peerGeneration) {
      begin('validate')
      if (!stats) refuse('stats')
      requireCurrent(pc,generation,'sample')
      inspect(pc,stats)
    },
    close() {closed=true;clearTimeout(timer)},
    local(c) {
      if (!c || c.candidate==='') complete=true
      else {
        diagnostics.localSeen++
        const reason=refusal(c,remote)
        if (reason) diagnostics.refused[reason]++
        else if (!diagnostics.released) browser??=remote?publicCandidate(c):c
      }
      return advance()
    },
    answer(sdp) {
      if (answered || sdp.type!=='answer' || /^\s*a=candidate:/im.test(sdp.sdp)) refuse('answer')
      send({type:'answer',sdp})
      answered=true
      diagnostics.phase='answered'
      if (!remote && !browser && !complete) timer=setTimeout(async()=>{
        complete=true
        try {await advance()} catch {fail()}
      },300)
      return advance()
    },
    remote(c) {
      diagnostics.hostSeen++
      const reason=refusal(c,remote)
      if (reason) {
        diagnostics.refused[reason]++
        refuse('host')
      }
      if (host) return
      host=c
      return advance()
    },
    confirm() {
      if (!diagnostics.submitted || confirmed) refuse('order')
      confirmed=true
      return advance()
    },
    sample(pc,generation=binding?.peerGeneration,consume=stats=>stats) {
      const live=typeof generation==='function'?generation:()=>generation
      const expected=live()
      return serialize(async()=>{
        if (!dual) refuse('order')
        const {stats}=await observe(pc,expected,'validate')
        requireCurrent(pc,live(),'sample')
        const value=await consume(stats)
        requireCurrent(pc,live(),'consume')
        return value
      })
    },
    settle(pc,generation) {
      return serialize(async()=>{
        if (!dual) refuse('expired')
        requireCurrent(pc,generation,'settle')
        if (remote) {
          // Evitar o cache curto do getStats da prova de encerramento.
          await new Promise(resolve=>setTimeout(resolve,110))
          const {proof}=await observe(pc,generation,'settle')
          if (!Number.isFinite(proof.timestamp) || !(proof.timestamp>binding.timestamp)) refuse('stale')
        }
      })
    },
    check(pc,{round,peerGeneration},consume) {
      const received=performance.now()
      return serialize(async()=>{
        begin('check')
        if (!application || busy || !Number.isSafeInteger(round) ||
            !Number.isSafeInteger(peerGeneration) || peerGeneration<=0 ||
            round!==(binding?.round??0)+1 || (binding &&
            (binding.pc!==pc || binding.peerGeneration!==peerGeneration))) refuse('order')
        busy=true
        diagnostics.checks++
        await application
        let proof,stats,initialRetry=false
        if (dual && binding) {
          ;({proof,stats}=await observe(pc,peerGeneration,'check'))
        } else {
          try {stats=await pc.getStats()} catch {
            begin('check')
            refuse('stats')
          }
          if (closed) return
          // Uma amostragem pode ter validado o par enquanto getStats estava pendente.
          begin('check')
          proof=inspect(pc,stats,remote)
          if (proof.pending) {
            initialRetry=true
            ;({proof,stats}=await recheck(pc,peerGeneration,'check',proof,received))
          }
        }
        if (closed) return
        const {hostPort,receiverPort,timestamp}=proof
        if ((timestamp!==undefined || binding?.timestamp!==undefined) &&
            (!Number.isFinite(timestamp) || timestamp<=binding?.timestamp)) refuse('stale')
        const at=initialRetry?received:performance.now()
        if (consume) {
          await consume(stats)
          if (closed) return
          if (performance.now()-at>=1500) expired('check')
        }
        if (binding) requireCurrent(pc,peerGeneration,'check')
        binding={pc,peerGeneration,round,...proof,at}
        diagnostics.phase='proved'
        send({type:'proof',round,peerGeneration,hostPort,receiverPort})
        busy=false
      })
    }
  }
}

// Um carimbo recente não garante que o contexto avançou em tempo real.
// Comparar durações desde a primeira leitura, sem corrigir os pulsos.
export function probeClock({gapLimitMs}={}) {
  const report={wallMs:null,contextMs:null,maxSkewMs:null,failure:null,firstFailureMs:null}
  let start,base,previous,low=0,high=0
  function sample(ms,ctx) {
    start??=ms
    report.wallMs=ms-start
    report.contextMs=null
    const time=ctx?.currentTime
    let failure
    if (!Number.isFinite(ms) || !Number.isFinite(time) || time<0) failure='unavailable'
    else if (ctx.state!=='running') failure='inactive'
    else if (time<previous) failure='regressed'
    else if (base===undefined) {
      // Sem a primeira leitura não existe uma origem comum para esta sessão.
      if (!report.failure) base=previous=time
    } else {
      previous=time
      report.contextMs=1000*time-1000*base
      // Na medição de lacunas, comparar também leituras em lados opostos
      // da origem. Só o diagnóstico histórico admite desvio de até 250 ms.
      const delta=report.contextMs-report.wallMs
      low=Math.min(low,delta)
      high=Math.max(high,delta)
      const skew=gapLimitMs===undefined?Math.abs(delta):high-low
      report.maxSkewMs=Math.max(report.maxSkewMs??0,skew)
      if (gapLimitMs===undefined?skew>250:skew>=gapLimitMs) failure='skew'
    }
    if (failure && !report.failure) {
      report.failure=failure
      report.firstFailureMs=report.wallMs
    }
    return !report.failure
  }
  return {sample,report}
}

// O relógio do worklet é o do contexto, não o instante de chegada do postMessage.
export function sampleTime(t,stamp,now,gapLimitMs) {
  if (![t,stamp?.contextTime,stamp?.performanceTime,now].every(x=>Number.isFinite(x)&&x>0)) return null
  const age=Math.max(Math.abs(now-stamp.performanceTime),Math.abs(1000*t-1000*stamp.contextTime))
  if (gapLimitMs===undefined?age>250:age>=gapLimitMs) return null
  return stamp.performanceTime+1000*(t-stamp.contextTime)
}

// Só o trecho recente e contínuo serve para controle. A nota final usa todas
// as referências das janelas, inclusive as ausentes, em syncResult.
export function warmupOffsets({markers,drawings,pulses,start,end},diagnostics={}) {
  const recent=markers.filter(m=>m.at>=start+400 && m.at<=end-400).slice(-6)
  const result=[]
  Object.assign(diagnostics,{checked:0,absent:0,reason:'insufficient'})
  function reject(reason) {
    diagnostics.reason=reason
    return []
  }
  // Procurar o sexto marcador só se faltar um ID sonoro. Mesmo nesse caso,
  // exigir a cadeia completa de flashes e desenhos, sem inferir o pulso.
  let newer
  for (const m of recent.reverse()) {
    diagnostics.checked++
    if (!Number.isInteger(m.id) || m.id<1 || m.id>511 ||
        !Number.isSafeInteger(m.ptsUs) || m.ptsUs<0 ||
        (newer && (newer.id!==m.id+1 || newer.ptsUs<=m.ptsUs ||
          newer.at-m.at<800 || newer.at-m.at>1500))) return reject('sequence')
    newer=m
    const seen=pulses.filter(p=>p.id===m.id)
    if (markers.filter(x=>x.id===m.id).length!==1 || seen.length>1) return reject('duplicate')
    const video=drawings.get(m.ptsUs)
    if (!Number.isFinite(video) || Math.abs(video-m.at)>=400) return reject('video')
    if (!seen.length) {
      if (++diagnostics.absent>1) return reject('insufficient')
      continue
    }
    const audio=seen[0].ms
    if (!Number.isFinite(audio)) return reject('clock')
    if (Math.abs(audio-m.at)>=400) return reject('cycle')
    if (!result.length && end-m.at>1900) return reject('stale')
    result.push(audio-video)
    if (result.length===5) {
      diagnostics.reason='complete'
      break
    }
  }
  return result.reverse()
}

const validId=id=>Number.isInteger(id) && id>0 && id<=511
const validRange=r=>Array.isArray(r) && r.length===2 && validId(r[0]) && validId(r[1]) && r[0]<=r[1]
const threeRanges=rs=>Array.isArray(rs) && rs.length===3 && [...rs].every((r,i)=>
  validRange(r) && (!i || r[0]===rs[i-1][1]+1))

// A origem fixa os IDs inclusivos de cada janela antes de emitir o sinal.
// A perda de um aviso não pode diminuir a lista esperada no receptor.
export function sourceReferences(firstId,counts=[60,60,60]) {
  if (!Array.isArray(counts) || counts.length!==3 ||
      ![...counts].every(validId) || !validId(firstId)) throw RangeError('referências inválidas')
  let next=firstId
  const ranges=counts.map(n=>{
    const first=next
    next+=n
    return Object.freeze([first,next-1])
  })
  if (next-firstId<180 || !validId(next-1)) throw RangeError('cobertura inválida')
  return Object.freeze(ranges)
}

function deviations(series) {
  // As pontas têm IDs próprios. Um par ausente não desloca a origem da deriva.
  const firstMs=series[0]??null,lastMs=series.at(-1)??null
  const offsets=series.filter(Number.isFinite)
  const {p95,max}=trialSummary(offsets.map(Math.abs))
  const minOffsetMs=offsets.length?Math.min(...offsets):null
  const maxOffsetMs=offsets.length?Math.max(...offsets):null
  const driftMs=series.length>1 && firstMs!==null && lastMs!==null?Math.abs(lastMs-firstMs):null
  return {pairs:offsets.length,p95Ms:p95,maxMs:max,firstMs,lastMs,
    driftMs,minOffsetMs,maxOffsetMs,
    amplitudeMs:offsets.length?maxOffsetMs-minOffsetMs:null}
}

// Só aceitar durações no relógio local de apresentação. captureMs precisa
// estar convertido para essa mesma base ou vir de uma medição externa comum.
// O instante de chegada do aviso ("at") nunca mede a latência de captura.
export function syncResult({markers,drawings,pulses,start,end,invalid=false,
  references,boundaries,captureClock,captureGaps}) {
  if (!Number.isFinite(start) || !Number.isFinite(end) || end<=start ||
      !Array.isArray(markers) || !Array.isArray(pulses) || !(drawings instanceof Map)) {
    return {status:'inconclusiva',verdict:'inconclusivo',reason:'sem intervalo medido',expected:null,
      ...deviations([]),pairs:null,windows:[],capture:{verdict:'inconclusivo'},
      missingAudio:null,missingVideo:null}
  }
  const grouped=threeRanges(references)
  // No plano local o fim é exclusivo para eventos de outras séries.
  // Preservar a convenção histórica do diagnóstico T9.
  const inPeriod=at=>!Number.isFinite(at) || (at>=start && (grouped?at<end:at<=end))
  const range=grouped?[references[0][0],references[2][1]]:validRange(references)?references:null
  const expected=range?range[1]-range[0]+1:null
  const timed=Array.isArray(boundaries) && boundaries.length===4 &&
    boundaries[0]===start && boundaries[3]===end &&
    [...boundaries].every((t,i)=>Number.isFinite(t) && (!i || t>boundaries[i-1]))
  const offsets=Array(expected??0).fill(null),latencies=Array(expected??0).fill(null)
  const ids=new Set(),byId=new Map(),repeated=new Set(),byMarker=new Map(),pts=new Set()
  const duplicateMarkers=new Set(),duplicatePts=new Set()
  let unmatched=0,irregular=0,audioOutside=0
  for (const m of markers) {
    if (!validId(m?.id)) {
      if (inPeriod(m?.at)) irregular++
      continue
    }
    ids.add(m.id)
    if (range && (m.id<range[0] || m.id>range[1])) {
      if (grouped && inPeriod(m.at)) irregular++
      continue
    }
    if (!range && !(m.at>=start+400 && m.at<=end-400)) continue
    if (byMarker.has(m.id)) duplicateMarkers.add(m.id)
    if (pts.has(m.ptsUs)) duplicatePts.add(m.ptsUs)
    pts.add(m.ptsUs)
    byMarker.set(m.id,m)
  }
  if (!range || byMarker.size!==expected) irregular++
  for (const p of pulses) {
    if (!validId(p?.id) || !(grouped?byMarker:ids).has(p.id)) {
      const at=p?.ms??p?.observedMs
      if (inPeriod(at)) unmatched++
      continue
    }
    if (byId.has(p.id)) repeated.add(p.id)
    byId.set(p.id,repeated.has(p.id)?null:p.ms)
  }
  let missingAudio=0,unseen=0,outside=0,absent=0,duplicates=0,untimed=0,previous
  const measured=[...byMarker.values()].sort((a,b)=>a.id-b.id)
  let lastAudio=-Infinity,lastVideo=-Infinity,lastCapture=-Infinity
  for (const m of measured) {
    const {at,ptsUs,id}=m
    if (duplicateMarkers.has(id) || duplicatePts.has(ptsUs) ||
        !Number.isFinite(at) || !Number.isSafeInteger(ptsUs) || ptsUs<0) {
      irregular++
      continue
    }
    if (previous && (at-previous.at<800 || at-previous.at>1500 ||
        ptsUs<=previous.ptsUs || id!==previous.id+1)) irregular++
    previous=m
    const audio=byId.get(id),video=drawings.get(ptsUs)
    if (grouped && ((Number.isFinite(audio) && audio<=lastAudio) ||
        (Number.isFinite(video) && video<=lastVideo))) {
      irregular++
      continue
    }
    if (Number.isFinite(audio)) lastAudio=audio
    if (Number.isFinite(video)) lastVideo=video
    const beyond=Number.isFinite(audio) && (audio<start || audio>end)
    if (!Number.isFinite(audio) || beyond) {
      missingAudio++
      if (beyond) audioOutside++
      else if (!byId.has(id)) absent++
      else if (repeated.has(id)) duplicates++
      else untimed++
    }
    // O ID define a janela da origem. Atraso que transborda para a janela
    // seguinte ainda é mensurável. A tolerância do aviso pertence só ao T9.
    if (!Number.isFinite(video)) unseen++
    else if ((!grouped && Math.abs(video-at)>=400) || video<start || video>end) outside++
    else {
      if (range && (captureClock==='shared' || captureClock==='external') &&
          Number.isFinite(m.captureMs) && m.captureMs>=0 && m.captureMs>lastCapture) {
        latencies[id-range[0]]=video-m.captureMs
        lastCapture=m.captureMs
      }
      if (Number.isFinite(audio) && !beyond) {
        if (range) offsets[id-range[0]]=audio-video
        else offsets.push(audio-video)
      }
    }
  }
  const windows=grouped?references.map(([first,last],i)=>({
    expected:last-first+1,durationMs:timed?boundaries[i+1]-boundaries[i]:null,
    ...deviations(offsets.slice(first-range[0],last-range[0]+1))
  })):[]
  const fullWindows=grouped && timed && windows.every(w=>w.durationMs>=60000)
  const summary=deviations(offsets)
  const missingVideo=unseen+outside
  const videoComplete=!invalid && !irregular && !missingVideo && expected>=180 &&
    measured[0].at-start<=1900 && end-measured.at(-1).at<=1900
  const partial=!videoComplete || unmatched || missingAudio || summary.pairs!==expected || (grouped && !fullWindows)
  const capture=trialSummary(latencies)
  capture.verdict=fullWindows && videoComplete && capture.count===expected && captureGaps===0?
    'aprovado':'inconclusivo'
  const ok=withinSyncLimits(summary,grouped)
  // T9 ainda fornece uma faixa global para seu diagnóstico histórico. Só a
  // prova por janela pode participar do veredito de aceitação da etapa 6.
  return {status:partial?'inconclusiva':ok?'aprovada':'reprovada',
    verdict:partial || !grouped?'inconclusivo':ok?'aprovado':'reprovado',
    reason:partial?'referência incompleta ou ambígua':ok?'dentro dos limites':'desvio A/V',
    expected,missingAudio,missingVideo,absent,duplicates,untimed,
    unseen,outside,audioOutside,unmatched,irregular,...summary,windows,capture,
    captureGaps:Number.isSafeInteger(captureGaps) && captureGaps>=0?captureGaps:null}
}

const peak=(a,b)=>Number.isFinite(b)?Math.max(a??0,b):a

export function collector(dual=false,remote=false) {
  const commanded=dual?segments():null
  const rows=[],drawings=new Map(),receivedAt=new Map()
  const d={received:0,decoded:0,presented:0,skipped:0,gaps:0,needIdr:0,errors:0,
    peakDecoderQueue:null,maxDecodePauseMs:null,maxLagGrowthMs:null,maxToDrawMs:null,
    peakBuffered:null,peakAckAgeMs:null,peakQueue:null,peakAgeMs:null}
  let firstImage,epoch,lastSeq=-1,lastOutput,baseLag,width,height,videoWidth,videoHeight,measuring=false
  let decodedPtsUs=[],presented=[],windows=[]
  let complete=0,lastComplete,lastInput,maxCompleteGap,maxInputGap
  let request,idrAfterRequest=0,lastIdrWaitMs,maxIdrWaitMs
  function remember(ptsUs,at) {
    // 12 AUs de espera + 4 no decoder + o desenho pendente.
    if (receivedAt.size>=17) receivedAt.delete(receivedAt.keys().next().value)
    receivedAt.set(ptsUs,at)
  }
  function reassembled({ptsUs,key,epoch},at) {
    remember(ptsUs,at)
    if (!remote) return
    complete++
    maxCompleteGap=peak(maxCompleteGap,at-lastComplete)
    lastComplete=at
    // Até a próxima chave completa na mesma época. A fila, o decoder e
    // o desenho podem atrasar depois disso; não prolongar a espera pela chave.
    if (key && request && request.epoch===epoch) {
      lastIdrWaitMs=at-request.at
      maxIdrWaitMs=peak(maxIdrWaitMs,lastIdrWaitMs)
      idrAfterRequest++
      request=undefined
    }
  }
  function event(e,now=performance.now()) {
    epoch??=e.epoch
    if (epoch!==e.epoch) d.errors++
    if (e.type==='received') {
      d.received++
      d.gaps+=Math.max(0,e.seq-lastSeq-1)
      lastSeq=e.seq
      d.peakDecoderQueue=peak(d.peakDecoderQueue,e.queue)
      if (!receivedAt.has(e.ptsUs)) remember(e.ptsUs,e.at)
      if (remote) {
        maxInputGap=peak(maxInputGap,e.at-lastInput)
        lastInput=e.at
      }
    } else if (e.type==='decoded') {
      d.decoded++
      width=e.width
      height=e.height
      if (width!==1920 || height!==1080) d.errors++
      decodedPtsUs.push(e.ptsUs)
      if (measuring) d.maxDecodePauseMs=peak(d.maxDecodePauseMs,e.at-lastOutput)
      lastOutput=e.at
    } else if (e.type==='presented') {
      // now é lido após drawImage. O timestamp do rAF pode preceder a última leitura.
      d.presented++
      firstImage??=now
      videoWidth=e.width
      videoHeight=e.height
      if (videoWidth!==1920 || videoHeight!==1080) d.errors++
      // Um PTS apresentado duas vezes não identifica um único desenho.
      drawings.set(e.ptsUs,drawings.has(e.ptsUs)?null:now)
      presented.push({ms:now,ptsUs:e.ptsUs})
      // Diferença entre durações, sem sincronizar os relógios das duas pontas.
      if (measuring) {
        baseLag??={now,ptsUs:e.ptsUs}
        const growth=(now-baseLag.now)-(e.ptsUs-baseLag.ptsUs)/1000
        if (growth<0) baseLag={now,ptsUs:e.ptsUs}
        d.maxLagGrowthMs=peak(d.maxLagGrowthMs,growth)
      }
      d.maxToDrawMs=peak(d.maxToDrawMs,now-receivedAt.get(e.ptsUs))
    } else if (e.type==='skipped') d.skipped++
    else if (e.type==='need_idr') {
      d.needIdr++
      if (remote && (!request || request.epoch!==e.epoch)) request={epoch:e.epoch,at:e.at}
    }
    else if (e.type==='error') d.errors++
  }

  function sample({state,ms,stateMs,visible,audio,index}) {
    const {source,sourceWidth,sourceHeight,mainFormat,mainSps,peerGeneration,incompatible}=state??{}
    const lab=state?.lab??{}
    d.peakBuffered=peak(d.peakBuffered,lab.buffered)
    d.peakAckAgeMs=peak(d.peakAckAgeMs,lab.peakAckAgeMs??lab.ackAgeMs)
    d.peakQueue=peak(d.peakQueue,lab.peakQueue)
    d.peakAgeMs=peak(d.peakAgeMs,lab.peakAgeMs)
    if (!measuring && ms-firstImage>=30000) {
      measuring=true
      lastOutput=ms
    }
    if (measuring) d.maxDecodePauseMs=peak(d.maxDecodePauseMs,ms-lastOutput)
    const stale=!Number.isFinite(stateMs) || ms-stateMs>2000 || stateMs>ms ||
      lab.mode!=='Data' || lab.epoch!==epoch || state.localPair!==true || state.hardware!==true ||
      !Array.isArray(mainSps) || mainSps.length!==3 || !Number.isSafeInteger(lab.presentedSeq)
    const elapsed=ms-rows.at(-1)?.ms
    rows.push({via:'data',ms,visible,stale,audio,source,sourceWidth,sourceHeight,mainFormat,
      generation:epoch,senderGeneration:peerGeneration,width,height,videoWidth,videoHeight,
      codec:'video/H264',errors:d.errors,incompatible,decodedPtsUs,presented,
      decodedFps:elapsed>0?1000*decodedPtsUs.length/elapsed:null,
      presentedFps:elapsed>0?1000*presented.length/elapsed:null})
    decodedPtsUs=[]
    presented=[]
    if (commanded) {
      commanded.add(rows.at(-1),index)
      windows=commanded.windows
    } else windows=splitFhdWindows(rows,firstImage)
    return windows.length
  }
  function result() {
    const fhd=qualifyFhdRun(windows,60,remote)
    if (fhd.status==='aprovada' && (d.maxLagGrowthMs>250 || d.maxDecodePauseMs>=250)) {
      fhd.status='reprovada'
      fhd.reason=d.maxLagGrowthMs>250?'atraso acumulado':'pausa na saída WebCodecs'
    }
    const diagnostics={...d,width:width??null,height:height??null,
      videoWidth:videoWidth??null,videoHeight:videoHeight??null}
    if (!d.received) {
      for (const key of ['received','decoded','presented','skipped','gaps']) diagnostics[key]=null
      if (!d.needIdr) diagnostics.needIdr=null
      if (!d.errors) diagnostics.errors=null
    }
    return {fhd,diagnostics}
  }
  function sync(markers,pulses,invalid,references) {
    const boundaries=[...windows.map(w=>w[0].ms),windows.at(-1)?.at(-1).ms]
    return syncResult({markers,pulses,drawings,references,invalid:invalid || windows.length!==3,
      start:boundaries[0],end:boundaries.at(-1),boundaries})
  }
  function offsets(markers,pulses,from,to,diagnostics) {
    return warmupOffsets({markers,pulses,drawings,start:firstImage+from,end:firstImage+to},diagnostics)
  }
  function counters(now=performance.now()) {
    const {skipped,gaps,needIdr,peakDecoderQueue,maxToDrawMs,peakAckAgeMs}=d
    const row={skipped,gaps,needIdr,peakDecoderQueue,maxToDrawMs,peakAckAgeMs}
    if (remote) Object.assign(row,{
      reassembled:complete,decoderInputs:d.received,
      maxReassemblyPauseMs:peak(maxCompleteGap,now-lastComplete),
      maxInputPauseMs:peak(maxInputGap,now-lastInput),
      idrAfterRequest,lastIdrWaitMs,maxIdrWaitMs,pendingIdrMs:request && now-request.at
    })
    return row
  }
  return {event,sample,result,sync,offsets,reassembled,counters,get firstImage(){return firstImage}}
}
