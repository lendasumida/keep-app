# T9 — dupla em redes distintas

Escolha aprovada: PC do amigo (Chrome/Edge, dados H.264 1080p60) e Android no 4G (Chrome, RTP 540p30). Uma origem sintética, áudio Opus silenciado, mesmas três janelas comuns e critérios da T8. A página separada usa um Quick Tunnel HTTPS temporário da Cloudflare para página e sinalização. O vídeo não passa pelo túnel. Sem alteração do Keep estável, site ou servidor.

Preparar agora, sem publicar. Ao confirmar disponibilidade, o operador local mostra dois convites aleatórios descartáveis. Só o clique consome o convite; a chave fica no fragmento, removido da barra, e segue no primeiro quadro WSS. A partir da rodada 11, pareamento limitado a seis minutos desde a confirmação do painel visível (pedido de pelo menos cinco minutos), mídia a 270 s. Sem confirmação de ambos não se inicia captura. Acesso apenas a módulos fixos e aos dois papéis. Encerrar na saída, expiração ou falha, sem armazenar links, SDP, endereços, mídia ou dados pessoais.

STUN apenas; sinalizar um candidato reflexivo IPv4 público UDP por ponta. Vincular a rota do Host aos dois candidatos, ao par selecionado, geração e desafio de 1,5 s. No navegador a porta local antes do NAT pode diferir da mapeada; verificar a identidade local e o destino sinalizado, sem aceitar relay. Rota incerta, mudança, perda da aba ou evidência insuficiente: inconclusiva. Resultados autorrelatados por receptores cooperativos; não autenticam rede física.

### Ajuste aprovado após a terceira rodada — abordagens

Recusar todo destino `prflx` no Chrome também impede a prova quando apenas a classificação difere. Aceitá-lo sem comparação não comprova o destino. Escolha: na T9, permitir `prflx` observado pelo navegador somente com endereço e porta UDP idênticos ao `srflx` público anunciado. Fixar o tipo observado durante a sessão, inclusive nas releituras. Manter o Host, a sinalização, os limites e os critérios da T8. Testar offline antes de repetir uma vez com os participantes.

### Expiração durante a medição — correção offline

Aumentar a validade permitiria usar prova velha. Em vez disso, manter os 1,5 s desde a emissão e corrigir a espera entre desafios na T9: renovar cada receptor a partir de 500 ms da emissão anterior, somente após a resposta validada. Preservar um único desafio pendente por receptor e a prova especial de saída. Distinguir expiração, estado de transporte, geração e releitura no navegador; registrar a etapa do emissor, contagens e tempos relativos mesmo quando não chega um `stop`. Sem nova publicação. A causa específica da quinta rodada permanece desconhecida.

### Rajadas no PC — correção local após a sexta rodada

Em vez de aumentar o limite de quatro entradas do decoder ou descartar deltas H.264, reter a próxima unidade comprimida completa na fila já limitada da T9 enquanto não houver vaga. Retomar pela saída do decoder ou redução da fila interna, preservando ordem, PTS, compensação A/V, limites de 12 quadros, 8 MiB e 200 ms e confirmação apenas após desenho. Cancelar ao perder a cadeia ou encerrar. Identificar por códigos fechados as recusas do vídeo, sem gravar mídia ou erros livres. Testar sem participantes ou túnel. A mensagem da sexta rodada não identifica sozinha a causa.

### Entrada após a sétima rodada — correção e revisão offline

Só mudar a mensagem não resolve o abandono invisível; repetir a sessão poderia reutilizar a chave. Na T9, recuperar uma falha transitória de carga do módulo ou de abertura do WSS somente antes do primeiro envio. Preservar o gesto, o áudio obrigatório, o prazo global e os dois `ready`. Se a preparação falhar, informar a categoria no próprio `start` autenticado, que encerra sem parear. Sem WSS, identificar a falha na própria página. Separar preparação, sinalização e criação da conexão. Revisar a entrada e testar os dois papéis sem publicar.

### Diagnóstico parcial aprovado após a oitava rodada

