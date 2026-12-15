// Bancada T8: o vídeo leve é apresentado pela trilha RTP.
import {createDeliveryReader} from './keep-delivery.mjs'
import {segments,qualifyLightRun} from './keep-fhd-metrics.mjs'
import {syncResult} from './keep-fhd-sync.mjs'

export function coordinator(role,send) {
  const main=role==='viewer',report={role}
  let joined=false,armed=false,next=0,pending,post,verified=false
  function sample(seconds,frames,packets) {
    if (main && !joined && seconds>=5) {
      if (!(frames>0 && packets>0)) throw Error('sem progresso inicial')
      report.before={frames,packets}
      joined=true
      send({type:'join'})
    }
    if (!armed && seconds>=30) {
      armed=true
      send({type:'armed'})
    }
    if (main && report.commonMs && !verified) {
      post??={seconds,frames,packets}
      if (seconds-post.seconds>=3) {
        if (!(frames>post.frames && packets>post.packets)) throw Error('sem progresso final')
        report.after={frames:frames-post.frames,packets:packets-post.packets}
        verified=true
        send({type:'verified'})
      }
    }
  }
  function command({type,index,commonMs,peakKbps}) {
    if (type==='measure' && armed && index===next && next<4 && pending==null) {
      pending=index
      return false
    }
    if (type==='done' && verified) return true
    if (type!==(main?'departed':'leave') || next!==4 || report.commonMs ||
        !Array.isArray(commonMs) || commonMs.length!==3 ||
        !commonMs.every(ms=>Number.isSafeInteger(ms) && ms>=60000) ||
        !Number.isSafeInteger(peakKbps) || peakKbps<=0 || peakKbps>32000) throw Error('barreira')
    Object.assign(report,{commonMs,peakKbps})
    return !main
  }
  function ack(index) {
    if (index!==next || index!==pending) throw Error('ordem')
    pending=undefined
    next++
    send({type:'boundary',index})
  }
  return {sample,command,take:()=>pending,ack,report}
}

// Linha central do cabeçalho sintético após redução pela metade.
function decode(pixels) {
  const bit=x=>pixels[x*4]<64?0:pixels[x*4]>192?1:null
  const white=bit(16)
  let seq=0
  for(let i=0;i<32;i++) {
    const value=bit(40+i*16)
    if (value==null) return null
    seq+=value*2**i
  }
  if (white!==Number(seq%60<6)) return null
  return {seq,white}
}

// Na T9 ler uma faixa inteira, sem recorte subamostrado de uma linha no
// decoder móvel. O número vem do cabeçalho; a posição e as cores da barra
// (que se repetem a cada 240 imagens) só servem para refutá-lo.
function remoteFrame(pixels) {
  if (pixels.length!==960*48*4) return 'badHeader'
  const color=(x,y)=>{
    const i=(y*960+x)*4
    if (pixels[i+3]!==255) return 'transparent'
    const r=pixels[i],g=pixels[i+1],b=pixels[i+2]
    const high=Math.max(r,g,b),low=Math.min(r,g,b)
    if (high-low<=44) {
      if (low>180) return 1
      if (high<76) return 0
    }
    if (r-b>60 && r>g) return 'orange'
    if (b-r>45 && b>g) return 'blue'
    return null
  }
  const bit=x=>{
    let light=0,dark=0,transparent=0
    for (const y of [8,16,24]) for (const dx of [-3,0,3]) {
      const c=color(x+dx,y)
      if (c===1) light++
      if (c===0) dark++
      if (c==='transparent') transparent++
    }
    // Uma linha sem sinal é tolerável; uma linha com o valor oposto não é.
    if (light>=6 && dark<2) return 1
    if (dark>=6 && light<2) return 0
    return transparent>=6?'transparent':'badHeader'
  }
  const white=bit(16)
  if (typeof white!=='number') return white
  let seq=0
  for (let i=0;i<32;i++) {
    const value=bit(40+i*16)
    if (typeof value!=='number') return value
    seq+=value*2**i
  }
  if ((!seq && !white) || (seq===0xffffffff && white)) return 'noContrast'
  if (white!==Number(seq%60<6)) return 'badPhase'
  const start=(seq%240)*4
  // As posições vizinhas distam quatro pixels. Confirmar os dois lados
  // de cada borda para não aceitar a mesma barra entre duas posições.
  for (const [offset,want] of [[-2,'orange'],[1,1],[12,1],[22,1],[25,'blue'],[48,'orange'],[80,'blue']]) {
    const x=(start+offset+960)%960
    let votes=0
    for (const y of [37,40,44]) if (color(x,y)===want) votes++
    if (votes<2) return 'badMotion'
  }
  return {seq,white}
}

