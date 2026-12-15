import test from 'node:test'
import assert from 'node:assert/strict'
import {trickle} from './keep-fhd-sync.mjs'

test('T9 parcial: série limitada por papel sobrevive à interrupção sem virar relatório',async()=>{
  const {partialSeries,verdict}=await import('./keep-fhd-remote-run.mjs')
  const series=partialSeries()
  series.add({role:'light',elapsedMs:500,presentedFps:29})
  series.add({role:'viewer',elapsedMs:500,presentedFps:51})
  series.add({role:'other',elapsedMs:1000,presentedFps:60})
  for(let i=2;i<=600;i++) series.add({role:'viewer',elapsedMs:i*500,presentedFps:53})
  const rows=series.rows
  assert.deepEqual(Object.keys(rows).sort(),['light','viewer'])
  assert.equal(rows.light[0].presentedFps,29)
  assert.equal(rows.viewer.at(-1).elapsedMs,300000)
  assert(rows.viewer.length<=550)
  assert.equal(verdict([rows.viewer.at(-1),rows.light[0]],true),'inconclusiva')
})

const signal=(ip,port)=>({candidate:`candidate:1 1 udp 500 ${ip} ${port} typ srflx raddr 0.0.0.0 rport 0`})
async function remote() {
  const log=[],ice=trickle(x=>log.push(x),()=>log.push('applied'),undefined,true,true)
  ice.remote(signal('8.8.8.8',51111))
  ice.local(signal('1.1.1.1',52222))
  ice.answer({type:'answer',sdp:'v=0'})
  await ice.confirm()
  const stats=new Map([
    ['t',{id:'t',type:'transport',dtlsState:'connected',selectedCandidatePairId:'p',timestamp:100}],
    ['p',{id:'p',type:'candidate-pair',transportId:'t',state:'succeeded',nominated:true,
      localCandidateId:'l',remoteCandidateId:'r'}],
    ['l',{id:'l',type:'local-candidate',transportId:'t',protocol:'udp',candidateType:'host',port:53333}],
    ['r',{id:'r',type:'remote-candidate',transportId:'t',protocol:'udp',candidateType:'srflx',
      address:'8.8.8.8',port:51111}]
  ])
  const pc={connectionState:'connected',iceConnectionState:'connected',getStats:async()=>stats}
  return {ice,stats,log,pc,check:round=>ice.check(pc,{round,peerGeneration:1})}
}

async function initialPair() {
  const f=await remote()
  const t=f.stats.get('t'),p=f.stats.get('p')
  t.selectedCandidatePairChanges=1
  Object.assign(p,{state:'in-progress',requestsSent:2,responsesReceived:1,consentRequestsSent:0})
  const pending=structuredClone(f.stats)
  t.timestamp+=110
  Object.assign(p,{state:'succeeded',responsesReceived:2})
  let reads=0
  f.pc.getStats=async()=>++reads===1?pending:f.stats
  return {...f,pending,reads:()=>reads,proofs:()=>f.log.filter(m=>m.type==='proof')}
}

test('T9 primeira prova: aguarda 110 ms sem vincular nem enviar prova e confirma no mesmo desafio',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const f=await initialPair()
  const checking=f.check(1)
  const ok=checking.then(()=>true,()=>false)
  await new Promise(resolve=>setImmediate(resolve))
  t.mock.timers.tick(109)
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(f.reads(),1)
  assert(!f.ice.proved)
  assert.deepEqual(f.proofs(),[])
  t.mock.timers.tick(1)
  assert.equal(await ok,true)
  assert.equal(f.reads(),2)
  assert(f.ice.proved)
  assert.deepEqual(f.proofs(),[{type:'proof',round:1,peerGeneration:1,hostPort:51111,receiverPort:52222}])
  assert.doesNotMatch(JSON.stringify(f.ice.diagnostics),/8\.8\.8|1\.1\.1|51111|52222|53333/)
  f.stats.get('t').timestamp++
  await f.check(2)
  assert.equal(f.proofs().length,2)
})

