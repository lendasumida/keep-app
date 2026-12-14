# Keep — áudio padrão e diagnóstico de revalidação ICE

**Objetivo.** Incorporar na bancada a estratégia do ensaio isolado (p95 parcial de 20,62 ms em 59 pares), e identificar o que acompanha o estado `in-progress`. O ensaio não qualificou as três janelas.

**Abordagens.** Ajustar o buffer de áudio rendeu menos de 2 ms nas três tentativas. Fixar a imagem em 106 ms não acompanha o atraso de outra sessão. A estratégia escolhida mantém o áudio padrão e compensa só o vídeo. Para ICE, aguardar outra leitura após uma recusa poderia manter uma rota incerta; preferir diagnóstico da própria leitura e encerramento imediato.

**Desenho.** Remover o controle do alvo de áudio. Manter o elemento silenciado, as três observações no aquecimento e o cálculo da espera pela mediana final, entre 0 e 150 ms, sem ajustes na prova. Distinguir leituras incompletas e instáveis. Exigir cinco pares válidos, tolerar só uma ausência sonora em seis marcadores e decidir até 29 s. Preservar os critérios completos de A/V e 1080p60.

Na recusa `in-progress`, observar se o transporte, o par, os candidatos e o contador de trocas coincidem com a última prova, se a nomeação continua presente e se os contadores de verificações de conectividade e respostas avançaram. Relatar indisponibilidade explicitamente. Usar só categorias fechadas; não publicar valores brutos, identificadores ou dados da rota. O diagnóstico não comprova a causa, não renova autorização e não substitui as validações do navegador e do Host. Manter `succeeded` obrigatório e validade de 1,5 s.

Somente scripts da bancada e testes locais. Preservar o executável `EC8F045A`, a referência `47BDCFA5`, os controles e as evidências anteriores. `ajustes-interface` sem commits. Nenhuma alteração de produto, codecs, orçamentos, site ou servidor. Cada rodada no Chromium depende de autorização específica.
