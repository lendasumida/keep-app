# Rede simulada do espectador B

O controlador local usa `keep-edge-net.cjs` com `KEEP_TEST_NET=1`. A segue livre. O módulo conserva o vínculo STUN local, os filtros dos dois participantes e a sinalização da bancada. Nenhum parâmetro altera o Windows, o algoritmo de seleção ou as estatísticas do navegador.

## Cenários reproduzíveis

Use um ambiente limpo por cenário. Cada linha mostra o conjunto de variáveis adicionais ao comando habitual da bancada. Para comparar dois casos, mantenha a mesma carga, o mesmo trecho de vídeo e a mesma fase.

| Cenário | Variáveis adicionais |
| --- | --- |
| Referência de 3,5 Mbps com atraso de 0, 60 ou 100 ms | `KEEP_TEST_RTT_MS=0`, `60` ou `100` |
| Full HD perto de 15 Mbps | `KEEP_TEST_OPEN_KBPS=15000` |
| Mesma média temporal de 60 ms com variação de ±10 ms | `KEEP_TEST_RTT_MS=60` e `KEEP_TEST_JITTER_MS=10` |
| Reter um pacote a cada 40 por 15 ms | `KEEP_TEST_REORDER_EVERY=40` e `KEEP_TEST_REORDER_MS=15` |
| Descartar um pacote a cada 100 elegíveis | `KEEP_TEST_LOSS_EVERY=100` |
| Descartar 1% só durante a limitação de B | `KEEP_TEST_LOSS_EVERY=100` e `KEEP_TEST_IMPAIRMENT=limited` |
| Reter um pacote a cada 40 por 15 ms só durante a limitação de B | `KEEP_TEST_REORDER_EVERY=40` e `KEEP_TEST_IMPAIRMENT=limited` |
| Disputar 2 Mbps por 150 ms a cada segundo em 3,5 Mbps | `KEEP_TEST_UPLOAD_KBPS=2000` |
| Disputar 3 Mbps por 250 ms a cada 2 s em Full HD | `KEEP_TEST_OPEN_KBPS=15000`, `KEEP_TEST_UPLOAD_KBPS=3000`, `KEEP_TEST_UPLOAD_MS=250` e `KEEP_TEST_UPLOAD_PERIOD_MS=2000` |

`limit(true)` seleciona o teto da fase limitada. `limit(false)` seleciona o da fase inicial ou liberada, por padrão sem limite. Para estudar o limiar do Full HD, use o teto da fase liberada. A fase limitada do controlador espera o perfil leve. O simulador não determina qual perfil será exibido.

## Parâmetros

Os valores numéricos são inteiros decimais. Uma configuração inválida interrompe a preparação antes de abrir sockets. Os nomes na tabela têm o prefixo `KEEP_TEST_`.

| Sufixo | Padrão | Intervalo e efeito |
| --- | --- | --- |
| `KBPS` | 3500 | 1 a 50000 kbps na fase limitada |
| `OPEN_KBPS` | 0 | 0 libera a banda. De 1 a 50000 kbps mantém um teto nas outras fases |
| `RTT_MS` | 0 | 0 a 500 ms, metade em cada sentido |
| `JITTER_MS` | 0 | 0 até metade de `RTT_MS`, amplitude da variação na ida |
| `REORDER_EVERY` | 0 | 0 desliga. De 2 a 1000000 define o intervalo de retenção |
| `REORDER_MS` | 15 | 1 a 500 ms adicionais, somente com retenção ativa |
| `LOSS_EVERY` | 0 | 0 desliga. De 2 a 1000000 define o intervalo de descarte |
| `IMPAIRMENT` | ausente | `limited` restringe a perda e a retenção à fase limitada. Exige pelo menos um desses efeitos ativo e uma fase com `limit(true)` |
| `UPLOAD_KBPS` | 0 | 0 desliga. A taxa máxima é o menor teto positivo configurado |
| `UPLOAD_MS` | 150 | De 1 ms até menos de um período, somente com concorrência ativa |
| `UPLOAD_PERIOD_MS` | 1000 | De 2 a 60000 ms, somente com concorrência ativa |

