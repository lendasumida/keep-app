# T9 — bancada de rede Implementation Plan

**Goal:** preparar a dupla remota antes da presença dos participantes.

**Architecture:** teste Rust ignorado derivado da T8, página dedicada e supervisor Node com convites em memória.

**Tech Stack:** Rust, WebRTC, WebCodecs, JS, cloudflared.

**Spec:** [Dupla remota](../specs/2026-12-13-keep-fhd-remota-design.md)

## Global Constraints

Sem commits, túnel ativo, STUN real, live ou alteração do produto durante a preparação. Preservar a T8. Dois encoders, teto 32.000 kbps e 8.000 por rota incerta.

## Review Focus

1. Isolamento, convites de uso único, expiração e ausência de dados sensíveis.
2. Exigir rota direta bilateral, sem relaxar a T8 ou os limites.
3. Não aprovar com apenas um receptor, métricas ausentes ou interrupção.
4. Confirmações em lote, velhas ou de outra rodada não podem apagar uma espera vencida nem autorizar progresso fictício.
5. Uma falha do principal antes da oferta do leve deve chegar aos dois, sem confiar em texto recebido nem aguardar indefinidamente.

### Task 1: Preparar a sessão remota

**Files:** `app/src/rtc*.rs`, `scripts/keep-fhd-{sync,delivery,remote}*`.

**Interfaces:** `fhd_dual_remote`, `start(api,invite)`, `trickle` em modo remoto explícito; supervisor `keep-fhd-remote-run.mjs`.

- [x] Testar recusa de candidatos impróprios, autenticação, pareamento e métricas ausentes antes da implementação.
- [x] Especializar transporte e sinalização no teste ignorado, reaproveitar o protocolo da dupla.
- [x] Preparar a página, convites e encerramento automático com filtro de métricas.
- [x] Verificar com `node --test scripts/keep-fhd-remote.test.mjs`, testes Node do projeto, `suite-local.ps1`, Clippy, formato, release de teste `--no-run` e revisão. Esperado: verde, nenhuma sessão publicada.

### Resultado da preparação

Pré-voo offline aprovado, rodada entre redes pendente. SHA-256 `0D77561D8A6F9694BA0F0B5B61EBB6E7035F61352482447D281EAB3CB233ED36`, cópia `keep-fhd-0d77561d.exe` no `CARGO_TARGET_DIR` isolado de T1. Verificação `node .superpowers/sdd/2026-12-13-keep-fhd-remota/preflight.cjs`: 12 recursos embarcados e cinco testes offline do release. Controles R3/T84/T84-test/B1-test, `47BDCFA5` e `6487CE28` conferidos. Suíte local: 840 Rust, 27 ignorados e três integrações excluídas; 230 Node. Clippy, formato e diff sem erro.

Após revisão, a saída exige novo desafio depois da última fronteira de cada receptor, releitura no navegador e confirmação do par ainda conectado pelo Host. Candidatos sem base privada; painel com cópia sem histórico nem sincronização; os resumos dos três minutos são mantidos quando há pausa ou congelamento. Painel verificado em memória com dados fictícios. Nenhuma conexão externa de mídia ou sinalização foi ensaiada.

## Operação após disponibilidade confirmada

1. Usar o executável de testes dedicado e o SHA-256 registrado no pré-voo. `node scripts/keep-fhd-remote-run.mjs --check <exe> <sha>` é estritamente offline. `cloudflared` oficial 2026.12.0 no temporário do operador, verificado contra o digest publicado na release.
2. Somente depois da confirmação dos participantes: `node scripts/keep-fhd-remote-run.mjs --participantes-prontos <exe> <sha> <evidência-nova.json>`. A trava `.started` impede sobrescrever uma tentativa. Não redirecionar nem executar o teste ignorado diretamente. Fechar o painel cancela a sessão.
3. O emissor usa o painel para copiar e enviar cada convite em privado. Amigo: PC em outra rede com Chrome ou Edge; celular: Chrome no Android, 4G, Wi-Fi desligado. Abrir no navegador, não na prévia do mensageiro. Clicar em **Entrar no teste** nos dois dentro de seis minutos desde a abertura do painel. Manter a tela ligada e a página visível até o fim.
4. Confirmar encerramento dos processos, zero sessões de encoder e conferir a evidência. Se a conexão direta não fechar, não atribuir FPS nem aprovação. As condições das redes são informadas pelos participantes. Não persistir identificadores dos aparelhos ou das rotas.

### Task 2: Preservar a causa da interrupção remota

**Arquivos:** `scripts/keep-fhd-delivery.mjs`, `scripts/keep-fhd-remote-run.mjs`, testes correspondentes, `app/src/rtc_fhd_{remote,dual}.rs`.

**Interface:** `stop` de falha com diagnóstico categórico opcional; o Host fixa o papel pelo socket, filtra os campos e envia `KEEP_FAILURE` ao operador. O resultado continua inconclusivo.

- [x] Reproduzir o texto da captura com falhas distintas e testar descarte de valores livres.
- [x] Conservar o código específico no receptor, no Host e na evidência de interrupção. Não alterar os critérios da conexão ou da medição.
- [x] Conferir offline os testes Node, suíte Rust local, formato, Clippy e release de teste. Preservar `0D77561D`, `task-9.json` e `task-9b.json`. Não iniciar outra sessão.

**Achado:** na segunda tentativa, o PC exibiu vídeo segundo o participante. O Android mostrou `falha: conexão direta`. O texto foi reproduzido offline com três causas diferentes; não permite atribuir a falha ao 4G, ao NAT ou ao navegador. A evidência original continua inconclusiva. Na revisão, corrigidos também a prioridade da causa final sobre uma pendência intermediária e o descarte de `stop` durante a espera de outro convite.

**Próxima rodada, só com nova confirmação:** usar `keep-fhd-82476b7e.exe` no diretório de destino da T1, SHA-256 `82476B7E2B2B81BEDE8B1312C4260D54B642EEA4982F9613180B7AB18CFB0C6B`, evidência nova `task-9c.json`. Pré-voo sem publicação: 12 recursos, 7 testes do release, 842 Rust no recorte local e 231 Node; formato e Clippy aprovados. Código `hidden` apenas no teste sintético de saída antes do pareamento, não observado na rede real.

