# Vídeo — referência e registro de medições

2026-12-11 · `ajustes-interface` · HEAD `ee77bd90e63334f62576ca41bd60777aea194f16`.
Estado inicial: 27 modificados e 7 entradas não rastreadas, sem staging; inventário local em
`.superpowers/sdd/2026-12-11-video-fluidez-nitidez/task-1-before.txt`. HEAD sozinho não identifica o executável.

Controle de dois perfis: `%LOCALAPPDATA%\Temp\opencode\keep-video-diagnostics-dual.exe`,
preservado no mesmo diretório como `keep-video-diagnostics-dual-e9e9ea44-a7ec-444d-a939-5dd559c6338d.exe`
com arquivo `.exe.sha256`. Conferir com `Get-FileHash` antes de usar:
`DE53F43C194A1645030257900CDBDB1B778B1D69D8776D0DAFEE3121F13B0497`.
Excluir a live antiga de perfil único.

## Live tet9jlli46 — 11/12/2026, aceite parcial

Horário local (UTC−3). Keep iniciado em 1797025575; janela do log [126,745 s; 1926,745 s), aproximadamente 18:48:22–19:18:22. Chromium: 18:48:37–19:18:36, 1.800 leituras, 1.799 s entre primeira e última, sem reinício de contadores. As janelas têm cerca de 15 s de deslocamento. Não comparar totais como se fossem da mesma trilha: o principal é codificado mesmo quando este receptor está no leve.

| Chromium — perfil recebido | Tempo | Aba visível (aprox.) | Quadros decodificados | FPS | Vídeo recebido (Mbps) |
|---|---:|---:|---:|---:|---:|
| Leve 960×540 | 251 s | 102 s | 7.567 | 30,15 | 2,03 |
| Principal 1920×1080 a 60 | 1.071 s | 807 s | 64.188 | 59,93 | 9,91 |
| Principal 1920×1080 a 30 | 477 s | 179 s | 14.308 | 30,00 | 7,87 |

Deltas de `framesDecoded` e `bytesReceived` divididos pelo tempo, atribuídos ao perfil no fim de cada intervalo (mistura de até uma amostra na troca). Divisão 60/30 pelo log às 19:10:39, confirmada no navegador. Visibilidade pelo início do intervalo. Em todos os grupos: zero perdas de pacotes reportadas, zero quadros descartados e zero congelamentos WebRTC (0 s). Cinco mudanças observadas desde a primeira amostra em 540p: 1080p às 18:48:59, 540p às 18:49:02, 1080p às 18:49:33, 540p às 18:49:36 e 1080p às 18:52:55.

**Apresentação visível:** aproximadamente 18 min 08 s; 56.845 intervalos entre callbacks, p95 33 ms, p99 35 ms, máximo 97 ms, zero pausas >100 ms. Histograma global, sem separação por perfil. Não mede apresentação em segundo plano nem no celular.

**Keep:** 1.800 amostras; 1.337 a 60 FPS (80.209 quadros, 60,02 FPS, 11,44 Mbps enfileirados em média) e 463 a 30 FPS (13.891 quadros, 30,02 FPS, 7,86 Mbps). Zero descartes locais do principal e zero perdas de fila nos dois perfis. Três espectadores em 679 amostras e quatro em 955. Leve com espectadores em 1.080 amostras; principal com TURN em 887. Log de todos os receptores: 12 mudanças para Light e 7 para Main. Perda reportada acima de 10% em 8 janelas do principal (máximo 92,97%) e 12 do leve (96,48%). Picos de relatórios por perfil, não médias da sessão nem identificação de um aparelho.

**Áudio:** Chromium, 1.433 leituras a partir de 18:54:44. Contadores finais cumulativos: 90.688 pacotes recebidos, zero perdidos ou descartados, 3 eventos de compensação, 1.474 amostras (~30,7 ms a 48 kHz), incluindo um evento anterior à primeira leitura. Usuário relatou engasgos no Firefox móvel em alto-falante e Bluetooth, inclusive com vídeo fluido. Sem estatísticas diretas do telefone; causa indeterminada.

