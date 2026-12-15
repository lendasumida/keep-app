# Keep — recuperação do perfil leve após perdas

## Objetivo

Evitar que oscilações curtas deixem o espectador do leve só com áudio por dezenas de segundos. Na live do candidato `389BBDCC`, as sete pausas tiveram duas leituras de perda acima de 10%. O congelamento e a reconexão automática foram relatados no Wi-Fi do celular. O emissor registrou uma pausa de 22 segundos antes de uma conexão fechar, sem demonstrar o motivo do fechamento.

## Abordagens

- **Escolhida:** tolerar uma leitura ruim a mais no leve e encurtar a espera individual. Um enlace realmente congestionado pode receber carga por mais um ciclo e solicitar mais quadros-chave nas retomadas.
- **Alternativa:** reduzir a taxa do encoder leve por causa de um único espectador. Como o fluxo é compartilhado, a redução prejudicaria também conexões saudáveis. Manter a adaptação coletiva existente.

## Regras

Proponho três leituras consecutivas de perda **acima de 10%** no leve, uma por ciclo de feedback, em vez de duas. Manter a suspeita desde o primeiro sinal, a validade das amostras, o bloqueio de promoção e a proteção por dois ciclos de fila cheia. Uma estimativa de banda baixa sozinha continua sem pausar o leve. Esta regra substitui apenas o limiar de perda do [desenho anterior](2026-12-13-keep-continuidade-leve-design.md).

Após falha individual do leve, aguardar **1, 2, 3 e depois 5 segundos** entre a decisão de pausar e a elegibilidade para nova tentativa. Manter o áudio e retomar com quadro-chave se houver vaga, sem reiniciar a conexão. Uma recuperação estável reinicia a sequência. O limite de 5 s é da espera programada; o ciclo de decisão, o orçamento e a chegada do quadro-chave também influem no tempo até a imagem.

Preservar a queda do principal com duas perdas e sua espera de 5/10/20/30 s quando não há leve disponível. Continuam valendo H.264, até dois encoders, 32.000 kbps por sala e 8.000 por cópia TURN ou de rota incerta. Não mudar o site, servidor, `/share`, `bitrate-upload` ou o Full HD experimental.

## Aceite

Usar tempo controlado para testar perda transitória e persistente, ausência de feedback, fila cheia, retomadas repetidas, recuperação estável e o principal. Conferir em pares locais que o vídeo saudável continua, o áudio avança e o afetado volta por quadro-chave. Preservar a referência `389BBDCC` e produzir um candidato separado, sem commits. Live e navegador exigem nova autorização. Investigar a reconexão do celular separadamente se persistir.
