import test from 'node:test'
import assert from 'node:assert/strict'
import * as lab from './keep-fhd-sync.mjs'

const hostIce={candidate:'candidate:1 1 UDP 1 127.0.0.1 56321 typ host'}
const answer={type:'answer',sdp:'v=0'}
const check={type:'check',peerGeneration:5,round:1}

test('T7: sem candidato do receptor, libera Host uma vez depois da resposta e da espera curta',t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const log=[]
  const ice=lab.trickle(m=>log.push(m.type),c=>log.push(c))
  ice.remote(hostIce)
  ice.local({candidate:hostIce.candidate.replace('127.0.0.1','private.local')})
  t.mock.timers.tick(1000)
  assert.deepEqual(log,[])
  ice.answer(answer)
  assert.deepEqual(log,['answer'])
  t.mock.timers.tick(500)
  assert.equal(log.length,2)
  assert.deepEqual(log,['answer',hostIce])
  ice.local(hostIce)
  ice.local(null)
  ice.remote(hostIce)
  assert.deepEqual(log,['answer',hostIce])
  assert.equal(ice.diagnostics.refused.mdns,1)
  assert.doesNotMatch(JSON.stringify(ice.diagnostics),/private|56321|127\.0/)
})

test('T7: gathering completo antes da resposta ou do candidato Host, sem depender de applied',async()=>{
  for (const early of [true,false]) {
    const log=[]
    const ice=lab.trickle(m=>log.push(m.type),c=>log.push(c))
    if (early) ice.remote(hostIce)
    ice.local(null)
    assert.deepEqual(log,[])
    await ice.answer(answer)
    if (!early) await ice.remote(hostIce)
    assert.equal(log.length,2)
    assert.deepEqual(log,['answer',hostIce])
  }
})

test('T7: a aplicação confirmada não pode ser substituída pelo timeout e o envio exige a porta sinalizada',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  let released=0
  const ice=lab.trickle(()=>{},()=>released++)
  ice.remote(hostIce)
  ice.local({candidate:hostIce.candidate.replace('56321','55433')})
  ice.answer(answer)
  ice.local(null)
  t.mock.timers.tick(1000)
  assert.equal(released,0)
  await ice.confirm()
  assert.equal(released,1)
  await assert.rejects(ice.check(route().pc,check))
})

function route(signaled=false,dual=false) {
  const stats=new Map([
    ['t',{type:'transport',id:'t',dtlsState:'connected',iceState:'completed',selectedCandidatePairId:'p'}],
    ['p',{type:'candidate-pair',id:'p',transportId:'t',state:'succeeded',nominated:true,
      localCandidateId:'me',remoteCandidateId:'host'}],
    ['me',{type:'local-candidate',id:'me',transportId:'t',protocol:'udp',candidateType:'host',port:55432}],
    ['host',{type:'remote-candidate',id:'host',transportId:'t',protocol:'udp',candidateType:'host',
      address:'127.0.0.1',port:56321}]
  ])
  const sent=[]
  const ice=lab.trickle(m=>sent.push(m),()=>{},undefined,dual)
  ice.remote(hostIce)
  if (signaled) ice.local({candidate:'candidate:2 1 UDP 1 127.0.0.1 55432 typ host'})
  ice.local(null)
  ice.answer(answer)
  if (signaled) ice.confirm()
  return {ice,sent,stats,pc:{connectionState:'connected',iceConnectionState:'connected',getStats:async()=>stats}}
}

async function consent(dual=true) {
  const f=route(false,dual),{stats,ice,pc}=f
  const t=stats.get('t'),p=stats.get('p')
  Object.assign(t,{timestamp:10,selectedCandidatePairChanges:1})
  Object.assign(p,{requestsSent:10,consentRequestsSent:8,responsesReceived:10})
  await ice.check(pc,check)
  t.timestamp=20
  Object.assign(p,{state:'in-progress',requestsSent:11,consentRequestsSent:9})
  const pending=structuredClone(stats)
  t.timestamp=30
  Object.assign(p,{state:'succeeded',responsesReceived:11})
  let reads=0
  pc.getStats=async()=>++reads===1?pending:stats
  return {...f,pending,reads:()=>reads,renew:()=>ice.check(pc,{...check,round:2})}
}

test('dupla: só a resposta nova no mesmo par renova a prova; amostra concorrente espera',async()=>{
  const f=await consent()
  const proof=f.renew()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(f.reads(),1)
  assert.equal(f.sent.filter(x=>x.type==='proof').length,1)
  const sample=f.ice.sample(f.pc,5)
  assert.equal(f.reads(),1)
  await proof
  assert.equal(await sample,f.stats)
  assert.equal(f.reads(),3)
  assert.equal(f.sent.filter(x=>x.type==='proof').length,2)
  assert.equal(f.ice.diagnostics.reconfirmed,1)
})

test('dupla: amostra pendente pode confirmar a rota sem emitir prova',async()=>{
  const f=await consent()
  assert.equal(await f.ice.sample(f.pc,5),f.stats)
  assert.equal(f.sent.filter(x=>x.type==='proof').length,1)
  assert.doesNotMatch(JSON.stringify(f.ice.diagnostics),/55432|56321|127\.0/)
})

