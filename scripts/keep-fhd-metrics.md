# Medições de continuidade e sincronismo

A bancada calcula um resultado por combinação de versões, cenário, receptor e perfil. Para a aceitação, use `verdict`. O `status` dos diagnósticos antigos continua disponível. Uma violação comprovada reprova a combinação. Dados indispensáveis ausentes tornam a avaliação inconclusiva.

## Agregação no Node

```js
const {continuityVerdict, audioPlayout, trialSummary} = await import('./keep-fhd-metrics.mjs')
const {sourceReferences, syncResult} = await import('./keep-fhd-sync.mjs')

const result = continuityVerdict({
  version, scenario, role, released, profile, windows, maxGapMs, incomplete,
  transportMaxGapMs, distinctMaxGapMs,
  reservedKbps, relayKbps, vpsKbps, audio, sync, diagnostics,
  flashFrames, recovery
})
```

- `version` identifica os dois commits testados. Mantenha o hash do binário, os parâmetros de rede e o receptor junto do resultado.
- `role` identifica o receptor pela letra `A` ou `B`. Informe `released: true` quando a medição inclui a retirada do limite de B, inclusive no cenário `start` após `limitedJoin`. Os cenários `auto` e `release` já indicam liberação. Nessas situações, a ausência de `recovery` torna o resultado inconclusivo, exceto para o receptor A.
- `profile` vale `main` ou `light`. Forneça três `windows` com `durationMs`, `decodedFps`, `presentedFps`, `maxGapMs` e `incomplete`. Cada janela deve durar pelo menos 60 s. As duas taxas, sem arredondar, precisam atingir 57 fps no principal ou 28,5 fps no leve.
- `maxGapMs` no nível superior inclui transições, tentativas frustradas e a espera até o fim da observação. O limite é estrito de 250 ms. Use `incomplete: true` quando houver dúvida sobre a cobertura.
- `reservedKbps`, `relayKbps` e `vpsKbps` são os picos simultâneos de reserva de vídeo da sala P2P, da maior cópia por TURN ou rota incerta e da publicação única na VPS. Inclua sobreposição, escrita em voo e drenagem. Os tetos são 50.000, 8.000 e 15.000 kbps. Use zero somente para uma via comprovadamente inativa.
- Inclua `flashFrames` para a entrada limitada de B. Qualquer apresentação em Full HD reprova. Na liberação de banda, inclua `recovery: {resumeMs, sustainedMs, complete}`. Conte até o primeiro desenho de um trecho de 60 s contínuos. O trecho deve começar em até 30 s. Use `resumeMs: null` para ausência de retorno e `complete: false` para observação insuficiente. Omita a propriedade inteira quando o requisito não se aplicar.
- `audio` e `sync` recebem os resultados abaixo. Omita medições indisponíveis. Opus silencioso e contadores de pacotes sozinhos deixam a aceitação de áudio e sincronismo inconclusiva.
- Ao avaliar uma série da [bancada Edge](keep-edge-av.md), preserve também `diagnostics`. O veredito reconfere a saída silenciosa, o piloto de origem, a cobertura dos relógios e a validade da captura. Uma falha impede a aprovação da medição correspondente.
- Nas janelas Edge, mantenha `transportFps`, `distinctFrames`, `distinctFps`, `repeats`, `regressions` e `unreadable`. A apresentação efetiva exige avanço da sequência óptica. Preserve `transportMaxGapMs` e `distinctMaxGapMs` por janela e na série toda para detectar repetição da mesma imagem durante uma pausa.

O resultado contém `version`, `scenario`, `profile`, `verdict` e `requirements`. Cada requisito recebe `aprovado`, `reprovado` ou `inconclusivo`. Os campos são `cadence`, `continuity`, `budget`, `audio`, `sync`, `capture` e, quando aplicáveis, `flash` e `recovery`.

Use `trialSummary(values)` com uma duração por tentativa e `null` por falha. Guarde as tentativas individuais. A função retorna `count` de sucessos, `failed`, `median`, `p95` por posto superior e `max`. Em dez sucessos o p95 é o maior valor.

## Referências da origem

Antes de transmitir, a origem fixa os IDs de cada janela. Por exemplo, `sourceReferences(31, [60, 60, 60])` produz `[[31,90],[91,150],[151,210]]`. Os limites são inclusivos, consecutivos e ficam entre 1 e 511. A soma precisa chegar a 180. Não recalcule os limites a partir das mensagens recebidas.

