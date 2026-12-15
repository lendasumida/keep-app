use super::*;
use crate::audio::{CHANNELS, FRAME_LEN, opus::OpusEncoder};

#[path = "rtc_fhd_dual.rs"]
mod dual;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "T7: uma sessão de dados autorizada em Chromium local"]
async fn fhd_delivery_local() {
    assert!(std::env::var("KEEP_FHD_MODE").as_deref() == Ok("data"), "T7: somente data");
    let start = Instant::now();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    eprintln!("Bancada local: porta {}", listener.local_addr().unwrap().port());
    let Ok(Ok(socket)) =
        tokio::time::timeout(Duration::from_secs(40), accept_lab(listener, Lab::Delivery)).await
    else {
        panic!("sem sessão local");
    };
    let reason = session(socket, Duration::from_secs(285).saturating_sub(start.elapsed())).await;
    eprintln!("Bancada: {reason}");
    assert_eq!(reason, "coleta concluída");
}

async fn session(mut socket: Socket, limit: Duration) -> &'static str {
    let mut running = None;
    let result = tokio::time::timeout(limit, async {
        let Ok(first) = tokio::time::timeout(Duration::from_secs(10), socket.next()).await else {
            return Ok("limite de tempo");
        };
        let Some(Ok(Message::Text(text))) = first else {
            return Ok("início inválido");
        };
        let msg: Value = serde_json::from_str(&text)?;
        if msg["type"] == "stop" {
            return Ok(stop_reason(&msg["reason"]));
        }
        if msg["type"] != "start" {
            return Ok("início inválido");
        }
        let Ok((bench, signals)) = Bench::start_mode(OfferCase::R3, 60, true).await else {
            return Ok("falha ao iniciar pipeline ou Host");
        };
        let bench = running.insert(bench);
        drive(bench, &mut socket, signals).await
    })
    .await;
    let reason = match result {
        Ok(Ok(reason)) => reason,
        Ok(Err(_)) => "falha de transporte ou sinalização",
        Err(_) => "limite de tempo",
    };
    if let Some(bench) = &running {
        let generation = bench.host.lock().get(VIEWER).map(|p| p.generation);
        if let Some(generation) = generation {
            bench.host.revoke_t7(VIEWER, generation);
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ =
            socket.send(Message::text(json!({"type":"stop","reason":reason}).to_string())).await;
        let _ = socket.close(None).await;
    })
    .await;
    if let Some(bench) = running {
        bench.host.close().await;
        // O Drop do pipeline espera a thread do driver. Limitar também essa espera.
        let (done, wait) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            drop(bench);
            let _ = done.send(());
        });
        if !matches!(tokio::time::timeout(Duration::from_secs(5), wait).await, Ok(Ok(()))) {
            return "falha ao encerrar pipeline";
        }
    }
    reason
}

fn embedded(sdp: &Value) -> bool {
    sdp["sdp"].as_str().is_none_or(|s| {
        s.lines().any(|l| l.trim().to_ascii_lowercase().starts_with("a=candidate:"))
    })
}

async fn send(socket: &mut Socket, event: Value) -> Result<()> {
    socket.send(Message::text(event.to_string())).await?;
    Ok(())
}

