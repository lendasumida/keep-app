# Keep — áudio padrão e investigação ICE Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Calibrar só a imagem e diagnosticar recusa de rota sem mudar o aceite.

**Architecture:** `calibration()` observa três trechos sem controlar o receptor. `trickle()` guarda os contadores da última prova apenas em memória e compara leituras recusadas na própria inspeção.

**Tech Stack:** módulos JS T7, Node test, build Rust de teste.

**Spec:** [Desenho aprovado](../specs/2026-12-13-keep-fhd-audio-padrao-ice-design.md)

## Global Constraints

Somente bancada, sem commits. Preservar 47BDCFA5, EC8F045A, autorização ICE de 1,5 s e aceites de qualidade. Sem endereços, portas, identificadores, mídia ou texto livre no relatório. Sem rede externa, live ou Chromium na implementação.

## Review Focus

1. Receptor com API de alvo acessível nunca é controlado.
2. Instabilidade da mediana final deixa espera zero.
3. Primeira prova e renovação em andamento não liberam dados.
4. Troca do par, campos ausentes ou contadores regressivos não sugerem continuidade.
5. Diagnóstico não persiste entre leituras nem revela dados da conexão.

### Task 1: Receptor e diagnóstico T7

**Files:** `scripts/keep-fhd-{delivery,playout,sync}.mjs` e seus três testes.

**Interfaces:** `calibration()` sem receptor; `report.target='default'`, `report.middle` no lugar de `trial`. `ice.diagnostics.pendingPair` nulo ou resumo categórico em `in-progress`.

- [x] Simular receptor com getter/setter vigiados e três minutos com atraso +136 ms. Exigir `assert.equal(accesses,0)`, `assert.equal(r.calibration.delayMs,106)` e recusa de instabilidade. Sete falhas antes da mudança; 42/42 verdes depois.
- [x] Remover tentativa/restauração e testes exclusivos da política descartada. Preservar testes de avanço, perda, espera extra, prazo, troca de geração e avaliação independente.
- [x] Testar `assert.equal(ice.proved,false)` na recusa, sem nova prova ou dado livre, comparar par e contadores em `check` e `validate`. Quatro falhas antes da implementação; uma regressão adicional cobriu o campo remoto divergente. 35/35 verdes.
- [x] Implementar comparação somente diagnóstica, sem aguardar outra leitura; validar `requestsSent`, `responsesReceived` e `consentRequestsSent`, diferenciar ausência, avanço, estabilidade e regressão.
- [x] Verificar Node `scripts/keep-*.test.mjs`, fmt, Clippy, `suite-local.ps1`, build release de teste sem execução, hashes, diff e revisão independente. Após a revisão, corrigir campos ausentes classificados como alteração. 199 testes Node, 832 Rust locais. Executável de teste `9F1B93DE27B4D237D151202763355EA474AB230B3B2FB2005633042BD62795AD`.

## Como interpretar a rodada

Comparar com a [rodada anterior e o ensaio isolado](2026-12-13-keep-fhd-pulso-aquecimento.md). A medição principal anterior teve 180/180 pares e p95 de 153,925 ms sem compensação. O ensaio temporário com áudio padrão cobriu 59/59 pares, com espera de 106 ms e p95 parcial de 20,62 ms; não é uma qualificação completa.

Para o aceite: três janelas ≥60 s, 1920×1080, ≥57 FPS decodificados, sem pausa ≥250 ms, áudio contínuo. Informar apresentação à parte. Exigir A/V completo, p95 absoluto ≤100 ms (ideal ≤50 ms), máximo ≤200 ms e diferença entre pontas ≤50 ms. Registrar também o custo em latência da imagem.

Em `pendingPair`, `same` descreve só a coincidência dos campos disponíveis, `unknown` a impossibilidade de comparar, e `advanced`/`regressed` a direção da variação. Nenhum desses rótulos comprova o estado da rota ou a causa da recusa. Sem `succeeded`, a sessão se encerra mesmo que as identidades coincidam.

## Rodada única — 9F1B93DE

**1080p60 e continuidade recebida aprovados; sincronismo inconclusivo.** Chromium 159.0.8154.6 visível, 218,089 s totais, saída zero, árvore encerrada. A rota permaneceu aprovada nas inspeções (`succeeded`); o caso `in-progress` não se repetiu. 10.875 quadros decodificados e apresentados em 181,2607 s, 60,005 / 59,984 / 60,000 FPS, maior intervalo 25,6 ms. Nas janelas: 9.064 pacotes Opus, zero perdas e zero amostras ocultadas. Na sessão inteira: 10.667 pacotes, zero perdas, 642 amostras ocultadas.

Medianas iniciais +127,45 e +127,90 ms. Referência final desatualizada, decisão expirada e espera zero. A sonda detectou 213 pulsos, mas identificou apenas 28; 50 rejeições por piloto e 135 por símbolo. Nas janelas, 181 referências esperadas, todas com imagem e nenhuma com identificação sonora. Não há p95 A/V. Os 56.625 blocos de 128 quadros correspondem a 151 s de processamento até o último progresso, 150,128 s de entrada, ante 213,32 s no contador WebRTC. As origens dos contadores diferem; esse resultado não determina quando ou por que divergiram.

Autorização consumida. Evidência `.superpowers/sdd/2026-12-13-keep-fhd-audio-padrao-ice/task-7-local.json`, SHA-256 `3BD789B39DA55E4A5F7C27B73C49CD2C4D09C467D6CEE500B47D2B9042EB773E`. [Investigação offline](2026-12-13-keep-fhd-relogio-sonda.md).
