# Keep — entrega de vídeo do `/share` ao Full HD no aplicativo · Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Identificar por que espectadores recebem 540p e entregar H.264 em 1920×1080 a 60 FPS aos receptores compatíveis, mantendo vídeo leve para quem precisa.

**Architecture:** Comparar o WebRTC do navegador com o emissor Rust, da captura à decodificação, no mesmo receptor. Isolar a primeira divergência que explica a resolução. Só implementar no Keep uma solução demonstrada em bancada; se depender de nova arquitetura, decidir antes de construir.

**Tech Stack:** Windows, Rust, Media Foundation, webrtc-rs, JavaScript, WebRTC Stats, Node, PowerShell.

**Spec:** `docs/superpowers/specs/2026-12-12-keep-negociacao-real-design.md` (limites e aceite). Base: `docs/superpowers/plans/2026-12-12-keep-negociacao-resultados.md`, T2–T8. Proposta para revisão, sem autorização de execução externa.

## Global Constraints

- Decisão do usuário: manter exclusivamente H.264 nos dois perfis do Keep, com Media Foundation. Outros codecs observados no `/share` servem apenas de referência; não prototipar nem adicionar alternativas de codec.
- `ajustes-interface`, sem commits. `/share`, servidor e `bitrate-upload` somente como referências, sem modificações. Preservar R3 por hash. Revisão independente após cada tarefa e cumulativa no fim.
- Cada rodada externa requer autorização específica, inclusive `/share`, outros navegadores reais fora da bancada e live final. Só mídia sintética local por padrão. Não persistir mídia, SDP bruto, IP, links de sala, credenciais ou IDs privados.
- Dois encoders por hardware no máximo, principal compartilhado e leve sob demanda até 960×540p30 a 1.500–2.000 kbps. Orçamento de vídeo 32.000 kbps, rota incerta ou TURN até 8.000 kbps por cópia. Sem NVENC direto. Preservar áudio Opus estéreo 48 kHz/128 kbps, interface, atalhos, bandeja, mixer e repouso.
- Uma negociação por conexão. Não adulterar SDP, SPS, preferências ou capacidades do receptor. Não forçar Full HD nem desabilitar a proteção de compatibilidade. Sem perfil intermediário automático.
- Registrar no novo `docs/superpowers/plans/2026-12-12-keep-entrega-share-resultados.md` (R) evidência, comando, resultado e decisão por tarefa. Para código: teste vermelho, mudança mínima, teste verde, revisão. Cargo em `app/`, offline, `-j 2`, `LOCALAPPDATA` exclusivo por processo de teste; hardware em série.

## Review Focus

1. Uma janela e um monitor podem selecionar codecs diferentes no modo automático; registrar superfície e modo efetivo (T1/T3).
2. Codec preferido, PT de retransmissão e tamanho CSS não comprovam o vídeo decodificado (T2).
3. Reconexão, troca de codec, geração ou reset de contador não podem juntar amostras incompatíveis (T2).
4. Uma resposta H.264 3.1 sem extensões não autoriza SPS 4.0/4.2, mesmo se outro emissor parece funcionar (T4/T5).
5. Um receptor lento ou recém-chegado não deve derrubar os demais nem consumir reservas duplicadas (T6).

---

### Task 1: Mapear a referência e congelar o controle

**Files:** ler `../peek-main/README.md`, `../peek-main/src/app/{rtc,useHost}.ts`, receptor correspondente, `app/src/{rtc,rtc_h264,session}.rs`, `app/src/video/h264.rs`; criar R.

**Interfaces:** tabela `origem | versão | superfície | modo | captura | codecs por ordem | limite por cópia | política de adaptação | evidência`.

- [ ] Registrar `git status --short`, `git rev-parse HEAD` e `Get-FileHash app/target/release/keep.exe`. R3 esperada `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C`. Preservar cópia exclusiva antes de builds. Identificar revisão local do site; se não for possível vinculá-la à versão publicada, marcar essa diferença.
- [ ] Rastrear captura, `resolveOptimize`, `preferScreenCodecs`, `addTransceiver`, `tuneSender`, oferta, resposta e reprodução. Conferir se o receptor altera parâmetros. Registrar se a mudança de modo afeta a negociação já feita ou só novas conexões.
- [ ] Conferir na cópia local: automático monitor → movimento → H.264 primeiro, manter FPS; janela → detalhes → VP9 primeiro, manter resolução. Testar cálculo `min(8.000, floor(32.000/n))` em kbps: 1/4/5 espectadores → 8.000/8.000/6.400. Distinguir limite de taxa real.
- [ ] Confrontar com seleção `ReceiverCaps::accepts` e motivo do roteador. Importar as 12 janelas anteriores como histórico do Chromium, sem extrapolar ao `/share`, Edge ou celular. Não repetir a troca isolada de oferta 3.1 → 4.2 já reprovada.

### Task 2: Medir emissores diferentes com a mesma régua

**Files:** criar `scripts/keep-delivery.mjs`, `scripts/keep-delivery.test.mjs`; reutilizar `scripts/keep-receiver.mjs`, `scripts/keep-browser.mjs` e `app/src/rtc_browser_test.rs` apenas na bancada.

