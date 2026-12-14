// Piloto + 5 símbolos FSK. Goertzel nos 8 ms centrais de cada símbolo;
// descartar tons ambíguos, truncados ou sem o CRC-6 de rtc_fhd_delivery.
const coefficients=Array.from({length:9},(_,i)=>2*Math.cos(2*Math.PI*(1000+500*i)/48000))
function tone(samples,start) {
  let first=0,second=0,index=-1
  for (const [i,c] of coefficients.entries()) {
    let a=0,b=0
    for (let j=start+96;j<start+480;j++) {
      const y=samples[j]+c*a-b
      b=a
      a=y
    }
    const power=a*a+b*b-c*a*b
    if (power>first) {
      second=first
      first=power
      index=i
    } else second=Math.max(second,power)
  }
  return first>300 && first>second*4?index:-1
}

function identify(samples) {
  if (tone(samples,0)!==0) return 'pilot'
  let word=0
  for (let i=1;i<=5;i++) {
    const t=tone(samples,i*576)
    if (t<1) return 'symbol'
    word=word*8+t-1
  }
  const id=word>>>6
  for (let bit=8;bit>=0;bit--) if (word & (64<<bit)) word^=0x43<<bit
  return id && !word?id:'crc'
}

class PulseProbe extends AudioWorkletProcessor {
  constructor(options) {
    super()
    if (options?.processorOptions?.progress) {
      this.progress={type:'progress',blocks:0,inputFrames:0,signalBlocks:0}
    }
  }
  next=0
  buffer=new Float32Array(6*576)
  used=0
  process(inputs) {
    const samples=inputs[0]?.[0]
    const progress=this.progress
    if (progress) {
      // Nó terminal, sem buffer de saída. Contabilizar apenas os blocos
      // concluídos, mesmo quando a entrada ainda não tem canais.
      this.nextProgress??=currentFrame+sampleRate
      if (currentFrame>=this.nextProgress) {
        this.port.postMessage({...progress})
        this.nextProgress=currentFrame+sampleRate
      }
      progress.blocks++
      progress.inputFrames+=samples?.length??0
    }
    let signal=false
    if (this.used && this.start+this.used!==currentFrame) this.used=0
    for (let i=0;i<(samples?.length??0);i++) {
      if (samples[i]) signal=true
      if (!this.used) {
        if (currentFrame+i<this.next || Math.abs(samples[i])<=.16) continue
        this.start=currentFrame+i
        this.next=this.start+sampleRate*.15
      }
      this.buffer[this.used++]=samples[i]
      if (this.used===this.buffer.length) {
        const result=sampleRate===48000?identify(this.buffer):'rate'
        const pulse={time:this.start/sampleRate,id:Number.isInteger(result)?result:null}
        if (progress && !pulse.id) pulse.reason=result
        this.port.postMessage(pulse)
        this.used=0
      }
    }
    if (progress && signal) progress.signalBlocks++
    return true
  }
}
registerProcessor('keep-pulse',PulseProbe)
