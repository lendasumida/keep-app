# webrtc-sctp 0.17.3 no Keep

Cópia do pacote de crates.io, SHA-256
`190e2985eddccc80353de2441c6878ef84ffe2e12beef5aba2e9d4207ffff1e5`.
Licenças MIT e Apache-2.0 incluídas. O manifesto omite os exemplos e a
dependência de desenvolvimento clap que eles usavam.

O app habilita `keep-control` como dependência normal em todas as
compilações. As duas correções também protegem clientes v1 sem extensões.
Verifique a configuração de produção, sem unificar as dependências dos
testes, com `cargo tree --locked -e normal,build,features -i webrtc-sctp`.
A feature opcional `standby` do app também habilita `keep-pending`.

## Intervalo entre mensagens

O SCTP compartilha a fila de envio entre os dois canais. O vídeo binário
sem ordem produz mensagens continuamente. A preferência original por
mensagens sem ordem podia impedir a saída das verificações de rota,
mesmo com o monitor do transmissor pontual e a rede desocupada.

Em `src/queue/pending_queue.rs`, uma mensagem de texto WebRTC no início
da fila ordenada tem prioridade no limite entre mensagens. Um fragmento
já selecionado mantém sua vez até o final da mensagem. A ordem de cada
fluxo, a janela de congestionamento, a confiabilidade e os limites de
bytes permanecem os mesmos. O Keep só envia textos pequenos de controle
por este caminho. Reavaliar a prioridade antes de enviar dados volumosos
como texto. A precedência só se aplica depois de enfileirar. Um fragmento
de vídeo já aguardando espaço ainda pode atrasar a admissão do controle.

## Cancelamento de uma escrita

Em `src/stream/mod.rs`, a operação reserva espaço antes de atribuir
sequência e aumentar o saldo. O trecho que efetiva a mensagem curta na
fila é síncrono. Se o prazo vencer aguardando espaço, a próxima escrita
não herda um buraco na sequência nem um saldo permanente. Isso evita
bloquear uma retomada depois da drenagem. O app continua cobrando as
mensagens aceitas até que sejam baixadas pelo SCTP.

A alteração de cancelamento cobre mensagens menores que
`QUEUE_APPEND_LARGE`. Os fragmentos do Keep têm no máximo 16 KiB e o
controle até 512 bytes. O caminho original de mensagens maiores permanece
fora dessa garantia.

## Fila de vídeo ainda por enviar

Na variante `standby`, a feature `keep-pending` limita a admissão de
mensagens binárias não ordenadas sem retransmissão, de até 16 KiB.
Só entram quando o total pendente, incluindo a nova mensagem, cabe em
16 KiB. A verificação ocorre antes de reservar os bytes e gerar os
fragmentos. A espera libera a trava para o texto do controle.

O espaço volta quando o SCTP retira cada fragmento da fila para transmitir.
Os dados em voo continuam contabilizados até a confirmação. A janela de
congestionamento e o teto geral de 128 KiB não mudam. O objetivo é evitar
que um envio de vídeo já cancelado continue ocupando a conexão do perfil
leve. A regra vale também para a sonda de capacidade, que usa o mesmo
tipo de mensagem e continua limitada pelo prazo de cada parcela.

## Verificação ao atualizar

A partir de `app`, executar os testes locais de regressão e os testes
originais cujos dados acompanham o pacote, na configuração do app publicado
e na da variante `standby`. O CI roda os dois comandos.

```powershell
cargo test --locked --manifest-path vendor/webrtc-sctp/Cargo.toml --features keep-control --lib -- --skip fuzz_artifact_test
cargo test --locked --manifest-path vendor/webrtc-sctp/Cargo.toml --features keep-pending --lib -- --skip fuzz_artifact_test
```

As duas funções em `src/fuzz_artifact_test.rs` dependem de diretórios
`fuzz/artifacts` ausentes no pacote publicado. Para avaliar a remoção da
cópia, repetir também o ensaio de dois receptores do Keep com entrada a
3,5 Mbps, mais 60 ms de ida e volta e liberação na mesma conexão.