async fn drive(
    bench: &Bench,
    socket: &mut Socket,
    mut signals: mpsc::UnboundedReceiver<Value>,
) -> Result<&'static str> {
    let feedback = bench.feedback();
    tokio::pin!(feedback);
    let mut encoder = OpusEncoder::new()?;
    let start = Instant::now();
    // Um bloco inteiro de passado: a posição do pulso dentro dele já é conhecida.
    let mut audio = tokio::time::interval_at(
        (start + FRAME_DURATION + Duration::from_millis(4)).into(),
        FRAME_DURATION,
    );
    let mut at = Duration::ZERO;
    let mut dropped = 0u32;
    let mut marker = 0u16;
    let mut onset = None;
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.tick().await;
    let mut offered = false;
    let mut answered = false;
    let mut host_port = None;
    let mut receiver_port = None;
    let mut checks = 0u32;
    let mut proofs = 0u32;
    let mut filtered = 0u32;
    loop {
        tokio::select! {
            _=audio.tick()=>{
                let begin=start+at;
                if begin.elapsed()>Duration::from_millis(250) {return Ok("relógio de áudio interrompido")}
                if let Some((time,pts,_))=bench.pipeline.control.status().flash
                    && time>=begin && time<begin+FRAME_DURATION {
                    marker+=1;
                    anyhow::ensure!(marker<=511);
                    onset=Some(time);
                    send(socket,json!({"type":"flash","ptsUs":pts.as_micros(),"id":marker})).await?;
                }
                let pcm=pulse(begin,onset,marker);
                if !bench.host.offer_audio(encoder.encode(&pcm)?.into(),at,Instant::now()) {dropped+=1}
                at+=FRAME_DURATION;
            }
            _=&mut feedback=>return Ok("falha do encoder"),
            _=tick.tick()=>{
                let mut pair=false;
                if answered && let Some(port)=host_port {
                    let Ok((verified,check))=bench.host.t7_check(VIEWER,port,receiver_port).await else {
                        return Ok("par local recusado")
                    };
                    pair=verified;
                    if let Some(check)=check {
                        send(socket,check).await?;
                        checks+=1;
                    }
                }
                if !pair && (proofs>0 || start.elapsed()>Duration::from_secs(20)) {
                    return Ok("sem par local confirmado")
                }
                let mut state=bench.state()?;
                let status=bench.pipeline.control.status();
                state["localPair"]=json!(pair);
                state["iceChecks"]=json!(checks);
                state["iceProofs"]=json!(proofs);
                state["iceFiltered"]=json!(filtered);
                state["hardware"]=json!(status.hardware);
                state["encoded"]=json!(status.frames);
                state["sourceDrops"]=json!(status.dropped_frames);
                state["audioDrops"]=json!(dropped);
                send(socket,state).await?;
            }
            Some(msg)=signals.recv()=>{
                let data=&msg["data"];
                if data["sdp"].is_object(){
                    anyhow::ensure!(!offered && !embedded(&data["sdp"]));
                    offered=true;
                    send(socket,json!({"type":"offer","sdp":data["sdp"]})).await?;
                }else if host_port.is_none() && let Some(port)=data["candidate"]["candidate"].as_str().and_then(local_port){
                    host_port=Some(port);
                    send(socket,json!({"type":"candidate","candidate":data["candidate"]})).await?;
                }else if data["candidate"].is_object(){
                    filtered+=1;
                }
            }
            incoming=socket.next()=>{
                let Some(Ok(Message::Text(text)))=incoming else {return Ok("sinalização interrompida")};
                let msg:Value=serde_json::from_str(&text)?;
                match msg["type"].as_str(){
                    Some("stop")=>return Ok(stop_reason(&msg["reason"])),
                    Some("answer") if offered && !answered && msg["sdp"]["type"]=="answer" && !embedded(&msg["sdp"])=>{
                        bench.host.handle_signal(VIEWER,json!({"sdp":msg["sdp"]})).await;
                        connection(&bench.host)?;
                        answered=true;
                    }
                    Some("candidate") if answered && receiver_port.is_none() && checks==0=>{
                        let ice:RTCIceCandidateInit=serde_json::from_value(msg["candidate"].clone())?;
                        receiver_port=local_port(&ice.candidate);
                        if apply_local(&bench.host,ice).await.is_err() {return Ok("candidato local não confirmado")}
                        send(socket,json!({"type":"applied"})).await?;
                    }
                    Some("proof") if answered=>{
                        if !bench.host.t7_reply(VIEWER,&msg).await {return Ok("prova local recusada")}
                        proofs+=1;
                    }
                    _=>return Ok("sinal inválido"),
                }
            }
        }
    }
}

