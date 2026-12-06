# Caminho fixo para os testes do Keep no Windows

O Firewall do Windows lembra a escolha pelo caminho do executável. Os avisos mais recentes eram de testes do Cargo, que ganharam nomes e diretórios novos entre compilações. O executável portátil é tratado separadamente.

## Abordagens

- Usar o runner do Cargo no Windows para copiar os executáveis de teste para um caminho fixo antes de rodá-los. Mantém o comando `cargo test`, funciona com recompilações e worktrees e exige no máximo uma escolha inicial no Firewall para esse caminho.
- Desativar avisos do Firewall no perfil de rede também afeta outros programas. Mudar os testes para simular toda a rede deixaria de exercitar o comportamento real do Windows. A escolha é o runner.

O caminho fica em `%LOCALAPPDATA%\Keep\cargo-tests\keep-tests.exe`, separado do app. O runner preserva o diretório de trabalho, o código de saída e os argumentos aceitos pelo lançador `.cmd` do Cargo no Windows; uma trava protege a cópia contra execuções simultâneas. Se o runner anterior for encerrado enquanto um teste ainda usa o arquivo, a cópia aguarda que o Windows libere o executável. `cargo bench` usa o mesmo caminho fixo. `cargo run` continua abrindo o executável original, inclusive de uma subpasta, sem iniciar o PowerShell. A passagem por `.cmd` segue a restrição do Windows para argumentos com quebras de linha. O projeto não cria nem altera regras de Firewall e não precisa de privilégios de administrador.
