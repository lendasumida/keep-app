# Keep — prioridade inteligente por espectador · Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Proteger o vídeo dos espectadores saudáveis, com uma oportunidade limitada para avaliar quem entra sem saldo de upload e retorno automático após falha individual.

**Architecture:** Verificar primeiro o limite de negociação já medido. Separar saúde individual, orçamento desejado da sala e autorização efetiva por quadro; aplicar uma única decisão por geração no roteador e no controlador. Pausa suspende vídeo sem encerrar o peer ou criar outro encoder.

**Tech Stack:** Windows, Rust, Tokio, webrtc-rs, Media Foundation, Node e PowerShell.

**Spec:** `docs/superpowers/specs/2026-12-12-keep-prioridade-principal-design.md` (opção B aprovada).

## Global Constraints

- Worktree `ajustes-interface`, sem commits, instalação, publicação, mudanças no site, `/share`, servidor ou `bitrate-upload`. Cada rodada externa requer autorização específica. A autorização A→B anterior terminou.
- Apenas H.264 por Media Foundation. No máximo dois encoders de hardware: principal compartilhado e leve sob demanda até 960×540p30 a 1.500–2.000 kbps. Sem alterar SDP/SPS, ignorar `ReceiverCaps`, criar terceiro perfil ou usar WebCodecs como prova de compatibilidade.
- Soma de reservas de vídeo ≤32.000 kbps; TURN ou rota incerta ≤8.000 kbps por cópia. Preservar Opus estéreo 48 kHz/128 kbps, filas por espectador, interface, mixer, ganhos, atalhos, bandeja e cadência em repouso.
- Um implementador por etapa e um revisor independente antes de avançar. Revisão cumulativa no final. Salvar cópias antes das mudanças e comparar com elas, incluindo arquivos não rastreados. Não restaurar em bloco nem reformatar trabalho alheio.
- R = `docs/superpowers/plans/2026-12-12-keep-prioridade-principal-resultados.md`. Registrar testes vermelhos e verdes, limitações e decisão de cada etapa. Sem links de sala, identificadores pessoais, endereços, SDP bruto ou mídia.
- Cargo em `app/`, `--offline --locked -j 2`, `LOCALAPPDATA` temporário exclusivo por processo, CMake do VS 2022 BuildTools. Testes com relógio injetado, sem esperas reais para limiares. Hardware em série. Node e Git na raiz.

## Review Focus

1. Uma conexão 3.1 não pode virar elegível por ter banda de sobra ou pela promoção de outro peer (T1, T6).
2. Uma rota incerta ou um leve pendente não pode limitar novamente os saudáveis por uma segunda divisão no controlador (T2, T6).
3. Ausência de RTCP e reconexões rápidas não podem fabricar capacidade nem reiniciar o prazo da sala (T3, T4).
4. Um IDR em voo durante pausa, mudança de rota ou troca de geração não pode gastar saldo já realocado (T5).
5. Falha do leve ou pausa prolongada não pode interromper áudio, impedir retomada ou manter o encoder ligado sem demanda (T6, T7).

## Mapa de arquivos

`app/src/bitrate.rs`: saúde, limites e controlador. Novo `app/src/rtc_priority.rs`, submódulo privado de `rtc.rs`: política determinística da sala, sem rede. `app/src/rtc.rs`: integração, reservas e escritor. `app/src/session.rs`: ciclo dos encoders. `app/src/diagnostics.rs`: observação agregada. `app/src/rtc_quality_test.rs`: testes integrados. `app/src/rtc_browser_test.rs`: adaptar a bancada à mesma interface. Evitar alteração do pipeline de captura.

---

### Task 1: Fixar a fronteira de compatibilidade e a referência inicial

**Files:** criar R; ler `docs/superpowers/plans/2026-12-12-keep-regressao-1080p60-resultados.md`, `app/src/{rtc_h264,rtc_quality_test,rtc,bitrate}.rs`. Sem mudança de produção.

**Interfaces:** `delivery_regression_trace`, `ReceiverCaps::accepts` e `Host::feedback_for_routes` existentes. Saída em R: `formato | resposta | elegível | medido ou simulado | bloqueio`.

