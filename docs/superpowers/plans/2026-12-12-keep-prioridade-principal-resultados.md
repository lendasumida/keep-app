# Keep — prioridade do principal, 12/12/2026

**Resultado atual (T84):** perfil leve estável no Chromium local a 960×540 e 29,98 FPS. Recuperação individual com cinco rotas TURN simuladas aprovada na bancada. Full HD e recepção por TURN real ainda não demonstrados. O candidato segue isolado. Evidências finais no fim deste arquivo.

## T1 — fronteira de compatibilidade

**Full HD bloqueado.** Não há nova evidência de negociação natural suficiente. Prosseguir com a prioridade usando os controles positivos locais e as restrições reais de T3 da [regressão](2026-12-12-keep-regressao-1080p60-resultados.md), mantendo a validação por conexão.

| formato | resposta | elegível | medido ou simulado | bloqueio |
|---|---|---|---|---|
| 1920×1078 a 60 FPS | 3.1 sem extensões | não | medido em A, T3 | recebido acima do negociado |
| 960×540 a ~30 FPS | 3.1 sem extensões | sim quanto à geometria | medido em B/R3, T3 | só leve recebido; primeiro veto do principal não instrumentado |
| 1920×1078 a 60 FPS | 3.1 sem extensões | não | simulado | incompatível em rota direta ou incerta, inclusive com SPS baixo na variante direta |
| 1920×1080 a 60 FPS | 3.1 sem extensões | não | simulado | incompatível mesmo com oferta 4.2 |
| 1920×1080 a 60 FPS | 4.2 compatível | sim | simulado | nenhum em rota direta; fila após IDR completo |
| 960×540 a 30 FPS | 3.1 sem extensões | sim | simulado | nenhum com SPS 3.1 e geração atual; fila após pedido e IDR |

T3 registrou PT 102 e `42e01f` em A/B, sem SPS observado. Ambos os formatos do principal exigem 8.160 macroblocos/quadro e 489.600/s a 60 FPS, acima de 3.600 e 108.000/s em 3.1. No replay, mesmo com saldo de 32.000 kbps para 10.000 do principal ou 1.500 do leve, `ReceiverCaps::accepts` limita o formato. O veto reproduzido é suficiente; não identifica a sequência da live. Fila local com SPS sintético não comprova RTP nem decodificação. O aceite requer 1920×1080 decodificado em navegador real por três janelas visíveis consecutivas de pelo menos 60 s, cada uma ≥57 FPS, sem congelamentos ou envio incompatível.

### Referência inicial

`git rev-parse HEAD`: `ee77bd90e63334f62576ca41bd60777aea194f16`. `git status --short -uall`: 35 modificados e 46 não rastreados, idêntico ao registro integral em `.superpowers/sdd/2026-12-12-keep-prioridade-principal/task-1-before/inventory.txt`.

Cópias preservadas em `%TEMP%\opencode`, prefixo `t1-1576c8e9-dcf7-40cb-82fc-462b2e97f458-`. SHA-256 conferidos com T1 da regressão, sem execução:

| Cópia | SHA-256 |
|---|---|
| A | `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE` |
| B/R3 | `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C` |

Testes locais da árvore atual: `delivery_regression_trace` 3, `receiver_caps_31` 2, `browser_bound_payload_and_rejection` 1, `bandwidth_feedback_orders` 1. **7 passaram, 0 falharam, 0 ignorados, 350 filtrados.**

## T2 — orçamento da sala

Simulação local em `rtc_priority` sob `cfg(test)` até T6. Com 32.000 kbps, dois principais com teto de 15.000 deixam uma vaga leve a 2.000. Com teto de 20.000, recebem 16.000 cada, sem vaga; com déficit autorizado de 1.500, recebem 15.250 cada e cabe um leve a 1.500. A divisão usa o teto protegido, sem contar folga da rampa.

