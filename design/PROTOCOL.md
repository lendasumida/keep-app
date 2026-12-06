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

Campos:

- `tokens`: `accessToken` e `user` (`id`, `name`) obrigatórios; `refreshToken` pode faltar;
  `expiresIn` em segundos (0 se o Discord não disser); `user.avatarUrl` pode faltar.
- `roomRequest`: `listed` (aparecer na lista) e `announce` (aviso no canal); o que faltar,
  ou um corpo ilegível, vale `true`.
- `room`: `roomId` (6 a 16 letras minúsculas ou números), `token` (chave de quem
  transmite), `roomUrl`, `hostName`; `avatarUrl` pode faltar e o app não o lê.
- `iceServers[].urls`: um texto ou uma lista. `username` e `credential` só no TURN.
  `session` só aparece com a sala ao vivo. Sem prova válida, a resposta traz só STUN. Cada
  `pass` recebe a retransmissão no máximo cinco vezes por hora.
- `usage`: `state` é `ok`, `blocked`, `unknown` ou `off`; `usedBytes` e `limitBytes` em
  bytes (`usedBytes` é `null` com `unknown` ou `off`); `windowDays` em dias; `owner` pode
  faltar em um servidor antigo.
- `report`: `state` é `ok`, `unknown` ou `off` (nos dois últimos, totais zerados e `hosts`
  vazio); `days` (outro valor pedido vira 31); `totalBytes` e `unattributedBytes` (consumo
  sem live conhecida); `hosts[]` com `name`, `bytes`, `hostBytes`, `viewerBytes` e
  `lives[]` (`startedAt`, `endedAt`, `hostBytes`, `viewerBytes`). Tamanhos em bytes; horas
  em milissegundos desde 1970 (`endedAt` `null` com a live no ar).

### Recusas

Corpo `{ "code": "<código>", "error": "<frase em inglês>" }`. O `code` é fixo e é o que um
programa deve ler; a frase continua para quem não conhece códigos. O catálogo, com cada
frase, está em `errors` no `http.json`. Códigos novos podem ser acrescentados; os
existentes não mudam de nome nem de sentido.

O formato legado contém apenas `{ "error": "<frase em inglês>" }`. Uma falha não tratada
em `/api/ice` pode vir da plataforma fora destes formatos; não suponha um corpo JSON.

| Status | `code` | Quando |
|---|---|---|
| 400 | `invalid-json`, `missing-login-code` | Pedido de login mal formado |
| 401 | `login-required` | Falta o login ou ele não vale mais |
| 403 | `not-a-member` | Fora do servidor permitido |
| 403 | `stream-not-allowed` | Regras pendentes ou castigo |
| 403 | `owner-only` | Relatório pedido por quem não é o dono |
| 404 | `not-found` | Rota desconhecida em `/api/app/` |
| 413 | `request-too-large` | Pedido de login grande demais (em `/api/app/rooms`, um corpo grande vira os padrões) |
| 426 | `websocket-required` | `/api/app/lives` sem WebSocket |
| 429 | `rate-limited` | Pedidos demais de um endereço (`Retry-After: 60`) |
| 500 | `room-not-created` | Não foi possível criar a sala |
| 500 | `internal-error` | Falha interna inesperada, sem detalhes no corpo |
| 502 | `announcement-failed` | O bot não publicou o aviso |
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
| `full` | Dez espectadores já conectados; a conexão é fechada (1008) | a página avisa |

Um `type` desconhecido recebido é ignorado pelo app e pela página.

**Fechamentos pela sala:** 1008 (`full`, ou `too many`: mais de cinco conexões de quem
transmite ainda sem provar a chave) e 1009 (mensagem maior que 64 mil caracteres).

**Conexão viva:** o texto `ping` (não é JSON) recebe `pong`.

**Fim:** fechar com 1000, 1001 ou sem código encerra a live na hora. Uma queda dá 10 s para
quem transmite voltar; com a mesma `session`, continua a mesma live.

## Lista de lives

WebSocket em `/api/app/lives`, com o login no cabeçalho. O servidor envia `lives`
(`serverToApp.lives`) ao conectar e a cada mudança, só com os servidores da pessoa;
`avatarUrl` pode faltar; `viewers` conta pessoas; `startedAt` em milissegundos. A conexão é
renovada de hora em hora.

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