**Rodada autorizada `82476B7E`, inconclusiva.** Pareamento concluído, 44,056 s totais, nenhuma janela qualificada. Na primeira verificação do Android, o navegador informou par `succeeded`, local `srflx`, remoto `prflx`. A validação exigia destino `srflx` e recusou com `remote.kind`, sem emitir prova. Só o primeiro código é conservado. Reprodução offline demonstrou o mesmo código com destino idêntico, divergente ou oculto; não se pode confirmar qual ocorreu. Túnel fechado e zero sessões de encoder. Evidência `task-9c.json`, SHA-256 `67B8C439D2821E8CB2A575EFAD63C9D35ED316C81008B699A3D69CC23ED80F36`.

### Task 3: Reconhecer o destino direto comprovado no Chrome

**Arquivos:** `scripts/keep-fhd-sync.mjs`, `scripts/keep-fhd-remote.test.mjs`.

**Interface:** `selected` e `pendingPair` usam a identidade do candidato remoto observado na T9. Sinalização e prova `trickle.check` preservadas.

- [x] Em `remote()`, reproduzir local `srflx` e destino `prflx`: `await f.check(1); assert(f.ice.proved)` deve falhar antes do ajuste. Cobrir releitura, encerramento e recusas por endereço ausente ou divergente, porta diferente, relay, mudança de tipo e sinalização não STUN.
- [x] Aceitar o tipo observado só na T9 com o mesmo destino público, guardar o tipo na chave efêmera e usá-lo nas releituras. Sem alteração de autorização no Host.
- [x] Verificar `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, formato, Clippy, release ignorado `--no-run`, `preflight.cjs` e revisão. Esperado: zero falhas e versão anterior preservada.
- [x] Repetir uma vez conforme autorização após a terceira rodada. `task-9d.json`: inconclusiva, aba do Android oculta antes do pareamento, nenhuma verificação de rota. Encerramento confirmado, zero encoders. Testes pausados. Retomar apenas com nova confirmação, usando `keep-fhd-13653465.exe` (SHA-256 `136534655B275B57F00A89F6F742B932A1DC97CE7F010043A205AC8813AF3385`) e evidência nova.

**Retomada autorizada, `task-9e.json`, inconclusiva.** Ambos pareados, primeira imagem e etapa de medição alcançadas em cada navegador. Ambos mostraram `expired`; o operador não recebeu diagnóstico nem relatórios de conclusão. Duração total 303,655 s, sem evidência do tempo de mídia isolado. Encerramento confirmado, zero encoders. Não há evidência para apontar o primeiro componente a falhar, aprovar o desempenho ou atribuir o ocorrido ao 4G.

### Task 4: Renovação sem espera extra e diagnóstico de expiração

**Arquivos:** `app/src/rtc_fhd_{dual,remote}.rs`, `scripts/keep-fhd-{sync,remote-run}.mjs`, `scripts/keep-fhd-{delivery,remote}.test.mjs`.

**Interface:** somente T9, `Ice::renewal` devolve o prazo do próximo desafio ou `None`. `KEEP_FAILURE` conserva a primeira causa, sem texto livre. Sem mudar `t7_check`, `t7_reply`, `LEASE` nem os critérios de aceite.

- [x] Reproduzir a perda do prazo com duas respostas de 610 ms. Testar prazos independentes, pendência, T8 e saída, recusa aos 1.500 ms, categorias do navegador e falha sem `stop`.
- [x] Programar a renovação individual em `emissão + 500 ms` só após prova válida, preservando o ciclo de estado para conexão inicial, pendências e saída.
- [x] Classificar interrupções e conservar a etapa do emissor, duração desde o pareamento e tempos relativos do último desafio, mesmo em erro interno. Não autorizar dados com diagnóstico.
- [x] Verificar com `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, formato, Clippy, release `--no-run`, pré-voo e revisão; zero falhas, sem publicação. Preservar `13653465` e a evidência `task-9e.json`.

**Resultado offline:** 844 Rust no recorte local, 237 Node, 9 testes do release e 12 módulos verificados. Corrigida a espera adicional na simulação (1.610 → 1.220 ms), mantida a recusa aos 1.500 ms. O supervisor conserva o primeiro evento e anexa detalhes de encerramento. A quinta rodada permanece inconclusiva. Próxima rodada somente com nova confirmação, `keep-fhd-2472d49a.exe`, SHA-256 `2472D49A0BAA3730394C3BF8A9DD6C51FD98940261F76F9ACE50E507FC5BDA9F`, evidência nova `task-9f.json`.

**Sexta rodada autorizada (`task-9f.json`): inconclusiva.** O PC apresentou imagem e confirmou três desafios, depois comunicou `playback` antes do início do perfil leve. Última prova com idade de 166 ms, zero janelas. Não houve medição prolongada. Encerramento conferido.

### Task 5: Espera limitada por vaga no WebCodecs

**Arquivos:** `scripts/keep-fhd-{decoder,playout,delivery}.mjs`, `scripts/keep-fhd-delivery.test.mjs`, `app/src/rtc_fhd_remote.rs`.

**Interface:** `createContinuousDecoder` informa ocupação e sinaliza vaga ao `playout` do PC da T9. `reject(code)` mantém o protocolo de controle e entrega categoria ao `stop`, filtrada no Host.