TDD: duas falhas de asserção iniciais, depois dois testes passaram (14 casos em ambos os sentidos e 21.780 combinações de contagens, saldo e empréstimo). `cargo fmt --check` e Clippy sem erros. Suíte Rust: **715 passaram, 0 falharam, 22 ignorados**.

## T3 — saúde individual, promoção e espera

Relógio simulado: 15 perdas abaixo de 2% no leve permitem avaliar promoção com sobra. Para reduzir a parcela dos ativos, `[10666,10666,10665]` falhou; três REMBs de 10.666 passaram até 5 s após a última chegada. Parcela maior, ausência, releitura ou geração nova não produziram prova. A espera de promoção após falha foi de 30 s. Sem vaga, reavaliação imediata; após falhas de rede, 5/10/20/30/30 s sem vídeo e retorno a 5 s após recuperação.

Primeiro sinal gera suspeita individual. Queda após três estimativas abaixo de 70% da oferta principal ou do piso leve de 1.500, duas perdas acima de 10% ou dois ciclos seguidos de fila cheia. T6 deve consumir a janela uma vez por geração e perfil via `Evidence::consume`, reusar o retorno no controlador e integrar isolamento e pressão coletiva. Política e histórico de três REMBs sob `cfg(test)` até lá. Sem validação em navegador.

TDD: cinco falhas de asserção iniciais e uma adicional para o retorno da janela. Verde: **6 testes T3 e 26 no filtro `bitrate`**. Formatação e Clippy passaram. Suíte Rust: **721 passaram, 0 falharam, 22 ignorados**.

### T3 — correção da revisão, rodada 1

`cargo test --offline --locked -j 2 --lib priority_evidence_overflow`: RED, 2 falhas. Após 15 perdas saudáveis, `[1000,10666,10666,10666]` autorizava promoção; uma queda de 1.499 com idade de 5.000 ms também era ignorada. `Reports` agora mantém até duas transições anteriores aos três REMBs: última queda abaixo de 1.500 e primeira recuperação. O consumo único respeita a ordem da perda, expira a queda aos 5.001 ms e permite nova promoção no 15º relatório saudável válido.

Em `app/`, GREEN: `cargo test --offline --locked -j 2 --lib -- priority_evidence priority_retry` (8 passaram, incluindo `priority_evidence_overflow_resets_light_until_fifteen_new_reports` e `priority_evidence_overflow_expires_by_arrival`); `cargo test --offline --locked -j 2 --lib bitrate` (26 passaram). `cargo fmt --check` e `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` saíram com 0. `cargo test --offline --locked -j 2`: **723 passaram, 0 falharam, 22 ignorados**.

### T4 — sondagem local da sala

Em `app/`, `cargo test --offline --locked -j 2 --lib priority_probe`: RED 5 falhas de asserção, depois RED adicional de descoberta (`Blocked` em vez de `DiscoverLight`); GREEN 6 passaram, 367 filtrados. `cargo fmt --check` e `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings`: saída 0. `cargo test --offline --locked -j 2`: **729 passaram, 0 falharam, 22 ignorados**.

Relógio simulado: qualificação até 19.999 ms, revogação aos 20.000 ms mesmo sem RTCP, novo início aos 60.000 ms. Fila por espera e geração. T2 recalcula 2×16.000 → 2×15.250 + 1.500 → 2×16.000 ou 3×10.666; com leve existente e sobra 500, 2×14.750 + 2.000 → 2×14.000 + 2×2.000. Autorrevisão: descontar o déficit do grupo protegido evita perder a reserva dos leves quando o teto configurado limita o principal. `FrameRate` consultado sem avançar contadores. Sob `cfg(test)` até T6: sincronizar candidatos e validar a prévia a cada ciclo, aceitar promoção só com `finish == true` e revalidar no IDR. Sem medição de encoder ou entrega real.

### T5 — pausa, retomada e escrita em voo