A página da bancada local aceita o campo `references` na mensagem de sinalização `offer`, fora de `hello` e `ready`. Um emissor sem esse campo ainda permite contar os pares observados. A faixa única do T9 permanece válida para o diagnóstico histórico. A aceitação exige as três faixas e as quatro fronteiras reais.

```js
const sync = syncResult({
  references, boundaries, start: boundaries[0], end: boundaries[3],
  markers, drawings, pulses, invalid, captureClock, captureGaps
})
```

- `boundaries` contém quatro instantes em milissegundos no relógio local de apresentação. Marque `invalid` se o relógio falhou ou a coleta foi interrompida.
- Cada marcador contém `{id, ptsUs, at, captureMs}`. `at` é a hora local do aviso. `drawings` associa o PTS exato ao instante de desenho em um `Map`. Marque como `null` o PTS desenhado duas vezes. Cada pulso contém `{id, ms}` na mesma base do desenho, medido na saída de áudio.
- `captureMs` exige mapeamento demonstrado para o mesmo relógio (`captureClock: 'shared'`) ou uma captura externa comum (`'external'`). Deixe ambos ausentes se houver apenas o horário do aviso ou do ACK. Informe em `captureGaps` quantas lacunas de pelo menos 250 ms foram medidas na origem. Somente zero explícito permite aprovar a medição de captura.
- A bancada local verifica IDs estranhos em todo o intervalo, do início inclusivo até o fim exclusivo. O ID planejado determina a janela, inclusive quando um desenho tardio atravessa o limite entre duas delas. O corte de 400 ms em relação ao aviso vale apenas no diagnóstico histórico T9.
- Para cada ID, o desvio é o som menos a imagem. O relatório apresenta p95 e máximo absolutos, desvios assinados nas pontas, deriva e amplitude, também por janela. A aceitação usa p95 ≤100 ms, máximo ≤200 ms e até 50 ms para a deriva e a amplitude. Faltas ou ambiguidades deixam o sincronismo inconclusivo. `capture` mede de captura a desenho e exige todos os IDs, sem impor um teto de latência adicional.

## Reprodução de áudio

```js
const audio = audioPlayout({
  sampleRate, boundaries: frameBoundaries, spans, weak, complete,
  continuityPilot, packetsLost, concealedSamples
})
```

O gerador emite o piloto de continuidade de 375 Hz durante os três minutos, junto aos 180 pulsos FSK. A captura de processo, a mistura e a codificação recebem esse sinal desde a origem. Informe `continuityPilot: 'source'` somente quando a programação e o relatório do gerador confirmarem esse percurso. O modo histórico `'post-capture'` não comprova continuidade durante a captura. Relatórios sem origem comprovada não podem aprovar o áudio.

Use índices de amostras por canal no grafo de reprodução. `frameBoundaries` contém as quatro fronteiras das mesmas janelas. `spans` contém intervalos reproduzidos `[início, fim)` ordenados, sem sobreposição. O relógio deve avançar inclusive nas interrupções. Se faltar observação, use `complete: false`. Na bancada Edge, o receptor mede a entrada do worklet em memória e mantém a saída silenciosa. Esse silêncio intencional não entra na contagem de perdas.

O cálculo conta lacunas no início, no fim e entre intervalos. Uma interrupção atravessando duas janelas conta uma vez. A 48 kHz, 4.800 amostras consecutivas ausentes já reprovam. Informe a perda de pacotes e as amostras ocultadas por PLC separadamente. A bancada mantém essas contagens fora do cálculo de lacunas reproduzidas.

Em `weak`, o worklet fornece os intervalos com resíduo abaixo do limiar RMS, cada um no formato `[início, fim, tamanhoDoBloco]` em amostras. A incerteza de cada borda pode chegar a um bloco menos uma amostra. Se a pausa puder atravessar o limite de 100 ms, `uncertainAudio` marca a série e as janelas afetadas. A contagem nominal permanece disponível. Silêncio digital exato e outras interrupções inequívocas mantêm seu veredito.

Preserve `sampleRate`, as durações e as contagens de cada janela no resultado de `audioPlayout`. O veredito confere se amostras reproduzidas e ausentes somam a duração observada e se o maior intervalo sem sinal corresponde ao valor em milissegundos. Também verifica os indicadores de pareamento e os desvios globais e por janela em `sync`.

Conserve somente os agregados de mídia no relatório. A validação real requer uma janela e áudio de teste isolados, o mixer e o codificador do app e a observação da reprodução. Os testes Node usam dados sintéticos.
