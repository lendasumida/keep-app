# Fluidez e nitidez do Keep — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Reduzir blocos e pausas em filmes e movimento, entregando 1080p60 quando possível e preservando a resolução do principal sob restrição sustentada.

**Architecture:** Manter captura compartilhada, dois perfis e filas por espectador. Corrigir primeiro as interrupções e a leitura dos sinais de rede; só então calibrar FPS e testar opções de compressão contra uma referência repetível.

**Tech Stack:** Rust MSVC, Tokio, webrtc-rs, D3D11, Media Foundation, H.264, Chromium e Firefox móvel.

**Spec:** [Desenho aprovado](../specs/2026-12-11-video-fluidez-nitidez-design.md)

## Global Constraints

- Worktree `keep-app-ajustes-interface`, branch `ajustes-interface`, sem commit. Preservar alterações locais; não tocar em `bitrate-upload` nem no `/share`.
- Manter áudio, cadência constante em repouso, resolução escolhida, orçamento agregado de vídeo de 32.000 kbps, TURN de 8.000 kbps e leve por hardware até 960×540 a 30 FPS, início em 1.500 kbps e liberação após 30 s sem demanda.
- Sem terceiro perfil, classificador de cenas ou AV1. High é experimento condicionado à compatibilidade.
- Executar comandos Rust em `app/`. Usar o CMake do Visual Studio e um `LOCALAPPDATA` temporário distinto por processo de testes; restaurar o original antes de abrir o Keep.
- Após cada tarefa, registrar evidências e obter revisão independente por subagente antes de avançar. Usar `git diff --check` e `git status --short` como pontos de controle, sem limpar o worktree.

## Review Focus

1. IDRs do leve sempre atrasados: não congelar nem retroceder o relógio.
2. Um receptor bloqueado não deve causar uma sequência de IDRs para os demais.
3. Silêncio de RTCP não equivale a novos relatos de perda.
4. Trocar manualmente de 60 para 30 FPS durante recuperação invalida a janela anterior.
5. Um celular que entra depois do início deve conseguir decodificar ambos os perfis.

---

## Mapa dos arquivos

| Arquivo | Responsabilidade |
|---|---|
| `docs/superpowers/plans/2026-12-11-video-medicoes.md` (criar na execução) | Referência, resultados por versão e decisões |
| `app/src/rtc.rs`, `app/src/rtc_quality_test.rs` | Estado por receptor, pedidos de IDR, RTCP e provas RTP |
| `app/src/bitrate.rs`, `app/src/session.rs` | Controle por perfil, cadência e diagnóstico |
| `app/src/video/pipeline.rs`, `app/src/video/pipeline_light.rs` | Aplicação da cadência, recuperação e validação dos encoders |
| `app/src/video/encoder.rs`, `app/src/video/h264.rs` | Configuração experimental e inspeção do fluxo |

### Tarefa 1 — Congelar a referência

**Arquivos:** criar o registro de medições acima. **Interface:** uma linha por execução, receptor e janela de 1 s; guardar dados brutos fora do Git.

- [ ] Confirmar `git branch --show-current` → `ajustes-interface`. Registrar HEAD, estado local e hash SHA-256 do binário atual de dois perfis. Preservar esse executável para comparações; não usar a live anterior de perfil único como controle.
- [ ] Preparar trechos reproduzíveis de 60 s: filme 24 FPS com legendas e sombras, panorâmica 30 FPS, partículas 60 FPS e imagem parada. Identificar cada trecho e seu início; incluir marcador de tempo e pulso audiovisual para sincronizar origem e recepção.
- [ ] Rodar três repetições por trecho no app atual e `/share`, mesma fonte, rede, receptores e configuração solicitada. Registrar codec negociado, dimensões, FPS apresentados, intervalos p95/p99, pausas >100 ms/min, perdas, descartes, IDRs, Mbps reais, atraso A/V, latência, CPU/GPU e upload. Usar `getStats`, `requestVideoFrameCallback` e log com `KEEP_VIDEO_DIAGNOSTICS=1`; salvar antes de fechar/recarregar a aba. Marcar dados indisponíveis.
- [ ] Conferir se os eventos de troca e os quadros de origem estão alinhados. Separar resultados de codecs ou taxas diferentes; comparar compressão somente com taxa real dentro de ±5%. Usar a mediana das três execuções como referência e a variação entre elas como ruído.