- [x] Reproduzir a recusa do quinto quadro depois de uma imagem apresentada. Testar ordem, confirmação, pressão interna, tempo máximo, limpeza na lacuna, recusa por PTS, decodificação e desenho sem texto livre.
- [x] Conservar o quadro comprimido na fila existente enquanto não houver vaga. Cancelar com a cadeia e distinguir as categorias sem alterar os limites.
- [x] Conferir no Chromium local com H.264 sintético, sem rede externa. Comparar com a implementação anterior. Executar `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, formato, Clippy, release de teste `--no-run`, `preflight.cjs` e revisão; esperar zero falhas. Preservar `2472D49A` e `task-9f.json`. Não abrir outra sessão.

**Resultado offline:** Chromium 159.0.8154.6, H.264 sintético 1920×1080 em memória, um quadro apresentado seguido de sete entregues juntos. Antes: rejeição após o primeiro. Depois: oito decodificados, último desenhado, pico de quatro entradas, espera máxima de 3 ms na verificação final. Não equivale a oito desenhos nem mede 60 FPS sustentados. A causa da sexta rodada não está comprovada. 845 Rust no recorte local, 245 Node, 10 testes do release e 12 módulos conferidos. Próxima rodada somente após nova confirmação: `keep-fhd-590de094.exe`, SHA-256 `590DE0940A648B5396E319E4B13789FD4E156138794B84ECC942D952DDDC953F`, evidência nova `task-9g.json`.

**Sétima rodada autorizada (`task-9g.json`): inconclusiva.** O Android indicou aba oculta antes do pareamento. Sem transmissão ou medição. Encerramento confirmado, zero encoders. Se houver nova confirmação, usar convites novos e `task-9h.json`.

**Complemento:** o PC mostrou `Web Audio · probe` antes de se identificar. O usuário desligou a tela do Android depois, enquanto ainda aguardava.

### Task 6: Corrigir a entrada e revisar o pareamento

**Arquivos:** `scripts/keep-fhd-delivery{,.test}.mjs`, `app/src/rtc_{browser_test,fhd_remote}.rs`.

**Interface:** `start(api,invite)` envia uma vez `start` com papel e chave. Campo opcional `failure` aborta antes de `ready` após `claim`; `failure` no Rust só exporta categorias fechadas.

- [x] Reproduzir no Node falhas de contexto, retomada, módulo, sonda, espera, abertura WSS e criação de conexão. Verificar um único primeiro quadro, recuperação transitória, limpeza e ausência de texto livre. Em Rust comprovar que chave incorreta não interrompe, falha autenticada não pareia e a segunda URL fixa serve apenas o módulo.
- [x] Corrigir `start` e `admit`, uma repetição de módulo dentro dos 8 s e uma de WSS antes do envio, 5 s por tentativa, sem alterar o prazo global de 180 s. Conferir achados da revisão com testes. Inclui `scripts/keep-fhd-remote-run.mjs` (prazo após confirmação do painel) e `app/src/rtc_fhd_dual.rs` (Ping/Pong da T9).
- [x] Verificar com `node --test scripts/keep-fhd-delivery.test.mjs scripts/keep-fhd-remote.test.mjs`, Chromium offline, suíte Node `scripts/keep-*.test.mjs`, `suite-local.ps1`, formato, Clippy, release de teste, `preflight.cjs` e revisão. Esperado: zero falhas, sem publicação, preservar `590DE094` e `task-9g.json`.

**Resultado offline:** 849 Rust, 264 Node, 14 testes release e 12 módulos. Chromium 159 confirmou entrada normal, recuperação de uma indisponibilidade do módulo e recusa específica em duas. A revisão final levou a dois testes de suspensão transitória do contexto na entrada. Próxima rodada somente após confirmação e conferência de zero sessões de encoder: `keep-fhd-928b8820.exe`, SHA-256 `928B882056A0122507F21FA34D638DE3A967956FA653DC3E61618D1496AD6AE8`, `task-9h.json`. Sem confirmação da causa histórica do PC ou da entrega pela internet.

**Oitava rodada autorizada (`task-9h.json`): inconclusiva.** Pareamento concluído, ambos chegaram à medição. PC informou `transport` antes de completar a primeira janela. 168/168 e 153/153 provas, zero relatórios. Encerramento confirmado.

### Task 7: Cadência parcial e origem da interrupção

**Arquivos:** `scripts/keep-fhd-{channel,dual,delivery,remote-run}.mjs`, testes `keep-fhd-{dual,delivery,remote}.test.mjs`, `app/src/rtc_fhd_{remote,dual}.rs`.

**Interface:** `partial` em provas e término da T9. Host verifica a prova antes de emitir `KEEP_PARTIAL`, filtra por papel autenticado, limita campos e extrai o motivo do emissor na saída. Supervisor separa `partial` dos `reports`.

- [x] Testar antes de implementar: rajada e pausa em andamento, diferença entre FPS de saída e de apresentação, contador RTP ausente ou reiniciado, término do controle e vídeo, filtro de campos, queda sem `stop`, ausência de aprovação parcial.
- [x] Implementar e verificar com `node --test scripts/keep-fhd-dual.test.mjs scripts/keep-fhd-delivery.test.mjs scripts/keep-fhd-remote.test.mjs` e `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_`. Reusar as provas e conservar a falha mais específica.
- [x] Revisar, verificar Chromium offline, `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, Clippy, formato, diff, release de testes e `preflight.cjs`. Esperado zero falhas. Preservar `928B8820` e `task-9h.json`, sem convites.

**Leitura:** `partial.viewer` e `partial.light` contêm até 550 amostras por papel. FPS cumulativos a partir de 500 ms, incluindo aquecimento. Apresentação desde o primeiro desenho ou callback de vídeo distinto; decodificação desde a primeira saída no PC ou entre leituras RTP contínuas no Android. `maxPauseMs` inclui pausa em curso. `skipped`, `queueDrops`, `gaps` e `rtpDropped` são contadores distintos, não somar. Na interrupção, consultar também `sender` no erro do Host ou nos `details`. Somente `reports` completos qualificam.

**Resultado offline:** 851 Rust, 279 Node, 16 testes de release, 12 recursos. Próxima rodada somente após confirmação: `keep-fhd-890c47bb.exe`, SHA-256 `890C47BBAD0A62F55A785ACE908C91FF8BEFF35AEB8955588476BA3BBC6BC59E`, `task-9i.json`.

**Nona rodada autorizada (`task-9i.json`): inconclusiva.** Aba do PC oculta após uma janela comum. PC 59,89 FPS decodificados e 59,83 desenhados, 59,96 em ambos após aquecimento. Android 29,98 FPS decodificados, mas só uma apresentação contabilizada; investigar callbacks, dimensões e carimbos de tempo. Sem relatório final de sincronismo. Encerramento confirmado.

**Relato posterior:** o amigo fechou o Chrome acidentalmente. Vídeo em movimento no Android apesar da contagem única. Validar o contador antes de usar os dados de apresentação do Android.

### Task 8: Identidade visual das apresentações do Android

**Arquivos:** `scripts/keep-fhd-{dual,metrics,delivery}.mjs`, testes `keep-fhd-{dual,metrics}.test.mjs`, `app/src/rtc_fhd_remote.rs`.

**Interfaces:** `flashes().observe(pixels,ms)` devolve sequência ou ausência. `lightMeter(progress)` usa callbacks e identidade visual só na T9. `qualifyLightRun(windows,...)` verifica a identidade sem confundir sequência com PTS da T8. `partial` só recebe contadores filtrados.