test('T9 primeira prova: não aguarda se a leitura inicial tem outra falha ou evidência insuficiente',async()=>{
  for(const [id,patch] of [['p',{nominated:false}],['p',{responsesReceived:null}],['p',{requestsSent:0}],
    ['p',{state:'failed'}],['t',{timestamp:undefined}],['t',{selectedCandidatePairChanges:undefined}],
    ['l',{candidateType:'relay'}],['r',{address:'1.1.1.1'}],['r',{port:51112}],['r',{relayProtocol:'udp'}]]) {
    const f=await initialPair()
    Object.assign(f.pending.get(id),patch)
    await assert.rejects(f.check(1))
    assert.equal(f.reads(),1)
    assert(!f.ice.proved)
    assert.deepEqual(f.proofs(),[])
  }
})

test('T9 primeira prova: segunda leitura exige resposta nova, mesma rota e sucesso sem terceira tentativa',async()=>{
  for(const [id,patch] of [['p',{state:'in-progress'}],['p',{responsesReceived:1}],
    ['p',{requestsSent:1}],['p',{consentRequestsSent:null}],['t',{timestamp:100}],
    ['t',{selectedCandidatePairChanges:2}],['r',{candidateType:'prflx'}],['l',{port:53334}],
    ['r',{candidateType:'relay'}],['p',{nominated:false}]]) {
    const f=await initialPair()
    Object.assign(f.stats.get(id),patch)
    await assert.rejects(f.check(1))
    assert.equal(f.reads(),2)
    assert.deepEqual(f.proofs(),[])
    assert(!f.ice.proved)
  }
})

test('T9 primeira prova: recusa falta de prazo, leitura tardia ou encerramento durante a espera',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  for (const mode of ['short','late','closed','stuck']) {
    const f=await initialPair(),get=f.pc.getStats
    f.pc.getStats=async()=>{
      const row=await get()
      if (mode==='short') now+=1390
      if (mode==='late' && f.reads()===2) now+=220
      if (mode==='stuck' && f.reads()===2) return new Promise(()=>{})
      return row
    }
    const rejected=assert.rejects(f.check(1))
    await new Promise(resolve=>setImmediate(resolve))
    if (mode==='closed') f.ice.close()
    await rejected
    assert.equal(f.reads(),['short','closed'].includes(mode)?1:2)
    if (mode==='short' || mode==='late') assert.equal(f.ice.diagnostics.reason,'expired.recheck')
    assert(!f.ice.proved)
    assert.deepEqual(f.proofs(),[])
  }
})

test('remota: distingue prazo de renovação, leitura lenta, geração e transporte sem prolongar a prova',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  for (const reason of ['expired.sample','expired.check','expired.stats','expired.consume',
    'expired.generation','expired.transport']) {
    const f=await remote()
    await f.check(1)
    now+=1499
    await f.ice.sample(f.pc)
    if (reason==='expired.stats') f.pc.getStats=async()=>{now++;return f.stats}
    if (reason==='expired.transport') f.pc.iceConnectionState='checking'
    if (reason==='expired.sample' || reason==='expired.check') now++
    const generation=reason==='expired.generation'?2:1
    await assert.rejects(reason==='expired.check'?f.check(2):
      f.ice.sample(f.pc,generation,()=>{if (reason==='expired.consume') now++}))
    assert.equal(f.ice.diagnostics.reason,reason)
    assert(!f.ice.proved)
    assert.equal(f.log.filter(x=>x.type==='proof').length,1)
  }
})

