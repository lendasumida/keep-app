# Keep — continuidade do perfil leve Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Evitar que a estimativa baixa de banda, sozinha, faça o Keep pausar o perfil leve.

**Architecture:** Tornar a falha de `ProfileHealth` dependente do perfil. `Evidence` mantém a suspeita e a contagem de fila cheia. O planejador, o orçamento, as esperas e o escritor RTP continuam responsáveis pelas decisões atuais.

**Tech Stack:** Rust MSVC, Tokio, WebRTC, pares locais com relógio controlado.

**Spec:** [Desenho aprovado](../specs/2026-12-13-keep-continuidade-leve-design.md)

## Global Constraints

- H.264 exclusivo; dois encoders no máximo, 32.000 kbps na sala, 8.000 por rota incerta/TURN. Preservar áudio, prioridade, T84 e os demais artefatos de referência.
- Sem commits, navegação, live, rede externa, alteração de `/share`, servidor ou `bitrate-upload`. Não sobrescrever trabalho anterior.
- Na raiz, `P=.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60`, `C=powershell -NoProfile -ExecutionPolicy Bypass -File $P/cargo-local.ps1`. Usar o ambiente de T1 e o recorte local, sem os três testes de rede.

## Review Focus

1. Três REMBs baixos no mesmo ciclo não pausam o leve, mesmo após retomada.
2. Taxa baixa por vários ciclos conserva vídeo sem qualificar promoção.
3. Duas perdas consecutivas acima de 10% ou dois ciclos com fila cheia ainda pausam o leve; Opus continua.
4. O receptor saudável conserva vídeo; a taxa baixa ainda pode derrubar o principal.
5. Falta de verba, empréstimo vencido ou ausência de amostra não dão direito a transmissão ou promoção.

---

### Task 1: Separar suspeita de falha e verificar continuidade

**Files:** `app/src/bitrate.rs` (`ProfileHealth`), `app/src/rtc_priority.rs` (`Evidence` e controles), `app/src/rtc_quality_test.rs` (testes com pares).

**Interfaces:** `ProfileHealth::failed(&self, profile: VideoProfile) -> bool`, chamado por `report` e `Evidence::failed(&self) -> bool`. Reusar `priority_host`, `join`, `cycle`, `next_marker` e o relógio de testes.

- [x] **1. Reproduzir.** Em `priority_evidence_individual_signals`, distinguir taxa de perda e fila: após o limiar, `assert_eq!(e.failed(), profile == Main || estimate.is_none());` e conferir a suspeita no leve. No cenário de 600 kbps por três ciclos, exigir `assert_eq!(states, [(true, false, 1); 3]);`. No de dois pares, manter a fronteira de 1.050 e exigir `assert_eq!(q.audience.len(), 2);` após três estimativas baixas, com mídia posterior e sem promoção. No teste de recuperação por perda, após o IDR, injetar um lote de três estimativas de 136 kbps sob carga e verificar vídeo e Opus.
- [x] **2. Vermelho.** `C test --offline --locked -j 2 --lib priority_` deve falhar pelas pausas indevidas do leve. Conferir os casos de orçamento, empréstimo, ausência de oferta e perda como controles.
- [x] **3. Corrigir.** Em `ProfileHealth::failed`, limitar a falha por `low_rate >= 3` ao principal, mantendo `high_loss >= 2` para ambos. Propagar o perfil e manter `full_cycles >= 2`, `degraded`, estabilidade e promoção. Não reclassificar taxa baixa como saúde.
- [x] **4. Verde.** Repetir o filtro `priority_`, incluindo `priority_budget`, `priority_review_loan_cycle`, `priority_light_offer_empty_window_gives_no_credit_or_failure` e `priority_recovery_light_failure_priority_diagnostics`. Exigir zero falhas.
- [x] **5. Verificar.** `C fmt --check`, `C clippy --offline --locked -j 2 --all-targets -- -D warnings`, `powershell -NoProfile -ExecutionPolicy Bypass -File $P/suite-local.ps1`, `C build --offline --locked --release -j 2`, `node $P/check-release.cjs`, `git diff --check`. Conferir saídas zero, candidatos separados e revisão do delta local. Não atribuir FPS real ao resultado.

## Resultado local

Quatro testes reproduziram as pausas por estimativa baixa antes da correção. A revisão identificou ainda uma promoção já pendente que podia trocar de perfil apesar da suspeita. `priority_low_remb_cancels_pending_main_with_spare_capacity` confirmou o envio indevido do principal e, após corrigir `app/src/rtc.rs`, a continuidade do leve. A suspensão da promoção preserva a sequência de perdas ou fila cheia.

Suíte final: 830 aprovados, 25 ignorados, 3 testes de rede excluídos. Formatação, Clippy, release e isolamento verificados. Candidato local SHA-256 `389BBDCC3CD611DA99F292BF4D85E2B60BAC4932E362330F0C03DE4BAAF022FC`. A medição em live está pendente. O caso de fila cheia em dois ciclos tem cobertura unitária; a verificação conjunta em pares com Opus ficou para uma próxima rodada.
