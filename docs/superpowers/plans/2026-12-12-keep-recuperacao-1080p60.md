# Keep — recuperação de 1080p60 em H.264: plano de execução

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** demonstrar 1920×1080 a 60 FPS no Chromium com o H.264 real do Keep, preservar a prioridade por espectador e identificar o que ainda impede a adoção.

**Architecture:** testar o caminho RTP da T84 antes de investir em um receptor experimental. Se bloqueado, separar a prova do decodificador WebCodecs da prova de transporte por DataChannel. Manter áudio RTP, orçamento único e retorno automático ao leve compatível.

**Tech Stack:** Windows, Rust stable MSVC, Media Foundation, `webrtc` 0.17.3, Tokio, Node, Chromium temporário, WebCodecs. Sem novas dependências previstas.

**Spec:** [Desenho aprovado](../specs/2026-12-12-keep-recuperacao-1080p60-design.md).

**Estado:** planejamento. A primeira ação da execução será T1, sem abrir navegador. O plano não autoriza execução, live, alteração de receptor publicado nem instalação.

## Global Constraints

- `ajustes-interface`, sem commits, sem tocar no site, `/share`, servidor ou `bitrate-upload`. Preservar o trabalho local, inclusive não rastreado. Nenhum reset ou limpeza global.
- H.264 exclusivo. Máximo dois encoders de hardware: Main compartilhado e Light sob demanda até 960×540p30 a 1.500–2.000 kbps. Não editar SDP/SPS ou relaxar `ReceiverCaps`.
- Vídeo reservado ≤32.000 kbps por sala, TURN/rota incerta ≤8.000 por cópia. Sondagem T84 limitada a 2.000 kbps, 20 s e intervalo de 60 s. Dados experimentais apenas com rota local direta confirmada e sobra; sem tomar empréstimo.
- Opus estéreo 48 kHz/128 kbps, mixer, ganhos, atalhos, bandeja e repouso preservados. Sem transmitir desktop, câmera ou microfone.
- Autorização específica **antes de cada rodada** com navegador ou live. Autorizações anteriores consumidas. Experimentação somente em loopback IPv4, perfis temporários, sem STUN/TURN externo. Simulações identificadas como tais.
- Não registrar mídia, SDP bruto, IPs, identificadores pessoais ou credenciais. Usar geração efêmera e eventos normalizados. Um ensaio de hardware por vez.
- Aplicar TDD nas alterações de comportamento: teste falha pela razão prevista → implementação mínima → mesmo teste passa → regressões. Um implementador e uma revisão independente por etapa executada, além da revisão cumulativa. Registrar evidências, pendências e decisão antes de avançar.

## Review Focus

1. **Capacidade aparente:** outro PT ou WebCodecs suporta 4.2, mas a trilha RTP negociada só aceita 3.1. T2 mantém o veto.
2. **Falso Full HD:** fonte ampliada, 1078 linhas, PTS repetido, aba oculta ou janela lenta encoberta pela média. T3 reprova ou marca inconclusivo.
3. **Perda de referência:** fragmentos atrasados, duplicados ou de geração anterior não podem alimentar deltas inválidos ou crescer sem limite. T5 exige novo IDR.
4. **Entrega dupla e pressão:** canal travado ou troca de rota não pode gastar a mesma reserva duas vezes nem afetar o áudio ou outros peers. T6 e T8 testam com barreira de escrita.
5. **Falsa fluidez:** decodificação rápida com atraso acumulado, áudio sem progresso ou apresentação congelada não pode passar. T7 separa os relógios.

---

## Caminho crítico