- [ ] Registrar `git status --short -uall`, `git rev-parse HEAD` e hashes SHA-256 das cópias A e R3 contra a tabela T1 da regressão. Não executar ou substituir esses binários.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- delivery_regression_trace receiver_caps_31 browser_bound_payload_and_rejection bandwidth_feedback_orders --test-threads=1`. Exigir testes encontrados em cada grupo, zero falhas e separar ignorados.
- [ ] Confirmar no replay: 3.1 sem extensões recusa 1920×1078 e 1920×1080 a 60 mesmo com saldo; 4.2 compatível permite a fila após IDR; leve 3.1 passa. Documentar que fila não comprova recepção e o primeiro veto da live B não foi instrumentado.
- [ ] Registrar Full HD bloqueado se não houver evidência nova de negociação natural. Prosseguir com prioridade usando positivas locais e negativas reais. Não repetir a live ou criar uma exceção de codec.

### Task 2: Calcular a divisão da sala antes de mexer nas filas

**Files:** criar `app/src/rtc_priority.rs` com testes internos; declarar módulo em `app/src/rtc.rs`; consumir constantes de `app/src/bitrate.rs`.

**Interfaces:** `BudgetInput { main: u32, light: u32, cap: u32, common: u32, loan: u32 }` (contagens solicitadas, teto configurado, limite comum, empréstimo autorizado em kbps); `Allocation { main_kbps: u32, light_kbps: u32, light_slots: u32 }`; `allocate(input: BudgetInput) -> Allocation`. Tipos internos ao RTC. Até T6 exercitar novos componentes ainda não ligados via `cfg(test)` sem silenciar avisos globalmente.

- [ ] Escrever `priority_budget` com tabela `(main, light, cap, common, loan) → (principal, leve, vagas)`:

```text
(2,2,15000,32000,0)    → (15000,2000,1)
(3,1,10000,32000,0)    → (10000,2000,1)
(2,1,20000,32000,0)    → (16000,0,0)
(2,1,20000,32000,1500) → (15250,1500,1)
(4,1,20000,32000,0)    → (8000,0,0)
(0,5,20000,32000,0)    → (0,2000,5)
(0,0,20000,32000,0)    → (0,0,0)
```

- [ ] Rodar `cargo test --offline --locked -j 2 --lib priority_budget`; confirmar falha inicial. Adicionar propriedade para contagens 0..=32, limites comuns 0, 1.499, 1.500, 8.000 e 32.000: sem divisão por zero, sem extrapolar saldo, leve ausente ou no intervalo, `light_slots <= light`. Se nem o piso do principal couber, retornar zero para ele e reavaliar admissões em T6.
- [ ] Implementar `allocate`: `common` é orçamento agregado, limitado a 32.000, não a vazão instantânea do encoder. Proteger primeiro `min(cap, (common - loan) / main)` quando houver principal, com subtração saturada; manter a sobra de arredondamento. Calcular vagas pelo piso e depois a taxa compartilhada dos admitidos. Nunca reservar soma de pisos acima do saldo nem usar folga da rampa.
- [ ] Repetir `priority_budget` e comprovar que os resultados não dependem da ordem de pedidos. Em T6 retirar a função antiga `profile_ceilings` e migrar as asserções que congelam a precedência do leve.

### Task 3: Distinguir saúde, evidência de promoção e espera por vaga

**Files:** `app/src/bitrate.rs` (`ProfileHealth`), `app/src/rtc.rs` (`Reports`), `app/src/rtc_priority.rs` (estado por geração).

**Interfaces:** `Evidence::observe(&mut self, now: Instant, estimate: Option<u32>, loss: Option<f32>, full: bool, required: u32)`, `Evidence::qualified(&self, now: Instant, required: u32) -> bool`, `Evidence::light_failed(&self) -> bool`, `Retry::failed(&mut self, now: Instant)`, `Retry::ready(&self, now: Instant) -> bool`. Reutilizar `ProfileHealth::report` para estabilidade, sem dois consumidores do mesmo relatório.

- [ ] Criar `priority_evidence` e `priority_retry`: 15 perdas abaixo de 2% no leve sem banda confiável não autorizam reduzir os ativos. Para parcela 10.666, amostras `[10666,10666,10665]` falham; três de 10.666 passam se também estável e último há ≤5 s. Reprovar dado vencido, reaproveitado, troca de geração ou nova parcela maior sem evidência correspondente.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- priority_evidence priority_retry` e verificar vermelho.
- [ ] Consumir estimativas individuais novas do caminho RTCP já usado por `Reports::estimate`; não usar bytes recebidos, alvo do encoder ou `None` como estimativa. Exigir três relatórios consecutivos suficientes para a parcela após entrada; não contar duas vezes a mesma amostra. Distinguir perda ausente de zero. Manter 30 s entre tentativas de promoção após falha.
- [ ] Cobrir queda individual: três estimativas abaixo de 70% da referência, duas perdas acima de 10% ou dois ciclos seguidos de fila cheia. Usar oferta principal para Main e referência 1.500 para Light. Isolar o suspeito na primeira indicação; manter pressão coletiva quando todos degradarem. Reavaliar espera por vaga imediatamente; após falha, testar prazos de 5, 10, 20, 30, 30 s mesmo sem vídeo, reiniciando a sequência após recuperação estável.
- [ ] Repetir os filtros e rodar `cargo test --offline --locked -j 2 --lib bitrate`; exigir novos e antigos verdes.