**Carga do PC, 18:56–19:18:** média/p95/pico CPU 17,7/35/67%, GPU 39,4/72/100%, encoder 8,3/11/16%. Nas 20 amostras de GPU ≥95%, nenhuma janela correspondente com descarte local de vídeo. Isso não exclui atraso de áudio.

**Qualidade percebida:** às 19:01:13, entrada do quarto espectador e TURN no principal coincidiram com queda do alvo de 15 para 8 Mbps. Com quatro no principal, o orçamento de 32 Mbps também limita a 8 Mbps por cópia. O usuário e outro espectador relataram artefatos; comparação visual com o período a 10 Mbps inconclusiva. A mudança manual para 30 FPS melhorou parcialmente a imagem; movimento rápido sustentado piorou o detalhe, com recuperação estimada em 1 s após estabilizar. Não há prova de causa específica no encoder. A live não substitui a matriz controlada com fonte alinhada, versão anterior e `/share`, nem comprova compatibilidade universal do Main 4.2 com SDP 3.1. Próximo teste: repetir trecho movimento→repouso a 8 Mbps em 60/30 FPS e coletar estatísticas de áudio e vídeo no próprio telefone.

Candidato: `cargo build --release` aprovado. Cópia exclusiva em
`%LOCALAPPDATA%/Temp/opencode/keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe`.
SHA-256 idêntico ao de `app/target/release/keep.exe`: `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE`.

| Versão | Execuções por cenário | Resultado e decisão |
|---|---:|---|
| Controle dual | 0/12 | Hash confirmado; sem autorização para transmitir |
| `/share` | 0/12 | Referência visual pendente |
| Candidato | 0/12 | Live observacional registrada acima; comparação controlada por receptor pendente |

## Aceite integrado local — 11/12/2026

Sem abrir o Keep ou transmitir. A tabela compara comportamentos em testes, não duas lives.

| Tarefa | Antes | Depois e decisão |
|---|---|---|
| 2 · Troca | Reserva de 650 ms podia interromper o ativo | Manter o ativo até enfileirar o IDR válido do destino. Com 250 candidatos 10 ms atrasados em 5 s simulados, 251/251 Main enviados, uma expiração e nenhuma troca. RTP sintético com IDRs novos manteve SSRC e relógio crescente. |
| 3 · Filas | Um bloqueio individual sinalizava descarte global de 0,025 | Manter recuperação por receptor/perfil, com espaço e intervalo mínimo de 500 ms. Só todas as filas cheias sinalizam 0,025. Exigir duas janelas cheias consecutivas, inclusive após expiração. Pressão injetada no teste RTP; sem injeção específica de PLI/FIR. |
| 4 · Perda | Segunda leitura repetia 30% sem relato novo | Manter consumo único: segunda leitura zero; perda ≥2% só inibe subida por menos de 5 s sem renovação pelo silêncio. Amostras injetadas, sem transporte RTCP real. |
| 5 · FPS | Janela podia sobreviver à mudança manual de formato | Manter reset por largura, altura e FPS configurado, inclusive 60→30→60. Acima de 30 FPS, limitar a 30 após cinco leituras abaixo de 2.000 kbps e restaurar após dez ≥3.200 kbps, preservando resolução. Sem calibração visual de 4/6 Mbps. |
| 6 · Compressão | Constrained Baseline, QualityVsSpeed 33 | Manter padrão; descartar 50/75, High e mudança isolada de SDP pelos resultados abaixo. |

### Clipes e ensaio de compressão da tarefa 6