RED local: troca permaneceu pendente, queda prematura de 16.000 para 8.000 e compromisso de 18.000 ignorado. Outro RED na autorrevisão: erro da época anterior desativava o leve já retomado. GREEN em `app/`: `cargo test --offline --locked -j 2 --lib -- priority_pause_resume priority_inflight slow_audio_peer_isolated browser_mixed_late_promotion delivery_regression_trace --test-threads=1` → 9 passaram. `cargo fmt --check` e `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` → 0. `cargo test --offline --locked -j 2` → **733 passaram, 0 falharam, 22 ignorados**.

WebRTC local: fila cheia invalidada, dois pacotes Opus durante a pausa sem avanço do vídeo, retomada na mesma SSRC (+16.200 ticks) com IDR completo. Erro tardio após troca ou retomada não impede o delta seguinte. Durante cancelamento e substituição, os 16.000 da geração removida impediram nova cópia de 17.000; 16.000 couberam, e 17.000 após drenagem. Cobrança em produção sob trava de peers, sem I/O sob ela. T6 deve ativar `pause_video`, `resume_video` e `commit_video` (`cfg(test)`), atualizar/revogar compromissos e usar `Host::charged_kbps` incluindo gerações removidas. Sem validação de decodificação, navegador ou live.

Rodada 1: `priority_inflight_round_trip_{error,success}` em RED por desativação e início antecipado da avaliação em Main→Light→Main. O tempo do IDR aceito distingue cada troca sem descartar a fila. GREEN: filtros T5 mais `a_quality_switch_waits` → 12 passaram; ordem RTP, SSRC, avanço de 1.800 ticks/20 ms e troca recusada por fila cheia verificados. Formatação e Clippy passaram; suíte Rust: **735 passaram, 0 falharam, 22 ignorados**.

### T6 — admissão, controlador e recuperação em produção

RED `cargo test --offline --locked -j 2 --lib -- priority_room priority_controller priority_recovery --test-threads=1`: três falhas por asserção (8.000 em vez de 15.000 por rota incerta; direto preso a 6.400 após cinco TURN; Light com perda persistente não pausou). RED adicionais: empréstimo mantido sem encoder, tentativa inconclusiva sem retorno aos 60 s, falta de IDR na descoberta, demanda de recuperação ausente e entrega a 1.499. Em `app/`, GREEN `cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry --test-threads=1`: **44 passaram, 347 filtrados**.

Decisão local por geração com ordenação estável, limites individuais e consumo único de RTCP. Antes do primeiro feedback ou abaixo do piso, aprende SPS sem autorizar entrega. Sem reserva Main, a produção interna pode continuar. Sobra normal antes da sondagem. Com dois leves a 1.750 e sobra de 250, o empréstimo foi 1.500; ao mudar o grupo e sobrar saldo a reserva temporária caiu. Sem Light, a perda isolada não baixou o teto saudável; a perda comum continuou chegando ao controlador. A fila voltou a conferir a taxa real, incluindo nas retomadas. Sem alteração dos critérios de nível H.264.

Três peers WebRTC locais, rotas e sinais controlados: 2×16.000 → 2×15.250 + 1.500 → 3×10.666 só após prova e IDR reduzido. REMB insuficiente entre decisão e IDR impediu a promoção. Em outro cenário, dois Opus recebidos durante a pausa, retomada sem RTCP novo na mesma SSRC (+5.400 ticks). São taxas nominais e RTP local; não há prova de decodificação, banda de navegador nem live. T7: separar teto decidido de taxa restaurada e expor motivo, reserva e empréstimo sem duplicar tráfego. Contrato detalhado em `task-6-report.md` junto ao brief.

Verificação final: `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` e `git diff --check` passaram. `cargo test --offline --locked -j 2`: **747 passaram, 0 falharam, 22 ignorados**. Inclui promoções com margem sem REMB e promoção com redução pela estimativa exata de 8.000.

### T6 — correções da revisão, rodada 1

