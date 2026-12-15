# Keep — investigação de 1080p60, 12/12/2026

## T1 — controles e linha do tempo

**Priorizar A contra B.** O registro da live atribui a observação ao candidato A. O vínculo é provável: falta um registro de lançamento que identifique o executável do processo por hash ou caminho inequívoco. A0 fica reservado para desempate autorizado.

| Rótulo | Arquivo | SHA-256 | Vínculo com a live de 11/12 | Fontes disponíveis | Confiança | Diagnóstico disponível |
|---|---|---|---|---|---|---|
| A | `keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe` | `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE` | Candidato indicado na matriz | V/7-before e 7-after; N/1-before | Build confirmado; uso provável | Log agregado por perfil e trocas, estatísticas do Chromium; sem parâmetros simultâneos de negociação |
| A0 | `keep-video-diagnostics-dual-e9e9ea44-a7ec-444d-a939-5dd559c6338d.exe` | `DE53F43C194A1645030257900CDBDB1B778B1D69D8776D0DAFEE3121F13B0497` | Sem vínculo demonstrado | V/1-before, referência anterior | Controle dual confirmado; correspondência do fonte incerta | Referência com log por perfil; sem coleta da live atribuível a A0 |
| B | `keep-task14-r3-3ea269d9-5640-41ef-a4da-3406f54d12a8.exe` | `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C` | Sem vínculo; revisão de 12/12 | N/14-after e G/1-before | Build R3 confirmado; fontes correlatas | Pré-teste do emissor; PT, SPS e recepção em bancada separada |
| Local | `app/src` em `ajustes-interface` | `64F8D356E47ACAA9D5AD6707439A4BC51019E59234BF80F1D28F66E785F76170` (só `rtc.rs`) | Sem vínculo | Árvore modificada sobre `ee77bd90e63334f62576ca41bd60777aea194f16` | Distinta das fontes de referência B | `diagnostics.rs`, `rtc_browser_test.rs`, `rtc_quality_test.rs` |

Originais e cópias em `%TEMP%\opencode`; para cada cópia antepor `t1-1576c8e9-dcf7-40cb-82fc-462b2e97f458-` ao nome da tabela. Criação exclusiva; SHA-256 de cada par conferido contra o brief. O `app/target/release/keep.exe` encontrado ainda tem o hash de B; não representa uma compilação verificada da árvore atual.

### Evidências e limites

- **11/12, UTC.** V/task-1-report.md documenta a preservação de A0 (cópia criada às 20:34:23; original e manifesto também conferidos). V/task-7-report.md registra o build release de A e a igualdade com o artefato de saída, ainda antes do aceite externo. A foi gravado às 21:45:34 e copiado às 21:45:40. [Medições, linhas 15–43](2026-12-11-video-medicoes.md) registram início do Keep às 21:46:15 UTC (18:46:15 local), atribuem a live observacional ao candidato e deixam o controle dual sem rodada autorizada. Os horários corroboram essa atribuição documental; não identificam o processo.
- **Recepção de 11/12.** Chromium, 18:48:37–19:18:36 UTC−3: 64.188 quadros decodificados em 1.071 s acumulados de 1080p60, 59,93 FPS e 9,91 Mbps. Aproximadamente 807 s visíveis nesse grupo, sem comprovação de continuidade. Também houve 251 s de 540p e 477 s de 1080p30, com redução manual. Atribuição pelo perfil ao fim de cada intervalo; logs do emissor deslocados cerca de 15 s. SDP, PT ativo e SPS simultâneos da live desconhecidos. O SPS de ensaio local de V/T7 não preenche essa lacuna.
- **12/12.** [Resultados NVENC, T14, rodada 3](2026-12-11-keep-resultados-nvenc.md) registram a revisão da geração do SPS leve e o hash de B (cópia criada às 07:37:05 UTC), também conferido na cópia `keep-R3-T1` da [entrega, T1](2026-12-12-keep-entrega-share-resultados.md). O pré-teste R3 registrou apenas Light nos receptores. Na [negociação local, T3](2026-12-12-keep-negociacao-resultados.md), as 12 janelas da bancada baseada em R3 receberam 960×540: seis com oferta R3 e seis com Level42, três por combinação de oferta e FPS solicitado (60/30). Não são 12 execuções do binário B. Ambientes e protocolos diferentes impedem atribuir causa ao contraste com a live.

### Mapa local para comparação

Em `.superpowers/sdd/`: V = `2026-12-11-video-fluidez-nitidez`, N = `2026-12-11-keep-diagnostico-nvenc`, G = `2026-12-12-keep-negociacao-real`.

