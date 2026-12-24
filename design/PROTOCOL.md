# Protocolo entre o app, a página e o servidor

Descreve o que existe hoje. Não há negociação de versão: quem lê **ignora campos
desconhecidos**, e o servidor só pode acrescentar campos. Retirar, renomear ou mudar o tipo
de um campo quebra programas já instalados.

Os exemplos, todos com dados inventados, estão em `contracts/v1/`. Os dois repositórios
(app e servidor) guardam cópias iguais deste documento e dos exemplos, e cada um os confere
nos próprios testes. Origem: escritos em 30/11/2026 a partir do app `e23cf44`
(`keep-app`) e do servidor `c0d5330` (`keep-worker`).

## Quem fala com quem

| Parte | Fala com o servidor por |
|---|---|
| App (quem transmite) | HTTP em `/api/app/*` e `/api/ice`; WebSocket da sala e da lista de lives |
| Página (quem assiste ou transmite pelo navegador) | `/api/ice` e WebSocket da sala |

Imagem e som vão direto entre quem transmite e quem assiste (WebRTC), ou pela
retransmissão. O servidor só repassa as mensagens que combinam essa conexão.

## HTTP

Corpos em JSON. `Authorization: Bearer <token do Discord>` onde indicado.

| Rota | Pedido | Resposta (exemplo em `http.json`) |
|---|---|---|
| `GET /api/app/oauth` | — | `oauthSettings` |
| `POST /api/app/oauth` | `loginRequest` ou `refreshRequest` | `tokens` |
| `POST /api/app/rooms` (login) | `roomRequest` | `room` |
| `GET /api/ice?room=<sala>` | `x-peek-token` (quem transmite) ou `x-peek-pass` (quem assiste) | `iceOne`, `iceMany` |
| `GET /api/app/usage` (login) | — | `usage`, `usageMinimal`, `usageBlocked`, `usageOff` |
| `GET /api/app/report?days=1\|7\|31` (login, só o dono) | — | `report` |
| `GET /api/app/lives` (login) | WebSocket | veja “Lista de lives” |
| `GET /api/app/guilds` (login) | - | `guilds`; veja “Servidores” |
| `POST /api/app/guilds/{id}/request` (login, admin) | - | `{ "guild": … }` |
| `GET /api/app/guilds/{id}/channels` (login, admin) | - | `channels` |
| `PUT /api/app/guilds/{id}/announce` (login, admin) | `announceRequest` | `{ "guild": … }` |
| `PUT /api/app/guilds/{id}/cloudflare` (login, admin) | `cloudflareRequest` | `{ "guild": … }`; recusa `422` (`chooseAccount`) |
| `DELETE /api/app/guilds/{id}/cloudflare` (login, admin) | - | `{ "guild": … }` |
| `PUT /api/app/guilds/{id}/limit` (login, admin) | `limitRequest` | `{ "guild": … }` |
| `GET /api/app/guilds/{id}/usage` (login, admin) | - | `guildUsage` |
| `GET /api/app/guilds/{id}/report?days=1\|7\|31` (login, admin) | - | `report` |
| `DELETE /api/app/guilds/{id}` (login, admin) | - | `guildRemoved` |
| `GET /api/app/owner/guilds` (login, só o dono) | - | `ownerGuilds` |
| `POST /api/app/owner/guilds/{id}/{approve\|reject\|block\|unblock}` (login, só o dono) | - | `ownerDecision`; veja “Decisão do dono” |

Campos:

- `tokens`: `accessToken` e `user` (`id`, `name`) obrigatórios; `refreshToken` pode faltar;
  `expiresIn` em segundos (0 se o Discord não disser); `user.avatarUrl` pode faltar.
