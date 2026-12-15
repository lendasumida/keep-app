# Keep — diagnóstico local de 1080p60 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Distinguir o estado ICE recusado e o progresso real do áudio, mesmo numa medição T7 interrompida.

**Architecture:** Enriquecer o diagnóstico local de `trickle` e o relatório da página. A sonda Web Audio envia contadores agregados em mensagens distintas dos pulsos. Nenhum contador novo decide aprovação ou autoriza tráfego.

**Tech Stack:** JavaScript, Node test, AudioWorklet, bancada Rust MSVC.

**Spec:** [Diagnóstico local](../specs/2026-12-13-keep-fhd-diagnostico-local-design.md)

## Global Constraints

- `ajustes-interface`, sem commits, rede externa, navegador, live ou mudanças no produto e site. Preservar `47BDCFA5`, T84 e a evidência anterior.
- H.264 e Opus existentes; sem gravar mídia, SDP, identificadores, endereços, portas ou conteúdo livre. Manter prova de loopback, saída silenciada e metas de 3 × 60 s após 30 s de aquecimento.
- `P=.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60`; `C=powershell -NoProfile -ExecutionPolicy Bypass -File $P/cargo-local.ps1`. Suíte Rust somente via `suite-local.ps1` (3 integrações de rede excluídas).

## Review Focus

1. Estado ausente ou arbitrário não vaza no relatório e nunca vira sucesso.
2. A recusa durante renovação ou amostragem conserva o primeiro motivo e interrompe a prova.
3. Trabalho sem entrada, silêncio e sinal são distinguíveis sem enviar PCM.
4. Pacotes positivos com zero amostras permanecem distintos de contador indisponível e de pulsos.
5. Mensagens de progresso não criam pulsos, não quebram o teste de 511 IDs nem alteram aprovação.

---

### Task 1: Relatório interrompido do receptor de laboratório

**Files:** `scripts/keep-fhd-sync.mjs`, `scripts/keep-fhd-worklet.mjs`, `scripts/keep-fhd-delivery.mjs`; testes `scripts/keep-fhd-{sync,delivery}.test.mjs`.

**Interfaces:** `trickle().diagnostics` ganha `pairState` e `inspection`; `PulseProbe` aceita `processorOptions.progress` e emite `{type:'progress',blocks,inputFrames,signalBlocks}` cumulativos. A página agrega `audioProbe` com último progresso ou `null`, contagens de pulsos, IDs válidos e pulsos com tempo válido. `audio` continua mostrando a estatística RTP.

- [x] **1. Testar ICE.** Em `route` e `playback`, simular primeira prova, renovação e amostragem. Exigir `assert.equal(ice.diagnostics.pairState,expected)`, `assert.equal(report.transport.ice.inspection,'validate')`, `assert.equal(report.phase,'failed')` e nenhuma prova adicional em recusa. Incluir campo omitido, valor privado, estado divergente e transporte inválido.
- [x] **2. Testar áudio.** Exercitar a sonda com e sem progresso habilitado, entrada vazia, silêncio e sinal. Na página simular pacotes positivos, amostras zero ou ausentes, pulsos com e sem identificação e encerramento antes da primeira janela. Exigir `assert.equal(report.audioProbe.pulses,2)`, `assert.equal(report.audioProbe.identified,1)`, `assert.equal(report.sync.status,'inconclusiva')` e relatório sem dados crus. Manter o controle positivo das três janelas com progresso ativo.
- [x] **3. Vermelho.** `node --test scripts/keep-fhd-sync.test.mjs scripts/keep-fhd-delivery.test.mjs`: falhas apenas pelos campos e mensagens ausentes.
- [x] **4. Instrumentar.** Em `selected` registrar `unread`, `missing`, `other` ou `frozen/waiting/in-progress/failed/succeeded`, com origem `check` ou `validate`. Em `PulseProbe.process` publicar um resumo por segundo de contexto quando habilitado, contagem de quadros de entrada do primeiro canal e blocos com sinal não nulo. Em `start` consumir separadamente e em `finish` publicar apenas os totais. Não mudar o validador, o detector ou os critérios.
- [x] **5. Verde e revisão.** `node --test "scripts/keep-*.test.mjs"`, `C fmt --check`, `C clippy --offline --locked -j 2 --all-targets -- -D warnings`, `powershell -NoProfile -ExecutionPolicy Bypass -File $P/suite-local.ps1`, `C test --offline --locked -j 2 --release --lib fhd_delivery_local --no-run`, `node $P/check-release.cjs`, `git diff --check`. Exigir sucesso, conferir referência separada e isolamento e revisar o delta. Não executar o teste ignorado.

## Verificação offline

A revisão encontrou duas lacunas: uma recusa imediata perdia a primeira leitura de áudio e uma falha de `getStats()` podia conservar o último estado aprovado. Ambas foram reproduzidas e corrigidas. O relatório retém a última leitura Opus disponível; isso não preenche lacunas de medição. `audioProbe.timed` conta pulsos identificados com tempo válido.

167 testes Node e 832 testes Rust aprovados, 25 ignorados e 3 de rede excluídos. Executável de teste `52823DB52380A532FE7ABAE0E4FADBFBAF68665E846F882C391E36D83DD24C18`, módulos de diagnóstico conferidos no binário. Referência normal `47BDCFA5` preservada, sem commits.

## Medição posterior — autorização específica para 52823DB5

Uma sessão local isolada, Chromium 159.0.8154.6 visível, 218,095 s incluindo preparação e aquecimento. `task-7-local.json` SHA-256 `992223C15E5500BD1D89111E9C28158CA19F72B581CC30026851F3F34F7E0C0C`. Operação concluída, resultado conjunto **reprovado por interrupção de áudio**. H.264 por DataChannel e WebCodecs, origem nativa e saída 1920×1080, SPS `42c02a`, hardware. As três janelas de vídeo superaram 57 FPS; apresentação medida no desenho em canvas.

| Janela | Duração (s) | Decodificados / desenhados | FPS de saída e desenho | Maior intervalo (ms) |
|---|---:|---:|---:|---:|
| 1 | 60,1374 | 3.608 / 3.608 | 59,996 | 23,4 |
| 2 | 60,1421 | 3.608 / 3.608 | 59,991 | 23,8 |
| 3 | 60,1258 | 3.608 / 3.608 | 60,008 | 22,6 |

A recusa anterior `pair.state` não se repetiu. Última inspeção `validate/succeeded`, sem falha. A sessão inteira teve 12.630 remontagens, saídas e desenhos, sem lacuna de sequência no receptor. A última leitura assíncrona do Host marcou um descarte, 20.000 de 32.000 kbps reservados e zero envios incompatíveis.

O receptor registrou 10.615 pacotes Opus, zero perdas reportadas e zero `totalSamplesReceived`. A sonda executou 80.250 blocos e recebeu 10.228.736 quadros de entrada no primeiro canal, sem sinal não nulo. Nenhum pulso detectado e nenhum dos 180 flashes medidos teve referência sonora. Sincronismo inconclusivo. O problema antecede a identificação dos pulsos. A bancada liga a trilha diretamente à Web Audio, enquanto o player chama `play()` em um elemento de mídia. Testar essa diferença com saída silenciada é uma hipótese, não uma causa demonstrada.

Autorização consumida. Não há validação de RTP 4.2, `/share`, uso simultâneo ou rede externa. Não promover o modo experimental.