Guardar métricas durante a execução: coletar só no `stop` perde a série se a conexão cair. Usar as provas já existentes e o último `stop` sem criar novos desafios. Registrar por papel FPS decodificados e apresentados pelo navegador, descartes, pausas inclusive em curso e atrasos disponíveis. Distinguir encerramento solicitado pelo emissor, troca de época, fechamento, erro e recusa local. Registrar o estado do emissor antes da limpeza, sem inferir o motivo quando ausente. Somente categorias e números limitados, sem PTS, identificadores ou dados de rede. Séries parciais não entram no veredito nem representam saída física do monitor. Trabalho local, sem iniciar rodada.

### Contador do Android após a nona rodada

Corrigir a identificação de apresentações distintas na T9 leve. `mediaTime` constante ou regressivo pode travar a contagem; `framesDecoded` e saltos do contador do compositor não provam apresentações individuais. Usar em cada callback de vídeo o número já lido no cabeçalho sintético para o sincronismo. Uma imagem nova comprovada vale uma apresentação, sem interpolar. Preservar a mesma identidade nas janelas e no diagnóstico, sem exportar números de origem. Distinguir ausência de callbacks, relógio estagnado, dimensões inesperadas, repetição e leitura ambígua. Sem evidência suficiente, manter inconclusiva. Preservar a T8, a transmissão e as regras de aceite. A causa exata no aparelho exige nova evidência.

### Primeira prova após a décima rodada

Em vez de aceitar `in-progress` ou estender o prazo, permitir uma única releitura após 110 ms, limitada a 220 ms e ao prazo original de 1,5 s. Só na T9 e com par nomeado, transporte, endpoints diretos e contadores verificáveis. A primeira leitura pendente não vincula nem envia prova. Exigir `succeeded`, o mesmo par, uma leitura mais nova e uma resposta adicional, sem regressão de contadores. O Host permanece responsável por confirmar o desafio desde sua emissão. Preservar T8, renovações e saída. Preparação offline.

### Interrupção do principal após as rodadas 11 e 12

O usuário pediu revisão e correção e relatou um download concorrente. A interferência é plausível, mas os dados não identificam a origem do atraso. O leve só é convidado a negociar depois de cinco segundos de progresso no PC. A perda da sinalização no Android antes disso não diagnostica a rede móvel.

**Abordagens.** Aumentar indiscriminadamente o prazo ou aceitar todo ACK como sinal de saúde encobre congestionamento real. Só exibir outro texto não evita o corte. Na T9, medir separadamente a idade total de confirmação e o tempo sem progresso em dia, no relógio do emissor. Para cada quadro em movimento contar a espera desde o próprio quadro ou a última confirmação em dia na mesma rodada de atraso, o que for posterior. Só um desenho validado por época, sequência e PTS, confirmado em até 250 ms, renova essa referência; uma rajada de confirmações velhas não a renova. Preservar a pior espera do lote, o controle da fila, a recuperação por IDR, o corte por duas ocorrências em 5 s e por 2 s sem progresso. Manter os critérios de medição no receptor, o comportamento local, orçamento e prova de rota.

Registrar apenas picos e contagens limitados por origem do atraso. Comunicar o encerramento aos dois navegadores com códigos fechados mesmo quando o leve ainda aguarda a oferta, conservando a primeira falha. Revisar admissão, pareamento, vídeo, áudio, rota, saída e decisão final. Ensaiar offline; validar em aparelhos reais só após nova confirmação, com download pausado.

**Decisões da revisão.** Antes de descartar quadros pulados por um ACK, contabilizar a espera vencida da mesma rodada. Para o corte de 2 s, medir da confirmação anterior à primeira do lote, entre confirmações e da última até agora. Descartar deltas enquanto se aguarda o primeiro IDR não inicia uma espera do escritor.

O coordenador continua processando o áudio e as provas durante a aplicação do candidato remoto. A validade da prova anterior também limita a espera de saída. Falha de entrada só é comunicada a convites autenticados. A página só anuncia a conclusão após o aceite do relatório pelo emissor. O encerramento do emissor independe de resposta do PC; o aviso e a última parcial filtrada têm juntos até 750 ms. A espera pela thread do driver é separada e limitada a 5 s.