test('remota: encerramento verifica o par novamente e recusa prova antiga ou rota trocada',async()=>{
  for(const change of [s=>s.get('r').port++,s=>s.get('t').timestamp--,s=>s.get('p').state='failed']) {
    const f=await remote()
    await f.check(1)
    f.stats.get('t').timestamp++
    change(f.stats)
    await assert.rejects(f.ice.settle(f.pc,1))
    assert(!f.ice.proved)
  }
  const f=await remote()
  await f.check(1)
  f.stats.get('t').timestamp++
  await f.ice.settle(f.pc,1)
  assert.equal(f.log.filter(x=>x.type==='proof').length,1)
})

test('remota: expiração durante a espera de saída é atribuída à saída, não à amostra',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  const f=await remote()
  await f.check(1)
  now=1450
  const settle=f.ice.settle(f.pc,1)
  await new Promise(resolve=>setImmediate(resolve))
  now+=110
  await assert.rejects(settle)
  assert.equal(f.ice.diagnostics.reason,'expired.settle')
  assert(!f.ice.proved)
})

test('remota: não envia a base privada, extensão nem o identificador de rede',()=>{
  const sent=[]
  const ice=trickle(x=>sent.push(x),()=>{},undefined,true,true)
  ice.remote(signal('8.8.8.8',51111))
  ice.local({candidate:'candidate:42 1 udp 500 1.1.1.1 52222 typ srflx raddr 192.168.0.2 rport 50999 network-id 2',
    sdpMid:'0',sdpMLineIndex:0,usernameFragment:'privado'})
  ice.answer({type:'answer',sdp:'v=0'})
  assert.deepEqual(sent[1].candidate,{...signal('1.1.1.1',52222),sdpMid:'0',sdpMLineIndex:0})
})

test('remota: usa a porta mapeada pelo STUN e fixa a identidade do socket local',async()=>{
  const f=await remote()
  await f.check(1)
  assert.equal(f.log.at(-1).receiverPort,52222)
  assert.doesNotMatch(JSON.stringify(f.ice.diagnostics),/8\.8\.8|52222|53333/)
  f.stats.get('l').port++
  f.stats.get('t').timestamp++
  await assert.rejects(f.check(2))
})

test('remota: Chrome com destino prflx idêntico ao STUN confirma o par até o encerramento',async()=>{
  const f=await remote(),t=f.stats.get('t'),p=f.stats.get('p')
  Object.assign(f.stats.get('l'),{candidateType:'srflx',address:'1.1.1.1',port:52222})
  f.stats.get('r').candidateType='prflx'
  t.selectedCandidatePairChanges=1
  Object.assign(p,{requestsSent:2,responsesReceived:2,consentRequestsSent:1})
  await f.check(1)
  assert(f.ice.proved)
  assert.deepEqual(f.log.at(-1),{type:'proof',round:1,peerGeneration:1,hostPort:51111,receiverPort:52222})
  t.timestamp++
  Object.assign(p,{state:'in-progress',requestsSent:3,consentRequestsSent:2})
  let reads=0
  f.pc.getStats=async()=>{
    if (reads++===1) {
      t.timestamp++
      Object.assign(p,{state:'succeeded',responsesReceived:3})
    }
    return f.stats
  }
  await f.check(2)
  assert.equal(f.ice.diagnostics.reconfirmed,1)
  t.timestamp++
  await f.ice.settle(f.pc,1)
  assert.equal(f.log.filter(x=>x.type==='proof').length,2)
  assert.doesNotMatch(JSON.stringify(f.ice.diagnostics),/8\.8\.8|1\.1\.1|51111|52222/)
})

test('remota: prflx só observado, nunca sinalizado, exige destino público exato sem relay',async()=>{
  const ice=trickle(()=>{},()=>{},undefined,true,true)
  assert.throws(()=>ice.remote({candidate:signal('8.8.8.8',51111).candidate.replace('srflx','prflx')}))
  for (const [patch,code] of [[{address:undefined},'network'],[{address:'1.1.1.1'},'network'],
    [{ip:'1.1.1.1'},'ip'],[{port:undefined},'port.missing'],[{port:51112},'port.mismatch'],
    [{relayProtocol:'udp'},'relay'],[{protocol:'tcp'},'protocol'],[{deleted:true},'deleted']]) {
    const f=await remote()
    Object.assign(f.stats.get('r'),{candidateType:'prflx'},patch)
    await assert.rejects(f.check(1))
    assert.deepEqual(f.ice.diagnostics.validation.failed,[`remote.${code}`])
    assert(!f.log.some(x=>x.type==='proof'))
  }
})