O limite usa o tamanho dos datagramas UDP. Mantêm-se os 12.000 bytes de crédito máximo, os 24.000 bytes de fila e a drenagem a cada 2 ms. Na chegada de um pacote, a fila consome o crédito já disponível antes de decidir se há espaço. Mesmo após uma pausa longa, a reposição acumula no máximo uma rajada de 12.000 bytes. Com teto ativo, datagramas maiores que esse crédito recebem descarte específico para que os seguintes possam avançar.

O upload concorrente desconta o tempo coberto pelas rajadas do crédito da fase com teto. A primeira rajada começa na entrada da fase, continua através de chamadas repetidas com o mesmo valor e termina na troca de fase. A simulação não emite pacotes extras.

O atraso de ida segue uma onda triangular de 1 s, de `-JITTER_MS` até `+JITTER_MS` e de volta. A média temporal do desvio é zero em cada período completo. A média ponderada pelos pacotes pode diferir conforme o ritmo da transmissão. A fila, a retenção e a precisão dos temporizadores também influem no RTT observado. A resposta do STUN local continua com 650 ms.

A propagação usa uma fila de prazos absolutos no relógio monotônico. Empates conservam a ordem de entrada. Existe um só temporizador de propagação para os dois sentidos e para o STUN, independente da drenagem de banda. Ao despertar, ele verifica o relógio novamente e libera apenas os prazos vencidos. A retenção intencional só desloca o prazo do pacote escolhido.

Perda e retenção atingem apenas a ida para B. Os elegíveis são os datagramas com cabeçalho RTP reconhecido e os registros de aplicação DTLS. O descarte conta o enésimo elegível oferecido antes da fila. A retenção usa outro contador e considera o enésimo elegível que saiu da fila ou passou sem limite. Por padrão, ambos começam no primeiro pacote elegível do ensaio e atravessam mudanças de fase. A ordem é determinística para a mesma sequência de entradas e os mesmos instantes.

Com `KEEP_TEST_IMPAIRMENT=limited`, os dois contadores só avançam em `limitedJoin` ou `light`. Ao executar `limit(false)`, cessam novos descartes forçados e retenções, mesmo com `OPEN_KBPS` positivo. Um pacote já retido conserva seu prazo e pode chegar depois da liberação. O atraso de propagação, a variação de atraso, o upload concorrente e os descartes por fila continuam seguindo suas próprias regras.

Para medir o retorno após remover os 3,5 Mbps e a perda, combine `KEEP_TEST_NET=1`, `KEEP_TEST_COLD=1`, `KEEP_ROUTE_ONLY=1`, `KEEP_SAMPLE_MS=60000`, `KEEP_TEST_RTT_MS=60`, `KEEP_TEST_LOSS_EVERY=100` e `KEEP_TEST_IMPAIRMENT=limited`. Omita `OPEN_KBPS`. Para testar a reordenação separadamente, troque `KEEP_TEST_LOSS_EVERY=100` por `KEEP_TEST_REORDER_EVERY=40`. Preserve as execuções com perda ou retenção persistente como cenários distintos.

## Leitura do relatório

`snapshot()` conserva os campos anteriores. `kbps` é o teto ativo ou `null`. `bytes` conta os bytes encaminhados para a etapa de propagação. `offeredBytes` inclui os descartes e `wireBytes` soma 28 bytes de IPv4 e UDP por datagrama oferecido. `dropped` é a soma de `losses`. O tráfego concorrente fica fora dessas medições.

`snapshot().simulation` está presente também no cenário padrão. Ele contém os parâmetros em `config`, os totais desde o início do ensaio e os bytes pendentes no instante da leitura.