export function flashes(remote=false,counts) {
  const edges=new Map()
  let last,lastMs,highest,advancedAt,readyAt,candidate
  function begin(ms) {
    // O Host só abre a origem depois de receber os dois ready. Descontar
    // também o tempo que a página já passou aguardando o outro participante.
    readyAt??=ms
  }
  const allowance=ms=>Math.ceil(ms*.06)+15
  function plausible(seq,ms) {
    const previous=candidate
    candidate=undefined
    // A barra e a fase se repetem a cada 240 imagens. Refutar colisões
    // impossíveis desde o ready e saltos acima da margem de 250 ms.
    if (seq>270*60 || (readyAt!=null && seq>allowance(ms-readyAt))) return false
    if (highest==null || seq-highest<=allowance(ms-advancedAt)) return true
    // Ao recuperar um atraso real, a sequência pode permanecer adiantada.
    // O primeiro quadro é incerto. Só o seguinte pode voltar a contar.
    if (previous && seq>previous.seq && ms>previous.ms && ms-previous.ms<250 &&
        seq-previous.seq<=Math.ceil((ms-previous.ms)*.06)+1) return true
    candidate={seq,ms}
    return false
  }
  function observe(pixels,ms) {
    if (remote && ms-lastMs>=250) last=undefined
    lastMs=ms
    let frame=pixels && (remote?remoteFrame(pixels):decode(pixels))
    if (remote && frame && typeof frame!=='string') {
      const seq=frame.seq
      if (!plausible(seq,ms)) frame='impossible'
      else {
        if (seq<highest) {
          for (const id of [highest,seq]) edges.set(id-id%60,null)
          last=undefined
          return seq
        }
        if (seq!==highest) {
          highest=seq
          advancedAt=ms
        }
      }
    } else candidate=undefined
    if (typeof frame==='string') {
      if (counts) counts[frame]++
      last=undefined
      return
    }
    if (last && frame && frame.seq<last.seq) {
      for(const seq of [last.seq,frame.seq]) edges.set(seq-seq%60,null)
    }
    if (frame?.white && last?.white===0 && frame.seq>last.seq && frame.seq-last.seq<=6) {
      const start=frame.seq-frame.seq%60
      edges.set(start,edges.has(start)?null:ms)
    }
    last=frame
    return frame?.seq
  }
  function drawings(markers) {
    return new Map(markers.map(m=>[m.ptsUs,edges.get(m.seq)]))
  }
  return {observe,drawings,begin}
}