- [x] Reproduzir em `node --test scripts/keep-fhd-dual.test.mjs scripts/keep-fhd-metrics.test.mjs`: 31 imagens em 1 s com relógio imóvel devem medir 30 FPS, imagem repetida não conta, salto não interpola, leitura inválida ou regressiva não aprova. Testar os campos Rust antes da alteração.
- [x] Compartilhar leitura visual entre sincronismo, parciais e janelas; testar ausência de callback, dimensões, identidade e isolamento T8. Aceitar somente números agregados no Host para o leve. Repetir os testes dirigidos até verde.
- [x] Revisar e verificar Chromium offline, `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, Clippy, formato, diff, release de testes e `preflight.cjs`. Preservar `890C47BB` e `task-9i.json`. Sem nova sessão.

**Leitura do leve:** `callbacks` conta avisos do navegador, `callbackAgeMs` é a idade do último aviso e `callbackGaps` conta lacunas encerradas de pelo menos 250 ms. `mediaStalls` aponta relógio ausente ou sem avanço. `repeats`, `regressions`, `wrongSize` e `unreadable` distinguem imagens repetidas, regressivas, tamanho inesperado e cabeçalho ilegível. Uma lacuna ou leitura ambígua após a primeira imagem identificada suspende FPS e pausa cumulativos de apresentação; as janelas usam suas próprias evidências.

**Resultado offline:** Chromium 159 com relógio forçado a zero: 61 apresentações distintas em 70 callbacks, nove repetições. 852 Rust, 286 Node, 17 testes de release e 12 recursos. `keep-fhd-cfa38e98.exe`, SHA-256 `CFA38E9837183488DF3BCBF6DD214679965CDC9CD28981F71BF29183E22253CD`. Confirmar os dois participantes antes de `task-9j.json`. O aparelho ainda precisa ser testado.

**Décima rodada autorizada (`task-9j.json`): inconclusiva.** Pareamento concluído. Na primeira verificação da rota, Chrome do PC informou par `in-progress` (`pair.state`), sem prova confirmada. Nenhuma amostra ou relatório. Encerramento confirmado.

### Task 9: Releitura única na primeira prova remota

**Arquivos:** `scripts/keep-fhd-sync.mjs`, `scripts/keep-fhd-{remote,delivery}.test.mjs`. `trickle.check` mantém a interface e o desafio. `selected` valida a leitura provisória; compartilhar a espera de `observe` sem publicar vínculo provisório.

- [x] RED: uma leitura pendente e uma confirmada geram uma única prova inicial, sem prova antecipada. Testar os dois papéis, troca, relay, contadores incompletos, prazo, encerramento e persistência sem terceira leitura.
- [x] GREEN: revalidar identidade, progresso e limites. Rodar `node --test scripts/keep-fhd-remote.test.mjs scripts/keep-fhd-sync.test.mjs scripts/keep-fhd-delivery.test.mjs`; esperado verde inclusive T8.
- [x] Revisar o delta, testar `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, Clippy, formato, diff, release de teste e `preflight.cjs`. Preservar `CFA38E98` e `task-9j.json`. Sem publicar.

**Resultado offline:** 142 testes dirigidos, 292 Node, 852 Rust, 17 testes de release e 12 recursos. `keep-fhd-a52717f0.exe`, SHA-256 `A52717F0957494F10161000882E35271F4CD20FBC2C2312C93C070443B334F83`. Confirmar os participantes e zero encoders antes de `task-9k.json`.

### Task 10: Convites por seis minutos

**Arquivos:** `app/src/rtc_fhd_remote.rs`, `scripts/keep-fhd-{remote-run,delivery,delivery.test}.mjs`, `scripts/keep-fhd-remote-panel.ps1`. O prazo do Host começa após a confirmação do painel, sem reiniciar com a primeira entrada.

- [x] Testar em `node --test scripts/keep-fhd-delivery.test.mjs` expiração em 360 s e pareamento tardio; verificar orçamento do supervisor em memória.
- [x] Alinhar Host, espera no navegador e instruções do painel em seis minutos; acomodar 40 s de início, 360 s de convites, 270 s de mídia e 10 s de margem no supervisor.
- [x] Verificar suíte local, Node, Clippy, formato, release, pré-voo e zero encoders.
- [x] Iniciar uma vez a rodada autorizada `task-9k.json` e confirmar painel visível.

**Resultado offline:** 294 Node, 852 Rust, 17 testes de release e 12 recursos. `keep-fhd-2ad4931e.exe`, SHA-256 `2AD4931E7668C20351351BC54310A647E126726AA118F01643CF9554587915BB`.

**Rodada 11 (`task-9k.json`): inconclusiva.** PC `channel.stop`, emissor `lag`, duas ocorrências de atraso; sem início do vídeo leve. Participante informou que estava sem 4G. Repetição solicitada com novos convites.

**Rodada 12 (`task-9l.json`): inconclusiva.** PC 10/10 provas, `channel.stop`, emissor `lag` novamente antes da entrada do vídeo leve. Maior pausa observada de 81,7 ms. O emissor mede atraso até confirmação, distinto do intervalo entre desenhos. Sem janela concluída. Encerramento confirmado.

### Task 11: Progresso do principal e encerramento da dupla

**Arquivos:** `app/src/rtc_fhd_{lab,switch,switch_test,remote}.rs`, `scripts/keep-fhd-{channel,delivery,delivery.test,sync}.mjs`. Revisar também `rtc_fhd_dual.rs`, `rtc_fhd_route.rs`, o leitor das métricas, operador e testes de T9. Sem commit; usar o destino isolado de T1 e preservar `2AD4931E`, `task-9k.json` e `task-9l.json`.

**Interfaces:** `Session::receive` mantém a confirmação em dia por rodada e a pior espera até o desenho confirmado. `DataWriter::progress` usa o relógio de progresso só na T9. `Switch::snapshot` e `sender(&Value) -> Value` registram picos e contadores por origem. `stop` pelo canal de controle e pelo WSS, com categoria fechada do emissor e sem identificadores.