- `offered`, `forcedLosses`, `queueLosses` e `oversizeLosses` separam oferta, perda solicitada, estouro de fila e tamanho acima do crédito máximo. `droppedBytes` soma os bytes das três formas de perda.
- `held` conta retenções intencionais. `reordered` conta cada datagrama despachado depois de algum mais novo, inclusive nas ultrapassagens por tráfego de controle. A ordem é verificada em todos os cenários no instante da chamada ao socket. A ordem das confirmações assíncronas pode ser diferente.
- `sent`, `sentPackets`, `sentBytes` e `sentWireBytes` medem envios confirmados pelo socket local após a propagação. O último soma 28 bytes por envio. A confirmação local não prova recepção no navegador. `pendingBytes` inclui propagação e espera pela confirmação.
- `propagationMs / sentPackets` mede a espera média da saída da fila até o despacho na ida, incluindo a retenção e os atrasos do temporizador. `jitterSumMs / jitterCount` dá o desvio médio programado por pacote. Calcule as médias apenas com denominadores positivos.
- `elapsedMs`, `limitedMs` e `cappedMs` medem tempo total, tempo na fase limitada e tempo sob qualquer teto. `cappedPackets` conta os datagramas encaminhados à propagação sob um teto.
- `uploadBytes` mede os bytes reservados, inclusive com fila vazia. `uploadOffers` conta admissões durante uma rajada. `uploadBusyBytes` mede a redução de crédito durante a espera de pacotes já enfileirados.
- `failedBytes` registra envios que falharam. `cancelledBytes` soma os bytes sem confirmação ao fechar, incluindo `cancelledQueuedBytes` daqueles que aguardavam admissão ou drenagem. A seção `returnPath` registra envios, falhas, cancelamentos e pendências no sentido de volta. A resposta STUN local fica fora dessas somas.

As categorias são `video` para RTP PT 102, `audio` para PT 111, `data` para aplicação DTLS e `other` para o restante. O tráfego DTLS pode incluir controle e vídeo. Os contadores usam só cabeçalhos externos e tamanhos. Os relatórios não requerem endereços, portas, SDP nem conteúdo de mídia.

Para conferir a conservação dos bytes de ida, verifique as duas igualdades em uma única leitura. Os nomes adicionais são campos de `simulation`.

```text
offeredBytes = queued + droppedBytes + sentBytes + pendingBytes + failedBytes + cancelledBytes
bytes = sentBytes + pendingBytes + failedBytes + cancelledBytes - cancelledQueuedBytes
```

Uma falha na abertura interrompe a criação com `test-net-bind-failure`. Se um socket sinalizar erro ou se um envio falhar, o simulador fecha todos os sockets e a próxima leitura lança `test-net-udp-failure`. O objeto `error.snapshot` preserva os agregados, incluindo `socketErrors` e `sendErrors`. A mensagem original do sistema é descartada. A medição afetada deve ser invalidada.

## Exposição em uma janela

Colete `before = network.snapshot()` e `after = network.snapshot()` nas duas fronteiras da mesma janela. Use `network.window(before, after)` para obter as diferenças dos contadores cumulativos, a configuração, `complete` e `missing`. A função também está disponível na exportação do módulo. As pendências são valores instantâneos e permanecem nas leituras originais. A taxa de saída em kbps é `8 * sentBytes / elapsedMs`.

A ausência de exposição torna o cenário inconclusivo. A lista `missing` distingue leituras ausentes, incompatíveis ou invertidas (`snapshots`), falta de saída (`traffic`), teto sem tráfego encaminhado (`bandwidth`), jitter sem desvios confirmados em ambos os sentidos da média (`jitter`), ausência de perda solicitada (`loss`) ou de inversão efetiva (`reorder`), reserva sem tráfego concorrente durante a fase com teto (`upload`) e falha ou cancelamento (`transport`). Uma janela livre sem teto não ativa o upload concorrente. O valor `complete` descreve somente a exposição do simulador. A cadência, a continuidade e a sincronização dependem de medições próprias.