O histórico REMB era preenchido somente com `cfg(test)`. Um executável temporário normal, compilado com `rustc --edition 2024` a partir dos mesmos fontes, reproduziu `test=false before=16000 after=15250 cuts=[(None, None, 4000), (None, None, 4000)]`. Removida a condição, GREEN: `test=false before=16000 after=10666 cuts=[(Some(1200), Some(1200), 2800), (Some(1200), Some(1200), 2800)]`. O histórico também reteve queda e recuperação a 1.000/1.500. Ensaio isolado de lógica, sem depender do navegador.

Com dois ativos a 16.000, a primeira suspeita isola o feedback sem expulsar a cópia. O controlador considera pressão dos ativos mesmo com candidato direto sem entrega. A promoção que precisa de prova permanece Light até o escritor revalidar o IDR. Na barreira da escrita anterior, perda alta, geração Light substituída e espera real de 5.100 ms impediram o envio indevido; o controle válido recebeu Main. Durante a espera, 31.998 cobrados no total, incluindo o maior custo entre origem e destino. Expiração via fila ou feedback respeitou 30 s de carência. Sessão e bancada usam as mesmas filas e agregação de descartes; a saturação reduziu o alvo de 4.000 para 3.680 e vetou empréstimo.

RED de seis asserções no filtro `priority_review priority_room_busy` e uma em `priority_review_source`. GREEN `cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry --test-threads=1`: **51 passaram, 347 filtrados**. Comandos, limites e contrato T7 em `task-6-report.md`, rodada 1.

`cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` e `git diff --check` passaram. `cargo test --offline --locked -j 2`: **754 passaram, 0 falharam, 22 ignorados**. Validação local, sem live ou validação de hardware em navegador.

### T6 — revisão, rodada 2

Após corrigir a injeção de REMB e perda no relógio simulado (primeira regressão: 55 passaram, 1 falhou), `cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry video_rate_late --test-threads=1`: **56 passaram, 346 filtrados**. `cargo test --offline --locked -j 2`: **758 passaram, 0 falharam, 22 ignorados**. `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` e `git diff --check` passaram.

`cargo test --offline --locked -j 2 --lib -- priority_review_loan priority_review_rejected priority_review_writer_expired --test-threads=1`: RED 4 falharam, 1 passou → GREEN 5 passaram. Qualificação em +19 s, prazo contado da primeira redução: o escritor aceitou em +20 s menos 1 ns e recusou em +20/+21 s. Ciclo e fila também respeitaram o limite; cobrança de C zerada, teto restaurado a 16.000 no feedback. Sem empréstimo, a prova de 8.000 não recebe esse prazo. Relógio controlado substituiu a espera real e isolou REMB (≤5 s) de troca (<5 s). Após delta de 11.000 vetado antes da rota, o receptor voltou a receber deltas somente após novo IDR (81 antes de 87). WebRTC local, sem decodificação ou medição do encoder; detalhes em `task-6-report.md`.

### T6 — revisão, rodada 3

`cargo test --offline --locked -j 2 --lib -- priority_review_second_loan priority_review_resume_before --test-threads=1`: RED 15.250 em t=77 e 15.000 em t=50 em vez de 10.666 → GREEN 2 passaram. Pausa e retomada descartam amostras e preservam a carência absoluta. Após expiração em t=20, a retomada com sobra promoveu em t=50. Sem sobra, o mesmo `Host` iniciou nova sondagem da mesma geração em t=60 e entregou IDR em t=77 com novos relatórios e três novos REMBs. Relógio simulado e RTP local, sem decodificação ou live.

Corrigida também a recontagem de fila na expiração da troca para Light detectada por `a_poor_viewer_switches_*`. `cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry video_rate_late --test-threads=1`: **58 passaram, 346 filtrados**. `cargo test --offline --locked -j 2`: **760 passaram, 0 falharam, 22 ignorados**. `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings` e `git diff --check` passaram. Detalhes em `task-6-report.md`, rodada 3.

### T7 — diagnóstico por geração e decisão

