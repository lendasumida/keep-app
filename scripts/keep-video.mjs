import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, statfsSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const median = values => {
  const a = [...values].sort((a,b) => a-b)
  return (a[Math.floor(a.length/2)] + a[Math.floor((a.length-1)/2)]) / 2
}

export function recoveryMs(frames, stopMs, threshold) {
  const step = median(frames.slice(1).map((f,i) => f.ms - frames[i].ms))
  let start, prev
  for (const {ms, ssim} of frames) {
    if (ms < stopMs || !(ssim >= threshold) || ms - prev > step * 1.5) start = undefined
    prev = ms
    if (ms < stopMs || !(ssim >= threshold)) continue
    start ??= ms
    if (ms - start >= 500 - 1e-6) return start - stopMs
  }
  return null
}

const clips = ['sombras-24','panorama-30','movimento-60','parada-60']
const ff = process.env.KEEP_FFMPEG
const common = ['-nostdin','-v','error','-y']
const raw = ['-c:v','rawvideo','-threads','1','-pix_fmt','nv12']
const hash = ['-map','[hash]', ...raw, '-f','hash','-hash','sha256']

function source(scene, fps) {
  const still = scene === clips[3]
  const overlay = [
    "drawtext=fontfile=Arial.ttf:text='Keep  Legenda sobre sombras':fontsize=42:fontcolor=white:shadowx=3:shadowy=3:x=500:y=960",
    '', 'noise=alls=6:allf=t+u:all_seed=17600',''
  ][clips.indexOf(scene)]
  const graph = [
    `fps=${fps}`, `trim=end_frame=${still ? 1 : fps*35}`,
    'scale=1920:1080:in_color_matrix=bt709:out_color_matrix=bt709:in_range=tv:out_range=tv',
    overlay, `tpad=start_mode=clone:start=${10*fps}:stop_mode=clone:stop=${still ? 50*fps-1 : 15*fps}`,
    `setpts=N/(${fps}*TB)`,
    "drawbox=x=8:y=8:w=48:h=48:color=white:t=fill:enable='lt(t,0.1)'",
    'format=nv12','split[ref][hash]'
  ].filter(Boolean).join(',').replace('Arial.ttf', "C\\\\:/Windows/Fonts/arial.ttf")
  return [...common,'-threads','4','-i',resolve(process.env.KEEP_CLIPS,scene+'.mp4'),
    '-filter_complex_threads','2','-filter_complex',`[0:v]${graph}`]
}

function summarize(dir, fps) {
  const read = file => readFileSync(join(dir,file),'utf8').trim()
  const [encoder,...lines] = read('frames.csv').split(/\r?\n/)
  const input = [], frames = []
  for (const line of lines) {
    const [kind,i,time,size,idr,us] = line.split(',')
    if (kind === 'in') input.push(+time)
    else {
      assert.ok(Math.abs(+time - i*1e9/fps) < 101 && +i > (frames.at(-1)?.i ?? -1))
      frames.push({i:+i,ms:i*1000/fps,size:+size,idr:idr==='true',us:+us})
    }
  }
  assert.equal(input.length,60*fps)
  const gaps = input.length-frames.length
  const scores = Array.from(read('ssim.log').matchAll(/All:([\d.]+)/g),m => +m[1])
  assert.equal(scores.length,frames.length)
  assert.equal(read('check.sha'),read('source.sha'))
  const sha = read('source.sha')
  if (gaps) return {encoder,sha,gaps,invalid:'PTS ausentes'}
  frames.forEach((f,i) => f.ssim = scores[i])
  const tail = scores.slice(-5*fps)
  const center = median(tail)
  const threshold = center - Math.max(.001,2*median(tail.map(s => Math.abs(s-center))))
  const sum = a => a.reduce((x,y) => x+y,0)
  const seconds = Array.from({length:60},(_,i) => sum(scores.slice(i*fps,(i+1)*fps))/fps)
  const ids = frames.filter(f => f.idr)
  const peak = n => Math.max(...frames.map((_,i) =>
    sum(frames.slice(i,i+n).map(f => f.size))*8*fps/n/1e6))
  const latency = frames.map(f => f.us).sort((a,b) => a-b)
  const pct = p => latency[Math.ceil(p*latency.length)-1]/1000
  return {encoder,sha,gaps,seconds,threshold,recovery:recoveryMs(frames,45000,threshold),
    nextIdr:ids.find(f => f.ms>=45000)?.ms - 45000 || (ids.some(f => f.ms===45000) ? 0 : null),
    idrs:ids.map(f => [f.i,f.size]),p95:pct(.95),p99:pct(.99),peak100:peak(fps/10),peak1:peak(fps),
    fpsReal:(input.length-1)*1e6/(input.at(-1)-input[0]),mbps:sum(frames.map(f=>f.size))*8/60e6}
}

export function collect(dir, scene, fps, inspect) {
  mkdirSync(dirname(dir),{recursive:true})
  mkdirSync(dir)
  const {bavail,bsize} = statfsSync(dir)
  assert.ok(bavail*bsize > 2e9,'menos de 2 GB livres')
  const src = source(scene,fps)
  const args = [...src,'-map','[ref]',...raw,'-f','rawvideo','pipe:1',...hash,'source.sha']
  const local = join(dir,`local-${process.pid}-${Date.now()}`)
  mkdirSync(local)
  const run = args => execFileSync(ff,args,{cwd:dir,stdio:'inherit'})
  try {
    run([...common,'-f','lavfi','-i','sine=f=1000:r=48000:d=0.1','-af','apad','-t','60','marker.flac'])
    execFileSync('cargo',['test','-j','2','--release','--lib','bench_motion_recovery','--','--ignored','--nocapture'],
      {cwd:'app',stdio:'inherit',env:{...process.env,LOCALAPPDATA:local,KEEP_SOURCE:JSON.stringify(args),
        KEEP_PASS:dir,KEEP_FPS:String(fps)}})
    const stream = inspect?.(dir)
    run([...src.slice(0,-2),'-r',String(fps),'-xerror','-i','out.h264','-filter_complex',
      `${src.at(-1)};[1:v]settb=1/${fps},setpts=N,format=yuv420p[dec];[ref]settb=1/${fps},format=yuv420p[orig];[dec][orig]ssim=stats_file=ssim.log:shortest=1[v]`,
      '-map','[v]','-f','null','-',...hash,'check.sha'])
    const result = summarize(dir,fps)
    if (stream) result.stream = stream
    writeFileSync(join(dir,'tmp.json'),JSON.stringify(result))
    renameSync(join(dir,'tmp.json'),join(dir,'result.json'))
    rmSync(join(dir,'out.h264'),{force:true})
    return result
  } finally {
    rmSync(local,{recursive:true,force:true})
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = resolve(process.argv[2])
  for (const fps of [60,30]) for (const scene of clips) {
    let sha
    for (let r=1;r<=3;r++) {
      const dir = join(root,`${scene}-${fps}-${r}`)
      const file = join(dir,'result.json')
      const res = existsSync(file) ? JSON.parse(readFileSync(file)) : collect(dir,scene,fps)
      sha ??= res.sha
      assert.equal(res.sha,sha)
      console.log(dir,res.invalid ?? res.recovery,res.fpsReal)
    }
  }
}
