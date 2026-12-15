# Keep — convivência em dois receptores Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Verificar o principal e o leve no mesmo Host com áudio e vídeo reais da bancada.

**Architecture:** Estender a sessão de teste com dois sockets de papéis fixos, mesma captura e pulsos. Usar barreira após aquecimento, janelas com margem e encerramento em ordem. Reutilizar os coletores T7 e as provas bilaterais.

**Tech Stack:** Rust/Tokio, JS, Node test, Playwright local.

**Spec:** [Desenho aprovado e decisões técnicas](../specs/2026-12-13-keep-fhd-dupla-design.md)

## Global Constraints

Somente bancada, sem commits. Uma rodada ≤5 min, local, visível e silenciada após testes e revisão. Sem gravação nem dados da rota. Dois encoders, H.264 e Opus, limites 32.000/8.000 kbps, sem alteração de negociação.

## Review Focus

1. Sinalização e provas de uma conexão nunca autorizam a outra.
2. Entrada tardia, saída antecipada e menos de 60 s comuns não qualificam.
3. Não aceitar pulsos ausentes ou sequência visual ambígua.
4. O leve exige H.264 no perfil correto e não pode ser aprovado como Full HD.
5. Falha ou ocultação encerra a rodada e impede aceite conjunto.

### Task 1: Bancada dupla local

**Files:** `app/src/rtc{,_browser_test,_fhd_delivery,_fhd_dual}.rs`, `app/src/video/{capture,pipeline}.rs`, `scripts/keep-fhd-{delivery,sync,metrics,dual}.mjs`, `scripts/keep-fhd-dual.test.mjs`, operador isolado `run-t8.cjs`.

**Interfaces:** `fhd_dual_local` ignorado por padrão, `KEEP_FHD_MODE=dual`. Dois canais de controle com `armed`, `measure`, `boundary`, `leave` e `departed`. Resultados individuais, sobreposição e confirmação de saída.

- [x] TDD Rust `fhd_dual_`: falhar com limites de interseção, ordem e papéis inválidos; implementar coordenação, segunda prova e marcadores na cena.
- [x] TDD Node `node --test scripts/keep-fhd-dual.test.mjs`: testar leitura de sequência, ausência, perfil e continuidade; integrar receptor leve e barreiras preservando a calibração individual.
- [x] Verificar operador, limites e encerramento. Node `scripts/keep-*.test.mjs`, fmt, Clippy, `suite-local.ps1`, build de teste `--no-run`, hashes e revisão independente.
- [x] Apenas se aprovado: uma sessão Chromium, conferir os dois resultados, estado final, integridade e decisão.

### Rodada única — 1E435F68

**Convivência real inconclusiva.** A autorização foi consumida. As duas janelas abriram no Chromium 159.0.8154.6. Em 8,525 s o operador encerrou a árvore, sem ocultação registrada e com zero sessões de encoder após o fim. Dois controles conectados, uma oferta e uma resposta. O principal apresentou 119 quadros por dados e a última leitura indicou 166 pacotes Opus sem perdas. A interrupção ocorreu no aquecimento, antes de solicitar a entrada do segundo receptor: nenhuma oferta para o leve, nenhuma janela simultânea e nenhum resultado A/V válido. O teste ignorado por padrão `fhd_dual_local` falhou (saída 101), conforme a regra de recusa.

Após sete provas válidas, na oitava inspeção `check`, a única rejeição foi `selection / pair.state = in-progress`. Transporte, par, candidatos e contador de trocas continuaram iguais; par ainda nomeado. Solicitações e verificações de consentimento avançaram, respostas não. É compatível com uma consulta durante uma verificação ainda pendente. Não há observação posterior que demonstre recuperação ou perda definitiva. Não houve renovação da prova. Investigar offline a transição, preservando a exigência de par confirmado antes de qualquer renovação. Nova execução requer autorização distinta.

Revisão independente e regressões: `fhd_dual_feedback_before_first_idr_does_not_evict_data` reproduziu o cancelamento por `budget` em loopback antes do IDR do segundo receptor. Na bancada, com dados ativos, o Host solicita o quadro-chave antes de conceder Main sem formato conhecido. Agora a reserva passa de 20.000 para 22.000 kbps com o leve. A regressão da sequência visual invalida a borda, falhas de página e coleta notificam o supervisor e falhas finais vetam o aceite persistido. 835 testes Rust locais passaram (26 ignorados, 3 excluídos); 213 Node do projeto e 4 do operador passaram. Formatação, Clippy, diff e compilação de teste verificados.

Executável de teste `1E435F6882005168C9B6167C7693D86D03E89EE8CF45DD602F4428414B0FB06D`; os quatro módulos foram conferidos no binário. Normal `7A39D025` sem marcadores experimentais; referência estável `47BDCFA5`, `973F7AC4` e evidência individual preservados. Evidência `.superpowers/sdd/2026-12-13-keep-fhd-dupla/task-8-local.json`, SHA-256 `F07E31C8D4850DC8C38841C229AA8D2791C3B7D975EEA8498D838F98710BD837`. Conferência offline: `node .superpowers/sdd/2026-12-13-keep-fhd-dupla/verify.cjs 1E435F6882005168C9B6167C7693D86D03E89EE8CF45DD602F4428414B0FB06D`.