`cargo test --offline --locked -j 2 --lib -- priority_diagnostics priority_end_to_end --test-threads=1`: RED sem cópia ao perder vínculo (0 em vez de 1), campos ausentes, cancelamento por encoder atribuído a saldo e cobrança diagnóstica de 0 em vez de 16.000 após saída da última geração com escrita em voo. GREEN **4 passaram, 402 filtrados**. `cargo fmt --check`, Clippy offline/locked em todos os alvos com avisos negados e `git diff --check` passaram. Rust **762 passaram, 0 falharam, 22 ignorados**; Node **102 passaram, 0 falharam ou ignorados**. Inventário: 35 modificados, 48 não rastreados. Comandos e limites em `task-7-report.md` junto ao brief.

Release isolada `%LOCALAPPDATA%\Temp\opencode\keep-priority-e170be5d-a2f0-460c-9051-6f111dbfb87a\release\keep.exe` SHA-256 `51368BA6BE604F0561C963EE75FF7BD6DED2201BF9B23E55596D0A52C568F18F`. No mesmo destino, `hardware_annex_b_sps_for_both_profiles` serial em release: **1 passou, 405 filtrados**. Originais e cópias T1 revalidados: A `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE`; R3 `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C`, inclusive `app/target/release/keep.exe`.

### T7 — rodada 1

Em `app/`, `cargo test --offline --locked -j 2 --lib -- priority_diagnostics priority_end_to_end --test-threads=1`: RED 3 falhas. Com vínculos renegociados para inativos e sem RTP recebido, diagnóstico contou 1 Opus e 41 bytes Main a 8.000; pressão comum apareceu como saldo; cancelamento por perda em +19,001 s apareceu como expiração na amostra em +21 s. RED intermediário: `proof` em vez de `encoder` no cancelamento. GREEN **7 passaram, 402 filtrados**. Planejador separa veto Main e de sondagem: TURN a 8.000 sem sobra `budget/route`, pressão `pressure/pressure`, sem prova `proof/nenhum`. Escritor registra cancelamento na decisão. Contador Opus requer retorno positivo em bytes. Vídeo mede aceitação pela API, excluindo pausas observadas: vínculo pausado continuou aguardando a taxa, controle ativo registrou retorno nominal em 500 ms simulados. Não comprova emissão RTP nem recuperação real.

`cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry video_rate_late --test-threads=1`: **63 passaram**. `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings`, `git diff --check`: saída 0. `cargo test --offline --locked -j 2`: **765 passaram, 0 falharam, 22 ignorados**. `cargo build --offline --locked --release -j 2 --target-dir "$env:CARGO_TARGET_DIR"` atualizou o mesmo destino isolado T7: novo SHA-256 `E9AD205116A72B536E40EFC822DA1CA1D8F306FB367BD8276B3DE4540A6913EB`, substituindo o anterior. A/R3 intactos. `cargo test --offline --locked -j 2 --release --lib hardware_annex_b_sps_for_both_profiles -- --ignored --test-threads=1`: **1 passou, 408 filtrados**.

### T7 — rodada 2: ocupação e carência

RED `cargo test --offline --locked -j 2 --lib priority_diagnostics_probe_queue -- --test-threads=1`: 1 falha, segundo elegível sem veto em vez de `occupied`. GREEN `cargo test --offline --locked -j 2 --lib -- priority_diagnostics priority_end_to_end --test-threads=1`: **8 passaram**. Dono sem veto, outro `occupied`; cancelamento por saúde aos 5 s, espera `cooldown` até 60 s menos 1 ns. Aos 60 s, quem já esperava assumiu a vaga. Vetos `health` e `route` preservados. Tetos e ordem conferidos com relógio simulado; sem medição de recepção.

`cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry video_rate_late --test-threads=1`: **64 passaram**. `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings`, `git diff --check`: saída 0. `cargo test --offline --locked -j 2`: **766 passaram, 0 falharam, 22 ignorados**. `cargo build --offline --locked --release -j 2 --target-dir "$env:CARGO_TARGET_DIR"` atualizou a release isolada T7, SHA-256 `9B8BC01666366B8A6314003186634BCD24B9313DC916DBA33F7FD0BCB2F76F38`. A/R3 intactos. `cargo test --offline --locked -j 2 --release --lib hardware_annex_b_sps_for_both_profiles -- --ignored --test-threads=1`: **1 passou, 409 filtrados**. TestPattern local, sem live.

