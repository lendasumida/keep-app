import test from 'node:test'
import assert from 'node:assert/strict'
import { qualifyFhdRun, splitFhdWindows } from './keep-fhd-metrics.mjs'
import * as metrics from './keep-fhd-metrics.mjs'
import { observeReceiver } from './keep-receiver.mjs'

function runEvidence(profile='light') {
  const fps=profile==='light'?28.5:57
  return {version:'local',scenario:'limitedJoin',profile,maxGapMs:249.99,incomplete:false,
    reservedKbps:50000,relayKbps:8000,vpsKbps:15000,flashFrames:0,
    windows:Array.from({length:3},()=>({durationMs:60000,decodedFps:fps,
      presentedFps:fps,maxGapMs:249.99,incomplete:false}))}
}

test('veredito_recusa_media_enganosa',()=>{
  const light=runEvidence()
  Object.assign(light.windows[1],{decodedFps:29.56,presentedFps:29.56,maxGapMs:263})
  const stopped=metrics.continuityVerdict?.(light)
  assert.equal(stopped?.verdict,'reprovado')
  assert.equal(stopped.requirements.continuity,'reprovado')
  assert.equal(stopped.requirements.cadence,'aprovado')
  const silence=metrics.continuityVerdict({...runEvidence(),audio:{packetsReceived:9000}})
  assert.equal(silence.verdict,'inconclusivo')
  assert.equal(silence.requirements.sync,'inconclusivo')
  assert.equal(silence.requirements.audio,'inconclusivo')
  for (const profile of ['light','main']) {
    const over=metrics.continuityVerdict({...runEvidence(profile),reservedKbps:51000})
    assert.equal(over.verdict,'reprovado')
    assert.equal(over.requirements.budget,'reprovado')
  }
})

test('veredito por requisito distingue falha observada de janela incompleta',()=>{
  for (const profile of ['light','main']) {
    const evidence=runEvidence(profile)
    const result=()=>metrics.continuityVerdict?.(evidence)
    assert.equal(result()?.requirements.cadence,'aprovado')
    for (const key of ['decodedFps','presentedFps']) {
      const w=evidence.windows[2],fps=w[key]
      w[key]=fps-.001
      assert.equal(result().requirements.cadence,'reprovado')
      w[key]=null
      assert.equal(result().requirements.cadence,'inconclusivo')
      w[key]=fps
    }
    evidence.windows[2].durationMs=59999
    assert.equal(result().requirements.cadence,'inconclusivo')
    evidence.windows.pop()
    assert.equal(result().requirements.continuity,'inconclusivo')
    evidence.maxGapMs=250
    evidence.incomplete=true
    assert.equal(result().requirements.continuity,'reprovado')
    assert.equal(result().verdict,'reprovado')
  }
})

test('veredito inclui flash, reservas de rota e retorno contínuo em até 30 segundos',()=>{
  const result=change=>metrics.continuityVerdict?.({...runEvidence(),...change})
  assert.equal(result({})?.requirements.budget,'aprovado')
  for (const key of ['reservedKbps','relayKbps','vpsKbps']) {
    assert.equal(result({[key]:runEvidence()[key]+1}).requirements.budget,'reprovado')
    assert.equal(result({[key]:null}).requirements.budget,'inconclusivo')
  }
  assert.equal(result({flashFrames:1}).requirements.flash,'reprovado')
  assert.equal(result({flashFrames:null}).requirements.flash,'inconclusivo')
  const recovery=(resumeMs,sustainedMs,complete)=>
    result({recovery:{resumeMs,sustainedMs,complete}}).requirements.recovery
  assert.equal(recovery(30000,60000,true),'aprovado')
  assert.equal(recovery(30001,60000,true),'reprovado')
  assert.equal(recovery(172,1150,true),'reprovado')
  assert.equal(recovery(null,0,true),'reprovado')
  assert.equal(recovery(null,0,false),'inconclusivo')
  assert.equal(recovery(172,1150,false),'inconclusivo')
})

test('liberação exige evidência de recuperação para B mesmo quando o relatório a omite',()=>{
  const result=change=>metrics.continuityVerdict({...runEvidence('main'),...change}).requirements.recovery
  for (const scenario of ['release','auto','recovered']) {
    assert.equal(result({scenario,role:'A'}),undefined)
    assert.equal(result({scenario,role:'A',released:true,
      recovery:{resumeMs:null,sustainedMs:0,complete:true}}),undefined)
    assert.equal(result({scenario,role:'B'}),'inconclusivo')
    assert.equal(result({scenario}),'inconclusivo')
  }
  for (const scenario of ['limitedJoin','start']) {
    assert.equal(result({scenario,role:'B'}),undefined)
    assert.equal(result({scenario,role:'B',released:true}),'inconclusivo')
    assert.equal(result({scenario,role:'B',released:true,
      recovery:{complete:true,resumeMs:30000,sustainedMs:60000}}),'aprovado')
  }
})