### Task 4: Delimitar a sondagem da opção B

**Files:** `app/src/rtc_priority.rs`, `app/src/bitrate.rs` (limiares de `FrameRate`).

**Interfaces:** `ProbeInput { generation: u64, eligible: bool, spare: u32, light_rate: u32, cadence_safe: bool, common_pressure: bool }`; `RoomProbe::start(&mut self, now: Instant, input: ProbeInput) -> Option<u32>` devolve empréstimo; `RoomProbe::finish(&mut self, now: Instant, generation: u64, outcome: ProbeOutcome) -> bool`, com `ProbeOutcome::{Pending, Qualified, Cancelled}`. Expiração prevalece sobre sucesso tardio. O relógio de intervalo pertence à sala; desconectar cancela o dono sem zerar o intervalo.

- [ ] Escrever `priority_probe`: com sobra 500 e leve a 2.000 emprestar 1.500; primeira cópia sem sobra empresta 1.500; sobra integral não consome tentativa. Impedir novo dono simultâneo, rejeitar evento de geração anterior, expirar exatamente em 20 s desde a redução, negar reinício em 59,999 s e aceitar em 60 s. Repetir com reconexão, falha e ausência de RTCP.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib priority_probe` e conferir vermelho.
- [ ] Implementar fila estável por ordem de espera, desempate por geração. Admitir somente direto comprovado, principal e leve compatíveis, sem falha recente nem pressão comum. Se o formato leve ainda não for conhecido, permitir descoberta local antes de emprestar, sem liberar mídia incompatível. Bloquear redução abaixo do piso ou que acione redução de FPS; verificar os mesmos limiares de `FrameRate` sem avançar seus contadores.
- [ ] Cobrar apenas o déficit até 2.000 na sala, incluindo espera por encoder e IDR nos 20 s. Finalizar no mesmo ciclo em sucesso, falha, desconexão, mudança de rota, perda de elegibilidade ou vencimento. Recalcular sem empréstimo, não restaurar valor obsoleto se o grupo mudou. Preservar intervalo global mesmo após cancelamento.
- [ ] Repetir `priority_probe` com relógio simulado; testar que candidato inconclusivo não monopoliza a fila e que retentativa normal com saldo não usa o empréstimo.

### Task 5: Suspender e retomar vídeo sem perder áudio nem reutilizar saldo em voo

**Files:** `app/src/rtc.rs` (`PeerVideo`, `Host` envio, `write_video`), `app/src/rtc_quality_test.rs`.

**Interfaces:** `PeerVideo::pause_video(&mut self)`, `PeerVideo::resume_video(&mut self, target: VideoProfile, now: Instant)`, `PeerVideo::charged_kbps(&self) -> u32`. Pausa é estado de entrega, não variante de `VideoProfile`. Preservar contratos de `authorize`, `route`, `PeerAudio` e `ReceiverCaps`.

- [ ] Escrever `priority_pause_resume` e `priority_inflight`: pausar com fila cheia e IDR pendente, bloquear uma escrita com barreira controlada e tentar realocar seu orçamento. Exigir `active == false`, sem novos pacotes de vídeo, progresso Opus e nenhum gasto duplicado. Simular erro e cancelamento da tarefa, desconexão e substituição por nova geração.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- priority_pause_resume priority_inflight --test-threads=1`; confirmar falha.
- [ ] Invalidar época, descartar pendências e impedir reenfileiramento durante pausa. Continuar aprendendo formato via SPS válido antes do veto de entrega para não bloquear retomada. Preservar trilha, timestamps crescentes e exigir SPS/PPS/IDR atuais antes de liberar deltas.
- [ ] Reservar por pessoa o máximo de taxa ativa, destino comprometido e escrita em curso. Adquirir guarda de escrita sob trava após checagem final, liberar por `Drop` inclusive em erro; manter cobrança da geração removida até drenagem, sem manter trava durante `await`. Não tratar como livre a diferença de taxa antes de o quadro efetivamente caber. Verificar conexão, vínculo, geração, época, teto de rota e saldo no último ponto antes de envio.
- [ ] Repetir filtros mais `slow_audio_peer_isolated`, `browser_mixed_late_promotion` e `delivery_regression_trace`. Exigir zero pacotes indevidos e soma ≤32.000 em cada transição.