- [x] Reproduzir `fhd_remote_*` com confirmações em dia, idade do quadro superior a 250 ms e intervalo de progresso inferior a 250 ms, em duas rajadas (`assert_eq!(status["delays"], 0)`). Verificar recusa sem progresso, confirmação errada, lote e espera de outra rodada. Cobrir `T9 interrupção` no PC e no leve antes da oferta, corte por atraso, código desconhecido e primeiro erro preservado.
- [x] Confirmar RED com `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_ -- --test-threads=1` e `node --test --test-name-pattern='T9 interrupção' scripts/keep-fhd-delivery.test.mjs`.
- [x] Corrigir a espera efetiva na T9, preservar o limite da fila, 250 ms, duas ocorrências em 5 s, 2 s sem progresso e pior espera do lote. Distinguir esperas de fila, confirmação recebida e confirmação pendente no diagnóstico.
- [x] Informar a causa no `stop` do PC e avisar as páginas pareadas em paralelo na falha do Host, limitado no tempo. Testar por WebSocket local e simulação das páginas, incluindo canal sem motivo e mensagem desconhecida.
- [x] Revisão `rtc_fhd_dual.rs`/`rtc_fhd_remote.rs`: `fhd_remote_*` com prova de saída pendente expirada aos 1.500 ms, aplicação assíncrona do candidato do leve e envio WSS limitado. Falha autenticada na admissão avisa o outro receptor; `stop` parcial após prova em trânsito não substitui a falha.
- [x] Revisão `scripts/keep-fhd-{metrics,delivery,remote-run}.mjs`: testes `T9` da admissão, confirmação final, três resumos apesar de áudio parado e veredito sem abrandar o piso remoto de apresentação.
- [x] Conferir GREEN no recorte, revisar os achados de ponta a ponta e reproduzir cada defeito adicional antes do ajuste. Verificar veredito e precedência de erros sem dados brutos.
- [x] Revisão independente do delta. Rodar `suite-local.ps1` (sem as três integrações), Node `scripts/keep-*.test.mjs`, formato, Clippy, diff, `--release --lib --no-run`, `preflight.cjs` e conferir controles. Registrar SHA-256 da nova cópia e zero sessões de encoder. A rodada 13 aguarda confirmação.

**Resultado offline da T11.** Corrigidos os cenários reproduzidos de espera indevida, salto de quadro, intervalos de confirmação em lote, expiração na saída, negociação do leve, admissão e encerramento. Em `session.rs`, a contagem adicional de blocos vencidos é exclusiva de testes. `senderAudio` é agregado da sala; os receptores continuam medindo áudio e sincronismo separadamente. 868 aprovações Rust no recorte (27 ignorados, três integrações excluídas), 311 Node, formato, Clippy e diff sem falhas. Chromium 159.0.8154.6 offline: entrada, recuperação do módulo, recusa e preservação de parciais após interrupção. Pré-voo: 33 testes release e 12 recursos, controles e cópia conferidos, zero sessões de encoder.

**Rodada 13 autorizada — inconclusiva.** `keep-fhd-ec299529.exe` no destino isolado da T1, SHA-256 `EC299529DF991971CCF3ABC2C3FAC9A4E6510081350629A8AF0719A6CDD43DBA`; `task-9m.json`, SHA-256 `E453EDEEEFF8BFB5AB2FC53A50FC0016680E5DE3352EE34635B3ED67B747EC69`. Painel visível, pareamento e encerramento automático sem corte após 228,691 s. 451 provas do PC e 426 do leve; três intervalos comuns de 60,393 / 60,236 / 60,141 s. Pico de reserva de 22.000 kbps, zero perdas contabilizadas na fila ou escrita do emissor. Processos encerrados e zero encoders.

- PC 1920×1080: 58,86 / 57,75 / 59,77 FPS decodificados, 58,66 / 57,31 / 59,53 apresentados. Reprovado no segundo minuto por pausa de 317,5 ms e lacuna de áudio de 103,99 ms, sete pacotes perdidos. Sincronismo inconclusivo: 175/178 pares observados, uma referência de áudio e duas de vídeo ausentes; p95 dos pares disponíveis 40,79 ms, máximo 44,54 ms, variação 11,56 ms.
- Android 960×540: parcial de 6.046 decodificações em 212,218 s (28,49 FPS). Os 6.079 callbacks tiveram dimensões corretas e cabeçalho ilegível; 6.078 sem avanço do relógio. Nenhuma janela válida ou par A/V (0/179). O participante confirmou movimento contínuo com leves engasgos; não foi possível medir as apresentações distintas.

**Contexto e leitura da série parcial.** No Android, entre 100,513 e 101,532 s do contador RTP, foram decodificados 18 quadros em 1,019 s (17,66 FPS); nos 3,052 s a partir do mesmo instante, 71 quadros (23,26 FPS). Nos últimos 60,181 s, 1.796 quadros (29,84 FPS). Não houve intervalo ≥250 ms entre callbacks. Esses trechos mostram variação na decodificação e não substituem as janelas comuns nem provam a cadência da tela. No PC, o navegador ficou visível no segundo monitor com jogo ativo no primeiro, sem observação visual da transmissão. O efeito do jogo não foi isolado.

### Task 12: Completar e auditar as referências de sincronismo

**Arquivos:** `app/src/rtc_fhd_{dual,remote}.rs`, `scripts/keep-fhd-{sync,dual,delivery,remote-run}.mjs` e testes relacionados. **Interfaces:** `Gate::ready` combina duração com pulsos emitidos depois dos dois recibos iniciais. `syncResult` recebe `remote`; `report` só exporta escalares e categorias fechadas.

- [x] RED `fhd_remote_measurement_*` e `T9 sincronismo`: a 59 FPS e 60,1 s por janela, a terceira fronteira não deve encerrar aos 177 pulsos; 179 pares completos ainda são inconclusivos. Um ausente em 181 continua inconclusivo.
- [x] Exigir 182 emissões comuns (uma de margem em cada ponta) antes da última barreira, com teto de espera de 75 s na terceira janela, respeitando os prazos originais. Preservar T8; distinguir motivo da evidência inválida e contagem de falhas no relatório.
- [x] GREEN `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_ -- --test-threads=1`; `node --test scripts/keep-fhd-sync.test.mjs scripts/keep-fhd-remote.test.mjs`.

### Task 13: Identidade e cadência do Android

**Arquivos:** `scripts/keep-fhd-dual.mjs`, `scripts/keep-fhd-dual.test.mjs`, `app/src/rtc_fhd_remote.rs`, emissor de teste e respectivos testes. **Interfaces:** `lightMeter(progress)` e `partial` preservam o formato com contadores agregados adicionais.

- [x] Reproduzir falha de leitura de imagem realista, relógio imóvel, sequência repetida/ambígua e variação de cadência. Confirmar RED em `node --test scripts/keep-fhd-dual.test.mjs` e recorte `fhd_remote_`.
- [x] Corrigir a leitura verificando identidade por imagem, distinguir falhas persistentes e medir a origem da queda antes de alterar temporização. Sem interpolar ou qualificar parciais.
- [x] GREEN no mesmo recorte e ensaio de vídeo em Chromium offline com dados sintéticos.