| Resultado observado | Próxima ação |
|---|---|
| T2 confirma que o Chromium da T84 não anuncia capacidade suficiente e não há hipótese nova | Registrar A bloqueada sem repetir ofertas. Executar T3 → T4. |
| T2 encontra evidência nativa suficiente | T3 → ensaio A em T7. Se aprovado no Chromium, pular T4–T6 e seguir para T8. |
| A falha apesar da negociação suficiente | Localizar o primeiro estágio divergente. Resolver falha comum à origem antes de testar B. Se o bloqueio for específico de RTP, ir a T4. |
| T4 falha com o bitstream real | Parar B. Separar incompatibilidade, erro de empacotamento, ausência de API e desempenho. Não construir transporte para um fluxo que não decodifica. |
| T4 passa | T5 → T6 → T7 via B → T8. Sucesso fora do Chromium é evidência complementar. |
| Falta autorização, hardware ou capacidade de medir | Registrar “não medido”, executar apenas trabalho local independente e não substituir evidência ausente por simulação. |

**R** = `docs/superpowers/plans/2026-12-12-keep-recuperacao-1080p60-resultados.md`, a criar somente na execução. Cada linha de R deve identificar hipótese, variante, fonte, versão, hash, teste, amostras, decisão e motivo. Manter o pacote de revisão local por etapa com cópia anterior e diff incluindo arquivos novos.

### Task 1: Preservar a T84 e validar os controles

**Files:** criar R. Ler [T84](2026-12-12-keep-prioridade-principal-resultados.md), [A/B](2026-12-12-keep-regressao-1080p60-resultados.md), [negociação](2026-12-12-keep-negociacao-resultados.md) e [WebCodecs e outros navegadores](2026-12-12-keep-entrega-share-resultados.md).

**Interfaces:** inventário de fontes e binários, base de comparação da T2 e da T8.

- [ ] Conferir `git branch --show-current`, `git rev-parse HEAD`, `git status --short -uall`. Base do planejamento `ee77bd90e63334f62576ca41bd60777aea194f16` com alterações locais; não presumir que HEAD identifica a T84. Preservar cópias e hashes dos arquivos afetados.
- [ ] Verificar `Get-FileHash` no executável isolado `%TEMP%\opencode\keep-priority-e170be5d-a2f0-460c-9051-6f111dbfb87a\release\keep.exe`: `E094440B317DF2EB1F99AD9B5E47787730E69F45019448D2DAC9AF587FD09EE7`. A T84 medida usou o binário de testes `D825D1F1…`, diferente do aplicativo. Se faltar algum artefato, registrar a lacuna, sem rotular outro build como T84.
- [ ] Conferir a evidência `.superpowers/sdd/2026-12-12-keep-prioridade-principal/task-84-final.json`, se disponível: 61 amostras visíveis, 1.812 quadros, 29,98 FPS, 960×540, zero perdas, descartes e congelamentos. Registrar que não comprova a carga de uma tela real.
- [ ] Executar os controles locais abaixo em `app/`. Esperado: testes encontrados, sem falhas. Anotar diferenças frente aos 780 testes Rust e 22 ignorados históricos, sem exigir uma contagem fixa.

```powershell
$env:CMAKE='C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$env:LOCALAPPDATA=(New-Item -ItemType Directory -Path "$env:TEMP\opencode\fhd-state-$([guid]::NewGuid())").FullName
$env:CARGO_TARGET_DIR=(New-Item -ItemType Directory -Path "$env:TEMP\opencode\fhd-build-$([guid]::NewGuid())").FullName
cargo test --offline --locked -j 2 --lib -- receiver_caps_ browser_bound delivery_regression_trace priority_turn_loss priority_light_timing --test-threads=1
```

Reutilizar esse destino isolado nas tarefas seguintes. Não sobrescrever `app/target/release`, T84, A ou R3.

### Task 2: Decidir se existe caminho RTP nativo

**Files:** inspecionar `app/src/{rtc_h264,rtc,rtc_quality_test,rtc_browser_test}.rs`, `app/src/video/h264.rs` e `scripts/keep-browser.mjs`. Alterar o filtro somente se um caso válido reproduzir um erro objetivo.

**Interfaces:** `ReceiverCaps::bound`, `ReceiverCaps::new`, `ReceiverCaps::accepts`, `Router::compatible`, `PeerVideo::authorize`, `write_video`; veredito em R `nativo_elegível | bloqueado | inconclusivo`.