Quando `config.impairment` é `limited`, a janela limitada precisa comprovar o efeito solicitado. Para perda, o relatório exige ao menos um descarte forçado. Para reordenação, exige retenção e inversão efetiva. Na janela liberada, as quatro categorias de `forcedLosses` e de `held` precisam estar presentes e zeradas. A contagem de `reordered` preserva entregas tardias de pacotes retidos anteriormente. O relatório confere o escopo de cada janela com o manifesto da execução.

## Isolar o dispositivo de B

Use o teste local `edge_adaptive_two_viewers` com `KEEP_TEST_NET=1`, `KEEP_TEST_COLD=1`, `KEEP_ROUTE_ONLY=1`, `KEEP_TEST_KBPS=40000` e `KEEP_SAMPLE_MS=60000`. Preserve o receptor A e o gerador de H.264. Omita os controles de perda, variação, ordenação, upload e teto após a liberação. Para a comparação sem propagação adicional, use `KEEP_TEST_RTT_MS=0`. Escolha uma única condição por execução em `KEEP_TEST_DEVICE`.

| Valor | Efeito temporário em B | Prova exigida |
| --- | --- | --- |
| `light` | Seleciona a preferência de economia do player | Resposta com a preferência correta e sem autorização de Full HD |
| `no-codecs` | Retira a API de decodificação WebCodecs antes de iniciar o player | Ausência da API e recusa do caminho de dados |
| `slow-decoder` | Atrasa a entrega dos quadros já decodificados por até 350 ms | Ao menos um quadro liberado ou descartado após quatro períodos de 60 Hz |

No último caso, o player pode fechar o decodificador antes de completar os 350 ms. O teste mede a tolerância ao atraso da saída. Não reproduz a carga de uma CPU ou GPU lenta. Ao liberar a condição, B volta à preferência Auto e ao decodificador original. A retomada exige uma janela anterior comprovada, entrega de 540p, janela de rede válida e confirmação da restauração. A ausência de evidência torna o resultado inconclusivo. Violações de prazo observadas continuam sendo falhas.

## Verificar avanço da imagem

Na bancada Edge, o transmissor correlaciona o primeiro marcador RTP de cada geração com o tempo de captura correspondente. O receptor usa o relógio de 90 kHz e a diferença modular de 32 bits para comparar a imagem nativa com o último desenho em Full HD. O teste não usa o número de quadros como relógio de captura. O marcador inicial e as capturas não passam pelo protocolo público.

- `staleNative` conta imagens exibidas com tempo de captura igual ou anterior ao último desenho. Elas não encerram a pausa.
- `unverifiedNative` registra uma comparação impossível. Sem a referência da geração ou sem o tempo RTP do navegador a janela fica inconclusiva.
- `nativeMissed` identifica callbacks de apresentação perdidos. Se o salto atravessar a volta do canvas ao vídeo, o relatório conserva a parte comprovada do intervalo. Só os quadros vistos depois de retirar o canvas podem comprovar a volta.

A transição visível começa no último quadro novo. O cronômetro de retorno ao perfil leve pode começar depois, quando o player detecta a falha. Por isso o maior intervalo de imagem pode exceder `returnMs`. Os testes de sincronismo com som e captura têm fonte e critérios próprios, descritos em [keep-edge-av.md](keep-edge-av.md).

## Verificação sem rede

Na raiz do projeto, `node --test scripts/keep-edge-net.test.mjs` executa testes com relógio, interfaces e sockets simulados. Para restringir o processo também pelo Node com suporte a permissões, use `node --permission --allow-fs-read=. --test --test-isolation=none scripts/keep-edge-net.test.mjs`. Os testes não medem desempenho de transmissão real.


O simulador solicita 512 KiB para receber datagramas em cada um dos dois sockets de trânsito.
O tamanho efetivo é registrado em `simulation.receiveSocketBytes`. Uma rajada pode esgotar os
64 KiB padrão do Windows antes que o simulador consiga contar as ofertas. A mudança é
local a esses sockets e não altera a fila de 24.000 bytes do enlace simulado. Os contadores
medem os datagramas entregues ao processo e não descartes internos do sistema operacional.