### Task 14: Recuperação após perdas no principal

**Arquivos:** `scripts/keep-fhd-{channel,delivery,decoder,playout}.mjs`, `app/src/rtc_fhd_{lab,switch,switch_test}.rs` e testes relacionados. **Interfaces:** `createReceiver`, `bindFhdChannels`, recuperação do escritor e continuidade dos desenhos.

- [x] Reproduzir a cadeia quebrada e a espera até a chave com perda, reordenação, expiração e desligamento. RED no recorte Node ou Rust dirigido.
- [x] Corrigir a espera evitável sem decodificar deltas sem referência, inventar apresentações, ultrapassar fila ou adiar a proteção de 250 ms.
- [x] GREEN nos testes dirigidos de canal, entrega, reprodução e Rust. Comparar em cenário sintético com o comportamento anterior.

### Task 15: Revisão e validação integrada

**Arquivos:** deltas contra `before12/` e controles de pré-voo no destino isolado. **Interfaces:** relatórios, parciais e veredito T9.

- [x] Revisão independente do conjunto: flash nas bordas, relógio inválido, imagem degradada ou repetida, perda seguida de chave fragmentada e isolamento T8/produção. Verificar cada achado com teste antes de corrigir.
- [x] `suite-local.ps1`, `node --test 'scripts/keep-*.test.mjs'`, formato, Clippy, diff, `--release --lib --no-run`, `preflight.cjs` e controles. Guardar cópia por hash e preservar `EC299529` e `task-9m.json`.
- [x] Conferir ausência de processos e sessões de encoder. Deixar `task-9n.json` livre até confirmação da próxima rodada.

**Reproduções da T15.** Na simulação de três janelas, atrasar o último aviso em 76 ms, em vez de 75 ms, eliminava uma referência perdida. Com a escolha do intervalo na origem, ambas as ordens deixam 181/182 pares e resultado inconclusivo. Os controles íntegros produziram 182/182 por lado, 60/60/60 e 30/30/30 FPS e p95 de 40,0 e 23,3 ms. São entradas sintéticas dos coletores, não medições da conexão.

- **Android:** o relógio parado do elemento não identifica quadros. No Chromium 159 offline com H.264, 135 callbacks, 121 imagens distintas, 14 repetições induzidas e zero leituras ilegíveis. Após avanço de 500 ms, uma leitura incerta ficou de fora e as 202 bordas seguintes foram observadas. As provas anteriores ao primeiro callback já preservam contadores RTP, sem creditar apresentações.
- **PC:** perda induzida de parte de um delta em H.264, seguida por chave fragmentada e novo delta: um desenho confirmado na base e três após o ajuste. Nas 40.320 ordenações de oito fragmentos, a chave foi entregue em todas. Em 480, faltavam dois quadros após a chave e o receptor pediu nova chave; nas demais 39.840, entregou a sequência toda. A expiração, o conflito e a pressão no quadro 62 não impedem mais o desenho da chave 65 nem do sucessor 66.
- **Emissor:** no teste Rust em loopback, um pedido com a chave em escrita aos 10 ms preservou os dois fragmentos. Ao repetir aos 100 ms e liberar a escrita aos 120 ms, o emissor solicitou uma chave nova sem consumir uma das ocorrências de atraso de 250 ms.

**Resultado offline da T15.** Revisões independentes do Android, da recuperação e da integração encerradas. Passaram 880 testes Rust no recorte (28 ignorados, três integrações de rede excluídas), 365 Node, formato, Clippy, diff, build de teste e pré-voo com 45 testes e 12 recursos embarcados. Cópia `keep-fhd-edb20d61.exe` no destino isolado da T1, SHA-256 `EDB20D619853B788BD7199BA061737A4E3126E7920AF2BB926D564EE63B8B43D`, confirmada com `--check`. Controles R3, T84, T84-test, B1-test, `47BDCFA5`, `6487CE28`, `CFA38E98`, `A52717F0`, `2AD4931E`, `EC299529` e `task-9m.json` conferidos. Zero sessões de encoder, sem operador, Host ou túnel da bancada. `task-9n.json` livre. A rodada 14 depende de nova autorização.

### Complemento offline da T9 — localizar a etapa da queda

Na rodada 13, 416 instantes distintos do contador de decodificação do leve permitem 35 recortes sobrepostos de três intervalos contíguos de pelo menos um minuto, iniciados a partir de 30 s da série RTP. Nos primeiros intervalos: 27,796–27,861 FPS; nos segundos: 27,702–27,736; nos terceiros: 29,809–29,843. Excluir 70 quadros e os 3,052 s correspondentes do segundo intervalo deixa 27,956–27,993 FPS em menos de um minuto. É uma análise de sensibilidade, sem recuperar janelas oficiais ou contar apresentações. No PC, o máximo de 317,5 ms apareceu depois de uma leitura com 13 desenhos novos após o segundo pedido de chave. A série não localiza a lacuna do áudio nem mede o tempo de resposta ao pedido.

Em Chromium 159 isolado, padrão de 1920×1080 reduzido para 960×540 no canvas, H.264 a 1.500 kbps, alternância da fase par/ímpar e `mediaTime` imóvel: 6.322 quadros decodificados e lidos sem repetição ou erro. Depois do aquecimento, 60,234 / 60,200 / 60,233 s a 30 FPS, maiores intervalos de 50,0 / 35,6 / 35,6 ms e custo p95 do callback de 1,8 / 1,8 / 1,9 ms. Mede o caminho local do elemento de vídeo, sem WebRTC, aparelho ou áudio.

**Foco da revisão adicional:** recepção sem `framesDecoded`; desaparecimento isolado de contador; reinício de relógio ou geração; saída antes da primeira prova ou entre duas provas; perda de uma chave seguida de atraso posterior. Preservar isolamento da T8, filtros de privacidade e independência entre parciais e veredito.

### Task 16: Preservar trechos RTP independentes do leve

**Arquivos:** `scripts/keep-fhd-dual.mjs`, `scripts/keep-fhd-dual.test.mjs`, `scripts/keep-fhd-delivery.test.mjs`, `app/src/rtc_fhd_remote.rs`. **Interfaces:** `cadence().rtp(row)`, `snapshot(now)`, `partial(id,row)`; cada delta de vídeo RTP tem duração própria, em ms, sem exportar relógio absoluto.

