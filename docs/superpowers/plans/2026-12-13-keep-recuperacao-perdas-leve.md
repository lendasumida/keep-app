# Keep — recuperação do leve após perdas Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tolerar duas leituras ruins no leve e limitar sua espera programada a 5 s.

**Architecture:** Distinguir os perfis no limiar de perda de `ProfileHealth` e na tabela de espera de `Retry`. O Host informa qual perfil falhou. Manter o contador individual até recuperação estável, o agrupamento RTCP por ciclo e a admissão por orçamento.

**Tech Stack:** Rust MSVC, Tokio, WebRTC em loopback, relógio controlado.

**Spec:** [Recuperação após perdas](../specs/2026-12-13-keep-recuperacao-perdas-leve-design.md)

## Global Constraints

- Preservar `389BBDCC`, T84, H.264, Opus, prioridade individual, dois encoders, 32.000 kbps por sala e 8.000 por cópia TURN ou de rota incerta.
- Sem commits, live, navegador, rede externa, integração Full HD experimental, mudanças no site, servidor, `/share` ou `bitrate-upload`.
- Na raiz: `P=.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60`, `C=powershell -NoProfile -ExecutionPolicy Bypass -File $P/cargo-local.ps1` (ambiente de T1). Excluir as três integrações de rede com `suite-local.ps1`.

## Review Focus

1. Perdas de 11%, 27% e depois 10% não pausam o leve; a próxima sequência começa do zero.
2. Vários relatórios no mesmo ciclo contam uma vez; uma lacuna não cria uma amostra. Perda vencida não se acumula.
3. Fila cheia por dois ciclos pausa só o afetado, com Opus ativo.
4. Esperas repetidas saturam em 5 s no leve e 30 s no principal; recuperar reinicia a espera.
5. Com outro espectador saudável, manter seu vídeo e exigir IDR para a volta do afetado. REMB baixo não o pausa novamente.

---

### Task 1: Tolerância e retomada por perfil

**Files:** `app/src/bitrate.rs` (limiar), `app/src/rtc_priority.rs` (espera, testes de evidência), `app/src/rtc.rs` (chamadas), `app/src/rtc_quality_test.rs` (pares).

**Interfaces:** `ProfileHealth::failed(&self, profile: VideoProfile) -> bool`; `Retry::failed(&mut self, now: Instant, profile: VideoProfile)`. Reusar `Evidence::consume`, `cycle`, `priority_host`, `join`, `next_marker`.

- [x] **1. Reproduzir antes de mudar a política.** Em `priority_evidence_individual_signals` exigir `assert_eq!(e.failed(), s == n && (profile == Main || estimate.is_none()))` com `n=3` para perda no leve, 2 no principal e na fila. Em `priority_light_loss_windows` testar os pontos 1–2 com `assert!(!e.failed())` até a terceira leitura válida acima de 10%. Em `priority_recovery_light_failure_priority_diagnostics` cobrir perda e fila cheia, áudio de ambos, vídeo saudável e `assert!(!retry.ready(deadline - Duration::from_millis(1)))` seguido de elegibilidade no prazo e IDR. Testar a espera inicial pelo Host antes de trocar a assinatura.
- [x] **2. Vermelho.** `C test --offline --locked -j 2 --lib priority_ -- --test-threads=1` deve demonstrar pausa na segunda perda e/ou espera maior que 1 s no leve. Corrigir a preparação se falhar por outro motivo.
- [x] **3. Implementar.** Aplicar três perdas no leve, duas no principal, sem mudar taxa ou fila. Passar `Light`/`Main` nos ramos correspondentes do Host. Adaptar a assinatura em `priority_retry` e testar `assert!(retry.ready(deadline))` e 1 ms antes nas séries `[1,2,3,5,5,1]` e `[5,10,20,30,30,5]`, reiniciando após a quinta falha. Confirmar falha do teste com a tabela antiga antes de selecionar a tabela por perfil.
- [x] **4. Verde.** Repetir `priority_`; exigir zero falhas incluindo `priority_cumulative_main_retry`, `priority_low_remb_cancels_pending_main_with_spare_capacity` e controles de orçamento.
- [x] **5. Entregar.** `C fmt --check`, `C clippy --offline --locked -j 2 --all-targets -- -D warnings`, `powershell -NoProfile -ExecutionPolicy Bypass -File $P/suite-local.ps1`, `C build --offline --locked --release -j 2`, `node $P/check-release.cjs`, `git diff --check`. Conferir saída zero e hashes da referência e da cópia separada. Revisão independente do delta; não atribuir FPS ou reconexão à bancada.

## Resultado local

70 testes de prioridade aprovados; suíte local com 832 aprovados, 25 ignorados e 3 testes de rede excluídos. Formatação, Clippy, build release e isolamento passaram. Candidato `47BDCFA534C71B93039AECCE07186186E46A756C811B1EDDCA03F59ADA240326`, referência `389BBDCC` preservada. Revisão independente aprovada com ressalva menor: restaurar o teste de demanda do encoder leve com um receptor único. A volta da imagem e a reconexão automática no Wi-Fi dependem de medição real.
