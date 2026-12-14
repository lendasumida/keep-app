# webrtc-ice 0.17.3 (cópia ajustada)

Origem em crates.io, pacote `webrtc-ice` 0.17.3, sob licença MIT ou Apache-2.0.
Os exemplos foram removidos do Cargo.toml.

## Leitura UDP no Windows

Uma porta fechada pode produzir um erro ICMP numa leitura UDP posterior.
A biblioteca encerrava a leitura e o Firefox não conseguia conectar.
O ajuste em agent_internal.rs ignora esse erro. O teste tests/closed_port.rs
do app cobre o caso.

## Identidade da rota selecionada

Na busca, comparar o endereço já resolvido, a porta, a rede e o componente.
Um nome mDNS preserva seu texto original mesmo depois de set_ip. Uma
sondagem que chega antes do anúncio pode formar um par peer reflexive.

O seletor e a escrita mantêm o par original. A consulta de rota e seu callback
passam a reportar a identidade sinalizada quando houver correspondência única
para o mesmo destino UDP. Um relay coincidente prevalece. Reiniciar o ICE
descarta a associação e invalida resoluções assíncronas anteriores.
A inclusão de um par confere a geração sob a trava da lista de pares. O
reinício limpa essa lista depois de invalidar a geração antiga, inclusive
quando um anúncio já havia copiado os candidatos locais.

Ao atualizar a dependência, verificar o teste de porta fechada, os testes
keep_ e resolved_mdns_host no módulo agent_test da cópia e o teste
fhd_live_only_recovers_after_matching_late_announcement no app antes de
remover esta pasta ou a substituição em [patch.crates-io].

## Duas interfaces no mesmo computador

O Edge pode enviar verificações do mesmo socket UDP para vários IPs do
próprio PC. O Windows usa como origem o IP de destino local, que pode
diferir do IP vinculado ao nome mDNS. A identidade continua incerta até
que o agente tenha recebido verificações autenticadas nas duas interfaces.

Para essa associação, o IP de origem de cada verificação deve ser idêntico
ao IP local do socket que a recebeu. A porta do navegador, o componente e
a preferência local ICE precisam coincidir entre as duas verificações e o
anúncio mDNS. A prioridade segue a [seção 7.1.1 da RFC 8445](https://www.rfc-editor.org/rfc/rfc8445.html#section-7.1.1).
Um conflito, relay correspondente ou reinício invalida essa associação.
O destino usado para enviar os pacotes permanece o par eleito pelo ICE.

As verificações de regressão `keep_same_machine_` usam requisições STUN
com integridade válida e inválida. Para exercitar a bancada com vídeo e
mDNS reais, use o teste opcional `edge_adaptive_two_viewers` do Keep.
