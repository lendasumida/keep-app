# Keep — entrega de vídeo e referência local de `/share` · 12/12/2026

## T1 — controle e caminhos de mídia

**Manter R3 e vídeo exclusivamente H.264 no Keep.** No código local do site, a superfície muda a preferência inicial. A rodada T3 observou VP9 e H.264 no site, sem comprovar 1080p60. O histórico do Chromium integrado reprova repetir a troca isolada de oferta 3.1 → 4.2.

### Controle congelado

- Keep: `git rev-parse HEAD` → `ee77bd90e63334f62576ca41bd60777aea194f16`. Antes de T1, `git status --short`: 35 ` M`, 36 `??`, nada preparado. Inclui `rtc.rs`, `session.rs` e `video/h264.rs` modificados e `rtc_h264.rs` não rastreado. A leitura abaixo é da árvore local; o HEAD não identifica o binário.
- `Get-FileHash app/target/release/keep.exe`: SHA-256 `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C` (R3 esperada). Cópia exclusiva `%TEMP%\opencode\keep-R3-T1-09bee06d-0b3b-447e-97e9-5f7257764fec.exe`, mesmo hash verificado.
- `../peek-main`: HEAD `5f59d73f41192cd73d28e96c6900492938165f9e`, `git status --short` vazio. Sem vínculo verificado com a publicação. Referências web abaixo relativas a `src/app/`; Keep a `app/src/`.

| origem | versão | superfície | modo | captura | codecs por ordem | limite por cópia | política de adaptação | evidência |
|---|---|---|---|---|---|---|---|---|
| `/share` local | 5f59d73 | monitor | auto → movimento | `getDisplayMedia`, padrão 1080p60 solicitado | H.264 → VP9 → AV1 → VP8 | até 8.000 kbps, dividido conforme n | manter FPS | `rtc.ts:118–147,203–263`; `useHost.ts:85–160` |
| `/share` local | 5f59d73 | janela | auto → detalhes | mesma solicitação | VP9 → H.264 → AV1 → VP8 | mesmo cálculo | manter resolução | mesmos trechos; `identity.ts:268–291` |
| Keep local | ee77bd9 + alterações | monitor / janela | Main e Light | Windows Graphics Capture; também DXGI para monitor conforme opção | H.264 | orçamento de 32.000 kbps; Light ≤2.000; relay ou rota incerta ≤8.000 | compatibilidade, rota, saúde, reserva e troca por IDR | `video/capture.rs:136–142,309–315`; `bitrate.rs:4–11,30–35`; `rtc.rs:248–268,394–454,542–560` |

### O que o navegador pede e o que pode aplicar

1. `useHost.ts:343,382` chama `captureScreen`. A configuração pode estar salva. `videoConstraints` pede 720p ou 1080p como dimensões ideais, ou omite ambas em `source`; 30/60 FPS são ideal e máximo. `resolveOptimize` usa `getSettings().displaySurface`: só `monitor` resolve para `motion`; janela, aba e valor ausente dão `detail`. Escolha explícita prevalece. `contentHint` é sugestão. A ordem genérica do `README.md:15–16` corresponde a detalhes.
2. Ao receber a lista inicial ou uma entrada, `offerTo` cria uma conexão por cópia, adiciona vídeo `sendonly` com uma codificação e `maxBitrate` inicial, e áudio separado. Antes de `createOffer`, `preferScreenCodecs` reordena capacidades **do emissor** disponíveis, mantendo as demais ao final; API ausente ou falha deixa a ordem padrão. O host instala a oferta, envia `localDescription`, chama `tuneSenders` e depois instala a resposta e libera ICE (`useHost.ts:112–166,278–310`).
3. `n` é o tamanho do mapa de conexões, não pessoas distintas (`README.md:231–232`). `bitratePerViewer` calcula em bit/s `min(8_000_000, floor(32_000_000/max(1,n)))`. Conferência em PowerShell de `min(8.000, floor(32.000/n))` em kbps: **1 → 8.000; 4 → 8.000; 5 → 6.400**. Nos três casos coincide com a conversão do código. São tetos solicitados, não taxas medidas.
4. Após oferta, saída, troca de fonte ou ajuste, `tuneSender` serializa `getParameters` → `degradationPreference` (`maintain-framerate` ou `maintain-resolution`) e `maxBitrate` por codificação → `setParameters`. Falhas são absorvidas. `updateSettings` persiste, tenta `applyConstraints` e atualiza o hint; trocar fonte tenta `replaceTrack`. Nenhum desses ajustes refaz a oferta ou reordena codecs na conexão existente. A nova ordem vale para novas ofertas, inclusive reconexões (`rtc.ts:225–245`; `useHost.ts:85–109,397–434`). Sem leitura posterior que confirme os valores aplicados.