test('remota: tipo do destino não pode mudar após a prova mesmo com o mesmo endereço',async()=>{
  for (const [first,next] of [['srflx','prflx'],['prflx','srflx']]) {
    const f=await remote()
    f.stats.get('r').candidateType=first
    await f.check(1)
    f.stats.get('r').candidateType=next
    f.stats.get('t').timestamp++
    await assert.rejects(f.ice.sample(f.pc))
    assert(!f.ice.proved)
  }
})

test('remota: não confunde relay, outro endereço ou par pendente com caminho direto',async()=>{
  for (const [id,patch] of [['l',{candidateType:'relay'}],['r',{address:'1.1.1.1'}],
    ['r',{candidateType:'relay'}],['r',{candidateType:'host'}],['p',{state:'in-progress'}]]) {
    const f=await remote()
    Object.assign(f.stats.get(id),patch)
    await assert.rejects(f.check(1))
    assert(!f.ice.proved)
  }
})

test('remota: o detector local continua isolado e o externo não avança sem STUN local',()=>{
  const local=trickle(()=>{},()=>{})
  assert.throws(()=>local.remote(signal('8.8.8.8',51111)))
  let applied=false
  const ice=trickle(()=>{},()=>{applied=true},undefined,true,true)
  ice.remote(signal('8.8.8.8',51111))
  ice.local(signal('192.168.0.1',52222))
  ice.local(null)
  ice.answer({type:'answer',sdp:'v=0'})
  assert(!applied)
})

test('remota: convite fora do domínio, papel errado e chave truncada são inválidos',async()=>{
  const {invitation}=await import('./keep-fhd-remote.mjs')
  const host='sample-test-only.trycloudflare.com',hash='#viewer.'+'a'.repeat(64)
  assert.equal(invitation({host,hash,protocol:'https:'}).role,'viewer')
  for(const d of [{host:host+'.invalid'},{hash:hash.slice(0,-1)},{hash:hash.replace('viewer','user')},{protocol:'http:'}])
    assert.equal(invitation({host,hash,protocol:'https:',...d}),null)
})

test('remota: só qualificar dois relatórios completos, sem inventar uma janela ausente',async()=>{
  const {verdict}=await import('./keep-fhd-remote-run.mjs')
  assert.equal(verdict([],true),'inconclusiva')
  assert.equal(verdict([{role:'viewer',windows:[]},{role:'light',windows:[]}],true),'inconclusiva')
})

test('remota: saída do Host preserva a primeira interrupção mesmo com erros durante a limpeza',async()=>{
  const {interruption}=await import('./keep-fhd-remote-run.mjs')
  const host={code:'host.error',step:'proof',role:'light',elapsedMs:6100}
  const browser={code:'expired.stats',role:'viewer'}
  const tunnel={code:'tunnel.exit'},socket={code:'socket',role:'light'}
  assert.deepEqual(interruption([tunnel,socket,host]),{...tunnel,details:[socket,host]})
  assert.deepEqual(interruption([browser,host]),{...browser,details:[host]})
  assert.deepEqual(interruption([host]),host)
  assert.deepEqual(interruption([{code:'host.exit'}]),{code:'host.exit'})
  assert.equal(interruption([]),null)
})

