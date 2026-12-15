# Keep — diagnóstico e NVENC direto — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Descobrir por que a imagem perde detalhes em movimento e o áudio engasga em alguns receptores, preservando 1080p60 quando compatível.

**Architecture:** Primeiro medir captura, codificação, transporte e reprodução com o mesmo relógio de referência. Comparar Media Foundation (MF) e NVENC direto fora da transmissão. Depois do diagnóstico, liberar cada correção separadamente, com caminho de retorno ao comportamento validado.

**Tech Stack:** Rust stable MSVC, D3D11/NV12, Media Foundation, NVIDIA Video Codec SDK sob avaliação, H.264, Tokio, webrtc-rs 0.17.3, Opus, egui, PowerShell, Node e FFmpeg.

**Spec:** [Desenho aprovado](../specs/2026-12-11-keep-diagnostico-nvenc-design.md) · [Medições anteriores](2026-12-11-video-medicoes.md)

## Global Constraints

- `keep-app-ajustes-interface`, branch `ajustes-interface`, sem commit. Não tocar em `bitrate-upload`, servidor ou código do `/share`. Preservar arquivos locais, inclusive novos. Capturar snapshots por tarefa; reverter só o próprio experimento.
- Manter captura compartilhada, controles manuais, cadência em repouso, ganhos independentes, dois perfis e leve por hardware sob demanda até 960×540 a 30 FPS. Sem terceiro encoder, novo codec ou dependência obrigatória de NVIDIA.
- Orçamento padrão de vídeo 32.000 kbps, TURN até 8.000 kbps. Não confundir taxa do encoder, soma de cópias e tráfego efetivo.
- Diagnóstico opcional, janelas de 1 s, IDs efêmeros. Não armazenar mídia pessoal, IPs, chaves, links de acesso ou SDP bruto. Artefatos brutos sob `%LOCALAPPDATA%\Temp\opencode` fora do Git.
- **Autorização antes de cada rodada externa** com controle, candidato ou `/share`. Sem autorização ou dispositivo, continuar testes locais e marcar a evidência ausente. Não usar a transmissão encerrada como autorização.
- Comandos `cargo` em `app/`, demais na raiz. Usar CMake do Visual Studio 2022 Build Tools e `LOCALAPPDATA` temporário distinto por processo de testes, nunca na execução normal. Não formatar trabalho alheio.
- Um implementador por tarefa e revisor independente de conformidade e qualidade antes da próxima. Registrar no relatório o teste que falhou antes da mudança, resultado posterior e limitações. Revisar diff e novos arquivos, `git diff --check` e `git status --short`. Sem commits automáticos.
- Tarefas 1–8: investigação, instrumentação e protótipos desligados por padrão. Tarefas 9–13: só executar ramos justificados na tarefa 8; registrar `adiado` ou `rejeitado` com motivo nos demais. Tarefa 14: aceite do conjunto efetivamente escolhido.

## Review Focus

1. Estatística ausente, aba oculta ou reconexão não pode virar perda zero nem produzir taxas negativas (1, 5).
2. Cena que volta ao repouso sem novo IDR precisa ter recuperação medida, não presumida (3).
3. Driver ausente ou perda de sessão NVIDIA com dois perfis não pode bloquear o principal, duplicar quadros ou vazar recursos (4, 10).
4. Receptor tardio limitado a 3.1, ou mudança para TURN durante promoção, não deve receber o primeiro IDR incompatível (7, 9).
5. Um receptor lento não pode interromper o áudio dos outros; descartar pacotes não pode comprimir o relógio RTP (6, 12).

---

## Mapa de responsabilidades

| Área | Arquivos principais |
|---|---|
| Registro único das decisões | Criar `docs/superpowers/plans/2026-12-11-keep-resultados-nvenc.md` na execução; atualizar a cada tarefa |
| Diagnóstico do emissor | `app/src/lib.rs`, novo `app/src/diagnostics.rs`, `app/src/session.rs` |
| Ensaios locais | Novos `scripts/keep-gpu.ps1`, `scripts/keep-video.mjs`, `scripts/keep-video.test.mjs`, `app/src/video/bench.rs` |
| Receptores | Novos `scripts/keep-receiver.mjs`, `scripts/keep-receiver.test.mjs`; execução local autorizada, sem publicar código |
| Vídeo | `app/src/video/{mod,encoder,gpu,convert,pipeline,pipeline_light,h264}.rs`, novo `nvenc.rs` experimental |
| Transporte | `app/src/{rtc,rtc_quality_test,bitrate}.rs`, novo `app/src/rtc_h264.rs` |
| Áudio | `app/src/audio/{capture,engine,mixer,opus}.rs`, `app/src/{session,rtc}.rs` |
| Apresentação | `app/src/config.rs`, `app/src/ui/{stream,settings,tests}.rs` |

