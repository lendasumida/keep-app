import {collect} from './keep-video.mjs'
import {checkClips} from './nvenc-clips.mjs'
import {execFileSync} from 'node:child_process'
import {join,dirname,resolve} from 'node:path'
import {readFileSync,existsSync,mkdirSync,renameSync,writeFileSync} from 'node:fs'
import {randomInt} from 'node:crypto'
import assert from 'node:assert/strict'

function inspect(dir){
  const probe=join(dirname(process.env.KEEP_FFMPEG),'ffprobe.exe')
  const [stream]=JSON.parse(execFileSync(probe,['-v','error','-show_entries',
    'stream=profile,level,width,height,has_b_frames,pix_fmt','-of','json','out.h264'],{cwd:dir})).streams
  assert.equal(stream.has_b_frames,0)
  assert.match(stream.profile,/Baseline/)
  return stream
}

const [root,rate,...modes]=process.argv.slice(2)
if(rate==='check-blind'){
  console.log(checkClips(['A','B'].map(id=>resolve(root,'ab',id+'.mp4'))))
  process.exit(0)
}
assert.ok(['8000','10000','15000','20000'].includes(rate) && modes.length)
process.env.KEEP_BENCH_KBPS=rate
// Nova coleta fora das estatísticas. Guardar chave separada, sem imprimir a ordem.
if (modes[0]==='blind'){
  assert.equal(rate,'10000')
  const pair=['mf','b500']
  const video=resolve(root,'ab')
  mkdirSync(root,{recursive:true})
  mkdirSync(video)
  for(const mode of pair){
    if(mode==='mf') delete process.env.KEEP_NV
    else process.env.KEEP_NV=mode
    const dir=resolve(root,mode)
    const res=collect(dir,'movimento-60',30,d=>{
      const stream=inspect(d)
      execFileSync(process.env.KEEP_FFMPEG,['-v','error','-r','30','-i','out.h264',
        '-ss','40','-t','16','-c:v','copy','clip.mp4'],{cwd:d})
      return stream
    })
    assert.equal(res.gaps,0)
    assert.ok(res.mbps>=9.5 && res.mbps<=10)
    assert.equal(res.sha,'SHA256=b92528dedf5dd333911cfb0ae0fa3afdced3f047393edab76a3652e246f986ed')
  }
  checkClips(pair.map(mode=>resolve(root,mode,'clip.mp4')))
  if(randomInt(2)) pair.reverse()
  writeFileSync(resolve(root,'chave.json'),JSON.stringify({A:pair[0],B:pair[1]}))
  pair.forEach((mode,i)=>renameSync(resolve(root,mode,'clip.mp4'),join(video,'AB'[i]+'.mp4')))
  process.exit(0)
}
for(const mode of modes) for(const fps of [60,30]) for(let r=1;r<=3;r++){
  if(mode==='mf') delete process.env.KEEP_NV
  else process.env.KEEP_NV=mode
  const dir=resolve(root,`${rate}-${mode}-${fps}-${r}`)
  const file=join(dir,'result.json')
  const result=existsSync(file)?JSON.parse(readFileSync(file)):collect(dir,'movimento-60',fps,inspect)
  assert.equal(result.gaps,0)
  assert.equal(result.sha,'SHA256='+(fps===60?'5c75d8e8d813f14412dcee1d1a19dd8d9d386a9fc8807436c751c79ed01aac58':'b92528dedf5dd333911cfb0ae0fa3afdced3f047393edab76a3652e246f986ed'))
  console.log(dir,result.encoder,result.mbps,result.recovery,result.stream)
}