// T9: diagnóstico cumulativo, nunca uma janela de qualificação. Contar
// intervalos a partir do primeiro evento e incluir o silêncio até a leitura.
export function cadence() {
  const round=x=>Math.round(x*100)/100
  const fps=(frames,ms)=>ms>=500?round(frames*1000/ms):undefined
  let first,last,lastId,presented=0,maxPause=0
  let decoded=0,begin,end,maxDecode=0,latest,breaks=0
  const counters={framesDecoded:'decoded',framesDropped:'rtpDropped',framesReceived:'rtpReceived',
    packetsLost:'rtpLost',nackCount:'nacks',pliCount:'plis'}
  const bases=new Map()
  function draw(ms,id) {
    if (!Number.isSafeInteger(id) || id<=lastId) return
    first??=ms
    maxPause=Math.max(maxPause,ms-(last??ms))
    last=ms
    lastId=id
    presented++
  }
  function decode(ms) {
    begin??=ms
    maxDecode=Math.max(maxDecode,ms-(end??ms))
    end=ms
    decoded++
  }
  function rtp(row) {
    const valid=Number.isFinite(row?.ms) && row.ms>=0 &&
      Number.isSafeInteger(row.generation) && row.generation>=0
    // Um salto do relógio ou troca de fluxo invalida todas as séries.
    // Já a ausência de um contador não diz nada sobre os demais.
    let broken=latest && (!valid || row.generation!==latest.generation ||
      row.ms<=latest.ms || row.ms-latest.ms>2000)
    if (broken) bases.clear()
    latest=valid?{ms:row.ms,generation:row.generation}:undefined
    if (valid) for (const key in counters) {
      const value=row[key],base=bases.get(key)
      if (!Number.isSafeInteger(value) || value<0) {
        if (bases.delete(key)) broken=true
      } else if (!base || value<base.last) {
        if (base) broken=true
        bases.set(key,{ms:row.ms,first:value,last:value})
      } else base.last=value
    }
    if (broken) breaks++
  }
  function snapshot(now) {
    if (!presented && !decoded && !latest && !breaks) return
    const elapsed=presented?now-first:0
    const row={elapsedMs:round(elapsed),presented}
    if (presented) {
      row.presentedFps=fps(presented-1,elapsed)
      row.maxPauseMs=round(Math.max(maxPause,now-last))
    }
    if (decoded) {
      row.decoded=decoded
      row.decodedMs=round(now-begin)
      row.decodedFps=fps(decoded-1,now-begin)
      row.maxDecodePauseMs=round(Math.max(maxDecode,now-end))
    } else if (latest || breaks) {
      row.rtpBreaks=breaks
      for (const [key,base] of bases) {
        const ms=latest.ms-base.ms,name=counters[key]
        if (!ms) continue
        row[name]=base.last-base.first
        row[name+'Ms']=round(ms)
        if (name==='decoded') row.decodedFps=fps(row.decoded,ms)
      }
    }
    return row
  }
  return {draw,decode,rtp,snapshot}
}

