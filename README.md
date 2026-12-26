<p align="center"><img src="design/keep-logo-pixel.png" width="592" alt="Keep"></p>

<p align="center">
  Transmita a sua tela escolhendo <strong>quais programas são ouvidos</strong>.<br>
  Quem assiste usa só o navegador; apenas quem transmite abre o app.
</p>

<p align="center">
  <a href="https://github.com/lendasumida/keep-app/releases/latest/download/keep-portable.exe"><strong>Baixar o keep-portable.exe</strong></a>
</p>

## Como usar

1. Abra o `keep-portable.exe`. Não há instalação.
2. Clique em **Entrar com Discord**. O Keep lê o seu nome, a sua foto e a lista dos seus servidores.
3. Em **Servidor**, escolha onde transmitir. Aparecem os servidores do Discord em que você está e que já têm o Keep; não é preciso estar em um canal de voz.
4. Escolha a **Tela** e o **Áudio**.
5. Clique em **Iniciar transmissão**. O link é copiado e o bot avisa no canal de texto escolhido para o servidor. Para não avisar, desmarque **Avisar no chat do Discord**.

Enquanto o app não tiver assinatura digital, o Windows pode mostrar um aviso (**Mais informações → Executar assim mesmo**) e o antivírus pode marcá-lo por engano. Baixe somente desta página.

## Servidores

Um admin (**Gerenciar servidor**, **Administrador** ou o dono do servidor) coloca o Keep nele pelo próprio app:

1. Clique em **Adicionar Keep a um servidor** (ou no item de mesmo nome na lista de servidores), escolha o servidor e autorize o bot no navegador.
2. De volta ao app, o pedido é enviado. O dono do Keep aprova ou recusa, pela mensagem que o bot manda a ele ou em **Configurações → Servidores do Keep**.
3. Aprovado, abra **Opções do servidor**: escolha o canal de aviso (obrigatório para transmitir) e, se quiser, conecte a conta Cloudflare do servidor para a retransmissão. Sem ela, há só a conexão direta.

Enquanto não há nenhum servidor liberado, a tela principal mostra os pedidos aguardando aprovação e o botão **Atualizar**.

Remover um servidor que já usava o Keep antes do cadastro tira dele, para sempre, a retransmissão do dono; o app avisa antes de confirmar.