### T80 — correção cumulativa

Em `app/`, `cargo test --offline --locked -j 2 --lib priority_cumulative -- --test-threads=1`: RED 4 falhas e controle de empréstimo verde; GREEN 5 passaram. Autorrevisão contra cópias iniciais, incluindo fontes não rastreados.

- Cancelamento por REMB 9.000 antes do IDR ou com ele retido na fila: RED 10.666 após três novos REMBs em vez de 15.000. O feedback agora limpa a prova e inicia carência absoluta. Light 2.000, estabilidade após 15 novos relatórios e promoção recebida exatamente aos +30 s.
- RED [20.000, 2.000] antes de descobrir SPS. Descoberta sem deslocar cinco TURN a 6.400, inclusive no fallback. Após SPS, direto compatível libera 20.000; 3.1 só recebe vaga Light confirmada, com 5×6.100 + 1.500. TURN simulado na decisão e na fila.
- RED segunda pausa ainda ativa após 5 s apesar da recuperação Main. Com 15 relatórios saudáveis recentes a espera volta a 5 s, sem evidência fica em 10 s. Promoção continua exclusiva do Light.
- Empréstimo parcial integrado: 2×14.125 + 2×1.750 deixa 250. Déficit 1.500, admissão só após quadro a 13.375, cobrança 32.000. Saída de um Light encerra o empréstimo e restaura [14.125, 1.875]. Com 31.998 cobrados e Light em voo, o escritor recusa IDR Main após REMB insuficiente. Controle adicional RED 1.666 em vez de 2.000 no Light com SPS desconhecido; descoberta agora precede a redução. Intermediário 68/69: ao baixar simultaneamente a configuração de 14.125 para 13.500, só 3 de 4 ativos permaneceram até o corte. Controle de entrada a configuração constante 13.500 passou com quatro ativos; continuidade durante reconfiguração simultânea não demonstrada.

`cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry video_rate_late --test-threads=1`: **69 passaram**. `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings`, `git diff --check`: saída 0. `cargo test --offline --locked -j 2`: **771 passaram, 0 falharam, 22 ignorados**. `cargo build --offline --locked --release -j 2 --target-dir "$env:CARGO_TARGET_DIR"` substituiu a release isolada T7, SHA-256 `2926BE7542FD930C3FDA583EECC928B3B1383DAA16638EC10D29E2991787440C`. A/R3, cópias T1 e R3 em `app/target/release` reconferidos e intactos. Mesmo destino isolado: `cargo test --offline --locked -j 2 --release --lib hardware_annex_b_sps_for_both_profiles -- --ignored --test-threads=1`: **1 passou, 414 filtrados**. Relógio controlado, RTCP injetado e TestPattern local; sem live nem promoção.

**Decisão histórica T80, anterior à correção T81:**

| comprovado | pendente | regressões | decisão |
|---|---|---|---|
| Política local: 2×16.000 → 2×15.250 + 1.500 → 3×10.666. A +19 s, IDR Main na fila, Light em voo, 1 s restante, cobrança 31.998, zero bytes Main aceitos pela API para C nessa janela. Dois Opus recebidos na espera e dois na pausa por falha Light. Expiração a +20 s. No cancelamento por encoder, teto 16.000 no ciclo, quadros aceitos pela API a 15.500 após 1 s e 16.000 após 2 s simulados. | Recuperação TURN sem SPS Light conhecido. | Revisão cumulativa confirmou as quatro correções, mas encontrou uma regressão alta na descoberta Light. | Prontidão local reprovada; manter candidato isolado. |
| RTP local, marcadores e taxas nominais controladas; TestPattern em hardware com SPS dos dois perfis e Light 3.1. | Sem receptor elegível demonstrado nem autorização externa: saudável sozinho, entrada do limitado, queda/retorno, orçamento cheio, promoção e cancelamento não medidos em live. REMB, áudio, FPS, perdas, congelamentos e custo reais pendentes. | Sem comparação externa nova. | Recepção real não aprovada; não instalar nem promover. |
| O veto 3.1 de T1 segue válido para o principal medido. | 1920×1080 decodificado em três janelas visíveis consecutivas ≥60 s, cada uma ≥57 FPS, sem congelamento nem envio incompatível; 30 FPS com ≥28,5 é parcial. | A diferença histórica A/R3 não foi resolvida em navegador. | Full HD permanece bloqueado. |

