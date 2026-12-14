# Keep — fluidez e nitidez em filmes e movimento

Proposta para `ajustes-interface`, sem commit. Objetivo: reduzir blocos e pausas sem perder a fluidez do principal onde há banda. O `/share` serve de referência visual. Manter captura compartilhada, dois encoders de hardware sob demanda (principal sempre ativo durante transmissão, leve sob demanda), áudio e orçamento de vídeo de 32 Mbps.

## Abordagens

Otimizar só o encoder deixa intactas pausas do transporte. A proposta combina transporte, controle de taxa e testes do H.264 atual. Adiar AV1 e o classificador de cenas: movimento não identifica a cadência original do filme, e oscilar entre formatos pode piorar a experiência. A preferência aceita pelo usuário é preservar nitidez quando a adaptação por conteúdo acrescentar risco.

## Comportamento

- Principal na resolução e FPS escolhidos, inclusive 1080p60. Imagem parada não muda a cadência. Se apenas um espectador tem dificuldade, usar o leve existente (até 540p30) para ele. Se faltar banda sustentada para o próprio principal, priorizar 1080p30 antes de considerar reduzir resolução. Preservar configurações de até 30 FPS. Não adicionar terceira qualidade nem redimensionamento automático do principal.
- Calibrar os limites de redução e retorno por resolução e FPS com medições. Usar janelas distintas para queda e recuperação. Testar filmes a 24/30 FPS e cenas a 60 FPS; 30 FPS não garante reprodução uniforme de 24 FPS. Não inferir FPS da fonte por movimento.
- Cada amostra nova de perda pode cortar o bitrate uma vez; histórico recente pode impedir aumento, sem repetir cortes. Manter resposta a congestionamento persistente, limites TURN e orçamento agregado. Separar fila individual cheia de pressão na captura compartilhada.
- Durante a troca, manter o perfil atual enquanto houver capacidade. Preparar o destino com IDR, SPS e PPS válidos, respeitar geração, teto confirmado e relógio RTP crescente. Tratar IDR atrasado sem bloquear o perfil atual por 650 ms nem ficar tentando indefinidamente. Se a fila realmente perder referências, aguardar IDR válido. Agrupar pedidos repetidos por espectador/perfil e preservar recuperação de perda local e entrada de novos espectadores.
- Comparar ajustes de hardware em baixa latência, um por vez e à mesma taxa real. Baseline é referência. High só em experimento separado se encoder, SDP, SPS e todos os receptores das duas qualidades forem compatíveis, inclusive entradas tardias. Sem estratégia segura para clientes mistos, manter Baseline. Conferir também nível H.264 anunciado versus fluxo real.

## Evidência e aceite

- [ ] Registrar referência antes das alterações: repetir clipes conhecidos com legendas, cenas escuras, panorâmicas e partículas. Comparar origem, app atual, candidato e `/share`, registrando codec efetivo, resolução, taxa e FPS recebidos.
- [ ] Testes determinísticos: perda isolada versus persistente, queda e retorno sem oscilação, fila cheia, IDR atrasado, troca nos dois sentidos com SSRC preservado, espectador saudável independente e recuperação após descarte.
- [ ] Exigir zero pausas deliberadas por reserva de fila, sem regressão de FPS recebido, pausas acima de 100 ms, sincronismo A/V ou latência em rede estável. Medir intervalos de apresentação, descartes, IDRs, CPU/GPU e upload. Comparar quadros alinhados à fonte e avaliar blocos, legendas e detalhe em movimento. Descartar ajustes sem benefício demonstrável.
- [ ] Formatação, Clippy, suíte Rust, testes dos encoders e revisão por subagentes. Live de 30 min com 3–4 espectadores, um degradado e depois recuperado, Chromium e Firefox móvel. Registrar lacunas quando o dispositivo não estiver disponível.

O executor define limites experimentais, instrumentação e estrutura interna. Validar cada etapa isoladamente e reverter apenas o ajuste que regredir. Sem alterações no `/share` ou na branch `bitrate-upload`.
