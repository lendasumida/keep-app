# Keep — resultados da negociação, 12/12/2026

**Decisão T8: não promover.** O Chromium integrado decodificou 540p nas 12 janelas. A oferta Level42 não liberou o principal. Manter a R3 como controle, sem iniciar C ou suspender o encoder principal. [Aceite por objetivo e limites](#t8--decisão-por-objetivo).

## T1 — controles e ofertas locais

No pré-teste informado da R3, todos ficaram no perfil leve. Esta etapa compara o que o emissor oferece. Ainda não há resposta de navegador nem medição de vídeo recebido.

`Get-FileHash -Algorithm SHA256` em `%TEMP%\opencode`: ambos os executáveis conferem com as referências e foram preservados. Para reverter, selecionar o controle pelo hash, sem restaurar arquivos do Git.

| Controle | SHA-256 |
| --- | --- |
| Candidato de vídeo | `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE` |
| R3 | `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C` |

Ofertas geradas pelo `Host` local, sem servidores ICE:

| Caso | H.264 profile-level-id | Packetization mode | Assimetria | PT Opus estéreo |
| --- | --- | --- | --- | --- |
| R3 (padrão) | `42e01f` | 1 | sim | 111 |
| Level42 (teste) | `42e02a` | 1 | sim | 111 |

Em `app/`, com `LOCALAPPDATA` exclusivo por teste:

- `cargo test --offline -j 2 --lib browser_offer`: antes, falhou com dois `42e01f`; depois, 1 passou. Os demais campos normalizados de `rtpmap`, `fmtp` e `rtcp-fb` coincidiram.
- `cargo test --offline -j 2 --lib offers_h264_and_stereo_opus_with_bandwidth_feedback`: 1 passou, confirmando `42e01f`, áudio estéreo e feedback no construtor de produção.
- `cargo fmt --check` e `cargo clippy --offline -j 2 --all-targets -- -D warnings`: passaram.

## T2 — bancada de negociação local

**Repetição após revisão 1:** com os três ajustes da bancada, novas conexões independentes R3 e Level42 a 60 FPS solicitados voltaram a responder `42e01f`, modo 1, assimetria, sem extensões. Ambas receberam PT 102 e decodificaram 960×540, SPS leve `42c01f`, zero incompatíveis, 148 e 178 quadros respectivamente na última leitura antes de encerrar manualmente. São contagens, não taxas.

**Comparação executada no Chromium integrado pela sessão principal.** Dois processos release em série, um por oferta, duas abas novas visíveis, TestPattern 1080p60 solicitado. O navegador respondeu 3.1, modo 1 e assimetria habilitada nas duas conexões, sem `max-recv-level`, `max-fs` ou `max-mbps`. Houve vídeo e áudio RTP nos dois casos, sem rejeição da seção de vídeo. O limite já está na resposta natural; trocar apenas o nível ofertado não liberou o principal neste navegador.

| Oferta de controle | Resposta natural | PT vinculado / RTP recebido | Perfil ativo / SPS / decodificação |
| --- | --- | --- | --- |
| R3 `42e01f` | `42e01f` | 102 / 102 | Light 960×540p30 / `42c01f` / 298 quadros decodificados |
| Level42 `42e02a` | `42e01f` | 102 / 102 | Light 960×540p30 / `42c01f` / 178 quadros decodificados |

Contagens instantâneas em ensaios de durações diferentes, não comparáveis como taxa. Elemento de vídeo 960×540 em ambos, razão `principal incompatível`, zero incompatíveis no emissor. Encerramento explícito com saída zero em ambos os processos. Não mede capacidade física do decodificador nem qualifica cadência sustentada; janelas da T3 pendentes.

**Controles.** `browser_bound` passou inicialmente com a convenção decimal antiga. A [RFC 6184 §8.1 e §8.2.2](https://www.rfc-editor.org/rfc/rfc6184#section-8.1) define `max-recv-level` como dois bytes hexadecimais (`profile-iop`, `level_idc`), acima do nível padrão. RED: `e02a` não era reconhecido. GREEN: aceita a extensão válida para enviar acima do padrão apenas com assimetria bilateral; rejeita `42` decimal. `max-fs` e `max-mbps` isolados não autorizam SPS 4.2. Com PTs 99 e 102 concorrentes, só o vínculo 102 com parâmetros correspondentes decide. O `bind` de `TrackLocalStaticRTP` em webrtc 0.17.3 usa `codec_parameters_fuzzy_search` (FMTP H.264 compara modo e dois primeiros bytes, com fallback por MIME); a escrita usa o PT vinculado. Esse casamento não comprova nível de recepção.

RED também para candidato fora do isolamento exigido, origem indevida aceita e ausência de oferta/encerramento no teste de fumaça. GREEN: `cargo test --offline -j 2 --lib browser_` (5 passaram, 2 ignorados); filtros `receiver_caps`, `sps_nvidia`, `video::h264::` e `offers_h264_and_stereo_opus_with_bandwidth_feedback` (9 passaram, 1 ignorado). `cargo fmt --check`, Clippy offline em todos os alvos com avisos como erros e `node --check scripts/keep-browser.mjs` passaram.

`browser_smoke_stop` passou separadamente em debug e release (1/1 em cada): pipeline sintético, oferta via WebSocket, estado sem resposta (`profile` nulo e zero pacotes), encerramento por `stop`. O cliente de fumaça não responde à oferta. O diff contra a base anterior à T2 passou em `--check`.

**Revisão 1 da bancada, após as medições acima.** RED: coletor descartou `e02a`, `stop` não diferenciou timeout do botão e a oferta usou 8.000 em vez do alvo de 8.300 kbps. GREEN: o coletor preserva os dois bytes hexadecimais, só o botão envia o código de encerramento manual e o feedback usa o alvo anterior também para limitar a oferta medida. Falha ou timeout produzem saída de erro com motivo fixo. Node 9/9, filtro Rust `browser_` 7 passaram e 2 ignorados, fumaça release 1/1 (`Bancada: encerrado`), fmt e Clippy passaram. A repetição natural das duas ofertas após esta revisão fica com a sessão principal.

**Reprodução no pai**, em `app/`, um processo PowerShell novo para cada caso. Executar primeiro `r3`, depois `level42` com o mesmo FPS. Em caso de rejeição, repetir `r3` em outra sessão.

```powershell
$env:CMAKE='C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$env:LOCALAPPDATA=(New-Item -Type Directory "$env:TEMP\opencode\$([guid]::NewGuid())").FullName
$env:KEEP_BROWSER_CASE='r3'
$env:KEEP_BROWSER_FPS='60'
cargo test --offline -j 2 --release --lib browser_local_offer -- --ignored --nocapture
```

Após carregar a skill do navegador, abrir por HTTP a raiz `/` no loopback IPv4 numérico, porta impressa em `Bancada local: porta`. Usar aba nova visível. A página inicia sozinha; aguardar resposta ou motivo explícito. Registrar somente o resumo exibido. Comparar `answer.profileLevelId`, `boundPt`, `rtpPt`, `profile`, `format`, `sps`, `packets`, `incompatible`, `decoded` e dimensões do elemento. Áudio isolado, rejeição, ausência de resposta e falha de transporte são resultados distintos. Clicar **Encerrar** e aguardar a saída do processo antes do próximo caso. Limite global de 300 s desde o listener; espera de resposta e conexão de aproximadamente 20 s cada. O encerramento manual não significa aprovação. Sem janelas de T3.

## T3 — janelas automáticas de decodificação

Fumaça release `browser_smoke_stop`: 1/1 em 1,37 s, `Bancada: coleta concluída`. O cliente sintético sem resposta verificou a cadência solicitada e o término via `complete`, sem medir janelas.

**Medições naturais da sessão principal.** Até comprovar o principal, ficam bloqueadas as partes dependentes de T4/T5 e a promoção de B. Não iniciar C. Se a oferta superior perder vídeo recebido na R3, repetir R3 para controle e vetar adoção geral.

| Caso | Principal / SPS | Resposta / PT | Recebido / SPS | Duração em s | Quadros decodificados | FPS por janela | Decisão 1080p |
|---|---|---|---|---|---|---|---|
| R3 60 | 1920×1080p60 / 42c02a | 42e01f / 102 | 960×540 / 42c01f | 60,999 / 60,001 / 60,001 | 1829 / 1799 / 1800 | 29,984 / 29,983 / 30,000 | 3 reprovadas |
| Level42 60 | 1920×1080p60 / 42c02a | 42e01f / 102 | 960×540 / 42c01f | 61,000 / 60,999 / 60,001 | 1830 / 1829 / 1800 | 30,000 / 29,984 / 30,000 | 3 reprovadas |
| R3 30 | 1920×1080p30 / 42c028 | 42e01f / 102 | 960×540 / 42c01f | 61,000 / 60,001 / 60,999 | 1829 / 1800 / 1830 | 29,984 / 30,000 / 30,000 | 3 reprovadas |
| Level42 30 | 1920×1080p30 / 42c028 | 42e01f / 102 | 960×540 / 42c01f | 60,001 / 61,000 / 61,000 | 1800 / 1820 / 1826 | 30,000 / 29,836 / 29,935 | 3 reprovadas |

Perfil leve nas doze janelas, sem extensões de nível, perdas, descartes, pausas ou pacotes incompatíveis registrados. Apresentação válida, PT vinculado e recebido coincidem. A 30 FPS, o SPS principal baixou para nível 4.0; os 8.160 macroblocos por quadro de 1080p ainda excedem os 3.600 de 3.1.

`freezeCount` foi zero nas 12 janelas. A duração acumulada foi conferida nas três R3 a 60 FPS; os outros nove resumos não preservaram esse campo. Não reclassificar retroativamente a duração nessas nove. O classificador corrigido considera ausência ou reinício inconclusivos. A resolução recebida está confirmada independentemente desse contador.

**Decisão:** a resposta natural do Chromium integrado continuou em 3.1 antes da seleção de perfil. O filtro do Keep, por isso, não autorizou o principal 4.0/4.2. O teste não determinou a capacidade física do decodificador nem a resposta de outros navegadores. Não promover Level42, não flexibilizar a validação e não iniciar C sem decisão. T4 e T5 dependentes do principal ficam bloqueadas; o diagnóstico de áudio permanece independente.

**Reprodução atual (substitui o encerramento da T2).** Usar o bloco PowerShell acima em série, aba nova visível por processo: `r3`, `level42` a 60; sem qualificação, repetir a 30. Não clicar em **Encerrar** nem recarregar. Até 360 s para abrir e outros 360 s no Host após conectar; limite da página 300 s. Ausência de imagem 30 s após resposta encerra com falha. Após a primeira imagem observada, aguardar 30 s de aquecimento e três janelas consecutivas de pelo menos 60 s, mesmo em Light (cerca de 3 min 35 s mais negociação).

Ler `JSON.parse(document.querySelector('pre').textContent)` na mesma aba, inclusive após a saída do processo. `phase === "complete"`, `windows.length === 3`, saída `Bancada: coleta concluída` indicam término normal, independentemente da classificação. `manual` interrompe; `failed` indica falha e `outcome` o motivo. Janelas já fechadas permanecem no DOM até sair da página.

Cada janela contém oferta PT 102 e resposta filtradas, PT vinculado/recebido, codec, perfil do emissor, `requestedFps`, `mainFormat`/`mainSps`/`mainCompatible` do principal e `format`/`sps` ativos. SPS em bytes decimais: terceiro byte 42 = nível 4.2. `null` não comprova compatibilidade. A decisão considera SPS **e** limites de formato do vínculo. Mesmo a 30, `mainCompatible:false` impede qualificar o principal. `packets`/`incompatible` são cumulativos no emissor; `framesDecoded`, `packetsLost`, `framesDropped`, `freezeCount`, `totalFreezesDuration` são deltas no receptor. Sem continuidade, não somar trechos. `presentation.valid:false` torna as pausas desconhecidas, independentemente da decodificação.

Exigir três `status: "aprovada"` em Main 1920×1080 com ≥57 FPS por janela a 60, sem congelamentos ou pacotes incompatíveis. A 30, ≥28,5 FPS sob as mesmas condições vale só como progresso parcial. RED: ausência do classificador, módulo local recusado e término automático desconhecido. GREEN sintético: Node 13/13; Rust `browser_ late_receiver_is_gated` 9 passaram, 2 ignorados; fmt e Clippy passaram. Controle Rust: receptor 4.0 comporta 1080p30, mas recusa SPS 4.2; só o leve compatível pode ser selecionado. A simulação Node de Light a 30 gerou três reprovações, com zero incompatíveis e resumo preservado. Não são medições do Chromium.

## T4 — regressões locais do controle

T3 informou 12/12 janelas Chromium em Light. Nenhuma oferta qualificada. Incorporação, repetição com candidato e etapa C bloqueadas.

- Loopback Rust: dois receptores explicitamente 4.2 e um limitado entrando durante promoção. Com rota incerta, teto de 8.000 kbps e promoção retida a 10.000. O limitado recebeu somente o IDR leve válido (dois pacotes); após indisponibilidade do leve, só os capazes ficaram em Main. O saudável avançou duas vezes 18.000 ticks RTP. Quadros estruturais 960×540, sem decodificação.
- De 1 a 4 receptores, tetos Main de 32.000/16.000/10.666/8.000 kbps. Reservas observadas por cópia: 4×8.000 → 3×10.000 + 2.000 após restrição → 4×8.000 após recuperação e IDR. Máximo nos pontos verificados: 32.000 kbps.

### Revisão 1 — banda por receptor e FPS do Main

Retirada a conclusão de defeito: a sonda anterior repetia recuos sem novas quedas superiores a 10% e substituía a oferta pelo alvo. O teste `bandwidth_feedback_orders_individual_and_shared_limits` usa dois receptores Rust 4.2 que recebem Main, `Reports::estimate`, `quality_feedback`, `Controller` e `FrameRate`. A oferta é o menor entre o alvo anterior e os bits de quadros Main por milissegundo, sem multiplicar pelas cópias. Cada janela representa 1 s de PTS, 60 quadros sintéticos de tamanho controlado (96% da taxa aplicada). Estimativas simuladas, sem medição de rede, encoder, FPS decodificados ou navegador.

| Estimativas após referência de 4.000 kbps | Ordem observada |
| --- | --- |
| Um a 1.200 por três janelas; outro a 4.000 | Recuo isolado; alvo Main 4.000, sem limite de FPS. Na terceira janela, pedido Light; no IDR leve só o restrito mudou. |
| Ambos a 1.200 por três janelas | Ofertas 3.840/2.688/2.903; um único recuo, alvos 2.800/3.024/3.265. Pedido Light na terceira janela e troca dos dois no IDR leve. Nenhum alvo abaixo de 2.000; o gatilho de 30 FPS não ocorreu. |
| Ambos a 3.200/2.560/2.048/1.640/1.400/1.200/1.200/1.200 | Sem pedido Light. Alvos finais 1.640/1.400/1.200/1.296/1.399; teto de 30 FPS na quinta janela consecutiva abaixo de 2.000. |

A seleção individual e o limite global têm condições distintas. As sequências não estabelecem preferência universal entre eles. Na falha intermitente de rota, o par observado foi `Host/Prflx`. Só o teste que exige duas rotas diretas passou a entregar candidatos na resposta completa antes de liberar os candidatos do emissor. Confere as rotas antes do envio e preserva a asserção final; `Prflx` não anunciado continua desconhecido.

Em `app/`, `cargo test --offline -j 2 --lib -- bandwidth_feedback_orders a_poor_viewer_switches prflx_unannounced browser_feedback_uses --nocapture`: 4 passaram. `cargo test --offline -j 2 --lib <filtro> --quiet`: `rtc::` 43 passaram, 4 ignorados; `bitrate::` 23 passaram. Mais oito rodadas RTC com `-- --skip bandwidth_feedback_orders`: 42 passaram e 4 ignorados por rodada. `cargo fmt --check`, `cargo clippy --offline -j 2 --all-targets -- -D warnings` e `git diff --check` passaram. Auto-revisão: somente módulos de teste e registros, sem novas escritas em `pending` ou injeção de recuos.

## T6 — áudio: controles locais e rodada móvel encerrada

**Rodada móvel observacional realizada com a transmissão aberta pelo usuário.** T3 bloqueou o principal; T4 revisada é local e T5 segue bloqueada. Os controles abaixo não medem reprodução no celular.

Em 375 s do emissor R3, cinco conexões observadas ao longo do tempo, todas com bytes apenas no leve (não necessariamente simultâneas). Das 376 janelas, somente a inicial registrou descartes, antes da primeira cópia. Há lacunas de observação possíveis. No Chromium do PC silenciado, 337 amostras em 336 s: 960×540, Opus, 16.800 pacotes de áudio adicionais, zero incrementos de perdas, descartes e eventos de compensação, jitter máximo amostrado de 1 ms. Não são estatísticas do telefone.

Relato no mesmo celular: engasgos mais curtos e suaves, poucos no Firefox, mais no Chrome. Sem marcação exata de troca, estatísticas móveis ou controle com vídeo principal. O alvo Opus é comum (128 kbps); impacto indireto do tráfego de vídeo sobre áudio não isolado. Não atribuir causa ou ganho a um navegador, ao perfil de vídeo ou ao emissor.

- Node 8/8. O teste existente contava 3 intervalos antes da troca de áudio e 1 depois. Com cinco amostras contínuas, há 4 intervalos apesar da troca de perfil, ausência e substituição do vídeo. Troca de áudio e reconexão cortam os deltas.
- `slow_audio_peer_isolated` 1/1 em loopback: antes da liberação, saudável 11/11, lento 6, fila de entrada 0. Saudável avançou 960 ticks RTP por pacote; no lento, após bloqueio, +4.800 em i=11; após descarte por idade de i=12, +1.920 em i=13 e +960 em i=14. São timestamps de transporte, não de saída sonora.

### Protocolo após autorização

1. Anotar aparelho/SO, versões, emissor R3, rede, saída, volume, cena com áudio e duração. Manter tudo fixo, repetir o mesmo trecho em primeiro plano, um navegador por vez. Conferir diferença entre relógios do celular e PC antes e depois. Usar data, hora com segundos e fuso; marcar início, fim e cada engasgo com duração aproximada.
2. Separar percepção e medição. Sem alterar o site, só o relato e os horários manuais estão previstos com segurança. Verificar se a versão móvel oferece histórico WebRTC nativo (`about:webrtc` ou `chrome://webrtc-internals`); disponibilidade não confirmada. Não trocar de aba durante a cena. Só usar séries de áudio recebido com horário, preservando apenas agregados. Se ausentes, marcar **ND** por campo, nunca zero.
3. Comparar janelas antes, durante e depois: jitter RTP, atraso médio do buffer (Δdelay/Δemissões), deltas de perdas, descartes, amostras ocultadas, eventos e amostras inseridas/removidas, quando disponíveis e sem reinício. No emissor, se houver diagnóstico R3, usar `utc_ref_ms + mono_ms` da mesma sessão para alinhar captura, mixer, Opus, fila, espera, escrita, faltas e cortes. Registrar lacunas e observações perdidas. Sem alinhamento suficiente, ordem inconclusiva.

| Navegador / versão | Condições / duração | Início–fim e fuso | Relato: hora e duração | Dados móveis / fonte | Dados R3 | Primeiro desvio / hora |
|---|---|---|---|---|---|---|
| Firefox móvel | Wi-Fi, música | ND | Poucos engasgos, mais curtos e suaves | ND | Sessão R3 | ND |
| Chrome móvel | Wi-Fi, música | ND | Mais engasgos que no Firefox | ND | Sessão R3 | ND |
| Dados móveis | Música, navegador não reconfirmado | ND | Bem menos engasgos, ainda presentes | ND | Sessão R3 | ND |

Ao voltar ao Wi-Fi com a música leve, o ouvinte relatou engasgos intensos no início e periódicos após estabilizar. Retirou a associação com o estilo musical. Não foi confirmado o mesmo trecho nas duas redes. Em 419 janelas adicionais até 794 s do emissor, nenhum descarte ou primeiro desvio de áudio registrado. No Chromium local, 438 leituras adicionais, jitter máximo de 1 ms e sem aumento de perdas, descartes ou compensações. ND = dado indisponível.

Das 936 janelas do emissor, as 141 finais somaram 2.220 observações de escrita ausentes. Dessas, 16 pertencem à janela com desvio na fila (818,791 s relativos, intervalo máximo 30,3112 ms). Não houve descarte registrado nessas 141 janelas. Lacunas de diagnóstico não equivalem a pacotes perdidos. Sem horários dos engasgos ou estatísticas do telefone para correlacionar, a causa permanece inconclusiva. Manter Opus e buffers.

`—` = não executado. A bancada local requer acesso ao `RTCPeerConnection`; `keep-browser.mjs` indica recepção de áudio, sem exportar a série. `audioIntervals` resume durações e contadores, sem hora absoluta nem jitter RTP. Não extrapolar esses dados para o site.

Em rodadas adicionais autorizadas, variar só um fator por vez a partir da referência: Wi-Fi/dados, alto-falante/Bluetooth, aparelho ou emissor. O primeiro desvio não estabelece causa. Se reproduzido, definir regressão antes de qualquer correção. Manter Opus e buffers.

## T7 — custo do principal sem público (12/12/2026)

**Decisão: manter a produção.** A ocupação de VideoEncode diminuiu na bancada, mas a retomada piorou além da amplitude do controle nos três pares. T3 segue sem qualificar 1080p. Não inferir economia global, energética ou em uma transmissão.

`cfg(test)` em `video/pipeline_idle_test.rs`: fonte TestPattern 1280×720 ampliada para 1920×1080p60, 8.000 kbps, MFT de hardware, sem cópia principal; leve 960×540p30 a 1.500 kbps, quatro clones locais do quadro codificado por saída, sem rede ou decodificação durante a coleta. A codifica normalmente; B omite a chamada a `encode_latest` só após prova de IDR/SPS e aquecimento. Mesmo `update_picture` → `latest` → `LightProducer::publish` → `convert_owned`. `deactivate` revoga a geração do leve quando acaba sua própria demanda; não serve para pausar o principal.

Após 5 s de aquecimento e 1 s no modo, 60 s de cadência a partir de `ready`; modo mantido mais 5 s para o coletor externo, iniciado logo após o sinal (60 leituras, 60,318–60,332 s; janelas próximas, não sincronizadas quadro a quadro). Depois, pedido de IDR e tempo até a primeira saída com PTS ≥ pedido, exigindo IDR com SPS ativo `42c02a` de 1080p, não compatibilidade com o Chromium 3.1. Leve `42c01f`. Intervalos entre saídas leves e atraso PTS→saída após cópias em ms; p95 por posto superior. A: 3.600 quadros principais/janela; B: zero.

| Ordem / PID | CPU % | 3D % | VideoEncode % | Leve n / FPS | Intervalo p95 / máx. ms | Atraso p95 ms | IDR ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| 1A 35596 | 1,371 | 2,897 | 11,431 | 1781 / 29,683 | 39,140 / 314,109 | 5,733 | 3,705 |
| 1B 29852 | 1,198 | 1,000 | 1,000 | 1796 / 29,933 | 38,164 / 124,339 | 4,597 | 4,544 |
| 2B 7344 | 1,030 | 1,600 | 1,050 | 1799 / 29,983 | 37,840 / 54,663 | 5,346 | 4,761 |
| 2A 33760 | 1,226 | 1,000 | 9,933 | 1800 / 30,000 | 35,445 / 40,908 | 3,447 | 3,908 |
| 3A 36588 | 1,250 | 1,000 | 9,800 | 1800 / 30,000 | 36,925 / 40,583 | 3,669 | 3,595 |
| 3B 5384 | 1,232 | 1,000 | 1,000 | 1800 / 30,000 | 36,540 / 43,534 | 3,710 | 4,416 |

CPU do PID normalizada pelos processadores lógicos, uma vez por UTC, ponderada por ΔSeconds. GPU: média das leituras válidas por PID, adaptador final `14A64`, físico 0, índices 0 (3D) e 6 (VideoEncode). 1A: duas primeiras indisponíveis, 58 válidas; demais 60. Não preencher lacunas nem somar motores. Copy 3/4/9/10/11/12, VideoDecode 2, LegacyOverlay 1, Security 5, OFA 7, VR 8 e Security_1 13 indicaram individualmente 0% na resolução do contador. DWM separado, 3D índice 0 no mesmo adaptador: 0,362 / 0 / 0,167 / 0 / 0 / 0,017%; CPU DWM indisponível.

VideoEncode A−B: 10,431 / 8,883 / 8,800 pp, acima da amplitude A de 1,631 pp mesmo nos dois pares completos. CPU não supera consistentemente a amplitude de 0,144 pp; 3D varia de direção. IDR B−A: +0,839 / +0,853 / +0,821 ms contra amplitude A de 0,313 ms. Uma retomada por processo, sem inferência de impacto perceptível. Máximos de intervalo altos no par 1, sem causa demonstrada. Não extrapolar para quatro receptores, troca real de janela, latência fim a fim ou outros drivers.

TDD: `cargo test --offline -j 2 --lib idle_main_keeps_light_current -- --ignored --nocapture` detectou marcador congelado ao omitir também a atualização. Mantendo a conversão, passou antes e depois dos pares: marcador decodificado 23→377 px, estável em repouso, nova instância sintética 17→185 px, zero quadros antigos, PTS crescentes por trilha e primeiro principal elegível IDR compatível com a prova inicial. `cargo test --config profile.test.package.keep.opt-level=2 --offline -j 2 --lib idle_main_gpu_window -- --ignored --nocapture` em série, `KEEP_GPU_CASE=A/B`, `LOCALAPPDATA` exclusivo, `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/keep-gpu.ps1 -KeepPid <PID de ready validado> -Seconds 60 -OutDir <pasta da rodada>` da raiz. Autorrevisão: somente módulo de teste e registros; fmt, Clippy, testes sintéticos de SPS/repouso e verificação de diff passaram.

## T8 — decisão por objetivo

| Objetivo | Decisão | Evidência e limite |
|---|---|---|
| Distinguir oferta, resposta e vídeo efetivo no Chromium | aprovado | T1–T3: ofertas distintas, mesma resposta 3.1, PT 102 confirmado e vídeo leve decodificado. |
| Liberar Main 1080p60 com Level42 | reprovado | Nenhuma das 12 janelas atingiu 1080p, nem a 30 FPS. A resposta não prova incapacidade física. |
| Entregar Main aos capazes, isolar e recuperar o restrito sem penalizar os demais | parcial | T4: controles Rust com 1–4 receptores, reserva até 32.000 kbps e troca por IDR. Sem prova em navegadores capazes sob restrição real. Quedas simultâneas distintas produziram ordens distintas. |
| Nitidez, movimento e recuperação visual do principal | inconclusivo | T5 bloqueada sem principal recebido. |
| Áudio sem engasgos perceptíveis | inconclusivo | T6: isolamento local aprovado; houve engasgos relatados no celular. Sem série móvel sincronizada para atribuir causa ou aceitar o áudio. |
| Suspender o principal ocioso sem piorar a retomada | reprovado | T7: menor VideoEncode, mas +0,821 a +0,853 ms de retomada, acima de 0,313 ms de amplitude do controle. |
| Preservar recursos e interface no uso real | inconclusivo | Suíte local aprovada; sem validação interativa de ganhos, mixer, atalhos, bandeja, selo e rolagem, nem medição de custo do aplicativo em live. |

### Evidência de recepção reutilizada

Rótulos efêmeros por conexão, sem identificação persistida. FPS decodificados nas três janelas de cada caso (durações e contagens em T3). Taxa de bits recebida ND. Áudio RTP observado nos ensaios curtos T2 não comprova continuidade nas janelas T3.

| Oferta / FPS solicitados | Cena / receptor Chromium | Perfil / formato decodificado | FPS | Pausas observadas | Áudio por janela |
|---|---|---|---|---|---|
| R3 / 60 | TestPattern móvel / C1 | Light 960×540 | 29,984 / 29,983 / 30,000 | 0 | ND |
| Level42 / 60 | TestPattern móvel / C2 | Light 960×540 | 30,000 / 29,984 / 30,000 | 0 | ND |
| R3 / 30 | TestPattern móvel / C3 | Light 960×540 | 29,984 / 30,000 / 30,000 | 0 | ND |
| Level42 / 30 | TestPattern móvel / C4 | Light 960×540 | 30,000 / 29,836 / 29,935 | 0 | ND |

`freezeCount` zero; duração confirmada apenas em C1. T8 não repetiu Chromium nem a matriz GPU. Os oito filtros seriais passaram, um teste cada: SPS `42c02a`/`42c01f`, ida e volta Main/Light, entrada tardia, demanda, imagem em cache, fumaça sem resposta, atualização do leve e repouso. São controles locais, sem comprovação de reprodução 1080p no navegador.

### Verificação e próximos limites

Rust offline: fmt, Clippy em todos os alvos com avisos como erros, 709 testes aprovados, 22 ignorados na suíte padrão. Node inicial 57/57 em `scripts`; `git diff --check` passou. O primeiro build locked terminou em 101: Windows negou a substituição de `app/target/release/keep.exe`, R3 em uso. Controles de T1 copiados e verificados antes do build.

**Revisão cumulativa aprovada após correções na bancada.** Contadores de perdas e descartes ausentes ou reiniciados tornam a janela inconclusiva. A geração do emissor agora consta do resumo e é validada separadamente da geração do observador. `node --test 'scripts/*.test.mjs' 'design/*.test.mjs'`: 87/87 (62 scripts e 25 design). Sem nova coleta ou reclassificação retroativa das 12 janelas. Manter R3.

Com `CARGO_TARGET_DIR` exclusivo, `cargo build --offline --release --locked -j 2 --quiet` passou. Release T8 e cópia exclusiva `%TEMP%\opencode\T8-9ee54fa9-13a8-4616-bfe1-0d6af5ece636\keep-t8.exe`: SHA-256 `53F086F99FA53068D61282D43817825C74F3C44E1D579D5332E349CCE618B871`. Após o build, os controles e suas cópias mantiveram os hashes de T1. O destino padrão permaneceu R3. Release de verificação, sem promoção.

**T8 externa não autorizada e não executada.** Faltam resposta natural e vídeo efetivo no Edge e Firefox móvel; os relatos T6 de Firefox/Chrome móveis não qualificam negociação. Sem validação em máquinas sem NVIDIA, outros drivers, rotas diretas externas, TURN ou rotas incertas reais. Após revisão cumulativa e autorização específica para os navegadores, a live exige nova autorização: seis blocos de 5 min (um PC, dois PCs, celular, quarto receptor, restrição/recuperação individual controlada, movimento e filme), preservando agregados antes de recargas. Até lá, nenhum aceite externo.