test('retornos guardam falhas à parte e calculam p95 por posto superior',()=>{
  assert.deepEqual(metrics.trialSummary?.([3,null,5,1,7,2,6,9,4,80,8]),{
    count:10,failed:1,median:5.5,p95:80,max:80})
  assert.deepEqual(metrics.trialSummary([null,null]),{
    count:0,failed:2,median:null,p95:null,max:null})
  assert.deepEqual(metrics.trialSummary([2,3,1]),{count:3,failed:0,median:2,p95:3,max:3})
  assert.equal(metrics.trialSummary(Array.from({length:20},(_,i)=>20-i)).p95,19)
})

function playbackEvidence() {
  return {continuityPilot:'source',sampleRate:48000,boundaries:[0,2880000,5760000,8640000],
    spans:[[0,8640000]],complete:true,packetsLost:5,concealedSamples:4800}
}

test('somente a portadora gerada na origem comprova continuidade desde a captura',()=>{
  const confirmed=metrics.audioPlayout(playbackEvidence())
  assert.equal(confirmed.continuityPilot,'source')
  const result=(audio,diagnostics)=>metrics.continuityVerdict({...runEvidence(),audio,diagnostics}).requirements.audio
  const healthy={continuityPilot:'source',failure:null,output:'none',physicalOutputVerified:false,
    clockFailure:null,maxClockSkewMs:1,inputFrames:8640000}
  assert.equal(result(confirmed,healthy),'aprovado')
  for (const continuityPilot of [undefined,null,'post-capture','private-device',true]) {
    const measured=metrics.audioPlayout({...playbackEvidence(),continuityPilot})
    assert.equal(measured.verdict,'inconclusivo')
    assert.equal(measured.continuityPilot,null)
    assert.equal(result({...confirmed,continuityPilot}),'inconclusivo')
    assert.equal(result(confirmed,{...healthy,continuityPilot}),'inconclusivo')
  }
})

test('veredito de áudio confere amostras, duração, lacunas e limite inclusive ao reler JSON',()=>{
  const audio=metrics.audioPlayout(playbackEvidence())
  const result=change=>metrics.continuityVerdict({...runEvidence(),audio:{...audio,...change}}).requirements.audio
  for (const change of [
    {playedSamples:0},{playedSamples:8639999},{gapSamples:1},{gaps:2},{maxGapSamples:1},
    {sampleRate:undefined},{sampleRate:44100},{maxGapMs:.01},
    {windows:audio.windows.map(w=>({...w,gapSamples:1}))}
  ]) assert.equal(result(change),'inconclusivo',JSON.stringify(change))
  assert.equal(result({maxGapSamples:4800}),'reprovado')
  assert.equal(result({maxGapMs:100}),'reprovado')
})

test('áudio reproduzido separa perda, PLC e lacuna real atravessando a fronteira',()=>{
  const evidence=playbackEvidence()
  const continuous=metrics.audioPlayout?.(evidence)
  assert.equal(continuous?.verdict,'aprovado')
  assert.deepEqual([continuous.packetsLost,continuous.concealedSamples,continuous.gaps,
    continuous.maxGapMs],[5,4800,0,0])
  for (const [gap,expected] of [[4799,'aprovado'],[4800,'reprovado']]) {
    const spans=[[0,2876160],[2876160+gap,8640000]]
    const audio=metrics.audioPlayout({...evidence,spans})
    assert.equal(audio.verdict,expected)
    assert.equal(audio.playedSamples,8640000-gap)
    assert.equal(audio.maxGapSamples,gap)
    assert.equal(audio.gaps,1)
    assert.deepEqual(audio.windows.map(w=>w.gapSamples),[3840,gap-3840,0])
    assert.equal(metrics.continuityVerdict({...runEvidence(),audio}).requirements.audio,expected)
  }
})

test('áudio reproduzido inclui início e cauda, exclui aquecimento e não soma pausas separadas',()=>{
  const input={...playbackEvidence(),sampleRate:44100,boundaries:[10000,2656000,5302000,7948000],
    spans:[[0,500],[13300,1300000],[1300000,5300000],[5304409,7943590]]}
  const output=metrics.audioPlayout?.(input)
  assert.equal(output?.verdict,'reprovado')
  assert.deepEqual([output.gaps,output.gapSamples,output.maxGapSamples,output.maxGapMs],[3,12119,4410,100])
  input.spans.at(-1)[1]++
  assert.equal(metrics.audioPlayout(input).verdict,'aprovado')
})