test('dupla: só admite releitura no padrão de consentimento observado; T7 recusa direto',async()=>{
  for (const [id,change] of [['p',{nominated:false}],['p',{consentRequestsSent:8}],
    ['p',{requestsSent:10}],['p',{responsesReceived:11}],['t',{timestamp:10}],
    ['me',{port:55431}],['t',{selectedCandidatePairChanges:2}],['p',{state:'failed'}],['T7',{}]]) {
    const f=await consent(id!=='T7')
    if (id!=='T7') Object.assign(f.pending.get(id),change)
    await assert.rejects(f.renew())
    assert.equal(f.reads(),1)
    assert(!f.ice.proved)
  }
})

test('dupla: releitura única recusa resposta ausente, troca, leitura antiga, regressão e expiração',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  for (const [id,change] of [['p',{responsesReceived:10}],['p',{state:'in-progress'}],
    ['t',{timestamp:20}],['p',{requestsSent:9}],['host',{port:56320}],
    ['t',{selectedCandidatePairChanges:2}],['expired',{}]]) {
    const f=await consent()
    if (id==='expired') now+=1450
    else Object.assign(f.stats.get(id),change)
    const get=f.pc.getStats
    f.pc.getStats=async()=>{if(f.reads()) now+=110;return get()}
    await assert.rejects(f.renew())
    assert(!f.ice.proved)
    assert.equal(f.sent.filter(x=>x.type==='proof').length,1)
    assert(f.reads()<=2)
  }
})

test('dupla: sem prova inicial ou com releitura travada não há renovação nem terceira leitura',async()=>{
  const {ice,pc,stats}=route(false,true)
  stats.get('p').state='in-progress'
  await assert.rejects(ice.check(pc,check))
  assert.equal(ice.diagnostics.rechecks,0)
  const f=await consent(),get=f.pc.getStats
  f.pc.getStats=async()=>{
    const row=await get()
    return f.reads()===1?row:new Promise(()=>{})
  }
  await assert.rejects(f.renew())
  assert.equal(f.reads(),2)
  assert(!f.ice.proved)
  assert.equal(f.sent.filter(x=>x.type==='proof').length,1)
})

test('dupla: troca da geração enquanto aguarda a resposta impede o consumo',async()=>{
  const f=await consent()
  let generation=5,used=false
  const read=f.ice.sample(f.pc,()=>generation,()=>{used=true})
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(f.reads(),1)
  generation++
  await assert.rejects(read)
  assert(!used && !f.ice.proved)
})

test('dupla: leitura RTP retém o desafio até terminar o consumo da amostra',async()=>{
  const f=await consent(),gate=Promise.withResolvers()
  let count=0
  f.pc.getStats=async()=>{count++;return f.stats}
  const sample=f.ice.sample(f.pc,5,()=>gate.promise)
  const check=f.renew()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(count,1)
  gate.resolve(3)
  assert.equal(await sample,3)
  await check
  assert.equal(count,2)
})

test('dupla: encerramento aguarda inspeção em curso e herda sua recusa',async()=>{
  const f=await consent()
  f.stats.get('p').responsesReceived=10
  const result=f.renew()
  assert.equal(typeof f.ice.settle,'function')
  const end=f.ice.settle(f.pc,5)
  await Promise.all([assert.rejects(result),assert.rejects(end)])
  assert.equal(f.reads(),2)
})

test('T7: estado do par recusado é restrito a categorias na primeira prova e na renovação',async()=>{
  for (const round of [1,2]) for (const [state,expected] of [
    [undefined,'missing'],['private.local','other'],['failed','failed'],
    ['frozen','frozen'],['waiting','waiting'],['in-progress','in-progress']
  ]) {
    const {ice,pc,stats,sent}=route()
    if (round===2) await ice.check(pc,check)
    if (state===undefined) delete stats.get('p').state
    else stats.get('p').state=state
    await assert.rejects(ice.check(pc,{...check,round}))
    assert.throws(()=>ice.validate(pc,stats))
    assert.equal(ice.diagnostics.pairState,expected)
    assert.equal(ice.diagnostics.inspection,'check')
    assert.equal(ice.diagnostics.reason,'selection')
    assert.deepEqual(ice.diagnostics.validation.failed,['pair.state'])
    assert.equal(ice.proved,false)
    assert.equal(sent.filter(m=>m.type==='proof').length,round-1)
    assert.doesNotMatch(JSON.stringify(ice.diagnostics),/private|56321|55432|127\.0/)
  }
})

test('ICE em andamento sem prova anterior: não infere continuidade nem autoriza',async()=>{
  const {ice,pc,stats,sent}=route()
  stats.get('p').state='in-progress'
  await assert.rejects(ice.check(pc,check))
  const d=ice.diagnostics.pendingPair
  assert.equal(d.pair,'unknown')
  assert.equal(d.requests,'unknown')
  assert.equal(d.nominated,true)
  assert.equal(ice.proved,false)
  assert.ok(!sent.some(m=>m.type==='proof'))
})

