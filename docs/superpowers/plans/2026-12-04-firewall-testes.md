# Caminho fixo para os testes do Keep no Windows

> Execução neste contexto, com as etapas abaixo verificadas na ordem.

**Objetivo:** reutilizar a decisão do Firewall entre recompilações dos testes.

**Arquitetura:** o runner de `app/.cargo/config.toml` chama `app/.cargo/run-tests.cmd`. O `.cmd` ancora o caminho de `run-tests.ps1` na pasta do script, independentemente de onde o Cargo foi chamado. O PowerShell executa os artefatos de teste do Cargo pelo caminho fixo, guardando uma trava até o processo terminar; executáveis normais passam pelo caminho original.

**Tecnologia:** Cargo stable MSVC e Windows PowerShell.

**Design:** [Caminho fixo para os testes do Keep no Windows](../specs/2026-12-04-firewall-testes-design.md).

## Verificação

- [x] Com um projeto Rust pequeno em uma pasta temporária, demonstrar que dois alvos de teste do Cargo hoje veem caminhos diferentes do caminho fixo pelo `current_exe()`.
- [x] Configurar o runner e implementar a cópia para `%LOCALAPPDATA%\Keep\cargo-tests\keep-tests.exe`. Identificar nomes de artefato com o sufixo de hash do Cargo, propagar os argumentos aceitos pelo lançador e o código de saída e proteger a cópia e execução com uma trava por arquivo.
- [x] Reexecutar os dois alvos e cobrir argumentos com espaços e aspas, código de saída não zero, execução normal pelo caminho original (inclusive a partir de subpastas) e concorrência no caminho fixo.
- [x] Na revisão, reproduzir a mudança de política de PowerShell em `cargo run` e o erro de compartilhamento após encerrar o runner. Fixar a classificação no lançador e verificar que a política de `cargo run` é preservada e que ambos os casos de arquivo ocupado são recuperados.
- [x] Explicar no `README.md` onde ficam os testes e o que acontece no primeiro aviso. Formatação e Clippy passaram; a suíte teve 259 testes aprovados e um ignorado. A suíte e a repetição de `relay_route` reaproveitaram as regras já registradas, sem criar novas regras no Firewall.