### Resposta e reprodução no cliente local

`useViewer.ts:228–290,323–375` recebe a oferta, instala a descrição remota, libera ICE e chama `createAnswer`. `withStereoAudio` tenta acrescentar apenas parâmetros ausentes de Opus (`stereo=1`, `sprop-stereo=1`, `maxaveragebitrate=160000`); se recusado, tenta a resposta original. Devolve `pc.localDescription` (`rtc.ts:98–116`). Não edita o vídeo. `ontrack` → `event.streams[0]` → `attach` → `video.srcObject` → `play()` com tentativa silenciada se necessário (`useViewer.ts:155–205`). Conexão estabelecida não prova decodificação.

Não encontrei anúncio paralelo de capacidade de vídeo no cliente: a abertura do WebSocket usa dados de sala, papel e identificação, sem envio inicial do viewer; seguem resposta e candidatos ICE, além de manutenção e nome (`signal.ts:43,78,117–120`; `useViewer.ts:250,288,363–375,451`). A consulta ICE trata de conectividade; `getStats` alimenta a indicação local de rota. Sem mensagem de nível, resolução ou FPS por canal de dados. Feedback de transporte não substitui a capacidade negociada.

### Por que o Keep selecionou Light no histórico

`session.rs:354–359,612–625,695–699,822–835` liga captura e filas Main/Light a `Host::send_video`, feedback e sinalização. `rtc.rs:99–100,837–876,1083,1246–1250,1284–1336` oferece H.264 `42e01f`, modo 1, assimetria, PT 102; aceita resposta da tentativa vigente e trata candidatos. O vínculo da trilha e a negociação alimentam `ReceiverCaps::bound` (`rtc.rs:188–216`; `rtc_h264.rs:118–205`): PT, H.264/90000, parâmetros da resposta e MID precisam corresponder. Só assimetria bilateral permite elevar o nível com `max-recv-level` válido. `max-fs` e `max-mbps` não dispensam validar o nível do SPS.

`video/h264.rs:186–261` e `rtc.rs:938–948` verificam o SPS ativo. `ReceiverCaps::accepts` exige Constrained Baseline, nível permitido, dimensões e FPS positivos, limites de macroblocos por quadro, eixo e segundo. Em 3.1 são 3.600/quadro e 108.000/s (`rtc_h264.rs:13–35`). 1080p exige 120 × 68 = 8.160/quadro mesmo a 30 FPS; os SPS 4.0/4.2 também excedem 3.1. 540p30 exige 60 × 34 = 2.040/quadro e 61.200/s. Motivo: **principal incompatível**, aguardar leve compatível (`rtc.rs:426–454`), sem relaxar o filtro. Saúde e orçamento também podem reter Light em outros casos. Só quadros autorizados seguem à rota e escrita RTP (`rtc.rs:542–560,696`).

Antes do envio, `app/src/rtc.rs:1769–1775` confere novamente a reserva da conexão e aplica o teto de 8.000 kbps também quando a rota é desconhecida.

### Histórico importado — somente Chromium integrado