### Task 6: Integrar admissão, controlador, feedback e demanda do leve

**Files:** `app/src/{rtc_priority,rtc,bitrate,session,rtc_browser_test,rtc_quality_test}.rs`. Atualizar todos os chamadores de `quality_feedback` inclusive testes.

**Interfaces:** `PolicyLimits { configured: u32, common: u32, light_rate: u32, min_main_for_fps: u32 }` em `rtc.rs`; `Host::quality_feedback(&self, main_target: u32, main_offer: u32, can_light: bool, limits: PolicyLimits) -> QualityFeedback` assíncrono; `feedback_for_routes` recebe também `limits` e `now: Instant` para reprodução determinística. Consumir T2–T5. Conservar `QualityFeedback.profiles`, `ceilings`, `wants_light`, `light_demand`, `audience` e `copies`.

- [ ] Adicionar `priority_room`, `priority_controller` e `priority_recovery` com as distribuições T2. Asserções por geração: mesmo alvo e FPS dos saudáveis que no controle sem o ruim, exceto empréstimo autorizado; TURN/ND nunca acima de 8.000; entrada 3.1 não recebe Main incompatível. Inverter ordem de inserção e simular direta→incerta→TURN→direta.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- priority_room priority_controller priority_recovery --test-threads=1` e confirmar que a política anterior reduz o teto ou viola a seleção esperada.
- [ ] Em `session.rs`, capturar configuração antes do feedback. Usar 32.000 como limite agregado na ausência de limite comum comprovado; conservar reação do controlador a descartes da origem, saturação comum e perda coletiva. Não deduzir capacidade total da taxa medida de um peer. Informar taxa real do leve e piso de proteção de FPS. Usar as mesmas entradas na bancada.
- [ ] Ativar `rtc_priority` fora de `cfg(test)`. Em `feedback_for_routes`, coletar primeiro estados e sinais uma vez; decidir depois em ordem estável. Proteger diretos saudáveis; sem grupo permitir primeira tentativa compatível. Sem diretos, maximizar pessoas com vídeo antes da qualidade, reservando para quem só aceita Main. Testar cinco TURN a até 6.400 cada e mistura de elegibilidade. Na chegada de direto, retirar ou realocar limitados antes de elevar Main. Desconectados não reservam além de escrita em voo.
- [ ] Aplicar `allocate`, `Evidence`, `Retry` e `RoomProbe` antes de autorizar cópias. Usar sobra normal antes de emprestar. Manter ativos em empate e depois ordem de espera. Reaplicar saldo e taxa do quadro na fila, sem substituir um peer duas vezes. Candidato pendente não entra no divisor protegido. Só efetivar nova divisão com evidência T3 quando reduzir a parcela dos saudáveis. Com saldo suficiente preservar tentativas normais sem exigir estimativa impossível.
- [ ] Eliminar a reserva leve antecipada e o teto global por `uncertain_main`. Separar audiência observada dos participantes que limitam `Controller::update` para não reintroduzir teto via `feedback.relayed`, número de cópias ou `backoff`. Não ignorar quedas coletivas nem o teto real da rota individual. Manter redução de FPS antes de resolução sob insuficiência comum.
- [ ] Tratar zero vagas como zero entregas, não elevar por `FLOOR_KBPS`. Sem destinatário principal não desligar a produção necessária à descoberta de SPS; distinguir reserva zero de alvo interno do encoder. Ativar Light somente por vaga, descoberta limitada ou recuperação válida, respeitar indisponibilidade, período de repouso existente e geração. Coalescer pedidos de IDR por perfil. Sem leve, excluir o suspeito da pressão dos saudáveis e pausar apenas sua cópia se necessário.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- priority_ bandwidth_feedback_orders a_poor_viewer_switches browser_mixed_late_promotion delivery_regression_trace light_retry --test-threads=1`. Revisar mudanças nos testes antigos somente onde a regra aprovada mudou. Exigir recuperação após falha do encoder e retorno do áudio sem recriar peer.

