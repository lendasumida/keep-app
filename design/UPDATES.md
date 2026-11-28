# Atualizações do Keep

A partir da 0.1.4, o Keep é um único `keep-portable.exe`. Ele consulta a Release estável ao abrir ou ao clicar em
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

- Somente o executável em uso é substituído, mesmo que tenha sido renomeado, com backup
  em `.keep-update/previous.exe` ao lado dele. `%APPDATA%\Keep` não é alterada.
- Um auxiliar PowerShell aguarda o processo pai encerrar; a nova interface precisa
  confirmar a abertura em até 45 segundos. Se isso falhar, o auxiliar tenta restaurar e
  reabrir a versão anterior.
- A pasta `.keep-update` é temporária e impede duas tentativas concorrentes. Se uma queda
  de energia a deixar para trás, feche o Keep e confira `previous.exe` antes de removê-la.
- São necessários espaço e permissão de escrita na pasta do app. Políticas que
  bloqueiam PowerShell podem exigir atualização manual.
- Downloads são limitados a 128 MiB. Falhas na preparação não fecham o app; o erro é
  apresentado na interface.

## Validação antes de publicar

Os testes automáticos exercitam o auxiliar com executáveis mínimos (troca e recuperação).
Em mudanças no atualizador, valide também no Windows: caminho com espaços e acentos,
pendrive, rede interrompida, assinatura inválida, pasta sem escrita e transmissão ou
login em andamento.

Versões anteriores à 0.1.4 procuram o instalador ou o ZIP e não conseguem se atualizar
para este formato: baixe o `keep-portable.exe` manualmente uma vez.