**Interfaces:** `summarizeDelivery(rows, fps)` → `{status, codec, width, height, decodedFps, receivedKbps, reason}`. Cada linha contém `ms`, geração local efêmera, visibilidade, codec do RTP primário, dimensões das estatísticas e do vídeo, contadores cumulativos de bytes, quadros decodificados/descartados, perdas, congelamentos e duração. Guardar separadamente formato e FPS de captura, saída e motivo de limitação quando disponíveis.

- [ ] Escrever testes `primary_codec`, `continuity`, `rate_thresholds`. Para 60.000 ms e 60.000.000 bytes esperar 8.000 kbps; em 1080p, 3.420 quadros passam a 60, 3.419 falham, 1.710 a 30 valem só parcial. 540p a 60 reprova. RTX não substitui o codec primário. Ausência de dado obrigatório, divergência de dimensões, troca de geração/codec ou reset intermediário → inconclusivo.
- [ ] Executar `node --test scripts/keep-delivery.test.mjs` e confirmar falhas pelos casos novos.
- [ ] Implementar agregação de `inbound-rtp` de vídeo ligado a `codecId`, usando `8 × ΔbytesReceived / Δms` e `1000 × ΔframesDecoded / Δms`. Usar `videoWidth/videoHeight` como conferência. Não aplicar ao `/share` as exigências privadas do Keep de PT 102, perfil Main e geração do encoder. Manter `qualifyWindow` intacta para o aceite do Keep.
- [ ] Executar `node --test 'scripts/*.test.mjs'`; exigir zero falhas. Ensaiar leitura local em conexão sintética, sem alterar a página publicada. Se não houver acesso às estatísticas, registrar ND; não substituir por resolução solicitada.

### Task 3: Identificar a entrega real do `/share`

**Files:** R; coletor de T2; `../peek-main/src/app/rtc.ts` somente leitura.

**Interfaces:** uma linha por janela, com origem, modo, navegador/versão, rota, codec/PT ativos, parâmetros H.264 sanitizados quando aplicáveis, captura → saída → recepção, taxa, FPS, perdas, descartes e congelamentos.

- [ ] Preparar cena sintética 1920×1080p60 com movimento contínuo e contador visível. Fixar máquina, receptor Chromium, rede, superfície, um espectador e aba visível. Usar conexões novas. Fazer primeiro o controle local do Keep, identificando o binário ou a bancada por versão.
- [ ] Solicitar autorização para a rodada `/share`. Com o usuário iniciando o compartilhamento, observar a sessão por estatísticas WebRTC locais, sem mudar o site. Começar por movimento, que prioriza H.264. Comparar detalhes na mesma superfície; conferir automático separadamente em monitor e janela. Se a interface não expuser um modo, marcar indisponível.
- [ ] Aquecer 30 s após a primeira imagem estável e medir 3 × 60 s por caso, amostras de 1 s. Ligar `outbound-rtp` e `inbound-rtp` ao codec ativo de cada ponta. Anotar `qualityLimitationReason`, escalonamento e rota se disponíveis. Não deduzir SPS pelo SDP. Registrar divergências entre site local e publicado.
- [ ] Obter autorização separada para R3 no mesmo percurso externo, se necessário. Comparar primeiro a resolução, depois FPS. Só comparar nitidez com formatos iguais e taxa efetiva dentro de 5%. Se `/share` não entregar Full HD, registrar o melhor formato **medido** e continuar o diagnóstico sem supor que seja referência de 1080p.

### Task 4: Isolar a primeira divergência e decidir a solução

**Files:** R; ler `app/src/{rtc,rtc_h264,rtc_quality_test}.rs`, `app/src/video/h264.rs` e o caminho WebRTC ativo identificado em T1–T3.

**Interfaces:** decisão documentada `evidência → hipótese → experimento de uma variável → resultado → caminho permitido`.

- [ ] Separar quatro situações: captura já reduzida; encoder reduzido por CPU/banda; principal produzido mas vetado na negociação/seleção; vídeo enviado sem decodificação estável. Correlacionar por conexão e intervalo. Se houver mais de uma hipótese, testar uma de cada vez.
- [ ] **H.264 em Full HD:** comparar perfis, direção, modo, assimetria, `max-recv-level`, `max-fs`, `max-mbps`, PT e vínculo. Recalcular 8.160 macroblocos/quadro e 489.600/s para 60 FPS. Reproduzir em teste Rust com parâmetros sanitizados. Se a referência exceder o anunciado, isso não autoriza imitar o comportamento. Exigir base normativa e compatibilidade do fluxo real.
- [ ] **Outro codec em Full HD:** registrar o resultado como referência visual apenas. Se o `/share` não negociar H.264, montar controle local navegador → navegador com fonte sintética e H.264 como único codec de vídeo primário oferecido pelo emissor via API nativa, receptor sem alterações. Separar esse controle do resultado natural do site. Medir os mesmos campos de T3. Se o navegador não oferecer H.264 por essa API, registrar indisponibilidade.
- [ ] **Sem caminho demonstrado:** registrar bloqueio e pedir decisão sobre investigação adicional. 720p30 pode ser avaliado separadamente sob autorização; não equivale à meta. Não avançar para produção por eliminação.
- [ ] Entregar uma hipótese reproduzível e o teste que deve mudar de vermelho para verde. Só seguir T5 com um caminho H.264 compatível definido. Se depender de mudar o receptor web ou a arquitetura, parar para desenho e aprovação próprios, mantendo H.264.