- `roomRequest`: `guildId` (o servidor onde transmitir), `listed` (aparecer na lista) e
  `announce` (aviso no canal do servidor); `listed` e `announce` que faltarem, ou um corpo
  ilegível, valem `true`. O servidor precisa estar aprovado (`guild-not-approved`) e ter canal
  de aviso (`guild-not-configured`, mesmo com `announce` `false`), e a pessoa precisa ser
  membro dele, sem regras pendentes nem castigo; se o bot não estiver mais lá, `bot-missing`.
  Sem `guildId` vale o caminho obsoleto (`roomRequestLegacy`; veja "Compatibilidade").
- `room`: `roomId` (6 a 16 letras minúsculas ou números), `token` (chave de quem
  transmite), `roomUrl`, `hostName`; `avatarUrl` pode faltar e o app não o lê.
- `iceServers[].urls`: um texto ou uma lista. `username` e `credential` só no TURN.
  `session` só aparece com a sala ao vivo. Sem prova válida, a resposta traz só STUN. Cada
  `pass` recebe a retransmissão no máximo cinco vezes por hora.
- `usage`: `state` é `ok`, `blocked`, `unknown` ou `off`; `usedBytes` e `limitBytes` em
  bytes (`usedBytes` é `null` com `unknown` ou `off`); `windowDays` em dias; `owner` pode
  faltar em um servidor antigo.
- `GET /api/app/usage` é o consumo da conta do próprio Keep. Com um login com o escopo
  `guilds`, os números vão só para o dono do Keep e para quem está num servidor `legacy`
  aprovado (pela lista de servidores da pessoa); os demais recebem `state` `off` e
  `usedBytes` `null`. Se o Discord não entregar a lista, `401 login-required`.
- `report`: `state` é `ok`, `unknown` ou `off` (nos dois últimos, totais zerados e `hosts`
  vazio); `days` (outro valor pedido vira 31); `totalBytes` e `unattributedBytes` (consumo
  sem live conhecida); `hosts[]` com `name`, `bytes`, `hostBytes`, `viewerBytes` e
  `lives[]` (`startedAt`, `endedAt`, `hostBytes`, `viewerBytes`). Tamanhos em bytes; horas
  em milissegundos desde 1970 (`endedAt` `null` com a live no ar).

### Compatibilidade

**Obsoleto.** Dois caminhos sem servidor existem só para o app anterior à escolha de
servidor, e serão removidos **30 dias depois da publicação** do servidor com servidores
cadastrados. A partir da remoção, o servidor responde ao app antigo pedindo para atualizar o
Keep.

- `POST /api/app/rooms` sem `guildId` (`roomRequestLegacy`): vale o primeiro servidor `legacy`
  aprovado onde a pessoa é membro, com o aviso no canal dele (ou, se ele não tiver um, no de
  `DISCORD_ANNOUNCE_CHANNEL_ID`).
- `GET /api/app/lives` com um login sem o escopo `guilds`: só os servidores `legacy`
  aprovados onde o bot encontra a pessoa.

Enquanto isso, `GET /api/app/usage` com um login sem o escopo `guilds` continua como antes,
com o consumo da conta do Keep para qualquer pessoa.

### Servidores

Os servidores do Discord que usam o Keep. Estas rotas exigem um login com o escopo `guilds`
(além de `identify`); sem ele, ou quando o Discord não deixa ler a lista de servidores da
pessoa, a resposta é `401 login-required`. Não há modo antigo para elas.

- `guilds`: os servidores da pessoa, com os aprovados primeiro e depois por nome. Quem não é
  admin (Gerenciar servidor, Administrador ou dono) vê só os aprovados.
  `cloudflareTokenUrl` abre no Cloudflare a criação de um token de conta já com as
  permissões necessárias.
- Cada servidor: `id`, `name`, `iconUrl` (ou `null`), `isAdmin`; `keep` é `none`, `pending`,
  `approved`, `rejected` ou `blocked`; `botMissing` (o bot não está mais lá);
  `announceChannelId` (ou `null`); `turn` é `own` (Cloudflare do servidor), `legacy`
  (servidor configurado antes do cadastro) ou `none` (só conexão direta); `installUrl`
  (ou `null`) é o link para adicionar o bot, só para admin com `keep` `none`/`rejected` ou
  com `botMissing`; nunca para um bloqueado.
