# Keep — negociação real e qualidade recebida Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Recuperar o principal para navegadores compatíveis, comprovando resolução e cadência no receptor antes de otimizar o vídeo.

**Architecture:** Um emissor de teste usa o `Host` real e o pipeline sintético; uma página local responde pelo WebRTC nativo. Comparar ofertas isoladas antes de alterar o padrão. Separar qualificação do vídeo, investigação móvel e decisão sobre custo do encoder ocioso.

**Tech Stack:** Windows x64, Rust MSVC, webrtc-rs 0.17.3, Tokio, D3D11/Media Foundation, Opus, Chromium, JavaScript e Node.

**Spec:** [Desenho aprovado](../specs/2026-12-12-keep-negociacao-real-design.md). [Medições de referência R3](2026-12-11-keep-resultados-nvenc.md).

## Global Constraints

- `ajustes-interface`, sem commits, sem substituir instalação, sem mexer em `bitrate-upload`, servidor ou `/share`. Revisar cada tarefa antes da próxima; salvar diff e inventário dos arquivos novos em `.superpowers/sdd/2026-12-12-keep-negociacao-real/`.
- Uma negociação por conexão. Nunca alterar resposta, SPS ou preferências do navegador para simular capacidade. Sem reabrir conexão do usuário automaticamente.
- Dois perfis; MF, leve só hardware sob demanda até 960×540p30, 1.500–2.000 kbps. Vídeo total 32.000 kbps; TURN e rota incerta ≤8.000 kbps por cópia. Sem terceiro encoder, NVENC direto ou novo orçamento configurável.
- Preservar cadência em repouso, áudio isolado, ganhos, mixer estreito, atalhos, bandeja, selo e rolagem condicional.
- Local: vídeo sintético, sem conta, captura pessoal ou ICE externo. Cada rodada externa exige nova autorização. Não persistir mídia pessoal, SDP, endereços, credenciais ou IDs privados.
- Executar Cargo em `app/`, `-j 2`, CMake do VS 2022 BuildTools, `LOCALAPPDATA` temporário exclusivo por processo de teste. Node e Git na raiz. Hardware em série; sem outras coletas simultâneas.
- Resultados e motivos de bloqueio em `docs/superpowers/plans/2026-12-12-keep-negociacao-resultados.md`. Ausência de dados não equivale a zero. Para cada alteração, reproduzir antes e depois, registrar comando e resultado e obter revisão independente.

## Review Focus

1. Oferta superior rejeitada com áudio ainda ativo: não classificar como vídeo leve bem-sucedido (T2).
2. PT selecionado diferente do primeiro H.264 listado: validar somente o vínculo efetivo (T2).
3. Aba oculta, contadores reiniciados ou callbacks omitidos: não somar janelas incompletas (T3).
4. Receptor limitado entra durante promoção: não derrubar o saudável nem reutilizar IDR antigo (T4).
5. Principal sem público, leve depende da conversão: manter imagem atual e retomada após repouso (T7).

---

## Mapa de arquivos

`app/src/rtc.rs` registra codecs e conecta o teste ao `Host`; `rtc_h264.rs` interpreta limites; `video/h264.rs` verifica o fluxo. `rtc_browser_test.rs` novo e exclusivo de teste liga sinalização local ao pipeline. `scripts/keep-browser.{html,mjs}` novos compõem o receptor; `keep-receiver.mjs` coleta; `keep-browser.test.mjs` testa classificação. `rtc_quality_test.rs` cobre coexistência. `session.rs`, `bitrate.rs` e `video/pipeline*.rs` só mudam se os testes respectivos demonstrarem necessidade. Os itens 5–8 são protocolos independentes de validação: não antecipar ajustes sem medição.

### Task 1: Congelar controles e expor a escolha de oferta na bancada

**Files:** `app/src/rtc.rs:99,829–865,1123,1928–1942`, `app/src/rtc_quality_test.rs`, relatório novo.

**Interfaces:** extrair `fn h264_capability_for(fmtp: &str) -> RTCRtpCodecCapability`; usar a mesma capacidade no registro e na trilha. `Host::new` conserva a assinatura e o padrão da R3. Apenas em teste, `enum OfferCase { R3, Level42 }` com `fn fmtp(self) -> &'static str`.

