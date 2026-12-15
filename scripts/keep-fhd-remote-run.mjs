// Operador Windows. Sem --participantes-prontos, só faz pré-voo offline.
import {spawn,spawnSync} from 'node:child_process'
import {createHash,randomBytes} from 'node:crypto'
import {readFileSync,writeFileSync,existsSync} from 'node:fs'
import {join,resolve} from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {once} from 'node:events'
import {remoteCadence} from './keep-fhd-metrics.mjs'

const roles=['viewer','light']
const test='rtc::browser_test::delivery::dual::remote::fhd_dual_remote'
const sha=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const finite=x=>Number.isFinite(x) && x>=0
const positive=x=>Number.isSafeInteger(x) && x>0

export function interruption([first,...details]) {
  if (!first) return null
  return details.length?{...first,details}:first
}

// O Host já filtrou cada leitura. Uma por prova (~500 ms) e a última
// interrupção cabem em 550 por papel no limite de 270 s.
export function partialSeries() {
  const rows={viewer:[],light:[]}
  function add(row) {
    if (!roles.includes(row?.role)) return
    const samples=rows[row.role]
    if (samples.length>=550) samples.shift()
    samples.push(row)
  }
  return {add,rows}
}

export function verdict(reports,completed,failure=null) {
  if (failure || !completed || reports.length!==2) return 'inconclusiva'
  let failed=false
  for (const role of roles) {
    const row=reports.find(r=>r.role===role)
    const main=role==='viewer'
    if (row?.valid!==true || !positive(row.proofs) || !positive(row.peakKbps) || row.peakKbps>32000 ||
        row.commonMs?.length!==3 || !row.commonMs.every((n,i)=>positive(n) && n>=60000 && n===reports[0].commonMs?.[i]) ||
        row.windows?.length!==3 || ![row.video,row.sync].every(x=>['aprovada','reprovada'].includes(x))) return 'inconclusiva'
    const {av,senderAudio}=row
    if (!senderAudio || [senderAudio.refused,senderAudio.expired,senderAudio.writeFailed,
        senderAudio.total].some(n=>n!==0)) return 'inconclusiva'
    if (!positive(row.commonFlashes) || row.commonFlashes<182 || row.commonFlashes>511 ||
        row.commonFlashes!==reports[0].commonFlashes || row.clockFailure!==null ||
        !finite(row.maxSkewMs) || row.maxSkewMs>250 ||
        !av || !positive(av.expected) || av.expected<180 || av.expected>511 || av.pairs!==av.expected ||
        av.expected!==reports[0].av?.expected || av.expected<row.commonFlashes-2 || av.expected>row.commonFlashes ||
        [av.absent,av.duplicates,av.untimed,av.unseen,av.outside,av.audioOutside,av.unmatched,av.irregular].some(n=>n!==0) ||
        av.missingVideo!==0 || av.missingAudio!==0 || ![av.p95Ms,av.maxMs,av.driftMs].every(finite) ||
        av.p95Ms>av.maxMs) return 'inconclusiva'
    failed||=row.video==='reprovada' || row.sync==='reprovada' || av.p95Ms>100 || av.maxMs>200 || av.driftMs>50
    let observed=0,measured=0
    for (const [index,w] of row.windows.entries()) {
      if (!w || ![w.durationMs,w.observedDurationMs,w.decodedFps,w.presentedFps,w.maxPauseMs,
        w.maxAudioGapMs,w.concealedSamples].every(finite) || !Number.isSafeInteger(w.audioPacketsLost) ||
        !Number.isSafeInteger(w.audioPackets) || w.audioPackets<0 ||
        (w.audioPackets===0 && (row.video!=='reprovada' || w.maxAudioGapMs<100)) ||
        w.durationMs<60000 || w.observedDurationMs<row.commonMs[index] ||
        (main && w.durationMs!==w.observedDurationMs)) return 'inconclusiva'
      observed+=w.observedDurationMs
      measured+=w.durationMs
      failed||=w.viaOk!==true || w.width!==(main?1920:960) || w.height!==(main?1080:540) ||
        !remoteCadence(w,!main) || w.maxPauseMs>=250 || w.maxAudioGapMs>=100
    }
    if (measured>270000 || observed>270000 || (row.commonFlashes-1)*800>observed) return 'inconclusiva'
  }
  return failed?'reprovada':'aprovada'
}

function preflight(exe,expected) {
  const cf=join(process.env.TEMP,'opencode','keep-cloudflared-2026.12.0.exe')
  if (sha(cf)!=='d0e5ea55d46d0d28e5b55029f5a960b08751594634eb75e43652aeeb0082bcba' ||
      sha(exe)!==expected.toLowerCase()) throw Error()
  const list=spawnSync(exe,['--list','--ignored','--exact',test],{encoding:'utf8',windowsHide:true,timeout:5000})
  if (list.status!==0 || !list.stdout.includes(`${test}: test`)) throw Error()
  const panel=fileURLToPath(new URL('./keep-fhd-remote-panel.ps1',import.meta.url))
  if (!existsSync(panel)) throw Error()
  return {cf,panel}
}

