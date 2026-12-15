# Receptor A/V da bancada local

O módulo `keep-edge-av.cjs` é usado na bancada com o gerador de janela e no piloto interno de Opus. A importação não inicia mídia. O teste unitário `node --test scripts/keep-edge-av.test.mjs` usa apenas vetores em memória e APIs simuladas.

## Integração no controlador

1. Na sessão reservada do gerador, programe na origem os IDs inclusivos das três janelas. Um exemplo de `references` é `[[1,60],[61,120],[121,180]]`. A mesma programação deve chegar ao navegador antes da recepção. Preserve uma página e um receptor por coleta.
2. O instalador lê o módulo local `keep-fhd-worklet.mjs` e cria uma URL de Blob temporária na página isolada em `https://keep.test`. O Edge pode consultar um módulo de áudio por uma via que ignora a interceptação HTTP do teste. Exponha na página a função assíncrona `keepAvClock`. Ela deve encaminhar o pedido pelo pipe privado do teste para o transmissor e resolver com a resposta do mesmo receptor e rodada.
3. Em Node, carregue e instale o receptor somente quando a medição estiver habilitada.

```js
const {installEdgeAv, aggregateEdgeAv} = require('./keep-edge-av.cjs')
const installed = await installEdgeAv(page, {enabled: true, physicalOutput: false, references})
```

O retorno `false` indica que o receptor não foi instalado. Sem ativação, preserve a execução original com Opus silencioso. A bancada inicia o Edge com `--mute-audio`, mantém os elementos de vídeo mudos e usa um grafo Web Audio a 48 kHz em memória. O receptor recusa `physicalOutput: true`, `deviceId` e opções de seleção de saída. Ele exige a confirmação de `sinkId.type === 'none'` e encerra o grafo se a perder. O worklet preenche os canais de saída com zeros. A bancada mantém o volume do sistema intacto. Antes de armar o gerador, exige que a contagem de amostras avance nos dois receptores durante o aquecimento.

Na execução real autorizada, o gerador de teste emite uma portadora contínua de 375 Hz com pico 0,003 durante três minutos. A ela somam-se os 180 pulsos FSK de 72 ms com pico 0,025. O pico combinado máximo é 0,028. Apenas o gerador emite som. A execução exige o teste explícito e as três opções `KEEP_TEST_AV=1`, `KEEP_TEST_AV_TONES=1` e `KEEP_TEST_AV_PILOT=1`.

A portadora e os pulsos percorrem a captura do processo, o mixer, o Opus e a recepção WebRTC. Não se repõe a portadora após a captura. Assim, uma pausa entre dois pulsos pode reprovar a continuidade mesmo com os 180 pares A/V presentes. A bancada registra `continuityPilot: 'source'`, `expectedSourcePulses: 180` e `sourcePulseMs: 72`.

## Durante a recepção

- Ao receber a faixa de áudio do gerador, chame uma única vez `await window.keepEdgeAv.attach(pc, stream)`. O fluxo precisa conter exatamente uma faixa de áudio viva pertencente aos receptores desse `pc`. Confira o retorno booleano. Deixe o elemento de vídeo mudo para não duplicar a reprodução.
- Após cada desenho efetivo e visível, chame `window.keepEdgeAv.draw(canvas)`. No callback RTP visível, chame `window.keepEdgeAv.native(video, meta)` somente quando a imagem nativa for a exibida. Os instantes são `performance.now()` logo após o desenho e `meta.presentationTime` do navegador. Evite ler imagens de uma via oculta pela outra.
- O detector lê os centros de 60 células no alto da imagem, em 1080p ou 540p. O preâmbulo é `0xA6`, seguido do código de 15 bits com ID e CRC-6, sequência visual de 32 bits e sufixo `10101`. Os bits mais significativos vêm primeiro. ID zero indica fundo neutro. Vários quadros do mesmo flash contam uma vez. Para capturar a latência, preserve a sequência do quadro efetivamente observado.
- Use `window.keepEdgeAv.snapshot()` para contadores parciais. Antes da primeira janela e após a última, execute `await page.evaluate(() => window.keepEdgeAv.calibrate())`. Cada chamada faz até seis pedidos e guarda a rodada válida com menor tempo líquido de ida e volta. As duas páginas podem usar o mesmo número de rodada.

O pedido é `{type:'av_clock', nonce, t0Ms}`. A resposta é `{type:'av_clock', nonce, recvQpcUs, sendQpcUs}`. Use microssegundos inteiros do mesmo QPC da captura WGC, medidos na entrada e na saída do transmissor. O navegador mede o retorno local. A interseção dos intervalos válidos limita o erro de conversão. Sondas incompatíveis ou que não abrangem o período impedem a aprovação da captura. O sincronismo local ainda pode ser medido no relógio do navegador.

## Encerramento e relatório

Mantenha o grafo e o fluxo ativos até a reprodução do final da terceira janela, incluindo a latência acumulada. Colha a última calibração antes de fechar o pipe ou a conexão.

```js
const receiver = await page.evaluate(() => window.keepEdgeAv.finish())
const {audio, sync, diagnostics} = await aggregateEdgeAv({
  source, receiver, expectedPilot: 'source', packetsLost, concealedSamples
})
```