#[tokio::test]
async fn fhd_sync_stop_binary_and_deadline_before_hardware() {
    for (msg, expected) in [
        (
            Some(Message::text(r#"{"type":"stop","reason":"probe"}"#)),
            "falha de negociação ou estatísticas",
        ),
        (Some(Message::binary(vec![1])), "início inválido"),
        (None, "limite de tempo"),
    ] {
        let (server, mut client) = b1_sockets().await;
        if let Some(msg) = msg {
            client.send(msg).await.unwrap()
        }
        assert_eq!(session(server, Duration::from_millis(100)).await, expected);
        let Some(Ok(Message::Text(text))) = client.next().await else { panic!("sem encerramento") };
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"type":"stop","reason":expected})
        );
        assert!(matches!(client.next().await, Some(Ok(Message::Close(_)))));
    }
}

// Piloto de 1 kHz, depois cinco símbolos FSK de 12 ms: ID único de 9 bits
// e CRC-6 (x^6 + x + 1), do mais significativo para o menos significativo.
fn pulse(start: Instant, flash: Option<Instant>, id: u16) -> [f32; FRAME_LEN] {
    let mut frame = [0.; FRAME_LEN];
    let Some(at) = flash else { return frame };
    if at >= start + FRAME_DURATION || at + Duration::from_millis(72) <= start {
        return frame;
    }
    let mut crc = id << 6;
    for bit in (0..9).rev() {
        if crc & (64 << bit) != 0 {
            crc ^= 0x43 << bit;
        }
    }
    let word = (id << 6) | crc;
    for (i, pair) in frame.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
        let t = start + Duration::from_secs_f64(i as f64 / 48_000.);
        if let Some(age) = t.checked_duration_since(at)
            && age < Duration::from_millis(72)
        {
            let symbol = age.as_millis() / 12;
            let hz = if symbol == 0 {
                1000.
            } else {
                1500. + 500. * f32::from((word >> ((5 - symbol) * 3)) & 7)
            };
            pair.fill(0.55 * (age.as_secs_f32() * hz * std::f32::consts::TAU).sin());
        }
    }
    frame
}

#[test]
fn fhd_sync_identifies_all_markers_after_real_opus() -> Result<()> {
    use opusic_sys as ffi;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut encoder = OpusEncoder::new()?;
    let mut error = 0;
    let decoder = unsafe { ffi::opus_decoder_create(48000, 2, &mut error) };
    assert!(!decoder.is_null() && error == ffi::OPUS_OK);
    let mut child = Command::new("node")
        .arg("../scripts/keep-fhd-opus-check.mjs")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let start = Instant::now();
    for id in 1..=511_u16 {
        let flash = start + Duration::from_micros(u64::from(id) * 7919 % 20000);
        for n in 0..10 {
            let pcm = pulse(start + FRAME_DURATION * n, Some(flash), id);
            let packet = encoder.encode(&pcm)?;
            let mut decoded = [0.; FRAME_LEN];
            let count = unsafe {
                ffi::opus_decode_float(
                    decoder,
                    packet.as_ptr(),
                    packet.len() as i32,
                    decoded.as_mut_ptr(),
                    960,
                    0,
                )
            };
            assert_eq!(count, 960);
            let mono: Vec<_> =
                decoded.as_chunks::<CHANNELS>().0.iter().flat_map(|p| p[0].to_le_bytes()).collect();
            input.write_all(&mono)?;
        }
    }
    unsafe { ffi::opus_decoder_destroy(decoder) };
    drop(input);
    assert!(child.wait()?.success());
    Ok(())
}

fn local_port(line: &str) -> Option<u16> {
    let f: Vec<_> = line.split_ascii_whitespace().collect();
    if line.contains(['\r', '\n'])
        || f.len() < 8
        || !f[0].starts_with("candidate:")
        || f[1] != "1"
        || !f[2].eq_ignore_ascii_case("udp")
        || f[4] != "127.0.0.1"
        || f[6..8] != ["typ", "host"]
    {
        return None;
    }
    f[5].parse().ok().filter(|&port| port != 0)
}

