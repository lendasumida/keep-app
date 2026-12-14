# Keep — recuperação de 1080p60 em H.264: resultados

**Atualização de laboratório:** [duas sessões posteriores](#adendo--reprodução-silenciada) demonstraram 1080p60 sustentado na via B. Com reprodução silenciada, houve continuidade de Opus. Sincronismo ainda inconclusivo. B permanece experimental.

**Decisão ao encerrar T8 (13/12/2026): manter a T84.** O Chromium decodificou e desenhou 2.248 quadros H.264 em 1920×1080 pelo canal experimental. A verificação de rota interrompeu a coleta antes da primeira das três janelas exigidas. Naquele ponto não havia evidência suficiente de 1080p60 sustentado, sincronismo ou convivência com dois navegadores. A revisão independente aprovou as correções para uso em laboratório. O protótipo permanece fora do aplicativo normal.

Veja a [medição no Chromium](#t7--última-sessão-autorizada--13122026), a [decisão por via](#t8--convivência-controlada-e-decisão-de-produto-13122026) e a [verificação final](#revisão-cumulativa--onda-final-de-correções-locais-13122026).

## T1 — referência preservada e controles locais (12/12/2026)

**Usar a [T84](2026-12-12-keep-prioridade-principal-resultados.md#t84--versão-final-da-rodada-local) como referência do perfil leve.** O emissor medido foi o executável de testes. A janela histórica comprova continuidade local a 960×540; não demonstra 1080p60 nem a carga de uma tela real.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Os `.rs`, manifestos Cargo e scripts `keep-*` copiados coincidem com os originais locais | `task-1-before` (`nvenc.c` consta apenas do inventário) | `ajustes-interface`, `ee77bd90e63334f62576ca41bd60777aea194f16` + alterações | `61DD221A02C82D4E6007460D2E13EF1F7E563FEB066878144EF56C886491155F` (`SHA256SUMS`) | Comparação com arquivos locais e inventário Git | 87 arquivos coincidentes + 2 índices | Preservar como base local. Havia 35 modificados e 50 não rastreados antes de criar este registro; HEAD não identifica a T84. |
| O aplicativo isolado foi preservado | `release/keep.exe` | T84 | `E094440B317DF2EB1F99AD9B5E47787730E69F45019448D2DAC9AF587FD09EE7` | `Get-FileHash` contra a referência publicada no plano anterior | 1 arquivo | Confere. Sem atribuir a janela ao aplicativo. |
| O emissor medido está disponível | `keep-c2c123d6165017f5.exe` de testes | T84 release | `D825D1F11A4E83FC5D2AE6C9E7AF4721A330F33767D232A9A114D5B120F2F888` | `Get-FileHash` contra relatório T84 e campo `sha` do JSON | 1 arquivo | Confere com ambos e difere do aplicativo. |
| A janela confirma o leve contínuo | TestPattern e silêncio Opus, `task-84-final.json` | T84, Chromium 159.0.8154.6 | `B54D366D90F48810F9EF5F0D652E734E16CEE82C6CA8DAD360B6D518070385C5` (JSON) | Recalcular deltas das leituras e conferir estados | 61 amostras visíveis, 60,432 s, 1.812 quadros, 29,98 FPS | Confirmada para Light H.264 PT 102, 960×540. Zero perdas, descartes ou congelamentos; Full HD reprovado por resolução. |
| Os controles locais continuam válidos | Árvore local, testes Rust `--lib` em destino novo | Keep 1.1.0, rustc 1.100.1 MSVC, debug | `114801EB38611A64D0A0F4B530D7D291E7832A3756C2225969AB634080EF723C` (testes T1) | Cinco filtros do [plano](2026-12-12-keep-recuperacao-1080p60.md#task-1-preservar-a-t84-e-validar-os-controles), offline, serial | 15 selecionados: 14 passaram, 0 falharam, 1 ignorado; 409 filtrados | Os cinco filtros tiveram aprovações. `receiver_caps_late_hardware` ficou ignorado. A suíte histórica de 780 aprovados e 22 ignorados não foi repetida. |

Na T84, houve 29–31 quadros por intervalo e 3.022 pacotes de áudio sem perdas, com avanço em 60/60 intervalos. Os 60 estados apontam Light, resposta `42e01f`, Main 1920×1080p60 incompatível e zero pacotes incompatíveis. Os 42,59 kbps recebidos refletem a cena sintética. T1 apenas releu a janela.

**Contexto histórico para comparação.** Na [rodada A/B](2026-12-12-keep-regressao-1080p60-resultados.md), A entregou 1920×1078 acima do nível negociado; B/R3 entregou 960×540. Na [negociação](2026-12-12-keep-negociacao-resultados.md), as 12 janelas ficaram em Light. O [ensaio WebCodecs](2026-12-12-keep-entrega-share-resultados.md) usou o encoder do navegador; Edge recebeu 540p e Firefox falhou em ICE. Esses registros não substituem uma medição do principal do Keep.

Pacote local: `.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60/` (`task-1-before/SHA256SUMS`, `task-1-t84.json`, `task-1-controls.log`, `task-1-env.json`, `task-1-report.md`, `task-1-diff.md`). Revisão independente de T1 aprovada.

## T2 — elegibilidade de 1080p60 por RTP nativo (12/12/2026)

**Ramo A: `bloqueado` no Chromium da T84.** A resposta natural no caminho medido indica nível 3.1 e o emissor marca Main incompatível. Nenhum registro mostra outro PT vinculável e aceito com nível suficiente, extensão relevante ignorada ou nova versão com resposta suficiente. Mantido o filtro, a campanha seguiu para T3 → T4.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| A T84 admite Main | Histórico: `task-84-final.json`, TestPattern | T84, Chromium 159.0.8154.6 | `B54D366D90F48810F9EF5F0D652E734E16CEE82C6CA8DAD360B6D518070385C5` (JSON) | Cruzar estados e recepção da janela de T1 | 60 estados, 61 leituras | Não. `42e01f`, Main 1920×1080p60 incompatível, Light recebido em H.264 PT 102 a 960×540. |
| Oferecer 4.2 libera Main | Histórico: [negociação T2–T3](2026-12-12-keep-negociacao-resultados.md), R3 e Level42 | Chromium integrado, versão exata ND nesse registro | `C58F4575A8E729DCBE3E6169E5F1018F9820859C31BF7D444BB27BBCA557BF5E` (relatório) | Comparar oferta, resposta, PT vinculado/recebido e SPS do emissor | 12 janelas, 6 a 60 FPS solicitados | Não. `42e01f` ou `42e02a` → `42e01f` sem extensões de nível, PT 102/102. A 60, Main `42c02a`; nas 12, Light `42c01f` a 960×540. |
| O filtro rejeita até uma recepção efetiva 4.2 | Sintético: controles T1 e validação de SPS truncado | Keep 1.1.0, debug MSVC de T1 | `114801EB38611A64D0A0F4B530D7D291E7832A3756C2225969AB634080EF723C` (testes) | Quatro filtros do brief e `sps_nvidia_requires_complete_rbsp_and_matching_crop` | 7/7 passaram, incluindo 21 cenários de `delivery_regression_trace` | Refutada nos controles. Com vínculo 4.2 válido e saldo, Main chega à fila por IDR. Sem escrita RTP nem decodificação nesses testes. |
| Selecionar o codec por MIME basta | Análise: fontes locais e [RFC 6184 §8.2.2](https://www.rfc-editor.org/rfc/rfc6184#section-8.2.2) | Keep 1.1.0, `webrtc` 0.17.3 | `61DD221A02C82D4E6007460D2E13EF1F7E563FEB066878144EF56C886491155F` (manifesto T1) | Rastrear vínculo, autorização e escrita | 6 arquivos do brief, nenhuma nova sessão | Não. O PT selecionado precisa de parâmetros de recepção compatíveis com o SPS e o formato ativo. |

**Análise do caminho.** O Host oferece H.264 PT 102, modo 1. `Binding` reúne resposta da tentativa vigente e codec retornado por `bind`, em qualquer ordem. `ReceiverCaps::bound` compara H.264/90000 e FMTP do codec com a resposta nesse PT; `new` verifica o PT nas duas descrições, direção, MID comum, perfil e nível. `active_sps` exige dimensões e recorte corretos e referências IDR → PPS → SPS. `Router::compatible` chama `accepts` com o SPS e o formato. Para Main 4.2 sob 3.1, `PeerVideo::authorize` veta por incompatibilidade antes da reserva, mesmo com saldo.

Se autorizado, o envio respeita rota e saldo por cópia. A entrada ou troca exige IDR; `route` enfileira e o Host contabiliza a reserva ou o compromisso de promoção. `write_video` reconfere vínculo, geração, rota e orçamento antes de escrever. A bancada compara `boundPt` do emissor com `rtpPt` das estatísticas de recepção. **Limite histórico:** o JSON T84 não registra oferta, extensões, PT vinculado, MID, SPS, reserva ou primeiro IDR. O primeiro veto foi reproduzido em memória; a ordem dos eventos da T84 não foi medida.

**Controles sintéticos e regra.** 1920×1080p60 requer 120×68 = 8.160 macroblocos e 489.600/s. Excede 3.1 (3.600 e 108.000/s) e cabe em 4.2 (8.704 e 522.240/s). O filtro recusa Main com `42e01f` sem extensão, inclusive com 4.2 apenas no PT 99 fora do vínculo 102. MID divergente, SPS truncado ou recorte incorreto impedem o início. `max-fs` e `max-mbps` não elevam o nível do SPS aceito pelo Keep.

Pela [RFC 6184 §8.1](https://www.rfc-editor.org/rfc/rfc6184#section-8.1) e §8.2.2, `max-recv-level` codifica dois bytes hexadecimais (`profile-iop`, `level_idc`) e deve superar o padrão. Com assimetria `1` nos dois lados, vale o máximo de recepção da resposta: `e02a` sobre 3.1 permite 4.2; `42` decimal e `e01f` sobre 3.1 são inválidos. Sem assimetria bilateral, vale o menor nível padrão, sem elevação na resposta.

Sem positivo natural rejeitado, não se justificam `fhd_native_bound_format` nem correção de produção. Nenhuma nova rodada de navegador ou live. Pacote local: `task-2-before/`, `task-2-diff.md`, `task-2-report.md`. Revisão independente de T2 aprovada.

## T3 — origem nativa e qualificação por janela (12/12/2026)

**Entrada validada para a bancada da T4.** A textura D3D11 já tem 1920×1080 antes da conversão. O ensaio curto mediu a saída do emissor. T3 não mediu entrega sustentada, decodificação no Chromium ou sincronismo.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O detalhe nasce em Full HD | `FhdPattern` contra `TestPattern` original | Keep 1.1.0, debug MSVC | `256811887D3CD294700E2AB8C79600E42A0F9136E8627553503BDA6CB802CCD9` (`capture.rs`) | `fhd_native_source` | 3 quadros, 1 reabertura e 1 controle | Confirmado por descritor BGRA, área útil e leitura de pixels na GPU: sequência, flash, movimento e detalhe de um pixel. Controle 1280×720. |
| O Main de hardware aceita a origem | `FhdPattern`, NVIDIA H.264 Encoder MFT | Keep 1.1.0, debug MSVC | `BC1B0F045F7AD18A0B1528E14A06B01F4B473D1A60F2A8B007CD0A77FFF297BE` (testes) | `fhd_native_source_hardware`, serial | 61 quadros, PTS 19.116–1.017.434 µs | Entrada 1920×1080 confirmada na mesma captura, saída 1920×1080p60, SPS ativo `42c02a`. Alvo 20.000 kbps; 60,10 FPS e 1.657,32 kbps nos 60 intervalos de PTS. |
| Uma média alta ou um sinal incompleto pode simular a recuperação | Simulação Node, RTP e dados | Node 26.13.1 | `65EE78B061B2CC7468D5D0E8931CC52CF3D9AA4CC384A819426007C91A111143` (`keep-fhd-metrics.mjs`) | `keep-fhd-metrics.test.mjs` | 16/16 testes; 3 × 60 s nos controles de limite | 3.420 quadros por janela passam; 3.419 em uma falham. A 30 solicitados, 1.710 dão parcial. Apresentação medida à parte. Ocultação, lacuna >2 s ou dado obrigatório ausente tornam o resultado inconclusivo. |
| Os controles anteriores continuam válidos | Árvore local, ambiente isolado T1 | rustc 1.100.1 MSVC, Node 26.13.1 | `89A1AA4BA3353A59B5629BEF4158D13C26F2491A9ECA73943E163724E800A247` (`task-3-rust.log`), `A4E8C17EDA3A255903F6C576CCB8283F0181C18BCC131E83D7628114EE68C029` (`task-3-node.log`) | Suíte Rust serial offline, `keep-*.test.mjs`, Clippy e rustfmt restrito | Rust 781 aprovados, 23 ignorados; Node 55/55 | Zero falhas. Frente à T84, +1 teste de textura aprovado e +1 ensaio ignorado na suíte, aprovado separadamente. |
| T3, correção 1/5: atraso de `getStats` ou metadados contraditórios podem dar falso positivo | Simulação Node do receptor A e leituras A/B; `task-31-before` | Node 26.13.1 | `3BBB73E2F49049ED0ECE83AA087FA4833812E599B8BEDE485B34372BA6C7DA01` (`keep-fhd-metrics.mjs`), `567B9753AF1A371880A3440B1EA76E029284019C61B3AAA31C3534E12DE86E62` (`task-31-node.log`) | `keep-fhd-metrics.test.mjs`, `keep-browser.test.mjs` e suíte `keep-*` | 22/22 métricas, 62/62 na suíte; atraso inicial de 100 ms | Quatro achados reproduzidos e corrigidos. 3.420 em 60,1 s de estatísticas = 56,905 FPS: reprova, mesmo com 60 s de observação. Main de 1078 linhas reprova também em B. Contador RTP ausente apesar de erro anterior ou PTS contraditórios na fronteira tornam a rodada inconclusiva. |

### T3 — correção 2/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Base sem timestamp RTP impede o encerramento | Simulação do receptor A, primeira leitura medida com `ms` ausente ou nulo | Node 26.13.1 | `7C3EDF0798207991BC32A77C56CFACC15F5E783A657AA9BAEA582428B69383B5` (`keep-fhd-metrics.mjs`), `8ACFDF2E2D90D6AB94A3A7B9AA14B5980B75B83CD20C70BAB404D21EFF43D873` (`task-32-node.log`) | `keep-browser.test.mjs`, `keep-fhd-metrics.test.mjs` e suíte `keep-*` | 211 leituras por simulação da página; 5/5 controles, 65/65 na suíte | Antes, zero janelas e fase `measuring`. Agora, coleta completa em três janelas, resultado `inconclusiva`. A base inválida permanece; duração RTP e FPS decodificados ausentes ficam nulos. |

A mede deltas de `framesDecoded` pelo timestamp das estatísticas. B conta PTS distintos da saída do decoder e confere o PTS desenhado, sem usar o vídeo RTP leve. Ambas exigem `mainFormat` do encoder e rejeitam ampliação do controle, 1078 linhas, troca de geração, interrupção de áudio, erro ou pausa de apresentação ≥250 ms em movimento. Após 30 s de aquecimento local, o aceite exige ao menos 60 s em cada relógio aplicável. Sem timestamp RTP em uma ponta, o minuto local permite apenas encerrar a janela inválida. FPS de apresentação e pausas usam apenas o tempo local.

Pacote local: `task-3-report.md` e pares `before/` e `diff.md` de `task-3`, `task-31`, `task-32`. Revisão independente de T3 aprovada, incluindo as correções 1/5 e 2/5.

## T4 — B1, preparação offline (12/12/2026)

**Critério da prova isolada:** a bancada `decode` exige 180 saídas 1920×1080 com os PTS exatos do Main, sem erro, e uma saída correspondente a outro IDR em um decoder novo. A etapa offline preparou essa medição.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| A página preserva Annex B, drena a série e libera os quadros | Simulação Node da API WebCodecs, saídas retidas e metadados divergentes | Node 26.13.1 | `4FDF2753C9C618442F04C6F01DAABC9911A8534D2B5226F0EF9C6AAB80788139` (`keep-fhd-decoder.mjs`) | `keep-fhd-decoder.test.mjs` e suíte `keep-*` | 10/10; suíte 75/75 | Controles aprovados. A página envia as medidas dos callbacks ao Rust, inclusive quando divergem da entrada. Sem decodificação real. |
| Uma resposta incompleta ou de outra geração pode dar falso positivo | Cliente Rust em loopback, fonte e retorno do decoder simulados | Keep 1.1.0, debug MSVC | `A6662881ACE7BAD9AFCC6C60E69F341822875EA6A1483551088ABE9B116D3011` (`rtc_browser_test.rs`) | `b1_` e `browser_origin_and_single_session` | 7/7 testes; sequência positiva de 180 + 1 mensagens binárias | Controles aprovados. O Rust rejeita época errada, ausência de saída, PTS repetido, 1078 linhas, desconexão e erro. Só pede novo IDR depois de validar toda a primeira série. |
| O emissor da rodada pode ser preparado offline | Bancada de testes, destino isolado T1 | Keep 1.1.0, rustc 1.100.1 MSVC | `E4246E6D164689AC1749C45F26F52FF82D2E1D085958B60022C154AEFA0103DD` (testes release) | Suíte Rust serial, Clippy, rustfmt e `--release --lib fhd_decoder_local --no-run` | 787 aprovados, 24 ignorados; 1 executável, nenhuma rodada Chromium | Compilação e controles aprovados. `fhd_decoder_local` é o único teste correspondente ao filtro e ficou ignorado. |

Pacote local: `task-4-before/`, `task-4-diff.md`, `task-4-report.md`, `task-4-rust.log` e `task-4-node.log`. Revisão independente offline aprovada após exigir todos os campos do registro do operador (15/15 controles).

### T4 — B1, rodada autorizada no Chromium

**Compatibilidade demonstrada nesse ambiente.** O Chromium temporário 159.0.8154.6 decodificou **180/180 quadros H.264 do Keep em 1920×1080**, com todos os PTS correspondentes e nenhum erro. Um segundo decodificador iniciou com sucesso em um novo IDR do mesmo encoder.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| WebCodecs aceita o Main produzido pelo Keep | `FhdPattern` nativo, Media Foundation por hardware, SPS `42c02a`, Annex B sem reescrita | Emissor release `E4246E6D…` acima, Chromium 159.0.8154.6 | `6A2F5AED372BD8F22D719371B4E5FFBD16F647209DA2AD6D06B2F2F8E51AA79A` (`task-4-b1.json`) | `fhd_decoder_local`, uma sessão WebSocket local | 180 saídas + 1 reinício; 181 mensagens binárias, maior 15.807 bytes | B1 aprovada. Seguir para T5, transporte experimental. |

Os 3.802 ms incluem espera, configuração, decodificação, reinício e encerramento. Não usar essa duração para estimar FPS. O resultado não mede apresentação contínua, sincronismo, DataChannel, RTP nem `/share`. O limite negociado na via RTP permanece. Autorização B1 consumida.

Revisão independente da sessão B1 aprovada: `task-42-diff.md` e `task-4-b1.json` conferidos, incluindo o reinício e os PTS. Pré-requisito de B2 cumprido.

**Ressalva de isolamento — suítes Rust de T3 e T4.** Os logs das duas suítes completas registram a execução de `connects_even_when_the_viewer_advertises_a_closed_port` e `the_host_sends_offers_and_candidates_in_the_documented_shape`. Esses testes podem acionar o fallback para STUN externo (`app/src/rtc.rs:2643–2654`). Nenhum log comprova contato ou ausência de contato. Excluir ambos das próximas verificações. A sessão B1 usou apenas WebSocket em loopback.

### T5 — B2, transporte de laboratório

**Os controles de protocolo passaram.** Dois peers Rust trocaram controle e carga binária sintética via DataChannel em loopback IPv4. A remontagem JS foi exercitada no Node. A primeira entrega do Main por dados no Chromium está registrada na última sessão de T7.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O Host pode oferecer os dois canais com áudio e vídeo RTP e bloquear dados até o aceite | `cfg(test)`, Host local e receptor Rust, sem mDNS ou servidor ICE; oferta de controle sem canais | Keep 1.1.0, webrtc 0.17.3 | `976EEB1B7ED1E33EFE48C6A89F97ECAB2F860B66AEBBD667470FFD5B75ED49D8` (`rtc_browser_test.rs`) | `fhd_channel_only_for_selected_lab_viewer_before_offer`, `fhd_channel_rust_peers_control_and_binary_over_loopback` | 2/2 testes; uma conexão com resposta; épocas 7 e 8 | Aceite e recusa observados. Limite SCTP anunciado de 512 B: 487 B sintéticos em mensagens de 512 e 27 B. Nenhum binário antes de `ready` ou após `reject`. |
| Emissor respeita o limite negociado e o contrato entre linguagens | Vetor sintético fixo, fragmentador Rust e admissão de envio | rustc 1.100.1 MSVC | `0AD07FEB20D41005E04D681F62806337D53B75673D53987946012E6A749420A6` (`rtc_fhd_lab.rs`) | `rtc::fhd_lab::fhd_channel_` | 4/4; vetor de 2 mensagens; limite de 2 MiB em 129 partes | Cabeçalho de 26 B idêntico ao JS. Teto de 16 KiB mesmo com SCTP ilimitado; recusa de excesso, reinício, resposta incompatível e época antiga. |
| Perda, conflito ou atraso impedem a entrega de deltas órfãos | Remontador JS real, entradas sintéticas, canais e aceite do decoder simulados | Node 26.13.1 | `851F9983EF3350B3B115586A9CEEEA9FE4C500A40DCB22D3583B31B3C4E63E28` (`keep-fhd-channel.mjs`) | `keep-fhd-channel.test.mjs` e suíte `keep-*` | 15/15 e 90/90 | Ordem, duplicatas, lacunas, quatro quadros, prazo de 100 ms inclusive sem tráfego, pedido coalescido e recuperação por IDR verificados. |

Rust: `fhd_channel_` 6/6; conjunto com controles RTP e isolamento 14 aprovados, 1 ignorado (hardware), 424 filtrados. Clippy e rustfmt aprovados. A suíte Rust geral inclui fallback para STUN externo e ficou fora deste ensaio. `ready` comprova somente o aceite do protocolo de dados. Revisão independente aprovada após as correções abaixo. Pacote local: `task-5-before/`, `task-5-diff.md`, `task-5-report.md`, `task-5-rust.log`, `task-5-node.log`.

#### T5 — correção 1/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| A perda do próprio IDR exige nova tentativa; descarte não deve ocultar reinício; `ready` pode não caber | Remontador JS, fragmentos sintéticos, temporizadores e canal SCTP simulados | Node 26.13.1 | `45702BF812B836CBDDA1289EAA51A2B23113DC63A7645F5B72BFE0927B3039D2` (`keep-fhd-channel.mjs`) | `keep-fhd-channel.test.mjs` e suíte `keep-*` | Antes: 14 passaram, 4 falharam. Depois: 18/18 e 93/93 | Três achados reproduzidos e corrigidos. Repetição a cada 500 ms por cadeia quebrada, cancelada na recuperação ou no fechamento. Reinício após expiração exige nova época. Com 64 B locais e oferta de 512 B, envia `reject` antes de chamar o decoder. |

Esta rodada foi apenas Node, com evidências em `task-51-before/`, `task-51-diff.md`, `task-51-node.log` e `task-5-report.md`. A revisão levou à correção 2/5 abaixo.

#### T5 — correção 2/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Um temporizador atrasado pode antecipar a repetição de IDR | Remontador JS, relógio monotônico e temporizadores simulados | Node 26.13.1 | `22B3722A6617D7D70923DFB83A595BD3D1AFAB30F815945DCC2442F8BBD3BCFE` (`keep-fhd-channel.mjs`) | `expiração atrasada` e suíte `keep-*` | Regressão 0/1 → 1/1; suíte 94/94 | Prazo de 100 ms processado aos 700 ms: pedidos antes aos 700 e 701 ms, depois aos 700 e 1.200 ms. Intervalo de 500 ms contado do pedido efetivo. |

Evidências locais: `task-52-before/`, `task-52-diff.md`, `task-52-node.log` e `task-5-report.md`. Revisão independente de T5 aprovada após as duas correções. Pré-requisito de T6 cumprido.

### T6 — B3, corte e retorno no laboratório

**Rodada inicial: controles locais aprovados; a revisão apontou cinco falhas, tratadas na correção 1/5 abaixo.** O Host enviou Light e Opus por RTP e os bytes compartilhados do Main por DataChannel na mesma conexão. Os testes Rust usaram estruturas Annex B sintéticas, silêncio Opus e respostas de apresentação simuladas. O receptor contínuo foi exercitado separadamente no Node.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O corte exige saldo, aceite e rota local direta, sem dupla entrega | Host `cfg(test)`, pares Rust em loopback IPv4, barreiras em RTP e após fragmento SCTP, relógio e pressão injetados | Keep 1.1.0, webrtc 0.17.3 | `96CD0AC66762E3F67AF3107B49420CA19EBB79444FC9EB21FC667B595C93CD0C` (`rtc_fhd_switch.rs`) | `fhd_switch_` | 10/10; 9 testes com tráfego e 1 de pares ICE | Passou. Veto Main RTP para 3.1, áudio +960 ticks por pacote, retorno em IDR Light +36.000 ticks desde o primeiro quadro. Com 12.000 kbps residuais, cobrar 14.000 com Light até drenar; sem vaga, apenas áudio. |
| A prioridade e o filtro RTP sobrevivem à integração | Bancada T81–T84, rotas simuladas, controles de B1 e B2 | rustc 1.100.1 MSVC | `1C4411AF9C43B66ECE025B0E45E620663C96BAD7C65AA80707E74D7F22D0B558` (`rtc.rs`) | `priority_`, `slow_audio_peer_isolated`, `browser_mixed_late_promotion` e controles do relatório | 69/69 e 24 aprovados, 1 ignorado (hardware) | Sem falhas. No ensaio misto B, o saudável manteve 12.000 kbps. REMB do destinatário em dados não foi usado como estimativa SCTP. |
| O ACK distingue apresentação de aceitação pelo decoder | WebCodecs, canais e rAF simulados no Node | Node 26.13.1 | `6A0C54D2F4E778D159EC98F738CE59CC62C5FDE759DB944A57C98BFCFED72E9B` (`keep-fhd-decoder.mjs`) | `keep-fhd-channel.test.mjs` e suíte `keep-*` | 4 novos controles; suíte 98/98 | Somente desenho confirmado no ciclo de apresentação gera ACK. Recusa em sobrecarga, formato ou desenho inválido; descarte e fechamento de quadros pendentes e tardios. |

Pacote `task-60-before/`, `task-60-diff.md`, `task-6-report.md` e `task-6-*.log`. Clippy e rustfmt restrito aprovados. B permanece local: sem navegador, medição de hardware, FPS sustentado, sincronismo, confirmação física de exibição, congestionamento de internet ou convivência real nesta etapa. As autorizações específicas de T7 foram consumidas.

#### T6 — correção 1/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O resíduo SCTP derruba o Main ao diminuir a concessão | Dois receptores Rust em loopback, escrita retida e buffer injetado | Keep 1.1.0, webrtc 0.17.3 | `3280B2391DFE67C63F6A610B82E088EFF188307FDF5D6326B0D00E86C6DBD4E9` (`rtc.rs`) | `fhd_switch_review_resident_keeps_main_on_grant_cut` | 0/1 → 1/1 | Com concessão de 20 Mbps, Main de 12 preservado e Opus +960 ticks. Cobrança de 24 durante a escrita, 26 com Light e resíduo. O teto físico de 32 vetou 34; após drenar, 22 admitidos. |
| Uma troca de porta localmente direta conserva a época | Par ICE real, mudança de porta remota injetada após o primeiro fragmento | Keep 1.1.0, webrtc 0.17.3 | `6A3408A5E39EA3BDB82569731AB55A51051E7A5ACD1BFB60B571F494559E17AE` (`rtc_fhd_switch.rs`) | `fhd_switch_review_loopback_port_change_cancels_epoch` | 0/1 → 1/1 | Mesmo par manteve `Data`; porta diferente cancelou a época e houve retorno Light. |
| Descartes repetidos escondem a idade da espera | Buffer de 256 KiB, relógio do Host injetado, uma AU a cada 20 ms | Keep 1.1.0, webrtc 0.17.3 | `6A3408A5E39EA3BDB82569731AB55A51051E7A5ACD1BFB60B571F494559E17AE` (`rtc_fhd_switch.rs`) | `fhd_switch_review_overflow_does_not_restart_pressure_clock` | 0/1 → 1/1 | De zero para duas ocorrências acima de 250 ms na mesma janela de 5 s; retorno por `lag`. |
| O ACK chega antes do registro do envio | AU de um fragmento, controle ordenado e barreira no escritor Rust | Keep 1.1.0, webrtc 0.17.3 | `B5FA0DFE6850D40BC8DFE9A8194E7C646313833AB9525781190B67A6A3BD905D` (`rtc_fhd_lab.rs`) | `fhd_switch_review_early_ack_during_last_write` | 0/1 → 1/1, inclusive no limite do prazo | ACK aos 150 ms, observado aos 2.000 ms sem retorno indevido. Retorno aos 2.150 ms sem nova apresentação. |
| Quatro entradas antigas impedem recuperar o decoder | WebCodecs e rAF simulados, lacuna com pedido ou salto direto para IDR | Node 26.13.1 | `341F4968980DCD039DFA2305898D55E0373F026AF59B104BDC6171E2FCF56DFE` (`keep-fhd-decoder.mjs`) | `contínuo: IDR após lacuna` | 0/1 → 1/1; duas variantes; suíte 99/99 | Descartados decoder e desenho antigos; IDR 7 e delta 8 apresentados, sem ACK antigo nem recusa tardia. |

Rust: `fhd_switch_` 14/14, prioridade e áudio 69/69, demais controles 24 aprovados e 1 ignorado (`receiver_caps_late_hardware`). Clippy e rustfmt direcionado passaram. Evidências: `task-61-before/`, `task-61-diff.md`, `task-61-*.log` e adendo a `task-6-report.md`. A revisão confirmou os cinco achados resolvidos e identificou a duplicação tratada abaixo. Resultados restritos ao laboratório local.

#### T6 — correção 2/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Uma única espera pode disparar dois atrasos na captura e na confirmação | Host e receptor Rust em loopback IPv4, barreira no último fragmento, relógio injetado e ACK simulado pelo canal real | Keep 1.1.0, webrtc 0.17.3 | `4B41CEFEC1125D4E3F6ECB639142AEF5D8E119AEDBEBB16E419D0099B3EC1D04` (`rtc_fhd_switch.rs`) | `fhd_switch_same_delay_` | 0/2 → 2/2; três percursos finais | Captura aos 251 ms e ACK aos 260 ms contam uma vez. Uma AU pendente da espera anterior não penaliza o novo IDR. Retorno Light confirmado por atraso independente aos 502 ms ou por 2 s sem progresso aos 2.260 ms. |

Rust: `fhd_switch_` 16/16, prioridade e áudio 69/69, controles 24 aprovados e 1 ignorado (hardware); Node 99/99. Clippy e rustfmt direcionado passaram. Pacote `task-62-before/`, `task-62-diff.md`, `task-62-*.log` e `task-6-report.md`. Revisão independente de T6 aprovada após a correção 2/5. Via B selecionada para T7.

### T7 — preparação offline da medição por dados (13/12/2026)

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Restringir e confirmar ICE antes de liberar o candidato remoto; gerar pulso Opus no tempo do flash | B, dois peers Rust em loopback IPv4 e blocos PCM sintéticos | Keep 1.1.0, webrtc 0.17.3, rustc 1.100.1 MSVC | `BF97CB7FA5D65101309A428F612F314E8FA007CA7A86A94856E1D7F50E089F3C` (`rtc_fhd_delivery.rs`) | `fhd_sync_` | 5 testes locais | Controles aprovados. Par host UDP confirmado após trickle, origem e sessão única, encerramento em falha e pulso estéreo atravessando a fronteira de 20 ms. |
| Distinguir saída, desenho e áudio com relógios distintos | B, simulação Node de WebCodecs/rAF, Worklet e estatísticas | Node 26.13.1 | `C8F2CDBE7C727F02DA896F002FFF575A15624CCDB81D916274BAF2938D0E6621` (`keep-fhd-sync.mjs`) | `keep-fhd-{sync,delivery}.test.mjs` | 15 novos; 114/114 no conjunto `keep-*` | Simulação: 3 × 3.600 saídas em 3 × 60 s, sincronismo inconclusivo sem pulsos. Controles de deriva, marcador ausente, saída lenta, falta de desenho, atraso crescente, áudio e aba oculta. |
| Sustentar 1080p60 e medir A/V no Chromium | B, `FhdPattern` nativo, Main H.264 por dados e Opus RTP | Keep 1.1.0, emissor de testes release MSVC | `62936A81B6D123487C83B79F0A79BA787AD1D7960E7FBD006836D9FFE5A7C494` (`keep-c2c123d6165017f5.exe`) | `fhd_delivery_local` compilado `--no-run`, filtro único ignorado conferido com `--list` | Nenhuma sessão real | **Não medido com este build**. A revisão levou à correção 1/5. |

Controles locais: 35 Rust aprovados, 0 falhas, 0 ignorados no recorte; Clippy e rustfmt direcionado passaram. Pacote `task-7-before/`, `task-7-diff.md`, `task-7-{rust,node}.log` e `task-7-report.md`.

#### T7 — correção 1/5 · 13/12/2026

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Um ciclo de atraso pode parecer sincronizado | B, FSK com ID de 9 bits e CRC-6, Opus real e worklet em Node | Keep 1.1.0, Node 26.13.1 | `82D104ED9E301881C53034137929EFDB594B3B102148B61EA35C3E474913B4C3` (`rtc_fhd_delivery.rs`) | `fhd_sync_identifies_all_markers_after_real_opus`, `keep-fhd-sync.test.mjs` | 511/511 IDs após 5.110 blocos | Corrigido. O ID sonoro liga a amostra ao PTS desenhado; atraso simulado de 1 s somado a 40 ms mediu 1.040 ms. |
| Avanço residual esconde interrupção de áudio; relógio inválido no aquecimento contamina a medição | B, página e estatísticas simuladas | Node 26.13.1 | `515FAD300C1A2FF48B0F8EF67B0DA69D964B0F4E30667D7E27C9EE5835A02742` (`keep-fhd-metrics.mjs`) | `keep-fhd-{metrics,delivery}.test.mjs` | Perda de 20/25, 19.200 amostras ocultadas; relógio inválido aos 5 ou 85 s | Déficit de 400 ms reprovou a entrega com pulsos intactos. Relógio inválido só no aquecimento não alterou as janelas; durante a medição, sincronismo inconclusivo. |
| Emissor travado impede encerramento e evidência | Supervisor Windows, árvore simulada local | Node 26.13.1 | `F552B8A5A5014B19657D01AFC11C287CB66FAABA92B369957202047A6662193A` (`run-t7.cjs`) | `task-71-operator.test.cjs` | 3/3 | Prazo independente do filho; encerrou a árvore específica e preservou testemunha, trava, agregados e relatório antecipado. |
| Emissor corrigido disponível para a revisão | B, binário de testes isolado | Keep 1.1.0, rustc 1.100.1 MSVC | `359E44C6B11AEB763AA5925217204C14A17708384C089435E5083C72E6BB01EB` (`keep-c2c123d6165017f5.exe`) | `fhd_delivery_local --no-run`, `--list` | 1 teste ignorado, nenhuma execução real | Entrega e A/V **não medidos com este build**. A revisão apontou a lacuna na fronteira das janelas. |

Rust direcionado 36/36, Node `keep-*` 121/121, supervisor simulado 3/3, Clippy e rustfmt aprovados. Pacote `task-71-before/`, `task-71-diff.md`, `task-71-operator-diff.md`, `task-71-*.log` e adendo em `task-7-report.md`.

#### T7 — correção 2/5 · 13/12/2026

Revisão de 1/5: identidade sonora, prazo do operador e isolamento do aquecimento aprovados. A continuidade de áudio foi corrigida nas duas fronteiras.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Uma interrupção de 160 ms dividida entre dois minutos pode ser aprovada | B, estatísticas simuladas de Opus, perdas, amostras e PLC | Node 26.13.1 | `54189CE71ADD2C66BE9CBC8DB4E1F26554A3E1DE2F399BCB2616062A5ACAC44C` (`keep-fhd-metrics.mjs`) | `áudio na fronteira` | 1/13 → 13/13; `keep-*` 134/134 | 80 + 80 ms consecutivos reprovam nas duas fronteiras. Uma leitura saudável separa os eventos. Contadores por minuto preservados; aquecimento excluído. |
| Emissor incorpora o novo coletor | B, teste release isolado T1 | Keep 1.1.0, rustc 1.100.1 MSVC | `6F347D461013447B074434F4C5C9DDB9DCEC6477C810D4D624DFEE77A6322DFE` (`keep-c2c123d6165017f5.exe`) | `fhd_delivery_local --no-run`, `--list` | Um teste ignorado, nenhuma sessão nesta preparação | Emissor usado na sessão 1 após revisão. |

Pacote `task-72-before/`, `task-72-diff.md`, `task-72-{red,green,node}.log` e adendo em `task-7-report.md`.

#### T7 — sessão 1 e correção 3/5 · 13/12/2026

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| A via B local estabelece o par no navegador | Sessão 1 do coordenador, emissor 2/5 `6F347D461013447B074434F4C5C9DDB9DCEC6477C810D4D624DFEE77A6322DFE` | Chromium 159.0.8154.6 | `4362A8680BDB956E594A135FD23607617BE253ACFDE36291BFCBFA3A9199F6B6` (`task-7-local.json`) | `fhd_delivery_local`, dados | 23.520 ms, 1 oferta, 1 resposta, 1 candidato Host, 0 do navegador sinalizados, 0 `applied`, 0 janelas | **Inconclusiva**: par não confirmado, Cargo 101, nenhum envio por dados. O receptor retinha o candidato Host à espera de `applied`. A evidência não explica por que o navegador não sinalizou candidato e não mede desempenho ou A/V. |
| O receptor pode iniciar ICE sem expor candidato numérico | B, simulação da página, `getStats` e trickle | Node 26.13.1 | `0A4E39165DD4FFAEF7BEB286ED6A7BEB400F75DBC3BA5A6A3BD5D84B1C6EC5CF` (`keep-fhd-sync.mjs`) | `keep-fhd-{sync,delivery}.test.mjs` | 29/29; `keep-*` 143/143 | Após a resposta, liberar o Host no fim da coleta ou em 300 ms na ausência de candidato elegível. Prova do transporte selecionado, DTLS, par Host UDP e endpoint sinalizado. Recusar rota incerta ou alterada. |
| A autorização depende das duas pontas mesmo com Prflx no Host | B, dois peers Rust reais, receptor inicia ICE sem sinalizar candidatos | Keep 1.1.0, webrtc 0.17.3 | `60BD77FC7C73BCDE467E29D876936E1A8E7238C25DA3F54835D28B547AB1BA8B` (`rtc_fhd_route.rs`) | `fhd_sync_receiver_starts`, `fhd_sync_host_pair`, `fhd_sync_bad_proof` | 3/3; 44/44 no recorte | Bloqueio anterior à prova, entrega integral e ACK, renovação e revogação entre fragmentos. Conferir par exato, PC, geração, DTLS e portas a cada renovação. Produção conserva Prflx desconhecido e T6 não emite a prova. |
| Emissor 3/5 com JS embutido | B, destino isolado T1 | Keep 1.1.0, rustc 1.100.1 MSVC | `C1C4CC92B703383210D751F0959654D4F7A51A0B1A31F1E5B9BAB34F13FCD730` (`keep-c2c123d6165017f5.exe`) | `C test --offline --locked -j 2 --release --lib fhd_delivery_local --no-run` | 2 min 23 s; `fresh=True` na reconferência | A revisão exigiu a correção 4/5 antes da sessão 2. A simulação das estatísticas não comprova o comportamento do Chromium. |

`node --test 'scripts/keep-*.test.mjs'`: 143 aprovados, 0 falhas. `C test --offline --locked -j 2 --lib -- fhd_sync_ fhd_channel_ fhd_switch_ browser_local_only browser_origin_and_single_session b1_ prflx_unannounced direct_routes_are_not_relayed a_relay_on_either_side an_offered_relay_counts one_relayed_viewer --test-threads=1`: 44 aprovados, 0 falhas, 0 ignorados. Clippy `--all-targets -- -D warnings` e rustfmt direcionado `--check`: saída 0. `C` é o `cargo-local.ps1` de T1. Pacote `task-73-before/`, `task-73-diff.md`, `task-73-*.log` e adendo em `task-7-report.md`. Verificação amostrada a cada 500 ms, validade inferior a 1.500 ms. Em caso de falha de prova, a medição permanece inconclusiva.

#### T7 — correção offline 4/5 · 13/12/2026

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| A página recusa a falta de qualquer porta do par selecionado | B, `getStats()` simulado, com e sem candidato sinalizado pelo receptor | Node 26.13.1 | `D102CAEF2FB8704A1CA9947C43DD1C2C47EC86939AEE011B6B879C4764A86E92` (`keep-fhd-sync.mjs`) | `T7: sem porta selecionada` | 1/4 → 4/4; sincronismo e entrega 33/33; `keep-*` 147/147 | Exigir as duas portas observadas no primeiro aceite e nas renovações. O endereço local pode estar oculto. Sem porta, encerrar inconclusivo, sem emitir prova nem substituir o dado pela sinalização. |
| O Host recusa `receiverPort:null` mesmo com Prflx em loopback | B, dois peers Rust reais sem sinalização de candidato pelo receptor | Keep 1.1.0, webrtc 0.17.3 | `207D2D7B58D8C527DBFDDCF11FA3C0E8649049F60F3AF0B7851D0B35AAE6A8FE` (`rtc_fhd_route.rs`) | `fhd_sync_null_receiver_port_` | 0/2 → 2/2; recorte T7/T6 46/46 | A revisão 3/5 encontrou um aceite indevido. Agora ambas as portas devem coincidir com o par relido pelo Host. A recusa revoga a autorização e impede reaproveitar a prova. Controles de rota válida e isolamento passaram. |
| O emissor 4/5 contém o JS corrigido | B, destino isolado T1 | Keep 1.1.0, rustc 1.100.1 MSVC | `E74764FC87486FAD37F1C37A1D2B4EAE4D355B0A205509E68E799295A48C3EDF` (`keep-c2c123d6165017f5.exe`) | `C test --offline --locked -j 2 --release --lib fhd_delivery_local --no-run` e comparação dos bytes | 2 min 25 s; `fresh=True`; JS 4/5 presente, 3/5 ausente | Emissor usado pelo coordenador na sessão 2 após revisão. A sessão 1 permanece inconclusiva. |

`rustfmt` direcionado e Clippy aprovados. Na página simulada, a perda da porta local no primeiro desafio ou na renovação encerrou a conexão e deixou entrega e sincronismo inconclusivos nos dois casos. Sem nova medição no Chromium. Comandos e limites no adendo 4/5 de `task-7-report.md`; base `task-74-before/`.

#### T7 — sessão 2 e correção offline 5/5 · 13/12/2026

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O Host aplicado permite confirmar a rota | B, sessão 2 do coordenador, emissor 4/5 | Chromium 159.0.8154.6 | `8EAF5A4E9865EEAFA9C71C9BDDA9A90ED0936B232073994796A819617FFA9388` (`t7-round2/task-7-local.json`) | `fhd_delivery_local`, dados | 5.039 ms; 2 mDNS filtrados, 0 candidatos do receptor sinalizados, 1 Host liberado, 1 desafio, 0 provas, 0 envios, 0 janelas | **Entrega e A/V inconclusivos.** Primeira recusa em `route`, Cargo 101. A classe agrupava vários campos; não se sabe qual falhou nem se as portas estavam disponíveis. |
| A regra Host/Host barra também Prflx local com remoto Host | B, `getStats()` e página simulados | Node 26.13.1 | `B9D9C35EE1DFBD627F640DB4773E6B94E85285459C0F61E3D0AB51819C6BD9DE` (`keep-fhd-sync.mjs`) | `T7 Prflx` e `T7: página confirma` | 0/6 → 6/6; `keep-*` 152/152 | Reproduzida a recusa com apenas o tipo local alterado. Permitir enviar a prova nesse caso. `transport.ice.validation` informa tipos normalizados e códigos por campo, inclusive falhas simultâneas e perda de porta na renovação. |
| Emissor 5/5 incorpora a correção | B, destino isolado T1 | Keep 1.1.0, MSVC | `11458A1048BE72F8AAD37AC8E89BE59575AEA983DBB441CC12B5CE624116EF57` (`keep-c2c123d6165017f5.exe`) | `C test --offline --locked -j 2 --release --lib fhd_delivery_local --no-run` | 2 min 24 s; bytes do JS 5/5 presentes, 4/5 ausentes | Revisão aprovada. Emissor usado pelo coordenador na terceira e última sessão autorizada. |

O antecedente [Prflx/Host na regressão B](2026-12-12-keep-regressao-1080p60-resultados.md#L59) sustenta a hipótese, sem provar a causa da sessão 2. O Host continua exigindo o par UDP em loopback nas duas pontas e a igualdade das duas portas observadas. O envio da prova pela página não autoriza dados por si só. Qualquer incerteza impede validar a entrega. Comandos e limites no adendo 5/5 de `task-7-report.md`; base `task-75-before/`.

#### T7 — última sessão autorizada · 13/12/2026

**O Chromium recebeu, decodificou e desenhou 2.248 quadros H.264 em 1920×1080 por DataChannel. A entrega sustentada a 60 FPS e o sincronismo permaneceram inconclusivos.** A sessão avançou além do aquecimento e foi encerrada pela verificação de rota antes do primeiro minuto medido.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O receptor pode desenhar o principal do Keep via dados com prova bilateral | B, `FhdPattern`, hardware, emissor 5/5 `11458A1048BE72F8AAD37AC8E89BE59575AEA983DBB441CC12B5CE624116EF57` | Keep 1.1.0, Chromium 159.0.8154.6 | `97AD6A5E5A34788B62C22030B7201840D1AE7C59FC30BF6FDE7E4308187759C3` (`t7-round3/task-7-local.json`) | `fhd_delivery_local`, um receptor visível | 2.249 envios e remontagens, 2.248 saídas e desenhos, 0/3 janelas | Compatibilidade e entrega curta demonstradas; meta sustentada pendente. Recusa `selection` / `pair.state` durante a medição. |

O Host registrou 79 desafios e 78 provas aceitas. A última inspeção na página não confirmou `state === 'succeeded'` para o par selecionado (`scripts/keep-fhd-sync.mjs`). A inspeção parou antes de ler os candidatos. O registro não discrimina valor divergente de campo ausente, não prova troca de rota nem revela o tipo local nas leituras anteriores. O último estado do Host (`localPair=true`, modo Data, época 1) antecede a recusa. Não atribuir a interrupção ao codec nem deduzir a causa da sessão 2.

- **Vídeo:** Main 1920×1080, alvo 60, SPS `42c02a`, 2.430 quadros codificados na origem, zero descartes de origem. Reserva observada de 20.000 em 32.000 kbps, zero envios RTP incompatíveis. No recorte, zero lacunas de sequência, pedidos de IDR por falha, substituições de desenho, erros do decoder ou descartes do Host registrados. Uma entrada a mais que saídas ao encerrar. Filas máximas de uma unidade no Host e no decoder, buffer máximo amostrado de 0 bytes, idade máxima amostrada de ACK de 3 ms. Máximos observados: 19,2 ms de pausa de saída na medição, 16,1 ms da entrada no adaptador até o desenho e 3,21 ms de crescimento do atraso. Desenho em canvas não mede varredura física.
- **Áudio:** última leitura com 1.956 pacotes Opus recebidos, zero perdas reportadas, zero amostras ocultadas e `totalSamplesReceived=0`. Os pacotes não comprovam progresso de amostras úteis. Nenhum intervalo qualificado para os pulsos; p95, máximo e variação A/V indisponíveis.
- **Limite:** 44,104 s do supervisor incluem preparação e aquecimento. Contagens agregadas não fornecem FPS decodificado ou apresentado por minuto, nem permitem atestar ausência de congelamentos nas três janelas. Um WebSocket, zero mensagens binárias, zero erros de página registrados. Cargo 101, operador 1, sem expirar o prazo. `treeClosed=true`, `treeKillOk=false`; após o encerramento, nenhum processo com o nome do emissor de teste foi encontrado. Última autorização consumida.

Primeiro impedimento observado após o início do vídeo: revalidação do estado ICE. Antes de outra campanha, distinguir os estados padronizados sem armazenar endpoints e investigar o contador de amostras de áudio no Chromium. Manter o veto em caso de rota incerta. **Sem promover B.**

## T8 — convivência controlada e decisão de produto (13/12/2026)

**Manter a T84. Nenhuma via demonstrou a recuperação de 1080p60 no Chromium.** Em A, o primeiro impedimento é o nível 3.1 do formato negociado. Em B, a última sessão real parou na revalidação ICE, antes da primeira janela completa. A revisão de T7 aprovou o registro do resultado inconclusivo. A revisão independente aprovou T8 após a correção 1/5. A revisão cumulativa abriu a única onda de correções finais registrada abaixo.

| Via | Comprovado | Pendente | Regressões e limites | Decisão |
|---|---|---|---|---|
| A — RTP H.264, Chromium 159.0.8154.6 (T1–T2) | T84: 1.812 quadros Light, 960×540 a 29,98 FPS. O vínculo `42e01f` sem extensão suficiente veta o Main `42c02a`. | Resposta natural suficiente no PT vinculado e três janelas de entrega do Main. | O positivo 4.2 em Rust é controlado. A entrega histórica de 1.078 linhas acima do nível aceito não é referência válida. | **Bloqueada** para Full HD. Preservar `ReceiverCaps` e o caminho compatível. |
| B1 — WebCodecs isolado (T4) | Hardware do Keep, 180/180 saídas 1920×1080 e reinício em outro IDR no mesmo Chromium. | Duração, transporte de produção e A/V não avaliados por B1. | WebSocket diagnóstico, sem prova de RTP nem de cadência sustentada. | **Compatibilidade local demonstrada** apenas nesse ambiente. |
| B — DataChannel + WebCodecs (T5–T7) | Última sessão: 2.249 remontagens, 2.248 desenhos 1920×1080, 1.956 pacotes Opus na última leitura. | 0/3 janelas válidas; FPS decodificado e apresentado por minuto, A/V e congestionamento real. | `selection / pair.state` interrompeu a prova. Causa e progresso de amostras úteis de áudio indeterminados. | **Entrega sustentada e sincronismo inconclusivos**. Restrita ao laboratório. |
| Convivência A/B — peers Rust (T8) | Prioridade, orçamento e recuperação por IDR nos cenários abaixo, com progresso de Opus. | Dois navegadores simultâneos, visíveis, na mesma fonte e Host com entrada, três janelas e saída do segundo. | Sem regressão observada nos cenários controlados; não medem apresentação nem rede de usuários. | **Convivência real pendente** por falta de autorização. Nenhuma nova sessão em navegador ou live. |

### Evidência offline — rodada inicial de T8, antes da correção 1/5

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O limitado não retira o saudável do Main, mas a pressão comum chega ao controlador | Um Host por caso, RTP e SCTP em loopback IPv4; estruturas Annex B e silêncio Opus | Keep 1.1.0, webrtc 0.17.3, rustc 1.100.1 MSVC | `ACAE20E3E3A3F806A3A50031DCD39F6F1EACD75A29303B488F75BCD522CD9BF4` (testes debug) | `fhd_mixed_` e `priority_`, serial | 7 + 67 aprovados, 0 falhas, 0 ignorados, 400 filtrados | Confirmada nos controles. Sem decodificação ou usuário real. |
| Os coletores e controles de protocolo continuam passando | Scripts e design, testes locais | Node 26.13.1 | `A6F8A6D60567AD65583F27E4C81BE6323393FC01F8DA22610DA668837153F093` (`task-8-node.log`) | `node --test 'scripts/*.test.mjs' 'design/*.test.mjs'` | 215 aprovados, zero falhas ou ignorados | Sem regressão detectada. Simulações de APIs não renovam a evidência do Chromium. |
| Regressão nos controles T1 e na suíte local | Árvore acumulada, ambiente isolado T1 | Keep 1.1.0, debug MSVC | `1B56DEF0F2B3FB5DF3E753AAE892DB58BC60A635A29D9D6853F855FF75B4A9AE` (`task-8-suite-final.log`) | `suite-local.ps1`, serial | 824 aprovados, 0 falhas, 25 ignorados, 3 filtrados | Nenhuma observada no recorte. Os 15 controles de T1 mantiveram 14 aprovações e 1 ignorado. |
| Os dois perfis de hardware ainda iniciam em Annex B | `TestPattern` original, Main e Light locais | Keep 1.1.0, testes release MSVC | `2D8B456835BE72C9F3A684F97894FB2857B830FCB3F6A5571F09F8161994FA52` | `hardware_annex_b_sps_for_both_profiles`, serial, isolado | 1 aprovado, 473 filtrados | Controle positivo de SPS Constrained Baseline em ambos e Light 3.1. Não mede FPS. |
| O release comum exclui o protótipo | Aplicativo isolado T8, comparado ao emissor de testes | Keep 1.1.0, release MSVC | `B4DC79A215AD040951021CE7386E80FF6B97DF1BDFC5BF5E27DCE610077B0238` | Revisão de `cfg(test)` e `check-release.cjs` | 0/4 marcadores no aplicativo, 4/4 no teste; quatro hashes de controle conferem | Rota experimental restrita aos testes. O novo binário não é o controle T84. |

- **Main RTP antes, durante e depois do 3.1:** 60, 300 e 60 marcadores no mesmo SSRC, com os timestamps esperados; alvo e reserva de 12.000 kbps, formato ativo 1920×1080/60, sem redução de cadência. Light: 150 marcadores a 960×540/30, 2.000 kbps reservados. Sala: 12.000 → 14.000 → 12.000. Opus: 350 e 250 pacotes com passo de 960. Sete segundos de PTS sintéticos acelerados, incluindo três de baixa demanda; a oferta Main de 5.760 ou 30 kbps não substitui a reserva.
- **Pressão e limites:** perda de 30% injetada em um peer isolou o sinal; ele passou ao Light e voltou por IDR após relatórios de recuperação e carência antecipada. Em ambos, o controlador recuou de 12.000 para 10.200 kbps. Cinco pares com rota incerta e depois cinco anúncios TURN simulados: 5 × 6.400 = 32.000 kbps, abaixo de 8.000 por cópia. Com 2 × 15.000 Main + 2.000 Light, B foi recusada sem empréstimo.
- **B:** entrada de um 3.1 no Light com dados ativos e ACKs simulados; ao retirar a rota da decisão, retorno ao Light por IDR. Em outro caso, descarte de fragmento na aplicação e pedido de IDR simulado, seguido de fechamento real do canal de vídeo remoto. Opus e Main do outro continuaram. A reserva de dados ainda residente é aditiva até drenagem ou encerramento. Ao remover B durante uma escrita retida, a sala continuou cobrando 24.000 kbps até a liberação, depois 12.000. A prova de rota desses controles diretos é a de T6, sem reproduzir a inspeção da página T7.

**Limite do retorno.** Apenas os peers Rust demonstraram a volta ao Light por IDR com continuidade de Opus na mesma conexão. A página de medição T7 (`scripts/keep-fhd-delivery.mjs`) só conecta a trilha de áudio em `ontrack` e ignora vídeo RTP. Depois de aceitar os dados, perder o canal encerra a medição e fecha a conexão, o WebSocket e o contexto de áudio. A recusa de rota também encerra a página de medição. Essa condição foi preservada. O Chromium não demonstrou retorno nem continuidade de Opus após a falha.

**Comparação e reversão.** Frente aos 780 aprovados e 22 ignorados históricos, o recorte tem +44 aprovações e +3 ignorados; excluiu três integrações de rede (dois fallbacks STUN e um TURN fora de loopback). O ensaio de hardware foi executado à parte. `fmt --check`, Clippy com avisos negados, build release e `git diff --check` passaram. Comparação acumulada com as cópias T1: dez arquivos alterados e 21 novos, incluindo este registro. Sem commits. Para reverter a bancada, encerrar a sessão, desativar o modo experimental e usar o aplicativo T84 de SHA-256 `E094440B317DF2EB1F99AD9B5E47787730E69F45019448D2DAC9AF587FD09EE7`. Nenhuma promoção para o produto.

Pacote local: `.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60/`, `task-8-report.md`, `task-8-*.log`, `task-8-diff.md` e `final-diff.md`.

### T8 — correção 1/5: teto individual com saldo na sala

O caso anterior de cinco cópias verifica a divisão dos 32.000 kbps: ela própria limita cada cópia a 6.400. Para isolar o teto de rota, o novo teste usa **uma cópia por sala**, com demanda de 20.000 kbps e 32.000 disponíveis.

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| Rota incerta e TURN limitam a cópia mesmo com saldo | Peer Rust 4.2, Main sintético em loopback IPv4, controle direto, Prflx sem anúncio e TURN simulado | Keep 1.1.0, rustc 1.100.1 MSVC | `01254479E6452EDAD64380F384C53C102D28FA550FA3B57E0FE7ECD84608570B` (testes debug) | `fhd_mixed_single_copy_ceiling_uncertain_and_simulated_turn` | 3 salas independentes | Direta admitiu e cobrou 20.000. Nas duas restritas, concessão de 8.000; IDR a 8.001 ficou fora da fila, sem ativar reserva; IDR a 8.000 chegou por RTP, com reserva e cobrança de 8.000 por peer e na sala. |

Após a correção, `fhd_mixed_` + `priority_`: **8 + 67 = 75 aprovados**, 0 falhas, 0 ignorados, 400 filtrados. Inclui novamente as cinco cópias. `fmt --check` e Clippy passaram. Os 824 aprovados da suíte local, o hardware e os hashes de release acima pertencem à rodada inicial. Transporte local, sem TURN real. Revisão da correção 1/5 aprovada. Evidência: `task-81-before/`, `task-81-*.log` e adendo em `task-8-report.md`.

### Revisão cumulativa — onda final de correções locais (13/12/2026)

| Hipótese | Variante e fonte | Versão | SHA-256 | Teste | Amostras | Decisão e motivo |
|---|---|---|---|---|---|---|
| O retorno Light pode gastar a margem do Main saudável | Peers Rust em loopback, resíduo SCTP injetado | Keep 1.1.0, MSVC | `D082D54B621E659BA10AF883771F3B4506047ADF4DA9D5DEFEF9468708113D49` (`rtc_fhd_switch.rs`) | `fhd_switch_residual_light`, `fhd_switch_review_resident` | 0/2 → 2/2 | Com 16.000 residuais, Main progride de 14.000 para 15.000 e 16.000, Light só após drenagem. Com 12.000 residuais e Light 2.000 já admitido, teto Main 18.000 até drenar. Máximo 32.000. |
| ACKs em lote ocultam o atraso de uma AU | Relógio e ACKs simulados, controle SCTP real | Keep 1.1.0, MSVC | `43CF8AC90C420EEF71610DC47190A692B17E9083A2465571BBC85549EF05E680` (`rtc_fhd_lab.rs`) | `fhd_switch_batched_acks` | 0/1 → 1/1 | Idades 251 e 235 ms: um atraso, recuperação por IDR e progresso no segundo ACK. Sem novo ACK, `stall` aos 2.252 ms. |
| Só avanço de pacotes comprova continuidade em A | Estatísticas e apresentações simuladas em A e B | Node 26.13.1 | `D333DA733E1DBA580B36E5C532119F7D163EE6F8DE88371D591BACF70719D709` (`keep-fhd-metrics.mjs`) | `keep-fhd-metrics.test.mjs` | 3 × 60 s a 1 pacote/s; PLC 80 + 20 ms entre janelas; sem amostras úteis | Reprovados. Exigir estatísticas completas de Opus nas duas vias; falta de evidência → inconclusiva. O coletor original T84 conserva seu contrato. |
| A API indisponível parece recusa de codec em B1 | WebCodecs simulado, protocolo local e registro de diagnóstico | Node 26.13.1, Keep 1.1.0 | `0B25DFD1519DCC01E83D0C79A283125D62253517B1E1BEEED606575C7DEF83DE` (`keep-fhd-decoder.mjs`) | `keep-fhd-decoder.test.mjs`, `b1_reports_missing_api`, `b1-evidence.test.cjs` | API ausente ou incompleta, suporte negativo | `api` e `support` distintos até o registro sanitizado. Ambos impedem aprovação. |
| A cobrança cai antes da drenagem ou admite empréstimo pequeno | Sala em loopback, pressão de buffer e taxas sintéticas | Keep 1.1.0, debug MSVC | `49DEAEAAF7BFE156803828F7BAD3C411B0E6DB66E9315E8F65B63138287CED75` (testes) | `fhd_mixed_` + `priority_` | 9 + 67 aprovados, 403 filtrados | Cobrança 16.000 → 4.000 só após drenar. B recusada com déficit de exatamente 2.000 ao substituir Light; sem sondagem. |
| Controles dos coletores e design | Scripts locais, simulações | Node 26.13.1 | `12EF771CE477D3A87AF70AEDD8FC1C57545B5CC06E308D7BE392AFFE0BD03627` (`task-90-node.log`) | `node --test 'scripts/*.test.mjs' 'design/*.test.mjs'` | 222 aprovados, 0 falhas, 0 ignorados | Sem nova sessão real. |
| A onda preserva os controles T1 e a suíte local | Ambiente isolado T1, debug | Keep 1.1.0, rustc 1.100.1 MSVC | `A09346D3775681BA3B4A68C2A51DA684F8DF5A0647686929FA8BDC169F73085C` (`task-90-suite.log`) | `suite-local.ps1`, serial | 829 aprovados, 0 falhas, 25 ignorados, 3 filtrados | 14 aprovações e 1 ignorado de T1 preservados. Cinco aprovações a mais que na rodada inicial de T8. Mesmas três exclusões de rede. |
| SPS dos dois perfis em hardware | `TestPattern` original, teste release isolado | Keep 1.1.0, MSVC | `C2459ECF930C382C2EBA4A915D60800DB791467481835EC0F4CBB228BC9A32F9` | `hardware_annex_b_sps_for_both_profiles` | 1 aprovado, 478 filtrados | Controle local de Annex B, sem medida de entrega ou FPS. |
| O aplicativo comum exclui a bancada | Release normal isolado | Keep 1.1.0, MSVC | `C6E042F4262F4DF0B9699F74A928FE5FF0CB4744EF52FE3AC9E2AF6EF71D4173` | `check-release.cjs` | 0/4 marcadores no normal, 4/4 no teste | R3, T84, T84-test e B1-test conferidos por hash. |

`fmt --check`, Clippy, build release e `git diff --check` passaram. Evidência: `task-90-before/`, `task-90-diff.md`, `task-90-*.log` e `final-fix-report.md`. Os resultados de navegador pertencem exclusivamente aos emissores identificados nas respectivas sessões. Nenhuma autorização restante. **Manter T84**: A segue bloqueada, B permanece experimental. Entrega sustentada, sincronismo, retorno no Chromium e convivência com dois receptores reais continuam sem comprovação.

## Adendo — reprodução silenciada

Em 13/12/2026, duas autorizações individuais consumidas, emissor `52823DB5` e Chromium 159.0.8154.6 visível, um receptor local. Em ambas, três janelas de pelo menos 60 s e 10.824 quadros decodificados e desenhados a 1920×1080, cerca de 60 FPS.

| Caminho de áudio | Amostras recebidas na sessão | Blocos com sinal | Pares A/V | Resultado |
|---|---:|---:|---:|---|
| Web Audio direto | 0 | 0 | 0/180 | Continuidade reprovada |
| Mesma trilha também em elemento mudo com `play()` | 10.199.040 | 20.868 | 176/180 | Continuidade aprovada, sincronismo inconclusivo |

No segundo caso faltaram quatro referências sonoras. Entre os pares disponíveis, o atraso absoluto p95 foi 163,79 ms, acima da meta de 100 ms; máximo 164,38 ms, diferença entre as pontas 0,92 ms. O relógio de saída estimado foi comparado ao desenho no canvas. As duas sessões antecedem a [calibração adaptativa](2026-12-13-keep-fhd-sincronia-adaptativa.md).

Evidências em `.superpowers/sdd/2026-12-13-keep-fhd-diagnostico-local/`: `task-7-local.json` (`992223C1…`) e `spike-play/task-7-local.json` (`0C176EA2…`). Os resultados não qualificam o RTP nativo, o site, a convivência com outro navegador ou o retorno ao leve.

**Primeira rodada com calibração (`02EB7B9C`):** [inconclusiva](2026-12-13-keep-fhd-sincronia-adaptativa.md#rodada-única-autorizada--02eb7b9c). O alvo zero melhorou a mediana no aquecimento em apenas 0,22 ms e foi restaurado. Sem sequência final válida, nenhuma espera de vídeo foi aplicada. O par ICE em `in-progress` interrompeu a medição antes da primeira janela completa.

**Repetição com o mesmo binário:** [1080p60 e continuidade aprovados; sincronismo reprovado](2026-12-13-keep-fhd-sincronia-adaptativa.md#repetição-autorizada--mesmo-02eb7b9c). Três janelas completas, 180/180 pares válidos, p95 absoluto 131,35 ms. A compensação ficou em zero por falta de uma sequência confiável no trecho final do aquecimento. A falha de ICE não se repetiu; não há prova de que o foco da janela tenha causado a interrupção anterior.

**[Recuperação de pulso isolado e ensaio com áudio padrão](2026-12-13-keep-fhd-pulso-aquecimento.md):** `EC8F045A` qualificou vídeo e continuidade, com 180/180 pares e p95 A/V de 153,925 ms, reprovado. No ensaio temporário com o mesmo emissor e o áudio no padrão, a espera de imagem de 106 ms produziu p95 de 20,62 ms em 59/59 pares. Interrupção por ICE em `in-progress` antes de completar as três janelas. A/V segue sem aceite.

**[Áudio padrão e investigação ICE](2026-12-13-keep-fhd-audio-padrao-ice.md#rodada-única--9f1b93de):** `9F1B93DE` completou as três janelas, sem falha de ICE. Vídeo e continuidade recebida aprovados. A sonda identificou 28 de 213 pulsos da sessão; nenhum dos 181 da prova. A/V inconclusivo. A aprovação de recepção não comprova reprodução física.

**[Sonda terminal e relógio — 973F7AC4](2026-12-13-keep-fhd-relogio-sonda.md#rodada-autorizada--973f7ac4):** aprovação conjunta na bancada local B. Três janelas de 1080p60, 59,991 FPS, maior intervalo 31,7 ms, 9.036 pacotes Opus sem perdas ou ocultações nas janelas. A/V 180/180, p95 absoluto 32,44 ms, máximo 34,42 ms, diferença entre pontas 26,55 ms. Custo: 118 ms de espera programada na imagem. O resultado se restringe à sessão experimental local.

## T8 — nova validação controlada com 973F7AC4

**Os nove cenários com espectadores simulados passaram.** A codificação simultânea manteve o principal em 59,92 FPS e o leve em 29,97 FPS. Transporte, emissão em hardware e avaliação de sincronismo foram ensaiados separadamente. Não houve nova sessão de navegador ou live. Ainda falta medir apresentação, sincronismo e tráfego com dois receptores reais conectados ao mesmo Host.

### Isolamento e orçamento

- Com entrada tardia de um receptor limitado a 3.1, o principal manteve a reserva de 12.000 kbps, resolução e cadência de PTS. A reserva da sala passou de 12.000 para 14.000 e voltou a 12.000 kbps. Opus avançou com passo de 960 amostras nos dois. Os intervalos de baixa demanda não liberaram a reserva.
- A perda individual simulada de 30% deslocou apenas o afetado para o leve. Ele retomou o principal em quadro-chave após os relatórios de recuperação. Com perda comum, o controlador reduziu o alvo de 12.000 para 10.200 kbps. A perda de fragmento e o fechamento do canal de vídeo experimental preservaram Opus e o principal do outro receptor.
- Uma cópia em rota incerta ou TURN simulado ficou limitada a 8.000 kbps. Com cinco, foram 6.400 por cópia, totalizando 32.000. Os controles de sala cheia, déficit de 2.000 e saída com escrita retida impediram reutilizar saldo comprometido. São reservas e alvos, não tráfego medido na internet.

### Codificação simultânea e GPU

`diagnostics_gpu_matrix` em processos sequenciais, `TestPattern` sintético de 1280×720 ampliado para o principal, alvos de 8.000 e 1.500 kbps. Recortes de 60 s iniciados um segundo após o sinal de aquecimento. Intervalos entre callbacks de emissão, não de exibição. `nvidia-smi` mediu a GPU inteira aproximadamente uma vez por segundo, 59 leituras por recorte.

| Recorte | Principal 1080p (FPS) | Leve 540p (FPS) | Maior intervalo principal / leve (ms) | GPU média | Motor de codificação médio |
|---|---:|---:|---:|---:|---:|
| Principal sozinho | 59,98 | — | 29,56 / — | 23,75% | 10,85% |
| Duplo 1 | 59,97 | 29,97 | 29,52 / 52,42 | 29,17% | 12,25% |
| Duplo 2 | 59,90 | 29,98 | 44,26 / 49,40 | 32,59% | 14,75% |
| Duplo 3 | 59,88 | 29,95 | 37,31 / 64,37 | 31,75% | 14,10% |

Nos três recortes duplos, 10.785 quadros principais e 5.394 leves. A média do principal ficou 0,07 FPS abaixo do controle. Duas sessões de codificação em todas as 177 leituras duplas; nenhuma após encerrar. GPU média global de 31,17%, motor de codificação de 13,70%. Outras cargas da máquina podem afetar a comparação. Em controle separado com origem nativa 1920×1080, 61 quadros, 60,06 FPS e 1.656,06 kbps por PTS; a taxa dessa cena curta não estima o consumo com dois espectadores.

### Sincronismo e verificação

Com marcadores comuns e relógio virtual, a fila do principal preservou 180/180 pares. No leve, a injeção de mais 120 ms no áudio apenas no segundo minuto produziu p95 de 30 / 150 / 30 ms. A avaliação reprovou o minuto afetado e a série completa do leve, como esperado. Ao remover um pulso do terceiro minuto, 59/60 ficou inconclusivo. Esse controle exercita a avaliação por receptor, sem medir decodificação simultânea. O p95 de 32,44 ms no Chromium continua sendo evidência de um único receptor.

Executável de testes `973F7AC4F47EFF961E0BE31F0AE801B8EB2A1BE9D700D3438EBB32B6D72BA99F`. 66 testes Rust filtrados (9 de convivência, 18 de troca, 22 de prioridade, 6 de canal, 11 de sincronismo), 2 controles de hardware e 165 testes Node aprovados. A primeira chamada direta fora de `app/` não encontrou o auxiliar de Opus. A diferença de diretório foi reproduzida isoladamente e a seleção completa passou em `app/`, incluindo os 511 IDs após Opus real. Sem alteração no código.

Evidências em `.superpowers/sdd/2026-12-13-keep-fhd-convivencia-local/`: `local-app.json`, `hardware.json`, `receiver.log`, `gpu-0.json` a `gpu-3.json`, `av-control.json`. Referência estável `47BDCFA5` e controles preservados. O modo B permanece experimental.

## T8 — [rodada dupla 1E435F68](2026-12-13-keep-fhd-dupla.md#rodada-única--1e435f68)

**Inconclusiva, 0/3 janelas comuns.** As duas janelas abriram. A oitava verificação ICE do principal encontrou o mesmo par ainda nomeado em `in-progress`, com solicitação de consentimento avançando e sem avanço nas respostas. A bancada encerrou durante o aquecimento, antes de oferecer a mídia ao segundo receptor. A tentativa não mede o impacto do leve. O aceite de `973F7AC4` continua individual. Em teste separado de loopback, corrigido o cancelamento por reserva provisória antes do primeiro quadro-chave do novo receptor.

## T8 — [convivência local aprovada em 6487CE28](2026-12-13-keep-fhd-consentimento.md#rodada-única--6487ce28)

Dois receptores Chromium reais no mesmo computador, três janelas com 180,940 s comuns. Principal experimental 1080p60 por dados: 59,99 FPS apresentados, p95 A/V de 28,52 ms em 181/181 pares, imagem compensada em 101 ms. Leve 540p30 por RTP: 29,97 FPS apresentados, p95 de 61,48 ms em 182/182 pares. Ambos com Opus contínuo. O principal continuou após a saída do leve. Nenhuma pendência de consentimento foi observada; a releitura só foi exercitada offline. Permanecem pendentes dispositivos separados, redes reais e adoção. Modo B experimental, sem mudança no produto estável.