for(const inspection of ['check','validate']) test(`ICE em andamento em ${inspection}: compara apenas com a última prova e revoga`,async()=>{
  const {ice,pc,stats,sent}=route()
  const t=stats.get('t'),p=stats.get('p')
  t.selectedCandidatePairChanges=1
  Object.assign(p,{requestsSent:7001,responsesReceived:7000,consentRequestsSent:6999})
  await ice.check(pc,check)
  p.requestsSent++
  await ice.check(pc,{...check,round:2})
  assert.equal(ice.diagnostics.pendingPair,null)
  Object.assign(p,{state:'in-progress',responsesReceived:7001,consentRequestsSent:6998})
  if (inspection==='validate') assert.throws(()=>ice.validate(pc,stats,5))
  else await assert.rejects(ice.check(pc,{...check,round:3}))
  assert.deepEqual(ice.diagnostics.pendingPair,{
    transport:'same',pair:'same',local:'same',remote:'same',changes:'same',nominated:true,
    requests:'same',responses:'advanced',consent:'regressed'
  })
  assert.equal(ice.proved,false)
  assert.deepEqual(ice.diagnostics.validation.failed,['pair.state'])
  p.state='succeeded'
  await assert.rejects(ice.check(pc,{...check,round:3}))
  assert.equal(sent.filter(m=>m.type==='proof').length,2)
  assert.doesNotMatch(JSON.stringify(ice.diagnostics),/7001|6998|55432|56321|127\.0/)
})

test('ICE em andamento: par trocado ou dados incompletos não sustentam comparação dos contadores',async()=>{
  for(const mode of ['pair','local','remote','missing','changes','invalid']) {
    const {ice,pc,stats}=route()
    const t=stats.get('t'),p=stats.get('p')
    t.selectedCandidatePairChanges=1
    p.requestsSent=1
    await ice.check(pc,check)
    Object.assign(p,{state:'in-progress',nominated:false,requestsSent:2})
    if (mode==='pair') {
      t.selectedCandidatePairId='private.local'
      stats.set('private.local',{...p,id:'private.local'})
    } else if (mode==='local') stats.get('me').port++
    else if (mode==='remote') stats.get('host').ip='private.local'
    else if (mode==='missing') stats.delete('host')
    else if (mode==='changes') t.selectedCandidatePairChanges++
    else p.requestsSent='private.local'
    assert.throws(()=>ice.validate(pc,stats,5))
    const d=ice.diagnostics.pendingPair
    assert.equal(d.nominated,false)
    assert.equal(d.requests,'unknown')
    if (mode==='pair') assert.equal(d.pair,'changed')
    if (mode==='local') assert.equal(d.local,'changed')
    if (mode==='remote') assert.equal(d.remote,'changed')
    if (mode==='missing') assert.equal(d.remote,'unknown')
    if (mode==='changes') assert.equal(d.changes,'advanced')
    assert.equal(ice.proved,false)
    assert.doesNotMatch(JSON.stringify(ice.diagnostics),/private|55433|56321|127\.0/)
  }
})

test('ICE em andamento: campo obrigatório ausente não comprova mudança de candidato',async()=>{
  for (const [id,side] of [['me','local'],['host','remote']]) {
    for (const field of ['type','protocol','candidateType','transportId',...(id==='host'?['address']:[])]) {
      const {ice,pc,stats}=route()
      stats.get('t').selectedCandidatePairChanges=1
      await ice.check(pc,check)
      delete stats.get(id)[field]
      stats.get('p').state='in-progress'
      assert.throws(()=>ice.validate(pc,stats,5))
      assert.equal(ice.diagnostics.pendingPair[side],'unknown',`${side}.${field}`)
      assert.equal(ice.proved,false)
    }
  }
})

test('T7: falha antes de ler o par não reaproveita sucesso anterior',async()=>{
  const {ice,pc,stats}=route()
  await ice.check(pc,check)
  assert.equal(ice.diagnostics.pairState,'succeeded')
  stats.get('t').dtlsState='closed'
  assert.throws(()=>ice.validate(pc,stats))
  assert.equal(ice.diagnostics.pairState,'unread')
  assert.equal(ice.diagnostics.inspection,'validate')
  assert.deepEqual(ice.diagnostics.validation.failed,['transport.dtls'])
})

test('T7: renovação sem estatísticas não mostra o par anterior como confirmado',async()=>{
  const {ice,pc}=route()
  await ice.check(pc,check)
  pc.getStats=async()=>{throw Error('private.local')}
  await assert.rejects(ice.check(pc,{...check,round:2}))
  assert.equal(ice.diagnostics.reason,'stats')
  assert.equal(ice.diagnostics.pairState,'unread')
  assert.equal(ice.diagnostics.inspection,'check')
  assert.equal(ice.diagnostics.validation,null)
})