### Bloqueio após a revisão cumulativa (resolvido na T81)

Inspeção estática de `rtc_priority.rs:460–477,501–531`: com cinco TURN a 6.400 e falha persistente de um deles, quatro podem ocupar 4×8.000. O quinto ainda aceita Main, mas precisa do Light. Sem saldo ou SPS Light conhecido, `!c.main` impede pedir a descoberta e TURN não pode tomar empréstimo. Há risco de pausa indefinida. Falta cobrir a recuperação sem RTCP de vídeo durante a pausa, solicitando descoberta também por saúde e confirmando o SPS antes de reduzir os demais. A pausa transitória ao mudar simultaneamente a configuração é uma limitação anterior distinta.

### T81 — recuperação TURN e ensaio prático

`priority_turn_loss_discovers_light_without_spare` reproduziu a falta de `light_demand`. Após incluir a preferência pelo leve por saúde na descoberta, quatro mantiveram 8.000 até confirmar o SPS. O quinto voltou a receber RTP na mesma geração, sem RTCP adicional durante a pausa nem empréstimo. Distribuição final 4×7.625 + 1.500 = 32.000 kbps. TURN simulado na decisão e na fila, transporte RTP direto local. Revisão independente favorável. 772 testes Rust passaram, 22 ignorados, 102 Node passaram, hardware serial aprovado. Candidato isolado `18A3FB08…`.

Chromium 159.0.8154.6 temporário, uma sessão autorizada em 127.0.0.1. Emissor Rust de teste release `D3953C2F…`, TestPattern e silêncio Opus; sem desktop, microfone ou `/share`. 61 amostras visíveis em 60,188 s: H.264 PT 102 a 960×540, apenas 90 quadros (1,50 FPS), zero perdas ou descartes, um congelamento contabilizado. O vídeo ficou sem progresso por vários períodos; o contador não mede toda a paralisação. Áudio: 3.010 pacotes, sem perdas, avançou em todas as amostras. Janela reprovada. Resposta `42e01f`, principal 1920×1080p60 incompatível.

### T82 — diagnóstico autorizado

Segunda medição curta em loopback (12,137 s de coleta, build de testes instrumentada `5F246CCC…`). Após retomada, uma janela registrou três estimativas de 131 kbps e `light_failed` sem perda de vídeo. O conteúdo sintético enviava muito menos que o piso reservado de 1.500 kbps. A referência fixa de 1.050 kbps para a falha por banda provocava suspensão indevida. Captura parcial das linhas do emissor; a sequência da segunda falha contém as três taxas. Instrumentação removida. Evidências locais: `task-81-local.json` e `task-82-diag.json` no diretório de execução do plano.

### T82 — reteste Chromium autorizado

Falha de banda do leve avaliada contra 70% do menor valor entre a oferta efetiva da fonte e 1.500 kbps. A reserva e as exigências de promoção permanecem independentes. 775 testes Rust passaram e 22 foram ignorados, hardware serial aprovado. Release isolada `9C088E48…`, cópia `%TEMP%\opencode\keep-priority-T82-339d354e-d05e-44ac-8f55-4f16e4544bd8.exe`. A bancada usa o emissor de testes release `A02726E7…`, não o aplicativo instalado.

