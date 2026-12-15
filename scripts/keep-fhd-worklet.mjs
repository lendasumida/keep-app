// Piloto + 5 símbolos FSK. Goertzel nos 8 ms centrais de cada símbolo;
// descartar tons ambíguos, truncados ou sem o CRC-6 de rtc_fhd_delivery.
const coefficients=Array.from({length:9},(_,i)=>2*Math.cos(2*Math.PI*(1000+500*i)/48000))
function tone(samples,start,floor) {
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
  return first>floor && first>second*4?index:-1
}

function identify(samples,floor) {
  if (tone(samples,0,floor)!==0) return 'pilot'
  let word=0
  for (let i=1;i<=5;i++) {
    const t=tone(samples,i*576,floor)
    if (t<1) return 'symbol'
    word=word*8+t-1
  }
  const id=word>>>6
  for (let bit=8;bit>=0;bit--) if (word & (64<<bit)) word^=0x43<<bit
  return id && !word?id:'crc'
}

// Somente a bancada Edge usa uma saída e o sinal contínuo conhecido de
// 375 Hz. Uma interrupção da portadora não é uma contagem de pacotes ou PLC.
const pilotFloor=.0005
// A senoide de pico 0,003 passa no máximo sete amostras consecutivas
// abaixo do limiar por cruzamento, a 375 Hz e 48 kHz.
const pilotStep=2*Math.PI*375/48000
const crossingAngle=Math.asin(pilotFloor/.003)
const crossingSamples=Math.ceil(2*crossingAngle/pilotStep)
// |sen(x+h)-sen(x)| = 2 sen(h/2) |cos(x+h/2)|. Aceitar a inclinação
// possível junto ao zero com folga para o arredondamento em Float32.
const maxStep=2*.003*Math.sin(pilotStep/2)
const minStep=maxStep*Math.cos(crossingAngle+pilotStep/2)
function crossing(samples,from,to) {
  for (let i=from;i<to;i++) {
    const delta=Math.abs(samples[i+1]-samples[i])
    if (delta<minStep-1e-9 || delta>maxStep+1e-9) return false
  }
  return true
}
class EdgePlayout {
  constructor(port) {
    this.port=port
    port.onmessage=({data})=>{
      if (data?.type!=='finish') return
      this.flush()
      this.done=true
      port.postMessage({type:'done'})
    }
  }
  flush(continueRendering=false) {
    const batch=this.batch
    if (!batch) return
    this.batch=null
    // A decisão sobre o último fragmento requer apenas o bloco seguinte.
    // Carregar seus índices sem atrasar o lote nem armazenar amostras.
    if (continueRendering && this.tail) {
      const {start,end}=this.tail
      batch.untilFrame=start
      batch.inputFrames-=end-start
      this.batch={type:'render',fromFrame:start,untilFrame:end,
        inputFrames:end-start,spans:[],invalid:false}
    } else this.discardTail(batch)
    this.port.postMessage(batch)
  }
  // O detector RMS pode incluir parte de uma pausa no bloco vizinho
  // com sinal. Conservar só os limites do resíduo e o tamanho do bloco.
  weak(batch,start,end,size) {
    const ranges=batch.weak??=[]
    const last=ranges.at(-1)
    if (last?.[1]===start && last[2]===size) last[1]=end
    else ranges.push([start,end,size])
  }
  discardTail(batch) {
    if (this.tail) this.weak(batch,this.tail.start,this.tail.end,this.tail.size)
    this.tail=null
  }
  signal(batch,first,until,energy,length) {
    let start=currentFrame+first
    const end=currentFrame+until
    // Um fragmento de senoide junto à pausa pode ficar sozinho abaixo
    // do limiar. Só o aceitar se encostar num trecho com energia suficiente.
    const strong=energy>(until-first)*pilotFloor**2
    if (strong && this.tail?.end===start) {
      start=this.tail.start
      this.tail=null
    } else this.discardTail(batch)
    if (!strong && !(until<length && this.signalEnd===start)) {
      if (first>0 && until===length) this.tail={start,end,size:length}
      else this.weak(batch,start,end,length)
      return
    }
    // Um zero entre dois trechos confirmados pode ser o cruzamento
    // natural da onda. Nunca prolongar o sinal sobre a borda de uma pausa.
    if (this.signalEnd===start-1 && this.signalEnd>=batch.fromFrame) start--
    const last=batch.spans.at(-1)
    if (last?.[1]===start) last[1]=end
    else batch.spans.push([start,end])
    this.signalEnd=end
  }
  render(samples,length) {
    if (this.done || !length) return
    const batch=this.batch??={type:'render',fromFrame:currentFrame,untilFrame:currentFrame,
      inputFrames:0,spans:[],invalid:false}
    if (batch.untilFrame!==currentFrame) batch.invalid=true
    batch.untilFrame=currentFrame+length
    if (samples?.length===length && samples.every(Number.isFinite)) {
      batch.inputFrames+=samples.length
      for (let i=0;i<length;) {
        while (i<length && samples[i]===0) i++
        let first=i
        while (i<length && samples[i]!==0) i++
        if (first===i) break
        // Um prefixo ou sufixo de resíduo junto ao silêncio pode ficar
        // escondido no RMS do sinal forte. Separar essas bordas antes de
        // calcular a energia, sem recortar os cruzamentos da portadora.
        let start=first,end=i
        while (start<i && Math.abs(samples[start])<=pilotFloor) start++
        while (end>start && Math.abs(samples[end-1])<=pilotFloor) end--
        const besideZero=first>0 || (start===i && i<length)
        if (start-first>crossingSamples ||
            (besideZero && !crossing(samples,first,Math.min(start,i-1)))) {
          this.discardTail(batch)
          this.weak(batch,currentFrame+first,currentFrame+start,length)
          first=start
        }
        if (i-end<=crossingSamples && (i===length || crossing(samples,Math.max(first,end-1),i-1))) end=i
        if (first<end) {
          let energy=0
          for (let j=first;j<end;j++) energy+=samples[j]*samples[j]
          this.signal(batch,first,end,energy,length)
        }
        if (end<i) this.weak(batch,currentFrame+end,currentFrame+i,length)
      }
    } else if (samples?.length) batch.invalid=true
    if (this.tail?.end!==batch.untilFrame) this.discardTail(batch)
    if (batch.untilFrame-batch.fromFrame>=sampleRate/4) this.flush(true)
  }
}

class PulseProbe extends AudioWorkletProcessor {
  constructor(options) {
    super()
    if (options?.processorOptions?.edgeAv===true) this.edge=new EdgePlayout(this.port)
    if (options?.processorOptions?.progress) {
      this.progress={type:'progress',blocks:0,inputFrames:0,signalBlocks:0}
    }
  }
  next=0
  buffer=new Float32Array(6*576)
  used=0
  process(inputs,outputs) {
    const samples=inputs[0]?.[0]
    if (this.edge) {
      // A bancada mede a entrega ao worklet. Nunca repasse o sinal à saída,
      // mesmo na cauda ou durante uma falha de captura do relógio.
      for (const bus of outputs??[]) for (const channel of bus) channel.fill(0)
      this.edge.render(samples,outputs?.[0]?.[0]?.length)
    }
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
        if (currentFrame+i<this.next || Math.abs(samples[i])<=(this.edge ? .008 : .16)) continue
        this.start=currentFrame+i
        this.next=this.start+sampleRate*.15
      }
      this.buffer[this.used++]=samples[i]
      if (this.used===this.buffer.length) {
        const result=sampleRate===48000?identify(this.buffer,this.edge?1:300):'rate'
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