### Task 1: Fixar controle e relógio de medição

**Arquivos:** relatório, `app/src/{lib,diagnostics,session}.rs`. **Interface:** `Delta::observe(&mut self, generation: u64, at_ms: u64, total: u64) -> Option<(u64, u64)>` devolve tempo e incremento, nunca contadores cumulativos como taxa.

- [ ] Conferir branch, SHA do HEAD, diff, arquivos novos, configurações e `Get-FileHash` do candidato anterior `keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe`. Usar como controle se SHA-256 `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE`; se ausente, compilar e identificar novo controle antes de editar Rust.
- [ ] Criar `diagnostics_reset`: `assert_eq!(d.observe(1,0,100),None); assert_eq!(d.observe(1,1000,140),Some((1000,40))); assert_eq!(d.observe(2,2000,5),None); assert_eq!(d.observe(2,3000,1),None);`. Rodar `cargo test --lib diagnostics_reset` → falha sem implementação.
- [ ] Implementar `Delta` e emissão com `KEEP_VIDEO_DIAGNOSTICS=1` no ciclo existente de `session.rs`. Incluir tempo monotônico, instante UTC de referência, duração real, perfil, geração e etapa. Agregar em memória sem I/O bloqueante nas threads de mídia.
- [ ] Repetir o teste → passa. Comparar três execuções de 60 s com diagnóstico ligado/desligado na mesma fonte. Se alterar cadência, descartes ou p95 além da variação do controle, reduzir instrumentação antes da coleta.

### Task 2: Medir a carga atribuível ao Keep

**Arquivos:** criar `scripts/keep-gpu.ps1`; consultar `app/src/video/{gpu,convert,desktop_composite}.rs`. **Interface:** `-KeepPid <int> -Seconds 60 -OutDir <pasta>` e `-SelfTest`. CSV com tempo, PID, adaptador, motor, uso, CPU e disponibilidade.

- [ ] No autoteste injetar PID 12 e 123 no mesmo adaptador, dois adaptadores e contador ausente. `if ($keep3D -ne 42 -or $null -ne $missing) { throw 'atribuição' }`. Rodar `powershell -File scripts/keep-gpu.ps1 -SelfTest` → falha inicial.
- [ ] Usar `Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine`, PID completo, LUID e índice do motor. Separar 3D, cópia, processamento, decode e encode; não somar porcentagens de motores distintos. `nvidia-smi` só como referência global. Tratar saída de processo e reutilização de PID.
- [ ] Repetir autoteste → saída 0. Medir fonte sozinha, Keep ocioso, prévia se houver, principal e principal+leve com a mesma fonte. Três passagens de 60 s por cenário; separar navegador local, gerador e compositor. Informar média, p95, máximo e coincidência com atrasos. Não atribuir o pico anterior de 100% ao Keep sem evidência.

### Task 3: Reproduzir perda de detalhe e recuperação

**Arquivos:** `app/src/video/mod.rs`, criar `app/src/video/bench.rs` sob `cfg(test)`, `scripts/keep-video{,.test}.mjs`. **Interfaces:** `recoveryMs(frames, stopMs, threshold)` retorna milissegundos ou `null`; teste ignorado `bench_motion_recovery` usa o `Encoder::hardware` existente.