- [ ] Conferir `Get-FileHash` em `%TEMP%\opencode\` para `keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe` (`6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE`) e `keep-task14-r3-3ea269d9-5640-41ef-a4da-3406f54d12a8.exe` (`A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C`). Se faltar arquivo, marcar comparação pendente. Preservar ambos; para reversão escolher o controle em vez de restaurar arquivos do Git.
- [ ] Escrever `browser_offer_differs_only_in_level` sobre ofertas geradas; comparar campos de codec normalizados, não SDP inteiro: `assert_eq!(levels, ["42e01f","42e02a"]); assert_eq!(modes,[1,1]); assert_eq!(asymmetry,[true,true]); assert_eq!(opus_pts,[111,111]);`.
- [ ] Rodar `cargo test --lib browser_offer` e confirmar ausência da segunda variante. Implementar seleção na construção do `Host`, sem variável global ou edição textual do SDP.
- [ ] Repetir o filtro e `cargo test --lib offers_h264_and_stereo_opus_with_bandwidth_feedback`; ambos verdes e produção ainda oferece `42e01f`.

### Task 2: Obter resposta natural e fluxo real em loopback

**Files:** criar `app/src/rtc_browser_test.rs`, `scripts/keep-browser.html`, `scripts/keep-browser.mjs`; ligar por `#[cfg(test)]` em `rtc.rs`. Testar `rtc_h264.rs` e `video/h264.rs` via `rtc_quality_test.rs`.

**Interfaces:** teste ignorado `browser_local_offer`; `KEEP_BROWSER_CASE=r3|level42`, `KEEP_BROWSER_FPS=60|30`. Página `startProbe(video: HTMLVideoElement): Promise<RTCPeerConnection>`. Mensagens JSON via WebSocket local: `offer`, `answer`, `candidate`, `state`, `stop`. `state` inclui perfil ativo ou `null`, geração, formato, SPS resumido, motivo e contagem incompatível.

- [ ] Testar `browser_bound_payload_and_rejection`: `assert!(ReceiverCaps::new(&offer,&rejected,102).is_none()); assert!(!caps_31.accepts([66,192,42],1920,1080,60)); assert!(caps_42.accepts([66,192,42],1920,1080,60));`. Incluir dois PT H.264 concorrentes, troca de MID, direção incorreta, resposta ausente, `max-recv-level` bilateral e limites `max-fs`/`max-mbps` isolados. Conferir RFC 6184 §8 e seleção real da dependência antes de mudar qualquer regra.
- [ ] Rodar `cargo test --lib browser_bound` e registrar o resultado do controle. Testar `browser_local_only` com `assert!(ice_servers.is_empty()); assert!(listener.local_addr().unwrap().ip().is_loopback());` antes de criar o servidor.
- [ ] Servir apenas página e módulos permitidos em `127.0.0.1:0` com origem validada e uma sessão, usando Tokio e `tokio-tungstenite`. Desativar explicitamente a descoberta externa antes do fallback de ICE. Reusar `Host::offer_to`, `Host::handle_signal`, `Host::send_video` e o ciclo real de feedback/demanda; `TestPattern` em movimento, sem microfone. Encerrar PC, socket e pipeline em `stop`, erro ou limite de 300 s.
- [ ] Página em primeiro plano com `video.muted=true`, `playsInline`, `ontrack`, `setRemoteDescription`, `createAnswer`, `setLocalDescription`, candidatos enfileirados até descrição remota. Uma resposta natural por PC. Nenhum `setCodecPreferences`. Confirmar PT do vínculo e do RTP quando houver; distinguir rejeição, ausência de resposta, áudio sem vídeo e falha de transporte.
- [ ] Rodar `cargo test --lib browser_` e `cargo test --release --lib browser_local_offer -- --ignored --nocapture` em processo novo para cada variante; abrir a URL efêmera no Chromium. Esperar resposta ou erro explícito. Se houver rejeição, repetir R3 em nova conexão isolada. Se o navegador não alcançar localhost, registrar bloqueio, não substituir por resposta Rust.

### Task 3: Medir decodificação e decidir se B é viável

**Files:** `scripts/keep-browser.mjs`, `scripts/keep-receiver.mjs`, criar `scripts/keep-browser.test.mjs`; relatório.

**Interfaces:** `qualifyWindow(rows, fps)` retorna `{status, decodedFps, reason, presentation}`; `status` = `aprovada|reprovada|inconclusiva`. Estender `observeReceiver(pc,video,profile,persist,page,onSample)` com último parâmetro opcional `onSample = () => {}` após a coleta de cada linha filtrada. O perfil vem do emissor, nunca deduzido pelo tamanho. Colher também `videoWidth`, `videoHeight`, `currentTime` e `framesDecoded` em amostras sincronizadas. Manter as linhas só em memória; `persist` recebe os agregados como antes.