async function session(exe,expected,output,{cf,panel}) {
  writeFileSync(output+'.started','T9',{flag:'wx'})
  if (existsSync(output)) throw Error()
  const begin=Date.now(),children=[],reports=[],failures=[]
  const partial=partialSeries()
  const finish=Promise.withResolvers()
  let stage='início',paired=false,domain,registered=false,tunnel,form,bind=false
  let exit,pairedAt,pairedMs
  // Registrar a saída na hora do evento. A limpeza também fecha processos
  // e ainda pode entregar diagnósticos pendentes do Host.
  function stop(code) {
    if (exit!==undefined) return
    exit=code
    if (code && (code!=='host.exit' || !failures.length)) failures.push({code})
    finish.resolve()
  }
  const abort=()=>stop('operator.abort')
  // Início + convites a partir do painel visível + mídia + encerramento.
  const timer=setTimeout(()=>stop('operator.timeout'),(40+360+270+10)*1000)
  const startup=setTimeout(()=>stop('operator.startup'),40000)
  const terminate=()=>{
    for (const child of children) if (child.exitCode===null && child.signalCode===null) child.kill()
  }
  process.once('exit',terminate)
  process.once('SIGINT',abort)
  process.once('SIGTERM',abort)
  function launch(file,args,options={}) {
    const child=spawn(file,args,{windowsHide:true,stdio:['pipe','ignore','pipe'],...options})
    children.push(child)
    child.on('error',abort)
    child.stdin.on('error',abort)
    return child
  }
  function listen(child,handle) {
    createInterface({input:child.stderr}).on('line',line=>{
      try {handle(line)} catch {abort()}
    })
  }
  try {
    const host=launch(exe,['--exact',test,'--ignored','--nocapture','--test-threads=1'],{
      cwd:fileURLToPath(new URL('../app/',import.meta.url)),
      env:{...process.env,KEEP_FHD_MODE:'dual',KEEP_REMOTE_SESSION:'T9',RUST_BACKTRACE:'0'}
    })
    host.once('close',code=>stop(code===0 && paired && reports.length===2?null:'host.exit'))
    listen(host,line=>{
      if (paired && line.startsWith('KEEP_PARTIAL ')) {
        partial.add(JSON.parse(line.slice('KEEP_PARTIAL '.length)))
        return
      }
      if (exit!==undefined && !line.startsWith('KEEP_FAILURE ')) return
      if (/^KEEP_BIND \d+$/.test(line) && !bind) {
        bind=true
        stage='túnel'
        const port=Number(line.slice(10))
        if (!positive(port) || port>65535) return abort()
        const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!/^TUNNEL_/i.test(k)))
        tunnel=launch(cf,['tunnel','--no-autoupdate','--metrics','127.0.0.1:0','--url',`http://127.0.0.1:${port}`],{env})
        tunnel.once('close',()=>stop('tunnel.exit'))
        listen(tunnel,log=>{
          if (exit!==undefined) return
          domain??=log.match(/https:\/\/([a-z0-9-]+\.trycloudflare\.com)(?=\s|$)/)?.[1]
          registered||=log.includes('Registered tunnel connection')
          if (!domain || !registered || form) return
          stage='painel'
          const keys=roles.map(()=>randomBytes(32).toString('hex'))
          form=launch(join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe'),
            ['-NoProfile','-STA','-ExecutionPolicy','Bypass','-File',panel],{windowsHide:false})
          form.once('close',()=>stop('panel.exit'))
          listen(form,message=>{
            if (exit!==undefined || message!=='KEEP_PANEL_VISIBLE' || stage!=='painel') return
            clearTimeout(startup)
            host.stdin.end(JSON.stringify([domain,...keys])+'\n')
            stage='convites'
            console.log('Convites disponíveis na janela Keep | Teste de rede.')
          })
          form.stdin.write(roles.map((r,i)=>`https://${domain}/#${r}.${keys[i]}`).join('\n')+'\n')
        })
      } else if (line==='KEEP_PAIRED' && form) {
        paired=true
        pairedAt=performance.now()
        form.stdin.write('paired\n')
        stage='conexão direta'
      } else if (line.startsWith('KEEP_FAILURE ') && form) {
        failures.push(JSON.parse(line.slice('KEEP_FAILURE '.length)))
        stage='interrupção'
      } else if (line.startsWith('KEEP_RESULT ') && paired) {
        reports.push(JSON.parse(line.slice(12)))
        stage='coleta'
      }
    })
    await finish.promise
    if (paired) pairedMs=Math.round(performance.now()-pairedAt)
  } finally {
    clearTimeout(startup)
    clearTimeout(timer)
    if (form?.pid && form.exitCode===null) {
      form.stdin.end()
      await Promise.race([once(form,'close').catch(()=>{}),new Promise(r=>setTimeout(r,1200))])
    }
    const closed=children.filter(c=>c.pid && c.exitCode===null && c.signalCode===null).map(c=>once(c,'close'))
    terminate()
    await Promise.allSettled(closed)
    process.removeListener('exit',terminate)
    process.removeListener('SIGINT',abort)
    process.removeListener('SIGTERM',abort)
  }
  const closed=children.every(c=>!c.pid || c.exitCode!==null || c.signalCode!==null)
  const failure=interruption(failures)
  if (failure && paired) stage='interrupção'
  const result={sha:expected,durationMs:Date.now()-begin,stage,paired,pairedMs,closed,reports,
    partial:partial.rows,failure,verdict:verdict(reports,!exit && closed,failure)}
  writeFileSync(output,JSON.stringify(result,null,2),{flag:'wx'})
  console.log({stage,paired,closed,failure,verdict:result.verdict})
  if (!closed || failure) process.exitCode=1
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  try {
    const [mode,exe,expected,output]=process.argv.slice(2)
    const config=preflight(resolve(exe),expected)
    if (mode==='--check') console.log('T9: executáveis conferidos, sem publicação')
    else if (mode==='--participantes-prontos' && output) await session(resolve(exe),expected,resolve(output),config)
    else throw Error()
  } catch {
    console.error('T9: operação interrompida. Confira o build, o utilitário e a trava de execução.')
    process.exitCode=1
  }
}
