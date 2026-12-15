// Chamado por fhd_sync_identifies_all_markers_after_real_opus. PCM só no pipe.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
globalThis.AudioWorkletProcessor=class {}
globalThis.sampleRate=48000
let Probe
globalThis.registerProcessor=(_,probe)=>{Probe=probe}
await import('./keep-fhd-worklet.mjs')
const data=readFileSync(0)
const samples=new Float32Array(data.buffer,data.byteOffset,data.length/4)
const seen=[],probe=new Probe({processorOptions:{progress:true}})
let progress
probe.port={postMessage:p=>{
  if (p.type==='progress') progress=p
  else seen.push(p)
}}
for (let pos=0;pos<samples.length;pos+=128) {
  globalThis.currentFrame=pos
  probe.process([[samples.subarray(pos,pos+128)]],[])
}
assert.equal(progress?.inputFrames,102*48000)
assert.equal(seen.length,511)
for (let i=0;i<seen.length;i++) {
  assert.equal(seen[i].id,i+1)
  const start=i*.2+((i+1)*7919%20000)/1e6
  assert.ok(Math.abs(seen[i].time-start-.0065)<.002)
}