### Tarefa 2 — Trocar sem interromper o perfil ativo

**Arquivos:** `app/src/rtc.rs:190–264`, `app/src/rtc_quality_test.rs`. **Interface:** manter `PeerVideo::route(&mut self, profile: VideoProfile, frame: &OutboundVideo, now: Instant) -> VideoRoute` e `Host::send_video`.

- [ ] Adaptar `a_quality_switch_waits_for_a_newer_keyframe_that_fits_the_queue`: após drenar o quadro 17 e rejeitar o IDR 10, exigir `assert_eq!(video.route(Main, &frame(33, false), now), VideoRoute::Sent)`; drenar 33 antes de tentar 50. Acrescentar `a_quality_switch_expires_without_stalling`: IDRs antigos por 5 s, `assert_eq!(video.profile, Main)` e todos os quadros atuais enviados com fila livre.
- [ ] Rodar `cargo test --lib a_quality_switch` → falha inicial `Ignored` em vez de `Sent`.
- [ ] Remover `reserve_until` e o bloqueio de 650 ms. Falha ao inserir o destino não invalida referências do ativo. Confirmar a troca apenas ao enfileirar IDR mais novo, completo, da geração válida e dentro do teto TURN confirmado. Com fila cheia de verdade, recuperar a cadeia afetada. Expirar aos 5 s e reiniciar a avaliação sem renovar a mesma tentativa.
- [ ] Ampliar o teste WebRTC em `rtc_quality_test.rs` para Main → Light → Main: `assert_eq!(back.header.ssrc, start_other.ssrc)` e `assert_eq!(back.header.timestamp.wrapping_sub(low.header.timestamp), 9_000)` para retorno 100 ms após o leve. Verificar também rejeição de geração antiga e IDR sem SPS/PPS.
- [ ] Rodar `cargo test --lib rtc::` → todos passam. Medir tentativas com encoder leve atrasado; se não houver IDR mais novo, registrar expiração como troca frustrada, não como sucesso. Bloquear entrega se trocas normais não convergirem.

### Tarefa 3 — Isolar a recuperação de filas

**Arquivos:** `app/src/rtc.rs` (`enqueue`, `route`, `send_video`, `merge_report`), `app/src/video/pipeline.rs`, `app/src/video/pipeline_light.rs`. **Interface:** adicionar `PeerVideo::request_recovery(&mut self, profile: VideoProfile, now: Instant) -> bool`.

- [ ] Estender `a_blocked_video_receiver_does_not_hold_up_the_other_receiver` com fila cheia por 120 quadros. Testar `assert!(!blocked.request_recovery(Main, now))` sem capacidade; após drenar, `assert!(blocked.request_recovery(Main, now))`, `assert!(!blocked.request_recovery(Main, now + Duration::from_millis(499)))`. Confirmar entrega contínua ao saudável.
- [ ] Rodar `cargo test --lib a_blocked_video_receiver` → falha pela ausência da política.
- [ ] Agrupar pedidos por receptor e perfil com intervalo mínimo de 500 ms, repetindo apenas se ainda faltar IDR e houver espaço. Limpar pendência após IDR aceito ou reset de transporte. Preservar entrada, PLI, troca de destino e recuperação local de 100 ms; não condicionar o destino a `needs_keyframe` do ativo.
- [ ] Separar pressão individual de `sender_drops` do pipeline: com um saudável e outro bloqueado exigir `assert_eq!(feedback.profiles[0].sender_drops, 0.0)` para fila individual; manter recuo se todos estiverem bloqueados ou houver descarte compartilhado. Usar duas janelas consecutivas de fila individual cheia como evidência para tentar Light quando disponível. Reiniciar a contagem após janela limpa.
- [ ] Rodar `cargo test --lib rtc::` e `cargo test --lib video::pipeline` → passam; conferir em diagnóstico pedidos versus IDRs efetivamente emitidos.

