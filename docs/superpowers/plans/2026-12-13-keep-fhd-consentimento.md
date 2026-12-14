# Keep — confirmação ICE da dupla Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Distinguir uma consulta durante a verificação de consentimento de uma falha confirmada.

**Architecture:** Serializar inspeções da dupla por receptor. Reutilizar a validação T7 antes e depois de uma única releitura.

**Tech Stack:** JS, Node test, Chromium, Rust da bancada existente.

**Spec:** [Confirmação](../specs/2026-12-13-keep-fhd-consentimento-design.md)

## Global Constraints

Uma rodada local silenciada de até cinco minutos, duas janelas, mesmo Host e fonte. Sem commits nem dados de rota. T7 individual estrito; prova original de 1,5 s.

## Review Focus

1. Nenhuma prova com estado pendente.
2. Identidade, nomeação, geração e contadores estáveis.
3. Sem aprovação se a releitura falhar ou expirar.
4. Amostra simultânea não pode renovar a prova nem competir com o desafio.
5. Não modificar o comportamento da bancada individual.

### Task 1: Releitura e tentativa única

**Files:** `scripts/keep-fhd-{sync,delivery}.mjs`, `scripts/keep-fhd-sync.test.mjs`.

**Interfaces:** `trickle(send,apply,fail,dual)`; `sample(pc,generation)` e `check(pc,challenge)` por conexão.

- [x] Reproduzir a recusa com o padrão de `F07E31C8`. Testar resposta, ausência, troca, expiração, concorrência e T7 com `node --test scripts/keep-fhd-sync.test.mjs`.
- [x] Implementar a releitura de 110 ms com limite de 220 ms e confirmar verde.
- [x] Revisão independente, suíte Node, teste release `--no-run`, hashes, controles e trava nova.
- [x] Rodar o operador uma vez, verificar a evidência offline e registrar o veredito.

### Rodada única — 6487CE28

**Aprovada a convivência local dos dois receptores no Chromium 159.0.8154.6.** Operação de 229,656 s. Duas janelas visíveis, um Host local com a mesma origem sintética, duas ofertas e respostas, entrada tardia, oito recibos de fronteira e saída confirmada do leve. A interseção garantida pelo Host foi de 60,511 / 60,133 / 60,296 s (180,940 s). O principal apresentou mais 183 quadros e recebeu 152 pacotes Opus após a saída. Pico de reserva amostrado de 22.000 kbps com orçamento de 32.000, não uma medição de tráfego na internet.

| Receptor | Decodificados / apresentados | FPS apresentados | Maior intervalo | Opus nas janelas | Pares A/V | p95 / máximo / variação |
|---|---:|---:|---:|---:|---:|---:|
| 1920×1080, dados e WebCodecs | 10.914 / 10.913 | 59,99 | 34,60 ms | 9.096 | 181/181 | 28,52 / 30,95 / 0,87 ms |
| 960×540, RTP | 5.460 / 5.459 | 29,97 | 50,00 ms | 9.109 | 182/182 | 61,48 / 62,65 / 12,74 ms |

Sem perda de pacotes Opus ou ocultação de amostras nas janelas. As fronteiras de cada receptor abrangem os três intervalos comuns, com margens diferentes. Todos os marcadores medidos tiveram áudio e imagem. O leve ficou dentro do limite de 100 ms, acima da meta ideal de 50 ms. No principal, compensação programada de 101 ms na imagem, máximo na fila de 117,8 ms, sem descartes. Desvio máximo dos relógios de 9,9 / 9,3 ms.

Oito novos testes Node, incluindo as regressões de revisão sobre geração, amostra RTP concorrente e encerramento durante inspeção. 221 testes Node do projeto e 4 do operador passaram, além de 14 testes Rust filtrados no release (um ignorado, exercitado separadamente). A rodada registrou 450 e 427 desafios ICE, sem releituras nos dois receptores. A pendência de `1E435F68` foi reproduzida em teste, não no Chromium nesta rodada. Não há base para atribuir o sucesso à releitura nem para concluir que a condição intermitente foi eliminada.

Árvore encerrada, zero sessões de encoder após o fim. Autorização consumida. Referência `47BDCFA5` e evidências `F07E31C8` e `C5A2CE7A` conferidas. Módulos de bancada no executável de testes, ausentes do normal. A versão experimental B continua restrita à bancada; a validação não cobre 1080p60 no RTP nativo, dispositivos separados, rede externa ou exibição física.

Evidência `.superpowers/sdd/2026-12-13-keep-fhd-consentimento/task-8-local.json`, SHA-256 `C7DAC3BD6D5488F02FC886EE41CA3CCB06E15ADFEABFB0C7F18F6E688CF3D5C2`. Verificar offline com `node .superpowers/sdd/2026-12-13-keep-fhd-consentimento/verify.cjs 6487CE285B6B2E261F22609608422B7C28CD2D161A5B0634F8879F6B796F567E`.
