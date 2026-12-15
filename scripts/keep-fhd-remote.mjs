import {start} from './keep-fhd-delivery.mjs'

export function invitation({host,hash,protocol}) {
  const match=/^#(viewer|light)\.([a-f0-9]{64})$/.exec(hash)
  if (!match || protocol!=='https:' || !/^[a-z0-9-]+\.trycloudflare\.com$/.test(host)) return null
  return {role:match[1],key:match[2]}
}

function setup() {
  const invite=invitation(location)
  history.replaceState(null,'','/')
  const $=s=>document.querySelector(s)
  if (!invite) return
  const mobile=invite.role==='light'
  $('h1').textContent=mobile?'Leve · 540p30':'Full HD · 1080p60'
  const instructions=$('#instructions')
  if (!window.RTCPeerConnection || !window.AudioWorkletNode || !window.AudioContext ||
      (mobile?!HTMLVideoElement.prototype.requestVideoFrameCallback:!window.VideoDecoder)) {
    instructions.textContent='Este navegador não oferece os recursos do teste. Abra o convite original no Chrome atualizado.'
    return
  }
  instructions.textContent=(mobile?'Desative o Wi-Fi e use o 4G. Reserve cerca de 80 MB de dados. ':'Use o computador conectado a outra rede. ')+
    'Quando os dois entrarem, o teste durará cerca de quatro minutos. Mantenha a página visível. Este convite vale uma vez.'
  const enter=$('#enter')
  enter.disabled=false
  enter.onclick=()=>{
    enter.disabled=true
    $('#intro').hidden=true
    $('#session').hidden=false
    let lock,ended=false
    navigator.wakeLock?.request('screen').then(l=>ended?l.release():lock=l).catch(()=>{})
    const end=failed=>{
      ended=true
      lock?.release().catch(()=>{})
      $('#note').textContent=failed?'Teste interrompido. Avise quem enviou o convite.':'Medição encerrada. Você pode fechar a página.'
    }
    start(window,{...invite,end}).catch(()=>end(true))
  }
}
if (typeof window!=='undefined') setup()
