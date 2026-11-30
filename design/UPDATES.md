# Atualizações do Keep

A partir da 0.1.4, o Keep é um único `keep-portable.exe`. Ele consulta a Release estável ao abrir ou ao clicar em
**Verificar atualizações**. A instalação requer um clique em **Atualizar e reiniciar**.
Transmissões e login nunca são encerrados automaticamente para atualizar.

O pacote só é aplicado após validar `update.json` com `update.sig` (Ed25519) e conferir
o SHA-256 do pacote. A chave pública é fixada no build, não baixada do servidor.
Essa assinatura protege o atualizador; não é Authenticode e não remove o SmartScreen.

## Configuração única, antes da primeira publicação

1. Em um terminal privado, na pasta `app`, execute
   `cargo run --example sign_update -- keygen`. Não coloque a saída em issue, commit
   nem conversa.
2. Guarde a chave privada como descrito em **Guarda da chave**.
3. No GitHub, em **Settings → Secrets and variables → Actions → Variables**, cadastre
   `KEEP_UPDATE_PUBLIC_KEY` com o valor público.
4. Crie o ambiente `publicacao` como descrito abaixo e cadastre nele a chave privada.
5. Mantenha essa chave entre versões. Trocá-la sem uma versão de transição impede
   os clientes existentes de verificar os novos pacotes.

## Ambiente `publicacao`

Em **Settings → Environments → publicacao**:

- **Required reviewers:** o dono do repositório. Sem isso a publicação não espera
  ninguém.
- **Allow administrators to bypass configured protection rules:** desmarcado.
- **Deployment branches and tags:** só tags `v*`.
- **Environment secrets:** `KEEP_UPDATE_SIGNING_KEY` com a chave privada. Não deixe um
  segredo de repositório com o mesmo nome: qualquer workflow poderia lê-lo.

Configure o ambiente **antes** de enviar um workflow que o cite: um ambiente
inexistente é criado sozinho, sem proteção.

## Publicar

Ao enviar uma tag `vX.Y.Z`, o GitHub testa, compila e **para esperando aprovação**.
Abra a execução em **Actions**, confira a versão e o commit e use **Review deployments
→ publicacao → Approve**. Só então a chave é liberada, a atualização é assinada e a
Release é criada. A ferramenta de assinatura é compilada antes, num passo sem a chave.

A aprovação evita publicações por engano. Ela não protege contra quem tiver acesso à
conta do GitHub, que pode aprovar ou mudar o ambiente.

## Guarda da chave

Sem a chave privada, quem já usa o Keep deixa de receber atualizações. Com ela e acesso
às Releases, outra pessoa conseguiria enviar um programa a essas pessoas.

- Guarde em dois lugares: um gerenciador de senhas e uma cópia fora do computador (por
  exemplo, um pendrive guardado).
- Não deixe o arquivo na pasta de trabalho, em pasta sincronizada, em conversa, e-mail
  ou repositório. Ferramentas e assistentes que trabalham na pasta podem lê-lo.
- Antes de apagar o arquivo, abra as duas cópias e confira que estão completas.
- O GitHub não mostra de volta um segredo cadastrado: ele não serve de cópia.

O workflow recusa publicar tags sem a chave pública, e a ferramenta de assinatura
recusa uma chave privada que não corresponda a ela. Pull requests nunca recebem a chave
privada.

## Aplicação e recuperação

O próprio Keep faz a troca, sem scripts nem processos ocultos:

1. grava o download conferido em `.keep-update/`, ao lado do executável;
2. renomeia o executável aberto para `.keep-update/previous.exe` (o Windows permite) e
   põe o novo no lugar, com o mesmo nome que o arquivo tinha;
3. abre a versão nova com `--keep-update-ack` e espera até 45 segundos pela confirmação;
4. com a confirmação, o processo antigo fecha e a versão nova apaga a pasta; sem ela,
   a versão anterior volta ao lugar e continua aberta, mostrando o erro.

- Um arquivo de trava impede que outra janela apague uma atualização em andamento.
  Sobras de tentativas interrompidas são limpas ao abrir o app.
- Se uma queda de energia acontecer entre as duas renomeações, abra
  `.keep-update/previous.exe` e copie-o de volta.
- São necessários espaço e permissão de escrita na pasta do app. `%APPDATA%\Keep` não é
  alterada.
- Downloads são limitados a 128 MiB. Falhas na preparação não fecham o app.

A 0.1.4 ainda usa um script do PowerShell para chegar à versão seguinte; a confirmação
continua compatível com ele.
## Validação antes de publicar

Os testes automáticos trocam um executável em uso por programas mínimos (sucesso, versão
nova que falha ou trava, arquivo inválido e atualização concorrente).
Em mudanças no atualizador, valide também no Windows: caminho com espaços e acentos,
pendrive, rede interrompida, assinatura inválida, pasta sem escrita e transmissão ou
login em andamento.

Versões anteriores à 0.1.4 procuram o instalador ou o ZIP e não conseguem se atualizar
para este formato: baixe o `keep-portable.exe` manualmente uma vez.