`%LOCALAPPDATA%\Temp\opencode\keep-clips-17600\`: MP4 de 60 s desde zero, 1920×1080 H.264 High, AAC mono 48 kHz. Metadados e SHA-256 conferidos; origem, cortes, marcadores e pulsos ainda precisam de validação para a matriz.

| Arquivo | FPS | SHA-256 |
|---|---:|---|
| sombras-24.mp4 | 24 | `82BDC7CAC3B2229F457BE53DD8D3805506497A7F12D9297E794CF381EC9AFF6A` |
| panorama-30.mp4 | 30 | `FD9FC3BC705BAFF58FF342A80904E913ACF3C04F0391A1E882B614FDEFF4FF05` |
| movimento-60.mp4 | 60 | `6BA168F22C65EDA93EFD00C8BB685C4306045B9C0CDB492360C9F912A50B3EAA` |
| parada-60.mp4 | 60 | `853B6A0490C5B0857B23E6BD463AEB9C3D3B155D921C09F20D8EBA5CFA3F275C` |

RTX 4070 SUPER, driver 621.40, NVIDIA H.264 MFT. Main a 8.000 kbps, CBR e baixa latência. Uma execução por combinação, 180 quadros após conversão para 1080p60 NV12, sem espera de relógio. SSIM All alinhado por índice / p95 de encode em µs, sem preparo da textura:

| Clipe | 33 | 50 | 75 |
|---|---|---|---|
| movimento | 0,990878 / 2584 | 0,990919 / 2999 | 0,991138 / 3963 |
| parada | 0,999963 / 2161 | 0,999974 / 2554 | 0,999982 / 3412 |
| sombras | 0,998468 / 3600 | 0,998565 / 3905 | 0,998631 / 4803 |
| panorama | 0,999866 / 2355 | 0,999866 / 2711 | 0,999879 / 3533 |

Ganho máximo de SSIM de 0,000260, p95 maior em todos; tamanhos variaram mesmo em CBR. Sem ganho perceptível repetível demonstrado. High produziu `64002a`/`64001f`, incompatíveis com o perfil negociado localmente. Com 33/50/75, SPS `42c02a`/`42c01f`. Oferta e resposta webrtc-rs `42e01f` (Constrained Baseline 3.1) comportam Light 960×540/30, mas Main 1080p60 excede 3.1 (8160 MB/quadro e 489600 MB/s contra 3600 e 108000). Assimetria de nível não autoriza exceder a resposta. **Suporte dos receptores pendente**; RTP não prova decodificação.

### Tarefa 7 · Verificações

Em `app/`, CMake do Visual Studio e `LOCALAPPDATA` exclusivo por comando Cargo. `cargo fmt --check`, `git diff --check` (avisos LF/CRLF), Clippy em todos os alvos com avisos como erros e `cargo test --quiet` passaram: 666 aprovados, zero falhas, 12 ignorados.

Quatro ignorados passaram separadamente (1/1 cada): `the_light_encoder_runs_on_demand_at_30_fps`, `light_demand_can_start_on_a_cached_picture`, `hardware_annex_b_sps_for_both_profiles` (Main `42c02a`, Light `42c01f`) e `hardware_quality_switch_round_trip_1080p60`. Neste último, NVIDIA MFT, Main 59 quadros em 1,001 s, Light 31 em 1,003 s; ida 68,68 ms, volta 16,88 ms, zero rejeições e PTS crescente. TestPattern ampliado de 720p, pedidos manuais, build de teste. Na tarefa 2 o retorno em depuração chegou a 533,11 ms após rejeitar um IDR atrasado; uma execução rápida não garante convergência em outros ambientes.

Outros oito ignorados na tarefa 7: `hear_the_sounds`, `invalid_call_reopens_the_same_monitor_duplication`, `the_gpu_rotates_the_desktop_and_clips_a_cursor_without_flipping_it`, `a_rejected_format_probe_reuses_the_current_desktop_picture`, `changing_live_quality_keeps_sending_and_produces_a_new_keyframe`, `desktop_duplication_keeps_encoding_for_a_minute_and_after_a_format_change`, `stationary_source_keeps_encoding_at_30_and_60_fps`, `the_real_encoder_reports_the_outcome_of_a_rate_change`.

**Aceite controlado pendente.** A live observacional cobriu 30 minutos no Chromium, com mudança manual para 30 FPS. Faltam dados diretos do Firefox móvel, latência, sincronismo A/V e comparação visual alinhada. No ensaio controlado, separar entrada tardia, restrição individual, restauração e redução global.

**Picos de GPU:** nas nove amostras com GPU a 100% (19:06:56–19:07:08), NVENC marcou 9–10%. Nas duas com NVENC a 16% (19:00:13–14), GPU marcou 42%. Contadores da placa inteira, sem atribuição por processo. Próxima coleta: separar uso por processo e motor (3D, cópia, processamento, codificação e decodificação), inclusive com o Keep fechado.

## Roteiro após autorização

1. Preparar quatro arquivos de 60 s, início local `00:00:00.000`, fim exclusivo `00:01:00.000`: F24 filme com legendas e sombras (1440 quadros), P30 panorâmica (1800), X60 partículas (3600), S60 imagem fixa (3600). Em manifesto externo registrar arquivo original, SHA-256, ponto de corte original, FPS, resolução, hash final e quadro inicial de cada trecho. Fontes e cortes originais pendentes.
2. Gravar na margem o ID, quadro e tempo relativo; a cada 10 s desde zero, exibir quadrado branco por um quadro e emitir tom de 1 kHz por 50 ms simultaneamente. Excluir a margem da avaliação visual. Em S60 repetir também sem sobreposição para medir repouso real em série separada.
3. Fixar máquina, driver, player a 1×, tela, rede/rota, áudio, pedido 1080p60, dispositivos e versões dos receptores (Chromium e Firefox móvel). Registrar configurações efetivas, perfil e transporte direto/TURN. Com `LOCALAPPDATA` original, usar `KEEP_VIDEO_DIAGNOSTICS=1` no Keep. Estabilizar por 30 s antes do primeiro pulso. Repetir F24, P30, X60 e S60 três vezes por versão, alternando a ordem das versões a cada rodada. Para cenário de troca separado, solicitar leve em 20 s e principal em 40 s quando disponível; marcar pedido e primeiro quadro de destino.
4. Capturar `getStats()` antes do início e a cada segundo até o fim (inbound-rtp de vídeo, SSRC, codecId → mimeType/fmtp, dimensões, contadores). Registrar continuamente `requestVideoFrameCallback` com expectedDisplayTime, mediaTime e presentedFrames. Guardar log do emissor, CPU/GPU e upload do host a 1 Hz, eventos e gravação conjunta da origem e receptor com áudio em relógio comum. Exportar **antes de fechar ou recarregar** para `%LOCALAPPDATA%\Temp\opencode\keep-medicoes\<execucao>\<receptor>\`, fora do Git.

## CSV externo e cálculo

ID de execução = versão + cenário + trecho + repetição + UTC. Uma linha por execução, receptor e janela `[s,s+1)` para s=0…59 desde o primeiro pulso recebido. Usar `NA` com motivo para ausências, reinícios de contador ou mudanças de SSRC sem continuidade.

```csv
execucao,receptor,s,quadro_origem,evento,perfil,codec,fmtp,largura,altura,fps_apresentados,p95_ms,p99_ms,pausas_gt100,perdas_pacotes,descartes_quadros,idrs,video_mbps,av_ms,latencia_ms,cpu_pct,gpu_pct,upload_mbps,observacao
```

Calcular FPS por ΔpresentedFrames/Δt; intervalos entre apresentações consecutivas pelo horário de exibição, atribuídos ao segundo de término. Marcar saltos de callbacks como amostragem incompleta. Calcular p95/p99 por posto superior sobre os intervalos brutos da janela e novamente do minuto; contar pausas estritamente acima de 100 ms e somar por minuto. Usar deltas de packetsLost, framesDropped e `8 × ΔbytesReceived / Δt_s / 10⁶`. Contar IDRs confirmados por log/fluxo, sem equiparar pedidos ou keyFramesDecoded a IDRs. Medir A/V como áudio menos vídeo recebido e latência como exibição recebida menos origem do mesmo pulso, em ms.

Conferir IDs de quadro, pulsos e eventos de troca antes de parear. Separar codec, perfil, dimensões, FPS, rota e faixa de taxa; comparar compressão apenas com vídeo real dentro de ±5% do controle e quadros correspondentes. Registrar por métrica a mediana dos três resultados de minuto e mínimo–máximo como ruído; sem três execuções válidas, manter pendente.
