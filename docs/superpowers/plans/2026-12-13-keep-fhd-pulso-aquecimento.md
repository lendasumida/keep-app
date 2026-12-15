# Keep — pulso ausente no aquecimento Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Corrigir a calibração que descartava seis pares aproveitáveis em sete quando faltava um dos cinco últimos pulsos.

**Architecture:** No próprio trecho, aceitar uma única ausência de ID sonoro se houver cinco outros pares válidos entre os seis últimos marcadores. O marcador sem áudio também precisa de desenho e continuidade. Não misturar o alvo de áudio anterior, fixar atraso arbitrário ou usar referências da prova. Relatar motivos agregados.

**Tech Stack:** Node test, módulos JS da bancada embutidos no binário de teste Rust.

**Spec:** [Sincronia adaptativa aprovada, itens 2 e 3](../specs/2026-12-13-keep-fhd-sincronia-adaptativa-design.md)

## Global Constraints

Somente bancada, sem commits, preservar 02EB7B9C e 47BDCFA5. Sem rede externa, dados pessoais ou mídia; Chromium só com nova autorização. Manter cinco pares recentes, amplitude ≤30 ms, limiar 50 ms, residual 30 ms, teto 150 ms e todas as exigências do aceite.

## Review Focus

1. Pulso isolado ausente com seis marcadores completos.
2. Duplicata, relógio inválido, salto de ciclo ou desenho perdido.
3. Pares antigos ou do trecho anterior.
4. Desvio instável e áudio degradado.
5. Ausência durante a avaliação continua inconclusiva.

### Task 1: Recuperar cinco pares válidos no aquecimento

**Files:** `scripts/keep-fhd-{sync,delivery,playout}.mjs` e seus testes `.test.mjs`.

**Interfaces:** `warmupOffsets({markers,drawings,pulses,start,end},diagnostics)` mantém retorno numérico em vetor. `calibration.sample` repassa diagnóstico por trecho ao coletor.

- [x] Testar com relógio controlado: `assert.deepEqual(offsets(),[40,40,40,40,40])` com uma ausência, recusar ambiguidade, ciclo, falta de desenho, amostra velha ou segunda ausência. Na página, simular restauração seguida de ausência e +130 ms: `assert.equal(r.calibration.delayMs,100)`; exigir A/V inconclusivo se o mesmo ocorrer durante a prova.
- [x] Rodar `node --test scripts/keep-fhd-{sync,delivery,playout}.test.mjs` com caminhos expandidos. Cinco novos testes falharam antes da correção, 68 controles passaram.
- [x] Validar sequência do mais recente ao mais antigo até cinco pares, no máximo seis marcadores, último par ≤1.900 ms. Se faltarem pares aos 28 s, permitir até mais 1 s de aquecimento com saúde contínua. Registrar a causa do descarte sem dados brutos.
- [x] Validação offline: 73 testes focados; 194 Node e 832 Rust locais (25 ignorados, três filtrados). Fmt, Clippy, `git diff --check` e build release de teste sem execução passaram. As três fontes alteradas foram verificadas no binário `FDAE12956C86068E15D7D9400B7814707D4E31D0824F3B99B1C5189B135EFA53`. Referências `47BDCFA5` e `02EB7B9C` preservadas.

Simulação adicional com ritmo de um marcador por segundo, fase de 0 a 975 ms em passos de 25 ms e uma ausência de cada vez entre os marcadores elegíveis. Dos 249 cenários, 230 forneceram cinco pares aos 28 s e 19 aos 28,5 s. Não há como atribuir retroativamente o insucesso de `02EB7B9C` a um pulso específico. O novo relatório separa ausências, erro de sequência, duplicata, desenho, relógio, ciclo e defasagem da última referência.

## Revisão independente e correção

Uma leitura aos 29,3 s poderia usar o relógio truncado em 29 s, subestimando a idade da referência. A regressão reproduziu uma espera indevida de 100 ms. O controle agora recusa nova decisão após 29 s e restaura o alvo de áudio. Passaram 195 testes Node e 832 Rust locais. Executável corrigido `EC8F045A4FA371E62C5404255BDC4E5DAD6CB50848FC06DC3D2DB55E9A32554D`. Pendente menor: cenário específico de perda simultânea do desenho e do pulso no mesmo marcador; a validação do desenho ocorre antes da tolerância sonora.

## Rodada autorizada — EC8F045A

**Vídeo e continuidade aprovados; A/V reprovado.** Chromium 159.0.8154.6 visível, 217,125 s, árvore encerrada, saída zero. Três janelas em 1920×1080, 10.823 desenhos em 180,3849 s (60,007 / 59,997 / 59,994 FPS), maior intervalo 26,5 ms, 9.019 pacotes Opus sem perda nem ocultação. Um desenho pulado na sessão completa. 180/180 pares A/V; p95 absoluto 153,925 ms, máximo 155,26 ms, diferença entre pontas 0,46 ms. O p95 anterior era 131,35 ms. Não atribuir a diferença entre sessões a uma única causa.

Os três trechos tiveram cinco pares completos, nenhum ausente. A mediana passou de 132,12 ms para 131,05 ms durante a tentativa. Ganho de apenas 1,07 ms, alvo restaurado. Espera média no buffer de 42,00 / 41,92 / 59,54 ms. O trecho final estava saudável, mas a mediana ficou nula: falhou o critério de estabilidade (amplitude ≤30 ms e módulos <400 ms). O relatório não separa esses dois motivos. Espera programada de vídeo zero. A rodada não exerceu a recuperação de pulso ausente.

Autorização consumida. Evidência `.superpowers/sdd/2026-12-13-keep-fhd-pulso-aquecimento/task-7-local.json`, SHA-256 `F4883D8FEAC67D8297B2148A91FEDDAE6E669C25AD7F39B86471C02DB2E9941A`.

## Experimento isolado autorizado — áudio padrão

**Parcial, sem aceite.** Mesmo emissor `EC8F045A` e Chromium 159.0.8154.6. Na cópia descartável `spike-default/`, uma linha mudou para `calibration()` sem passar o receptor. O rótulo `unsupported` indica a ausência deliberada do controle nesse ensaio, não uma limitação do navegador. Operador `2E4FF838…` serviu o módulo `3876D53C…` uma vez. Original `85835F5E…` e referência estável `47BDCFA5` reconferidos.

As três medianas do aquecimento foram +135,69 / +136,05 / +136,06 ms, cinco pares em cada trecho. Espera média do áudio 38,40 / 38,31 / 38,09 ms. Compensação de vídeo 106 ms; fila até sete quadros, espera real máxima de 110,1 ms, pico de ACK 110 ms. No recorte disponível, 59/59 pares, p95 absoluto 20,62 ms, máximo 21,06 ms, diferença entre pontas 0,96 ms. O custo da compensação foi aumentar a latência da imagem. A duração e os controles diferem da sessão anterior; não atribuir causalidade definitiva.

O teste encerrou aos 139,726 s totais pela revalidação `validate / pair.state / in-progress`. O coletor calculou A/V sobre o primeiro intervalo completo, mas a qualificação exige três janelas. O relatório final não aprovou nenhuma. Na sessão: 7.980 desenhos 1920×1080, sem lacunas ou desenhos pulados; 6.748 pacotes Opus sem perdas reportadas, 502 amostras ocultadas. Saída 101, árvore encerrada. Sem nova autorização. Evidência `spike-default/task-7-local.json` SHA-256 `CC9DF259B002C9A42399D3EB20C902793F49F76B5D6EDAC0913467A6F5F77AF9`.