### Task 5: Provar a correção na bancada do Keep

**Files:** `app/src/{rtc_browser_test,rtc_quality_test,rtc_h264,rtc}.rs`, `app/src/video/h264.rs`, `scripts/keep-browser.mjs`, R. Escopo desta tarefa: H.264 compatível comprovado em T4.

**Interfaces:** `ReceiverCaps::accepts(sps, width, height, fps) -> bool`; seleção por receptor; `qualifyWindow(rows, fps)`. Não adicionar parâmetros à interface pública do aplicativo.

- [ ] Criar regressão `delivery_reference` para a divergência observada. Exigir aceitação apenas do caso válido e rejeição de 3.1 sem extensões perante 1080p, PT inválido, SPS incompatível e geração antiga. `cargo test --offline -j 2 --lib delivery_reference` deve falhar no caso positivo pelo motivo de T4. Se já passa, investigar o próximo estágio em vez de alterar o filtro.
- [ ] Implementar primeiro em `cfg(test)` a menor variação no estágio comprovado. Conferir verde no filtro e preservar a resposta natural. Comparar controle e variação no Chromium local em sessões isoladas com a cena T3.
- [ ] Exigir três janelas de 1920×1080 ≥57 FPS cada, sem congelamento, pacote incompatível ou quebra de continuidade, PT vinculado e recebido iguais e SPS compatível. Testar 30 FPS se necessário: ≥28,5 nas três janelas é parcial. Sem Full HD parar e voltar à decisão T4.
- [ ] Somente se aprovado para o candidato, transferir a mudança mínima ao caminho real do Keep. Repetir os testes sem atalho de bancada. Registrar o que foi alterado e como voltar à R3.

### Task 6: Validar distribuição e recuperação

**Files:** `app/src/rtc_quality_test.rs`, `app/src/{rtc,session,bitrate}.rs`, R.

**Interfaces:** `Host::quality_feedback`, controlador de taxa e limite de FPS existentes; audiência, reservas, perfil e motivo por receptor.

- [ ] Reutilizar `browser_mixed` e `bandwidth_feedback_orders`. Adicionar regressão `delivery_mixed` se faltar cobertura: capaz sozinho → limitado tardio → outro capaz → saída/reentrada. Exigir principal mantido no saudável, leve só onde necessário, sem duplicar reservas, troca por IDR compatível e PTS crescente.
- [ ] Reproduzir quedas individuais, globais graduais e bruscas com estimativas e bytes por tempo reais do controlador. Verificar tentativa de 30 FPS antes de sacrificar resolução sob pressão global, sem atrasar proteção contra formato incompatível. Se a queda brusca ainda pular essa etapa, registrar falha separada e corrigir somente após reproduzir o motivo.
- [ ] Conferir soma das cópias e reservas ≤32.000 kbps, TURN/incerta ≤8.000 por cópia e recuperação sem oscilação. Rodar `cargo test --offline -j 2 --lib -- rtc:: bitrate:: slow_audio_peer --test-threads=1`. Exigir zero falhas e conferir número de testes por cenário.

### Task 7: Aceite real, revisão e reversão

**Files:** R, inventário de alterações e cópia exclusiva da release fora da árvore de trabalho.

- [ ] Rodar `cargo fmt --check`, `cargo clippy --offline -j 2 --all-targets -- -D warnings`, `cargo test --offline -j 2`, `cargo build --offline --release --locked -j 2`, `node --test 'scripts/*.test.mjs' 'design/*.test.mjs'` e `git diff --check`. Exigir saída zero. Repetir os filtros de hardware e bancada aplicáveis do relatório T8 em série. Conferir hashes, ignorados e arquivos não rastreados.
- [ ] Revisar cumulativamente antes da rodada externa. Pedir autorização específica para Edge e Firefox móvel e, separadamente, para a live de 30 min. Medir os formatos no receptor. Sem estatísticas móveis, classificar a entrega nesse dispositivo como inconclusiva.
- [ ] Live: seis blocos de 5 min — PC capaz, segundo PC, celular, quarto receptor, restrição e recuperação controladas, movimento e filme. Registrar FPS, resolução, taxa, pausas, áudio e custo CPU/GPU. Comparar por receptor com R3 e `/share`; documentar rotas e hardware não testados.
- [ ] Aprovar somente com 1080p60 comprovado nos capazes sob banda suficiente, isolamento, recuperação, limites e ausência de regressões. Publicar tabela por objetivo, inclusive pendências. Se falhar, manter R3 sem sobrescrever o executável do usuário. Sem publicação automática.