- [ ] Criar séries de 61 leituras espaçadas em 1 s: `assert.equal(qualifyWindow(series(3420),60).status,'aprovada'); assert.equal(qualifyWindow(series(3419),60).status,'reprovada'); assert.equal(qualifyWindow(series(1710),30).status,'aprovada');`. Reprovar 540p, congelamento ou pacote incompatível. Exigir `inconclusiva` para aba oculta, formato divergente entre stats e elemento, contador ausente, reset, troca ou tempo insuficiente. Callbacks perdidos invalidam a conclusão de apresentação, não inventam pausa nem invalidam a contagem independente de decodificação.
- [ ] `node --test scripts/keep-browser.test.mjs` deve falhar sem classificador. Implementar FPS como `1000 * ΔframesDecoded / Δtimestamp_ms`, tempo real ≥60 s por janela, sem unir intervalos separados. Não persistir dados crus do transporte.
- [ ] `node --test scripts/keep-browser.test.mjs scripts/keep-receiver.test.mjs` deve passar. Executar T2 em série, R3 e 4.2 nas mesmas condições, 30 s de aquecimento após primeira imagem + três janelas consecutivas de 60 s por caso. Registrar por janela oferta/resposta filtradas, PT, SPS, perfil, resolução, FPS, perdas, descartes, congelamentos e validade da apresentação. Se não houver imagem, registrar a falha sem aguardar três janelas vazias.
- [ ] Qualificar 1080p60 apenas com 1920×1080 sustentado, ≥57 FPS em **cada** janela, sem congelamentos ou pacotes incompatíveis. Se não qualificar, repetir a 30 FPS com SPS realmente compatível; ≥28,5 FPS nas três janelas vale apenas como progresso parcial. Resultado inconclusivo não autoriza promoção.
- [ ] Se ambas as ofertas ficarem em 3.1, localizar a restrição em oferta, resposta, vínculo ou SPS. Documentar o bloqueio e não iniciar C. Sem principal comprovado, marcar T4/T5 dependentes como bloqueadas; prosseguir apenas com diagnósticos independentes. Se a oferta nova perder vídeo antes disponível, vetar adoção geral.

### Task 4: Seleção e distribuição de banda com capacidades diferentes

**Files:** `app/src/{rtc,rtc_h264,rtc_quality_test,session,bitrate}.rs`, `app/src/video/h264.rs`. **Interfaces:** manter `Host::new`, `ReceiverCaps::accepts`, `Host::quality_feedback`; registrar motivo por receptor efêmero `principal|capacidade|rede|sem_encoder|aguarda_idr` no diagnóstico opcional.

- [ ] Acrescentar `browser_mixed_late_promotion` com entrada limitada durante promoção e falha do leve: `assert_eq!(incompatible_packets,0); assert_eq!(stale_packets,0); assert!(healthy_pts.windows(2).all(|p|p[1]>p[0])); assert_eq!(healthy_profile,VideoProfile::Main);`. Provar ausência de rebaixamento por tipo de aparelho e de promoção antes de IDR após rebind.
- [ ] Executar `cargo test --lib browser_mixed` contra R3 e registrar a falha de seleção. Incorporar somente a oferta qualificada na T3 ao candidato. Manter nível, perfil, SPS, formato, geração, rota, reserva e IDR completo como condições de admissão. Revalidar indisponibilidade, tentativas após 5/10 s e suspensão ociosa.
- [ ] Testar `browser_budget_transitions` sobre reservas observadas por perfil após estabilização: `assert_eq!(reservations,[8000;4]); assert_eq!(mixed,[10000,10000,10000,2000]); assert!(peak_reserved<=32000); assert!(relay_or_unknown_max<=8000);`. Usar feedback real de 1–4 receptores, restrição e recuperação, sem escrever o estado pendente à mão. Confirmar redução a 30 FPS antes de reduzir resolução por banda nos formatos permitidos.
- [ ] Rodar `cargo test --lib rtc::`, `cargo test --lib bitrate::` e repetir T3 com a configuração normal do candidato. Esperar zero falhas e repetir a classificação. Registrar eventual limitação por orçamento sem mudar a preferência.

### Task 5: Nitidez do principal recebido

**Files:** `scripts/keep-video{,.test}.mjs`, `app/src/video/bench.rs`, relatório. **Interfaces:** reutilizar `recoveryMs(frames,stopMs,threshold)`; obter `threshold` de passagem estática independente da mesma imagem final, formato e taxa, nunca do fim da própria passagem.

- [ ] Testar `recuperacao_persistente`: `assert.equal(recoveryMs(degradada,45000,referencia),null)` para 15 s abaixo da referência; rejeitar janelas com lacuna. Rodar `node --test scripts/keep-video.test.mjs` antes e depois de separar a referência do cálculo. Fixar e publicar limiar antes da comparação.
- [ ] Repetir sombras/legendas, panorama, partículas e controle estático, três vezes por cadência viável, com diretórios exclusivos. Medir SSIM, tempo até 500 ms sustentados, picos de 100 ms/1 s e p95/p99. Não confundir payload com rede nem 30 com 60 FPS.
- [ ] Só com autorização comparar controle, candidato e `/share` na mesma cena; registrar codec, formato e taxa efetiva. Diferença de taxa acima de 5% ou formatos distintos tornam a comparação apenas perceptual. Sem principal recebido, não concluir sobre sua nitidez.