test('o limite RMS incerto não enfraquece silêncio digital ou uma pausa inequívoca',()=>{
  for (const [gap,expected] of [[4352,'aprovado'],[4608,'inconclusivo'],[4736,'inconclusivo'],
    [4864,'inconclusivo'],[5120,'reprovado']]) {
    const start=2878720,end=start+gap
    const input={...playbackEvidence(),spans:[[0,start],[end,8640000]],weak:[[start,end,128]]}
    const measured=metrics.audioPlayout(input)
    assert.equal(measured.verdict,expected,String(gap))
    assert.equal(metrics.continuityVerdict({...runEvidence(),audio:measured}).requirements.audio,expected)
    const known=metrics.audioPlayout({...input,spans:[[0,start],[end,3100000],[3104800,8640000]]})
    assert.equal(known.verdict,'reprovado')
    assert.equal(metrics.continuityVerdict({...runEvidence(),audio:known}).requirements.audio,'reprovado')
  }
  for (const weak of [null,[[0,4000,0]],[[0,400,128],[10,100,128]]])
    assert.equal(metrics.audioPlayout({...playbackEvidence(),weak}).verdict,'inconclusivo')
})

test('sem prova das amostras reproduzidas, contadores de RTP não aprovam áudio',()=>{
  for (const change of [{sampleRate:null},{spans:null},{spans:[[0,1],[0,2]]},{spans:[[0,NaN]]},
    {complete:false},{boundaries:[0,2879999,5760000,8640000]},
    {packetsLost:null},{concealedSamples:null}]) {
    const audio=metrics.audioPlayout?.({...playbackEvidence(),...change})
    assert.equal(audio?.verdict,'inconclusivo')
  }
  const silent=metrics.audioPlayout({...playbackEvidence(),spans:[]})
  assert.equal(silent.verdict,'reprovado')
  assert.equal(silent.maxGapMs,180000)
})

// (anterior, atual]: uma leitura por segundo; a fronteira só conta uma vez.
function readings(via, counts = [3420,3420,3420]) {
  let decoded = 4000
  return Array.from({length:181}, (_,i) => {
    const total = counts[Math.floor((i-1)/60)] ?? 0
    const n = Math.floor(i*total/60) - Math.floor((i-1)*total/60)
    decoded += n
    const ms = 30_000 + i*1000
    const presented = Array.from({length:i ? 25 : 0}, (_,j) => {
      const at = ms-960+j*40
      const shown = decoded-n+Math.floor(j*n/25)
      return {ms:at, ptsUs:via === 'data' ? shown*16667 : at*1000}
    })
    const row = {via, ms, visible:true, generation:7, senderGeneration:4,
      source:'FhdPattern', sourceWidth:1920, sourceHeight:1080, mainFormat:[1920,1080,60],
      width:1920, height:1080, videoWidth:1920, videoHeight:1080, codec:'video/H264',
      presented, audio:{generation:2, statsMs:1.7e12+i*1000, packetsReceived:100+i*50,
        packetsLost:0, totalSamplesReceived:48000*(i+1), concealedSamples:0}, incompatible:0, errors:0}
    if (via === 'data') return {...row,
      decodedPtsUs:Array.from({length:n}, (_,k) => (decoded-n+k)*16667)}
    return {...row, profile:'Main', rtpPt:102, boundPt:102, mainCompatible:true,
      mainSps:[66,192,42], observedMs:ms,
      framesDecoded:decoded, freezeCount:0, totalFreezesDuration:0,
      packetsLost:0, framesDropped:0, bytesReceived:i*200000}
  })
}
const split = rows => [rows.slice(0,61),rows.slice(60,121),rows.slice(120)]
const run = (rows, fps=60) => qualifyFhdRun(split(rows), fps)

test('leve: qualificação exclusiva de 540p30 RTP, com áudio contínuo e SPS próprio',()=>{
  const rows=readings('rtp',[1800,1800,1800]).map(r=>({...r,profile:'Light',mainCompatible:false,
    width:960,height:540,videoWidth:960,videoHeight:540,sps:[66,192,31],format:[960,540,30]}))
  assert.equal(run(rows).status,'reprovada')
  assert.equal(typeof metrics.qualifyLightRun,'function')
  const result=()=>metrics.qualifyLightRun(split(rows))
  assert.equal(result().status,'aprovada')
  for (const change of [{profile:'Main'},{sps:[66,192,42]},{width:1920},{codec:'video/VP8'},
    {format:[960,540,60]},{audio:rows[79].audio}]) {
    const old=rows[80]
    rows[80]={...old,...change}
    assert.notEqual(result().status,'aprovada')
    rows[80]=old
  }
})