- `{ "guild": … }`: um servidor no mesmo formato.
- `request`: o bot precisa já estar no servidor. Repetir não muda o estado (`pending` e
  `approved` continuam). Um recusado pode pedir de novo depois de 7 dias; um bloqueado,
  nunca.
- `channels`: só em servidor aprovado; os canais de texto e de anúncio (`id`, `name`), na
  ordem do servidor.
- `announce`: só em servidor aprovado e com um canal da lista acima. O bot envia uma mensagem
  de teste no canal, num embed (como os avisos de live); o canal só é gravado se ela chegar
  e o servidor continuar aprovado.
- `ownerGuilds`: todos os servidores cadastrados, com os campos acima sem `isAdmin`
  (`installUrl` sempre `null`), mais `requestedBy` e `requestedAt` (milissegundos desde
  1970), `null` nos servidores configurados antes do cadastro, cujo `name` pode vir vazio, e
  `legacy`: o servidor veio das variáveis do ambiente e ainda tem direito à retransmissão do
  dono, mesmo com uma conta própria ligada (`turn` `own`). Bloquear tira esse direito para
  sempre.

As ações de admin conferem o cargo com uma leitura de no máximo 60 segundos.

#### Decisão do dono

Cada pedido novo chega ao dono do Keep numa mensagem privada do bot com os botões Aprovar e
Recusar; as rotas `/api/app/owner/guilds/{id}/…` fazem o mesmo e ainda bloqueiam. A resposta
é `{ "guild": … }` no formato dos itens de `ownerGuilds`. Os botões valem só para o pedido que
os trouxe: depois de um pedido novo do mesmo servidor, os antigos não decidem nada.

| Ação | Vale em | Passa a |
|---|---|---|
| `approve` | `pending` | `approved` |
| `reject` | `pending` | `rejected` (pode pedir de novo depois de 7 dias) |
| `block` | `pending`, `approved`, `rejected` | `blocked` (nunca pede de novo) |
| `unblock` | `blocked` | `rejected`, com os 7 dias contados de agora |

- Fora desses estados nada muda e a resposta traz o servidor como está (`200`). Dois pedidos ou
  cliques ao mesmo tempo contam como um.
- `reject` e `block` desligam a conta Cloudflare do servidor (a chave só é apagada se nenhum
  outro usa a conta), tiram a marca `legacy` (uma aprovação futura não devolve a
  retransmissão do Keep) e fazem o bot sair. Isso e a mensagem a quem pediu acontecem depois
  da resposta.
- `403 owner-only` para quem não é o dono; `404 guild-not-found` sem registro do servidor.

#### Cloudflare do servidor

Cada servidor aprovado pode ligar a própria conta Cloudflare para a retransmissão. O token
só vai do app para o servidor Keep: nenhuma resposta o devolve.

- `cloudflare` (`PUT`): `token`, e `accountId` só quando a recusa `choose-account` o pedir.
  Nada é gravado se faltar permissão. Recusas `422`: `token-invalid`, `choose-account` (com
  `accounts`, cada uma com `id` e `name`; repita o pedido com o `accountId` escolhido. Com
  `accounts` **vazio** o Cloudflare não listou a conta: peça à pessoa o Account ID, 32
  caracteres hexadecimais, e envie-o em `accountId`), `missing-realtime` (falta Calls Write)
  e `missing-analytics` (falta Account Analytics Read). Servidores da mesma conta dividem uma
  chave de retransmissão e um limite.
- A conta que o próprio Keep usa só pode ser ligada, e ter o limite mudado, pelo dono do
  Keep; os demais recebem `403 owner-only`. Ligá-la move para ela também os servidores
  `legacy`.
