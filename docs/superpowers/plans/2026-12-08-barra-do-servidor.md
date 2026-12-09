# Barra do servidor

**Objetivo:** o servidor sai do conteúdo e vira uma barra fixa no topo da tela inicial, com a
foto do servidor, a lista e a engrenagem de opções. Desenho aprovado pelas prévias.

**Arquivos**
- `ui/server_bar.rs` (novo): a barra, a lista, a foto/iniciais, o cadeado e a engrenagem.
- `ui/guilds.rs`: `guild_section` vira `guild_panel`, que só desenha quando há o que dizer
  (adicionar o Keep, nenhum servidor, erro, aviso). O seletor antigo sai.
- `ui/view.rs`: painel de cima antes da barra lateral, só com login e na tela inicial.
- `ui/sidebar.rs`: os ícones dos servidores entram nas fotos pedidas e mantidas.

**Medidas:** barra 58; foto 44 com centro em x=36 (coluna dos avatares); nome em x=90 (margem
do conteúdo); engrenagem 42 terminando a 22 da borda.

**Regras**
- No ar: cadeado, sem lista, dica "Pare a transmissão para trocar de servidor."
- Engrenagem só para admin do servidor escolhido, dica "Opções do servidor"; escondida enquanto
  se adiciona o Keep (o painel de baixo tem a própria).
- Sem lista: a barra diz "Consultando os servidores…", "Servidores indisponíveis" ou
  "Nenhum servidor com Keep".

**Testes** (`ui/tests.rs` e `ui/server_bar.rs`): posição da barra, trava no ar, ícones pedidos e
mantidos, iniciais.
