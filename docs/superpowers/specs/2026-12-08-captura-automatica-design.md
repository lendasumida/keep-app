# Captura de monitor automática

**Por quê:** a Compatibilidade resolveu o problema de quem usa Windows 10 (confirmado pelo dono do Keep). Ninguém deveria precisar saber disso nem escolher um botão na tela principal.

**Objetivo**

- Nova opção **Automático**, a inicial. Quando o Windows não permite desligar a borda amarela da captura (Windows 10), usa Compatibilidade; senão, Padrão.
- Os botões saem da tela principal. As Configurações oferecem Automático, Padrão e Compatibilidade, e dizem o que o automático usa neste PC.
- No automático, se a Compatibilidade não abrir, o Keep usa o Padrão.
- Escolha feita à mão é respeitada, sem troca de método.
- O `padrão` já gravado vira Automático (era gravado mesmo sem escolha). Quem gravou `compatibilidade` continua com ela.

**Fora do escopo:** mudar a captura de janelas; trocar de método com a live no ar.

**Abordagens:** remover a escolha deixa a tela mais limpa, mas um erro do automático só se resolveria com versão nova. Escolhida: automático com a opção guardada nas Configurações.

**Decisões da implementação**

- A detecção pergunta se `GraphicsCaptureSession.IsBorderRequired` existe, em vez de ler o número do Windows. Se a consulta falhar, vale o Padrão (o comportamento de antes).
- A preferência passa a ser gravada em `capture_method`. A chave antiga `monitor_capture` só é lida, e versões antigas não recusam o arquivo novo.
- Depois de uma perda do dispositivo de vídeo, uma live que estava em Compatibilidade volta em Compatibilidade, mesmo no automático: uma falha passageira não pode trazer a borda e o problema no jogo de volta.