### Task 7: Medir a política e decidir sobre adoção

**Files:** `app/src/{diagnostics,rtc,session,rtc_quality_test}.rs`, R. Reusar `scripts/keep-{delivery,receiver,browser,regression}.mjs`.

**Interfaces:** ampliar `CopyWindow` com `paused: bool`, `reserved_kbps: u32`, `loan_kbps: u32` e `reason: &'static str` de vocabulário fechado. Registrar por geração efêmera a fila, transições, taxa efetiva, bytes, tempo de restauração e continuidade de áudio. Não somar empréstimo como tráfego adicional.

- [ ] Escrever `priority_diagnostics` e `priority_end_to_end`: verificar motivo de recusa por capacidade, rota, saúde ou saldo, espera de IDR e término da sondagem. Distinguir teto restaurado no ciclo de cancelamento de taxa efetiva recuperada posteriormente. Testar 2×16.000 → 2×15.250 + 1.500 → 3×10.666 ou retorno a 2×16.000; falha do leve e fila lenta não podem bloquear Opus.
- [ ] Rodar `cargo test --offline --locked -j 2 --lib -- priority_diagnostics priority_end_to_end --test-threads=1` para vermelho. Instrumentar decisões reais em `rtc.rs` e emissão agregada em `diagnostics.rs` sob diagnóstico existente. Repetir para verde. Não inferir o veto exclusivamente da resolução.
- [ ] Rodar `cargo fmt --check`, `cargo clippy --offline --locked -j 2 --all-targets -- -D warnings`, `cargo test --offline --locked -j 2`, `node --test 'scripts/*.test.mjs' 'design/*.test.mjs'`, `git diff --check` e inventário dos arquivos novos. Conferir falhas e ignorados. Build `cargo build --offline --locked --release -j 2 --target-dir "$env:TEMP\opencode\keep-priority-$([guid]::NewGuid())"`; registrar caminho efetivo e SHA-256, sem substituir R3.
- [ ] Executar serialmente `cargo test --offline --locked -j 2 --release --lib hardware_annex_b_sps_for_both_profiles -- --ignored --test-threads=1` no mesmo destino isolado via `CARGO_TARGET_DIR`; conferir ao menos um teste e registrar limitações. Revalidar hashes A/R3. Revisão cumulativa incluindo alterações não rastreadas e riscos pendentes.
- [ ] Só com autorização específica, medir em receptores reais elegíveis: saudável sozinho, limitado entrando, queda e retorno, orçamento cheio, promoção e cancelamento. Comparar alvo, FPS, resolução, perdas, congelamentos, áudio e custo por espectador antes/durante/depois. Sem receptor capaz, registrar cenário não medido. Aceite Full HD separado: três janelas visíveis consecutivas ≥60 s a 1920×1080 e ≥57 FPS cada, nenhum congelamento ou envio incompatível. 1080p30 ≥28,5 FPS é parcial.
- [ ] Encerrar R com `comprovado | pendente | regressões | decisão`, separando aprovação da política local, recepção real e recuperação Full HD. Não alterar instalação nem promover candidato automaticamente.