test('Android T9: validar sequência visual nas três janelas, sem aceitar PTS no lugar dela ou alterar a T8',()=>{
  const rows=readings('rtp',[1800,1800,1800]).map((r,i)=>({...r,profile:'Light',mainCompatible:false,
    width:960,height:540,videoWidth:960,videoHeight:540,sps:[66,192,31],format:[960,540,30],
    presented:Array.from({length:i?30:0},(_,j)=>({ms:r.ms-990+33*j,patternSeq:i*60+2*j}))}))
  const runLight=()=>metrics.qualifyLightRun(split(rows),true)
  assert.deepEqual(runLight().windows.map(w=>w.presentedFps),[30,30,30])
  assert.equal(runLight().status,'aprovada')
  assert.equal(metrics.qualifyLightRun(split(rows)).status,'inconclusiva')
  const p=rows[61].presented[0]
  p.patternSeq=3658
  assert.notEqual(runLight().status,'aprovada')
  p.patternSeq=3656
  assert.notEqual(runLight().status,'aprovada')
  delete p.patternSeq
  p.ptsUs=123
  assert.equal(runLight().status,'inconclusiva')
})

test('T9 principal: 57 decodificados e 55 desenhos sem pausa reprovam só no remoto',()=>{
  const rows=readings('data')
  for (const r of rows.slice(1)) r.presented=r.decodedPtsUs.slice(0,55).map((ptsUs,i)=>({ptsUs,ms:r.ms-990+i*18}))
  assert.equal(run(rows).status,'aprovada')
  const remote=qualifyFhdRun(split(rows),60,true)
  assert.equal(remote.status,'reprovada')
  assert.deepEqual(remote.windows.map(w=>w.presentedFps),[55,55,55])
})

test('T9 leve: 30 decodificados e 28 apresentações visuais não atingem o piso remoto',()=>{
  const rows=readings('rtp',[1800,1800,1800]).map((r,i)=>({...r,profile:'Light',mainCompatible:false,
    width:960,height:540,videoWidth:960,videoHeight:540,sps:[66,192,31],format:[960,540,30],
    presented:Array.from({length:i?28:0},(_,j)=>({ms:r.ms-990+35*j,patternSeq:i*60+2*j}))}))
  assert.equal(metrics.qualifyLightRun(split(rows),true).status,'reprovada')
})

test('pausa medida no primeiro minuto reprova sem perder os dois seguintes',()=>{
  const rows=readings('data')
  rows[25].presented=[]
  const result=run(rows)
  assert.equal(result.status,'reprovada')
  assert(result.windows[0].maxPauseMs>=250)
  assert.equal(result.windows.length,3)
})

for (const via of ['data','rtp']) test(`T9 ${via}: áudio parado não apaga os três resumos medidos`,()=>{
  const rows=readings(via)
  rows[25].audio.packetsReceived=rows[24].audio.packetsReceived
  const result=run(rows)
  assert.equal(result.status,'reprovada')
  assert.equal(result.reason,'áudio sem progresso')
  assert.deepEqual(result.windows.map(w=>w.audioPackets),[3000,3000,3000])
  assert.deepEqual(result.windows.map(w=>w.maxAudioGapMs),[1000,0,0])
  delete rows[140].audio.totalSamplesReceived
  assert.equal(run(rows).status,'inconclusiva')
})

test('rtp: um pacote Opus por segundo não sustenta as três janelas',()=>{
  const rows=readings('rtp')
  rows.forEach(({audio},i)=>audio.packetsReceived=100+i)
  const result=run(rows)
  assert.equal(result.status,'reprovada')
  assert.equal(result.reason,'interrupção de áudio')
  assert.deepEqual(result.windows.map(w=>w.audioPackets),[60,60,60])
})

test('rtp: PLC de 80 + 20 ms na fronteira e divergência entre bases',()=>{
  const rows=readings('rtp')
  rows.forEach(({audio},i)=>audio.concealedSamples=i<60?0:i===60?3840:4800)
  const result=run(rows)
  assert.equal(result.status,'reprovada')
  assert.deepEqual(result.windows.map(w=>w.maxAudioGapMs),[80,100,0])
  const windows=split(rows)
  windows[1][0]={...rows[60],audio:{...rows[60].audio,concealedSamples:3800}}
  assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
})

for (const via of ['rtp','data']) {
  test(`${via}: sem relógio, perdas ou contadores de amostras, áudio inconclusivo`,()=>{
    for (const key of ['statsMs','packetsLost','totalSamplesReceived','concealedSamples']) {
      const rows=readings(via)
      for (const {audio} of rows) delete audio[key]
      assert.equal(run(rows).status,'inconclusiva',key)
    }
  })
  test(`${via}: pacotes nominais sem amostras úteis não comprovam continuidade`,()=>{
    for (const plc of [true,false]) {
      const rows=readings(via)
      for (const {audio} of rows) {
        if (plc) audio.concealedSamples=audio.totalSamplesReceived
        else audio.totalSamplesReceived=0
      }
      assert.equal(run(rows).status,'reprovada')
    }
  })
}