test('T7 Prflx: envia e renova a prova do par próprio com as duas portas observadas',async()=>{
  for (const address of [undefined,'private.local','127.0.0.1']) {
    const {ice,pc,stats,sent}=route()
    Object.assign(stats.get('me'),{candidateType:'prflx',address})
    for (const round of [1,2]) {
      stats.get('t').timestamp=round
      await ice.check(pc,{...check,round})
      ice.validate(pc,stats,5)
      assert.deepEqual(sent.at(-1),{type:'proof',peerGeneration:5,round,hostPort:56321,receiverPort:55432})
    }
    assert.deepEqual(ice.diagnostics.validation,{localType:'prflx',remoteType:'host',failed:[]})
    assert.doesNotMatch(JSON.stringify(ice.diagnostics),/private|56321|55432|127\.0/)
  }
})

test('T7 Prflx: discrimina falhas simultâneas sem ecoar campos livres de getStats',async()=>{
  const {ice,pc,stats,sent}=route()
  Object.assign(stats.get('me'),{candidateType:'private.local',transportId:'secret',port:null})
  Object.assign(stats.get('host'),{candidateType:'prflx',protocol:'secret',port:56320})
  await assert.rejects(ice.check(pc,check))
  assert.equal(sent.length,1)
  assert.equal(ice.diagnostics.reason,'route')
  const {localType,remoteType,failed}=ice.diagnostics.validation
  assert.deepEqual([localType,remoteType],['other','prflx'])
  assert.deepEqual(failed.sort(),['local.kind','local.port.missing','local.transport',
    'remote.kind','remote.port.mismatch','remote.protocol'])
  assert.doesNotMatch(JSON.stringify(ice.diagnostics),/private|secret|5632|55432|127\.0/)
})

test('T7 Prflx: rejeita incerteza no primeiro desafio e revoga na renovação',async()=>{
  for (const [id,patch,field] of [
    ['me',{id:'other'},'local.identity'],['host',{type:'local-candidate'},'remote.role'],
    ['me',{transportId:undefined},'local.transport'],['host',{transportId:'other'},'remote.transport'],
    ['me',{protocol:'tcp'},'local.protocol'],['me',{deleted:true},'local.deleted'],
    ['me',{candidateType:'relay'},'local.kind'],['me',{relayProtocol:'udp'},'local.relay'],
    ['host',{relayProtocol:'tcp'},'remote.relay'],['host',{candidateType:'prflx'},'remote.kind'],
    ['me',{address:'192.0.2.4'},'local.network'],['me',{ip:'192.0.2.4'},'local.ip'],
    ['host',{address:'private.local'},'remote.network'],['host',{ip:'127.0.0.2'},'remote.ip'],
    ['me',{port:0},'local.port.invalid'],['host',{port:'56321'},'remote.port.invalid'],
    ['host',{port:56320},'remote.port.mismatch'],['me',{port:55433},'local.port.mismatch'],
    ['p',{nominated:false},'pair.nomination'],['p',{transportId:'other'},'pair.transport'],
    ['t',{dtlsState:'connecting'},'transport.dtls']
  ]) for (const round of [1,2]) {
    const {ice,pc,stats,sent}=route(field==='local.port.mismatch')
    stats.get('me').candidateType='prflx'
    if (round===2) await ice.check(pc,check)
    Object.assign(stats.get(id),patch)
    await assert.rejects(ice.check(pc,{...check,round}))
    assert.equal(ice.proved,false)
    assert.deepEqual(ice.diagnostics.validation.failed,[field])
    assert.equal(sent.filter(m=>m.type==='proof').length,round-1)
  }
})

test('T7 Prflx: mudança de tipo com os mesmos IDs ou expiração impede reutilizar a prova',async t=>{
  let now=0
  t.mock.method(performance,'now',()=>now)
  for (const expire of [false,true]) {
    const {ice,pc,stats,sent}=route()
    stats.get('me').candidateType='prflx'
    await ice.check(pc,check)
    if (expire) now+=1500
    else stats.get('me').candidateType='host'
    assert.throws(()=>ice.validate(pc,stats,5))
    assert.equal(ice.diagnostics.reason,expire?'expired':'changed')
    stats.get('me').candidateType='prflx'
    await assert.rejects(ice.check(pc,{...check,round:2}))
    assert.equal(sent.filter(m=>m.type==='proof').length,1)
  }
})

for (const signaled of [false,true]) {
  for (const round of [1,2]) {
    test(`T7: sem porta selecionada na rodada ${round}, candidato sinalizado=${signaled}`,async()=>{
      for (const id of ['me','host']) {
        const {ice,sent,pc,stats}=route(signaled)
        if (round===2) await ice.check(pc,check)
        delete stats.get(id).port
        await assert.rejects(ice.check(pc,{...check,round}))
        assert.equal(sent.filter(m=>m.type==='proof').length,round-1)
        assert.equal(ice.proved,false)
        assert.equal(ice.diagnostics.phase,'refused')
        assert.doesNotMatch(JSON.stringify(ice.diagnostics),/56321|55432|127\.0/)
      }
    })
  }
}

