<p align="center"><img src="design/keep-logo.svg" width="360" alt="Keep"></p>

# Keep para Windows

Transmite a sua tela para uma sala [Keep](#servidor) escolhendo **quais programas saem no áudio**. Quem assiste usa só o navegador, pelo link; apenas quem transmite instala o app.

- Escolha um monitor ou uma janela, em 720p, 1080p ou original, a 30 ou 60 fps. A tela ou janela pode ser trocada durante a transmissão.
- **Imagem esticada (16:9)** para jogos em 4:3 ou 5:4: quem assiste vê a tela cheia, como quem joga, com a mesma quantidade de pixels. Liga e desliga durante a transmissão.
- Áudio por programa: só os marcados, tudo menos um, o sistema inteiro ou nenhum, com microfone opcional e volume da transmissão de 0 a 300%. As mudanças valem na hora, e o seu som continua normal para você.
- Vídeo codificado pela placa de vídeo (NVIDIA, AMD ou Intel). Sem encoder na placa, usa o processador em até 720p30.
- Com a imagem parada, o app praticamente para de codificar (um quadro por segundo), poupando processador, placa e internet. Com pouca banda, passa de 60 para 30 fps sozinho para manter a nitidez.
- O jogo tem prioridade: quando a placa de vídeo ou o processador estão no limite, o Keep espera a vez. No Windows 11 24H2 ou mais novo, ele também copia menos imagens da tela.
- Ao começar, o bot publica o aviso no chat do canal de voz em que você está.
- O login do Discord serve apenas para ler seu nome e foto.

## Requisitos para quem transmite

- Windows 10 1903 ou mais novo, 64 bits. A separação do som por programa precisa do Windows 10 2004 ou do Windows 11; em versões sem esse recurso o app oferece o som do sistema inteiro.
- Boa velocidade de envio. O vídeo vai direto para cada espectador: o app usa até 8 Mbps por pessoa e divide no máximo 32 Mbps entre todos. A sala aceita 10 espectadores.
- Edições "N" do Windows precisam do Media Feature Pack.

## Como usar

1. Baixe o `keep-portable.exe` da [última versão](https://github.com/lendasumida/keep-app/releases/latest) e abra-o. Não há instalação. Enquanto o arquivo não for assinado, o Windows mostra um aviso: **Mais informações → Executar assim mesmo**.
2. Entre com o Discord.
3. Entre em um canal de voz e escolha a tela e os programas que serão ouvidos.
4. Clique em **Iniciar transmissão**. O link é copiado e o bot avisa no canal.

### Quem está ao vivo

Uma barra à esquerda mostra a foto de quem está transmitindo pelo Keep nos seus servidores do Discord; o nome aparece ao passar o mouse e o clique abre a transmissão. Ela só aparece quando há alguém ao vivo. Em **Configurações**, dá para ficar fora da lista.

### Atalho, bandeja e avisos

- **Ctrl+Shift+F9** inicia e para a transmissão sem sair do jogo; o link é copiado. Só começa se a tela ou janela escolhida estiver disponível. Dá para desligar nas Configurações.
- O ícone na bandeja inicia, para, copia o link e fecha o app. **Minimizar para a bandeja** é opcional.
- A última tela ou janela escolhida é lembrada e volta a ser selecionada quando aparece.
- O app avisa quando a imagem transmitida está preta ou a janela está minimizada.
- Em **Configurações**, aparece quanto resta da retransmissão da Cloudflare usada pelo servidor.

### Status no Discord

Durante a transmissão, o Discord para desktop aberto no mesmo computador mostra no seu perfil que você está transmitindo, há quanto tempo e quantas pessoas assistem. Desligue em **Configurações → Mostrar no status do Discord**. O botão **Assistir** é opcional e vem desligado: com ele, quem abrir o seu perfil consegue entrar na sala. O Discord não mostra a você os botões do seu próprio status.

### Arquivos e remoção

Configurações, sessão do Discord (cifrada pelo Windows) e registro ficam em `%APPDATA%\Keep`. As Configurações mostram a pasta e o espaço ocupado. O Keep não grava as transmissões. Para removê-lo, apague o `keep-portable.exe` e essa pasta.

Se o Windows perguntar sobre o firewall na primeira transmissão, permita: é a conexão direta com quem assiste.

## Servidor

O app depende do Worker do Keep (projeto separado), que precisa das rotas `/api/app/oauth` e `/api/app/rooms`, do redirect `http://127.0.0.1:53682/callback` no portal do Discord e das variáveis `DISCORD_APPLICATION_ID` e `DISCORD_CLIENT_SECRET`. No Discord, o comando `/app` entrega o link para baixar o app. Nenhum segredo fica no app nem neste repositório.

O endereço do servidor é fixado na compilação pela variável `KEEP_SERVER_URL` e pode ser trocado em **Configurações**.

## Compilar

Precisa do [Rust](https://rustup.rs) e das Ferramentas de Build do Visual Studio 2022 (carga "Desenvolvimento para desktop com C++", que inclui o CMake). O CMake precisa estar no `PATH` (o "Developer PowerShell" já resolve).

```powershell
cd app
$env:KEEP_SERVER_URL = "https://seu-keep.workers.dev"
cargo test
cargo build --release      # target\release\keep.exe
```

## Publicar uma versão

1. No GitHub, em **Settings → Secrets and variables → Actions → Variables**, crie `KEEP_SERVER_URL`.
2. Atualize `version` em `app/Cargo.toml`, rode `cargo build` e faça o commit (incluindo o `Cargo.lock`).
3. Crie e envie a tag: `git tag v0.1.0` e `git push origin v0.1.0`.

O GitHub Actions testa, compila e publica o `keep-portable.exe`, com o manifesto assinado usado pelo botão **Atualizar e reiniciar**. Antes da primeira publicação, configure as chaves conforme [Atualizações](design/UPDATES.md). Essa assinatura dos pacotes não é a assinatura digital do Windows.

## Diagnóstico

O registro da última execução fica em `%APPDATA%\Keep\keep.log`.

```powershell
# Lista os programas com áudio, ou grava 5 s do som de um deles
cargo run --example audio_probe
cargo run --example audio_probe -- chrome.exe 5 teste.wav

# Transmite um padrão de teste para um Worker local, sem Discord
cargo run --release --example host_test -- http://localhost:5173 test 60

# Mede o custo do vídeo com uma janela de teste parada ou animada
cargo run --release --example video_bench -- still --audio --threads
cargo run --release --example video_bench -- moving
```

## Como funciona

| Parte | Implementação |
|---|---|
| Tela | Windows.Graphics.Capture, com redimensionamento na GPU |
| Vídeo | H.264 pelo Media Foundation |
| Áudio | WASAPI *process loopback*, mixer próprio, Opus |
| Transporte | WebRTC (`webrtc-rs`), o mesmo protocolo de salas do navegador |
| Interface | `egui` |

A pasta `app/vendor` guarda uma [correção para o Windows](app/vendor/webrtc-ice/KEEP.md) na biblioteca de rede.

Os limites atuais: um único vídeo é codificado para todos, então um espectador com conexão ruim reduz a qualidade geral (até o piso de 1,2 Mbps); relay TURN do lado de quem transmite funciona apenas por UDP.

## Licença

[MIT](LICENSE). As licenças das bibliotecas usadas ficam embutidas no app (Configurações > Licenças); ao mudar dependências, rode `scripts\third-party-licenses.ps1`. O logotipo e o ícone são desenhados por `design\build.mjs` (Node) e convertidos por `scripts\make-icon.ps1`.
