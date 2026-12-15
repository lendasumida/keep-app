# Keep — diagnóstico local de conexão e áudio em 1080p60

Desenho curto aprovado em 13/12. A referência de estabilidade é `47BDCFA5`: na quarta live houve envio de vídeo e áudio em 278/278 intervalos após o aviso da troca de Wi-Fi, com perda reportada zero. O usuário confirmou imagem fluida e áudio sem engasgos na rede melhor. Isso não comprova resolução ou cadência do receptor.

## Abordagens

- **Escolhida:** instrumentar a bancada B (DataChannel + WebCodecs) em simulações. Na [última T7](../plans/2026-12-12-keep-recuperacao-1080p60-resultados.md), 2.248 quadros foram desenhados antes da recusa `pair.state`. Houve 1.956 pacotes de áudio e zero em `totalSamplesReceived`. Não há informação suficiente para atribuir causa. O protótipo exige um receptor próprio e fica restrito ao laboratório.
- **Alternativa:** priorizar RTP nativo. Preserva o player atual, mas o Chromium respondeu nível 3.1 mesmo com oferta 4.2. Reabrir essa via apenas diante de uma nova hipótese verificável. Não contornar a capacidade negociada.

## Comportamento e aceite

Mostrar no relatório final o estado observado do par ICE selecionado, distinguindo estado padronizado, ausente, desconhecido e não inspecionado, e a etapa da leitura. Continuar recusando imediatamente a rota sem comprovação bilateral. Separar estatísticas RTP, progresso do processamento Web Audio, presença de sinal e identificação de pulsos, inclusive ao interromper antes de uma janela completa. Não inferir reprodução, FPS ou sincronismo desses contadores.

Testar com dados sintéticos, inclusive sinal ausente, pulsos inválidos e revalidação recusada. Preservar o silêncio na saída, as três janelas e os critérios de [aceite anteriores](2026-12-12-keep-recuperacao-1080p60-design.md). Não registrar mídia, SDP, endereços, portas, identificadores ou valores arbitrários. Sem alterações no produto, no site, `/share`, servidor ou `bitrate-upload`. Manter a branch sem commits, os executáveis de referência e o histórico. Navegador e live só com nova autorização específica.