test('T7: prova só do transporte selecionado, com IP próprio oculto; recusar troca e replay',async()=>{
  const {ice,sent,pc,stats}=route()
  await ice.check(pc,check)
  assert.deepEqual(sent.at(-1),{type:'proof',peerGeneration:5,round:1,hostPort:56321,receiverPort:55432})
  assert.doesNotMatch(JSON.stringify(ice.diagnostics),/56321|55432|127\.0/)
  const next={...check,round:2}
  stats.set('q',{...stats.get('p'),id:'q'})
  stats.get('t').selectedCandidatePairId='q'
  await assert.rejects(ice.check(pc,next))
  assert.equal(sent.filter(m=>m.type==='proof').length,1)
  for (const mutation of [f=>[f.pc,check],f=>[f.pc,{...next,peerGeneration:6}],f=>[{...f.pc},next]]) {
    const f=route()
    await f.ice.check(f.pc,check)
    await assert.rejects(f.ice.check(...mutation(f)))
  }
})

test('T7: recusa estatística incerta, não selecionada, relay, porta divergente ou conexão perdida',async()=>{
  for (const [id,patch] of [
    ['host',{port:56320}],['host',{address:'127.0.0.2'}],['host',{address:null}],
    ['host',{candidateType:'prflx'}],['host',{protocol:'tcp'}],['me',{protocol:'tcp'}],
    ['me',{address:'192.0.2.4'}],['me',{port:0}],['me',{candidateType:'relay'}],
    ['me',{candidateType:'srflx'}],['me',{relayProtocol:'udp'}],['host',{candidateType:'relay'}],
    ['t',{dtlsState:'connecting'}],['t',{selectedCandidatePairId:null}],['p',{state:'in-progress'}],
    ['p',{nominated:false}],['p',{transportId:'other'}],['me',{transportId:'other'}],
    ['t',{iceState:'disconnected'}],['pc',{connectionState:'failed'}]
  ]) {
    const {ice,pc,stats,sent}=route()
    Object.assign(id==='pc'?pc:stats.get(id),patch)
    await assert.rejects(ice.check(pc,check))
    assert.equal(sent.length,1)
  }
})

test('T7: não renova prova sobre estatísticas congeladas, múltiplos transportes ou DTLS do SCTP inativo',async()=>{
  for (const change of [
    ()=>{},
    ({stats})=>stats.set('u',{...stats.get('t'),id:'u',timestamp:2}),
    ({pc,stats})=>{stats.get('t').timestamp++;pc.sctp={transport:{state:'closed'}}}
  ]) {
    const f=route()
    f.stats.get('t').timestamp=1
    await f.ice.check(f.pc,check)
    change(f)
    await assert.rejects(f.ice.check(f.pc,{...check,round:2}))
    assert.equal(f.sent.filter(m=>m.type==='proof').length,1)
  }
})

test('ICE: só host UDP IPv4 local; resposta antes do candidato e aplicação antes do remoto', async ()=>{
  const line = 'candidate:1 1 UDP 1 127.0.0.1 1234 typ host'
  const sent = [], applied = []
  const ice = lab.trickle(msg=>sent.push(msg.type),async c=>applied.push(c))
  ice.remote({candidate:line})
  for (const candidate of [line.replace('host','relay'),line.replace('UDP','TCP'),
    line.replace('127.0.0.1','host.local'),line.replace('127.0.0.1','192.0.2.1'),
    line.replace('1234','0'),line.replace('127.0.0.1','::1')]) {
    ice.local({candidate})
  }
  ice.answer({type:'answer',sdp:'v=0'})
  assert.deepEqual(sent,['answer'])
  ice.local({candidate:line})
  assert.deepEqual(sent,['answer','candidate'])
  assert.deepEqual(applied,[])
  await ice.confirm()
  assert.deepEqual(applied,[{candidate:line}])
  assert.throws(()=>lab.trickle(()=>{}).answer({type:'answer',sdp:`v=0\r\na=${line}`}))
})

test('Web Audio: alinha a amostra ao relógio de saída e rejeita bases ausentes ou velhas',()=>{
  const stamp = {contextTime:3,performanceTime:6000}
  assert.equal(lab.sampleTime(3.125,stamp,6040),6125)
  for (const bad of [{},null,{contextTime:0,performanceTime:0},{...stamp,performanceTime:500}])
    assert.equal(lab.sampleTime(3.125,bad,6040),null)
})

test('relógio da sonda: mede durações sem expor origens e retém a primeira falha',()=>{
  for(const [failure,ctx] of [
    ['unavailable',{state:'running'}],['inactive',{state:'suspended',currentTime:43}],
    ['regressed',{state:'running',currentTime:42.7}],['skew',{state:'running',currentTime:43.251}]
  ]) {
    const clock=lab.probeClock()
    assert.equal(clock.sample(5000,{state:'running',currentTime:42}),true)
    assert.equal(clock.sample(5500,{state:'running',currentTime:42.75}),true)
    assert.deepEqual(clock.report,{wallMs:500,contextMs:750,maxSkewMs:250,failure:null,firstFailureMs:null})
    assert.equal(clock.sample(6000,ctx),false)
    assert.equal(clock.sample(6500,{state:'running',currentTime:43.5}),false)
    assert.equal(clock.report.failure,failure)
    assert.equal(clock.report.firstFailureMs,1000)
  }
})

