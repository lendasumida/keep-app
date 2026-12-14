import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {dirname,join} from 'node:path'

export function measure({streams:[stream],packets}){
  const [num,den]=stream.time_base.split('/').map(Number)
  assert.equal(packets.length,480)
  let ticks=0, bytes=0
  for(const {pts,duration,size} of packets){
    assert.equal(pts,ticks)
    assert.equal(duration*num*30,den)
    assert.ok(Number.isSafeInteger(+size) && +size>0)
    bytes+=+size
    ticks+=duration
  }
  assert.equal(ticks,stream.duration_ts)
  const seconds=ticks*num/den
  assert.equal(seconds,16)
  return {bytes,seconds,mbps:bytes*8/seconds/1e6}
}

export function compare(a,b){
  const low=Math.min(a.bytes,b.bytes), high=Math.max(a.bytes,b.bytes)
  assert.equal(a.seconds,b.seconds)
  assert.ok(high*100<=low*105,'diferença de payload superior a 5%')
  return (high-low)*100/low
}

export function checkClips(files){
  const probe=join(dirname(process.env.KEEP_FFMPEG),'ffprobe.exe')
  const clips=files.map(file=>measure(JSON.parse(execFileSync(probe,['-v','error',
    '-select_streams','v:0','-show_entries','stream=time_base,duration_ts:packet=pts,duration,size',
    '-of','json',file]))))
  return {clips,deltaPercent:compare(...clips)}
}