- `cloudflare` (`DELETE`): desliga o servidor da conta; a chave e o token guardados só são
  apagados quando nenhum servidor usa mais a conta. Vale também para um servidor não aprovado.
- `limit`: `limitGb`, inteiro de 1 a 1000, para todos os servidores da conta (o padrão é
  750). Só com conta própria ligada.
- `guildUsage`: como `usage`, mais `sharedWith`, quantos servidores usam a mesma conta,
  contando este (0 sem retransmissão). `owner` não vem.
- `report` do servidor: como o `report` do dono, mas com as lives só deste servidor; os
  totais são da conta toda, e o que for de outros servidores entra em `unattributedBytes`.
- `DELETE /api/app/guilds/{id}`: só para servidor aprovado ou pendente (senão
  `guild-blocked` ou `guild-not-approved`). Apaga a configuração e o bot sai. Um bloqueado ou
  recusado continua registrado. Um servidor `legacy` só o dono do Keep remove (`403
  owner-only` para os demais).

#### Retransmissão de uma sala

`/api/ice` usa a retransmissão do servidor onde a sala foi criada: a conta ligada a ele; a do
próprio Keep, nos servidores configurados antes do cadastro (`legacy`); ou nenhuma, e a
resposta traz só STUN. Servidor não aprovado recebe só STUN, e também quando o servidor Keep
não consegue consultar o cadastro. Uma sala criada antes de o
servidor ser guardado nela vale como `legacy`, se existir algum servidor assim.

O `GET /api/app/report` do dono mostra só as lives dos servidores que usam a conta do Keep (e
as anteriores a este registro).

### Recusas

Corpo `{ "code": "<código>", "error": "<frase em inglês>" }`. O `code` é fixo e é o que um
programa deve ler; a frase continua para quem não conhece códigos. O catálogo, com cada
frase, está em `errors` no `http.json`. Códigos novos podem ser acrescentados; os
existentes não mudam de nome nem de sentido.

O formato legado contém apenas `{ "error": "<frase em inglês>" }`. Uma falha não tratada
em `/api/ice` pode vir da plataforma fora destes formatos; não suponha um corpo JSON.

| Status | `code` | Quando |
|---|---|---|
| 400 | `invalid-json`, `missing-login-code` | Pedido de login mal formado (`invalid-json` também em `announce`, `cloudflare` e `limit`) |
| 400 | `invalid-limit` | Limite fora de 1 a 1000 GB |
| 409 | `cloudflare-not-connected` | Limite pedido para um servidor sem conta própria |
| 422 | `token-invalid`, `choose-account`, `missing-realtime`, `missing-analytics` | O token do Cloudflare não pôde ser ligado (veja "Cloudflare do servidor") |
| 502 | `cloudflare-unavailable` | Cloudflare indisponível; nada foi gravado |
| 400 | `invalid-channel` | O canal não é de texto ou anúncio daquele servidor |
| 401 | `login-required` | Falta o login ou ele não vale mais |
| 403 | `not-a-member` | Fora do servidor escolhido, ou sem nenhum servidor aprovado |
| 403 | `stream-not-allowed` | Regras pendentes ou castigo |
| 403 | `owner-only` | Relatório ou área do dono, a conta Cloudflare do Keep ou a remoção de um servidor `legacy`, pedidos por quem não é o dono |
| 403 | `not-guild-admin` | Ação de admin pedida por quem não é admin |
| 403 | `guild-not-approved` | Configuração de um servidor não aprovado, ou sala pedida nele |
| 403 | `guild-blocked` | Pedido para um servidor bloqueado |
| 403 | `guild-rejected` | Pedido recusado há menos de 7 dias |
| 404 | `not-found` | Rota desconhecida em `/api/app/` |
| 404 | `guild-not-found` | O servidor não está na lista da pessoa (nas rotas do dono, sem registro) |
| 409 | `bot-not-in-guild` | Pedido feito antes de o bot entrar no servidor |
| 409 | `bot-missing` | O bot saiu de um servidor aprovado |
| 409 | `guild-not-configured` | Sala pedida num servidor sem canal de aviso |
| 413 | `request-too-large` | Pedido de login, `announce`, `cloudflare` ou `limit` grande demais (em `/api/app/rooms`, um corpo grande vira os padrões) |
| 426 | `websocket-required` | `/api/app/lives` sem WebSocket |
| 429 | `rate-limited` | Pedidos demais de um endereço (`Retry-After: 60`) |
| 500 | `room-not-created` | Não foi possível criar a sala |
| 500 | `internal-error` | Falha interna inesperada, sem detalhes no corpo |
| 502 | `announcement-failed` | O bot não publicou o aviso ou a mensagem de teste |
| 502 | `discord-unavailable` | Discord indisponível |
| 503 | `server-not-configured` | Servidor sem a configuração necessária |