test('relógio: sem base inicial ou leitura final não relata duração desatualizada',()=>{
  for(const missingFirst of [false,true]) {
    const clock=lab.probeClock()
    const ctx={state:'running',currentTime:10}
    clock.sample(5000,missingFirst?null:ctx)
    clock.sample(5500,missingFirst?ctx:null)
    assert.equal(clock.report.contextMs,null)
    assert.equal(clock.report.maxSkewMs,null)
    assert.equal(clock.report.failure,'unavailable')
  }
})

function syncFixture() {
  const markers=[], drawings=new Map(), pulses=[]
  for (let i=0;i<180;i++) {
    const at=1000+i*1000, ptsUs=567000+i*1000100
    markers.push({at,ptsUs,id:i+1})
    drawings.set(ptsUs,at+15)
    pulses.push({ms:at+55,id:i+1})
  }
  return {markers,drawings,pulses,start:0,end:181000,references:[1,180]}
}

test('T9 sincronismo: 179 pares íntegros são insuficientes; perder um de 181 não aprova',()=>{
  const f=syncFixture()
  const short={...f,end:180000,references:[1,179]}
  assert.equal(lab.syncResult(short).status,'aprovada')
  assert.equal(lab.syncResult({...short,remote:true}).status,'inconclusiva')
  assert.equal(lab.syncResult({...f,remote:true}).status,'aprovada')
  f.markers.push({id:181,at:181000,ptsUs:181000000})
  f.drawings.set(181000000,181015)
  const result=lab.syncResult({...f,end:182000,remote:true,references:[1,181]})
  assert.deepEqual([result.expected,result.pairs,result.status],[181,180,'inconclusiva'])
})

test('T9 sincronismo: o atraso do aviso não pode remover um flash obrigatório da borda',()=>{
  for(const delay of [75,76]) for(const missing of ['audio','video']) {
    const f=syncFixture()
    const at=181025+delay,ptsUs=181000000
    f.markers.push({at,ptsUs,id:181})
    if(missing!=='audio') f.pulses.push({id:181,ms:181040})
    if(missing!=='video') f.drawings.set(ptsUs,181000)
    const r=lab.syncResult({...f,end:181500,remote:true,references:[1,181]})
    assert.deepEqual([r.expected,r.pairs,r.status],[181,180,'inconclusiva'])
  }
})

test('T9 sincronismo: intervalo do emissor ausente, inválido ou com aviso faltante nunca aprova',()=>{
  const f=syncFixture()
  for (const references of [undefined,null,[],[0,180],[180,1],[1,181],[1,180.5],[1,512]]) {
    assert.equal(lab.syncResult({...f,remote:true,references}).status,'inconclusiva')
  }
  f.drawings.set(f.markers.at(-1).ptsUs,180201)
  const r=lab.syncResult({...f,remote:true,end:180200})
  assert.deepEqual([r.pairs,r.outside,r.status],[179,1,'inconclusiva'])
})

test('T9 sincronismo: distinguir desenho ausente de referência fora da tolerância',()=>{
  const f=syncFixture()
  f.drawings.delete(f.markers[32].ptsUs)
  f.drawings.set(f.markers[108].ptsUs,109400)
  const r=lab.syncResult({...f,remote:true})
  assert.deepEqual([r.status,r.missingVideo,r.unseen,r.outside],['inconclusiva',2,1,1])
})

test('T9 sincronismo: pulso além de qualquer borda não completa par dentro da janela',()=>{
  for (const first of [false,true]) {
    const f=syncFixture(),i=first?0:179
    f.start=600
    f.end=180400
    f.drawings.set(f.markers[i].ptsUs,first?670:180330)
    f.pulses[i].ms=first?590:180410
    const r=lab.syncResult({...f,remote:true})
    assert.deepEqual([r.status,r.expected,r.pairs,r.missingAudio,r.audioOutside],['inconclusiva',180,179,1,1])
  }
})

test('T9 sincronismo: diferenciar cadência de aviso irregular e pulso não associado',()=>{
  for (const key of ['irregular','unmatched']) {
    const f=syncFixture()
    if (key==='irregular') f.markers[15].at-=201
    else f.pulses.push({ms:45000,id:null})
    const r=lab.syncResult({...f,remote:true})
    assert.equal(r.status,'inconclusiva')
    assert.equal(r[key],1)
    assert.equal(r.pairs,180)
  }
})

test('diagnóstico separa ausências, duplicatas e relógio ausente sem preencher falhas',()=>{
  const f=syncFixture()
  f.pulses[3].ms=null
  f.pulses.push(f.pulses[5])
  f.pulses.splice(10,1)
  const r=lab.syncResult(f)
  assert.equal(r.status,'inconclusiva')
  assert.equal(r.missingAudio,3)
  assert.deepEqual([r.absent,r.duplicates,r.untimed],[1,1,1])
})

