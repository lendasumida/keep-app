# Keep — sincronia adaptativa de laboratório Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Calibrar a espera mínima durante o aquecimento, medir o resultado real sem corrigir números e explicar perdas de referências sonoras.

**Architecture:** Um módulo de bancada produz decisões por sessão e retém unidades H.264 completas por prazo limitado antes do decoder. A página faz a reprodução silenciada e une os relógios da sonda e do desenho. O aceite existente permanece independente.

**Tech Stack:** Node test, WebRTC, AudioWorklet, WebCodecs, Rust MSVC (`cfg(test)`).

**Spec:** [Sincronia adaptativa](../specs/2026-12-13-keep-fhd-sincronia-adaptativa-design.md)

## Global Constraints

- `ajustes-interface` sem commits; preservar `47BDCFA5`, `52823DB5`, T84, produto, site, servidor, `/share`, `bitrate-upload` e evidência anterior. Sem navegador, live ou rede externa nesta etapa. Sem mídia persistida, SDP, endereços, portas ou identificadores.
- Só loopback comprovado, H.264 e Opus existentes, até dois encoders, 32.000 kbps por sala e 8.000 em TURN/rota incerta. ACK após desenho, proteção 250 ms. Após 30 s, 3 × ≥60 s de 1920×1080 ≥57 FPS, sem pausa ≥250 ms; áudio contínuo e todos os pares, p95 ≤100 ms (ideal ≤50), máximo ≤200 ms e variação ≤50 ms.
- `P=.superpowers/sdd/2026-12-12-keep-recuperacao-1080p60`, `C=powershell -NoProfile -ExecutionPolicy Bypass -File $P/cargo-local.ps1`. Suíte Rust via `suite-local.ps1` excluindo três integrações de rede.

## Review Focus

1. Recusa ou parada do elemento mudo não libera áudio audível nem aprova uma medição.
2. Pulsos ausentes, repetidos ou corrompidos não são associados por proximidade.
3. API opcional ausente ou ineficaz e perda durante tentativa preservam o padrão.
4. Desvio invertido, leitura instável ou troca de geração não acrescentam espera indevida.
5. Fila cheia, lacuna, salto de IDR ou encerramento não deixam temporizadores, deltas ou ACKs antigos.

---

### Task 1: Calibração completa do receptor T7

**Files:** Criar `scripts/keep-fhd-playout.mjs` e `scripts/keep-fhd-playout.test.mjs`. Alterar `scripts/keep-fhd-{delivery,sync,worklet}.mjs`, testes `scripts/keep-fhd-{delivery,sync}.test.mjs` e `app/src/rtc_browser_test.rs` (módulo somente em Delivery). Reusar o decoder e a validação existentes.

**Interfaces:** `calibration(receiver)` devolve `sample({elapsed,offsets,audio})`, `report` e `close()`; `playout(player,fail)` devolve `push(frame,delayMs)`, `reset()` e `report`. `collector()` expõe pares válidos de aquecimento por trecho. `audio` inclui acumuladores opcionais `jitterBufferDelay` e `jitterBufferEmittedCount`.

- [x] **1. Vermelho.** Quatro falhas Node esperadas antes de instrumentar a sonda, a reprodução silenciada e o diagnóstico de ausências. O controle de rotas Rust falhou apenas em Delivery antes de incluir o módulo.
- [x] **2. Reproduzir e instrumentar.** Reprodução silenciada, ganho zero, limpeza em `finish`, latências separadas e diagnósticos sem associação por proximidade. Passaram 50 testes Node, três controles de origem e a identificação de todos os 511 IDs após Opus real.
- [x] **3. Calibrar com TDD.** Simulação sem API: mediana de +163 ms → espera programada de 133 ms; até 50 ms, atraso invertido, instabilidade ou troca de geração → 0 ms; +220 ms → 150 ms. Aos 10/21/28 s: cinco pares únicos recentes, amplitude ≤30 ms, desvio absoluto <400 ms e progresso limpo. Tentar zero com espera média positiva e áudio atrasado >50 ms, manter só com melhora absoluta ≥5 ms.
- [x] **4. Enfileirar com TDD.** Testados prazos individuais, descarte em lacuna/IDR descontínuo e recusa acima de 12 quadros, 8 MiB ou 200 ms. Na página simulada, o áudio passou de +163 para +130 ms com o alvo zero e a espera de vídeo ficou em 100 ms. As três janelas passaram com p95 ≤50 ms no caso estável. Um segundo caso elevou o atraso de áudio para 220 ms durante a prova e reprovou o sincronismo sem recalibrar. **Dados sintéticos, sem medição no Chromium.**
- [x] **5. Verificar e revisar.** `node --test "scripts/keep-*.test.mjs"`, `C fmt --check`, `C clippy --offline --locked -j 2 --all-targets -- -D warnings`, `powershell -NoProfile -ExecutionPolicy Bypass -File $P/suite-local.ps1` (incluindo 511 IDs), `C test --offline --locked -j 2 --release --lib fhd_delivery_local --no-run`, `node $P/check-release.cjs`, `git diff --check`. Todas as verificações passaram.