- [ ] Em Node, usar série com SSIM baixo até 999 ms e estável por 500 ms a partir de 1.000 ms, sem IDR: `assert.equal(recoveryMs(series,0,0.98),1000); assert.equal(recoveryMs([],0,0.98),null)`. Adicionar quadro ausente e recuperação transitória: não aceitar janela incompleta. `node --test scripts/keep-video.test.mjs` → falha inicial.
- [ ] Gerar com FFmpeg fontes sintéticas de 60 s: 10 s estáticos, 35 s de movimento e 15 s congelando o último quadro. Usar legendas/sombras, panorâmica, partículas e controle estático. Fixar semente, formato NV12, matriz de cor, hashes, PTS e marcador audiovisual. Reutilizar os clipes de `keep-clips-17600` quando aplicável. Não usar uma imagem final diferente para referência.
- [ ] Alimentar o encoder no ritmo real, registrar PTS, tamanhos, IDRs, taxa aceita e tempo entrada→saída. Decodificar com FFmpeg, alinhar por PTS e contabilizar lacunas à parte. Medir SSIM por segundo e tempo até manter por 500 ms o limiar da referência estática (mediana menos duas vezes o desvio absoluto mediano, tolerância mínima de 0,001). Registrar distância até o próximo IDR separadamente.
- [ ] Repetir Node → passa. `cargo test --release --lib bench_motion_recovery -- --ignored --nocapture` → saídas alinhadas ou ensaio marcado inválido. Três repetições MF em 1080p60 e 1080p30 a 8 Mbps. Comparar início/fim do movimento, recuperação, p95/p99, tamanho de IDR e picos de 100 ms/1 s. Usar processamento em fluxo para limitar espaço em disco.

### Task 4: Comparar NVENC direto com MF sem mudar o padrão

**Arquivos:** `app/Cargo.toml`, `app/Cargo.lock` se necessário, `app/src/video/{mod,bench,encoder}.rs`, criar `app/src/video/nvenc.rs`; conferir `scripts/third-party-licenses.ps1`. **Interface experimental:** `Nvenc::open(gpu: &Gpu, format: Format) -> Result<Self>`; espelhar `encode`, `set_bitrate`, `force_keyframe` e `bitrate_kbps` de `Encoder`.

- [ ] Verificar licença dos bindings e redistribuição, versão mínima da API e compatibilidade MSVC/D3D11. Documentar antes de incluir dependências. Se não houver caminho distribuível, manter protótipo externo e impedir promoção.
- [ ] Criar `nvenc_probe_unavailable` com carregador simulado: `assert!(probe_missing.is_err()); assert!(probe_old_api.is_err()); assert_eq!(open_sessions,0);`. `cargo test --lib nvenc_probe` → falha inicial.
- [ ] Carregar a biblioteca do driver do sistema dinamicamente, sem dependência de link obrigatória. Validar versão, adaptador e capacidades; registrar/mapear texturas NV12, liberar handles e sessão em todos os erros. Começar somente no banco de testes, H.264 compatível, baixa latência, sem B-frames ou lookahead.
- [ ] Repetir teste → passa. Comparar primeiro MF e NVENC equivalentes na tarefa 3. Variar separadamente GOP 4/2/1 s, VBV padrão/250/500 ms, CBR/VBR com teto explícito, AQ espacial desligada/ligada se suportada. Registrar configuração efetiva, não apenas solicitada. Descartar ensaio que exceda teto aplicável.
- [ ] Repetir com finalistas a 10, 15 e 20 Mbps localmente, três execuções de 60 s por condição. Só comparar qualidade a taxas efetivas dentro de ±5%; embaralhar A/B e registrar preferência antes de revelar rótulos. Não confundir mais bits com eficiência.

### Task 5: Separar congestionamento, TURN e limitação por cópias

**Arquivos:** `app/src/{rtc,rtc_quality_test,session,diagnostics}.rs`, criar `scripts/keep-receiver{,.test}.mjs`. **Interfaces:** `video_rate(bytes: u64, elapsed_ms: u64) -> Option<u64>` em Rust (kbps); `summarizeReceiver(rows)` em JS retorna intervalos válidos separados por geração, perfil e visibilidade.

- [ ] Testes: `assert_eq!(video_rate(1_000_000,1000),Some(8000)); assert_eq!(video_rate(1,0),None);` e `assert.equal(summarizeReceiver(hidden).visibleMs,0)`; reconexão ou contador ausente não conta como zero perdas. Rodar `cargo test --lib video_rate` e `node --test scripts/keep-receiver.test.mjs` → falha inicial.
- [ ] Instrumentar `quality_feedback`, `selected_routes`, `write_video` e `send_video`: razão do limite, recepção de RTCP, capacidade da fila, mudanças/expirações, pedidos de IDR, taxa pedida/aceita, bytes codificados e enviados por cópia. Coletar `getStats()` e callbacks visíveis em receptor controlado; separar contadores cumulativos, congelamentos e pausas >100 ms. Persistir agregados antes de recarregar.
- [ ] Repetir testes → passam. Reproduzir em loopback com sinalização e limites simulados, depois em rodada autorizada: 1–4 diretos, três diretos + um TURN, três principais + leve e entrada tardia. Manter o conteúdo fixo. Distinguir 4×8 Mbps por orçamento de 4×8 por relay; com três principais e um leve a 2 Mbps, conferir teto direto de 10 Mbps versus TURN de 8 Mbps.

