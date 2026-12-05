# Captura de monitor em modo de compatibilidade — implementação

> **Para agentes:** executar com `superpowers:executing-plans` ou `superpowers:subagent-driven-development`.

**Objetivo:** disponibilizar a captura alternativa de monitor, com cursor visível no vídeo quando fornecido separadamente pelo DXGI.

**Arquitetura:** a preferência em `config.rs` chega a `VideoSettings` e `Grabber`. O backend em `video/desktop.rs` mantém a duplicação da saída escolhida e usa `video/desktop_cursor.rs` para interpretar formas de ponteiro. O restante do pipeline continua recebendo `Picture`.

**Tecnologias:** Rust, egui, windows-rs, DXGI Desktop Duplication e Direct3D 11.

**Design:** `docs/superpowers/specs/2026-12-04-monitor-compatibilidade-design.md`.

## Restrições

- O método atual é o padrão em configurações existentes e continua sendo o único método para janelas.
- Um erro de DXGI não troca a fonte nem o método por conta própria.
- Evitar leitura de quadros da GPU pela CPU; manter a cadência de transmissão existente.

## Pontos de revisão

- Janela escolhida com o modo de monitor ligado: deve usar a API de janela.
- Configuração antiga sem preferência: deve manter a captura padrão.
- Ponteiro parcial, máscara monocromática ou cor invertida: a sobreposição não passa do quadro nem duplica o ponteiro.
- Monitor girado: o vídeo mantém a orientação lógica do desktop.
- Troca de resolução, perda temporária ou monitor removido: não recapturar uma saída diferente; restaurar apenas após conferir a identidade.
- Mudança de formato ou recuperação do encoder na mesma saída: não tentar abrir simultaneamente uma segunda duplicação nela.

## Tarefa 1 — Método e seleção

**Arquivos:** `app/src/config.rs`, `app/src/ui/{stream,mod}.rs`, `app/src/video/{capture,pipeline}.rs` e os chamadores de `VideoSettings` em `app/examples`.

- [x] Testar a leitura de uma preferência antiga e a escolha de método para monitor, janela e padrão de teste.
- [x] Adicionar `MonitorCapture::{Standard, Compatibility}` à configuração e encaminhá-lo por `VideoSettings::monitor_capture`. Mostrar a opção na seção Tela ao selecionar um monitor; a preferência é ajustável antes da live.
- [x] Fazer `Grabber::open_verified` encaminhar apenas `SourceId::Monitor` no modo de compatibilidade para `DesktopCapture`. Registrar falhas das opções WGC sem interromper o método padrão.

## Tarefa 2 — Quadros e ponteiro do DXGI

**Arquivos:** `app/src/video/{desktop,desktop_cursor,capture,mod}.rs`, shader de composição de desktop no módulo de vídeo e feature Direct3D Fxc em `app/Cargo.toml`.

- [x] Testar a decodificação de `COLOR`, `MASKED_COLOR`, `MONOCHROME`, pitch com preenchimento e dados truncados. Verificar a orientação das quatro rotações com pixels assimétricos.
- [x] Implementar `DesktopCapture::new(gpu, monitor, expected)`, `size` e `picture`. Confirmar a identidade única do monitor e obter um quadro antes de aceitar a captura; depois usar `AcquireNextFrame(0)` e garantir `ReleaseFrame`. Em perda temporária, esperar o retorno da mesma saída verificada. Se a placa deixar de responder, informar a falha.
- [x] Compor rotação e cursor na GPU com formas validadas e metadados do DXGI. Reutilizar as texturas enquanto suas dimensões não mudarem. Compartilhar a duplicação da mesma saída durante a troca de formato e a recuperação do encoder.
- [x] Executar o teste local de captura e codificação de um monitor sem rede, incluindo a mudança de formato com a mesma saída.

## Tarefa 3 — Verificação

- [x] Conferir configuração, textos, troca de janela/monitor e mensagens de erro na integração.
- [ ] Rodar `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets -- -D warnings` e `cargo build --release` na pasta `app`. Usar o desktop local para a prova de captura, sem iniciar live.
- [ ] Informar separadamente o que foi testado e o que depende do Windows 10 com LoL.