Um pedido recusado pode ser refeito depois de 7 dias; um servidor bloqueado não pode pedir enquanto não for desbloqueado. O passo a passo completo está no [guia para admins](https://github.com/lendasumida/keep-worker/blob/main/docs/guia-admin.md).

## Recursos

**Imagem**
- Monitor ou janela, em 720p, 1080p, 1440p ou 4K, a 30 ou 60 fps (4K só a 30). A imagem nunca é ampliada: um monitor 1080p sai em 1080p. Dá para trocar de tela durante a transmissão. Janelas minimizadas aparecem na lista; até você restaurá-las, quem assiste vê uma tela preta.
- O limite de vídeo por pessoa acompanha a qualidade enviada, também no modo VPS: 720p usa até 3,5 Mbps a 30 fps e 6 a 60; 1080p, 7 e 11; 1440p, 11 e 18; 4K, 22. Dá para diminuir em **Por pessoa** (**Limite**, no modo VPS).
- Fora do modo VPS, **Sala inteira** limita a soma do vídeo de todos, de 5 a 50 Mbps, e pode mudar durante a live. Com 30 Mbps e três pessoas, cada uma recebe até 10. Cada pessoa precisa de pelo menos 1,5 Mbps para ter imagem: abaixo de 15 Mbps, uma sala cheia não cabe, e o app avisa quantas cabem.
- Fora do modo VPS, 1440p a 60 fps e 4K precisam de conexão direta e de no máximo duas pessoas assistindo (menos, se o total da sala for menor). Quando isso não acontece, ou com um limite de até 11 Mbps em qualquer modo, a live desce um degrau para todos (1080p60 e 1440p30) e volta depois de 30 segundos cabendo de novo.
- A captura do monitor é escolhida automaticamente: no Windows 10, o Keep usa o modo Compatibilidade (DXGI), sem a borda amarela; no Windows 11, o Padrão. Se compartilhar o monitor afetar o jogo, troque em **Configurações → Tela → Captura do monitor**. A Compatibilidade precisa que o monitor esteja ligado à placa de vídeo usada pelo Keep; no Automático, quando ela não abre ao iniciar a transmissão ou ao trocar de tela, o Keep usa o Padrão.
- O Keep estica automaticamente para 16:9 as imagens horizontais mais estreitas, como 4:3, 5:4 e 16:10: quem assiste vê a tela cheia, como quem joga. As demais mantêm a proporção original.
- Codificação pela placa de vídeo (NVIDIA, AMD ou Intel). Sem ela, usa o processador em até 720p30.

**Áudio**
- Só os programas marcados, tudo menos um, o computador inteiro ou nenhum. Em "tudo menos um", se não der para deixar o app inteiro de fora (por exemplo, aberto em cópias separadas), o som do computador deixa de ser transmitido e o Keep avisa. Os programas são conferidos a cada 1,5 segundo; em "tudo menos um", a abertura do app deixado de fora é percebida em cerca de 0,2 segundo, então ele ainda pode ser ouvido por um instante.
- Microfone opcional e volume da transmissão de 0 a 300%, sem mudar o som que você ouve.

**Durante o jogo**
- Atalho para iniciar e parar, **Ctrl+Shift+F9** por padrão. Troque em **Configurações → Atalho e janela**.
- Ícone na bandeja, com opção de minimizar para ela.
- Sons curtos quando a transmissão abre, fecha ou falha. Em **Configurações → Janela e sons**, você pode silenciar a entrada de espectadores e escolher entre Pixel, Voz ou Sem som ao alternar o microfone. O aviso confirma só a chave do microfone: se o volume do mic estiver em zero, sua voz ainda não chega à live.
- Quando o Keep captura o som do computador, os avisos podem chegar à live. Desligar **Sons da transmissão** silencia os efeitos do Keep. As notificações do Windows seguem as configurações do sistema.
- O jogo tem prioridade quando o computador está no limite.
- Aviso quando a imagem está preta ou a janela está minimizada.
- Um Keep por vez: abrir de novo mostra a janela já aberta.

**Discord**
- Vários servidores, com a escolha lembrada; ela não muda durante uma transmissão.
- Aviso da transmissão no canal escolhido para o servidor, que pode ser desligado antes de iniciar.
- Consumo da retransmissão por live e por quem transmitiu: do servidor, em **Opções do servidor**, para os admins dele; da conta do Keep, com a franquia, em **Configurações**, só para o dono do bot.
- Para o dono do Keep, **Configurações → Servidores do Keep**: aprovar, recusar, bloquear e desbloquear servidores.
- Barra lateral com quem está ao vivo nos seus servidores. O nome aparece ao passar o mouse; o clique abre a transmissão. Sem ninguém ao vivo, ela mostra um sinal apagado.
- Status no seu perfil enquanto transmite, com botão **Assistir** opcional.
- Você pode ficar fora da lista e desligar o status.

**Atualização**
- Quando sai uma versão nova, **Atualizar e reiniciar** faz tudo dentro do app.

## Requisitos

| | |
|---|---|
| Sistema | Windows 10 1903 ou mais novo, 64 bits |
| Som por programa | Windows 10 2004 ou Windows 11; antes disso, só o som do computador inteiro |
| Internet | De 3,5 a 22 Mbps de vídeo por pessoa, conforme a qualidade (11 em 1080p60; dá para diminuir até 1,5), até 50 Mbps de vídeo por sala (dá para diminuir até 5), também pela retransmissão |
| Espectadores | Até 10 por sala |
| Edições "N" do Windows | Precisam do Media Feature Pack |

Se o Windows perguntar sobre o firewall na primeira transmissão, permita: é a conexão direta com quem assiste.

## Privacidade e arquivos

- O vídeo e o som vão direto para quem assiste. Quando a conexão direta não é possível, passam pela retransmissão da Cloudflare. Quanto resta dela aparece em **Opções do servidor**, para os admins de um servidor com conta própria, e nas **Configurações** só para o dono do Keep.
- O servidor recebe o necessário para o login, a sala e a lista de quem está ao vivo.
- O consumo de retransmissão de cada live fica ligado a quem transmitiu por até 32 dias; quem assiste não é identificado. O aviso completo está em **Configurações → Sobre → Aviso de privacidade** (a página `/privacidade` do servidor).
- O Keep **não grava** as transmissões.
- Configurações, sessão (cifrada pelo Windows) e registro ficam em `%APPDATA%\Keep`.
- **Para remover:** apague o `keep-portable.exe` e essa pasta.

---

## Para desenvolvedores

### Compilar

Precisa do [Rust](https://rustup.rs) e das Ferramentas de Build do Visual Studio 2022 (carga "Desenvolvimento para desktop com C++"), com o CMake no `PATH`.

```powershell
cd app
$env:KEEP_SERVER_URL = "https://seu-keep.workers.dev"
cargo test
cargo build --release      # target\release\keep.exe
```

O endereço do Worker é fixado no build, por `KEEP_SERVER_URL`; a interface não o mostra nem deixa mudar. Sem ele, o app avisa que foi gerado sem servidor. Para testes de desenvolvimento, `server_url` em `%APPDATA%\Keep\config.toml` vale no lugar do endereço do build. O app grava essa linha no arquivo: apague-a para voltar ao endereço do build.

No Windows, `cargo test` usa o Windows PowerShell para rodar os testes em
`%LOCALAPPDATA%\Keep\cargo-tests\keep-tests.exe`. Isso também vale para `cargo bench`.
Se aparecer um aviso do Firewall para esse arquivo, pode cancelar: o Windows guarda a
escolha para o mesmo caminho, mesmo depois de recompilar os testes.
Em ambientes com assinatura obrigatória, a política do Windows precisa autorizar o script de testes.

### Publicar uma versão

1. Uma única vez: crie no GitHub a variável `KEEP_SERVER_URL` e configure as chaves de [atualização](design/UPDATES.md)
   e o ambiente protegido `publicacao`.
2. Mude a versão em `app/Cargo.toml`, rode `cargo build` e faça o commit, incluindo o `Cargo.lock`.
3. Com esse commit já na `main`, envie a tag: `git tag v1.2.3` e `git push origin v1.2.3`. Uma tag fora da `main` é recusada.

O GitHub Actions testa e compila, **espera a aprovação** do dono em **Actions → Review deployments** e só então assina
e publica o `keep-portable.exe`.

### Cópia no Pull Request do servidor

`node scripts/compare-windows-app.mjs` mostra no que a pasta `windows-app/` do Pull Request difere deste repositório, sem alterar nenhum dos dois. Veja [como usar](design/WINDOWS-APP-SYNC.md).

### Servidor

O app depende do Worker do Keep (projeto separado):

- rotas `/api/app/oauth`, `/rooms`, `/usage`, `/report`, `/lives`, `/guilds` e `/owner/guilds`, descritas no [protocolo](design/PROTOCOL.md);
- redirect `http://127.0.0.1:53682/callback` e **Public Bot** ligado no portal do Discord;
- variáveis `DISCORD_APPLICATION_ID`, `DISCORD_CLIENT_SECRET`, `DISCORD_BOT_TOKEN` e `KEEP_SECRETS_KEY`. Os servidores são cadastrados pelo app; `DISCORD_GUILD_IDS` só semeia o cadastro com os que já usavam o Keep.

Nenhum segredo fica no app nem neste repositório.

### Como funciona

| Parte | Implementação |
|---|---|
| Tela | Windows.Graphics.Capture ou DXGI Desktop Duplication (monitor, modo Compatibilidade), redimensionada na placa de vídeo |
| Vídeo | H.264 pelo Media Foundation |
| Áudio | WASAPI *process loopback*, mixer próprio e Opus |
| Transporte | WebRTC (`webrtc-rs`) |
| Interface | `egui` |

O vídeo é codificado em até dois perfis: o principal, até o limite escolhido, e um leve, de 1,5 a 2 Mbps. Um espectador com perda repetida passa para o leve e volta a tentar o principal depois, para não puxar para baixo a imagem dos outros. A perda que chega junto de um pico do próprio envio só conta se não der trégua. Os dois perfis repartem até 50.000 kbps de vídeo por sala, e o principal não desce do piso de 1,2 Mbps. Quem não cabe no principal tem uma vaga reservada no leve, e o principal baixa o necessário para isso: com 10 pessoas em conexão direta e limite de 11 Mbps, quatro ficam no principal a 10,25 Mbps e seis no leve. Se quem transmite escolher um total menor que 50.000 kbps, ele é dividido em partes iguais enquanto cada uma tiver pelo menos 3.500 kbps; abaixo disso, vale a mesma divisão entre principal e leve. Enquanto o par ICE em uso de algum espectador do perfil principal passar por um relay TURN, esse perfil tem teto de 11.000 kbps (só o vídeo; áudio, protocolos e reenvios vão além). O relay TURN do lado de quem transmite funciona só por UDP. A pasta `app/vendor` tem uma [correção para o Windows](app/vendor/webrtc-ice/KEEP.md) na biblioteca de rede.

### Diagnóstico

O registro da última execução fica em `%APPDATA%\Keep\keep.log`.

```powershell
cargo run --example audio_probe                              # programas com som
cargo run --example audio_probe -- chrome.exe 5 teste.wav    # grava 5 s de um deles
cargo run --release --example host_test -- http://localhost:5173 test 60   # transmite um padrão de teste
cargo run --release --example video_bench -- still --audio --threads       # custo do vídeo
```

Outros arquivos: `scripts\third-party-licenses.ps1` (rode ao mudar dependências), `design\pixel-art.mjs` (gera o logotipo e os ícones em pixel art: rode `node design/pixel-art.mjs`; teste com `node --test design/pixel-art.test.mjs`). Se o Windows continuar mostrando o ícone antigo num atalho fixado, recrie o atalho ou rode `ie4uinit.exe -show` para atualizar o cache de ícones.

## Licença

[MIT](LICENSE). As licenças das bibliotecas ficam no app, em **Configurações → Sobre → Licenças**.