- V guarda `video-cumulative.diff`, `task-1-diff.md` a `task-7-diff.md` e instantâneos por tarefa. Os oito fontes de V/7-before e V/7-after coincidem por SHA-256 com N/1-before/app/src: `rtc.rs`, `rtc_quality_test.rs`, `session.rs`, `bitrate.rs` e `video/{pipeline,pipeline_light,encoder,h264}.rs`. `rtc.rs` começa por `94CE45247D` no hash; ver oferta, `route` e `send_video` nas linhas 93, 255 e 489. N/1-before inclui também os manifestos Cargo e `logging.rs:75` (presença de `KEEP_VIDEO_DIAGNOSTICS`, inclusive se definido como `0`).
- N/task-7-diff.md e N/task-9-diff.md contêm mudanças em `rtc_h264.rs`. Em N/14-after e G/1-before, `app/src/rtc.rs` tem SHA-256 `B0C55DDA434DF1D5B2454F18278A8128D839757AD7B6A9EBFC3ED32A0E52F944`; conferir `eligible_profile` e `rtc_quality_test.rs:1074` (regressão da geração leve). G/1-before inclui `build.rs` e manifestos. Hoje `rtc.rs` e `rtc_h264.rs` diferem desses instantâneos; `session.rs` coincide.
- São fontes para análise, sem manifesto que vincule integralmente cada árvore ao executável. `HEAD:app/src/rtc.rs` é de trilha única; não serve para reconstruir o dual por bisecção. A comparação comportamental permanece necessária.

## T2 — medição comum

`scripts/keep-regression.mjs`: `compareRuns(a,b)` exige versões identificadas e três resumos conclusivos por execução. Compara `source`, `captureWidth`, `captureHeight`, `requestedFps`, `receiver`, `receiverVersion`, `route`, `viewers`, `capKbps`. ND mesmo nos dois lados impede equivalência. `differences` lista campos impeditivos; versão do emissor, negociação, PT vinculado, perfil e formato recebido podem divergir. Reprovação de desempenho é resultado válido; inconclusiva não substitui janela. Ver contrato e exemplo em `scripts/keep-regression.test.mjs`.

TDD em Node 26.13.1: módulo ausente, depois 3 falhas de asserção com comparação permissiva; implementação final 4/4 em `node --test scripts/keep-regression.test.mjs`, 77/77 em `node --test 'scripts/*.test.mjs'`. Cobertura existente de continuidade, identidade, PT e contadores reaproveitada. `git diff --check` sem erros (avisos LF/CRLF).

Pré-teste em `.superpowers/sdd/2026-12-12-keep-regressao-1080p60/`. `task-2.html` entre dois peers do navegador parou em ICE: Chromium integrado 152 expôs apenas mDNS e Chromium 159.0.8154.6 não ofereceu candidatos de loopback na sondagem. Sem liberar LAN. A cena 1080p não foi validada de ponta a ponta.

**Coletor validado em 540p:** `node .superpowers/sdd/2026-12-12-keep-regressao-1080p60/task-2-local.cjs` com o emissor sintético Rust de teste `6BEC8910…`, caso r3/60 (não o executável B), Chromium 159.0.8154.6 temporário e módulo de coleta servido na mesma origem. 61 amostras visíveis em 60.071,62 ms, H.264 PT 102, 960×540, 1.801 quadros decodificados, 29,98 FPS, 43,08 kbps de carga recebida, zero perdas, descartes ou congelamentos. Saída do emissor 0. Janela corretamente reprovada por resolução. Não comparar essa taxa sintética à live.

Para T3, verificar captura no emissor e fixar superfície, escala, GPU, monitor, qualidade e áudio. Medir perfil desde a entrada, inclusive Light transitório; separar janelas estáveis após 30 s de aquecimento. Não inferir SPS, perfil ou causa pela recepção.

## T3 — rodada autorizada A → B

A: cópia histórica confirmada pelo caminho e SHA-256 do processo ativo. Cena `Barras AB 1080p60`, área de conteúdo do gerador 1920×1080 em escala 1. Configuração 1080p60, teto de 20.000 kbps. Emissor reportou **1920×1078** a 60 por hardware; tamanho bruto capturado ND. Um espectador no principal, nenhum no leve durante a recepção observada. Chromium 159.0.8154.6, rota direta host/host. Oferta sendonly e resposta recvonly H.264 PT 102, ambas `42e01f`, modo 1 e assimetria 1, sem extensões de nível, tamanho ou cadência observadas. SPS ND.

| Versão/janela | Recepção | Duração (s) | Decodificados | FPS | Mbps | Perdas/descartes/congelamentos |
|---|---|---:|---:|---:|---:|---|
| A1 | 1920×1078 | 60,652 | 3.640 | 60,01 | 3,541 | 0/0/0 |
| A2 | 1920×1078 | 60,624 | 3.633 | 59,93 | 3,635 | 0/0/0 |
| A3 | 1920×1078 | 60,649 | 3.639 | 60,00 | 3,710 | 0/0/0 |
| B1 | 960×540 | 60,639 | 1.819 | 30,00 | 1,168 | 0/0/0 |
| B2 | 960×540 | 60,634 | 1.818 | 29,98 | 1,165 | 0/0/0 |
| B3 | 960×540 | 60,588 | 1.818 | 30,01 | 1,162 | 0/0/0 |