test('calibração usa o desenho do PTS exato e IDs únicos consecutivos, não o aviso',()=>{
  const f=syncFixture()
  const offsets=()=>lab.warmupOffsets({...f,start:500,end:6000})
  f.pulses.reverse()
  assert.deepEqual(offsets(),[40,40,40,40,40])
  f.pulses.push(f.pulses.at(-3))
  assert.ok(offsets().length<5)
  f.pulses.pop()
  f.drawings.delete(f.markers[3].ptsUs)
  assert.ok(offsets().length<5)
  f.drawings.set(f.markers[3].ptsUs,4015)
  f.pulses.at(-5).ms+=1000
  assert.ok(offsets().length<5)
})

test('aquecimento: uma ausência isolada usa o sexto marcador do mesmo trecho',()=>{
  for (const missing of [1,2,3,4,5]) {
    const f=syncFixture(),diag={}
    f.pulses.splice(missing,1)
    const offsets=start=>lab.warmupOffsets({...f,start,end:6450},diag)
    assert.deepEqual(offsets(0),[40,40,40,40,40])
    assert.equal(diag.absent,1)
    assert.ok(offsets(700).length<5)
  }
})

test('aquecimento: não substitui ambiguidade, salto, falta de desenho ou última leitura velha',()=>{
  for (const [reason,mutate] of [
    ['duplicate',f=>f.pulses.push(f.pulses[3])],
    ['clock',f=>{f.pulses[3].ms=null}],
    ['cycle',f=>{f.pulses[3].ms+=1000}],
    ['video',f=>f.drawings.delete(f.markers[3].ptsUs)],
    ['sequence',f=>{
      const m=f.markers[3]
      m.ptsUs=f.markers[2].ptsUs-1
      f.drawings.set(m.ptsUs,m.at+15)
    }],
    ['sequence',f=>{f.markers.splice(4,1)}],
    ['insufficient',f=>f.pulses.splice(4,2)],
    ['stale',f=>f.pulses.splice(5,1)]
  ]) {
    const f=syncFixture(),diag={}
    mutate(f)
    const result=lab.warmupOffsets({...f,start:0,end:reason==='stale'?6990:6450},diag)
    assert.ok(result.length<5)
    assert.equal(diag.reason,reason)
  }
})

test('um ciclo inteiro de atraso vindo do aquecimento não vale como sincronismo',()=>{
  const f=syncFixture()
  f.start=30000
  f.pulses=f.pulses.map(p=>p.ms+1000)
  assert.notEqual(lab.syncResult(f).status,'aprovada')
})

test('só a identidade sonora associa o pulso: ordem livre, ciclo de atraso, duplicata e troca',()=>{
  const f=syncFixture()
  f.start=30000
  f.pulses.reverse()
  assert.equal(lab.syncResult(f).status,'aprovada')
  const late=lab.syncResult({...f,pulses:f.pulses.map(p=>({...p,ms:p.ms+1000}))})
  assert.notEqual(late.status,'aprovada')
  assert.equal(late.maxMs,1040)
  assert.equal(lab.syncResult({...f,pulses:[...f.pulses,f.pulses[15]]}).status,'inconclusiva')
  const swapped=structuredClone(f)
  swapped.pulses[17].id++
  swapped.pulses[16].id--
  assert.equal(lab.syncResult(swapped).status,'reprovada')
})

test('p95, máximo e drift medidos; pulso, marcador ou desenho perdido não casa com vizinho',()=>{
  const f=syncFixture()
  const ok=lab.syncResult(f)
  assert.deepEqual([ok.status,ok.p95Ms,ok.maxMs,ok.driftMs],['aprovada',40,40,0])
  f.pulses[179].ms+=51
  assert.equal(lab.syncResult(f).status,'reprovada')
  f.pulses[179].ms-=51
  f.pulses[4].ms+=161
  assert.equal(lab.syncResult(f).status,'reprovada')
  assert.equal(lab.syncResult({...f,pulses:f.pulses.map(p=>({...p,ms:p.ms+70}))}).status,'reprovada')
  for (const key of ['markers','pulses','drawings']) {
    const lost=syncFixture()
    if (key==='drawings') lost.drawings.delete(lost.markers[45].ptsUs)
    else lost[key].splice(45,1)
    assert.equal(lab.syncResult(lost).status,'inconclusiva')
  }
})

test('T9 parcial: separar remontagem, entrada e saída sem contar a espera da fila como rede',()=>{
  const m=lab.collector(true,true)
  const first={epoch:1,seq:0,ptsUs:7000000,key:true}
  const next={epoch:1,seq:1,ptsUs:7016667,key:false}
  m.reassembled(first,10)
  m.event({...first,type:'received',at:20,queue:1})
  m.reassembled(next,35)
  const queued=m.counters(70)
  assert.deepEqual([queued.reassembled,queued.decoderInputs,queued.maxReassemblyPauseMs,
    queued.maxInputPauseMs],[2,1,35,50])
  m.event({...next,type:'received',at:90,queue:2})
  m.event({...next,type:'presented',width:1920,height:1080},100)
  const sent=m.counters(100)
  assert.deepEqual([sent.reassembled,sent.decoderInputs,sent.maxReassemblyPauseMs,
    sent.maxInputPauseMs,sent.maxToDrawMs],[2,2,65,70,65])
  assert.equal(sent.lastIdrWaitMs,undefined)
  assert.doesNotMatch(JSON.stringify(sent),/ptsUs|epoch|seq|7000000|7016667/)
})

