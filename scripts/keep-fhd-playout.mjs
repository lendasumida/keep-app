// Calibração e espera restritas à bancada T7.
function bufferMs(a,b) {
  if (![a?.jitterBufferDelay,b?.jitterBufferDelay,a?.jitterBufferEmittedCount,
        b?.jitterBufferEmittedCount].every(x=>Number.isFinite(x) && x>=0)) return null
  const count=b.jitterBufferEmittedCount-a.jitterBufferEmittedCount
  const seconds=b.jitterBufferDelay-a.jitterBufferDelay
  return count>0 && seconds>=0?1000*seconds/count:null
}

function healthy(a,b) {
  return a && b && a.generation===b.generation && b.statsMs>a.statsMs &&
    b.statsMs-a.statsMs<=1500 && b.packetsReceived>a.packetsReceived &&
    b.totalSamplesReceived>a.totalSamplesReceived &&
    Number.isSafeInteger(b.packetsLost) && b.packetsLost===a.packetsLost &&
    Number.isSafeInteger(b.concealedSamples) && b.concealedSamples===a.concealedSamples
}

// O navegador controla o áudio. Medir três trechos do aquecimento e ajustar
// apenas a imagem pelo último, antes do período de qualificação.
export function calibration() {
  const report={delayMs:0,target:'default',reason:'warming'}
  let first,previous,generation,clean=true,done=false,from=0
  function sample({elapsed,offsets,audio,clockValid=true}) {
    // Congelar o ajuste não autoriza transferi-lo para outra fonte de áudio.
    generation??=audio?.generation
    if (generation!=null && audio && generation!==audio.generation) {
      done=true
      report.delayMs=0
      report.reason='generation'
      return
    }
    if (done) return
    if (!clockValid) {
      done=true
      report.reason='clock'
      return
    }
    if (elapsed>29000) {
      done=true
      report.reason='too-late'
      return
    }
    if (!audio || (previous && !healthy(previous,audio))) clean=false
    previous=audio
    first??=audio
    const stage=!report.baseline?'baseline':!report.middle?'middle':'final'
    if (elapsed<({baseline:10000,middle:21000,final:28000})[stage]) return
    const references={}
    const values=offsets(from,elapsed,references)
    // Preservar o início do trecho e o histórico de saúde até a decisão.
    if (stage==='final' && clean && elapsed<29000 && values.length<5 &&
        (!references.reason || ['insufficient','stale'].includes(references.reason))) {
      report.retryReason??=references.reason??'insufficient'
      return
    }
    const stable=values.length===5 && values.every(v=>Number.isFinite(v) && Math.abs(v)<400) &&
      Math.max(...values)-Math.min(...values)<=30
    const medianMs=stable?[...values].sort((a,b)=>a-b)[2]:null
    // A tolerância de 1,5 s vale entre leituras adjacentes, não no trecho inteiro.
    const ok=clean && audio.statsMs-first.statsMs>=4500
    const wait=bufferMs(first,audio)
    report[stage]={medianMs,bufferMs:wait,clean:ok,pairs:values.length,references}
    first=audio
    clean=true
    from=elapsed
    if (stage!=='final') return
    done=true
    if (!ok) report.reason='audio'
    else if (values.length!==5) report.reason='references'
    else if (!stable) report.reason='unstable'
    else if (medianMs<=50) report.reason=medianMs< -50?'audio-ahead':'aligned'
    else {
      report.delayMs=Math.min(150,Math.round(medianMs-30))
      report.reason='compensated'
    }
  }
  return {sample,report}
}

// Apenas AUs comprimidas e completas. Um único despertador para a cabeça;
// o decoder continua responsável pela confirmação após o desenho.
export function playout(player,fail,lastDraw) {
  const pending=[]
  const report={peakFrames:0,peakBytes:0,maxWaitMs:0,discarded:0,failure:null}
  let timer,last,bytes=0,waiting=false,advancedAfter
  function reset() {
    clearTimeout(timer)
    timer=last=undefined
    waiting=false
    advancedAfter=undefined
    report.discarded+=pending.length
    pending.length=bytes=0
  }
  function refuse(reason) {
    reset()
    report.failure=reason
    fail(reason)
  }
  function drain() {
    timer=undefined
    while (pending.length) {
      const {frame,at,due}=pending[0]
      const now=performance.now()
      if (now-at>200) return refuse(waiting?'decoder':'age')
      if (now<due) {
        timer=setTimeout(drain,Math.ceil(due-now))
        return
      }
      // T9: a espera por vaga usa a própria fila comprimida e o prazo
      // original da remontagem, sem adiar o limite a cada notificação.
      if (player.blocked) {
        waiting=true
        if (now-at>=200) return refuse('decoder')
        timer=setTimeout(drain,Math.ceil(200-(now-at)))
        return
      }
      waiting=false
      pending.shift()
      bytes-=frame.bytes.byteLength
      report.maxWaitMs=Math.max(report.maxWaitMs,now-at)
      player.onFrame(frame)
    }
  }
  function resume() {
    if (!waiting || player.blocked) return
    clearTimeout(timer)
    drain()
  }
  function push(frame,delayMs) {
    if (report.failure) return
    const at=performance.now()
    if (pending.length && at-pending[0].at>200) return refuse(waiting?'decoder':'age')
    if (last!==undefined && frame.seq!==last+1) {
      reset()
      player.onGap(frame.epoch,false)
    }
    if (last===undefined && !frame.key) return
    last=frame.seq
    if (pending.length>=12) return refuse('frames')
    bytes+=frame.bytes.byteLength
    if (bytes>8*1024*1024) return refuse('bytes')
    // Só o primeiro IDR da recuperação remota pode gastar menos da espera
    // calibrada. Reservar 50 ms para decodificar e desenhar antes dos 250 ms.
    // O próximo quadro segue o próprio prazo e o relógio A/V não é ajustado.
    let due=at+delayMs
    // Uma perda anterior à admissão no canal não deixa salto na sequência.
    const drawn=frame.key && !pending.length ? lastDraw?.() : undefined
    if (Number.isFinite(drawn) && drawn!==advancedAfter && due>drawn+200) {
      due=Math.max(at,drawn+200)
      advancedAfter=drawn
    }
    pending.push({frame,at,due})
    report.peakFrames=Math.max(report.peakFrames,pending.length)
    report.peakBytes=Math.max(report.peakBytes,bytes)
    if (timer===undefined) drain()
  }
  return {push,reset,report,resume}
}