### Tarefa 4 — Consumir cada perda uma vez

**Arquivos:** `app/src/rtc.rs:808–885,1099–1116`, `app/src/bitrate.rs:123–205`, `app/src/session.rs:481–513`. **Interface:** `Feedback.loss: f32` representa apenas perda nova; adicionar `Feedback.hold_increase: bool`. Manter `Controller::update(&mut self, feedback: Feedback) -> u32`.

- [ ] Em `rtc_quality_test.rs`, criar `one_loss_report_causes_one_cut` com um receptor e Light indisponível: injetar 30% uma vez, consumir duas vezes; `assert_eq!(first.loss, 0.30)`, `assert_eq!(second.loss, 0.0)`, `assert!(second.hold_increase)`. No controlador, `assert_eq!(c.update(second), after_first)`; outro relatório de 30% deve reduzir novamente.
- [ ] Rodar `cargo test --lib one_loss_report` → falha antes da mudança.
- [ ] Passar a amostra nova já consumida por `fresh_loss.take()` à saúde e ao controlador no mesmo ciclo. Usar histórico de perda ≥2% somente para inibir aumento, por no máximo 5 s desde a recepção. Combinar por máximo de perda e OU de retenção entre receptores elegíveis, inclusive quando só há suspeitos. Não repetir REMB antigo.
- [ ] Testar expiração com horário injetado e `assert!(c.update(clean) > after_first)` abaixo do teto. Preservar cortes por descarte novo, limite de upload, reserva de promoções e teto TURN. Rodar `cargo test --lib bitrate::` e `cargo test --lib rtc::` → passam.

### Tarefa 5 — Preservar detalhe quando a banda cair

**Arquivos:** `app/src/bitrate.rs:209–233`, `app/src/session.rs:495–506`, `app/src/video/pipeline.rs`. **Interface:** criar `FrameRate::limit(&mut self, kbps: u32, width: u32, height: u32, configured_fps: u32) -> u32`; 0 significa usar a configuração. Migrar chamadas e testes de `FrameRate::update`.

- [ ] Fazer varredura local com os clipes a 2, 3,2, 4, 6 e 8 Mbps, 720p e 1080p, 30/60 FPS. Comparar legendas, blocos e panorâmicas em instantes alinhados. Testar inicialmente 4/6 Mbps para queda/retorno em 1080p60 e 2/3,2 em 720p60. Registrar valores escolhidos por resolução; manter os atuais se o ganho não superar a variação da referência.
- [ ] Escrever `film_rate_hysteresis` usando os limites selecionados `down` e `up`: `assert_eq!(rate.limit(down - 1, 1920, 1080, 60), 0)` nas primeiras quatro leituras e `30` na quinta. Nove leituras em `up` mantêm 30, a décima retorna 0. Intercalar uma leitura abaixo de `up` deve reiniciar a contagem. Em `manual_rate_change_resets_history`, exigir `assert_eq!(rate.limit(1200, 1920, 1080, 30), 0)` e nova janela ao voltar a 60.
- [ ] Rodar `cargo test --lib rate_` → falha sem a interface.
- [ ] Usar dimensões ativas e FPS configurado da qualidade efetivada, nunca FPS observado após redução. Reiniciar histórico na mudança de formato. Usar o alvo do principal, não bytes de uma cena parada. Para outros formatos preservar os limites atuais. Não aplicar outro limite a configurações ≤30 FPS.
- [ ] Rodar `cargo test --lib bitrate::` e `cargo test --lib video::pipeline` → passam. Repetir os clipes; descartar calibração que piore a fluidez fora da janela de restrição ou cause alternâncias em banda estável.

