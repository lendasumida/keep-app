# webrtc-ice 0.17.3 (cópia ajustada)

Origem em crates.io, pacote `webrtc-ice` 0.17.3, sob licença MIT ou Apache-2.0.
Os exemplos foram removidos do Cargo.toml, com as dependências de
desenvolvimento que nenhum teste usa.

## Testes no CI

O `Cargo.lock` desta pasta só serve aos testes dela: o app usa o dele. Nasceu
do `app/Cargo.lock`, para testar com as versões que vão no executável. A
exceção é o `webrtc-mdns`: aqui entra o original, não a cópia ajustada. Para
refazer, copie o do app para cá, rode `cargo metadata` sem `--locked` e corrija
com `cargo update --precise` o que ficar diferente. A partir de `app`:

```powershell
cargo test --locked --manifest-path vendor/webrtc-ice/Cargo.toml --features keep-wire-test --lib -- keep_ resolved_mdns_host
```

Os testes originais abrem portas e percorrem as interfaces de rede da máquina,
por isso o CI roda só os do Keep.

## Leitura UDP no Windows

Uma porta fechada pode produzir um erro ICMP numa leitura UDP posterior.
A biblioteca encerrava a leitura e o Firefox não conseguia conectar.
O ajuste em agent_internal.rs ignora esse erro. O teste tests/closed_port.rs
do app cobre o caso.

## Componentes na mesma porta

O SDP pode anunciar RTP e RTCP com o mesmo endereço e porta. Se o anúncio
de RTCP chegasse primeiro, a busca podia selecionar o componente 2 para
um socket do componente 1. O tráfego atualizava o horário de recepção do
componente 1 e o ICE declarava o outro inativo logo após conectar.
Só formamos pares entre componentes iguais e distinguimos os componentes
na busca do par, mesmo quando ambos usam a mesma porta.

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

## Tráfego da bancada local

A dependência de desenvolvimento do Keep ativa `keep-wire-test` só no teste.
Em cada processo isolado, `keep_wire::snapshot()` soma os datagramas de todos
os candidatos UDP do emissor. Use um único ensaio por processo e subtraia
duas leituras para medir a janela. Cada direção inclui áudio, vídeo, canais
de dados, verificações ICE e demais pacotes desses sockets. A leitura de
entrada ocorre antes da validação de cada pacote. A de saída conta somente
escritas completas aceitas pelo socket, antes das perdas impostas em B.

Os campos `sentBytes` e `receivedBytes` contam a carga UDP. `sentWireBytes` e
`receivedWireBytes` acrescentam os cabeçalhos básicos de IP e UDP, 28 bytes em
IPv4 e 48 em IPv6 por datagrama. Ficam fora do cálculo a fragmentação IP,
opções e extensões, a camada de enlace e outros sockets, inclusive de coleta
STUN ou mDNS. Os contadores não guardam endereços nem conteúdo. Descarte a
janela se `unsupported` (relay, TCP ou família incerta) ou `sendErrors`
(falha, escrita curta ou tempo esgotado no envio de verificação STUN)
aumentarem. Os testes `keep_wire_` cobrem os totais, a concorrência e os
casos sem medição válida.
