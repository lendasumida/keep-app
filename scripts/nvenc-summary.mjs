import {readdirSync,readFileSync} from 'node:fs'
import {join} from 'node:path'
import assert from 'node:assert/strict'
const root=process.argv[2]
for(const name of readdirSync(root).filter(n=>n.endsWith('-1'))){
  const key=name.slice(0,-2)
  const [rate,mode,fps]=key.split('-')
  const runs=[1,2,3].map(i=>JSON.parse(readFileSync(join(root,key+'-'+i,'result.json'))))
  const med=f=>runs.map(f).sort((a,b)=>a-b)[1]
  for(const r of runs){
    assert.equal(r.gaps,0)
    assert.equal(r.stream.has_b_frames,0)
    assert.deepEqual(r.idrs.map(([i])=>i),Array.from({length:60/({g1:1,g2:2}[mode]??4)},(_,i)=>i*fps*({g1:1,g2:2}[mode]??4)))
  }
  const unique=new Set(runs.map(({p95,p99,fpsReal,...rest})=>JSON.stringify(rest))).size
  console.log(key,unique,med(r=>r.mbps).toFixed(4),med(r=>r.seconds.slice(10,45).reduce((a,b)=>a+b)/35).toFixed(5),
    med(r=>r.seconds[45]).toFixed(5),Math.round(med(r=>r.recovery)),...[r=>r.peak100,r=>r.peak1,r=>r.p95,r=>r.p99].map(f=>med(f).toFixed(2)),
    med(r=>Math.max(...r.idrs.map(pair=>pair[1]))),runs[0].stream.level)
}
