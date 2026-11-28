# Atualizações do Keep

A partir da 0.1.3, o Keep consulta a Release estável ao abrir ou ao clicar em
**Verificar atualizações**. A instalação requer um clique em **Atualizar e reiniciar**.
Transmissões e login nunca são encerrados automaticamente para atualizar.

O pacote só é aplicado após validar `update.json` com `update.sig` (Ed25519) e conferir
o SHA-256 do pacote. A chave pública é fixada no build, não baixada do servidor.
Essa assinatura protege o atualizador; não é Authenticode e não remove o SmartScreen.

## Configuração única, antes da primeira publicação

1. Em um terminal privado, na pasta `app`, execute
   `cargo run --example sign_update -- keygen`.
2. Guarde a chave privada num backup seguro. Não coloque a saída em issue, commit
   nem conversa pública.
3. No GitHub, **Settings → Secrets and variables → Actions**, cadastre:
   - Secret `KEEP_UPDATE_SIGNING_KEY`: valor privado gerado.
   - Variable `KEEP_UPDATE_PUBLIC_KEY`: valor público gerado.
4. Mantenha essa chave entre versões. Trocá-la sem uma versão de transição impede
   os clientes existentes de verificar os novos pacotes.

O workflow recusa publicar tags sem a chave pública e exige a chave privada para
assinar. Pull requests nunca recebem a chave privada.

## Aplicação e recuperação

- Instalado: o Inno Setup atualiza a mesma pasta; o auxiliar reabre o app.
- Portátil: somente `keep.exe` é substituído, com backup em `.keep-update/previous.exe`.
  `data/` e `portable.txt` não são alterados.
- Um auxiliar PowerShell aguarda o processo pai encerrar; a nova interface precisa
  confirmar a abertura em até 45 segundos. No portátil, se isso falhar, o auxiliar
  tenta restaurar e reabrir a versão anterior.
- O instalador não oferece rollback transacional: se falhar, mostra o erro e tenta
  reabrir o executável existente.
- A pasta `.keep-update` impede duas tentativas concorrentes. Se uma queda de energia
  deixar essa pasta para trás, feche o Keep e confira `previous.exe` antes de removê-la.
- São necessários espaço e permissão de escrita na pasta do app. Políticas que
  bloqueiam PowerShell podem exigir atualização manual.
- Downloads são limitados a 128 MiB. Espaço insuficiente aborta a preparação antes
  de fechar o app; o erro é apresentado na interface.

## Matriz de validação antes de publicar

Em VM Windows, preparar duas versões com a mesma chave e executar:

- instalação normal → atualizar → conferir versão, atalhos e desinstalador;
- portátil em disco e pendrive → atualizar → conferir `data/`, sessão e marcador;
- caminho com espaços, apóstrofos e acentos;
- interromper rede; pacote/hash/assinatura inválidos; disco cheio; pasta sem escrita;
- transmissão em andamento; login em andamento; dois processos atualizando;
- nova versão que encerra antes da confirmação → rollback do portátil;
- cancelamento/falha do instalador e recuperação após queda de energia.

Os testes unitários não substituem essa validação real. A 0.1.2 exige uma última
atualização manual para adquirir o novo atualizador.