### Task 6: Localizar o primeiro atraso de áudio

**Arquivos:** `app/src/audio/{capture,engine,mixer,opus}.rs`, `app/src/{session,rtc,rtc_quality_test,diagnostics}.rs`, `scripts/keep-receiver{,.test}.mjs`. **Interface:** `AudioWindow::record(&mut self, stage: AudioStage, at: Duration, dropped: bool)`; estágios captura, mixagem, Opus, fila e escrita.

- [ ] Criar `audio_window_detects_stall`: relógio sintético com um intervalo de `3 * FRAME_DURATION` e um `try_send` cheio; `assert_eq!(window.drops,1); assert_eq!(window.max_gap,3*FRAME_DURATION);`. Rodar `cargo test --lib audio_window` → falha inicial.
- [ ] Registrar falha de `audio_tx.try_send` e de escrita hoje silenciosas. Separar atraso de captura, falta de amostras, intervalo do mixer, duração de Opus e espera na fila; jamais gravar PCM. No receptor medir deltas de jitter buffer, perda, descarte, `concealedSamples`, eventos e amostras inseridas/removidas. Não inferir áudio de RTCP de vídeo.
- [ ] Repetir testes de áudio e Node → passam. Injetar atraso de 100 ms em um consumidor de teste, depois carga de CPU e GPU separadas e jitter simulado sem alterar a rede do usuário. Registrar primeiro estágio que se desvia e efeitos no receptor saudável.
- [ ] Na rodada móvel autorizada, comparar Wi-Fi 2,4/5 GHz na mesma posição, depois alto-falante/Bluetooth na mesma rede e depois interação/repouso. Registrar horas de falha e pulsos A/V. Sem estatísticas diretas do Firefox móvel, classificar a causa como inconclusiva.

### Task 7: Verificar compatibilidade antes do primeiro quadro

**Arquivos:** criar `app/src/rtc_h264.rs` como módulo de `rtc.rs`; `app/src/{rtc,rtc_quality_test}.rs`, `app/src/video/h264.rs`. **Interface:** `ReceiverCaps::accepts(&self, sps: [u8; 3], width: u32, height: u32, fps: u32) -> bool`. Nesta etapa somente diagnóstico.

- [ ] Criar `receiver_caps_31`: para resposta `42e01f` sem extensões, `assert!(caps.accepts([0x42,0xc0,31],960,540,30)); assert!(!caps.accepts([0x42,0xc0,42],1920,1080,60));`. Cobrir High incompatível, resposta sem vídeo, múltiplos payloads e limites parciais. `cargo test --lib receiver_caps` → falha inicial.
- [ ] Ler o payload H.264 efetivamente selecionado, perfil, restrições, modo de packetização, nível e limites de recepção conforme RFC 6184. Verificar SPS real, macroblocos por quadro e segundo, inclusive arredondamento de altura. Assimetria não é permissão irrestrita. Não registrar SDP bruto.
- [ ] Repetir testes → passam. Comparar oferta/resposta e SPS nas duas direções de troca com receptor tardio. Separar recepção RTP de decodificação comprovada em Chromium/Firefox. Se nenhum receptor suportar o principal, priorizar tarefa 9 antes de alegar ganho ponta a ponta.

### Task 8: Revisar evidências e decidir o que implementar

**Arquivo:** relatório da tarefa 1. **Interface:** uma linha por hipótese com cenário, controle/candidato, dispersão, efeito, custo, risco, decisão e teste de reversão.

- [ ] Consolidar medianas e mínimo–máximo das três repetições. Tratar como inconclusivo ganho dentro da variação do controle, comparação sem alinhamento ou acima de ±5% de diferença de taxa.
- [ ] Exigir para NVENC melhoria visual cega repetida em pelo menos duas das três passagens de movimento, corroborada por SSIM do trecho ou recuperação fora do ruído, sem regressão relevante nas demais cenas, FPS, p95/p99, pausas, A/V, recursos ou compatibilidade. Se falhar, manter MF; não distribuir experimento inativo.
- [ ] Dar veredictos independentes para GPU, compressão, roteamento, compatibilidade, áudio e interface. Revisor confronta dados com a especificação. Só avançar com mudanças sustentadas; informar ao usuário as escolhas e lacunas antes de produzir alterações permanentes.