O app:

- trata **401** como pedido de novo login, qualquer que seja o corpo;
- com um `code` conhecido, mostra a frase dele em português, mesmo sem `error`;
- com um `code` desconhecido, escolhe a frase só pelo status, sem mostrar o texto recebido;
- sem `code` (servidor anterior), escolhe pelo status e, em dois casos, pelo começo da
  frase (`You cannot stream yet…`, `The bot could not post…`).

Apps até a 0.3.0 ignoram `code` e dependem da frase: **não mude essas duas frases** enquanto
eles forem usados. A lista de lives decide só pelo status.

**Ordem de publicação:** primeiro o servidor, depois o app.

`internal-error` não atribui falhas internas (como armazenamento indisponível) ao Discord.
Falhas nas operações externas de Discord continuam usando as recusas existentes.
Apps antigos que ignoram o código recebem o status 500 e mostram falha ao concluir o pedido.

## WebSocket da sala

`GET /ws?room=<sala>&role=host`, ou
`role=viewer&name=<apelido opcional>&viewer=<chave do navegador, opcional>`.

Recusas antes de conectar: `426` (sem WebSocket) e `400` (sala ou `role` inválidos) em
texto; `429` em JSON, como no HTTP.

Cada mensagem é um objeto JSON com `type`. Exemplos em `socket.json`.

| De → para | `type` | Para que serve |
|---|---|---|
| transmissor → sala | `host` | Prova a chave (`token`) e põe a live no ar; `name` e `session` são opcionais para o servidor (o app e a página os enviam) |
| transmissor ou espectador → sala | `signal` | Oferta, resposta ou candidato (`data.sdp` ou `data.candidate`). O transmissor informa `to` |
| transmissor ou espectador → sala | `name` | Muda o nome |
| transmissor → sala | `stop` | Encerra a live |
| sala → transmissor | `hosted` | Aceito; `viewers` (pessoas) e `connections` (conexões) |
| sala → transmissor | `viewer-joined`, `viewer-left` | Uma conexão entrou ou saiu |
| sala → espectador | `state` | Se está no ar (`live`), se já esteve (`started`), `hostName`, `session`, quem assiste, `you` e `pass` |
| sala → todos | `viewers` | Lista de quem assiste |
| sala → todos | `signal` | Repasse, com `from` (a conexão, ou `host`) |
| sala → espectador | `ended` | A live acabou |
| sala → quem errou | `error` | `code` e `message` |

Códigos de `error`:

| `code` | Significado | Quem reage |
|---|---|---|
| `replaced` | Outra conexão de quem transmite assumiu | app e página param |
| `taken` | A chave não é a desta sala | app e página param |
| `not-issued` | A sala não foi criada pelo `/share` nem pelo app | app e página param |
| `bad-request` (`errorBadRequest`) | Chave em formato inválido | o app registra; a página ignora |
| `bad-json` (`errorBadJson`) | Mensagem ilegível | o app registra; a página ignora |
| `unknown` | `type` desconhecido | o app registra; a página ignora |
| `full` | Dez espectadores já conectados, nenhum em silêncio (ver "Conexão viva"); a conexão é fechada (1008) | a página avisa e tenta de novo a cada 30 s |

