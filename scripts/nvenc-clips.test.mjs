import test from 'node:test'
import assert from 'node:assert/strict'
import {measure, compare} from './nvenc-clips.mjs'

function clip(size) {
  return measure({streams:[{time_base:'1/15360',duration_ts:245760}],
    packets:Array.from({length:480},(_,i)=>({pts:i*512,duration:512,size:String(size)}))})
}

test('compara payload dos recortes, inclusive limite de 5%',()=>{
  const a=clip(40000)
  assert.deepEqual(a,{bytes:19200000,seconds:16,mbps:9.6})
  assert.doesNotThrow(()=>compare(a,clip(42000)))
  assert.throws(()=>compare(a,clip(42001)),/5%/)
  assert.throws(()=>compare(clip(42001),a),/5%/)
})