## Revisão e resultado offline

Antes das correções: 184 testes Node e 832 Rust locais. A revisão independente apontou três riscos reproduzidos e corrigidos. Uma troca da geração de áudio após 28 s agora invalida o ajuste e a sessão. A falha ao restaurar o alvo de áudio torna a coleta inconclusiva, inclusive no encerramento. Em `scripts/keep-fhd-channel.mjs` e `scripts/keep-fhd-decoder.mjs`, o primeiro fragmento de uma chave descontínua já invalida a fila e o desenho pendente, sem pedir outra chave.

Depois: 189 testes Node aprovados e 832 Rust aprovados no recorte local (25 ignorados, três de rede filtrados). Binário de teste `02EB7B9C9C7BFAC01A953164647DD78213F79082F1F990B1ADE8ED4DAB9C4EE9`, seis módulos conferidos. Referências `47BDCFA5` e `52823DB5` preservadas. Ver a [medição anterior](2026-12-12-keep-recuperacao-1080p60-resultados.md#adendo--reprodução-silenciada).

## Rodada única autorizada — 02EB7B9C

**Inconclusiva.** Chromium 159.0.8154.6 visível, 47,517 s totais. A revalidação `validate` recusou `pair.state` em `in-progress` quando exigia `succeeded`. Coleta interrompida antes do primeiro minuto: 0/3 janelas, sem p95 ou aceite A/V. Saída 101 do teste que exige coleta completa, sem timeout, árvore encerrada. Esse estado não demonstra que a rota tenha mudado.

| Trecho do aquecimento | Pares aceitos pelo controle | Mediana áudio − vídeo | Espera média no buffer |
|---|---:|---:|---:|
| Inicial | 5 | +135,58 ms | 38,47 ms |
| Alvo zero | 5 | +135,37 ms | 38,25 ms |
| Após restauração | 0 | indisponível | 38,13 ms |

Melhora de 0,22 ms, inferior aos 5 ms exigidos. O receptor restaurou o alvo original. O último trecho não forneceu uma sequência confiável de cinco pares (`references`), portanto a espera programada de vídeo ficou em 0 ms. O contador de pares do controle é do conjunto aceito, não do total detectado. Não comparar essas medianas de aquecimento com o p95 de 163,79 ms da prova anterior.

Na sessão: 2.419 quadros 1920×1080 remontados, decodificados e desenhados, zero lacunas ou erros; 2.109 pacotes Opus, zero perdas reportadas, 642 amostras ocultadas pelo receptor. Reprodução silenciada iniciada. Dos 42 pulsos detectados, 28 identificados com tempo válido, 7 rejeitados no piloto e 7 nos símbolos, zero por CRC. Os agregados não localizam quais rejeições ocorreram no último trecho nem explicam a causa. Próxima investigação: simular os desvios de início dos tons e separar os motivos de recusa por trecho, sem flexibilizar ID, CRC ou prova de rota.

Autorização consumida. Evidência: `.superpowers/sdd/2026-12-13-keep-fhd-sincronia-adaptativa/task-7-local.json` SHA-256 `A5CC203E8ABC89F92786F682FC813E31B6E9FD1E49A89A583E87F7E7FD3CB55B`.

## Repetição autorizada — mesmo 02EB7B9C

**Vídeo e continuidade aprovados; sincronismo reprovado.** Mesmos operador, binário e Chromium 159.0.8154.6. Solicitado primeiro plano durante toda a rodada. Em ambas as execuções `hidden=false`; o operador não coleta foco contínuo, portanto a diferença não comprova causalidade. Nesta execução a última inspeção ICE foi `validate/succeeded`. Duração total 217,261 s, saída zero, árvore encerrada.

| Janela | Duração (s) | Decodificados e desenhados | FPS em ambos | Maior pausa (ms) |
|---|---:|---:|---:|---:|
| 1 | 60,1178 | 3.607 | 59,999 | 23,5 |
| 2 | 60,1403 | 3.609 | 60,010 | 22,8 |
| 3 | 60,1359 | 3.608 | 59,997 | 22,7 |

Nas janelas: 10.824 quadros em 1920×1080 e 9.019 pacotes Opus, sem perdas ou amostras ocultadas. Todos os 180 pares A/V medidos válidos. Áudio menos vídeo: início +130,47 ms e fim +129,94 ms; p95 absoluto 131,35 ms (meta ≤100 ms), máximo 132,01 ms, diferença entre pontas 0,53 ms.

No aquecimento, mediana +129,56 ms antes e +129,25 ms com alvo zero: ganho de apenas 0,31 ms. Padrão restaurado. Novamente o último trecho não forneceu sequência válida de cinco pares (`references`), sem compensação de vídeo. Houve uma rejeição de símbolo na sessão; o agregado não permite atribuir a ela a falha do último trecho. Investigar offline a seleção de sequências válidas no aquecimento, mantendo independentes os 180 pares de prova.

Autorização da repetição consumida. Evidência: `foreground/task-7-local.json` no mesmo diretório, SHA-256 `F5C38CAD509B846C84F86926C1BEAA958B3CE4A1B05E2E377086AF63D42444A9`.
