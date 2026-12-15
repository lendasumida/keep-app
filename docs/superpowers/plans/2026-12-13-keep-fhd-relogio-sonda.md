# Keep — relógio da sonda Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Medir a divergência temporal e impedir a aprovação A/V com um relógio inconsistente.

**Architecture:** Sonda terminal sem saída, progresso por `currentFrame`. Comparar o contexto com o relógio da página em cada amostragem T7.

**Tech Stack:** Web Audio, Node test, Rust local.

**Spec:** [Relógio da sonda](../specs/2026-12-13-keep-fhd-relogio-sonda-design.md)

## Global Constraints

Somente bancada offline. Preservar `9F1B93DE` e controles. Sem commits, navegador ou gravação. Mesmos limites de qualidade, áudio mudo e sem ajuste do receptor.

## Review Focus

1. Sem saída nem entrada, o processador continua informando progresso.
2. Nenhum caminho audível; elemento mudo reproduz a mesma trilha.
3. Avanço lento apesar de carimbos recentes impede confiança nos pulsos.
4. Falha após a decisão não recalibra nem apaga o veredito independente de vídeo.
5. Ausência, suspensão e regressão não equivalem a desvio zero nem são esquecidas.

### Task 1: Sonda terminal e relógio

**Files:** `scripts/keep-fhd-{delivery,worklet,sync,playout}.mjs`, `scripts/keep-fhd-{delivery,sync}.test.mjs`, `scripts/keep-fhd-opus-check.mjs`.

**Interfaces:** `probeClock()` com `sample(ms,ctx)` e `report` agregado. `calibration.sample` recebe `clockValid`. `playback.clock` guarda apenas durações e categorias.

- [x] Testar progresso com `outputs=[]`, `numberOfOutputs===0`, contexto a 66% antes e após a decisão, `sync.status==='inconclusiva'` e `fhd.status==='aprovada'`. Cobrir falhas e limite de 250 ms. Antes do ajuste, cinco falhas Node e uma no teste Rust de Opus. Os dois cenários com todos os pares e relógio lento recebiam aprovação indevida na simulação.
- [x] Implementar sonda terminal e guarda de relógio. Validar 511 IDs após Opus também com progresso e sem saída. Uma regressão adicional detectou duração desatualizada sem leitura final. 70/70 nos dois módulos.
- [x] Conferir verde, revisão independente, Node, fmt, Clippy, `suite-local.ps1`, release de teste `--no-run`, hashes e diff.

## Evidência e interpretação

**Build corrigido `973F7AC4F47EFF961E0BE31F0AE801B8EB2A1BE9D700D3438EBB32B6D72BA99F`.** A revisão do intermediário `EEA518DC` apontou duas falhas, reproduzidas e corrigidas: a geração é retida mesmo sem relógio na primeira leitura; uma suspensão observada por pulso, progresso ou mudança de estado veta o sincronismo mesmo após retomada. 207 Node, 832 Rust locais (457 + 351 + 17 + 7), 25 ignorados, três integrações excluídas pelo recorte local. `fmt --check`, Clippy com avisos negados, `git diff --check` e release de teste `--no-run` passaram. Os quatro módulos de execução foram encontrados no binário de teste e as cópias iniciais no anterior. Conferidos os hashes da referência estável `47BDCFA5`, de `EC8F045A`, de `9F1B93DE` e das três evidências anteriores. Sem execução no Chromium neste ajuste.

Também houve 28 identificações na sessão curta `02EB7B9C` interrompida por ICE (42 pulsos e 38,08 s de entrada contra 42,17 s recebidos). Na repetição completa com esse mesmo binário foram 211 de 212. A coincidência na contagem de identificações não estabelece o instante nem a causa da divergência.

Em eventual rodada autorizada, comparar `playback.clock.wallMs` e `contextMs` entre a primeira e a última leitura. `maxSkewMs` é o maior desvio de duração absoluta entre essas leituras, não a defasagem A/V. `firstFailureMs` é relativo à primeira leitura. Verificar também a evolução do total de entrada da sonda (`audioProbe.progress.inputFrames / 48000` até o último aviso de progresso), os IDs reconhecidos e os carimbos utilizáveis. `clock.failure=null` por si só não comprova que o processador foi chamado ou que recebeu a trilha inteira.

Se faltarem amostras com relógio consistente, investigar a entrega da trilha ao worklet. Se os totais acompanharem a recepção e ainda faltarem IDs, separar as rejeições por piloto, símbolo ou CRC e as falhas de carimbo. Não inferir o erro de sincronização a partir das medianas de aquecimento. A ausência de pares continua impedindo o aceite.

## Rodada autorizada — 973F7AC4

**Aprovados na bancada local: 1080p60, continuidade do áudio recebido e sincronismo A/V.** Chromium 159.0.8154.6 visível por uma sessão de 217,713 s totais, árvore encerrada, saída zero. Modo experimental B (H.264 por DataChannel/WebCodecs e Opus por RTP), codificação por hardware, 20.000 kbps contabilizados de 32.000. ICE `succeeded`, sem interrupção. A sessão não qualifica RTP de vídeo nativo, convivência real nem adoção no `/share`.

| Janela 1920×1080 | Duração | Decodificados e desenhados | FPS de ambos | Maior intervalo de imagem |
|---|---:|---:|---:|---:|
| 1 | 60,4568 s | 3.626 | 59,977 | 27,2 ms |
| 2 | 60,1253 s | 3.607 | 59,991 | 31,2 ms |
| 3 | 60,1291 s | 3.608 | 60,004 | 31,7 ms |

Nas janelas: 10.841 quadros em 180,7112 s, 59,991 FPS em média, 9.036 pacotes Opus sem perdas nem amostras ocultadas. Na sessão toda: 12.640 quadros apresentados, sem lacunas ou descartes, 10.636 pacotes sem perdas e 1.200 amostras ocultadas fora das janelas.

**A/V:** 180/180 pares válidos, p95 absoluto 32,44 ms, máximo 34,42 ms, primeiro +27,94 ms, último +1,39 ms, diferença entre pontas 26,55 ms. O áudio permaneceu no padrão. Medianas de aquecimento +148,40 / +147,55 / +147,69 ms, cinco pares em cada trecho. Espera programada de imagem 118 ms somente nesta sessão; espera máxima na fila 133,5 ms, até nove quadros, pico de ACK 132 ms.

**Sonda:** 212/212 pulsos identificados e cronometrados, contra 28/213 no `9F1B93DE`. Entre leituras, 210.319,7 ms na página e 210.312,0 ms no contexto, desvio máximo 12,1 ms e nenhuma falha de relógio. Entrada até o último progresso: 213,16 s; contador de recepção: 212,69 s, com origens distintas. O problema anterior não se repetiu; esta rodada isolada não determina sua causa.

Autorização consumida. Evidência `.superpowers/sdd/2026-12-13-keep-fhd-relogio-sonda/task-7-local.json`, SHA-256 `C5A2CE7A3843FA4777C8B1B4E18A7F6B66E0DD7670FB3AFDE933BD400B14D9EE`. Operador `F552B8A5`, verificação offline e hash da referência `47BDCFA5` conferidos.
