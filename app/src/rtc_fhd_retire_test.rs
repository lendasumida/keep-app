//! O fechamento do WebRTC pode atrasar. A retirada da geração já deve
//! acordar o escritor e a sonda, mesmo com o transporte antigo aberto.
use super::*;

#[tokio::test]
async fn fhd_live_retire_cancels_pending_data_before_transport_close() {
    for operation in ["remove", "remove_if", "replace", "close"] {
        timeout(TIMEOUT, async {
            let (host, mut signals) = room().await;
            let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
            let epoch = start(&host, &mut viewer).await;
            assert_eq!(viewer.text().await["type"], "route_check");
            host.gate.data_pre_hold.store(true, Ordering::Release);
            host.send_video(Main, main_idr(200, 12000));
            host.gate.data_entered.notified().await;

            // O runtime tem uma thread. Sem ceder a execução, separar o
            // transporte para que close_later não mascare a falta de revogação.
            let (generation, pc) = {
                let mut peers = host.lock();
                let peer = peers.get_mut(FIRST).unwrap();
                (peer.generation, peer.pc.take().unwrap())
            };
            match operation {
                "remove" => host.remove(FIRST),
                "remove_if" => host.remove_if(FIRST, generation),
                "replace" => host.offer_to(FIRST.into()),
                "close" => host.close().await,
                _ => unreachable!(),
            }
            // A escrita normal expira em 250 ms. Ela deve terminar enquanto
            // a trava de teste continua fechada e a conexão continua viva.
            let stop = timeout(Duration::from_millis(175), viewer.text())
                .await
                .unwrap_or_else(|_| panic!("escrita sobreviveu à retirada por {operation}"));
            assert_eq!(stop["type"], "stop");
            assert_eq!(stop["epoch"], epoch);
            assert_eq!(pc.connection_state(), RTCPeerConnectionState::Connected);
            host.gate.data_release.notify_one();
            wait_for(|| host.data_kbps.load(Ordering::Acquire) == 0).await;
            assert!(viewer.messages.try_recv().is_err());
            if operation == "replace" {
                assert_ne!(host.lock()[FIRST].generation, generation);
            }
            pc.close().await.unwrap();
            viewer.pc.close().await.unwrap();
            host.close().await;
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn fhd_live_retire_only_revokes_the_current_probe_and_keeps_its_charge() {
    use futures_util::FutureExt;

    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let generation = host.lock()[FIRST].generation;
        let (residual, cancelled) = host.hold_probe_for_test(FIRST, 13000);
        host.remove_if(FIRST, generation + 1);
        assert!(cancelled.notified().now_or_never().is_none());
        assert_eq!(host.retiring_probe(&host.lock()), 0);
        host.remove_if(FIRST, generation);
        assert!(cancelled.notified().now_or_never().is_some());
        assert_eq!(host.retiring_probe(&host.lock()), 13000);
        drop(residual);
        assert_eq!(host.retiring_probe(&host.lock()), 0);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}