test('T9 parcial: primeira solicitação até a próxima chave completa, sem incluir a pausa posterior',()=>{
  const m=lab.collector(true,true)
  const request=at=>m.event({type:'need_idr',epoch:1,at})
  request(10)
  request(110)
  const waiting=m.counters(145)
  assert.deepEqual([waiting.needIdr,waiting.pendingIdrMs,waiting.lastIdrWaitMs],[2,135,undefined])
  m.reassembled({ptsUs:100000,epoch:1,key:true},160)
  const later=m.counters(480)
  assert.deepEqual([later.pendingIdrMs,later.lastIdrWaitMs,later.maxIdrWaitMs,
    later.maxReassemblyPauseMs],[undefined,150,150,320])
  request(490)
  m.reassembled({ptsUs:200000,epoch:1,key:true},515)
  const next=m.counters(520)
  assert.deepEqual([next.lastIdrWaitMs,next.maxIdrWaitMs,next.idrAfterRequest],[25,150,2])
  const local=lab.collector(true,false)
  local.event({type:'need_idr',epoch:1,at:0})
  local.reassembled({ptsUs:100000,epoch:1,key:true},100)
  assert.equal(local.counters(200).maxIdrWaitMs,undefined)
})

function measure(change=()=>{}) {
  const m=lab.collector()
  const state={lab:{mode:'Data',epoch:2,ackAgeMs:21,presentedSeq:0,queued:0,buffered:0},
    peerGeneration:5,mainFormat:[1920,1080,60],mainSps:[66,192,42],source:'FhdPattern',
    sourceWidth:1920,sourceHeight:1080,incompatible:0,hardware:true,localPair:true}
  let seq=0
  for (let i=0;i<=210;i++) {
    const row={state,ms:1000*(i+1),stateMs:1000*(i+1)-20,visible:true,
      audio:{generation:1,statsMs:1.7e12+i*1000,packetsReceived:50*i,packetsLost:0,
        totalSamplesReceived:48000*i,concealedSamples:0}}
    const options={draw:true,rate:60,delay:0,width:1920}
    change(i,row,options)
    for(let j=0;j<options.rate;j++) {
      const at=1000*i+1000*j/options.rate
      const frame={seq,epoch:2,ptsUs:Math.round((at-options.delay)*1000),at}
      m.event({...frame,type:'received',queue:1})
      m.event({...frame,type:'decoded',width:options.width,height:1080})
      if (options.draw) m.event({...frame,type:'presented',width:options.width,height:1080,at:at-32},at+1)
      state.lab.presentedSeq=seq++
    }
    m.sample(row)
  }
  return m
}

test('PTS WebCodecs e instante do desenho efetivo, mesmo com rAF retroativo e RTP nulo',()=>{
  const {fhd,diagnostics}=measure().result()
  assert.equal(fhd.status,'aprovada',fhd.reason)
  assert.deepEqual(fhd.windows.map(w=>w.decoded),[3600,3600,3600])
  assert.equal(diagnostics.received,12660)
  assert.equal(diagnostics.presented,12660)
})

test('fonte a 60 não substitui saída lenta, apresentação, dimensão real, áudio ou visibilidade',()=>{
  for(const [change,expected] of [
    [(r,o)=>o.rate=30,'reprovada'],[(r,o)=>o.draw=false,'reprovada'],
    [(r,o)=>o.width=1280,'reprovada'],[r=>r.visible=false,'inconclusiva'],
    [r=>r.stateMs-=3000,'inconclusiva'],[r=>r.audio=null,'inconclusiva'],
    [r=>r.audio.packetsReceived-=50,'reprovada']
  ]) {
    const {fhd}=measure((i,r,o)=>{if(i>=44&&i<60) change(r,o)}).result()
    assert.equal(fhd.status,expected,String(change))
  }
})

test('fila crescente com 60 saídas por segundo não encobre atraso acumulado',()=>{
  const result=measure((i,r,o)=>{o.delay=i*2}).result()
  assert.equal(result.fhd.status,'reprovada')
  assert.ok(result.diagnostics.maxLagGrowthMs>=350)
})

test('pausa na saída mesmo se a janela mantém a média; aquecimento não substitui o minuto',()=>{
  const gap=i=>measure((j,r,o)=>{if(i===j)o.rate=0}).result()
  assert.equal(gap(45).fhd.status,'reprovada')
  assert.equal(gap(5).fhd.status,'aprovada')
})

test('sem amostras: métricas de mídia e pulsos indisponíveis são nulas',()=>{
  const m=lab.collector()
  assert.equal(m.result().diagnostics.decoded,null)
  assert.equal(m.sync([],[],true).pairs,null)
})
