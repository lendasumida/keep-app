# T8 — confirmar a resposta ICE pendente

Continuação autorizada da [dupla](2026-12-13-keep-fhd-dupla-design.md): corrigir a interrupção observada em `1E435F68` e executar uma única nova rodada local de até cinco minutos. O Host e a negociação continuam os mesmos.

**Abordagem.** Rejeitar imediatamente uma leitura intermediária pode interromper uma conexão saudável. Aceitar `in-progress` ou ampliar a validade da prova enfraqueceria a verificação. Em vez disso, somente na dupla, obter uma nova leitura após 110 ms quando o par previamente comprovado estiver nomeado, sem mudança de identidade, com nova solicitação de consentimento e resposta pendente. Nenhuma prova ou amostra é aprovada durante a espera. Limite de 220 ms, dentro da validade original de 1,5 s. Exigir `succeeded`, resposta nova, estatística fresca e validação integral da mesma rota e geração. Sem segunda chance na primeira prova, em troca, falta de evidência, expiração ou nova pendência. Só publicar contagens e categorias.