| Chromium 159.0.8154.6, H.264 PT 102, 960×540 | T81 | T82 |
|---|---:|---:|
| Janela visível | 60,188 s | 60,073 s |
| Quadros decodificados | 90 | 1.801 |
| FPS decodificados | 1,50 | 29,98 |
| Intervalos sem quadros novos | 54/60 | 0/60 |
| Congelamentos contabilizados | 1 | 0 |
| Pacotes de vídeo perdidos / quadros descartados | 0 / 0 | 0 / 0 |
| Pacotes Opus de silêncio recebidos / perdidos | 3.010 / 0 | 3.004 / 0 |

T82 (`task-82-final.json`): 29 a 31 quadros por intervalo, áudio avançou nos 60 intervalos. 60 estados do emissor em Light, nenhum pacote incompatível registrado. Os 42,23 kbps recebidos refletem a imagem sintética. A janela comprova continuidade do leve no cenário local. O coletor reprovou o critério Full HD: resposta 3.1 (`42e01f`), principal 1920×1080p60 incompatível. Autorizações consumidas. Sem medição externa, compartilhamento de tela ou múltiplos navegadores.

### T83 — ordem temporal da mídia e do feedback

Um IDR de 25.000 bytes depois de três estimativas de 131 kbps na mesma janela podia aumentar retroativamente a referência de 100 para 300 kbps. Relatórios anteriores à mídia também podiam contar para promoção. As duas falhas foram reproduzidas na bancada e os testes passaram ao considerar apenas os bytes ofertados até o instante de cada relatório. Histórico de 256 registros por fonte, sem guardar mídia.

76 testes direcionados e 778 Rust na suíte completa, 22 ignorados. Teste serial de hardware aprovado. Formatação, Clippy, build release e `git diff --check` aprovados. Candidato isolado `%TEMP%\opencode\keep-priority-e170be5d-a2f0-460c-9051-6f111dbfb87a\release\keep.exe`, SHA-256 `7374282F4A1476D19A737B9237C5259B093E7B9AB125E92C4AD037FD1A599C88`. A janela de 29,98 FPS pertence à T82; a T83 não foi medida no Chromium.

### T84 — versão final da rodada local

Corrigido o cálculo no meio do ciclo: com 93.750 bytes até 500 ms, a referência é 1.500 kbps. Estimativas de 600 kbps provocam suspeita e pausa na terceira ocorrência, sem contar bytes de quadros posteriores. Revisão independente aprovada. Um quadro isolado mantém cálculo conservador; rajadas curtas ainda podem afetar a estimativa.

78 testes direcionados, 780 Rust aprovados na suíte, 22 ignorados, 102 Node aprovados, teste serial de hardware aprovado. Formatação, Clippy, `git diff --check` e release passaram. Caminho isolado da T83 atualizado para SHA-256 `E094440B317DF2EB1F99AD9B5E47787730E69F45019448D2DAC9AF587FD09EE7`. R3 e cópia da T82 preservadas.

Última janela especificamente autorizada, emissor de testes release `D825D1F1…` com TestPattern e silêncio Opus, Chromium 159.0.8154.6 local. `task-84-final.json`: 61 amostras visíveis em 60,432 s, H.264 PT 102, 1.812 quadros a 960×540 (29,98 FPS), 29–31 quadros por intervalo. Nenhum congelamento, descarte ou perda de pacote. 3.022 pacotes de áudio recebidos, progresso em 60/60 intervalos. A taxa recebida de 42,59 kbps corresponde à cena sintética.

| Comprovado | Pendente | Regressões | Decisão |
|---|---|---|---|
| 60 estados em Light, áudio contínuo e 0 pacotes incompatíveis | TURN externo, vários navegadores e uso real | Falha de descoberta TURN e pausas por baixa demanda corrigidas nos controles | Aprovar a validação local do leve; manter candidato isolado |
| Principal gerado a 1920×1080p60, incompatível em 60/60 estados com a resposta `42e01f` | Receptor com negociação H.264 suficiente e três janelas de 60 s ≥57 FPS | Critério Full HD reprovado por resolução | Não declarar 1080p60 recuperado |