test('dados: avanço residual não encobre falta de 400 ms com retomada ou perdas contínuas',()=>{
  for (const loss of [i=>i>=22?20:0,i=>i*4]) {
    const rows=readings('data')
    rows.forEach((row,i)=>row.audio.packetsReceived-=loss(i))
    assert.equal(run(rows).status,'reprovada')
  }
})

function audioDeficits(kind,events) {
  const rows=readings('data')
  let blocks=0
  rows.forEach(({audio},i)=>{
    blocks+=events[i]??0
    if (kind==='packets' || kind==='loss+PLC') audio.packetsReceived-=blocks
    if (kind!=='packets') Object.assign(audio,{
      statsMs:1.7e12+i*1000,
      packetsLost:kind.startsWith('loss')?blocks:0,
      totalSamplesReceived:48000*(i+1)-(kind==='samples'?960*blocks:0),
      concealedSamples:kind.endsWith('PLC')?960*blocks:0
    })
  })
  return rows
}

for (const boundary of [60,120]) {
  for (const kind of ['loss+PLC','samples','packets','loss','PLC']) {
    test(`áudio na fronteira ${boundary}: 80 + 80 ms de ${kind}`,()=>{
      const rows=audioDeficits(kind,{[boundary]:4,[boundary+1]:4})
      const result=run(rows)
      assert.equal(result.status,'reprovada')
      assert.equal(result.reason,'interrupção de áudio')
      assert.deepEqual(result.windows.map(w=>w.maxAudioGapMs),
        boundary===60?[80,160,0]:[0,80,160])
      if (kind==='loss+PLC') {
        assert.equal(result.windows[boundary/60].audioPacketsLost,4)
        assert.equal(result.windows[boundary/60].concealedSamples,3840)
      }
    })
  }
}

test('áudio na fronteira: limiar inclusivo e três déficits contíguos',()=>{
  for (const events of [{60:4,61:1},{119:2,120:2,121:1}]) {
    const result=run(audioDeficits('packets',events))
    assert.equal(result.status,'reprovada')
    assert.equal(Math.max(...result.windows.map(w=>w.maxAudioGapMs)),100)
  }
})

test('áudio na fronteira: leitura saudável separa os eventos, inclusive no mesmo minuto',()=>{
  for (const kind of ['loss+PLC','samples','packets']) {
    const result=run(audioDeficits(kind,{12:4,14:4,60:4,62:4,119:4,121:4}))
    assert.equal(result.status,'aprovada',kind)
    assert.deepEqual(result.windows.map(w=>w.maxAudioGapMs),[80,80,80])
  }
})

test('áudio na fronteira: excluir déficit acumulado até a base do aquecimento',()=>{
  const rows=audioDeficits('loss+PLC',{0:4,1:4})
  rows.unshift({...rows[0],ms:29000,audio:{...rows[0].audio,statsMs:1.7e12-1000,
    packetsReceived:50,totalSamplesReceived:0,packetsLost:0,concealedSamples:0}})
  const result=qualifyFhdRun(splitFhdWindows(rows,0),60)
  assert.equal(result.status,'aprovada')
  assert.deepEqual(result.windows.map(w=>w.maxAudioGapMs),[80,0,0])
})

test('dados: relógio do áudio, ocultação por PLC, lacuna de amostras e captura incompleta',()=>{
  const baseline=readings('data')
  baseline.forEach(({audio},i)=>Object.assign(audio,{statsMs:1.7e12+i*1000,
    packetsLost:0,totalSamplesReceived:48000*i,concealedSamples:0}))
  assert.equal(run(baseline).status,'aprovada')
  for (const [key,value,status] of [
    ['concealedSamples',19200,'reprovada'],['totalSamplesReceived',-19200,'reprovada'],
    ['packetsLost',20,'reprovada'],['statsMs',-1000,'inconclusiva']
  ]) {
    const rows=structuredClone(baseline)
    for(const row of rows.slice(40)) row.audio[key]+=value
    assert.equal(run(rows).status,status,key)
  }
  baseline[40].audio.concealedSamples=null
  assert.equal(run(baseline).status,'inconclusiva')
})