- [x] RED: `node --test scripts/keep-fhd-dual.test.mjs scripts/keep-delivery.test.mjs scripts/keep-fhd-delivery.test.mjs`. Sem decodificação informada, conservar 75 recebidos em 2.500 ms, sem inventar zero ou FPS. Após omissão ou regressão de um contador, retomar só com duas leituras válidas, preservando as outras séries. Descontinuidades de tempo ou geração invalidam o trecho inteiro.
- [x] RED: `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_partial_rtp -- --test-threads=1`. Conservar as durações dos deltas apenas no leve e recusar valores fora dos limites.
- [x] Separar as bases em `cadence` e liberar somente os novos escalares necessários em `partial`. Conservar os critérios completos de `qualifyLightRun`.
- [x] GREEN: repetir os dois recortes; revisão por subagente contra `before16/`.

### Task 17: Conservar os contadores do emissor até a saída

**Arquivos:** `app/src/rtc_fhd_remote.rs`, `app/src/rtc_fhd_dual.rs`. **Interfaces:** `record_progress` na prova e no `stop`, `Trace` no corte antes de `shutdown`. Usar a mesma origem de `senderMs` para as leituras do Host.

- [x] RED: `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_ -- --test-threads=1`. Exercitar a saída após avanço da publicação sem nova prova, a ausência de peer e o `stop` com falsos contadores locais. Conferir que nenhum campo do navegador entra antes da primeira prova.
- [x] Compartilhar a leitura de `LightControl` e do aceite local entre progresso e falha. Conservar os contadores locais mesmo sem retorno do navegador. Não transformar ausência de peer em zero aceites.
- [x] GREEN: repetir o recorte com os testes de interrupção e limpeza e revisar com subagente.

### Task 18: Distinguir a pausa antes e depois da remontagem

**Arquivos:** `scripts/keep-fhd-{delivery,sync,decoder}.mjs`, testes de entrega e sincronismo, `app/src/rtc_fhd_remote.rs`. **Interfaces:** `collector.reassembled`, `collector.event`, `collector.counters`, `send`, `partial`. Apenas números relativos nas parciais da T9.

- [x] RED: `node --test scripts/keep-fhd-delivery.test.mjs scripts/keep-fhd-sync.test.mjs`. Distinguir entrada completa, admissão no decoder e desenho; um pedido repetido não reinicia a espera pela chave. Uma pausa após a chave não amplia essa espera. Localizar perdas e compensação de áudio por trecho sem atravessar reinícios ou exportar identificadores.
- [x] RED: `cargo-local.ps1 test --offline --locked -j 2 --lib fhd_remote_partial -- --test-threads=1`. Verificar campos fechados por papel, limites e omissão de valores inválidos.
- [x] Medir nos callbacks e leituras já existentes. Preservar o caminho de mídia, o relógio de sincronismo e os limites de aceitação.
- [x] GREEN: repetir os dois recortes, conferir a página até o operador com entradas sintéticas e revisar com subagente.

### Task 19: Fechar a verificação offline

**Arquivos:** deltas `before16/`, `progress.md` e artefatos no destino isolado. **Interfaces:** filtro de parciais, `KEEP_FAILURE`, `KEEP_RESULT` e pré-voo.

- [x] Revisão independente do conjunto de mudanças. Corrigir achados reproduzíveis com teste antes do ajuste.
- [x] `node --test 'scripts/keep-*.test.mjs'`, `suite-local.ps1`, formatação, Clippy, diff contra as cópias, `--release --lib --no-run` e `preflight.cjs`. Exigir zero falhas e 12 recursos coincidentes.
- [x] Conferir a cópia nova com `--check`, controles, evidência 13, zero encoders, ausência de processos e novas saídas livres. Manter `EDB20D61`, sem commits ou publicação. Rodada 14 somente após nova confirmação.

**Como ler as parciais da T9.** Usar os intervalos de cada contador e comparar a progressão dentro de cada etapa. Os relógios do emissor e dos navegadores têm origens diferentes. Não subtrair os horários de máquinas diferentes, equiparar picos de períodos distintos ou transformar uma parcial em janela oficial.

- **Origem e leve:** acompanhar `lightPublished`, `lightEncoded`, `lightSuppressed`, `lightQueueRefused` e `lightAccepted` no relógio `senderMs`. Aceite local não comprova recepção; sem peer ele fica ausente. Comparar no navegador a recepção RTP, a decodificação e as imagens distintas. Os deltas de RTP têm durações próprias; ausência de um contador não representa zero. `rtpBreaks` conta leituras com interrupção.
- **Principal:** separar unidade remontada (`reassembled`), chamada aceita pelo decoder (`decoderInputs`), saída decodificada e desenho. `lastIdrWaitMs` mede do primeiro pedido até a próxima chave completa da mesma época. Não inclui esperas posteriores na fila ou no desenho. `pendingIdrMs` indica pedido ainda aberto.
- **Áudio dos dois:** usar `audioSpanMs` para pacotes, `audioLossSpanMs` para perdas, `audioPlcSpanMs` para compensação e `audioUsefulSpanMs` para amostras úteis. A correção isolada de perdas não apaga a compensação. `audioAgeMs` é a idade da última leitura no relógio da página. Provas alimentam só o diagnóstico até a primeira coleta periódica, mesmo que o vídeo comece durante uma prova.

**Verificação da origem e do leitor.** Em espelho da bancada sem rede, após 30 s de aquecimento, as saídas dos encoders entregaram 3.600 e 1.800 quadros por minuto em cada um de três intervalos consecutivos. Maiores pausas na chegada às saídas: 24,785 e 41,976 ms. Nenhuma recusa, retenção ou regressão. O teste mediu cadência, com a agenda `pattern_paced`; nele o flash tinha um quadro.

Em ensaio separado com o flash de seis quadros da dupla, o H.264 leve da placa (960×540, 1.500 kbps) seguiu em memória até o Chromium 159. Os dois leitores identificaram os mesmos 240 quadros, tanto após o decode como no elemento de vídeo com `mediaTime` fixo. Com apenas a linha central degradada artificialmente após a decodificação, o leitor da rodada 13 identificou 0/240 e o atual, 240/240. Essa falha não apareceu no sinal íntegro. O resultado não identifica a causa das leituras ilegíveis no Android nem mede a conexão 4G.