export function lightMeter(progress) {
  const {add,windows}=segments()
  let presented=[],firstImage,reader,video,frame
  let lastSeq,lastMedia,lastCallback,ambiguous=false,partialGap=false
  const counts={callbacks:0,callbackGaps:0,mediaStalls:0,wrongSize:0,unreadable:0,repeats:0,regressions:0,
    transparent:0,noContrast:0,badHeader:0,badPhase:0,badMotion:0,impossible:0}
  const visual=flashes(!!progress,counts)
  // T9: o cabeçalho lido para o sincronismo identifica a imagem. Não
  // interpolar saltos e não usar o relógio do elemento como identidade.
  function observe(ms,patternSeq,sized) {
    if (ms-lastCallback>=250) {
      counts.callbackGaps++
      ambiguous=true
      if (lastSeq!=null) partialGap=true
    }
    lastCallback=ms
    if (!sized) counts.wrongSize++
    else if (patternSeq==null) counts.unreadable++
    else if (patternSeq<lastSeq) counts.regressions++
    else if (patternSeq===lastSeq) {
      counts.repeats++
      return
    } else {
      lastSeq=patternSeq
      presented.push({ms,patternSeq})
      progress.draw(ms,patternSeq)
      return
    }
    ambiguous=true
    if (lastSeq!=null) partialGap=true
  }
  function snapshot(now) {
    if (frame==null || !progress) return
    const row={elapsedMs:0,presented:0,...progress.snapshot(now),...counts}
    if (!counts.callbacks) return row
    row.callbackAgeMs=now-lastCallback
    // Sem callbacks, não atribuir ao vídeo uma pausa da própria sonda.
    if (partialGap || row.callbackAgeMs>=250) {
      delete row.presentedFps
      delete row.maxPauseMs
    }
    return row
  }
  function attach(api,pc,track,canvas,first,fail) {
    if (video) throw Error('troca de vídeo')
    video=api.document.createElement('video')
    video.muted=true
    video.playsInline=true
    video.width=960
    video.style.maxWidth='100%'
    canvas.replaceWith(video)
    canvas.width=progress?960:544
    canvas.height=progress?48:1
    const g=canvas.getContext('2d',{willReadFrequently:true})
    video.srcObject=new api.MediaStream([track])
    reader=createDeliveryReader(pc,video,api.document)
    track.onended=video.onerror=fail
    function show(_,meta) {
      try {
        const ms=performance.now()
        counts.callbacks++
        const sized=video.videoWidth===960 && video.videoHeight===540
        let seq
        if (progress) {
          if (sized) {
            g.clearRect(0,0,960,48)
            g.drawImage(video,0,0)
          }
          seq=visual.observe(sized?g.getImageData(0,0,960,48).data:null,ms)
        } else if (sized) {
          g.drawImage(video,0,16,544,1,0,0,544,1)
          seq=visual.observe(g.getImageData(0,0,544,1).data,ms)
        }
        if (progress) {
          if (!Number.isFinite(meta.mediaTime) || meta.mediaTime<=lastMedia) counts.mediaStalls++
          lastMedia=meta.mediaTime
          observe(ms,seq,sized)
        } else presented.push({ms,ptsUs:Math.round(meta.mediaTime*1e6)})
        if (sized && firstImage==null) {firstImage=ms;first()}
        frame=video.requestVideoFrameCallback(show)
      } catch {fail()}
    }
    frame=video.requestVideoFrameCallback(show)
    video.play().catch(fail)
  }
  function release() {
    reader?.stop()
    if (!video) return
    video.cancelVideoFrameCallback(frame)
    video.pause()
    video.srcObject=null
  }
  async function beforeSample(stats) {
    // As provas só atualizam o parcial, sem abrir uma janela nem consumir a barreira.
    if (reader && progress) progress.rtp(await reader.sample(true,stats))
  }
  async function sample({state,stateMs,visible,audio,index}) {
    const row=await reader.sample(!!progress),observedMs=performance.now()
    progress?.rtp(row)
    const {source,sourceWidth,sourceHeight,mainFormat,mainSps,peerGeneration,
      profile,mainCompatible,boundPt,incompatible,sps,format,generation}=state
    const stale=ambiguous || (progress && observedMs-lastCallback>=250) ||
      !row || !row.visible || !Number.isFinite(stateMs) || observedMs-stateMs>2000 ||
      state.localPair!==true || state.hardware!==true || state.lab!=null
    add({...row,via:'rtp',observedMs,visible,stale,audio,source,sourceWidth,sourceHeight,
      mainFormat,mainSps,peerGeneration,profile,mainCompatible,boundPt,incompatible,
      senderGeneration:generation,sps,format,presented,errors:0},index)
    presented=[]
    ambiguous=false
    return windows.length
  }
  function sync(markers,pulses,invalid,references) {
    const boundaries=[...windows.map(w=>w[0].observedMs),windows.at(-1)?.at(-1).observedMs]
    return syncResult({markers,pulses,references,drawings:visual.drawings(markers),invalid:invalid || windows.length!==3,
      start:boundaries[0],end:boundaries.at(-1),boundaries})
  }
  function result() {
    return {fhd:qualifyLightRun(windows,!!progress),diagnostics:progress?{...counts}:{callbacks:counts.callbacks}}
  }
  return {attach,release,sample,sync,result,snapshot,beforeSample,begin:visual.begin,get firstImage(){return firstImage}}
}