- [ ] Rastrear oferta → resposta → PT/MID vinculado → SPS ativo → autorização → reserva → primeiro IDR → PT recebido. Conferir [RFC 6184 §8.2.2](https://www.rfc-editor.org/rfc/rfc6184#section-8.2.2). Não confundir seleção por MIME com aceitação do nível.
- [ ] Reusar os controles `receiver_caps_active_format`, `receiver_caps_limits`, `browser_bound_payload_and_rejection` e `delivery_regression_trace`. Exigir recusa para `42e01f` sem extensão, 4.2 só em PT estranho, MID incorreto e SPS inválido. Conferir positivo sintético de recepção efetiva 4.2: `120×68 = 8.160` blocos, `489.600/s`, dentro de `8.704` e `522.240/s`. Sintético valida o filtro, não o navegador.
- [ ] Só abrir nova investigação nativa se houver diferença concreta: outro PT **vinculável e aceito** com nível suficiente, extensão relevante ignorada ou nova versão com evidência natural diferente. Verificar `max-recv-level` hexadecimal com assimetria bilateral. Não repetir 3.1 versus 4.2, `getCapabilities` ou troca de autor da oferta sem hipótese distinta.
- [ ] Havendo positivo natural rejeitado, criar `fhd_native_bound_format` com parâmetros sanitizados e amostra de teste válida, exigir aceitação apenas no vínculo correto, rodar `cargo test --offline --locked -j 2 --lib fhd_native` antes e depois da correção no primeiro estágio defeituoso. Sem divergência comprovada, nenhuma mudança de produção. Registrar em R o ramo escolhido.

### Task 3: Preparar entrada e medição comuns

**Files:** `app/src/video/{capture,pipeline}.rs`, `app/src/rtc_browser_test.rs`, `scripts/keep-{browser,receiver,delivery}.mjs`. Criar `scripts/keep-fhd-metrics.mjs` e `scripts/keep-fhd-metrics.test.mjs` para o veredito conjunto; reutilizar coletores existentes.

**Interfaces:** `qualifyFhdRun(windows, targetFps)` recebe três janelas com geração, via, fonte, visibilidade, duração, quadros distintos, dimensão, progresso de áudio, pausas e erros; retorna `{status,reason,windows}`. Não preencher estatísticas RTP inexistentes em B.

- [ ] Escrever `fhd_native_source` e os testes Node: 3×3.420 quadros em 3×60.000 ms passam; 3.419 em uma delas não passam mesmo com média alta. Rejeitar 1920×1078, 720p ampliado como prova de detalhe, repetição de PTS, pausa ≥250 ms em movimento e reinício de geração. Lacuna >2 s entre leituras, aba oculta ou dado obrigatório ausente → inconclusivo. 1.710 quadros/60 s a 30 solicitados → parcial.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib fhd_native_source` e `node --test scripts/keep-fhd-metrics.test.mjs` (Node na raiz). Confirmar falhas de comportamento antes de implementar.
- [ ] Criar variante de teste `#[cfg(test)]` da origem com textura nativa 1920×1080, sequência visual, movimento determinístico, detalhe fino e flashes. Confirmar as dimensões **antes** do conversor. Preservar `TestPattern` 1280×720 original para comparação e repouso. Registrar encoder real, formato, SPS, PTS e taxas sem guardar imagens.
- [ ] Implementar a classificação. Contar `framesDecoded` por diferença em A e PTS únicos de saída em B. Medir apresentação separadamente. Fechar janelas contíguas pelo tempo real, sem arredondar FPS antes do julgamento. Reexecutar filtros e `node --test 'scripts/keep-*.test.mjs'` na raiz. Esperado: controles verdes em ambas as vias.

### Task 4: B1 — provar que WebCodecs aceita o H.264 do Keep

**Files:** `app/src/rtc_browser_test.rs`, `app/src/video/{pipeline,h264}.rs` (leitura); criar `scripts/keep-fhd-lab.html`, `scripts/keep-fhd-decoder.mjs` e `scripts/keep-fhd-decoder.test.mjs`. Servir apenas da bancada de testes.

**Interfaces:** `VideoFrame {data,time,keyframe,encoder_format,..}` → `decodeAccessUnit({epoch,seq,ptsUs,key,bytes})`. Ensaio Rust ignorado `fhd_decoder_local`; modo local `decode`.

- [ ] Testar espera de SPS/PPS + IDR, descarte de delta órfão, PTS repetido, nova geração, erro do decodificador e liberação de `VideoFrame`. Rodar `node --test scripts/keep-fhd-decoder.test.mjs` para vermelho e verde. Testes de protocolo não substituem decodificação.
- [ ] Reusar listener com verificação de origem e única sessão. Enviar 180 unidades Annex B completas do Main de hardware por WebSocket binário local, ordenado, sem gravar em disco. Limitar mensagem binária a 2 MiB mais cabeçalho, manter sinalização textual limitada separadamente. Não usar esse desvio diagnóstico no caminho B2.
- [ ] Derivar codec de `active_sps`; usar `VideoDecoder.isConfigSupported`, Annex B sem `description`, `EncodedVideoChunk` com PTS em µs. Validar saída real e liberar quadros em `finally`. Após os 180, reiniciar a partir de outro IDR e conferir o primeiro quadro da nova geração.
- [ ] **Com autorização B1**, executar `cargo test --offline --locked -j 2 --release --lib fhd_decoder_local -- --ignored --nocapture --test-threads=1` e abrir apenas o loopback indicado. Exigir 180/180 PTS e dimensões corretos, sem erro, mais reinício válido. Falhou → registrar a causa e parar B. Passou → T5, sem declarar 60 FPS sustentados.

### Task 5: B2 — transportar e reconstruir quadros com limites

**Files:** declarar em `app/src/rtc.rs` um módulo exclusivo de testes `app/src/rtc_fhd_lab.rs`; ligar a `app/src/rtc_browser_test.rs`. Criar `scripts/keep-fhd-channel.mjs`, `scripts/keep-fhd-channel.test.mjs`. Sem dependência de runtime no produto.

**Interfaces:** canais `keep-fhd-control-v1` confiável e ordenado, `keep-fhd-video-v1` com `ordered=false`, `max_retransmits=0`. `fragment(au, limit)` → mensagens binárias; `pushFragment(bytes, nowMs)` → quadro completo ou estado `waiting | need_idr | rejected`.

- [ ] Fixar vetor idêntico Rust/JS em ordem de rede: versão e flags `u8`, época e sequência `u32`, PTS `u64` em µs, índice e quantidade `u16`, tamanho total `u32`. Cabeçalho de 26 bytes. Validar tamanho máximo SCTP dos dois lados e limitar cada mensagem completa a 16 KiB ou menos. Recusar limites inviáveis e valores não representáveis.
- [ ] Criar `fhd_channel_` e testes Node com inversão de ordem, repetição, conflito, fragmento perdido, salto de sequência, época vencida, quadro >2 MiB, quinto quadro simultâneo e expiração em 100 ms. Conferir limite antes de alocar e expiração mesmo sem novo pacote.
- [ ] Executar `cargo test --offline --locked -j 2 --lib fhd_channel_` e `node --test scripts/keep-fhd-channel.test.mjs` antes e depois. Implementar remontagem até quatro quadros, entrega em ordem, duplicatas idênticas ignoradas, quebra de cadeia → descartar deltas, solicitar IDR coalescido. Interromper em reinício ou overflow de sequência até nova época.
- [ ] Criar canais na mesma `RTCPeerConnection` antes da oferta, apenas no modo de laboratório. Trocar `hello → ready | reject` com versão, formato, limites e época. Testar dois peers Rust locais sem rede externa. Nenhum byte de vídeo por dados antes de `ready`. Não apresentar o `ready` como prova de capacidade RTP.

### Task 6: B3 — conectar a prioridade e garantir o retorno ao leve

**Files:** `app/src/{rtc,rtc_fhd_lab,rtc_browser_test,rtc_quality_test}.rs`, `scripts/keep-fhd-{channel,decoder}.mjs`; consultar `rtc_priority.rs` e `session.rs`. Toda ligação experimental sob `#[cfg(test)]`.

**Interfaces:** `LabMode::{Rtp,Preparing,Data,Returning}`, chave `(geração do peer, época de mídia)`. Separar `can_request` de RTP da elegibilidade de dados. Manter a cobrança total de `Host::charged_kbps` sob a mesma trava de peers.

- [ ] Escrever `fhd_switch_` com barreira de escrita: pendência cancelada, rota direta→incerta, saldo insuficiente, peer removido, resposta antiga, IDR inválido, rejeição antes da primeira imagem e retorno. Asserções: zero Main RTP para 3.1; áudio progride; nenhuma dupla entrega, cobrança liberada cedo ou redução dos saudáveis.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib fhd_switch_ -- --test-threads=1`. Confirmar vermelho. No modo B iniciar por Light autorizado; confirmar capacidade do decoder, rota direta e saldo. Reservar o **custo integral** do Main antes de admitir dados, sem usar a prova RTP de outro peer nem marcar o participante como saudável automaticamente.
- [ ] Capturar uma referência aos bytes compartilhados do Main antes do filtro **apenas para o canal de laboratório**. Preservar `authorize` e `write_video` no RTP. Um escritor por destinatário, sem `await` sob trava. Revalidar época, rota, reserva, formato e prazo ao enviar. Drenar o caminho anterior ou cobrar todo o custo concorrente até a conclusão.
- [ ] Limites iniciais do laboratório: até dois quadros aguardando envio, até quatro em remontagem, até quatro enfileirados no decoder. Pausar a produção de fragmentos ao atingir 256 KiB em `buffered_amount`, retomar abaixo de 64 KiB. Medir fila e idade no emissor e confirmar sequência apresentada pelo receptor. Ao exceder 250 ms de atraso em movimento, invalidar cadeia e pedir IDR; duas ocorrências em 5 s ou 2 s sem primeira imagem/progresso → retornar ao RTP. Testar com relógio injetado. Não acumular espera indefinida por drenagem.
- [ ] No retorno, invalidar época, cessar dados, liberar `VideoFrame`, manter Opus, solicitar IDR RTP atual e conferir continuidade de timestamps. Sem vaga, só áudio. Repetir `fhd_switch_` e `cargo test --offline --locked -j 2 --lib -- priority_ slow_audio_peer_isolated browser_mixed_late_promotion --test-threads=1`. Exigir controles T81–T84 verdes. Sem controle de congestionamento validado para internet, B continua só local.

### Task 7: Medir a via escolhida no Chromium

**Files:** `app/src/rtc_browser_test.rs`, `app/src/audio/opus.rs` (reuso), `scripts/keep-{browser,receiver,fhd-metrics}.mjs`; na via B também `scripts/keep-fhd-{lab.html,decoder.mjs,channel.mjs}` e `app/src/rtc_fhd_lab.rs`. Atualizar R.

**Interfaces:** ensaio ignorado `fhd_delivery_local`; `KEEP_FHD_MODE=rtp|data`. Cada linha do coletor indica via, geração, tempo monotônico, resolução, progresso de áudio, FPS decodificado/apresentado e integridade do fluxo.

- [ ] Implementar testes `fhd_sync_` e Node para pulsos ausentes, diferença de relógio, drift, amostra oculta, saída sem apresentação e fila crescente. Gerar flashes e pulsos Opus com origem comum; medir em Web Audio antes de silenciar a saída e alinhar ao relógio de apresentação. Em A usar callbacks do vídeo; em B registrar PTS desenhado por ciclo de apresentação, descartes e atraso. Distinguir desenho de confirmação física do monitor.
- [ ] Preparar `fhd_delivery_local` sobre a origem nativa T3 e validar offline encerramento, origem e isolamento. Em A exigir PT recebido igual ao vinculado, SPS permitido e zero incompatíveis. Em B medir unidades reconstruídas e saídas de `VideoDecoder`, sem atribuir estatísticas do RTP ao canal de dados.
- [ ] **Após autorização específica da via**, em `app/` definir `$env:KEEP_FHD_MODE='rtp'` ou `'data'`, executar `cargo test --offline --locked -j 2 --release --lib fhd_delivery_local -- --ignored --nocapture --test-threads=1`. Abrir Chromium temporário e aba visível na origem local anunciada. Encerrar no fim ou em falha, em até 300 s de sessão. Registrar a versão e hash do emissor de teste.
- [ ] Medir 30 s de aquecimento + três janelas consecutivas ≥60 s. Exigir em **cada** janela 1920×1080, ≥57 FPS decodificados, apresentação contínua, nenhum congelamento, áudio avançando e zero envio incompatível. Publicar contadores e duração, FPS de apresentação, perdas/lacunas, atraso e filas, sem mascarar ausência de dados.
- [ ] Conferir p95 de diferença absoluta áudio/vídeo ≤100 ms, máxima ≤200 ms, variação do desvio inicial/final ≤50 ms. Sem medição confiável, marcar sincronismo pendente. Uma rodada parcial a 30 FPS exige autorização própria; não substitui a de 60. Registrar a decisão pelo caminho crítico.

### Task 8: Convivência, regressão e decisão de produto

**Files:** `app/src/{rtc_quality_test,rtc_browser_test}.rs`, módulos experimentais se B, R. Preservar os coletores existentes.

**Interfaces:** testes `fhd_mixed_`; relatório final por via com `comprovado | pendente | regressões | decisão`.

- [ ] Testar com peers controlados: saudável sozinho, entrada tardia de 3.1, baixa demanda, perda e retorno de um, todos sob pressão, rota incerta, cinco TURN simulados, orçamento cheio, desconexão com escrita retida. Exigir isolamento, retomada por IDR, limites de banda, continuidade de Opus e comportamento T84 sob pressão comum.
- [ ] `cargo test --offline --locked -j 2 --lib -- fhd_mixed_ priority_ --test-threads=1`. Comparar alvos, cadência, resolução e reservas do saudável antes/durante/depois. Verificar que o receptor limitado não tira o saudável do principal. Em B, simular perda de mensagens e fechamento do canal de dados sem fechar o áudio.
- [ ] **Com autorização distinta**, validar dois receptores reais simultâneos, um no principal e outro no leve. Estender apenas o servidor local de testes para duas sessões correlacionadas à mesma fonte e ao mesmo Host, sem duplicar encoder. Confirmar as duas páginas visíveis, entrada, permanência por três janelas e saída do segundo. Sem duas sessões reais válidas, não declarar convivência real. Não usar o `/share` nesta tarefa.
- [ ] Rodar verificações finais abaixo; registrar contagens, ignorados, hashes e diferenças frente ao controle. Confirmar que o build normal não contém a rota experimental. Sem alterações de produção, um release comum não incorpora o protótipo.
- [ ] Revisar o diff acumulado, inclusive novos arquivos. Se A passar, recomendar apenas a mudança nativa demonstrada para avaliação posterior. Se só B passar, propor projeto separado para integrar o receptor web, validar rede real, congestionamento, compatibilidade e reversão antes de adoção. Se nenhuma passar, manter T84, publicar o primeiro impedimento e não promover. Reversão do laboratório: encerrar sessão, desativar modo experimental e usar controle por hash.

```powershell
# Em app/, ambiente da T1; verificar saída zero a cada comando.
cargo fmt --check
cargo clippy --offline --locked -j 2 --all-targets -- -D warnings
cargo test --offline --locked -j 2
cargo build --offline --locked --release -j 2
cargo test --offline --locked -j 2 --release --lib hardware_annex_b_sps_for_both_profiles -- --ignored --test-threads=1
Get-FileHash "$env:CARGO_TARGET_DIR\release\keep.exe"
```

```powershell
# Na raiz, conferir testes executados e inventário antes/depois.
node --test 'scripts/*.test.mjs' 'design/*.test.mjs'
git diff --check
git status --short -uall
```