### Task 9: Proteger negociação e orçamento de rede

**Arquivos:** `app/src/{rtc,rtc_h264,rtc_quality_test,bitrate,session}.rs`, `app/src/video/h264.rs`. **Interface:** `eligible_profile(&self, caps: &ReceiverCaps, relay: bool, main_kbps: u32, light_ready: bool) -> Option<VideoProfile>` como método de um roteador que conhece formatos e SPS ativos; `None` bloqueia envio até decisão.

- [ ] Escrever `late_receiver_is_gated` e `relay_during_promotion`: `assert_eq!(incompatible_main_packets,0); assert_eq!(relay_packets_above_ceiling,0); assert!(healthy_pts.windows(2).all(|w| w[1]>w[0]));`. `cargo test --lib rtc::` → reproduzir violação antes da correção.
- [ ] Aplicar tarefa 7 antes do primeiro envio e em mudanças de rota, IDR, formato e geração. Para rota desconhecida, respeitar teto conservador. Se confirmado benefício, preferir leve compatível para TURN acima de 8 Mbps; reservar todas as cópias antes de promover. Aguardar confirmação do encoder e IDR completo; invalidar fila antiga incompatível.
- [ ] Se o leve estiver indisponível, limitar principal compatível, negociar formato suportado ou sinalizar incompatibilidade explícita. Não falsificar `profile-level-id`. Se a estratégia empurrar todos para o leve, bloquear aceite principal e tratar negociação como pré-requisito.
- [ ] Repetir testes RTC e `cargo test --lib bitrate::` → passam. Revalidar os quatro cenários da tarefa 5, sem renovar bloqueios de 650 ms e sem prejudicar receptores diretos.

### Task 10: Integrar NVENC somente se aprovado

**Arquivos:** `app/src/video/{encoder,nvenc,pipeline,pipeline_light}.rs`, `app/Cargo.toml`, `app/Cargo.lock` e licenças se aplicável. **Interface:** manter fachada `Encoder::hardware(gpu: &Gpu, format: Format) -> Result<Self>` e contratos da tarefa 4, com backend interno MF ou NVENC.

- [ ] Testar `nvenc_fallback_once` injetando DLL ausente, driver incompatível, limite de sessões, erro após envio e falha ao reconfigurar: `assert_eq!(fallback_count,1); assert_eq!(live_handles,0); assert!(first_recovered_idr);`. Rodar `cargo test --lib nvenc_fallback` → falha inicial.
- [ ] Selecionar somente dispositivo compatível e parâmetros aprovados. Na falha, encerrar sessão atingida, descartar saídas antigas, retornar a MF uma vez por geração, preservar PTS e pedir IDR com SPS/PPS aceitos pela tarefa 9. Sem software no leve. Não reabrir em ciclo.
- [ ] Repetir testes e ensaio dos dois encoders com troca de fonte, reconfiguração, desligamento e reativação do leve. Comparar em NVIDIA e caminho MF sem NVIDIA; simulação não substitui máquina real para alegar portabilidade. Deixar MF padrão se faltar evidência.

### Task 11: Reduzir somente o custo de GPU demonstrado

**Arquivos:** `app/src/video/{convert,desktop_composite,pipeline,pipeline_light}.rs`. **Interface:** manter `Converter::convert_owned` e o contrato de posse de texturas entre threads.

- [ ] Se a tarefa 2 apontar conversão ou cópia redundante, criar `owned_texture_survives_next_frame` com consumidor atrasado: `assert_eq!(first_after_second,first_before); assert_ne!(first_after_second,second);`. Medir também número de cópias por quadro. `cargo test --lib owned_texture -- --ignored` → registrar custo inicial e estabelecer limite inferior ao controle.
- [ ] Retirar somente a operação comprovadamente redundante ou reutilizar textura após liberação explícita do consumidor. Manter proporção, cores, janela minimizada, mudança de fonte e imagem parada.
- [ ] Repetir o teste e a matriz GPU da tarefa 2. Aceitar apenas com redução fora do ruído, nenhuma textura antiga e nenhum atraso adicional.

### Task 12: Isolar áudio e testar proteção contra perda

**Arquivos:** `app/src/{session,rtc,rtc_quality_test}.rs`, `app/src/audio/opus.rs`. **Interface se houver bloqueio:** `PeerAudio::try_enqueue(&self, packet: Bytes, captured_at: Duration) -> bool` com trilha e escritor por receptor.