### Task 6: Isolar o engasgo móvel

**Files:** `scripts/keep-receiver{,.test}.mjs`, `app/src/diagnostics.rs`, relatório. **Interfaces:** `summarizeReceiver(rows).audioIntervals`, contadores das filas e estágios R3.

- [ ] Validar `audio_independe_do_video` com `assert.equal(result.audioIntervals.length,4)` em cinco amostras de áudio contínuo durante troca de vídeo; reinício da trilha de áudio deve cortar o intervalo. Rodar `node --test scripts/keep-receiver.test.mjs` e `cargo test --lib slow_audio_peer`; exigir entregas completas ao saudável e salto RTP de 1.920 após descarte.
- [ ] Após autorização, repetir a mesma cena no Firefox e Chrome do mesmo celular, com rede, volume e saída fixos. Marcar horários dos engasgos e correlacionar com jitter, perdas, compensações, descartes e filas. Variar uma condição por vez: Wi-Fi/dados, alto-falante/Bluetooth, outro aparelho ou outro emissor. Registrar indisponibilidade de estatísticas separadamente do relato.
- [ ] Entregar tabela de condições e primeiro desvio observado. Se reproduzido, definir teste de regressão antes de alterar o estágio responsável; sem causa demonstrada manter Opus e buffers. Não atribuir ao PC ou telefone por exclusão.

### Task 7: Custo do principal ocioso

**Files:** `scripts/keep-gpu.ps1`, `app/src/{diagnostics,video/pipeline,video/pipeline_light}.rs`, relatório. **Interfaces:** `diagnostics_gpu_matrix`, `Converter::convert_owned`, `LightControl::deactivate`.

- [ ] Verificar dependência da imagem `latest` e SPS. Em bancada `cfg(test)` comparar codificação normal contra omissão apenas da submissão principal após inicialização, quatro cópias leves, mesma fonte. Rodar `powershell -File scripts/keep-gpu.ps1 -KeepPid <PID do ensaio> -Seconds 60 -OutDir <diretório exclusivo>` em três pares alternados; separar motores e contabilizar CPU, cadência e atrasos.
- [ ] Testar `idle_main_keeps_light_current` em movimento, repouso e troca de fonte: `assert_ne!(first_hash,moving_hash); assert_eq!(stale_frames,0); assert!(first_main_is_compatible_idr); assert!(pts.windows(2).all(|p|p[1]>p[0]));`. Rodar `cargo test --lib idle_main_keeps_light_current -- --ignored --nocapture` antes e depois da experiência.
- [ ] Exigir economia acima da amplitude do controle e ausência de piora de retomada fora da variação. Nunca retirar conversão compartilhada nem impedir verificação inicial do principal. Sem evidência manter produção intacta; se viável, testar regressão no candidato e repetir T3/T4 antes do aceite.

### Task 8: Validar o conjunto e decidir

**Files:** relatório de resultados e inventário cumulativo. **Interfaces:** tabela por versão, cena, receptor efêmero, perfil, formato decodificado, taxa, pausas e áudio; SHA-256 de cada release.

- [ ] Exigir saída zero em `cargo fmt --check`, `cargo clippy -j 2 --all-targets -- -D warnings`, `cargo test -j 2 --quiet`, `cargo build --release --locked -j 2`, `node --test 'scripts/*.test.mjs'` e `git diff --check`. Inventariar ignorados e não rastreados.
- [ ] Rodar serialmente `cargo test --lib <filtro> -- --ignored --nocapture` para `hardware_annex_b_sps_for_both_profiles`, `hardware_quality_switch_round_trip_1080p60`, `receiver_caps_late_hardware`, `the_light_encoder_runs_on_demand_at_30_fps`, `light_demand_can_start_on_a_cached_picture` e novos ensaios aplicáveis. Exigir pelo menos um teste por filtro e zero falhas. Conferir hash de cópia exclusiva e controles. Revisão cumulativa antes da live.
- [ ] Após autorização específica, confirmar primeiro a resposta natural e vídeo efetivo em Edge e Firefox móvel. Com nova autorização para live de 30 min, seis blocos de 5 min: um PC, dois PCs, celular, quarto receptor, restrição/recuperação individual controlada, movimento e filme. Salvar agregados antes de recargas; não interferir em rede de terceiros.
- [ ] Registrar por objetivo `aprovado`, `parcial`, `reprovado` ou `inconclusivo`. Exigir principal nos capazes, 1080p60 comprovado para esse aceite, recuperação sem penalizar saudáveis, áudio sem engasgos perceptíveis e ausência de regressão de recursos e interface. Identificar navegadores, máquinas sem NVIDIA e rotas não testadas. Preservar o controle e não promover com pendências.
