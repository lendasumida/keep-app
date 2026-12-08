# Captura de monitor automática — plano

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans.

**Goal:** o Keep escolhe sozinho o método de captura do monitor.

**Architecture:** `MonitorCapture` ganha `Auto`; `video/capture.rs` decide e abre; a UI muda de tela.

**Tech Stack:** Rust 2024, `windows` 0.62 (feature `Foundation_Metadata`), egui.

**Spec:** `docs/superpowers/specs/2026-12-08-captura-automatica-design.md`

## Global Constraints

- Textos em português: `Automático`, `Padrão`, `Compatibilidade`.
- Sem dependências novas.

## Review Focus

- Config antiga com `standard` vira `Auto`; com `compatibility` continua; a escolha nova não é sobrescrita pela antiga.
- Automático em Windows 10 sem saída DXGI (notebook com duas placas) transmite pelo Padrão.
- Reset do driver numa live em Compatibilidade não troca para o Padrão.
- Janelas nunca usam DXGI.

### Task 1: preferência (`app/src/config.rs`)

- [x] Testes: padrão é `Auto`; migração dos três casos do Review Focus
- [x] `MonitorCapture::{Auto, Standard, Compatibility}`; gravar em `capture_method`; `legacy_capture: Option<MonitorCapture>` lê `monitor_capture` e é consumido em `sanitize`

### Task 2: escolha do método (`app/src/video/capture.rs`, `pipeline.rs`, `desktop.rs`)

- [x] Testes de `desktop_plan`, `open_with_fallback` e `rebuild_method`
- [x] `automatic_method() -> MonitorCapture`, `desktop_plan(method, source, border_can_be_disabled)`, `rebuild_method(configured, was_desktop)`
- [x] Mensagens de erro apontam para as Configurações

### Task 3: tela (`app/src/ui/stream.rs`, `settings.rs`, `tests.rs`, `README.md`)

- [x] Testes: sem opções na tela principal; três opções nas Configurações; travadas no ar
- [x] Mover a escolha para uma seção `TELA` nas Configurações
- [x] `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, conferência visual