O operador da T9 já exigia os pisos de 57 e 28,5 FPS tanto na decodificação quanto na apresentação. Aplicar essa regra também nos dois coletores remotos; a T8 continua informando a apresentação separadamente. Manter os três resumos se a ausência de progresso do áudio foi medida. Ausência de evidência continua inconclusiva. `senderAudio` resume recusas na entrada da fila, blocos vencidos e erros de escrita da sala, sem atribuir a falha a um dos dispositivos.

### Rodada 13 — continuidade e medição da dupla

Movimento contínuo com engasgos curtos no Android; o navegador recebeu imagens, mas nenhuma das 6.079 leituras identificou o padrão. O PC teve pausas durante recuperação, sem observação visual e com um jogo aberto. A rodada não isola o efeito do jogo, da rede ou do decodificador. A T9 deve medir esses problemas sem esconder intervalos ruins.

**Abordagem.** Observar a origem, o envio e a recepção com contadores numéricos, corrigir os gargalos reproduzíveis e conservar a comprovação por imagem e por pulso. Aumentar filas eleva a latência; contar saltos do compositor ou substituir um flash perdido por um vizinho falseia a prova. Só a T9 usa as novas decisões. Medir três janelas comuns de ≥60 s, ≥57 e ≥28,5 FPS, pausas <250 ms e lacunas de áudio <100 ms. Exigir todos os pares A/V, pelo menos 180 por receptor, p95 ≤100 ms, máximo ≤200 ms e variação ≤50 ms. Encerrar a última janela com margem para as duas bordas de 400 ms, sem selecionar amostras por resultado e sem ampliar o prazo da sessão.

Verificar com sinais sintéticos locais, simular falhas e revisar com subagentes. Comparar em aparelhos reais com e sem jogo apenas após confirmação para cada sessão; mesma dupla, 4G, páginas visíveis, áudio silenciado e downloads pausados. Sem alterar o produto ou guardar imagens, áudio, mensagens de sinalização ou identificadores da conexão.

**Decisões da revisão pós-rodada 13.** O emissor conta os flashes capturados desde o segundo recibo inicial. Espera 182 antes de encerrar a terceira janela, com limite de 75 s nessa janela. Fixa a primeira e a última referência pelas margens de 400 ms no relógio de captura e manda o mesmo intervalo aos dois receptores. A chegada do aviso não escolhe quais pares avaliar. Se faltar uma referência obrigatória, a coleta fica inconclusiva mesmo que sobrem 180 pares.

No Android, ler a faixa superior de 960×48, conferir o número nas várias linhas, a fase do flash e a posição da barra móvel. Limitar o avanço pelo instante do `ready`, anterior à captura. Após um avanço inesperado, só retomar na segunda imagem consecutiva coerente, sem recuperar retroativamente uma apresentação ou uma borda. Até o primeiro callback, as estatísticas de vídeo das provas de rota alimentam só o diagnóstico.

No principal, priorizar a chave independente e ordenar as unidades de vídeo por sequência. Sem pressão, uma posição ausente pode esperar até 12 ms pelo primeiro fragmento. A remontagem mantém quatro posições e 100 ms por unidade. A perda de um sucessor não deve interromper a escrita, montagem ou apresentação da chave. Para o primeiro IDR de recuperação, limitar a espera calibrada a 200 ms desde o último desenho se o quadro já estiver pronto. Só o desenho efetivo produz confirmação.

Registrar no receptor somente número e PTS de até quatro posições descartadas, sem invalidar em bloco as lacunas e os sucessores ainda válidos. Uma chave iniciada cancela a repetição do pedido anterior; se a própria chave vencer, pedir outra. Uma chave já na fila do emissor atende ao pedido. Em escrita, ela só pode dispensar o pedido enquanto não transcorreram 100 ms desde o primeiro envio, pois depois disso o receptor pode tê-la abandonado.