fn connection(host: &Host) -> Result<Arc<RTCPeerConnection>> {
    viewer_connection(host, VIEWER)
}

fn viewer_connection(host: &Host, viewer: &str) -> Result<Arc<RTCPeerConnection>> {
    host.lock()
        .get(viewer)
        .filter(|p| p.answered)
        .and_then(|p| p.pc.clone())
        .ok_or_else(|| anyhow::anyhow!("sem resposta"))
}

pub(super) async fn apply_local(host: &Host, ice: RTCIceCandidateInit) -> Result<()> {
    apply_for(host, VIEWER, ice).await
}

async fn apply_for(host: &Host, viewer: &str, ice: RTCIceCandidateInit) -> Result<()> {
    use webrtc::{
        ice::{candidate::CandidateType, network_type::NetworkType},
        stats::StatsReportType,
    };
    let port = local_port(&ice.candidate).ok_or_else(|| anyhow::anyhow!("candidato recusado"))?;
    let pc = viewer_connection(host, viewer)?;
    pc.add_ice_candidate(ice).await?;
    // O agente 0.17.3 agenda a inserção em outra tarefa. Esperar a aplicação,
    // não apenas o retorno de add_ice_candidate, antes de liberar o trickle.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if pc.get_stats().await.reports.values().any(|report| {
                matches!(report,StatsReportType::RemoteCandidate(c)
                    if c.candidate_type==CandidateType::Host && c.network_type==NetworkType::Udp4
                    && c.port==port && c.ip=="127.0.0.1" && !c.deleted)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

pub(super) async fn confirmed_pair(host: &Host) -> Result<bool> {
    let pair =
        connection(host)?.dtls_transport().ice_transport().get_selected_candidate_pair().await;
    let Some(pair) = pair else { return Ok(false) };
    anyhow::ensure!(
        fhd_lab::loopback(&pair)
            && [&pair.local, &pair.remote].iter().all(|c| c.address == "127.0.0.1"
                && c.protocol == webrtc::ice_transport::ice_protocol::RTCIceProtocol::Udp)
    );
    Ok(true)
}

#[test]
fn fhd_sync_opus_uses_measured_flash_across_block_boundary() -> Result<()> {
    let start = Instant::now();
    let flash = Some(start + Duration::from_micros(19_500));
    let first = pulse(start, flash, 1);
    let second = pulse(start + FRAME_DURATION, flash, 1);
    assert!(first[..936 * CHANNELS].iter().all(|&v| v == 0.));
    assert!(first[936 * CHANNELS..].iter().any(|v| v.abs() > 0.3));
    assert!(second[..96].iter().any(|v| v.abs() > 0.3));
    assert!(second.as_chunks::<CHANNELS>().0.iter().all(|p| p[0] == p[1]));
    assert_eq!(pulse(start, None, 0), [0.; FRAME_LEN]);
    assert_eq!(pulse(start + FRAME_DURATION * 5, flash, 1), [0.; FRAME_LEN]);
    let mut encoder = OpusEncoder::new()?;
    for pcm in [first, second] {
        assert!(!encoder.encode(&pcm)?.is_empty());
    }
    Ok(())
}

#[test]
fn fhd_sync_reject_nonlocal_nonhost_and_ambiguous_ice() {
    let line = "candidate:1 1 UDP 1 127.0.0.1 1234 typ host";
    assert_eq!(local_port(line), Some(1234));
    for invalid in [
        line.replace("UDP", "tcp"),
        line.replace("host", "prflx"),
        line.replace("127.0.0.1", "host.local"),
        line.replace("127.0.0.1", "::1"),
        line.replace("127.0.0.1", "192.0.2.1"),
        line.replace("1234", "0"),
        format!("{line}\r\n{line}"),
    ] {
        assert_eq!(local_port(&invalid), None);
    }
}
