# Keep · Continuidade de vídeo por espectador

Relatório de validação iniciado em 15 de dezembro de 2026. A representa o receptor sem restrição. Só o tráfego local de B passa pelo simulador. Os dois assistem ao mesmo conteúdo. Os ensaios usam o mesmo processo transmissor, duas instâncias de receptor e uma única conexão WebRTC por espectador. As medidas vêm da bancada local. Não houve transmissão de teste na sala pública.

## Resultado para teste em 15 de dezembro

**Player publicado e aplicativo Windows disponível localmente.** O [PR 23](https://github.com/lendasumida/keep-worker/pull/23) entrou na `main` como `140e17d`. O executável de teste em `dist/keep-continuidade/Keep.exe` foi gerado a partir de `eee87bd`. Há um guia de uso e um arquivo SHA-256 na mesma pasta. O Keep anterior foi preservado.

Em conexão direta, com dois espectadores simultâneos e a rede de apenas um deles limitada a 3,5 Mbps, o primeiro manteve 1080p próximo de 60 fps e o segundo recebeu 540p próximo de 30 fps. Nos dois retornos completos mais recentes, o segundo voltou a 1080p em 11,47 s e 16,63 s e manteve esse perfil por um minuto. Não há garantia de 1080p para todo navegador ou rede. Uma tentativa caiu nos dois receptores quando o gerador de vídeo teve uma pausa.

**Limites do teste.** A queda brusca de banda ainda pode causar uma pausa de 0,28 s. A variação do sincronismo de áudio e vídeo superou o objetivo de 50 ms. A medição do atraso total foi inconclusiva. A simulação do congelamento no WebKit falhou uma vez em bancada local depois de o vídeo real já ter avançado. As três verificações finais do GitHub passaram. A matriz de qualificação prolongada ficou para uma segunda etapa, conforme o recorte solicitado.

- [Validação de rede desta versão](#validação-dos-dois-receptores-com-o-player-979047b)
- [Teste com janela e áudio reservados](#áudio-e-vídeo-do-gerador-reservado)
- [Índice das 228 execuções](#índice-dos-ensaios)
- [Publicação, verificação e reversão](#publicação-verificação-e-reversão)

## Por que a qualidade podia ficar em 540p

1. Na negociação observada com Edge, o H.264 nativo aceitou nível 3.1 e comportava 960 × 540 a 30 fps. Nessa combinação o perfil de 1920 × 1080 a 60 fps precisa do caminho alternativo de vídeo, com WebCodecs no receptor. O áudio Opus continua por RTP. Se o par é compatível com o perfil principal nativo, o app mantém esse caminho nativo.
2. Mesmo com banda livre, a prova de conexão direta podia falhar. Os dois lados nem sempre observavam o mesmo formato de endereço, em especial com mDNS e descoberta antecipada do endereço traduzido. O [relatório anterior](2026-12-14-keep-rota-adaptativa-resultados.md) descreve as correções de identificação do par.
3. Com 3,5 Mbps e 60 ms adicionais de ida e volta, observamos outro defeito ao liberar a conexão. O app enviava as verificações de rota, mas a fila de mensagens binárias sem ordem podia atrasar o texto de controle. A prova vencida derrubava um Full HD que já tinha começado a desenhar. Uma escrita interrompida antes de entrar na fila também podia deixar 16.384 bytes indevidamente contabilizados. Os testes de regressão reproduziram os dois defeitos na dependência original.
4. A confirmação agora tem prioridade entre mensagens. O emissor reserva espaço antes de numerar e contabilizar a mensagem. O limite de validade continua estritamente inferior a 1.500 ms. Um novo par, uma rota incerta, uma revogação ou uma resposta antiga não autorizam uma cópia de dados.

## Como ler os ensaios

- Cada perfil é avaliado pela cadência e pelos intervalos entre imagens visíveis. As trocas contam. Uma pausa de 250 ms reprova a continuidade mesmo quando o minuto tem média de 60 fps.
- Em entrada já limitada, qualquer quadro Full HD visível é uma subida indevida. Após liberar a rede, o retorno começa no primeiro desenho de 60 s contínuos em Full HD. Esse desenho precisa ocorrer em até 30 s. O período de coleta anterior à estabilização também conta para a continuidade.
- Para aprovar cadência são necessárias três janelas de pelo menos 60 s nas mesmas condições, com 57 fps no principal e 28,5 fps no leve. No leve, conferimos a decodificação e a apresentação. O teto de upload da sala é 50 Mbps. O pico observado na bancada é amostrado e complementa os testes de reserva concorrente.
- Pilotos curtos servem para decidir o próximo teste. A mediana, o p95 por posto superior e o pior caso usam os sucessos válidos. Falhas de retorno e dados ausentes têm contagem própria. Com dez sucessos o p95 corresponde ao maior valor.
- A bancada de vídeo pode concluir o processo em modo de referência mesmo se um requisito falhar. Opus silencioso só comprova o trânsito dos pacotes. A validação de captura, sincronismo e áudio usa medições específicas.

## Reprodução e isolamento

Na base do app `7d21fa0`, as execuções `v0-start` e `v0-ed` exibiram três quadros principais na entrada limitada e não completaram a retomada. A execução livre `v0-open` concluiu 60,057 s com A a 59,99 e B a 59,96 fps. Depois da correção da fila, `v0-gated` iniciou o trecho contínuo em 6,942 s e sustentou A a 59,99 e B a 59,95 fps durante 60,162 s. A entrada ainda mostrou três quadros Full HD e houve um intervalo de 338 ms sob restrição. Por isso a correção do transporte, isoladamente, não aprovou a experiência.

Na referência com medição de tela, cada linha abaixo corresponde a uma entrada inicial em 3,5 Mbps, antes da proteção da troca.

| Ensaio | RTT adicional | B decodificou | B apresentou | Maior intervalo em B | Quadros Full HD indevidos |
| --- | ---: | ---: | ---: | ---: | ---: |
| `v1-v4-0-1` | 0 ms | 28,6 fps | 28,6 fps | 588 ms | 1 |
| `v1-v4-60-1` | 60 ms | 29,0 fps | 28,9 fps | 458 ms | 3 |
| `v1-v4-100-1` | 100 ms | 28,8 fps | 28,8 fps | 988 ms | 0 |

## Seleção, volta do vídeo e minimização

O app considera separadamente o perfil compatível, a rota, os sinais recentes de recepção e o saldo de upload. A entrega saudável de um vídeo de 2 Mbps só comprova que a conexão transportou esses 2 Mbps. O relógio de ida e volta isolado também não informa a capacidade do canal de vídeo.

Quando as duas pontas negociam a extensão, a medição adicional usa a mesma conexão direta e divide o saldo com a sondagem do RTP. Os patamares de 100 ms exploram a capacidade sem confirmar o resultado. A confirmação compara os bytes úteis de vídeo leve e de sonda recebidos em duas janelas de um segundo. O alvo inicial acrescenta 25% à demanda principal e admite 5% de variação por janela. A reserva da sala continua considerando o teto necessário para o codificador. Uma medição inconclusiva tem tratamento distinto de um déficit comprovado.

Durante a preparação, o perfil leve continua disponível. O receptor só muda a imagem depois de receber uma sequência utilizável do principal. Os dados residuais ainda pesam na conta até drenar. Se a página fica oculta, a pausa negociada não cria uma falha de congestionamento. A volta precisa de prova recente e respeita falhas anteriores. Esse tratamento não elimina a economia de dados, os bloqueios de compatibilidade ou a exigência de rota direta.

## Vale a pena adicionar atraso?

Nos cinco pilotos com 60 ms adicionais, a comparação abaixo usa o maior intervalo visível em B na passagem para 3,5 Mbps. Os ensaios foram curtos. O braço sem sondagem não resolveu as entradas já limitadas em outras execuções.

| Ensaio | Configuração | Intervalo | Cadência visível em B |
| --- | --- | ---: | ---: |
| `m3-reference` | Sem proteção da troca | 557 ms | 26,5 fps |
| `m3-protected` | Troca protegida sem sonda | 149 ms | 29,9 fps |
| `m3-control` | Troca protegida com sonda | 218 ms | 29,9 fps |
| `m3-fixed` | Mesma troca com margem fixa | 261 ms | 29,9 fps |
| `m3-adaptive` | Mesma troca com margem adaptativa | 290 ms | 29,7 fps |

A decisão foi manter o player público sem margem adicional de reprodução. A fila de imagens prontas, os dados em trânsito e os fragmentos ainda incompletos são medidos separadamente. Uma fila maior no transmissor não garante que o receptor tenha vídeo disponível para desenhar.

## O que mudou após os ensaios de carga

No teste `p17-20hot`, com principal de 20 Mbps e vídeo leve de 1,5 Mbps, a quarta tentativa recebeu 33.615 dos 37.350 bytes oferecidos a 2.988 kbps. A triagem deixou a carga subir para 5.976 kbps com o limite de 3,5 Mbps ainda ativo. Foram perdidos seis pacotes de vídeo e o áudio teve 690 amostras ocultadas. O receptor esperou 500 ms pela imagem seguinte. A reação à perda ainda estava valendo quando o limite foi retirado. Reduzir o recuo de 30 s ocultaria o dano já ocorrido.

A nova triagem preserva o patamar de 4 Mbps mesmo quando a confirmação de dois segundos excederia o orçamento. Entre 2 e 4 Mbps, uma piora do tempo de montagem acompanhada de entrega parcial pede repetição da mesma taxa. O tempo de montagem também é comparado com o do mesmo receptor entre rajadas. Uma parcela que vence durante a rampa interrompe as escritas desse patamar. Uma repetição depende da drenagem e do retorno do receptor. A tentativa continua limitada a seis segundos, 4 MiB extras e uma única reserva por sala.

A execução `p18-cold-60` apresentou 29,9 fps em B, com intervalo máximo de 57 ms na entrada limitada e sem quadro principal indevido. A passagem ao principal levou 16,85 s. Em `p18-hot-100` e `p18-20hot`, o emissor não completou a partida em tempo. O teto de 16 KiB para dados aguardando transmissão interrompia a subida da taxa em conexões com 100 ms adicionais. `p18-factory` atingiu 29,7 fps na queda, mas a maior lacuna foi de 311 ms. Os pilotos P18 usaram o app `ba5d550ff447a00d81d583f6f30491a0d64d47a0` e o player `032f1648e496758a8f8ca35b69eec356f28fde00`. A reprodução do áudio nesses pilotos ficou inconclusiva porque o Edge não carregou o medidor por URL interceptada. A partir de `c3dc610`, os dois receptores carregam em memória o mesmo módulo local e verificam o processamento com saída silenciosa.

A compilação normal do app agora inclui a proteção da fila de controle sem depender das opções de desenvolvimento. Em canais que não comportam 512 bytes, as pontas omitem a medição opcional e a sonda. Continuam negociando a pausa e a preparação se couberem. A perda de rota, uma mudança de espectador ou uma ordem de parada revogam a escrita que ainda espera espaço. O custo do que já entrou no transporte permanece reservado até drenar.


## Da observação curta à prova de retorno

Em cada linha abaixo, o primeiro hash identifica o app e o segundo o player. Os hashes completos estão no manifesto da bancada. O intervalo de B mede o maior tempo sem imagem nova na fase de entrada limitada ou queda. A volta começa no primeiro desenho da sequência, o que antecede a detecção pelo controlador da bancada. As observações de 18 s delimitam o problema, mas não qualificam a estabilidade de 60 s.

| Ensaio | App e player | Condição de B | Intervalo | Início da volta | Leitura |
| --- | --- | --- | ---: | ---: | --- |
| p21-cold-100 | 65a4211d / 89f6455d | Entrada limitada com 100 ms adicionais | 52 ms | 20,77 s | Sem flash |
| p21-hot-20m | 65a4211d / 89f6455d | Queda de 20 Mbps | 310 ms | 17,69 s | Falha de continuidade |
| p22-hi | 462813dd / a1e1e0a6 | Queda de 20 Mbps | 202 ms | 31,11 s | Volta tardia |
| p22-mid | 462813dd / a1e1e0a6 | Queda de 12 Mbps | 226 ms | 18,84 s | Piloto |
| p22-lo | 462813dd / a1e1e0a6 | Queda de 8 Mbps | 308 ms | 7,17 s | Falha de continuidade |
| p24-hi | feedc345 / a103e6a5 | 20 Mbps com 100 ms | — | — | Partida excedeu 35 s antes da queda |
| p24-mid | feedc345 / a103e6a5 | Queda de 12 Mbps | 199 ms | 18,89 s | Piloto |
| p24-lo | feedc345 / a103e6a5 | Queda de 8 Mbps | 167 ms | 18,41 s | Piloto |

Em p21-hot-20m o último quadro RTP antes de ocultar o canvas chegou cerca de 0,4 ms antes da troca. Pelo número de quadros e pacotes, provavelmente era a mesma captura que o último desenho em Full HD. Para não transformar uma imagem repetida em avanço, o intervalo continua registrado como 310 ms. Foram perdidos 20 pacotes de vídeo e dois de áudio. As amostras de áudio ocultadas pelo receptor e o silêncio efetivamente reproduzido são medidas distintas.

A reserva de vídeo leve, quando aceita, mantém o RTP enquanto o Full HD está visível. A reserva custa até 2 Mbps por espectador e pode reduzir a quantidade de espectadores que cabem no orçamento. A transmissão em paralelo exige caminho direto, medição recente e saudável, margem para a taxa máxima e tempo de ida e volta de pelo menos 45 ms. Perda, piora do áudio ou falta de dados recentes interrompem a redundância. Um aviso de pressão para pedir uma imagem leve completa expira em 50 ms, pertence à geração ativa e não consome o pedido regular de outro espectador.

No ensaio p22-lo, a primeira janela de envio do SCTP permitiu que chegassem 13 de 20 parcelas em 100 ms. O emissor não as contou novamente depois. Na segunda tentativa, o vencimento da parcela de índice 23 interrompeu a confirmação de 400 parcelas. A correção mantém o custo de uma escrita vencida, descarta a parcela sem reenviar e exige pelo menos 95% dos bytes em cada um dos dois segundos, tanto no emissor quanto no cálculo do receptor. A triagem curta incompleta continua impedida de subir a taxa.

Um principal de 20 Mbps exige um alvo útil de 25 Mbps. Mesmo descontando 2 Mbps de vídeo leve, dois segundos completos de carga de teste excedem o teto de 4 MiB. A sonda pode identificar déficit nesse caso. Se as duas tentativas forem inconclusivas, somente a transição protegida, com prova direta nova, vídeo leve saudável e saldo, permite tentar o Full HD. O limite, as falhas e as tentativas inconclusivas permanecem no relatório.

A leitura de perda acumulada pode ficar negativa por duplicação de pacotes, como prevê a [especificação do WebRTC](https://www.w3.org/TR/webrtc-stats/#dom-rtcreceivedrtpstreamstats-packetslost). Por isso o player calcula a diferença entre leituras assinadas da mesma trilha. Uma redução do contador invalida a prova e preserva evidência de dano simultâneo no outro fluxo. A ausência persistente de contadores desativa a sonda opcional até haver dados válidos. A retirada de suporte não encurta o recuo de uma tentativa anterior.


## O que acontece quando a banda cai de uma vez

Com 100 ms de ida e volta adicionais em B, a confirmação da imagem e o crédito de envio ainda podem refletir a rede anterior por quase um tempo de ida e volta. Quando a fila enche, perdem-se fragmentos do vídeo leve que já seguia em paralelo. Antecipar a ocultação do Full HD não recupera uma imagem que ainda não chegou. Esse comportamento é diferente de uma expiração da rota.

| Ensaio | App | Player | Janela por fase | Maior intervalo em B durante o perfil leve | Volta medida após liberar B |
| --- | --- | --- | ---: | ---: | ---: |
| p26-cold-100 | 944729810a062033e683ca63f150a040c85a7b13 | c221d6762880c3c04841bcb06a513586d8fe51bc | 60 s | 52,9 ms | 21,89 s |
| p26-hot-12m | 944729810a062033e683ca63f150a040c85a7b13 | c221d6762880c3c04841bcb06a513586d8fe51bc | 60 s | 291,0 ms | 6,98 s |
| p26-hot-8m | 944729810a062033e683ca63f150a040c85a7b13 | c221d6762880c3c04841bcb06a513586d8fe51bc | 60 s | 252,3 ms | 6,32 s |
| p27b-mid | 36a48ddb129aeb0daf6e79c9a6c1a75c7612fd34 | 74ffb699c6cc410f6901af37164fd660a83e1ed4 | 24 s | 273,8 ms | 13,30 s |
| p27b-lo | 36a48ddb129aeb0daf6e79c9a6c1a75c7612fd34 | 74ffb699c6cc410f6901af37164fd660a83e1ed4 | 24 s | 217,3 ms | 12,99 s |
| p29-mid | fb97b97c6c25a62d6aff486659b56c228ed8bbde | a7004096380b65cd15af71bfe5ae0c9397040659 | 26 s | 236,1 ms | 10,73 s |
| p29-hi | fb97b97c6c25a62d6aff486659b56c228ed8bbde | a7004096380b65cd15af71bfe5ae0c9397040659 | 26 s | 203,7 ms | 18,69 s |

Os pilotos de 24 e 26 segundos medem o início da sequência vista até o fim da janela curta. Não demonstram 60 segundos sustentados. Os tempos de volta contam a partir da retirada da restrição. Os dois primeiros ensaios quentes de 60 segundos reprovaram o limite de intervalo de imagem, mesmo com boa média de quadros. As versões anteriores ao registro do relógio RTP podem contar como primeira imagem leve uma captura que já havia sido vista em Full HD. Os registros originais foram conservados.

Outros dois pilotos a 20 Mbps nem chegaram à restrição. Em p26-hot-20m, após seis envios e três desenhos a fila da partida perdeu a sequência. O app passou a admitir até quatro imagens pendentes no início de uma rota longa, com limites de tempo e tamanho para a folga extra. Em p27b-hi houve uma revogação e duas leituras inconclusivas. A segunda espera terminaria por volta de 36,25 s, depois do prazo de 35 s da fase inicial. Ambas as falhas ficam fora da distribuição dos retornos bem-sucedidos.

A proteção adicional na troca observa duas escritas consecutivas de imagens dependentes do mesmo bitrate, apenas enquanto o vídeo leve está em reserva. Após drenagem parcial e novo acúmulo com atraso nas confirmações, o emissor suspende brevemente novos fragmentos de Full HD daquele receptor e pede uma imagem leve independente. A reserva continua a consumir saldo. Em p29-mid a pausa preventiva de envio não foi acionada. A melhora nessa repetição não pode ser atribuída só à regra nova.

A primeira medição que sabidamente não comporta dois segundos de confirmação agora termina no máximo em 4 Mbps extras. A segunda mantém a exploração completa. A espera de cinco segundos e a exigência de uma nova prova continuam valendo. Houve ainda correções para que uma resposta antiga de ICE não sobreviva à troca do par e para que uma verificação em andamento no mesmo par não cancele de imediato uma medição já encerrada. A nova leitura não incorpora bytes posteriores ao intervalo original.

## Leitura de um quadro novo e arranque em rede longa

O vídeo leve continua sendo decodificado quando a imagem Full HD o cobre. A primeira imagem nativa visível pode ser uma captura já vista no canvas. Desde o piloto P31b, a bancada sincroniza o relógio RTP com o tempo de apresentação do conteúdo gerado para o ensaio e exclui imagens repetidas no retorno. Um salto sem informação suficiente impede a aprovação.

Os quatro pilotos P31b usaram o app `76f750984ce10ff04ac36ba8ea2e6ce945fd1e59`, os scripts `7eb81e3bb35fac8d519e629db64ed76b1aabdce7` e o player `fa5e569c760ca6cea8ccd3831fa70d8c705274c7`. Com 100 ms adicionais e 26 s por fase, a maior pausa em B ao cair para 3,5 Mbps foi 193,8 ms com principal de 8 Mbps e 201,0 ms com 12 Mbps. A subida gradual até 20 Mbps teve 252,4 ms e uma nova interrupção durante a recuperação. O perfil fixo de 20 Mbps teve 319,1 ms. Duas causas exigiram correções diferentes.

* No perfil fixo, o começo de uma medição antecedeu a primeira imagem Full HD em 184 ms. O app interpretou duas entregas de 16,90 e 18,63 Mbps como déficit sustentado e desligou a cópia de segurança. A primeira janela misturava a partida com a entrega regular. A correção `02654f4` exclui esse intervalo da contagem de déficits consecutivos. O tempo de resposta ao desafio fica fora da idade da imagem. Perda de pacotes e ocultação de áudio continuam sendo observadas desde o início.
* Na recuperação do perfil gradual, a fila tinha 375.702 bytes antes de começar uma imagem de 41.744 bytes. Depois de dois fragmentos restavam 8.976 bytes e o emissor suspendeu o quadro incompleto. A correção `6a90a95` deixa concluir somente uma imagem dependente que já tenha começado com a fila abaixo da marca de parada. O limite da imagem inteira é 48 KiB, incluindo cabeçalhos. A pressão ainda bloqueia a imagem seguinte. Cada fragmento continua sujeito à rota, ao saldo, ao cancelamento e ao prazo original de 100 ms para montagem.

A bancada `989c4e773c4772970774f3dd1bb00dcc7ac29d32` mede os datagramas dos candidatos diretos do transmissor para A e B. Os contadores incluem vídeo, áudio, controle, sondas e cabeçalhos UDP e IP básicos. Não incluem Ethernet, tráfego de outras aplicações nem sobrecarga de um eventual túnel. O relógio é local ao emissor. O relatório separa a janela estável (`hostWire`) da fase inteira com a transição (`phaseWire`). Uma tentativa de envio com erro ou transporte não coberto invalida a taxa daquele intervalo. O teto de 50 Mbps vale para as reservas de vídeo. As taxas de rede incluem custos adicionais. A instrumentação entra só nas dependências de teste.

Em `p32-hi`, com o mesmo player, o perfil de 20 Mbps manteve a cópia de segurança. O maior intervalo da queda foi 136,8 ms. O início do retorno ao Full HD ocorreu após 20,30 s e foi observado por 30,33 s. Nas três janelas estáveis, a saída combinada do transmissor mediu 46,09 Mbps, 24,02 Mbps e 46,02 Mbps. A fase inteira de partida teve doze tentativas de envio sem sucesso antes da medição estável e ficou sem estimativa global. As janelas de 30 s são diagnósticas.

## Player na revisão fa5e569

No Linux, o código do [PR 23](https://github.com/lendasumida/keep-worker/pull/23) passou no verificador de tipos, em 896 e 26 testes de Vitest e em 35 testes de Node. A primeira execução completa de navegadores teve uma falha de início do H.264 nativo no WebKit. O caso passou seis vezes isoladamente. Depois, a suíte completa com um processo e sem novas tentativas passou nos 152 casos. Foram 88 em Chromium, 31 em Firefox, 31 em WebKit e dois com reprodução de som bloqueada. A execução incluiu os casos de tela estreita. Um ensaio adicional com o player e um transmissor sintético em Chromium confirmou o retorno da aba após 1, 5 e 30 segundos realmente oculta. Esse ensaio cobre a visibilidade do navegador, sem simular a suspensão do sistema operacional.

## Ensaios de transição e de rede

As linhas abaixo são diagnósticos curtos com o player `fa5e569c760ca6cea8ccd3831fa70d8c705274c7` e 100 ms adicionais de ida e volta. O retorno é contado a partir da retirada do limite, até o primeiro desenho do trecho observado. A duração curta impede usá-lo como prova de 60 segundos.

| App | Vídeo principal e leve | Janela | Maior intervalo na queda de B | Retorno de B | B após voltar |
| --- | --- | ---: | ---: | ---: | ---: |
| `989c4e7` | Crescimento de 4,32 até 20 e 2 Mbps | 30 s | 201,3 ms | 17,891 s | 59,95 fps |
| `989c4e7` | 12 e 2 Mbps | 30 s | 165,8 ms | 6,762 s | 58,05 fps |
| `989c4e7` | 8 e 2 Mbps, texto | 30 s | **278,2 ms** | 6,718 s | 58,33 fps |
| `81f8120` | 12 e 2 Mbps | 20 s | 133,6 ms | 13,640 s | 59,09 fps |

No ensaio de texto o callback nativo de +77,8 ms chegou com o canvas ainda à frente. Ele não conta como imagem visível. A primeira imagem nova observável ficou além de 250 ms, portanto houve falha. No ensaio de 12 Mbps a partida livre inicial levou 34,461 s. A revisão `81f8120bc7bfea229dead1f22562ee7a71830ae9` interrompe a primeira exploração depois de 4 Mbps se já faltar tempo para duas confirmações no prazo original. Os bytes da primeira tentativa caíram de 664 para 329 KiB e a partida levou 28,446 s nessa execução. A amostra não estabelece causalidade. O tempo de retorno na tabela é de uma troca posterior.

Com 60 ms adicionais, o ensaio preliminar com variação de atraso de 10 ms preservou 29,84 fps de B no leve e 59,96 fps no principal. Com competição periódica de 2 Mbps durante 150 ms a cada segundo, foram 29,86 e 59,67 fps. Quando o limite após a liberação ficou em 15 Mbps, B manteve 29,82 fps no leve e não atingiu o alvo de promoção. Falhou a meta de retomar o Full HD. A retirada dos 3,5 Mbps nesse teste ainda deixa o tráfego sujeito ao teto de 15 Mbps.

## Perda, reordenação e representação do vídeo de teste

No app `81f8120` com o mesmo player, 1% de descarte determinístico em B e 60 ms adicionais produziram 12,70 fps apresentados, com pausa de 501,4 ms. O navegador pediu retransmissão 161 vezes para 162 descartes de vídeo. Após soltar a banda, os 59 saltos terminaram na mesma posição do grupo de 15 imagens. Ao reordenar um pacote em cada 40 por 15 ms, sem descartar, a apresentação caiu para 8,30 fps. Esses dois efeitos permaneceram ativos após retirar o teto de 3,5 Mbps.

A bancada acrescentava uma unidade SEI grande antes de uma imagem pequena. O RTP dividia a SEI. O [depacketizador H.264 do libwebrtc](https://webrtc.googlesource.com/src/+/refs/heads/main/modules/rtp_rtcp/source/video_rtp_depacketizer_h264.cc#221) marca a SEI inteira como possível início. Para a unidade fragmentada, verifica o início da fatia. No [buffer de pacotes tradicional](https://webrtc.googlesource.com/src/+/refs/heads/main/modules/video_coding/packet_buffer.cc#219), a busca pode parar antes de reavaliar a imagem se o pacote recebido fora de ordem não for início nem continuação. É uma explicação compatível com os dados. A versão e o caminho interno exato do navegador instalado não foram instrumentados.

Mantivemos o mesmo executável e o mesmo player nos controles abaixo. Os roteiros temporários com rastreio de cabeçalhos RTP têm metadados diagnósticos e não qualificam para aceitação. O perfil observado foi a entrada de B, com 13 s por janela. A recuperação foi truncada intencionalmente para isolar o defeito e não receberá crédito.

| Carga no RTP | B com reordenação | Maior pausa | B com perda | Maior pausa |
| --- | ---: | ---: | ---: | ---: |
| SEI original fragmentada | 6,95 fps | 608,1 ms | — | — |
| Várias SEIs completas | 29,90 fps | 99,9 ms | 27,91 fps | 132,5 ms |
| Fatia com ruído determinístico e zeros finais | 29,78 fps | 135,9 ms | 28,18 fps | 105,4 ms |

Com reordenação, a carga original e a dividida geraram nove pacotes por quadro. Antes das retransmissões, a média dos datagramas somou 8.604 e 8.567 bytes por quadro, respectivamente. A diferença de 37 bytes vem da substituição de cabeçalhos de fragmentação e de mais prefixos Annex B removidos. A fatia de controle usou em média 8,07 pacotes e 8.581 bytes por quadro. Os ensaios sustentam a correção da bancada `363981cee97b46da5c779dddd6fc35173cc60ca5`. O encoder distribuído não recebe o preenchimento artificial. A bancada continua incapaz de reproduzir toda a distribuição de tamanhos do encoder de tela.

O app `1185029970d16fc3a9fe03d0e23a18d67a986f3b` usa uma drenagem parcial anormal com uma imagem extra já em fila para antecipar apenas o pedido de uma chave leve durante a reserva. O pedido depende de atraso no progresso e preserva os controles de frequência, de geração e de orçamento. Os prazos de espera e cancelamento não mudaram. A bancada `56d4cbbdb2d9aa53779990875cbd52b16fc975b8` acrescenta a variação que encerra a perda ou a reordenação junto com o limite, registrando nos contadores tanto a perturbação quanto a retirada. O cenário persistente segue disponível.

## Piloto 56d4cbb e motivos de reprovação

Com `56d4cbbdb2d9aa53779990875cbd52b16fc975b8` e `fa5e569c760ca6cea8ccd3831fa70d8c705274c7`, o teste de biblioteca otimizado sem LTO teve SHA-256 `0b378e108173e6327d452bbce6fdad89ef02e416fdb105e589164e133965cdae`. As primeiras quatro janelas de entrada duraram 60 s. A perda e a reordenação cessaram junto com o limite de 3,5 Mbps. Os tempos incompletos continuam registrados.

| Ensaio | A na entrada | B leve apresentado e decodificado | Maior pausa de B | Resultado na liberação |
| --- | ---: | ---: | ---: | --- |
| Perda de 1%, 60 ms | 59,86 fps | 29,33 e 29,61 fps | 135,8 ms | **Falhou**, dez desenhos e nova queda |
| Reordenação de 15 ms a cada 40 pacotes, 60 ms | 59,93 fps | 29,92 e 29,91 fps | 131,5 ms | 18,786 s e 59,75 fps |
| Teto inicial de 15 Mbps, 60 ms | 59,72 fps | 29,77 e 29,84 fps | 135,4 ms | **Falhou no prazo**, 30,323 s e 59,94 fps |
| Decodificador lento, 40 Mbps, 0 ms | 59,83 fps | 29,90 e 29,90 fps | 52,0 ms | 7,440 s e 59,90 fps |

Com texto a 8 e 2 Mbps, 100 ms, o intervalo na queda mediu 167,1 ms. Depois de 18,665 s o receptor B apresentou 60 fps na janela de 26 s. A pista observada foi a de retenção, sem prova isolada de benefício pelo pedido antecipado de chave.

Após cessar a perda de 1%, os descartes não aumentaram. Nos cinco últimos relatórios completos da segunda sondagem a 13 Mbps, cada pulso programado para 162.500 bytes enviou 73.125 e entregou os 73.125. A escrita da décima parcela expirou antes de completar uma ida e volta de 70 ms. O transmissor passou a tentativa protegida após duas medições inconclusivas. As treze imagens enviadas chegaram e foram decodificadas. A fila para envio atingiu quatro imagens e descartou a sequência. B apresentou dez imagens e voltou ao vídeo nativo depois de 80,8 ms sem novo desenho. A renovação da rota continuou válida.

No teste de 15 Mbps, o último degrau de 13,012 Mbps teve duas entregas em 100 ms de aproximadamente 85% e 90% da carga integral. A montagem de vídeo leve passou de 144 µs por quadro no trecho de referência para 1.684 µs por quadro. Antes da retirada do teto, a confirmação longa levou a fila a 23.999 de 24.000 bytes, com 27 perdas de vídeo e 13 de dados. O app aplicou o recuo de 30 s. A intervenção seguinte investiga a sobrecarga da sonda e conserva o recuo após perda real.

No teste curto de descarte contínuo com 60 ms de ida e volta adicionais, o pedido de 65 ms ao receptor RTP resultou em 29,24 fps e 162,5 ms de maior pausa. Com 85 ms foram 29,59 fps e 194,1 ms. Com a imagem detalhada foram 29,56 fps e 106,7 ms a 85 ms. A [especificação do WebRTC](https://www.w3.org/TR/webrtc/#dom-rtcrtpreceiver-jitterbuffertarget) trata o valor como uma preferência. A medição usou deltas do tempo na fila dividido pela quantidade de imagens emitidas. No primeiro minuto de perda sem pedido manual, o próprio Edge passou de 25 ms de atraso médio no primeiro trecho de 10 s para 94 ms no sexto. A configuração automática já passou os dois limites do vídeo leve no minuto.

No teste complementar de 26 s com a taxa principal subindo de 4,32 até 20 Mbps, vídeo leve de 2 Mbps e 100 ms de ida e volta adicionais, B exibiu 57,50 fps na entrada. Na queda, passou a 29,79 fps, com intervalo máximo de 198,6 ms. Voltou em 21,631 s e ficou a 59,98 fps. As duas cópias de cada perfil exigiram no máximo 44 Mbps reservados. Na volta, o tráfego total medido na saída com os dois receptores ficou em 46,63 Mbps. A janela curta serve para diagnóstico.

## Recuperação depois da perda e falha intermitente do navegador

Registrei separadamente as execuções com instrumentação temporária no transporte. Elas aparecem no inventário como `invalid-metadata` e não contam para aprovação. No caso de perda com pedido de 65 ms ao receptor, B manteve 29,47 fps apresentados e 29,62 decodificados, com pausa máxima de 167,1 ms. A volta falhou outra vez. Preservei o ajuste automático de reprodução. O registro do SCTP indicou que, no corte, a janela de congestionamento ainda estava em cerca de 72 kB. A 12 Mbps, uma ida e volta de 70 ms corresponde a aproximadamente 105 kB em trânsito. O controle permaneceu válido. O aumento de janela segue o transporte, sem alterar artificialmente seu estado. A [seção 7.2.2 da RFC 9260](https://www.rfc-editor.org/rfc/rfc9260.html#section-7.2.2) explica a restrição no aumento durante a prevenção de congestionamento.

Com o app `660e764` e o player `fa5e569`, após uma escrita parcial entregue por inteiro e uma leitura saudável, o emissor pôde aproveitar parcelas futuras do mesmo pulso. No ensaio com teto inicial de 15 Mbps, B ficou a 29,90 fps no leve, com pausa máxima de 52,7 ms, e voltou em 4,816 s. No ensaio com perda retirada junto com o limite, manteve 29,29 fps e pausa máxima de 139,1 ms, mas falhou na retomada. Dez pulsos no patamar de 8 Mbps, com início a cada 250 ms, levaram a janela de cerca de 28 para 49,5 kB. Uma piora isolada da montagem do RTP interrompeu a tentativa seguinte. No terceiro ciclo, a janela ainda ficou em 83 kB.

No [Check 102 do GitHub](https://github.com/lendasumida/keep-worker/actions/runs/49478252694), uma das 152 verificações falhou no WebKit de tela estreita. O receptor já tinha decodificado 59 imagens, mas apresentado somente uma, antes de o teste acionar a economia de dados. No Linux local, os dois testes de tela estreita e o caso que mede a capacidade passiva passaram doze vezes cada no mesmo código, sem repetição automática por falha. Preservei a exigência de avanço da imagem. O motivo da falha intermitente de entrada permanece em aberto.

## Sondagem com escrita interrompida

No app `5a1ebe6`, quando os degraus de 100 ms já não deixam tempo para repetir e confirmar a taxa, o último degrau pode ocupar os instantes restantes na mesma taxa. O controle tem de estar válido, o transporte deve apresentar um bloqueio de escrita, a fila deve drenar e o RTP deve continuar saudável. O emissor preserva a exclusão da sala, a reserva, as regras de perda e os limites de 4 MiB, 6 s e 500 ms sem resposta. A sequência complementar usa o pacote já aceito de 2 s, com relatórios a cada 250 ms. A indicação mais favorável dessa sequência é **inconclusiva**. Só a prova regular de duas janelas completas pode confirmar capacidade. Depois de duas tentativas inconclusivas o app ainda exige tempo de recuo, prova nova de rota, vídeo saudável e uma transição protegida.

Nos dois ensaios instrumentados com 1% de perda antes da liberação, o primeiro ciclo ainda deixou a janela em cerca de 48 kB. No segundo, após o trecho contínuo, ela chegou a 95 kB. Em ambas as execuções houve trabalho de compilação de baixa prioridade durante parte do ensaio. Os resultados servem para diagnóstico.

| Medida | Primeiro ensaio | Segundo ensaio |
| --- | ---: | ---: |
| B leve apresentado | 29,31 fps | **28,44 fps, reprovado** |
| B leve decodificado | 29,63 fps | 29,57 fps |
| Pausa máxima na entrada de B | 131,0 ms | 141,1 ms |
| Retomada de 60 s | 25,639 s | 27,761 s |
| B após a retomada | 59,36 fps | 59,88 fps |

A revisão independente identificou que o piso de 95% de envio podia interromper a espera pelo último aviso de perda no trecho exploratório. O app `ee6637a` aguarda a leitura mesmo abaixo desse piso e só começa blocos completos que cabem no tempo e saldo disponíveis. A conta inclui a escrita inicial, a ida e volta, a tolerância da coleta, a revalidação do par e uma possível atualização dos contadores de cada segundo inteiro. Se a rede piorar e ultrapassar o prazo, a sonda não aprova a troca. Uma única parcela de 5 ms não basta para acionar a exploração. Outra revisão independente conferiu o cálculo e os limites de envio.

Em `ee6637a`, passaram 58 testes focados de proteção e sondagem. No pacote completo do Rust passaram 723 em cada configuração, padrão e `standby`, com 31 ignorados por configuração, entre eles os ensaios que exigem ativação explícita. Formatação e Clippy com avisos tratados como erros passaram nas duas configurações. Na bancada Node passaram os 158 testes de V1, incluídos nos 617 testes das rotinas de Edge e Full HD, mais oito autoverificações do controlador A/V. No player `fa5e569`, os 381 testes de Full HD e a verificação de tipos também passaram.

## Congelamento no primeiro quadro do player

O [Check 102](https://github.com/lendasumida/keep-worker/actions/runs/49478252694) do player `fa5e569c760ca6cea8ccd3831fa70d8c705274c7` falhou duas vezes no WebKit/Linux. Mudou o nome do teste afetado, mas os dois pararam na entrada comum pelo vídeo nativo. O segundo relatório mostrava 94 pacotes e 59 quadros decodificados. O elemento tinha apresentado um único quadro e não registrava descartes. Isso acontecia antes de selecionar o Full HD ou interagir com o menu.

Na reprodução isolada, uma de 45 entradas congelou apesar de duas imagens-chave já decodificadas. Pedir uma terceira imagem-chave aumentou o contador, mas a tela continuou no primeiro quadro depois de 93 decodificações. Em outro lote, uma de 66 entradas expôs a espera do GStreamer entre pausa e reprodução. O relógio, o áudio e os contadores de decodificação avançavam. Testar o CSS, pedir reprodução e pausar e retomar não normalizou a imagem. Associar de novo **o mesmo fluxo** ao elemento devolveu sete quadros em 801 ms. O mecanismo interno exato do navegador ainda não foi demonstrado.

O player `c26a88be97c5590e71fbda72ec79926110f9e6f9` verifica apenas o início da apresentação nativa. O segundo quadro encerra a observação sem pedir estatísticas. A única tentativa de recuperação exige a mesma sessão, elemento, fluxo, faixa, SSRC, decodificação H.264 em progresso, pacotes novos e exatamente um quadro apresentado sem descarte. Troca de visibilidade, tela cheia nativa, janela flutuante e protocolo de vídeo principal já iniciado impedem a tentativa. Em 80 entradas reais locais do WebKit com instrumentação para contar associações, uma precisou de recuperação e as 80 concluíram. A única nova associação ocorreu 962 ms depois da primeira indicação de reprodução.

Uma revisão apontou que ativar o som durante a espera substituía a promessa de reprodução e cancelava a tentativa de recuperar a imagem. O ensaio com congelamento simulado reproduziu isso. O player `919b0250565d5c6805491c9ae84986912263d20c` usa a geração da conexão para validar o monitor e continua verificando a tentativa individual para descartar rejeições de reprodução antigas. Uma segunda revisão não apontou bloqueios. Os casos simulados de som não contam como ocorrências reais de travamento.

## Retomada após perda na versão otimizada

Com o app `ee6637a6f9f4b37ddddce05c0a1e9c713c905bea` e o player `fa5e569`, uma de duas repetições com perda de 1% na entrada teve interrupção do perfil principal após a liberação de B. A outra retomou em 24,847 s e sustentou 59,60 fps. A prova de 15 Mbps iniciais, seguida de liberação total, retomou em 3,302 s com 59,34 fps. O primeiro caso acumulou duas sondagens inconclusivas separadas por perda confirmada de vídeo. Essa sequência podia habilitar uma tentativa cedo demais.

O app `debd88d3abef8b63a62f045f5367a20c5579ee4b` cancela a sequência de resultados inconclusivos e a permissão de retorno rápido se uma nova medição válida indicar deterioração. Mantém o recuo existente. Passaram os testes focados e os 726 testes habilitados da biblioteca com `standby`, 31 ignorados, além de formatação e Clippy. Com o player `919b025`, a primeira repetição de perda teve outra interrupção depois de oito quadros de B. Esta janela não chegou a medir 30 s de espera, mas demonstrou uma retomada interrompida. A segunda retomou em 26,193 s com 60 fps. A primeira havia encerrado a medição depois de 12.483 bytes aceitos. São vinte parcelas de 500 kbps e dezoito da repetição, ainda sem a leitura de saúde dessa última. A rodada seguinte só entregou 1.315.000 bytes em 1,75 s no patamar de 8 Mbps. Na repetição bem-sucedida, duas rodadas desenvolveram a capacidade de transporte gradualmente e só a última entregou 2.322.929 bytes em 1,75 s.

A terceira repetição dessa combinação retomou em 22,874 s e sustentou 59,95 fps. Nas três entradas, B apresentou 28,84, 29,11 e 29,54 fps e decodificou 29,55, 29,56 e 29,73 fps. O pior intervalo do leve foi 137,9 ms. A reserva amostrada chegou a 44 Mbps. A reprovação da primeira retomada continua registrada.

Os testes vermelhos de relógio mostraram duas falhas diferentes. O emissor descartava o retorno de saúde se só dezoito das vinte parcelas tivessem saído no tempo certo. Além disso, uma parcela já vencida podia ocupar a única vaga da fila e deslocar uma ainda útil. Os commits `d2f88a8` e `379f901` corrigem esses pontos. A verificação só pode repetir a mesma taxa até que a rampa seja enviada por inteiro. Nenhum byte em atraso ganha crédito e os dois pisos de 95% da confirmação continuam iguais. A revisão identificou ainda que o retorno podia chegar antes do aviso de fim da fila. Em `0283f6fc88af63f3ea3a027d2ca822ee388b44ec`, só se interpreta o déficit de entrega a 4 Mbps como indício de bloqueio após o envio efetivo de todos os 50.000 bytes do degrau. O novo teste de ordem invertida falhou na revisão anterior e passou com a correção, assim como o conjunto de 81 testes focados.

## Candidato web a473093

O player `a4730934f7944a87d019cde40cfa82a2d3ac1872` acrescenta o teste permanente do som sem alterar o código de execução da revisão `919b025`. O teste reproduziu a falha sobre `c26a88b` e passou cinco vezes no novo commit. A execução local em Linux isolado conferiu os 134 arquivos da exportação Git. Passaram os tipos, 929 testes do worker, 26 do app web e 35 de Node. Os 153 testes de navegador passaram sem repetição automática, com um único executor. Foram 89 em Chromium, 31 em Firefox e 31 em WebKit, além de um caso com áudio bloqueado no Chromium e outro no Firefox. Os avisos do inspetor do ambiente de testes permaneceram. Em três ensaios extras com aba realmente oculta por 1, 5 e 30 s, o player retomou o vídeo com o emissor sintético. O tempo de execução do teste inclui a preparação e a ocultação. Ele não mede a demora de recuperação com o app instalado.

Os três cenários do WebKit de observação de capacidade e telas estreitas passaram ainda 36 vezes no total, sem repetição automática. O [Check 104 do GitHub](https://github.com/lendasumida/keep-worker/actions/runs/49496464402) conferiu a combinação temporária do commit do PR com a base `b98dbbe5df72b17005abc50662e7e69861d5c5d6`. Passaram os 929 + 26 testes de Vitest, os 35 do Node e os 153 de Playwright. Essa checagem do PR é separada da validação da versão final de `main`.

## Protocolo da bateria otimizada

Referência do app `0283f6fc88af63f3ea3a027d2ca822ee388b44ec` com o player `a4730934f7944a87d019cde40cfa82a2d3ac1872`. SHA-256 do binário Rust de ensaio otimizado `bc2e7a5b4c6cc5152c1582e188ab63823ceeb15e4287b02ad8aada2202522330`. Cada execução usa outra sessão e o mesmo código arquivado do emissor e do receptor, sem tráfego de uma sala pública. O executável entregue é compilado separadamente, sem o gerador de sinais. A revisão de paridade conferiu a ativação da função `standby` e suas dependências, o desligamento das extensões quando o par não as anuncia e o requisito de saída real em 1920 × 1080 a 60 fps. Em contexto de teste as opções são explícitas. Na versão local a ativação é feita na compilação.

O teto configurado de 20 Mbps é diferente da taxa oferecida a cada momento. A bateria básica gera 12 Mbps no principal e 2 Mbps no leve, com movimento, GOP real e preenchimento H.264 determinístico. Há verificações específicas com 8 e 20 Mbps. Quando o principal de fato usa 20 Mbps, só a confirmação integral da margem de 25% exigiria mais que os 4 MiB permitidos por tentativa. Nessa situação, a triagem parcial não confirma largura de banda. O mecanismo de saída exige duas rodadas inconclusivas, nova prova de rota, recepção saudável do leve e saldo para a troca protegida. Um resultado negativo impede a tentativa antecipada.

O teste de som interno usa Opus e mede no receptor a continuidade de um sinal gerado em memória. Esses ensaios não exercitam captura de janela nem o mixer do processo de origem. Um veredito individual do áudio interno não é um laudo de sincronismo. O inventário mantém todas as falhas. Uma janela insuficiente ou atingida por interrupção não recebe aprovação por média.

### Falhas observadas na bateria otimizada

Na combinação `0283f6fc88af63f3ea3a027d2ca822ee388b44ec` e `a4730934f7944a87d019cde40cfa82a2d3ac1872`, os ensaios `sc-loss-1` a `sc-loss-3` começaram com B a 3,5 Mbps, 60 ms extras de ida e volta e descarte de um pacote a cada 100 fora de ICE. A limitação durou 60 s. Nas três entradas B exibiu 28,97, 29,34 e 29,26 fps no leve, com máximos de 133,8, 135,0 e 123,2 ms entre imagens e sem flash inicial. A permaneceu acima de 59,8 fps durante a restrição. As duas primeiras retomadas demoraram 26,251 e 27,302 s, seguidas de 59,90 e 59,22 fps. A terceira interrompeu o Full HD depois de seis imagens apresentadas, da sequência 4 à 9. A falha fica registrada separadamente dos tempos válidos.

O último caso teve uma sonda de 6.570 bytes sem retorno inicial, uma nova tentativa inconclusiva e uma transição protegida abortada por atraso. O contador remoto de perdas cresceu perto da primeira sonda. Não há como identificar o pacote a partir desse contador. A última amostra com dano de áudio havia sido emitida apenas 940 ms antes. Para avaliar se iniciar pressão tão cedo contribuía, o app `cd45f8bb6abce4dff38140716200bc3aa539dd11` passou a exigir 2 s sem novo dano de áudio ou vídeo do perfil leve antes de **iniciar outra sonda**. São quatro períodos de observação, simultâneos aos recuos existentes. A contagem usa o envio da pergunta que originou cada amostra e ignora duplicatas, valores inválidos e a segunda metade limpa de uma janela parcial. Quatro regressões falharam antes da correção e os 93 testes selecionados passaram depois.

O ensaio `ct-h100-1` do app `0283f6f` fez outra distinção importante. Com 100 ms adicionais e redução de banda durante a transmissão, B exibiu 29,84 fps, intervalo máximo de 201,4 ms e voltou ao Full HD em 4,881 s. A fase seguinte descartou deliberadamente um fragmento de cada quadro Full HD durante 60 s no receptor, mantendo as respostas às sondagens. B exibiu 29,93 fps no leve com intervalo máximo de 121 ms. Após retirar a falha, a retomada demorou 30,835 s. **Reprovado** pelo limite de 30 s, ainda que o processo tenha saído com código zero e a janela seguinte tenha mantido 59 fps. A reserva máxima foi de 44 Mbps. Na quarta falha de entrega, aos 30 s de recuo se somaram 5,695 s para a medição e o tempo de agendamento e preparação. Parte da espera transcorreu antes da liberação.

### Dano e recuperação no vídeo leve

No app `cd45f8bb6abce4dff38140716200bc3aa539dd11` e player `a4730934f7944a87d019cde40cfa82a2d3ac1872`, os ensaios `bsc-loss-1`, `bsc-loss-2` e `bsc-loss-3` mantiveram o mesmo descarte de 1% na entrada limitada de B. Na primeira tentativa a retomada levou 19,247 s. Na segunda levou 26,176 s. A terceira voltou ao leve depois de exibir sete imagens na sequência 3–9 e interrompeu o ensaio. A espera de 2 s sozinha foi insuficiente.

| Tentativa | A durante o limite | B exibido | B decodificado | Maior pausa de B | Resultado |
| --- | ---: | ---: | ---: | ---: | --- |
| 1 | 59,82 fps | 29,41 fps | 29,58 fps | 103,3 ms | Retorno sustentado |
| 2 | 59,90 fps | 28,46 fps | 29,51 fps | 133,8 ms | Cadência insuficiente |
| 3 | 59,98 fps | 29,52 fps | 29,77 fps | 131,2 ms | Retomada interrompida |

Em `bsc-loss-2` a janela de 60,118 s teve 1.774 imagens decodificadas e 1.711 exibidas. Faltaram três imagens para o mínimo. Houve 167 solicitações de retransmissão para 166 descartes de vídeo. O contador de pacotes faltantes acabou zerado. Nenhum callback de apresentação faltou. A fila do navegador ficou em 15–22 ms nos três primeiros trechos de dez segundos, com 828 imagens nos primeiros 30 s. Nos três trechos seguintes, medimos 45–60 ms e 883 imagens até o fim. O atraso de decodificação p95 foi de cerca de 0,5 ms. O conjunto é compatível com uma espera insuficiente para parte dos reparos. Ainda não estabelece uma relação causal com a reserva automática do receptor.

Em `bsc-loss-3` e `sc-loss-3`, as dez primeiras unidades demoraram cerca de 250 ms para um trecho de 150 ms na origem. Nos controles bons foram cerca de 155 ms. Ambas as falhas tiveram pico de quatro imagens na fila, descarte da cadeia e interrupção antes do mecanismo de detecção de pressão em regime. O vídeo leve estava disponível e a tela voltou a ele após 80 ms sem apresentação de Full HD. A janela de congestionamento do SCTP não foi medida diretamente. A observação de falhas de escrita drenadas e pouca entrega durante a rampa tem valor de diagnóstico, sem ser prova de banda.

O commit `4580a329f7872275e51e4c6144214e1f658686e0` mantém os prazos de 5, 10, 20 e 30 s. No último degrau, após falha de entrega e com suporte negociado, o mesmo par pode começar a medir no segundo 20 se o leve estiver saudável. A promoção antes de 30 s exige confirmação válida, nova e suficiente para a demanda da vez. Nem a hipótese de retorno da aba nem duas medições inconclusivas autorizam a antecipação. A retirada da extensão antes do primeiro desenho, a troca de par, a expiração da prova ou a ocultação revogam a antecipação. Uma suspensão no mesmo par conserva apenas o prazo negativo de dano. Cinco testes de regressão, incluindo duas lacunas detectadas na revisão, verificam esses limites.

No commit `eee87bd51fcdce1b8201db24b00c557f14fb27c5` um dano real do leve nos últimos 10 s também exige um segundo sem pedido de retransmissão do vídeo daquele espectador antes de iniciar uma sonda. Um pedido isolado sem histórico de dano não bloqueia a tentativa. A regra só adia medição, não confirma capacidade nem amplia orçamento ou validade de rota. O teste novo falhou com os reparos em andamento antes do ajuste. Passaram os 100 testes selecionados depois da mudança.

### Perda transitória com reparo observado no emissor

O ensaio com o app `eee87bd51fcdce1b8201db24b00c557f14fb27c5` e o player `a4730934f7944a87d019cde40cfa82a2d3ac1872` usou o binário de teste otimizado de SHA-256 `435098311af803665dc2ec785572847cc2127fd80f2fda21d4dfb1fcdc6154ff`. A revisão independente conferiu os dois ajustes do recuo e o uso de pedidos de reparo apenas no início de nova sondagem. Foram aprovados 740 testes do app com a opção `standby` e ignorados 31, incluindo ensaios que exigem bancada. Formatação e Clippy sem avisos, 158 testes das métricas, 617 testes dos scripts de rede e Full HD e oito verificações da bancada A/V passaram. Os 158 também integram os 617.

Nas três execuções `csc-loss-1` a `csc-loss-3`, A manteve pelo menos 59,78 fps com B entrando a 3,5 Mbps, 60 ms adicionais de ida e volta e perda de 1% restrita ao primeiro trecho. B exibiu 29,51, 28,95 e 29,20 fps e decodificou pelo menos 29,57 fps. Nenhum flash no ingresso e nenhum intervalo de B acima de 133,3 ms. Após a retirada do limite e da perda, a retomada sustentada demorou 23,642, 24,122 e 24,468 s. Mediana de 24,122 s e p95 de 24,468 s. B sustentou pelo menos 59,64 fps no minuto seguinte. Nenhuma lacuna do piloto de áudio passou de 10 ms. A reserva de pico foi de 44 Mbps. Nas três execuções a transição protegida após duas leituras inconclusivas teve sucesso. Esse resultado separa uma estimativa de capacidade de uma observação do vídeo efetivamente entregue.

### Entrada no WebKit com duas imagens contabilizadas

O [Check 103 da branch](https://github.com/lendasumida/keep-worker/actions/runs/49496457304/job/152375603877) no commit `a4730934f7944a87d019cde40cfa82a2d3ac1872` terminou com 152 dos 153 testes de navegador. O [Check 104 do PR](https://github.com/lendasumida/keep-worker/actions/runs/49496464402) havia passado os 153. Em tela estreita, a entrada no WebKit falhou antes de acionar economia de dados. Durante a verificação o receptor passou de 35 para 94 pacotes e de 9 para 59 decodificações, com zero novas apresentações vistas pelo observador. Ao final o navegador informava duas imagens, nenhum descarte, elemento em reprodução, estado 4 e faixa ativa. O observador do teste começa após a formação dos canais, portanto desconhecemos quantos callbacks ocorreram antes. A proteção da primeira versão só tratava o contador igual a um e se encerrava ao receber o segundo callback.

## Candidato de teste e recorte da entrega

O usuário priorizou a correção das interrupções reais, a versão local para experimentar e o fluxo obrigatório de publicação. Os dez pares por latência, a bateria ampliada de otimização e a busca de tempos menores de retomada não condicionam esta versão de teste. Os resultados abaixo não certificam todos os cenários do estudo. Nenhuma sala de terceiros foi usada para a bancada.

### WebKit

O teste específico do contador parado em duas imagens falhou no código anterior (commit de teste `4e888633839cab830430fd6eef14e793572835c0`). Com `7acdbd72c097de398fb3340e362428d42e113f96`, passaram 12 ensaios em Linux, com seis do Chromium, três do Firefox e três do WebKit. A reprodução controlada mantém o transporte e o áudio reais, simulando o ponto de parada do contador. A revisão acrescentou o caso de avanço de uma para duas imagens sem novo callback e o descarte de estatísticas que cruzem pausas, troca de faixa ou progresso do vídeo.

Em `b817971918c092d6962851a15f88da0b3302c196` o WebKit voltou a falhar espontaneamente em uma das 12 entradas. O registro ampliado mostrou o contador nativo parado em uma imagem sem reanexação, 14 a 64 decodificações, 40 a 99 pacotes, nenhum descarte e estado de reprodução 3. Um fluxo ao vivo que já tem dados futuros pode não atingir o estado 4 enquanto a tela está parada. Dois testes adicionais falharam com a condição antiga.

Em `f25932c3fb6a0bb459893463cd1d3c79ea2cc8f8`, a proteção aceita o estado 3 mantendo os demais requisitos. Exige duas amostras separadas por 700 ms, a mesma sessão e faixa H.264, chave decodificada, aumento de pacotes e de pelo menos três decodificações, o mesmo contador de uma ou duas imagens e nenhum descarte. Ocorre no máximo uma reanexação do mesmo fluxo, somente no início e dentro de 5 s. A aba oculta, a reprodução nativa em tela cheia ou janela flutuante e uma tentativa de Full HD impedem a intervenção. O reparo do vídeo nativo também pode ajudar quem escolheu o perfil leve, sem mudar a preferência de qualidade. O terceiro callback encerra o observador em reprodução normal. A verificação de tipos e 437 testes focados passaram, seguidos por 12 de 12 verificações em Linux WebKit, com um processo e sem retentativas. A amostra inclui o caso original de entrada em tela estreita e as transições do seletor de qualidade.

### Alta latência

O teste `cct-h100-1` combinou o app `eee87bd51fcdce1b8201db24b00c557f14fb27c5` e player `a4730934f7944a87d019cde40cfa82a2d3ac1872`. Alcançou 59,96 fps em A e 29,90 fps em B durante a restrição, mas chegou a 262,5 ms sem imagem nova em B. Depois de retirar o limite, o Full HD apareceu em cerca de 13,3 s e interrompeu após aproximadamente 27 s. Nesse instante, cinco imagens completas chegaram ao navegador de B, aos 14, 21, 45, 60 e 76 ms desde o último desenho, sem saída do decodificador. O player retirou o Full HD aos 81 ms. A também demorou 95 ms para desenhar, apesar de receber as imagens. A política anterior só tolerava esse tipo de pausa local em caminhos de até 10 ms.

Os diagnósticos `dflight-100-1` e `dflight-100-2` do mesmo par de versões foram feitos para examinar esse evento. Houve verificações de software em paralelo, portanto esses ensaios não compõem uma amostra isolada de desempenho. No primeiro, houve outro intervalo de 266,6 ms na queda de banda. A retomada após a limitação foi sustentada em 9,070 s. Na recuperação após descarte forçado, o player voltou a retirar o Full HD após cinco imagens recebidas, desta vez aos 4, 6, 43, 63 e 63 ms. No segundo diagnóstico, B teve 167,2 ms de maior pausa na queda e retomou em 10,551 s.

O player `f25932c` exige, em uma rota de maior latência, quatro posições de decodificação sem saída, uma quinta imagem completa já disponível e um período de chegada de pelo menos três intervalos de quadro. Só assim permite a espera limitada existente de 110 ms desde o último desenho, chegando a 140 ms se as entregas continuarem depois de 80 ms. O caminho sem novas imagens preserva o prazo curto. A proposta de antecipar a retirada em entregas agrupadas foi descartada. No replay de 141 ensaios históricos com 317.418 imagens ela teria acionado sete recuos adicionais indevidos. O intervalo de até aproximadamente 0,27 s na queda brusca de banda permanece uma limitação conhecida. A métrica não conta imagens encobertas por outra camada.

A revisão final independente conferiu as condições do decodificador, a remoção da antecipação acima e as garantias de reprodução do WebKit. A compilação Windows de distribuição foi feita a partir do arquivo Git `eee87bd51fcdce1b8201db24b00c557f14fb27c5`, com `--features standby`, dependências bloqueadas e URL do serviço oficial. O executável x64 tem 23.542.272 bytes, SHA-256 `a3cc275f28aa77d24c1f96ce4004fa7a2119d546080187a6d2a314c0fa49e864`. A compilação de distribuição não inclui os geradores de teste. O executável anterior em `dist/keep-rota-revisada` conserva o SHA-256 `4b3ba24ce399563b4d9c2a7db0f42af5919e11be0ea24af4c34340069821c273`.

### Pausa de desenho com imagens prontas

No ensaio `ect-h100-1`, com o app `eee87bd51fcdce1b8201db24b00c557f14fb27c5` e o player `f25932c3fb6a0bb459893463cd1d3c79ea2cc8f8`, A e B iniciaram em Full HD. Durante a limitação, A desenhou a 60,01 fps e B a 29,92 fps, com um intervalo de 296,7 ms na queda brusca de B. Depois de liberar a banda, B voltou ao Full HD em 11,32 s. Cerca de 50 s depois, o player retirou o Full HD dos dois receptores ao mesmo tempo. Em A já havia três imagens decodificadas e em B havia duas. As quatro chegadas seguintes cobriram 46,8 ms e 32,7 ms, respectivamente, sem um novo desenho. A amostra comprova entrega durante a pausa, mas não identifica o motivo da demora do navegador em desenhar. O trecho interrompido não conta como um minuto de retomada.

O player `979047b649fe1b598cbc3a445775496333367760` mantém os limites absolutos de 110 e 140 ms também quando há uma imagem pronta cujo prazo de apresentação chegou, um desenho agendado, as quatro posições ocupadas e ao menos três imagens completas novas distribuídas ao longo de 25 ms ou mais. A extensão até 140 ms exige imagem completada a partir dos 80 ms. Sem entrega nova ou com apenas uma rajada, o prazo normal de 80 ms continua valendo. Não há confirmação de imagem sem desenho nem prorrogação de uma prova de rota. Três casos falharam na versão anterior. Após a mudança, os sete novos cenários passaram, junto com os demais testes focados, formando 444 aprovações, além da verificação de tipos. Um revisor independente conferiu os prazos de recuo, a ordem e o envio das confirmações.

A pedido do usuário, esta rodada se concentra em uma versão para teste. As medições finais de retorno abaixo verificam os dois cenários de reprodução prioritários. Uma execução de cada cenário não substitui a matriz completa de repetições prevista para qualificação de desempenho. O relatório conserva os resultados anteriores, inclusive amostras reprovadas e inconclusivas.

### Validação dos dois receptores com o player 979047b

App `eee87bd51fcdce1b8201db24b00c557f14fb27c5`, player `979047b649fe1b598cbc3a445775496333367760`, executável de bancada otimizado `435098311af803665dc2ec785572847cc2127fd80f2fda21d4dfb1fcdc6154ff`. Os cenários mantiveram a conexão direta por receptor. Os limites foram aplicados no simulador de B. O executável de distribuição e o de bancada têm o mesmo código de produto, mas testes, rastreio e geradores só fazem parte do segundo.

Em `final-hot100` os dois iniciaram em Full HD. Com a redução para 3,5 Mbps e 100 ms extras de ida e volta em B, a taxa exibida em A foi de 59,92 fps a 1080p e em B foi de 29,91 fps a 540p. A ficou em Full HD sem recuo. B voltou ao Full HD em 11,472 s após a retirada do limite. Manteve o perfil por 60,133 s, a 59,87 fps exibidos e com 37,5 ms de maior intervalo entre imagens nessa fase. O teste de retomada passou. Na queda brusca anterior houve um único intervalo de 283,1 ms em B, reprovando a meta estrita de continuidade de menos de 250 ms. O piloto de áudio interno avaliou os dois receptores como aprovados. O pico amostrado de reserva foi de 44 Mbps.

Em `final-cold60`, B entrou já limitado a 3,5 Mbps com 60 ms extras e descarte de um pacote a cada 100 durante a restrição. A exibiu 60,01 fps em 1080p e B exibiu 29,03 fps em 540p e decodificou 29,50 fps. B não mostrou imagens do perfil alto na entrada limitada. O Full HD foi exibido depois da liberação, mas a bancada registrou `peer-A-lost-FHD` antes de completar os 60 s. No fim da execução, o gerador sintético registrou uma pausa de 80 ms no quadro 8573. O receptor A passou 91,6 ms sem uma nova imagem completa antes do recuo. B recebeu uma imagem completa e a decodificou 65,7 ms após o último desenho. Os dois recuaram para o vídeo nativo, com intervalos visíveis de 173,6 e 158,0 ms. O resultado de retomada é reprovado e o piloto de áudio interrompido é inconclusivo. O registro evidencia uma interrupção na origem, sem permitir atribuir sua causa a um componente específico do Windows.

Em `final-cold60r`, com a mesma configuração, A exibiu 60,00 fps e B exibiu 29,15 fps, com 29,57 fps decodificados e sem nenhum quadro alto durante a limitação. O maior intervalo de B nessa fase foi 133,2 ms. Após liberar a conexão, B voltou ao Full HD em 16,626 s, manteve-o por 60,281 s e exibiu 59,21 fps. A manteve 59,94 fps sem recuo. A maior pausa nessa fase foi de 50,2 ms em B. Ambos os pilotos internos de áudio passaram. O pico amostrado de reserva foi novamente 44 Mbps. O resultado dessa repetição foi aprovado. A falha da primeira execução permanece no histórico.

### Verificações no GitHub

O [Check 110 do PR](https://github.com/lendasumida/keep-worker/actions/runs/49508932715) no player `979047b649fe1b598cbc3a445775496333367760` passou com 959 testes da suíte principal, 26 da suíte do app, 35 do publicador e 156 testes em navegadores. O teste de entrada em WebKit estreito e as regressões de congelamento foram executados em Linux.

O [Check 109 do push](https://github.com/lendasumida/keep-worker/actions/runs/49508924636) também passou nos quatro grupos, com as mesmas contagens. No histórico, o [Check 103](https://github.com/lendasumida/keep-worker/actions/runs/49496457304) e o [Check 104](https://github.com/lendasumida/keep-worker/actions/runs/49496464402) no mesmo commit anterior haviam discordado. Por isso os dois resultados foram conferidos separadamente antes de integrar o [PR 23](https://github.com/lendasumida/keep-worker/pull/23). O merge gerou [`140e17d`](https://github.com/lendasumida/keep-worker/commit/140e17d91329a77221b786845fd731fc86782753). A árvore Git da versão integrada e a do candidato testado são idênticas, com o identificador `c14dc7f0f26f50d2d4d58fd3eae6de7ea559b340`.

### Áudio e vídeo do gerador reservado

O [relatório A/V](keep-continuidade-av.json) contém os agregados de `av-real-2`. Foram usados o mesmo par `eee87bd` e `979047b`, a janela reservada de 1920 × 1080, a captura do áudio apenas do processo gerador, H.264 por hardware e dois receptores locais silenciosos. O gerador usou um sinal de 375 Hz, 180 identificadores de áudio e imagem e três janelas de 60 s. O simulador manteve B em 3,5 Mbps sem latência adicional. Não houve uso do microfone, de captura do monitor inteiro ou de sala pública. A primeira execução, `av-real-1`, encerrou com código 101 após 19,3 s sem relatório A/V. O filtro inicial de mensagens de erro não permitiu determinar a causa. A segunda execução, com o mesmo executável e uma melhoria apenas na coleta de eventuais diagnósticos do supervisor local, concluiu o protocolo. O resultado global do ensaio foi **reprovado**.

| Requisito | A, perfil principal | B, perfil leve |
| --- | --- | --- |
| Cadência exibida em cada minuto | 59,85 / 59,01 / 59,27 fps, aprovado | 29,94 / 29,91 / 30,01 fps, aprovado |
| Maior intervalo de áudio no receptor | 10 ms, aprovado | 10 ms, aprovado |
| Pares identificados | 180 de 180 | 180 de 180 |
| Desvio absoluto p95 / máximo entre som e imagem | 84,06 / 84,55 ms | 20,84 / 67,06 ms |
| Deriva do primeiro ao último par | 4,74 ms | 70,71 ms |
| Amplitude do desvio ao longo dos três minutos | 56,63 ms, reprovado | 87,89 ms, reprovado |
| Intervalo máximo de apresentação do transporte | 59 ms | 96 ms |
| Continuidade global de imagens distintas | Inconclusiva | Inconclusiva |
| Atraso captura até desenho | Inconclusivo | Inconclusivo |

A cadência por minuto considera imagens distintas. Não houve troca de perfil oposto nas seis janelas. O maior intervalo global entre imagens distintas ficou indisponível e o dos eventos de apresentação não resolve essa ausência. No áudio, o limite de 100 ms vale para uma lacuna individual. Há descontinuidades curtas. O ponto final da medição é o grafo de áudio silencioso do Edge com instante de saída estimado. Não houve validação acústica dos alto-falantes. A diferença entre áudio e vídeo ficou abaixo dos tetos de 100 ms para p95 e 200 ms para máximo. A variação excedeu 50 ms e precisa de outra etapa antes de afirmar sincronismo estável. A marcação do relógio da captura foi inválida, com 22 intervalos indicados e nenhuma associação de captura aceita. Isso impede inferir latência de ponta a ponta ou concluir que os dois espectadores ficaram sem imagens nesses intervalos. O pico amostrado de reserva foi 27,874 Mbps.

### Compatibilidade

Nos ensaios curtos `cross49` o emissor local usou o mesmo código de `eee87bd`, com as mensagens v1 emuladas ou as extensões atuais. A versão web antiga é `b98dbbe5df72b17005abc50662e7e69861d5c5d6` e a nova é `979047b649fe1b598cbc3a445775496333367760`. As quatro duplas chegaram ao perfil principal. As três combinações com pelo menos uma ponta antiga excederam o limite de continuidade de A na entrada, com máximos de 270,4 ms, 270,0 ms e 274,7 ms em `cross49-v1-old`, `cross49-new-old` e `cross49-v1-new`. Na combinação atual `cross49-new-new` os máximos foram 42,2 e 50,2 ms e a cadência exibida foi 59,94 fps nos dois receptores. A amostra de dez segundos verifica a negociação e o início. Não equivale a um teste prolongado do binário anterior.

### Índice dos ensaios

O [arquivo de medições](keep-continuidade-medicoes.json) reúne 228 execuções locais com dois receptores, incluindo pilotos de diagnóstico, controles negativos, revisões substituídas e tentativas que falharam. Cada registro inclui os identificadores do app e do player. Em `sources` há os nomes dos ensaios, 228 hashes dos logs, 228 hashes dos metadados e 221 hashes dos rastros de eventos disponíveis. O código de saída dos processos separa 155 encerramentos normais e 73 com erro. Na modalidade de referência o processo pode terminar normalmente e sinalizar uma falha de continuidade nos dados. Portanto, essas quantidades não constituem uma taxa de aprovação. Os registros 222 a 224 cobrem as duas situações finais de rede e a repetição. Os registros 225 a 228 são os controles de compatibilidade. Os testes de hardware, de navegador, unitários e A/V são relatados separadamente. O SHA-256 do arquivo de medições é `e8db5e60eac800db92e1e010cabff827ac46bee8d8826920c6063c230ca348ec`.

### Hardware e entrada de um receptor tardio

Em `p49-hw-0`, com NVIDIA H.264 Encoder MFT, o teste isolado de troca a 1080p60 passou. O primeiro minuto não foi medido nesse controle curto. Houve 60 quadros em 1,004 s e depois 30 em 1,004 s. A troca forçada para o perfil leve levou 61,62 ms e o retorno levou 16,91 ms.

O controle `p49-hw-1` esgotou 30 s depois do primeiro envio de perfil principal. O teste forçava o primeiro espectador, saudável e autorizado a receber apenas o perfil principal naquela rodada, a trocar para o perfil leve sem a concessão correspondente. O emissor recusava corretamente o quadro. A leitura do receptor saudável ficava sem resposta antes de consultar o receptor tardio. O [ajuste de teste](../../../app/src/rtc_quality_test.rs) em `53864c41a3ab75abca4090392b19cb66dc749ac0` concede 2.000 kbps ao primeiro espectador para a mudança forçada e identifica separadamente o limite de espera de cada receptor. A política real continua válida para o receptor tardio. Duas revisões independentes confirmaram o diagnóstico e o ajuste.

O ensaio corrigido `p49-hw-grant` passou em 3,73 s, com o primeiro receptor aceitando a sequência principal, leve, principal e carimbos RTP crescentes. O outro receptor, com H.264 nível 3.1, recebeu apenas o vídeo leve de 960 × 540 a 30 fps e nenhum pacote do principal incompatível. Essa execução precisou de uma segunda imagem-chave para a volta forçada do primeiro receptor, que levou 532,37 ms. É um tempo de troca da bancada, sem medição de pausa visível nesse controle. O código de distribuição do app continua idêntico ao de `eee87bd`.

### Validação final do código

A verificação estendida do Rust com `cargo clippy --lib --tests --features standby -- -D warnings` sinalizou duas construções de teste que não eram cobertas pela análise anterior. Em `880b7b221598a037330f02675b30401dcd8f9d8e` a inicialização da sonda passou a usar um literal e a verificação do sinal estéreo passou a comparar pares de amostras com tamanho conhecido. Formatação, Clippy estendido e os dois testes afetados passaram. Nenhum arquivo de distribuição do aplicativo foi alterado por esses ajustes.

Na `main` do player, a validação local `pnpm run check` passou, com 959 + 26 + 35 testes. No Linux isolado, com um processo e sem novas tentativas automáticas, a verificação adicional de entrada e capacidade no WebKit deu 11 aprovações em 12. Na execução que falhou, a entrada já tinha confirmado avanço de pacotes H.264, decodificações e no mínimo três desenhos reais. A linha 756 do teste de congelamento no segundo quadro não encontrou `data-startup-callbacks="2"` e houve um erro na página. O teste segura a primeira chamada do observador e introduz a parada sintética depois da entrada. Se o observador encerrou nesse intervalo, a própria simulação falha ao tentar obter a segunda chamada. A revisão independente considerou essa hipótese consistente com o resultado. A mensagem da exceção original não foi coletada, portanto a causa específica da falha local continua aberta.

O [Check 111 da main](https://github.com/lendasumida/keep-worker/actions/runs/49510952339) passou em `140e17d91329a77221b786845fd731fc86782753`, com 959 + 26 testes Vitest, 35 de publicação e 156 de navegador. A regressão do segundo quadro e os dois cenários reais de controle de qualidade em tela estreita passaram no WebKit. Os resultados locais e oficiais estão registrados separadamente. Não houve validação em um iPhone ou no Safari físico.

## Publicação, verificação e reversão

O comando oficial `pnpm.cmd run deploy --confirmar 140e17d91329a77221b786845fd731fc86782753` conferiu a árvore limpa, a correspondência com a `main` do GitHub e a aprovação da verificação do commit. A Cloudflare publicou a versão `297e508d-eb79-4ff3-9591-aeeb77f2dd19` em 15/12/2026. Em duas leituras externas do HTML e dos módulos da sala, às 06h54min54s e 06h55min37s de Brasília, os arquivos abaixo eram idênticos aos locais. A verificação não abriu uma sessão de espectador.

| Arquivo | Bytes | SHA-256 público e local |
| --- | ---: | --- |
| `s._id-CNeqxA37.js` | 378 | `b521b84753161fe4414b38be304ed831baa2dc535200b763293db2b8054d10bb` |
| `s._id-DUdYMJu2.js` | 86.756 | `82a62f42195fcbc33a5838e79b2c2d1be1075fbe37058fa1726d2c0817624e76` |

Para testar, feche o Keep antigo, abra a cópia de `dist/keep-continuidade`, transmita uma fonte com movimento em 1080p60 e recarregue a página nos dois receptores. Escolha Automática e mantenha a aba visível. Para uma sala sem anúncio no Discord, desative Avisar no chat antes de iniciar. Para voltar ao app anterior, feche a cópia nova e use `dist/keep-rota-revisada/Keep.exe`. Se necessário, reverta o player pelo fluxo de PR e valide novamente a versão publicada. Nenhum executável foi publicado no GitHub.

### Segunda etapa

Preservar a medição com falhas e levar para a próxima rodada a redução da pausa na queda abrupta, a identificação das pausas do gerador, o sincronismo A/V, a validação do relógio da captura e a estabilização da simulação do segundo quadro. A versão entregue é para avaliação de uso real com qualidade independente. A validação prolongada de todos os perfis e a medição física de ponta a ponta permanecem abertas.