test('remota: vetar alta latência, papel duplicado, pareamento insuficiente e falha do supervisor',async()=>{
  const {verdict}=await import('./keep-fhd-remote-run.mjs')
  const rows=['viewer','light'].map((role,i)=>({
    role,proofs:412,commonMs:[60100,60200,60300],peakKbps:22000,valid:true,video:'aprovada',sync:'aprovada',
    commonFlashes:182,maxSkewMs:250,clockFailure:null,senderAudio:{refused:0,expired:0,writeFailed:0,total:0},
    av:{pairs:181,expected:181,missingAudio:0,missingVideo:0,p95Ms:40,maxMs:75,driftMs:17,
      absent:0,duplicates:0,untimed:0,unseen:0,outside:0,audioOutside:0,unmatched:0,irregular:0},
    windows:Array.from({length:3},()=>({viaOk:true,width:i?960:1920,height:i?540:1080,
      durationMs:60500,observedDurationMs:i?60501:60500,decodedFps:i?30:60,presentedFps:i?30:60,
      maxPauseMs:50,audioPackets:3025,audioPacketsLost:0,concealedSamples:0,maxAudioGapMs:30}))
  }))
  assert.equal(verdict(rows.toReversed(),true),'aprovada')
  assert.equal(verdict(rows,true,{role:'light',code:'pair.state'}),'inconclusiva')
  assert.equal(verdict(rows,false),'inconclusiva')
  for (const change of [r=>r.forEach(x=>{x.commonFlashes=181;x.commonMs[2]=75000}),
    r=>delete r[1].senderAudio,r=>delete r[0].senderAudio.refused,r=>r[0].senderAudio.expired++,
    r=>r[1].senderAudio.writeFailed++,r=>r[1].senderAudio.total++,
    r=>r[0].av.maxMs=20,r=>r[0].windows[1].durationMs=60501,
    r=>r[0].windows[1].durationMs=270000,r=>r[1].windows[1].durationMs=270000,
    r=>r[1].av.expected=r[1].av.pairs=511,
    r=>r.forEach(x=>{x.av.expected=x.av.pairs=180;x.commonFlashes=195}),
    r=>r.forEach(x=>{x.av.expected=x.av.pairs=509;x.commonFlashes=511}),
    r=>r.forEach(x=>{x.commonMs[2]=75000}),
    r=>r[0].av.expected=r[0].av.pairs=180,
    r=>r[1].commonFlashes++,r=>r[1].maxSkewMs++,r=>r[1].clockFailure='inactive',
    r=>r[1].av.absent++,r=>r[1].av.irregular++,r=>r[1].av.unmatched++,r=>r[1].av.unseen++,
    r=>{r[1].av.expected=r[1].av.pairs=512},r=>delete r[1].maxSkewMs]) {
    const copy=structuredClone(rows)
    change(copy)
    assert.equal(verdict(copy,true),'inconclusiva',String(change))
  }
  for (const [i,floor] of [[0,57],[1,28.5]]) {
    const copy=structuredClone(rows)
    copy[i].windows[1].presentedFps=floor
    assert.equal(verdict(copy,true),'aprovada')
    copy[i].windows[1].presentedFps=floor-.01
    assert.equal(verdict(copy,true),'reprovada')
  }
  const stopped=structuredClone(rows)
  stopped[0].video='reprovada'
  Object.assign(stopped[0].windows[0],{audioPackets:0,maxAudioGapMs:60500})
  assert.equal(verdict(stopped,true),'reprovada')
  delete stopped[0].windows[0].audioPackets
  assert.equal(verdict(stopped,true),'inconclusiva')
  for(const change of [x=>x.role='viewer',x=>x.av.pairs=5,x=>x.av.p95Ms=105,x=>x.windows[1].maxAudioGapMs=100,
    x=>delete x.windows[2].presentedFps,x=>x.commonMs[0]++,x=>x.valid=false,x=>x.video='inconclusiva']) {
    const copy=structuredClone(rows)
    change(copy[1])
    assert.notEqual(verdict(copy,true),'aprovada')
  }
})
