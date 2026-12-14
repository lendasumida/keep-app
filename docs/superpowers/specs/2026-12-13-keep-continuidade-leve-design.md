# Keep — continuidade do perfil leve

## Objetivo e evidência

Manter o vídeo leve de quem tem vaga quando o único sinal negativo é a estimativa de banda do navegador (REMB). Na segunda live T84, a cópia 5 voltou à pausa um segundo após cada uma das dez retomadas. Nenhuma das 15 amostras de perda disponíveis indicou perda e a fila não encheu. Houve também pausas com perda alta em outra conexão. São contadores do emissor; eles não apontam o aparelho nem medem FPS decodificado.

## Abordagens

- **Escolha do usuário: continuar no leve.** Uma estimativa baixa continua sendo sinal de cautela e impede promoção enquanto houver suspeita. Sozinha não pausa o leve. Uma conexão realmente limitada pode consumir sua cota por mais tempo antes de aparecer outro sinal.
- **Alternativa: contar estimativas em segundos distintos.** Evitaria decisões precipitadas dentro de um ciclo, mas ainda permitiria pausas repetidas sem perda ou fila cheia.

## Regra e limites

Esta decisão substitui apenas o gatilho de pausa por taxa baixa no leve da [política de prioridade](2026-12-12-keep-prioridade-principal-design.md). Separar suspeita de falha no julgamento por espectador. Preservar o tratamento de estimativas ausentes, a exigência de recuperação para promoção e o isolamento de sinais individuais. Não usar o envio contínuo como prova de capacidade.

Manter a pausa por duas leituras consecutivas de perda acima de 10% ou dois ciclos consecutivos de fila cheia, com áudio ativo e retomada por quadro-chave após a espera normal. Preservar os critérios do principal, a proteção de espectadores saudáveis, a pressão coletiva, as reservas, o vencimento de empréstimos, os limites de banda e a compatibilidade H.264. A regra não garante uma vaga sem orçamento. O Full HD experimental permanece isolado.

## Validação proposta

- Reproduzir localmente com dois receptores controlados: estimativas baixas em lote e por vários ciclos, inclusive após uma retomada, perda zero e fila livre. Exigir progresso do vídeo leve e áudio, sem nova pausa por taxa, promoção indevida ou prejuízo ao receptor saudável.
- Confirmar separadamente queda do principal por taxa, pausas reais por perda ou fila cheia, retorno, orçamento insuficiente e fim de empréstimo. Usar cenários inspirados na live, pois o registro não contém cada REMB.
- Validar em ambiente local isolado, mantendo a T84 como referência. Uma nova live ou rodada de navegador depende de autorização específica. Sem commits.
