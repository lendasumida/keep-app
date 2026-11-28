<p align="center"><img src="design/keep-logo.svg" width="360" alt="Keep"></p>

# Keep para Windows

Transmite a sua tela para uma sala [Keep](#servidor) escolhendo **quais programas saem no áudio**. Quem assiste usa só o navegador, pelo link; apenas quem transmite instala o app.

- Escolha um monitor ou uma janela, em 720p, 1080p ou original, a 30 ou 60 fps. Dá para trocar durante a transmissão.
- Áudio por programa: só os marcados, tudo menos um, o sistema inteiro ou nenhum, com microfone opcional e volume da transmissão de 0 a 300%. As mudanças valem na hora, e o seu som continua normal para você.
- Vídeo codificado pela placa de vídeo (NVIDIA, AMD ou Intel). Sem encoder na placa, usa o processador em até 720p30.
- Com a imagem parada, o app praticamente para de codificar (um quadro por segundo), poupando processador, placa e internet. Com pouca banda, passa de 60 para 30 fps sozinho para manter a nitidez.
- Ao começar, o bot publica o aviso no chat do canal de voz em que você está.
- O login do Discord serve apenas para ler seu nome e foto.

## Requisitos para quem transmite

- Windows 10 1903 ou mais novo, 64 bits. A separação do som por programa precisa do Windows 10 2004 ou do Windows 11; em versões sem esse recurso o app oferece o som do sistema inteiro.
- Boa velocidade de envio. O vídeo vai direto para cada espectador: o app usa até 8 Mbps por pessoa e divide no máximo 32 Mbps entre todos. A sala aceita 10 espectadores.
- Edições "N" do Windows precisam do Media Feature Pack.

## Como usar

1. Instale pelo `Keep-Setup-x.y.z.exe` da página de Releases, ou use a versão portátil (veja abaixo). Enquanto o instalador não for assinado, o Windows mostra um aviso: **Mais informações → Executar assim mesmo**.
2. Entre com o Discord.
3. Entre em um canal de voz e escolha a tela e os programas que serão ouvidos.
4. Clique em **Iniciar transmissão**. O link é copiado e o bot avisa no canal.

### Versão portátil

O `Keep-x.y.z-portatil.zip` não precisa de instalação: extraia a pasta onde quiser (até num pendrive) e abra o `keep.exe`. As configurações ficam na pasta `data`, ao lado dele. Em outro computador é preciso entrar com o Discord de novo, porque a sessão é cifrada pelo Windows e só abre no PC em que foi criada. Para atualizar, substitua o `keep.exe` pelo da versão nova. Sem o `portable.txt`, o programa usa a pasta do usuário do Windows, como a versão instalada.

Se o Windows perguntar sobre o firewall na primeira transmissão, permita: é a conexão direta com quem assiste.

## Servidor

O app depende do Worker do Keep (projeto separado), que precisa das rotas `/api/app/oauth` e `/api/app/rooms`, do redirect `http://127.0.0.1:53682/callback` no portal do Discord e das variáveis `DISCORD_APPLICATION_ID` e `DISCORD_CLIENT_SECRET`. No Discord, o comando `/app` entrega o link para baixar o instalador. Nenhum segredo fica no app nem neste repositório.

O endereço do servidor é fixado na compilação pela variável `KEEP_SERVER_URL` e pode ser trocado em **Configurações**.

## Compilar

Precisa do [Rust](https://rustup.rs) e das Ferramentas de Build do Visual Studio 2022 (carga "Desenvolvimento para desktop com C++", que inclui o CMake). O CMake precisa estar no `PATH` (o "Developer PowerShell" já resolve).

```powershell
cd app
$env:KEEP_SERVER_URL = "https://seu-keep.workers.dev"
cargo test
cargo build --release      # target\release\keep.exe
```

Instalador, com o [Inno Setup 6](https://jrsoftware.org/isinfo.php), a partir da raiz:

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /DAppVersion=0.1.0 installer\keep.iss
```

## Publicar uma versão

1. No GitHub, em **Settings → Secrets and variables → Actions → Variables**, crie `KEEP_SERVER_URL`.
2. Atualize `version` em `app/Cargo.toml`, rode `cargo build` e faça o commit (incluindo o `Cargo.lock`).
3. Crie e envie a tag: `git tag v0.1.0` e `git push origin v0.1.0`.

O GitHub Actions testa, compila, gera o instalador e publica a Release. O app avisa quando existe uma versão mais nova.

A partir da 0.1.3, **Atualizar e reiniciar** baixa e verifica a atualização no próprio
app, tanto instalado quanto portátil. Antes da primeira publicação, configure as
chaves conforme [Atualizações](design/UPDATES.md). Essa assinatura dos pacotes não
é a assinatura digital do Windows.


## Diagnóstico

O registro da última execução fica em `%APPDATA%\Keep\keep.log` (na versão portátil, em `data\keep.log`).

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
