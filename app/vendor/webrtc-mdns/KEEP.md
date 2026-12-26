# webrtc-mdns 0.17.3

Cópia do pacote de crates.io com licenças MIT e Apache-2.0. O manifesto
omite exemplos e dependências de desenvolvimento usadas só pelos exemplos.
SHA-256 de origem `a904897c6eb7fd770bec8dc26c4b8c0c21715d6f0e3047e5e6e45816a4fd027f`.

## Resolução no Keep

O Edge pode responder por uma interface e anunciar outra no registro A
ou AAAA. O endereço usado no ICE deve vir desse registro. O código original
usava o remetente do pacote e relia o cabeçalho da primeira resposta.
A alteração em `src/conn/mod.rs` consome cada registro e ignora dados
incompletos, consultas e endereços sem validade.

Ao atualizar a biblioteca, rodar os testes `keep_mdns_` desta cópia
e `edge_adaptive_two_viewers` do app em Windows com mDNS habilitado.

O CI roda os `keep_mdns_`. Os originais ficam de fora por abrirem a porta
5353, que pode estar em uso. O `Cargo.lock` desta pasta nasceu do
`app/Cargo.lock`. Para refazê-lo, ver o KEEP.md do `webrtc-ice`.

```powershell
cargo test --locked --manifest-path vendor/webrtc-mdns/Cargo.toml --lib -- keep_mdns_
```