A: 211 amostras visíveis estáveis, primeira a 7,136 s com dois descartes já acumulados. Nas três janelas, 10.912 quadros e nenhum descarte adicional. Áudio ao final: 10.647 pacotes recebidos, zero perdidos e zero amostras ocultadas por perda; não avalia qualidade perceptiva. No emissor, 225 intervalos com um espectador principal (225,022 s, 13.498 codificados, zero descartes e perdas de fila); intervalos distintos dos do receptor.

A cadência passou, a dimensão exata não. A geometria recebida já requer 120 × 68 = 8.160 macroblocos por quadro, acima dos 3.600 do nível 3.1 sinalizado na mesma conexão. Essa observação independe de conhecer o nível escrito no SPS.

B: processo A encerrado antes de iniciar a cópia R3 conferida por caminho e hash. Mesma janela, configuração e versão de Chromium. 211 amostras visíveis desde 9,123 s, 5.455 quadros nas três janelas; áudio ao final 10.632 pacotes, zero perdidos e zero amostras ocultadas por perda. O principal reportou 1920×1078 a 60 por hardware. Nos 212 intervalos por cópia, um espectador no leve, 0 bytes do principal e 30.966.528 do leve, uma troca inicial, nenhuma promoção observada. Rota direta prflx/host no receptor, `relay=None` no diagnóstico do emissor (não presumir rota conhecida pelo roteador).

Sem resets em A/B. Mesmo PT e parâmetros de oferta/resposta em todas as amostras das duas sessões. Sem leitura direta de SPS, primeiro veto ou versão publicada do site. `compareRuns` retornou `comparable:false` por `captureWidth` e `captureHeight` desconhecidos: saída codificada e área do gerador não comprovam captura bruta. A classe de rota coincidiu, os candidatos diferiram. Associação forte, não prova causal isolada. T4 deve reproduzir a decisão em memória, inclusive sob rota incerta. Sem autorização para ordem inversa.

Revisão independente: banda disponível ND nos dois casos. O teto de 20 Mbps e a taxa recebida não medem a capacidade do caminho. Não assumir folga de banda ou caminho idêntico; em T4, separar a simulação com folga do que foi medido.

## T4 — primeira decisão divergente

**(c) na rodada T3: A entregou acima do negociado. T5 bloqueada; manter o filtro.** Na mesma conexão de A, PT 102, resposta `42e01f` sem extensões e recepção 1920×1078 a ~60 FPS: 8.160 macroblocos/quadro e 489.600/s a 60, contra 3.600 e 108.000/s em 3.1. O alvo exato 1920×1080p60, não atingido, tem a mesma carga em macroblocos. B entregou 960×540 a ~30 (2.040 e 61.200/s a 30), dentro desses limites geométricos. SPS de ambos ND. Nada disso identifica a negociação de 11/12.

Nos fontes correlatos, A verifica direção/PT e início de trilha e chama `route` sem testar o nível. B vincula codec, PT e MID e exige SPS ativo e formato compatível em `authorize` antes de `route`. Com vínculo válido e IDR completo, a primeira divergência reproduzida é `Router::compatible` no principal. `incompatible` cancela promoção e orienta o feedback para Light disponível. A árvore atual reproduz a decisão de B para esses parâmetros sem extensões; não substitui o binário inteiro. O primeiro veto cronológico em B não foi instrumentado.

`delivery_regression_trace` (só teste): estruturas Annex B hipotéticas, MID sintético, 10.000/1.500 kbps, saldo 32.000 kbps. Com rota direta simulada ou incerta, 3.1/3.1 barra 1078p60 até com triplo SPS baixo hipotético; Light com SPS 3.1 chega à fila após pedido simulado e IDR. No receptor T3 a rota era direta; `relay=None` em B indica incerteza no emissor. Nessa condição também haveria limite de 8.000 kbps, demonstrado isoladamente com formato elegível. Banda disponível real ND. Fila não comprova RTP ou decodificação; estes são observados em T3 pelo receptor.

Controle 1080p60 com assimetria e resposta 4.2 passa em rota direta; só elevar a oferta não resolve. Sem evidência de recusa indevida ou falha de promoção de formato elegível em T3. Para 1080p60 conforme, é preciso um caminho em que o receptor anuncie capacidade suficiente e validá-lo ponta a ponta. Mudar receptor/codec implica negociação, suporte de hardware, testes de interoperabilidade e manutenção de fallback; uma representação adicional pode consumir encoder e banda. Decisão de arquitetura requer avaliação do usuário.

TDD: 2 falhas com verificação só de direção/PT; final 3/3 testes, 21 casos. `cargo fmt --check`, Clippy com avisos como erros e suíte Rust offline passaram (713 aprovados, 22 ignorados). Detalhes e autorrevisão em `.superpowers/sdd/2026-12-12-keep-regressao-1080p60/task-4-report.md`.
