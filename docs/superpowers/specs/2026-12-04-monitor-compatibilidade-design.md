# Captura de monitor em modo de compatibilidade

O Keep oferecerá um modo opcional de captura de monitor por DXGI Desktop Duplication para testar configurações em que a captura atual interfere com um jogo. A opção não inicia uma sessão de Windows Graphics Capture e, por isso, não pede a borda dessa sessão. DXGI pode fornecer o ponteiro separado; nesse caso o Keep o desenha no vídeo sem alterar o ponteiro local.

O método atual continua sendo o padrão, inclusive para configurações existentes. A preferência vale exclusivamente para monitores. Uma janela selecionada continua sendo capturada como janela, inclusive em caso de erro. Se o método alternativo não estiver disponível, o Keep indica o problema em vez de trocar de método ou de monitor por conta própria.

O modo alternativo exige que o Windows informe uma identificação única para o monitor. A troca de fonte só é confirmada depois de obter e converter o primeiro quadro. Se o acesso à saída for interrompido, o aplicativo transmite preto enquanto espera a mesma saída verificada. Se a reconexão mudar o identificador temporário da saída, é possível selecioná-la novamente.

**Abordagens:** manter o método atual e só orientar a pessoa teria pouco risco, mas não disponibilizaria outra captura no Windows 10. Tornar DXGI o padrão afetaria todos os usuários e poderia tirar suporte de saídas em outros adaptadores. A opção explícita para monitores, aprovada pelo usuário, preserva o padrão e permite comparar os dois métodos.

O recorte do cursor, a orientação da tela e a seleção da saída são verificáveis localmente. A eliminação do teto de FPS e do desaparecimento do cursor local no LoL ainda precisa ser confirmada no computador Windows 10 afetado.