test('aquecimento de 30 s e fechamento sem interpolar nem perder a fronteira', () => {
  const rows = readings('data',[3600,3600,3600])
  rows.unshift({...rows[0], ms:29999})
  for (const [i,r] of rows.slice(1).entries()) {
    r.ms += i
    for (const p of r.presented) p.ms += i
  }
  const windows = splitFhdWindows(rows,0)
  assert.deepEqual(windows.map(w => [w[0].ms,w.at(-1).ms]),
    [[30000,90060],[90060,150120],[150120,210180]])
  assert.equal(qualifyFhdRun(windows,60).status,'aprovada')
  assert.equal(qualifyFhdRun(splitFhdWindows(rows,1),60).status,'inconclusiva')
})

test('observador RTP entrega PTS de apresentação, tempo local, áudio e ocultação entre leituras', async () => {
  let callback, sample, n = 0
  const video = {requestVideoFrameCallback(fn) {callback=fn; return 1}, cancelVideoFrameCallback() {}}
  const pc = {async getStats() {
    return new Map([['v',{type:'inbound-rtp', kind:'video', id:'v', timestamp:++n*1000}],
      ['a',{type:'inbound-rtp', kind:'audio', id:'a', timestamp:n*1000+2, packetsReceived:n*50,
        codecId:'opus',ssrc:n<4?1:2,totalSamplesReceived:n*48000,concealedSamples:20,packetsLost:1}],
      ['opus',{type:'codec',mimeType:'audio/opus',clockRate:n===3?8000:48000}]])
  }}
  const page = Object.assign(new EventTarget(),{hidden:false})
  const observer = observeReceiver(pc,video,()=>'Main',()=>{},page,r=>{ sample=r },{fhd:true})
  try {
    await observer.sample()
    const now = performance.now()
    callback(now,{mediaTime:.123, presentedFrames:2, expectedDisplayTime:now+5})
    await observer.sample()
    assert.deepEqual(sample.presented,[{ms:now,ptsUs:123000}])
    assert.equal(sample.ms,2000)
    assert.ok(sample.observedMs >= now)
    assert.equal(sample.audio.packetsReceived,100)
    assert.equal(sample.audio.statsMs,2002)
    assert.equal(sample.audio.totalSamplesReceived,96000)
    assert.equal(sample.audio.concealedSamples,20)
    assert.equal(sample.audio.packetsLost,1)
    const generation=sample.audio.generation
    await observer.sample()
    assert.ok(!Number.isFinite(sample.audio?.statsMs))
    await observer.sample()
    assert.notEqual(sample.audio.generation,generation)
    page.dispatchEvent(new Event('visibilitychange'))
    await observer.sample()
    assert.equal(sample.visible,false)
    await observer.sample()
    assert.deepEqual(sample.presented,[])
    assert.equal(sample.visible,true)
  } finally {
    observer.stop()
  }
})

test('rtp: captura das estatísticas e apresentação têm origens e durações independentes', () => {
  const rows = readings('rtp')
  for (const r of rows) r.ms += 1_700_000_000_000
  rows[0].ms -= 100
  const windows = splitFhdWindows(rows,0)
  const result = qualifyFhdRun(windows,60)
  assert.equal(result.status,'reprovada')
  const first = result.windows[0]
  assert.equal(first.durationMs,60100)
  assert.equal(first.decodedFps,3420000/60100)
  assert.equal(first.observedDurationMs,60000)
  assert.equal(first.presentedFps,25)
  assert.equal(first.maxPauseMs,40)
  assert.equal(splitFhdWindows(rows,1).length,2)
  rows[0].ms += 100
  assert.equal(run(rows).status,'aprovada')
})

test('rtp: base sem timestamp fica na janela inválida e não impede o fechamento local', () => {
  const rows = readings('rtp')
  for (const r of rows) r.ms += 1_700_000_000_000
  delete rows[0].ms
  assert.equal(splitFhdWindows(rows.slice(0,60),0).length,0)
  const windows = splitFhdWindows(rows,0)
  assert.equal(windows.length,3)
  assert.equal(windows[0][0],rows[0])
  assert.equal(windows[0][0].ms,undefined)
  assert.equal(windows[0].at(-1),rows[60])
  assert.equal(windows[1][0],rows[60])
  assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
})

test('rtp: exige observações locais contínuas e 60 s completos em cada relógio', () => {
  for (const patch of [{observedMs:null},{observedMs:41000.1}]) {
    const rows = readings('rtp')
    Object.assign(rows[10],patch)
    assert.equal(run(rows).status,'inconclusiva')
  }
  const rows = readings('rtp')
  rows[0].observedMs += 10
  assert.equal(run(rows).status,'inconclusiva')
  assert.equal(splitFhdWindows(rows,0)[0].at(-1),rows[61])
  rows[0].observedMs -= 10
  rows[0].ms += 10
  assert.equal(splitFhdWindows(rows,0)[0].at(-1),rows[61])
})