**Resultado offline da T19 (14/12).** Revisão final independente aprovada. A transição para a primeira imagem preservou cinco perdas, 100 ms de compensação e 45 quadros recebidos em vez de 30, mesmo com a leitura da prova em andamento. Suíte local: 884 Rust (28 ignorados, três integrações de rede excluídas) e 387 Node sem falhas. Formato, Clippy, diff, compilação de teste e pré-voo aprovados: 49 testes release e 12 recursos coincidentes. Cópia exclusiva no destino da T1, `keep-fhd-4493f617.exe`, SHA-256 `4493F6175FCBBE9D3B74AA4A987637A9335EF0D6E09015215AF45222AEB50ACD`, conferida com `--check`. Controles e evidências das 13 rodadas preservados. Bancada encerrada com zero encoders.

### Rodada 14 autorizada (14/12) — dupla inconclusiva

Cópia `4493F617`, evidência `task-9n.json`, SHA-256 `321522F64B95DBA7783A3FA2A8B653A6EF0AA12F9C538B90F1A817AD0BC5961D`. Painel visível, pareamento e encerramento automático sem interrupção após 227,979 s de pareamento. Provas de rota direta aceitas nas duas pontas (452 no PC e 429 no leve). Intervalos comuns de 60,567 / 60,288 / 60,571 s, 182 flashes e 181 referências exigidas por receptor. Pico de reserva de 22.000 kbps. Nenhuma falha contabilizada no envio de áudio. Bancada encerrada, zero encoders.

- **PC 1920×1080 — aprovado em vídeo e sincronismo.** Nas três janelas, 59,90 / 59,96 / 60,01 FPS decodificados e 59,90 / 59,96 / 59,99 apresentados. Maior pausa de 52,5 ms e maior lacuna de áudio de 21,99 ms, contra 317,5 e 103,99 ms na rodada 13. Nenhum pacote de áudio perdido nas janelas. 181/181 pares A/V, p95 de 23,75 ms, máximo de 27,04 ms e variação de 10,91 ms.
- **Android 960×540 no Firefox — apresentação e sincronismo inconclusivos.** Parcial RTP: 6.401 quadros decodificados em 213,466 s (29,99 FPS, contra 28,49 na rodada 13). Em 6.418 callbacks com as dimensões esperadas, todas as leituras do cabeçalho foram classificadas como `transparent`. Nenhuma imagem identificada, nenhuma janela qualificável e 0/181 pares. Também faltaram duas referências de áudio e houve dois pulsos sem associação. As três perdas de pacotes de áudio e os 84,6 ms acumulados de compensação não permitem atribuir causa ou duração às ausências.

**Condições confirmadas pelo usuário na rodada 14.** A imagem pareceu boa tanto no celular quanto no PC. O Android estava exclusivamente no 4G, com jogo e downloads pausados no ambiente de teste. O usuário abriu o convite no Firefox. A rodada não valida o Chrome previsto no protocolo nem permite atribuir as falhas de medição ao Firefox.

**Limite do diagnóstico.** No leitor isolado, tanto uma faixa vazia quanto um padrão válido com apenas seis amostras de opacidade 254 em vez de 255 produziram `transparent` em 120/120 leituras. A classificação não demonstra que a tela ficou vazia ou congelada. Para distinguir a falha de cópia do vídeo de uma alteração na leitura dos pixels, o próximo diagnóstico é conferir um controle opaco antes e depois de `drawImage` no canvas, sem guardar imagens. A origem das falhas no aparelho e o efeito de carga concorrente continuam em aberto.

O modo B segue experimental. Outra sessão exige nova autorização, ambos os participantes disponíveis, jogo e downloads pausados, PC em outra rede e Android exclusivamente no 4G. Abrir o novo convite diretamente no Chrome do Android e confirmar o navegador antes de entrar. Usar nova saída, painel visível, páginas em primeiro plano e áudio silenciado; seis minutos para entrada e até 270 s de mídia.

### Rodada 15 autorizada (14/12) — dupla aprovada

Mesma cópia `4493F617` da rodada 14. Evidência `task-9o.json`, SHA-256 `0A1B5299981D956F1943486883CA346F5F472C184E0FFAFB85F9194E3CA872A7`. O operador e o recálculo aprovaram os dois receptores nas três janelas. Intervalos comuns de 60,464 / 60,533 / 60,497 s, 182 flashes e 182 referências por receptor. Foram aceitas 453 provas de rota direta no PC e 430 no leve. Pico reservado de 22.000 kbps, sem falhas de envio de áudio. Encerramento automático 228,369 s após o pareamento, sem interrupção. Processos encerrados, zero encoders.

| Medição nas janelas oficiais | PC 1920×1080 | Android 960×540 |
| --- | ---: | ---: |
| FPS decodificados por janela | 59,921 / 59,998 / 59,995 | 29,983 / 29,994 / 29,999 |
| FPS apresentados por janela | 59,921 / 59,998 / 59,995 | 29,640 / 29,716 / 29,652 |
| Média de apresentação ponderada pela duração observada | 59,97 FPS | 29,67 FPS |
| Maior pausa de vídeo | 36,1 ms | 65,8 ms |
| Maior lacuna de áudio | 19,74 ms | 65,44 ms |
| Pares A/V | 182/182 | 182/182 |
| Desvio A/V p95 / máximo | 38,14 / 39,9 ms | 34,64 / 54,85 ms |
| Variação A/V entre o primeiro e o último par | 0,77 ms | 45,33 ms |

O PC apresentou 10.974 quadros em 182,987 s e o Android, 5.431 em 183,052 s. O leve teve uma perda de pacote de áudio na terceira janela e 2.280 amostras compensadas no conjunto. A variação A/V do leve ficou 4,67 ms abaixo do limite de 50 ms.

**Retorno da rodada 15.** O usuário confirmou o uso do Chrome no Android pelo 4G e relatou boa fluidez tanto no celular quanto no PC.

**Leitura visual e comparação.** Na série parcial mais ampla, o leve identificou 6.350 imagens em 6.350 callbacks, sem repetição, regressão, leitura ilegível ou relógio estagnado. No Firefox da rodada 14, as 6.418 leituras foram ilegíveis. A diferença entre as rodadas não isola a causa da falha anterior.

A aprovação vale para a sessão sintética da T9, com apresentação medida nos navegadores. O modo B continua experimental. Qualquer nova sessão requer confirmação específica.