- [ ] Criar `slow_audio_peer_isolated` com um escritor bloqueado, um saudável e descarte de um pacote intermediário. `assert_eq!(healthy_received,sent); assert_eq!(next_timestamp.wrapping_sub(previous_timestamp),1920);` para dois intervalos de 20 ms a 48 kHz. `cargo test --lib slow_audio_peer` → confirmar defeito.
- [ ] Se confirmado, trocar espera compartilhada por fila limitada inicialmente a cinco pacotes de 20 ms por receptor; descartar atrasados e preservar tempo RTP real e ganhos do mixer. Encerrar escritor na desconexão, sem bloquear outros receptores. Se o atraso surgir antes da fila, corrigir o estágio identificado em vez de introduzir filas sem benefício.
- [ ] Medir FEC Opus somente se negociada, com perdas controladas de 0%, 2% e 5%. Comparar compensações e atraso. Ajuste do buffer de reprodução só em receptor de teste que ofereça suporte; mudanças no site exigem outro escopo.
- [ ] Repetir o teste, `cargo test --lib audio::` e tarefa 6. Exigir redução de engasgos sem regressão de A/V ou latência dos saudáveis.

### Task 13: Exibir métricas validadas

**Arquivos:** `app/src/{session,config,bitrate}.rs`, `app/src/ui/{stream,settings,tests}.rs`. **Interface:** `Status` recebe taxas por perfil, contagens, TURN e upload com origem medida ou estimada; manter `live_summary(&Status) -> String`.

- [ ] Testar `profile_summary_distinguishes_upload`: `assert_eq!(estimated_video_kbps(3,10000,1,2000),32000); assert!(summary.contains("estimado"));`. Testar contador indisponível, mudança de perfil, janela estreita e preferências antigas. `cargo test profile_summary` → falha inicial.
- [ ] Mostrar resumo compacto e detalhes de taxa real versus alvo, espectadores e TURN. Estimativa por cópias deve dizer “vídeo estimado”, sem incluir implicitamente áudio ou overhead. Medição ausente não é zero.
- [ ] Só se a tarefa 8 justificar orçamento ajustável, persistir valor validado, padrão 32.000 kbps, rejeitar inválidos, aplicar a mesma fonte de orçamento em todos os cálculos de reserva e manter TURN ≤8.000. Testar configuração antiga, cancelamento e redução durante uma promoção.
- [ ] Repetir testes de interface e bitrate, verificar visualmente em janela estreita e escala alta. Não alterar largura do mixer, atalhos ou rolagem condicional.

### Task 14: Validar o conjunto e registrar a decisão final

**Arquivos:** relatório da tarefa 1 e diff cumulativo das tarefas aprovadas. **Interface:** tabela controle × candidato × `/share`, por cena, perfil e receptor, com dados ausentes explícitos.

- [ ] Em `app/`, exigir saída zero de `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --quiet` e `cargo build --release`. Na raiz, `node --test scripts/keep-video.test.mjs scripts/keep-receiver.test.mjs` e `git diff --check`. Guardar SHA-256 da release e preservar o controle.
- [ ] Rodar separadamente `cargo test --lib <filtro> -- --ignored --nocapture` com `the_light_encoder_runs_on_demand_at_30_fps`, `light_demand_can_start_on_a_cached_picture`, `hardware_annex_b_sps_for_both_profiles`, `hardware_quality_switch_round_trip` e os novos ensaios pertinentes. Listar ignorados e distinguir simulação de hardware real.
- [ ] Após autorização específica, executar a matriz do relatório anterior nas três versões, três repetições por cena. Registrar codec, resolução e taxa reais. Tratar `/share` como referência perceptual quando os formatos não forem comparáveis.
- [ ] Em live autorizada de 30 min: seis blocos de 5 min — três receptores estáveis, entrada do quarto no Firefox móvel, degradação de um receptor de teste, recuperação, restrição agregada controlada, restauração. Não interferir na rede de terceiros. Sincronizar relógios, salvar agregados antes de recargas e verificar retorno dos perfis, áudio e liga/desliga do leve.
- [ ] Revisão final independente do conjunto, inclusive licenças, fallback e arquivos novos. Registrar benefícios, regressões, mudanças retiradas e pendências. Sem aprovação de 1080p60 por mero recebimento RTP, sem atribuir perda a aparelho não identificado e sem promover opções sem evidência.