test('data: dimensão do Main é independente da fonte, da saída e do desenho', () => {
  const rows = readings('data')
  rows[72].mainFormat = [1920,1078,60]
  assert.equal(run(rows).status,'reprovada')
  rows[72].mainFormat = null
  assert.equal(run(rows).status,'inconclusiva')
  rows[72].mainFormat = [1920,1080]
  assert.equal(run(rows).status,'inconclusiva')
  rows[72].mainFormat = [1920,1080,60]
  assert.deepEqual(run(rows).windows[1].mainFormat,[1920,1080,60])
})

test('rtp: contador ausente ou reiniciado em janela posterior prevalece sobre erro de fluxo', () => {
  for (const key of ['framesDecoded','bytesReceived','packetsLost','framesDropped',
    'freezeCount','totalFreezesDuration']) {
    const rows = readings('rtp')
    rows[5].errors = 1
    rows[80][key] = null
    assert.equal(run(rows).status,'inconclusiva',key)
    rows[80][key] = rows[81][key]+1
    assert.equal(run(rows).status,'inconclusiva',key)
  }
})

test('pré-validação inclui o contador de áudio e entradas ausentes em vetores de metadados', () => {
  for (const via of ['rtp','data']) {
    const rows = readings(via)
    rows[5].errors = 1
    rows[80].audio.packetsReceived = 0
    assert.equal(run(rows).status,'inconclusiva')
    rows[80].audio.packetsReceived = 4100
    delete rows[80].mainFormat[2]
    assert.equal(run(rows).status,'inconclusiva')
    rows[80].mainFormat[2] = 60
    if (via === 'rtp') delete rows[80].mainSps[0]
    else delete rows[80].decodedPtsUs[3]
    assert.equal(run(rows).status,'inconclusiva')
  }
})

test('data: uma cópia da fronteira deve conservar todos os PTS e instantes de apresentação', () => {
  for (const change of [
    r => r.decodedPtsUs[3]++,
    r => r.decodedPtsUs.pop(),
    r => r.presented[4].ptsUs++,
    r => r.presented[3].ms++,
  ]) {
    const windows = split(readings('data'))
    const base = windows[1][0] = structuredClone(windows[1][0])
    assert.equal(qualifyFhdRun(windows,60).status,'aprovada')
    change(base)
    assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
  }
})

for (const via of ['rtp','data']) {
  test(`${via}: 3 × 3420 decodificados; apresentação distinta a 25 FPS`, () => {
    const result = run(readings(via))
    assert.equal(result.status,'aprovada',result.reason)
    assert.deepEqual(result.windows?.map(w => [w.durationMs,w.decoded,w.decodedFps,w.presentedFps]),
      Array(3).fill([60000,3420,57,25]))
    if (via === 'data') assert.doesNotMatch(JSON.stringify(result), /rtpPt|packetsLost|framesDecoded/)
  })
  test(`${via}: média não cobre janela de 3419 nem arredondamento`, () => {
    assert.equal(run(readings(via,[3600,3419,3600])).status,'reprovada')
    const rows = readings(via)
    rows.at(-1).ms += .01
    assert.equal(run(rows).status,'reprovada')
    assert.equal(run(readings(via,[1710,1710,1710]),30).status,'parcial')
  })
  test(`${via}: detalhe nativo, formato apresentado, geração, erros, áudio e pausa`, () => {
    for (const patch of [
      {source:'TestPattern',sourceWidth:1280,sourceHeight:720}, {sourceHeight:1078},
      {height:1078}, {videoHeight:1078}, {generation:8}, {senderGeneration:5},
      {incompatible:1}, {errors:1}, {codec:'video/VP9'},
      {audio:{...readings(via)[10].audio,packetsReceived:550}}, {presented:[]},
    ]) {
      const rows = readings(via)
      Object.assign(rows[10],patch)
      assert.equal(run(rows).status,'reprovada',JSON.stringify(patch))
    }
    const rows = readings(via)
    rows[60].presented.splice(-4)
    rows[61].presented.splice(0,2)
    rows[61].presented[0].ms -= 30 // 250 ms atravessando a fronteira
    assert.equal(run(rows).status,'reprovada')
    rows[61].presented[0].ms -= .01
    assert.equal(run(rows).status,'aprovada')
    rows[61].presented[0].ptsUs = rows[60].presented.at(-1).ptsUs
    assert.equal(run(rows).status,'reprovada')
  })
  test(`${via}: sem evidência contínua, resultado inconclusivo`, () => {
    for (const patch of [{visible:false}, {ms:29000+10000+2000.1}, {audio:null}, {source:null},
      {errors:null}, {width:undefined}, {presented:null}, {incompatible:undefined},
      via === 'rtp' ? {framesDecoded:null} : {decodedPtsUs:null}]) {
      const rows = readings(via)
      Object.assign(rows[10],patch)
      assert.equal(run(rows).status,'inconclusiva',JSON.stringify(patch))
    }
    const windows = split(readings(via))
    assert.equal(qualifyFhdRun(windows.slice(0,2),60).status,'inconclusiva')
    windows[1] = windows[1].map(r => ({...r, ms:r.ms+1}))
    assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
  })
}