Um `type` desconhecido recebido é ignorado pelo app e pela página.

**Fechamentos pela sala:** 1008 (`full`, ou `too many`: mais de cinco conexões de quem
transmite ainda sem provar a chave) e 1009 (mensagem maior que 64 mil caracteres).

**Conexão viva:** o texto `ping` (não é JSON) recebe `pong`. A página manda um a cada
20 s. Com a sala lotada, quem chega toma o lugar de uma conexão em silêncio há mais de 90 s,
primeiro uma do mesmo navegador, depois a calada há mais tempo: ela é fechada com 1001 e o
transmissor recebe `viewer-left`. Uma conexão que manda `ping` nunca perde o lugar.

**Fim:** fechar com 1000, 1001 ou sem código encerra a live na hora. Uma queda dá 10 s para
quem transmite voltar; com a mesma `session`, continua a mesma live.

## Lista de lives

WebSocket em `/api/app/lives`, com o login no cabeçalho. O servidor envia `lives`
(`serverToApp.lives`) ao conectar e a cada mudança, só com os servidores aprovados onde a
pessoa está (pela lista de servidores dela, guardada por até 5 minutos; `401 login-required`
se o Discord não a entregar). `guildId` é o servidor da live; `avatarUrl` pode faltar;
`viewers` conta pessoas; `startedAt` em milissegundos. A conexão é renovada de hora em hora.
Com um login sem o escopo `guilds`, veja "Compatibilidade".

## Identidades e segredos

| Nome | O que é | Quem conhece |
|---|---|---|
| `roomId` | A sala, no link | Quem tem o link |
| `token` (`x-peek-token`) | Chave que permite transmitir na sala | Só quem transmite |
| `session` | Marca de uma live; muda a cada nova transmissão | Não é segredo: vai no link compartilhado (`?v=`) e `/api/ice` a informa para qualquer sala ao vivo |
| Conexão (`connections[].id`, `from`, `to`) | Uma conexão de quem assiste | Sala e transmissor; sem a chave `viewer`, é também a identificação pública |
| Pessoa (`viewers[].id`, `you`) | Identificação pública, igual entre abas do mesmo navegador | Todos na sala |
| `viewer` (na URL) | Chave do navegador; nunca é enviada a ninguém | O navegador e a sala |
| `pass` (`x-peek-pass`) | Dá a retransmissão a quem está conectado assistindo | Só aquela conexão |
| `accessToken`, `refreshToken` | Sessão do Discord | Só o app e o servidor |
| `credential` | Senha temporária da retransmissão | Quem pediu |

## Ao mudar o protocolo

1. Acrescente em vez de mudar. Mude este documento e o exemplo nos **dois** repositórios.
2. Recalcule `contracts/v1/SHA256SUMS` (SHA-256 do arquivo com fim de linha `\n`) e copie
   os três arquivos para o outro repositório.
3. Rode os testes dos dois: `cargo test` no app, `pnpm check` no servidor.
4. Antes de juntar, confira que `SHA256SUMS` e este documento são iguais nos dois. Nenhum
   teste compara um repositório com o outro.

## O que os testes não cobrem

A página é conferida num navegador (`pnpm test:browser`, no servidor): as mensagens que ela
envia (`host`, `signal`, `name`, `stop`), o `x-peek-token` e o `x-peek-pass`, e a reação a
`hosted`, `viewers`, `viewer-joined`, `viewer-left`, `signal`, `state`, `ended` e aos erros
`full`, `replaced`, `taken`, `not-issued` e `unknown`.

Não cobrem:

- O app lendo as mensagens `serverToViewer`, que são só da página.
- Quem transmite fora do Chromium (quem assiste é testado também no Firefox e no WebKit), e
  um celular de verdade.
- Uma conexão de vídeo por uma rede real.
