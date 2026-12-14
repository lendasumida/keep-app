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

Ao atualizar a dependência, verificar o teste de porta fechada, os testes
keep_ e resolved_mdns_host no módulo agent_test da cópia e o teste
fhd_live_only_recovers_after_matching_late_announcement no app antes de
remover esta pasta ou a substituição em [patch.crates-io].