test('data: PTS de saída repetido entre janelas mesmo com sobra e RTP leve rápido', () => {
  const rows = readings('data',[3600,3600,3600])
  rows[61].decodedPtsUs[0] = rows[60].decodedPtsUs.at(-1)
  rows.forEach((r,i) => { r.framesDecoded = 60*i })
  assert.equal(run(rows).status,'reprovada')
})

test('data: desenho só conta se o PTS saiu do decoder; a base não pode ser recontada', () => {
  const rows = readings('data')
  rows[0].decodedPtsUs = [rows[1].decodedPtsUs[0]]
  assert.equal(run(rows).status,'reprovada')
  rows[0].decodedPtsUs = []
  rows[72].presented[3].ptsUs++
  assert.equal(run(rows).status,'reprovada')
})

test('rtp: não aceita mudança de contadores na fronteira', () => {
  const windows = split(readings('rtp'))
  windows[1][0] = {...windows[1][0], bytesReceived:0}
  assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
})

test('rtp: exige SPS ativo e dimensões do encoder', () => {
  const rows = readings('rtp')
  rows[35].mainSps = null
  assert.equal(run(rows).status,'inconclusiva')
  rows[35].mainSps = [66,192,42]
  rows[35].mainFormat = [1920,1078,60]
  assert.equal(run(rows).status,'reprovada')
})

test('rtp: veto de SPS, PT, congelamento ou contador reiniciado', () => {
  for (const patch of [{mainCompatible:false},{boundPt:99},{freezeCount:1},{totalFreezesDuration:.1}]) {
    const rows = readings('rtp')
    for (const r of rows.slice(80)) Object.assign(r,patch)
    assert.equal(run(rows).status,'reprovada')
  }
  const rows = readings('rtp')
  rows[1].framesDecoded = 1
  assert.equal(run(rows).status,'inconclusiva')
})

test('janela ausente ou leitura perdida não vira erro de fluxo', () => {
  const rows = readings('rtp')
  rows[5].errors = 1
  rows.splice(80,2)
  assert.equal(run(rows).status,'inconclusiva')
  const windows = split(readings('data'))
  delete windows[1]
  assert.equal(qualifyFhdRun(windows,60).status,'inconclusiva')
})

test('callbacks ausentes limitam a observação sem anular uma falha independente',()=>{
  const evidence=runEvidence()
  const row=evidence.windows[1]
  Object.assign(row,{decodedFps:30,presentedFps:null,distinctFps:null,transportFps:28,
    transportMaxGapMs:180,distinctMaxGapMs:null,nativeMissed:120,incomplete:true})
  const result=()=>metrics.continuityVerdict(evidence).requirements
  assert.equal(result().cadence,'inconclusivo')
  row.nativeMissed=30 // No melhor caso, 1.710 quadros em 60 s.
  assert.equal(result().cadence,'inconclusivo')
  row.nativeMissed=29
  assert.equal(result().cadence,'reprovado')
  row.nativeMissed=120
  row.decodedFps=28.499
  assert.equal(result().cadence,'reprovado')
  row.decodedFps=30
  row.transportMaxGapMs=250
  assert.equal(result().continuity,'reprovado')
  assert.equal(result().cadence,'inconclusivo')
})

test('um minuto sem observação completa não aprova cadência mesmo com limite superior alto',()=>{
  const evidence=runEvidence()
  Object.assign(evidence.windows[1],{decodedFps:30,presentedFps:28,nativeMissed:30})
  assert.equal(metrics.continuityVerdict(evidence).requirements.cadence,'inconclusivo')
  evidence.windows[1].nativeMissed=29
  assert.equal(metrics.continuityVerdict(evidence).requirements.cadence,'reprovado')
})

test('A perde a continuidade ao sair do primeiro Full HD mesmo antes do minuto estável',()=>{
  const status=(change)=>metrics.continuityVerdict({...runEvidence('main'),role:'A',
    scenario:'start',fallbackCount:0,hiddenMainCount:0,...change}).requirements
  assert.equal(status({fallbackCount:1}).continuity,'reprovado')
  assert.equal(status({hiddenMainCount:1}).continuity,'reprovado')
  assert.equal(status({fallbackCount:null}).continuity,'inconclusivo')
  assert.equal(status({}).continuity,'aprovado')
  assert.equal(status({role:'B',fallbackCount:1}).continuity,'aprovado')
})