O objeto `source` contém `references`, as quatro fronteiras `boundariesQpcUs`, a programação `markers: [{id, atQpcUs}]` e as capturas WGC `captures: [{id, seq, captureQpcUs}]` de cada quadro dos flashes. O instante agendado corresponde ao início do marcador. A captura precisa corresponder ao ID e à sequência exata lida no receptor. Converta os tempos em milissegundos do gerador para microssegundos inteiros. Forneça separadamente os deltas RTP `packetsLost` e `concealedSamples` das janelas observadas. Use `null` se indisponíveis.

O controlador declara `expectedPilot` a partir da programação. A origem informa `source.continuityPilot` em seu relatório. Os dois valores precisam ser `'source'` para a série valer. Ausência, divergência ou o modo histórico `'post-capture'` deixam a série inconclusiva. Conserve `audio.continuityPilot` e `diagnostics.continuityPilot` retornados pelo agregador. A amplitude recebida sozinha não prova em que ponto a portadora entrou no fluxo.

Preserve também `clockValid`, `captureGaps` e `maxCaptureGapUs` de `source`. A medição de captura de vídeo depende do relógio válido, da contagem explícita de zero lacunas e do maior intervalo abaixo de 250.000 µs. Uma falha dessa prova deixa a captura inconclusiva e mantém a avaliação do sincronismo local separada.

Os objetos `source` e `receiver` são transitórios. Guarde apenas os agregados devolvidos. Passe as janelas, os máximos de pausa, `audio`, `sync` e `diagnostics` ao [veredito de continuidade](keep-fhd-metrics.md). `finish()` fecha o grafo do receptor e preserva a faixa e a conexão.

## Cadência das imagens

A bancada conserva em memória o instante e a sequência óptica de cada apresentação visível, inclusive nos quadros neutros. `imageWindow(receiver.images, início, fim)` usa o instante de apresentação no intervalo `(início, fim]`. O último avanço anterior fixa a referência para repetições e pausas entre janelas. Nenhuma sequência individual vai para o relatório.

- `decodedFps` conta as decodificações e `transportFps` as apresentações do transporte selecionado. `distinctFrames` e `distinctFps` contam apenas avanços visíveis da sequência do gerador. Um salto de vários números representa uma única mudança observada.
- `repeats`, `regressions` e `unreadable` separam repetições, retornos a uma sequência anterior e leituras inválidas. Uma regressão, cabeçalho ilegível, perda de callback nativo ou contagem incompatível com o transporte torna a janela incompleta.
- `presentedFps` considera o menor valor entre a taxa de apresentações e a de imagens distintas. Por exemplo, 3.600 apresentações com 1.800 repetições em um minuto correspondem a 30 imagens distintas por segundo.
- `transportMaxGapMs` mede a maior pausa entre apresentações do transporte. `distinctMaxGapMs` mede a maior pausa entre mudanças visíveis, incluindo a cauda. `maxGapMs` conserva o maior valor comprovado. Uma lacuna na observação impede concluir que a imagem congelou.

## Rede da bancada fixa

O proxy de B recebe configuração vazia e aplica o limite de 3.500 kbps, sem herdar cenários de rede do ambiente. As taxas usam a duração medida pelo proxy. `offeredKbps` inclui as ofertas descartadas. `admittedKbps` informa os bytes liberados antes da propagação. `sentKbps` usa os envios UDP confirmados pelo sistema local. Essa confirmação não atesta chegada ao receptor. `offeredWireKbps` e `sentWireKbps` adicionam 28 bytes de IPv4 e UDP por datagrama na etapa correspondente.

## Limites da evidência

- A sonda mede as amostras entregues ao worklet. O horário de saída estimado vem de `getOutputTimestamp()`. O relatório indica `outputClock` e `physicalOutputVerified: false`. A medição de som físico requer uma referência externa.
- O detector usa um limiar RMS de 0,0005 nos trechos com sinal. Fragmentos fracos na borda de um bloco precisam de continuidade com o bloco vizinho. Um zero isolado entre trechos confirmados pode ser o cruzamento natural da senoide. O zero na borda de uma pausa continua contado como silêncio. Ruído ou compensação de perdas com energia podem manter o sinal detectável.
- Se houver resíduo abaixo do limiar, cada borda pode variar em até um bloco menos uma amostra. Quando essa faixa cruza 100 ms, `uncertainAudio` sinaliza as janelas afetadas e impede a aprovação. O silêncio digital mantém a contagem exata. Uma falha comprovada em outra pausa continua reprovando a série.
- As leituras de `performance.now()` e `currentTime` precisam avançar e cobrir toda a medição. Os lotes têm cerca de 250 ms. Intervalos entre leituras de 350 ms ou mais e variações acumuladas de defasagem a partir de 100 ms impedem a aprovação de áudio e sincronismo. `clockFailure` e `maxClockSkewMs` descrevem essa cobertura. Uma pausa de pelo menos 4.800 amostras comprovada no grafo continua reprovada.
- Os intervalos com sinal precisam estar dentro dos lotes e sua duração somada deve caber em `inputFrames`. A fase mediana dos pulsos projeta as janelas da origem. O pareamento exige todos os IDs previstos e cada pulso deve ocorrer em um trecho com sinal. Em ordem de ID, os índices de amostras, os carimbos, os instantes de apresentação e as sequências ópticas devem avançar estritamente. A diferença entre som e imagem permanece sem compensação.
- Um carimbo precisa ter menos de 100 ms de distância da respectiva leitura em ambos os relógios. `stampFailure` e `maxStampSkewMs` descrevem a conversão para o relógio de apresentação. Se faltar um carimbo, o sincronismo fica inconclusivo. Os índices das amostras ainda permitem medir as lacunas no grafo quando há cobertura.