[Negociação anterior, T3 e T8](2026-12-12-keep-negociacao-resultados.md#t3--janelas-automáticas-de-decodificação). TestPattern, três janelas consecutivas por linha, valores na mesma ordem. Nas 12: resposta `42e01f` sem extensões de nível, PT vinculado/recebido 102, Light 960×540 SPS `42c01f`. Nenhuma qualificou 1080p.

| Oferta / FPS pedidos | SPS Main 1080p | Duração (s) | Quadros decodificados | FPS decodificados |
|---|---|---|---|---|
| R3 `42e01f` / 60 | `42c02a` | 60,999 / 60,001 / 60,001 | 1829 / 1799 / 1800 | 29,984 / 29,983 / 30,000 |
| Level42 `42e02a` / 60 | `42c02a` | 61,000 / 60,999 / 60,001 | 1830 / 1829 / 1800 | 30,000 / 29,984 / 30,000 |
| R3 `42e01f` / 30 | `42c028` | 61,000 / 60,001 / 60,999 | 1829 / 1800 / 1830 | 29,984 / 30,000 / 30,000 |
| Level42 `42e02a` / 30 | `42c028` | 60,001 / 61,000 / 61,000 | 1800 / 1820 / 1826 | 30,000 / 29,836 / 29,935 |

`freezeCount` zero nas 12; duração conferida só nas três R3/60, ND nas nove restantes. Bitrate recebido e áudio por janela ND. Sem reclassificação, nova execução ou inferência sobre capacidade física, `/share`, Edge ou celular.

## T2 — medição comum de entrega

**Revisão 1 (`task-21-before`).** Sem `trackIdentifier`, só aceitar o mesmo receptor de vídeo único ligado à trilha exibida antes e depois da leitura. `node --test scripts/keep-delivery.test.mjs`: RED 4/11 falharam (multivídeo, divergência, API ausente, troca durante leitura), agora ND; GREEN 11/11 incluindo receptor único e seleção explícita. `node --test 'scripts/*.test.mjs'`: 73/73. Sem exportar IDs. Ensaios Chromium abaixo anteriores à revisão.

**Node verde; leitura Chromium confirmada, taxas inconclusivas.** `node --test scripts/keep-delivery.test.mjs`: RED 5 falhas com APIs vazias, GREEN 5/5; autorrevisão RED 1/6 (dois leitores começavam na geração 1), GREEN 6/6 com sequência por módulo e nova conferência da trilha após leitura. `node --test 'scripts/*.test.mjs'`: 68/68. `git diff --check`: passou, avisos de finais de linha. Dados de teste: Δ60.000.000 bytes em 60 s → 8.000 kbps; 1080p com 3.420 quadros → 57 FPS, aprovada; 3.419 reprovada; 1.710 a 30 parcial; 540p60 reprovada.

`scripts/keep-delivery.mjs` autônomo: `createDeliveryReader(pc,video)` → `await reader.sample()` a cada segundo, `reader.stop()` ao terminar. `summarizeDelivery(rows,60)` usa deltas de estatísticas da trilha exibida, exige ≥60 s visíveis, intervalos ≤2 s, formato constante conferido no elemento, contadores contínuos e codec primário único. `await readSender(pcEmissor)` separa captura, saída e limitação. `null` = ND; conservar falhas na janela. Não misturar páginas ou execuções. Sem gravação de mídia, SDP, ICE ou identificadores. A classificação comum não substitui `qualifyWindow` nem autoriza alterar H.264 no Keep.

Procedimento: `.superpowers/sdd/2026-12-12-keep-entrega-share/task-2-report.md`, cópia temporária da bancada `browser_local_offer`, `r3`/60, sem alteração da oferta. Duas conexões locais independentes, ambas com término normal. Em cada uma, o coletor comum amostrou a primeira janela e registrou H.264 PT 102, 960×540 nas estatísticas e no elemento, mas `visible:false` na última leitura. As duas janelas comuns e as seis da bancada Keep foram inconclusivas. FPS e bitrate sustentados ND. A causa das mudanças de visibilidade não foi estabelecida. Não usar como comparação de taxa com o site.

## T3 — controle local medido, `/share` observado parcialmente

Bancada de teste Keep 1.1.0 R3/60 na cópia temporária de T2, SHA-256 `6BEC89103CDCAE9E9587932B4322682964D7D916782E350524FDCA774ECD133B`. Compilação `cargo test --offline -j 2 --release --lib browser_local_offer --no-run` concluída; coletor corrigido incorporado e conferido byte a byte. Testes Node da preparação 3/3 e suíte de scripts 73/73. Três resumos `delivery` pareados com `windows`, duração e visibilidade por janela e deltas de perdas, descartes e congelamentos. Ocultação descarta a série e exige novo aquecimento, sem ampliar os 300 s.

Execução, leitura DOM e protocolo proposto: `.superpowers/sdd/2026-12-12-keep-entrega-share/task-3-report.md`. Cena local `cena-t3.html` 1920×1080 com alvo de 60 Hz e contador. A bancada usa TestPattern 720p ampliado, não a mesma cena. Não comparar nitidez ou extrapolar a taxa desse padrão para uma live.

Chromium integrado 152.0.7977.167, loopback, um espectador. Principal 1920×1080p60 SPS `42c02a`; oferta e resposta `42e01f`, modo 1, assimetria bilateral, sem extensões. Seleção Light 960×540p30 SPS `42c01f`. Aquecimento de 30 s, zero invalidações. Os dois coletores coincidiram nos FPS e reprovaram Full HD em cada janela. Taxa abaixo é de payload recebido; limitação e escala WebRTC de emissão ND.

| Janela visível | Duração (s) | Codec/PT | Recebido | FPS decodificados | kbps | Perdas / descartes / congelamentos / pausas |
|---|---:|---|---|---:|---:|---|
| 1 | 61,000 | H.264/102 | 960×540 | 29,869 | 41,861 | 0 / 0 / 0 / 0 |
| 2 | 60,000 | H.264/102 | 960×540 | 29,867 | 40,895 | 0 / 0 / 0 / 0 |
| 3 | 61,000 | H.264/102 | 960×540 | 29,853 | 41,413 | 0 / 0 / 0 / 0 |

### Rodada externa autorizada e encerrada pelo usuário

Receptor Chromium integrado 152.0.7977.167. Leitura pontual de `getStats` pela conexão existente da trilha exibida, com conferência das dimensões no elemento. Sonda em memória, não o módulo Node de T2. Usuário confirmou 1080p60 solicitado e mudança para Movimento. Versão publicada, superfície exata, captura, `outbound-rtp`, escala, limitação no emissor e SPS reais ND. Não comparar nitidez nem inferir a causa da escala.

| Estado | Codec/PT | Formato recebido | FPS instantâneo | Rota |
|---|---|---|---|---|
| Antes de Movimento, modo exato ND | VP9/121 | 1628×954 | 53–54 observados | ND |
| Movimento, mesma conexão | VP9/121 | 1628×954 | 38 | ND |
| Movimento, nova conexão | H.264/126 | 1280×636 | 29–31 observados | direta na amostra |
| Movimento, mesma nova conexão | H.264/126 | 1218×714 | 30 | direta na amostra |

H.264: oferta e resposta no PT ativo `42e01f`, modo 1, assimetria bilateral, sem extensões de nível observadas. A sonda também observou 1220×714 no elemento. Quatro ocultações interromperam a série de confirmação. Nenhuma janela externa de 60 s qualificada; taxas sustentadas, perdas por janela e congelamentos ND. Não foi demonstrada interrupção de transporte em segundo plano. O usuário dispensou o teste adicional e encerrou a live. Sem rodadas separadas de detalhes, automático ou R3 externo.

Há amostras H.264 acima de 540p e abaixo de Full HD. 1280×636 requer 80×40 = 3.200 macroblocos por quadro e 1218×714 requer 77×45 = 3.465. Ambos cabem no limite de tamanho de 3.1, ao contrário dos 8.160 de 1080p. Isso não comprova compatibilidade do principal atual nem autoriza elevar o leve.

## T4 — o limite de 540p é da variante disponível, não do nível 3.1

**T5 bloqueada.** A primeira divergência demonstrável para a entrega H.264 está na formação das opções de saída, antes do envio RTP. Na configuração de T3, o Keep tem Main 1080p60 e Light 540p30. O receptor admite só o segundo desses dois formatos. O `/share` entregou amostras intermediárias; não demonstrou Full HD. Não há evidência de que o filtro descarte uma alternativa intermediária produzida naquela sessão.

### Onde o formato é decidido

- **Referência local:** `useHost.ts:130–160` entrega a trilha a um transceptor `sendonly` por conexão, com uma codificação e teto de taxa. `rtc.ts:118–147,232–245` distingue restrições de captura e preferência de adaptação do sender (Movimento prioriza FPS). Não há par fixo de saídas nesse caminho. `useViewer.ts:282` usa a resposta nativa. Não sabemos qual estágio determinou as dimensões publicadas.
- **Main compartilhado:** `config.rs:51–58`, `video/pipeline.rs:650–691,993,1153` calculam a saída pela fonte, ajuste de proporção e caixa 720p/1080p/Original (até 3840×2160), com FPS configurado; software limita a 1280×720 e 30 para conter custo. Há limitador de cadência, mas `rtc.rs:938–948` usa o formato **do encoder** e o SPS ativo, não FPS instantâneo. A redução de cadência não renegocia o nível. `video/encoder.rs:213–216` tenta Constrained Baseline e depois Baseline; a tentativa não garante SPS admissível.
- **Light sob demanda:** `video/pipeline_light.rs:29–31,63–72,174–177,217,239–241` reconverte a última imagem da etapa compartilhada; constantes fixam conversor, relógio e segundo encoder de hardware em 960×540p30. Software forçado desabilita essa saída. É a variante de baixo custo prevista para receptores restritos (plano, linha 18; desenho `2026-12-11-video-fluidez-nitidez-design.md:11`), com orçamento próprio de 1.500–2.000 kbps. Não é uma resolução calculada do SDP. Até esse formato supera 3.0 (1.620/quadro, 40.500/s).
- **Seleção:** `rtc.rs:244–269,394–454` guarda dois fluxos, sem redimensionamento por conexão. `video/h264.rs:186–261` confere SPS, crop, PPS e IDR. Incompatibilidade basta para vetar Main; reserva, rota, saúde, geração e IDR continuam necessários. Sem saída elegível não se força Main.

**Por conexão:** em T3 local, a fonte sintética nasceu 720p e foi ampliada no teste; o encoder produziu Main 1080p60, vetado antes de RTP. Nas três janelas, Light foi decodificado sem congelamento registrado. Assim, CPU/banda não são necessárias para explicar a seleção, nem há tentativa frustrada de decodificar Main. No site, separar a conexão VP9 da nova H.264: nesta, sem captura, saída do encoder e limitação sincronizadas, não se distingue redução na fonte de adaptação por CPU/banda ou outra decisão do emissor. As leituras pontuais não qualificam estabilidade nem demonstram falha de decodificação.

### Experimento de capacidade

Hipótese: mantendo a resposta 3.1, as geometrias intermediárias passam pelo mesmo filtro. Nos dois casos T3, `42e01f` bilateral, modo 1, assimetria bilateral, sem `max-recv-level`, `max-fs` ou `max-mbps` observados. Keep PT 102; site PT ativo 126. Ambos os códigos oferecem `sendonly` (`rtc.rs:1160` e T1); direção textual da resposta externa e vínculo interno do sender publicado ND. `receiver_caps_31_delivery_formats` modela `sendonly` → `recvonly`, MID e vínculo H264/90000 consistentes, sem reproduzir SDP real. Varia só o formato candidato a cada comparação; repete a matriz mudando apenas o PT. Os tripletos de SPS são **hipotéticos**, não SPS do site nem validação de bitstream.

| Formato candidato | SPS | Macroblocos/quadro | Macroblocos/s | Filtro 3.1 |
|---|---|---:|---:|---|
| 960×540p30 | `42c01f` | 60×34 = 2.040 | 61.200 | aceita |
| 1280×636p29/30/31 | `42c01f` | 80×40 = 3.200 | 92.800 / 96.000 / 99.200 | aceita |
| 1218 ou 1220×714p30 | `42c01f` | 77×45 = 3.465 | 103.950 | aceita |
| 1280×720p30 | `42c01f` | 80×45 = 3.600 | 108.000 | aceita no limite |
| 1280×720p60 | `42c020` | 3.600 | 216.000 | veta taxa e nível |
| 1920×1080p30 | `42c028` | 120×68 = 8.160 | 244.800 | veta tamanho, taxa e nível |
| 1920×1080p60 | `42c02a` | 8.160 | 489.600 | veta tamanho, taxa e nível |

1220×714 veio só do elemento; 30 FPS nesse caso é simulação. H.264 Anexo A, tabela A-1 e RFC 6184 §§8.1, 8.2.2: no filtro (`rtc_h264.rs:23–39,153–205`), arredondar cada eixo para cima em blocos de 16, conferir também eixo² ≤ 8×MaxFS, perfil e nível do SPS. Assimetria não concede nível superior sozinha. Extensões de tamanho/taxa não liberam SPS superior. Para estes SPS, procurar recepção efetiva 4.2 para 60 ou 4.0 para 30 (parcial), por nível negociado ou `max-recv-level` válido com assimetria bilateral. Oferta maior sozinha já falhou. Capacidade sinalizada ainda exige prova de decodificação.

Verificação local em `app/`: `cargo test --offline -j 2 --lib` com filtros `receiver_caps_31`, `receiver_caps_active_format`, `receiver_caps_limits`, `browser_bound_payload_and_rejection` → 5 testes distintos passaram, matriz idêntica em ambos os PTs. `cargo fmt --check` e `cargo clippy --offline -j 2 --all-targets -- -D warnings` passaram após ajuste de formatação. Autorrevisão e reprodução: `.superpowers/sdd/2026-12-12-keep-entrega-share/task-4-report.md`.

### Decisão: objetivo A — investigar Full HD em H.264

Usuário escolheu investigar 1080p60. Sem reduzir o principal compartilhado a 720p30. Mudança de receptor web ou arquitetura exige desenho e aprovação próprios.

#### A1 — distinguir decodificação de sinalização

Chromium integrado 152.0.7977.167, página local `cena-t3.html`, sem transmissão. `RTCRtpReceiver.getCapabilities('video')` e uma oferta nativa `recvonly` (`new RTCPeerConnection({iceServers:[]})`, `addTransceiver('video',{direction:'recvonly'})`, `createOffer()` sem aplicar ou transmitir) mostraram cinco perfis H.264 `42001f`, `42e01f`, `4d001f`, `f4001f`, `64001f` nos modos 0 e 1. Todos no nível 3.1, sem `max-recv-level`, `max-fs` ou `max-mbps` observados. Inverter a autoria da oferta não revelou 4.2. Não foi uma negociação completa.

Controle independente: WebCodecs e MediaCapabilities em modo arquivo indicaram suporte a `avc1.42C02A` e `avc1.42E02A`. Ensaio real apenas do primeiro: canvas 1920×1080, 180 entradas espaçadas por relógio com PTS `round(i × 1e6 / 60)` µs, `VideoEncoder` em tempo real, alvo 20 Mbps, Annex B, pedido de quadro-chave a cada 60 quadros. Cada chunk seguiu para `VideoDecoder` local, sem reescrita. Três SPS observados `42c02a`. Após ambos os flushes: 180 chunks, 180 quadros decodificados em 2.992,1 ms desde antes do primeiro envio, todos com dimensões de exibição e PTS esperados, sem erro ou amostra oculta. Teste curto de decodificação, sem validar apresentação, uso de hardware, transmissão, bitstream do Media Foundation ou sustentação por três janelas. Não é sinalização de capacidade WebRTC.

Referências públicas, ramo principal consultado (não uma identificação exata do binário): [libwebrtc H.264](https://webrtc.googlesource.com/src/+/refs/heads/main/modules/video_coding/codecs/h264/h264.cc) lista 3.1 nos perfis padrão; [geração de resposta](https://webrtc.googlesource.com/src/+/refs/heads/main/media/base/sdp_video_format_utils.cc) escolhe nível local com assimetria bilateral, mínimo sem ela. [RFC 6184 §8.2.2](https://www.rfc-editor.org/rfc/rfc6184#section-8.2.2) limita a direção emissor → receptor à capacidade de recepção sinalizada. Para a resposta observada, não há evidência de veto indevido em Rust. Atribuir a escala específica do `/share` ao navegador, rede ou CPU permanece inconclusivo.

#### A2 — Edge e Firefox instalados, rodada local autorizada

Bancada T3 sintética, 60 FPS solicitados, novas conexões e perfis temporários. Oferta real por loopback, leitura de `createAnswer` sem editar SDP ou preferências de codec. PT 102, modo 1, assimetria bilateral, sem `max-recv-level`, `max-fs` ou `max-mbps` observados. Nenhuma seção de vídeo rejeitada.

| Receptor | Oferta | Resposta | Transporte e imagem |
|---|---|---|---|
| Edge 159.0.4402.55 | 42e01f | 42e01f | conectado, PT 102, 960×540, 195 quadros, 30 FPS instantâneos |
| Edge 159.0.4402.55 | 42e02a | 42e01f | conectado, PT 102, 960×540, 195 quadros, 30 FPS instantâneos |
| Firefox 162.0 | 42e01f | 42e01f | resposta aplicada; ICE falhou, imagem ND |
| Firefox 162.0 | 42e02a | 42e01f | resposta aplicada; ICE falhou, imagem ND |

Edge: amostras visíveis cerca de 8,5 s após criar resposta, dois encerramentos controlados, saída zero. Sem qualificar FPS sustentado. Firefox: as duas execuções iniciais saíram com 101; nova dupla com registro de estados confirmou `ice failed` após aplicar resposta. Outra dupla com preferência de loopback apenas no perfil descartável também falhou no transporte. Não atribuir a falha ao codec, nem concluir qual vídeo seria decodificado em rede normal. Nenhuma live. Não há caso positivo para T5 nos receptores investigados.

Uma via explícita WebCodecs com transporte próprio exigiria desenho separado, autorização, controle de congestionamento, áudio sincronizado e fallback. Não implementar nem tratar WebCodecs como autorização para exceder o SDP.

Regressão futura `delivery_reference`: só após obter caso positivo real, reproduzir seus parâmetros sanitizados e IDR compatível; exigir seleção Main no PT correto com reserva e geração vigentes. Manter negativos de 3.1 sem extensões para Full HD, PT errado, SPS incompatível e geração antiga. Hoje o vermelho é **entrega** (0/3 janelas Full HD), não erro demonstrado de `accepts`. Se o positivo já passar, localizar o próximo estágio que falha. Verde final: três janelas visíveis de ≥60 s, 1920×1080 ≥57 FPS cada, PT vinculado = recebido, sem congelamentos, incompatíveis ou quebra de continuidade.