### Tarefa 6 — Experimento isolado de compressão

**Arquivos:** `app/src/video/encoder.rs:179–247`, `app/src/video/h264.rs`, `app/src/rtc.rs` (`H264_FMTP`), testes de hardware em `app/src/video/pipeline.rs`. **Interface:** criar em testes `sps_triplet(data: &[u8]) -> Option<[u8; 3]>` para perfil, restrições e nível do SPS Annex B.

- [ ] Em `sps_triplet_reads_annex_b`, exigir `assert_eq!(sps_triplet(&[0,0,0,1,0x67,0x42,0xe0,0x1f]), Some([0x42,0xe0,0x1f]))`; repetir com prefixo de três bytes e SPS truncado → `None`. Rodar `cargo test --lib sps_triplet` antes e depois do helper → ausência inicial, depois sucesso.
- [ ] Capturar SPS reais dos dois encoders. Comparar com oferta, resposta e limites de macroblocos por segundo; `42e01f` anuncia nível 3.1, insuficiente por si só para 1080p60. Registrar qualquer divergência, verificar assimetria negociada e bloquear promoção de configuração incompatível.
- [ ] Testar localmente uma opção por vez: primeiro qualidade versus velocidade via `CODECAPI_AVEncCommonQualityVsSpeed` em 50 e 75 se suportado, mantendo CBR e baixa latência. Confirmar valor aceito pelo driver. Repetir tarefa 1; rejeitar se aumentar atrasos, descartes ou consumo sem ganho visual mensurável. Manter o caminho atual em caso de recusa.
- [ ] Avaliar High apenas em teste de hardware sem transmissão pública. Para habilitá-lo seria necessário comprovar negociação compatível para todos, inclusive entrada tardia e ambos os perfis. Na ausência dessa garantia manter Baseline e registrar o resultado. Não alterar apenas o SDP.
- [ ] Rodar `cargo test --lib video::h264` e os testes de hardware da tarefa 7 → passam. Remover controles experimentais sem benefício e conferir que o perfil leve não ganhou fallback de software.

### Tarefa 7 — Aceite integrado

**Arquivos:** registro de medições da tarefa 1 e diff completo das tarefas 2–6. **Interface:** repetir a mesma matriz de comparação com o binário candidato.

- [ ] Em `app/`, executar separadamente `cargo fmt --check`, `git diff --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --quiet` e `cargo build --release`. Exigir saída zero e listar ignorados. Formatar somente arquivos afetados se houver diferenças preexistentes.
- [ ] Rodar `cargo test --lib the_light_encoder_runs_on_demand_at_30_fps -- --ignored` e `cargo test --lib light_demand_can_start_on_a_cached_picture -- --ignored` em diretórios temporários distintos → um teste aprovado por comando.
- [ ] Com autorização do anfitrião para transmitir, fazer live 1080p60 de 30 min: 0–5 min três receptores saudáveis; 5–10 entrada tardia do Firefox móvel; 10–15 restringir só um receptor; 15–20 restaurar; 20–25 reduzir banda global em ambiente controlado; 25–30 restaurar. Confirmar pelo log a migração, o retorno quando couber no orçamento e o desligamento do leve. Registrar horários de pausas no celular.
- [ ] Comparar candidato e referência: nenhuma pausa por reserva, nenhuma repetição de corte por amostra, sem piora além da variação entre repetições em FPS, pausas >100 ms, latência ou sincronismo A/V na rede estável. Exigir melhora visual repetível em quadros alinhados para aceitar qualquer ajuste de compressão. Registrar resultados por receptor; sem telefone disponível, marcar validação móvel pendente.
- [ ] Solicitar revisão final do diff e arquivos novos por subagente, confrontar achados com medições e repetir verificações afetadas. Entregar tabela antes/depois, limitações e decisões de manter ou retirar cada ajuste. Deixar tudo sem commit.
