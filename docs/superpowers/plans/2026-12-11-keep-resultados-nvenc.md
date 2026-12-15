# Keep — resultados do diagnóstico de vídeo

### Pré-teste autorizado R3 — 12/12/2026

Em 553 s, principal 1920×1080 a 30 fps sem cópias, quatro leves a ~2 Mbps cada. Uma rota direta, três desconhecidas. Chromium: oferta e resposta `42e01f`, 300 leituras só em 960×540. Consulta posterior: vídeo 30 FPS, zero perdas, descartes e congelamentos; áudio sem perda de pacotes, 4.972 amostras compensadas em cinco eventos. Em 571 janelas do emissor, descartes de áudio registrados apenas no início (mono_ms=0), com lacunas de observação. Relato: Edge e Firefox do PC com imagem ruim e áudio bom; celular com vídeo fluido, qualidade mediana e áudio engasgando. Sem estatísticas do celular para atribuir causa. Reprovado o objetivo de entregar o principal neste pré-teste.

Emissor 1920×1080 a 60 FPS em hardware. Chromium com negociação natural H.264 `42e01f`, modo 1, assimetria 1: decodificou 960×540 a 30 FPS nos primeiros 24 s medidos (início UTC Unix 1797084342461 ms). Sem incremento em perdas, descartes ou congelamentos de `inbound-rtp`; Opus sem perdas ou compensações observadas. Reprodução local silenciada. O emissor registrou duas cópias leves em 69 s de sessão, nenhuma principal. Não identificar o segundo aparelho por inferência.

Callbacks de apresentação incompletos: em amostra posterior de 8,024 s houve 9 callbacks, mas `presentedFrames` aumentou 241. Descartes cumulativos de reprodução ficaram em 64 nessa amostra. Não estimar pausas visuais pelos intervalos desses callbacks. Pré-teste não valida 1080p60 nem saída de áudio móvel.

## Tarefa 1 — custo do relógio e da emissão

Base: `ajustes-interface`, HEAD `ee77bd90e63334f62576ca41bd60777aea194f16` com alterações locais. Controle histórico `keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe`, SHA-256 confirmado por `Get-FileHash`: `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE`. O executável foi identificado, sem iniciá-lo. Para isolar a instrumentação, o controle A/B usa o mesmo teste release com `KEEP_VIDEO_DIAGNOSTICS=0` ou `1`.

Em `app/`: `cargo test --release --lib diagnostics_pattern -- --ignored --nocapture`, processo e diretório de dados temporário próprios por passagem. `TestPattern` local, 1920×1080, 60 fps, 8.000 kbps solicitados, sem esticar, sem forçar software. Após o primeiro quadro, 60 s de relógio monotônico. FPS = entregas no intervalo / duração real. P95 = posto ⌈0,95 × N⌉ dos intervalos entre entregas ao consumidor local. Descartes = diferença de `dropped_frames`.

O teste exercita o encoder principal e a amostragem dos dois perfis com o leve inativo. O consumidor retém apenas instantes. A saída de diagnóstico vai para o logger de teste em stderr por fila limitada. Não mede disco do aplicativo, sessão de rede, áudio, segundo encoder ativo ou qualidade visual. Não permite concluir vantagem de NVENC.

### Rodada inicial — seis passagens com encoder de hardware

| Ordem | Diagnóstico | Duração (s) | Quadros | FPS | Descartes | P95 (ms) |
|---:|:---|---:|---:|---:|---:|---:|
| 1 | Desligado | 60,0001 | 3598 | 59,9666 | 0 | 18,317 |
| 2 | Ligado | 60,0003 | 3579 | 59,6497 | 0 | 18,012 |
| 3 | Ligado | 60,0004 | 3593 | 59,8829 | 0 | 17,720 |
| 4 | Desligado | 60,0004 | 3599 | 59,9830 | 0 | 17,848 |
| 5 | Desligado | 60,0000 | 3600 | 60,0000 | 0 | 17,609 |
| 6 | Ligado, após reinício do Windows | 60,0001 | 3600 | 59,9999 | 0 | 17,208 |

**Cadência inconclusiva.** A média caiu de 59,9832 para 59,8442 fps com o diagnóstico ligado. A diferença de 0,1390 fps supera a amplitude do controle (0,0334 fps). As passagens 2 e 3 ficaram abaixo do mínimo do controle, apesar de zero descartes registrados nas seis passagens. Os dados não demonstram que a instrumentação seja neutra nem isolam a causa da queda.

O p95 variou de 17,609 a 18,317 ms desligado e de 17,208 a 18,012 ms ligado. Nenhuma passagem ligada superou o pior p95 do controle. O menor p95 veio da única passagem após reiniciar o Windows, também a única ligada com cadência dentro da faixa do controle. Com três amostras por condição e essa mudança de ambiente, não se pode atribuir melhora do p95 ao diagnóstico.

### Revisão 1 — um lote tipado por segundo

O produtor passou de até três strings e três envios por ciclo para um envio sem alocação de strings nem formatação. O consumidor formata os dois perfis e o resumo. Nova série no mesmo boot, com 5 s de aquecimento após o primeiro quadro antes de cada janela de 60 s. Mesmo padrão e configuração, `-j 2`, logger de teste em arquivo temporário, sem console por quadro.

| Par | Diagnóstico | Duração (s) | Quadros | FPS | Descartes | P95 (ms) |
|---:|:---|---:|---:|---:|---:|---:|
| 1 | Desligado | 60,0001 | 3600 | 59,9999 | 0 | 17,622 |
| 1 | Ligado | 60,0004 | 3600 | 59,9996 | 0 | 17,568 |
| 2 | Desligado | 60,0001 | 3600 | 59,9999 | 0 | 17,442 |
| 2 | Ligado | 60,0005 | 3600 | 59,9995 | 0 | 17,572 |
| 3 | Desligado | 60,0001 | 3600 | 59,9999 | 0 | 17,703 |
| 3 | Ligado | 60,0005 | 3600 | 59,9995 | 0 | 17,633 |

**As seis passagens entregaram os mesmos 3.600 quadros sem descartes.** Pelos valores publicados, a diferença média caiu de −0,1390 para aproximadamente −0,00037 fps (59,9999 desligado e 59,99953 ligado). A janela ligada durou 0,3–0,4 ms a mais. O controle tem amplitude zero na precisão exibida: o critério estrito de FPS continua sem confirmação, embora a diferença corresponda à duração da janela.

A média dos p95 individuais foi 17,589 ms desligado e 17,591 ms ligado. Diferenças por par: −0,054, +0,130 e −0,070 ms, dentro da amplitude do controle (0,261 ms). Não há piora consistente do p95. A mudança de aquecimento, logger e condições de boot impede atribuir a diferença entre rodadas apenas ao agrupamento.

Cada passagem ligada gravou 61 resumos (incluindo a base) e 60 janelas de cada perfil; desligada, nenhuma linha. O teste usa resumo sintético, leve inativo e arquivo local, sem exercitar a sessão completa ou o `FileLog` do aplicativo. A geração principal continua inferida pelo formato e pode ocultar reinício sem mudança de formato.

## Tarefa 2 — GPU por processo

**O pico histórico de 100% continua sem atribuição.** No teste local, ativar o leve elevou a média de VideoEncode de 8,422% para 9,822%. O maior valor de 3D ocorreu com o gerador isolado. Não há evidência de saturação nas amostras; a resolução de aproximadamente um segundo pode ocultar transientes.

`diagnostics_gpu_matrix` release, 5 s de aquecimento, três processos sucessivos por cenário, `scripts/keep-gpu.ps1 -KeepPid <PID do teste> -Seconds 60 -OutDir <diretório exclusivo>`. PID conferido com `ready` escrito pelo teste. Cada linha abaixo agrega 180 leituras CIM, sem somar motores. Valores em %: **média / p95 por posto / máximo**. CPU normalizada pelos processadores lógicos, uma leitura por instante. LUID `0x00000000_0x00014476`, físico 0.

| Cenário e PIDs em ordem | CPU | 3D índice 0 | VideoEncode índice 6 |
|---|---|---|---|
| Fonte 28068, 35632, 20248 | 1,143 / 1,956 / 2,334 | 0,844 / 0 / 31 | 0 / 0 / 0 |
| Ocioso simulado 15300, 35252, 34976 | 0 / 0 / 0 | indisponível | indisponível |
| Principal 1884, 8832, 21480 | 1,109 / 1,443 / 1,695 | 1 / 1 / 1 | 8,422 / 9 / 9 |
| Principal + leve 22460, 28164, 25676 | 1,286 / 1,692 / 1,944 | 1 / 1 / 1 | 9,822 / 10 / 10 |

Nos três cenários ativos, cada Copy (3, 4, 9–12) e VideoDecode (2) marcou 0 / 0 / 0. VideoProcessing não foi exposto. A ausência de instâncias no ocioso não significa GPU zero. Compositor Windows separado (DWM 1896): 3D índice 0 nesse LUID, 0,017 / 0 / 1 no ocioso e 0,006 / 0 / 1 no principal; demais séries de GPU do DWM zeradas, inclusive no segundo adaptador. Sem permissão para validar início ou CPU do DWM; desconsiderar os zeros de CPU dele no CSV original.

**Atrasos:** nos 60 s finais até a última leitura de cada passagem, intervalo acima de 25 ms para fonte/principal ou 50 ms para leve, associado à primeira leitura UTC após a entrega. Fonte: 8, 7 e 8 intervalos, um deles na janela do máximo de 31% em 3D. Principal sozinho: nenhum. Dual: um intervalo de 28,2 ms no principal da primeira passagem (3D 1%, encode 9%, abaixo do máximo); nenhum no leve. A consulta CIM tem latência variável; coincidência temporal não demonstra causa.

`TestPattern` 1280×720 a 60 Hz, isolado via `Grabber::picture` com temporização própria ou integrado ao pipeline principal configurado para 1080p60, 8.000 kbps, hardware confirmado; leve solicitado a 1.500 kbps, entregas locais confirmadas. O gerador compartilha PID com o pipeline nos cenários ativos; não subtrair a fonte isolada como custo fixo. Sem navegador receptor, áudio, sessão real, captura de desktop ou composição da interface. Ocioso = processo de teste em espera. Prévia de fonte indisponível: `KEEP_UI_PREVIEW` gera screenshot de desenvolvimento.

## Tarefa 3 — recuperação local com Media Foundation

**Partículas reproduziu perda de detalhe nas duas cadências.** O SSIM sustentado voltou antes do próximo IDR a 60 fps e depois dele a 30 fps. A referência de 30 fps é mais exigente; o tempo isolado não classifica qualidade entre cadências. Em sombras, 30 fps recuperou antes. Em panorama e controle, o primeiro quadro após a parada já iniciou uma janela válida.

Na raiz, PowerShell, sem outra coleta:

```powershell
$env:CMAKE='C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$env:KEEP_FFMPEG="$env:LOCALAPPDATA/Programs/Stremio/ffmpeg.exe"
$env:KEEP_CLIPS="$env:LOCALAPPDATA/Temp/opencode/keep-clips-17600"
node scripts/keep-video.mjs "$env:TEMP/opencode/mf-task3"
```

Repetir o comando retoma pelos `result.json` completos; usar diretório novo se mudar código, fonte ou máquina. Cada passagem executa em `app/` `cargo test -j 2 --release --lib bench_motion_recovery -- --ignored --nocapture` com ambiente temporário próprio. FFmpeg 4.4.1-Jellyfin, MP4 sintéticos e SHA-256 da seção “Clipes e ensaio de compressão” em `2026-12-11-video-medicoes.md`. NV12 1920×1080, BT.709 limitado assumido, PTS n/fps desde zero. Reamostragem por repetição/descarte, legenda Arial com sombra em sombras, ruído temporal adicional em movimento (semente 17600). Primeiro quadro clonado por 10 s, trecho de 35 s e último quadro clonado por 15 s; controle usa só o primeiro. Quadrado branco e tom de 1 kHz por 100 ms em zero (FLAC separado, sem medir sincronismo).

NVIDIA H.264 Encoder MFT via `Encoder::hardware`, 8.000 kbps configurados. 24 passagens sequenciais de 60 s, três por linha, cadência média a menos de 0,001 fps do alvo. Zero lacunas em 64.800 saídas. PTS retornados conferidos contra a grade (tolerância 101 ns), ordem crescente e contagem completa antes de aceitar SSIM. H.264 bruto sem timestamps: reconstrução da grade na decodificação em ordem, supondo ausência de reordenação. Hash da referência regenerada igual ao da entrada. `frames.csv` registra entrada em µs, PTS de saída em ns, bytes, IDR e latência em µs; `ssim.log` traz SSIM All por quadro, `result.json` inclui médias por segundo e pares índice/bytes dos IDRs. NV12 em fluxo, H.264 apagado após análise.

SSIM médio nos segundos indicados (intervalos de 1 s, base zero). Limiar = mediana dos últimos 5 s da mesma imagem congelada − máx(0,001; 2 × desvio absoluto mediano). Recuperação em ms desde 45 s até início de 500 ms contínuos ≥ limiar. Próximo IDR em **+3.000 ms** em todas as passagens, 15 IDRs por passagem. Resultados iguais nas três repetições exceto tempos de relógio.

| Cena / fps | 9 | 10 | 44 | 45 | 59 | Limiar | Recuperação |
|---|---:|---:|---:|---:|---:|---:|---:|
| Sombras 60 | .99978 | .99969 | .99737 | .99714 | .99963 | .99863 | 2050 |
| Sombras 30 | .99990 | .99950 | .99576 | .99878 | .99980 | .99880 | 300 |
| Panorama 60 | .99994 | .99995 | .99995 | .99997 | .99994 | .99894 | 0 |
| Panorama 30 | .99998 | .99997 | .99998 | .99999 | .99999 | .99899 | 0 |
| Partículas 60 | .98089 | .94091 | .94724 | .96972 | .98301 | .97961 | 767 |
| Partículas 30 | .98608 | .95063 | .95187 | .96643 | .98682 | .98582 | 4167 |
| Controle 60 | .99999 | .99999 | .99999 | .99999 | .99999 | .99900 | 0 |
| Controle 30 | 1 | 1 | 1 | 1 | 1 | .99900 | 0 |

Mbps de payload por PTS (média e máximos móveis); latências em ms da chamada até retorno do pacote correspondente, sem preparo da textura, mediana dos três percentis por posto.

| Cena / fps | Média | 100 ms | 1 s | IDR máx. bytes | p95 | p99 |
|---|---:|---:|---:|---:|---:|---:|
| Sombras 60 | 5.899 | 32.00 | 24.42 | 118382 | 3.401 | 3.647 |
| Sombras 30 | 5.079 | 29.87 | 19.95 | 156037 | 4.330 | 4.910 |
| Panorama 60 | 1.540 | 6.83 | 3.07 | 46154 | 3.266 | 3.655 |
| Panorama 30 | 1.075 | 5.97 | 2.58 | 61598 | 4.356 | 5.072 |
| Partículas 60 | 8.060 | 72.53 | 14.73 | 109008 | 4.426 | 5.149 |
| Partículas 30 | 7.982 | 120.19 | 20.04 | 590548 | 4.365 | 4.861 |
| Controle 60 | .070 | 1.79 | .41 | 9383 | 4.257 | 4.890 |
| Controle 30 | .040 | .81 | .16 | 9824 | 4.292 | 4.800 |

Somente partículas alcançou 8 Mbps ±5%; demais linhas descrevem a resposta do MFT, sem equivalência de taxa efetiva. Picos não medem envio na rede. Sem receptor, avaliação visual cega ou comparação de encoders. A referência é o patamar final do próprio ensaio, não uma codificação estática independente.

SHA-256 NV12 em ordem da tabela:

```text
d080333368f4356b5a7a577c6596737e6de095612b6ca1047abc01c2f494186e
53c217b4f1ee3680a23a9cdbe06e861b8188f22e11b36f186fb2be41bf4eddc4
7e55d64d5056eff20a72ecaf3d370349f32580a6bfc53c391d966d8fbcc1c950
d09e241cc9f1e3178adec174d9aed07c3be05d326b68ce07743a544c7bb2835a
5c75d8e8d813f14412dcee1d1a19dd8d9d386a9fc8807436c751c79ed01aac58
b92528dedf5dd333911cfb0ae0fa3afdced3f047393edab76a3652e246f986ed
9f67c7584a67acd8c876798820fe48416f2ac6e3379004709529ca214a316aa5
1b9aaffcd25ceff31bd7f5780d03b14608546399e2d037e6bce4b8545204e6dc
```

## Tarefa 4 — protótipo externo x64 MSVC

Decisão prévia: somente [nvEncodeAPI.h n13.0.19.0](https://raw.githubusercontent.com/FFmpeg/nv-codec-headers/n13.0.19.0/include/ffnvcodec/nvEncodeAPI.h), SHA256 `4FE4094541EF0F8A13249D97A8692DC5F835A6E9DD42EEADB3E2F7321D54DC7E`. MIT NVIDIA 2010–2024 apenas para o header; preservar aviso integral em cópias. API 13.0, driver Windows ≥570, validar máximo em execução. Sem redistribuição de SDK, DLL, header ou shim; `third-party-licenses.ps1` cobre crates, nenhum novo. Reavaliar avisos e patentes antes de distribuir.

**Decisão: manter MF.** Em partículas, VBV de 500 ms reduziu rajadas frente ao NVENC base em todas as condições, mas a recuperação não melhorou de forma consistente. Não há evidência de preferência humana nem de adequação ao teto TURN. Nenhum teste de rede.

### Reprodução (raiz, PowerShell, ambiente da tarefa 3)

```powershell
$env:CMAKE='C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$env:KEEP_FFMPEG="$env:USERPROFILE/AppData/Local/Programs/Stremio/ffmpeg.exe"
$env:KEEP_CLIPS="$env:TEMP/opencode/keep-clips-17600"
$env:KEEP_SHIM="$env:TEMP\opencode\keep-nv13.dll"
scripts\nvenc-shim.cmd
if ($LASTEXITCODE) { throw 'shim' }
$root="$env:TEMP/opencode/nv-task4"
node scripts/keep-nvenc.mjs $root 8000 mf base g2 g1 b250 b500 vbr aq
foreach ($k in 10000,15000,20000) { node scripts/keep-nvenc.mjs $root $k mf base b500 }
node scripts/nvenc-summary.mjs $root
node scripts/keep-nvenc.mjs "$env:TEMP/opencode/nv4-blind" 10000 blind
# Somente leitura dos MP4 existentes, sem gerar outro par:
node scripts/keep-nvenc.mjs "$env:TEMP/opencode/nv4-blind" check-blind
```

Usar pastas novas para repetir; o coletor retoma por `result.json` (A/B exige pasta `ab` inédita). `ffprobe.exe` ao lado do FFmpeg. O shim só é carregado pelo teste ignorado x64 com `KEEP_NV`, por caminho absoluto local confiável. Driver 621.40, dispositivo 10de:2783, máximo `0xd1`. MF = NVIDIA H.264 Encoder MFT. Direto = D3D11 NV12 síncrono, P4 low latency, GOP 4 s, CBR, VBV automático, AQ off, sem multipass, lookahead ou B. Cada variante muda **só** o campo indicado vs base: g2/g1 alteram GOP e período IDR juntos; b250/b500 usam 2/4 Mbit a 8 Mbps; vbr tem máximo igual ao alvo; aq espacial com força automática. Inicialização aceitou esses parâmetros (logs); não há leitura de volta do VBV automático, força AQ ou decisões internas do firmware/MFT. Equivalência observável não implica presets internos idênticos.

102 passagens sequenciais (34 × 3 × 60 s), 275.400 saídas, zero lacunas. Mesmo método, hashes de partículas e limiar da tarefa 3. `ffprobe`: Constrained Baseline 4.2/4.0 a 60/30, sem B; IDRs observados a cada GOP desde zero (+3/+1/0 s após parada para GOP 4/2/1). PTS do driver conferidos na trava do bitstream antes de usar o instante enviado. No MF vale a ressalva da tarefa 3. A grade reconstruída só vale sem reordenação e com contagem e ordem verificadas. As três repetições coincidiram exceto relógios e latências.

Medianas. Colunas: alvo kbps-modo-fps, nº de resultados distintos sem relógio, Mbps efetivos, SSIM All médio [10,45), SSIM [45,46), recuperação ms, picos móveis Mbps 100 ms/1 s, p95/p99 ms, maior IDR bytes, nível ×10. Latência inclui registro e mapeamento por textura nova no direto. Os logs abaixo incluem descartes para auditoria.

```text
8000-mf-60   1 8.0598 0.94601 0.96972 767 72.53 14.73 4.58 5.11 109008 42
8000-base-60 1 7.9278 0.94661 0.95667 1433 73.19 15.09 4.53 4.96 267813 42
8000-g2-60   1 7.8959 0.94687 0.95637 1750 64.25 13.51 4.53 5.07 275524 42
8000-g1-60   1 7.9019 0.94727 0.95721 367 54.48 14.18 4.48 4.99 257632 42
8000-b250-60 1 5.3081 0.94664 0.96818 717 23.34 8.94 4.50 5.16 160696 42
8000-b500-60 1 7.9706 0.94635 0.96957 767 36.69 10.59 4.45 4.87 318594 42
8000-vbr-60  1 7.9278 0.94661 0.95667 1433 73.19 15.09 4.46 4.77 267813 42
8000-aq-60   1 8.1176 0.94606 0.96579 817 116.43 26.44 5.65 6.04 333152 42
8000-mf-30   1 7.9819 0.95150 0.96643 4167 120.19 20.04 4.26 4.70 590548 40
8000-base-30 1 7.9899 0.95147 0.96394 3933 122.09 20.33 4.51 4.88 593897 40
8000-g2-30   1 7.9116 0.95170 0.96312 1633 92.07 18.60 4.48 4.67 593898 40
8000-g1-30   1 6.7382 0.95185 0.96029 800 70.34 14.54 4.55 4.92 531685 40
8000-b250-30 1 6.3372 0.95164 0.96614 1067 22.15 9.15 4.81 5.45 175369 40
8000-b500-30 1 7.9756 0.95163 0.96637 1467 32.49 10.69 4.46 4.74 347952 40
8000-vbr-30  1 7.4992 0.95157 0.96370 7000 97.74 15.54 4.49 5.10 752309 40
8000-aq-30   1 8.0205 0.95085 0.96543 4133 121.56 20.41 5.77 6.31 795021 40
10000-mf-30   1 9.9650 0.95271 0.96835 8033 135.73 22.86 3.88 4.87 891325 40
10000-base-30 1 9.9751 0.95270 0.96704 8033 138.48 23.59 3.54 3.94 820267 40
10000-b500-30 1 9.9854 0.95281 0.96892 1700 40.89 13.38 6.45 10.50 429011 40
10000-mf-60   1 10.0800 0.94823 0.97011 1033 97.08 19.37 4.20 4.71 169414 42
10000-base-60 1 10.0012 0.94865 0.96018 1533 97.06 19.98 3.60 3.94 218893 42
10000-b500-60 1 10.0061 0.94861 0.97111 667 34.39 14.17 8.20 10.10 315104 42
15000-mf-30   1 14.8178 0.95311 0.97447 1433 152.18 26.25 8.54 9.84 912511 40
15000-base-30 1 14.7156 0.95338 0.97230 1567 117.24 27.30 10.19 11.41 911344 40
15000-b500-30 1 14.8947 0.95337 0.97404 1700 58.26 19.27 9.60 11.14 659603 40
15000-mf-60   1 15.0872 0.95141 0.97519 550 128.99 28.13 5.03 9.10 377678 42
15000-base-60 1 15.0264 0.95140 0.96851 967 128.42 28.30 8.39 10.39 374360 42
15000-b500-60 1 15.0344 0.95137 0.97484 600 58.15 21.38 9.29 10.35 549708 42
20000-mf-30   1 19.8773 0.95398 0.97828 1400 110.31 28.50 7.74 14.16 912172 40
20000-base-30 1 19.8414 0.95423 0.97679 1100 170.18 36.86 7.48 10.05 912592 40
20000-b500-30 1 19.6562 0.95420 0.97820 1367 81.07 24.74 6.95 8.30 782848 40
20000-mf-60   1 20.1744 0.95283 0.97751 450 164.08 35.60 6.92 13.97 435296 42
20000-base-60 1 19.9240 0.95290 0.97368 7483 150.67 33.41 7.18 12.58 892675 42
20000-b500-60 1 20.0040 0.95284 0.97698 11500 102.26 28.51 6.59 8.02 782654 42
```

Filtro conservador para decisão: média de payload entre 95% e 100% do alvo e diferença entre pares ≤5%. Descartar a 8 Mbps b250 nas duas cadências, g1/vbr a 30 (abaixo), MF a 60 e AQ em ambas (acima). A 10/15 Mbps descartar todas a 60 e a 20/60 só base passa, sem par. VBR excedeu o máximo em janelas de 1 s nas duas cadências: não serve como limitador estrito. **Nenhuma** linha passou um teto de 1 s igual ao alvo. As taxas locais não incluem transporte.

A 8/30, b500 reduziu a recuperação de 3.933 para 1.467 ms vs base, a 8/60 de 1.433 para 767 ms. Foi o finalista por reduzir os dois picos nas duas cadências mantendo o alvo. A 10/30, 1.700 vs 8.033 ms no MF, mas p99 de 10,50 vs 4,87 ms; a 15/30, 1.700 vs 1.433 ms; a 20/30, 1.367 vs 1.400 ms. Não interpretar o descarte de 11.500 ms a 20/60 como duração de borrão: b500 já tinha SSIM .98425 no segundo 46, mas seu limiar próprio subiu a .990254. Sem referência estática independente ou controle térmico; ordem fixa, latências variáveis.

**Cego concluído para um par:** `%TEMP%\opencode\nv4-blind\ab` (A e B, partículas 10/30, [40,56), cópia sem recodificação, 480 quadros cada). Duas passagens extras fora das estatísticas. Parecer na tarefa 8; chave fechada.

**Revisão 1 — equivalência do recorte.** Nos MP4 originais, `ffprobe` somou tamanhos dos pacotes `v:0` (sem contêiner) e conferiu PTS contíguos desde zero, 480 × 512 ticks a 1/15360 s e duração da trilha de 16,000 s em ambos. A: 19.740.033 bytes, 9,8700165 Mbps; B: 19.555.190 bytes, 9,777595 Mbps. Diferença relativa à menor taxa **0,9452%**, dentro de 5%. Verificação agora obrigatória antes do sorteio para novos pares. Não revela preferência nem parâmetros internos: taxa medida no trecho não comprova VBV ou AQ efetivos.

O shim recompilado passou por simulação de cinco falhas e smoke sintético na GPU. Se houver saída pendente, retém a textura e exige drenagem ou encerramento da sessão antes de liberá-la. Sem mudança na codificação bem-sucedida; matriz original preservada.

## Tarefa 5 — cópias, restrição individual e TURN (local)

**Revisão 1.** A entrada RTC só contabiliza bytes e taxa após validar a geração. Um quadro leve obsoleto de 8.000 kbps após o atual de 2.000 manteve a janela em 17 bytes e 2.000 kbps. O receptor persiste `sampleFailures` (total de exceções de coleta desde o início da observação), sem texto do erro. Duas falhas periódicas simuladas entre dois pares de amostras produziram duas janelas independentes de 1 s, sem interpolar perdas. Testes focados após ajuste: Rust 2/2 e Node 4/4. Antes do ajuste, o solicitante confirmou 20 testes locais de integração aprovados.

`cargo test --offline -j 2 --lib video_rate` em `app/`; `node --test scripts/keep-receiver.test.mjs` na raiz. Sinalização em memória e ICE sem servidores, pares WebRTC na própria máquina. Mesma amostra estrutural Annex B de 17 bytes, sem decodificação. A cada entrada, inclusive a quarta tardia, todos os receptores receberam o marcador RTP e a escrita contabilizou 17 bytes por cópia. Tetos de política em kbps, com configuração de 32.000:

| Receptores | Teto Main | Motivo |
|---|---:|---|
| 1 / 2 / 3 / 4 principais diretos | 32.000 / 16.000 / 10.666 / 8.000 | orçamento dividido |
| 3 principais diretos + 1 principal TURN simulado | 8.000 | empate entre orçamento e TURN |
| 3 principais diretos + 1 leve a 2.000 | 10.000 | (32.000 − 2.000) / 3 |
| 1 dos 3 principais em TURN + 1 leve | 8.000 | relay no principal |
| só o leve em TURN | 10.000 | relay isolado no leve |

Duas janelas com perda injetada de 30% no quarto receptor levaram apenas ele ao leve no IDR; a perda agregada no principal ficou em zero. O teste substitui a classificação de uma rota selecionada, sem servidor TURN externo. O controlador convergiu nos quatro casos de orçamento/relay testados sem congestionamento em 120 atualizações simuladas. **O teto não mede vazão.** O valor de 8 Mbps sozinho não identifica a causa.

`KEEP_VIDEO_DIAGNOSTICS=1`: arrays na ordem Main/Light. Bytes na saída do encoder antes da fila, entrada RTC e escritas bem-sucedidas por geração efêmera são pontos distintos; não incluem overhead, retransmissões ou confirmação de entrega. Taxas em janelas de sessão, inclusive janelas parciais de entrada/troca. `None` indica rota ou relatório ausente. Fila: livres, capacidade e indicador de saturação da janela.

Receptor controlado: `observeReceiver(pc, video, () => perfil)` com `Main`/`Light`, uma trilha por aba. Chamar `stop()` antes de recarregar; `pagehide` também salva os últimos 3.601 pontos como intervalos em `sessionStorage['keep-receiver']`. Deltas ausentes ou regressivos ficam nulos. Pausas visíveis >100 ms entre callbacks não equivalem a congelamentos reportados. Testes JS com estatísticas sintéticas; sem navegador real, RTT, validação de SPS/nível, prova visual, medição de custo adicional ou rodada externa autorizada.

## Tarefa 6 — áudio local (12/12/2026)

`KEEP_VIDEO_DIAGNOSTICS=1`: lotes com intervalo máximo entre buffers WASAPI da mesma fonte (máximo entre fontes), intervalo e atraso de início do mixer, faltas após preparação, cortes, duração/erros de Opus, ofertas à fila e falhas por cheia/fechada, espera e duração/erros de escrita. `max_gap` mede intervalo; `max_duration` mede duração ou atraso. Contenção pode perder observações; consultar `observacoes_perdidas`. Sem PCM. Escrita concluída não confirma entrega.

| Ensaio isolado | Primeiro desvio e efeito |
|---|---|
| Consumidor real da FIFO, escritor substituído, pausa solicitada de 100 ms | Escrita 102,04 ms; espera máxima 77,91 ms. Cinco blocos pendentes em 25, sem saturação. Após o bloco inicial, o destino saudável simulado não avançou durante a pausa; terminou com os mesmos sete índices em ordem do controle. Uma falha separada no retorno da última escrita foi contada. |
| CPU simulada: omitir seis ciclos do mixer, fonte regular | Intervalo 140 ms contra 20 ms no controle; um corte no buffer real. |
| GPU simulada: omitir seis eventos só no relógio de vídeo | Vídeo 140 ms; mixer 20 ms e zero cortes por construção. Não testa contenção de hardware. |
| Jitter simulado em `getStats` | Média de residência de áudio 10 → 30 ms por delta de atraso/emissões. Por intervalo: 1 perda, 2 descartes, 960 amostras ocultadas, 1 evento, 4 inseridas e 5 removidas, todos sintéticos. |

Os modelos de carga não reproduzem recuperação em rajada nem medem reprodução. A espera compartilhada é um mecanismo possível, sem prova de ocorrência na live. Sem rede, navegador ou telefone reais. Causa móvel inconclusiva; comparações 2,4/5 GHz, saída local/Bluetooth, interação/repouso, horários e pulsos A/V dependem de rodada autorizada.

### Revisão 1 — continuidade e ordem de detecção

- Mesmo sem diagnóstico, erros de Opus e de escrita geram avisos por contagem, sem mensagem bruta. A mídia incrementa contadores atômicos. O controlador solicita emissão fora da mídia, no máximo uma tarefa de aviso periódica em curso, e drena o saldo ao encerrar.
- Cada estágio informa `first_deviation` por janela, relativo à origem monotônica comum da sonda de áudio, distinta do `mono_ms` do lote de vídeo. Critérios de triagem: intervalo >30 ms, duração/atraso >20 ms ou falha, falta ou corte. É a hora da observação, inclusive para operações que só reportam ao concluir. Não demonstra causalidade. No relógio sintético: mixer 60 ms (mesmo após intervalo maior), Opus 205 ms, fila 206 ms.
- Observação perdida invalida o intervalo daquele estágio; `uncertain=true` e `missed` indicam que pode haver desvio anterior não observado. O intervalo WASAPI vem diretamente da fonte, que atualiza o relógio antes de tentar registrar. No teste, perder a marca de 200 ms entre as de 180 e 220 ms não produziu lacuna artificial; a marca de 240 ms voltou a medir 20 ms.
- `audioIntervals` contém os deltas de áudio mesmo sem vídeo ou ao mudar perfil/trilha de vídeo. `intervals[].audio` continua disponível para janelas coincidentes. Identidade da trilha de áudio, reconexão, falha de coleta e visibilidade delimitam a continuidade. No teste, quatro intervalos de áudio e dois de vídeo válidos, sem persistir IDs.

## Tarefa 7 — compatibilidade H.264 local (12/12/2026)

**Priorizar tarefa 9.** O receptor local webrtc-rs recebeu RTP nos três pontos, mas só o leve coube na capacidade anunciada. Nenhuma confirmação de decodificação em Chromium ou Firefox. Sem evidência de ganho ponta a ponta.

`cargo test -j 2 --lib receiver_caps -- --include-ignored --nocapture` em `app/`: TestPattern, NVIDIA H.264 Encoder MFT, IDRs reais reapresentados em memória. O segundo receptor entrou após recepção do primeiro. Oferta e resposta: H264/90000, modo 1, `42e01f`, assimetria bilateral, limites 3.1 (3.600 MB/quadro e 108.000 MB/s). PT observado em cada marcador RTP do tardio:

| Entrada/troca | PT | SPS | MB/quadro | MB/s | Compatível |
|---|---:|---|---:|---:|---|
| Principal 1080p60 | 102 | `42c02a` | 8.160 | 489.600 | não |
| → leve 540p30 | 102 | `42c01f` | 2.040 | 61.200 | sim |
| → principal 1080p60 | 102 | `42c02a` | 8.160 | 489.600 | não |

RFC 6184 §8, tabela 5: `42c0` e `42e0` sinalizam Constrained Baseline. Assimetria permite níveis direcionais distintos, sem elevar automaticamente a recepção a 4.2. `max-fs` e `max-mbps` ampliam limites individuais, não o nível do SPS. Cálculo progressivo com largura e altura arredondadas para cima em blocos de 16. Diagnóstico opcional de teste, sem bloqueio de envio nem edição de SDP.

### Revisão 1 — formato ativo por IDR

O ensaio repetido confirmou a tabela: 1920×1080p60 → 960×540p30 → 1920×1080p60, sem divergência do cenário solicitado. Agora cada amostra traz as dimensões do encoder e o FPS ativo (no principal, após o limite do pipeline). É configuração, não cadência medida. O teste de cenário verifica 1080p60 à parte; o diagnóstico não deduz formato nem compatibilidade do perfil. Na regressão com o mesmo SPS 3.1, 1280×720p30 passou; 1282×720p30, 1280×722p30 e 1280×720p31 excederam limites. O PT é confirmado só após receber RTP.

## Tarefa 8 — decisão antes da implementação (12/12/2026)

**Manter MF e priorizar a negociação do principal.** No único A/B cego, o usuário relatou “vi os videos e quase não percebi diferença”. Sem preferência, sem notas separadas por fase e sem abrir a chave. O recorte alinhado difere 0,9452% em taxa. Não demonstra equivalência perceptual nem satisfaz duas vitórias em três passagens de movimento.

**Evidência externa histórica:** na [live anterior](2026-12-11-video-medicoes.md), o Chromium decodificou 1080p60 por 1.071 s a 59,93 fps e 9,91 Mbps, sem perdas ou congelamentos reportados. Isso não identifica os limites negociados hoje. Picos de GPU e encode em momentos diferentes e relato móvel sem telemetria não estabelecem causa comum. As tarefas 1–7 são locais, inclusive o protótipo externo ao aplicativo. Sem nova live, TURN real ou comparação com `/share`.

### Dispersão e custo

Mediana [mínimo–máximo] de três passagens por condição; valor único nas séries repetidas indica extremos iguais na precisão publicada. Não juntar rodadas. Nas tarefas 3 e 4, cada valor de SSIM, recuperação, taxa, picos e tamanho de IDR das tabelas acima também é mínimo e máximo. A repetibilidade da entrada sintética não mede a variação entre máquinas. Nas tarefas 5–7 não há trios comparáveis: cenários, janelas e trocas não são réplicas.

- **Sonda desligada → ligada:** inicialmente 59,9830 [59,9666–60,0000] → 59,8829 [59,6497–59,9999] fps; p95 entre entregas 17,848 [17,609–18,317] → 17,720 [17,208–18,012] ms. Após revisão: 59,9999 → 59,9995 [59,9995–59,9996] fps; p95 17,622 [17,442–17,703] → 17,572 [17,568–17,633] ms. Mesmo número de quadros na revisão, ganho de p95 dentro do ruído. Manter opcional; repetir ligada/desligada com logger real, áudio, dois perfis e cópias antes de afirmar neutralidade. Desligar e repetir o controle se houver regressão.
- **Médias por processo (%)**, dos `summary.txt` da tarefa 2: fonte 3D 0,883 [0,750–0,900], CPU 1,105 [1,098–1,224]; ocioso CPU 0, GPU indisponível. Principal → dual: 3D 1 → 1, VideoEncode 8,433 [8,350–8,483] → 9,783 [9,767–9,917], CPU 1,077 [1,072–1,179] → 1,320 [1,198–1,339]. Atrasos na janela final: fonte 8 [7–8], principal 0 → 0 [0–1], leve 0.

Latência local de codificação em ms, dos `result.json` (T3: várias cenas; T4: partículas, pares MF/b500 que passam o filtro de taxa). P95 e p99 são calculados por passagem.

| Tarefa / Mbps / fps / condição | p95 | p99 |
|---|---|---|
| 3 / 8 / 60 / sombras | 3,401 [3,254–3,483] | 3,647 [3,457–3,689] |
| 3 / 8 / 30 / sombras | 4,330 [4,327–4,432] | 4,910 [4,860–5,098] |
| 3 / 8 / 60 / panorama | 3,266 [3,232–3,692] | 3,655 [3,491–3,970] |
| 3 / 8 / 30 / panorama | 4,356 [4,317–4,418] | 5,072 [5,015–5,241] |
| 3 / 8 / 60 / partículas | 4,426 [3,967–4,570] | 5,149 [5,122–5,537] |
| 3 / 8 / 30 / partículas | 4,365 [4,283–4,403] | 4,861 [4,531–4,890] |
| 3 / 8 / 60 / controle | 4,257 [4,246–4,321] | 4,890 [4,796–5,021] |
| 3 / 8 / 30 / controle | 4,292 [4,272–4,325] | 4,800 [4,651–4,830] |
| 4 / 8 / 30 / MF | 4,259 [4,093–4,481] | 4,703 [4,426–5,017] |
| 4 / 8 / 30 / b500 | 4,464 [4,414–4,503] | 4,736 [4,659–4,896] |
| 4 / 10 / 30 / MF | 3,883 [3,299–4,228] | 4,865 [3,892–4,896] |
| 4 / 10 / 30 / b500 | 6,448 [5,866–9,676] | 10,499 [9,783–18,566] |
| 4 / 15 / 30 / MF | 8,537 [8,281–9,380] | 9,838 [9,664–11,707] |
| 4 / 15 / 30 / b500 | 9,595 [9,323–10,426] | 11,141 [10,370–11,542] |
| 4 / 20 / 30 / MF | 7,736 [7,485–8,269] | 14,163 [9,421–17,563] |
| 4 / 20 / 30 / b500 | 6,946 [6,760–7,188] | 8,298 [8,172–8,580] |

### Decisões independentes e reversão

Conforme o [desenho aprovado](../specs/2026-12-11-keep-diagnostico-nvenc-design.md), ganho dentro da amplitude do controle, sem alinhamento ou com diferença de taxa >5% é inconclusivo. Aplicado também o filtro mais estrito da tarefa 4: nenhum par MF/b500 elegível a 60 fps. Não converter redução de rajada local em garantia de teto na rede.

| Hipótese / tarefa | Cenário, controle → candidato e efeito | Custo, risco e decisão | Teste de reversão |
|---|---|---|---|
| Compatibilidade / 9 | Tardio 3.1: principal 4.2 → leve 3.1 → principal, incompatível/sim/incompatível. Duas capturas: ida 55,48 e 57,41 ms, volta 17,25 e 517,09 ms; um IDR antigo rejeitado na segunda. | **Avançar com proteção pré-envio.** Esperar negociação e IDR custa tempo; PT observado depois do RTP chega tarde. Exigir os critérios abaixo. | Se falhar, suspender envio afetado, desfazer a mudança isolada em bancada e repetir entrada/troca; nunca reabilitar envio incompatível. |
| Roteamento / 9 | Quatro diretos: 8 Mbps mesmo sem TURN. Três principais + leve a 2: relay no principal → só no leve eleva teto de 8 para 10 Mbps. | **Manter reservas; preferência TURN condicional.** Custo de outro encoder e menor resolução individual. Simulação prova aritmética, não ganho de vazão. | Retirar preferência, conservar bloqueio e teto; repetir matriz T5 e relay durante promoção, sem excesso nem regressão dos diretos. |
| Compressão / 10 | MF → b500 a 10/30: SSIM em movimento 0,95271 → 0,95281, recuperação 8.033 → 1.700 ms, pico de 1 s 22,86 → 13,38 Mbps. A 15/30 piora de 1.433 para 1.700 ms. | **Não integrar nem distribuir experimento inativo.** P99 a 10/30 acima de todo o controle; ordem fixa impede atribuir todo o custo ao backend. Referência final interna, outras cenas sem comparação direta. | Excluir shim do pacote; confirmar MF sem DLL do protótipo, com e sem NVIDIA, troca de fonte, taxa e reativação do leve. |
| GPU / 11 | Principal → dual: +1,350 ponto percentual na mediana de encode; Copy observado em 0%, sem contagem de cópias por quadro. | **Não otimizar.** Nenhuma redundância demonstrada; amostragem de 1 s pode perder picos. Reuso prematuro arrisca corromper texturas. | Se reaberto, restaurar conversão com posse original e repetir matriz e consumidor atrasado; exigir menos cópias e custo fora do ruído sem novos atrasos. |
| Áudio / 12 | Escritor substituto normal → bloqueado: 102,04 ms de escrita, 77,91 ms de espera, cinco blocos pendentes; destino simulado parou até liberação. | **Avançar só na reprodução com dois escritores reais.** Fila por receptor custa memória e pode atrasar áudio. Bloqueio induzido explica o marcador local, não o Firefox móvel. | Retirar isolamento ou FEC separadamente; repetir controle, pausa e descarte, comparar continuidade RTP, A/V e atraso saudável. |
| Interface / 13 | Teto isolado → alvo e payload por perfil, espectadores, TURN e vídeo estimado: 3×10 + 1×2 = 32 Mbps. | **Avançar só com métricas validadas.** Escrita aceita não mede upload no fio. Custo de atualização em sessão completa desconhecido. Sem benefício demonstrado para orçamento ajustável. | Restaurar resumo anterior; conferir preferências antigas, janela estreita, escala alta, mixer e ausência de mudança nos limites. |

**Condições para promover:**

- **9:** confirmar PT vinculado, direção, perfil, modo, nível, `max-fs`, `max-mbps`, formato e SPS/PPS ativos antes do primeiro pacote e a cada mudança de rota, geração, formato ou IDR. Invalidar fila obsoleta, reservar todas as cópias dentro de 32 Mbps e tratar rota desconhecida conservadoramente (TURN ≤8 Mbps). Só trocar após confirmação do encoder e IDR completo. Exigir zero pacotes incompatíveis ou acima do teto de relay, PTS crescentes nos saudáveis e sem renovar bloqueios de 650 ms. Preferir leve por hardware para TURN acima do teto apenas se pronto, compatível e com benefício confirmado. Senão limitar principal compatível, renegociar ou sinalizar incompatibilidade; reduzir taxa não corrige nível. Se todos caírem no leve, **bloquear aceite** até negociar e demonstrar decodificação real de 1080p60. Não alterar apenas o SDP.
- **10:** reabrir somente com vitória cega em ≥2/3, corroborada por SSIM do trecho ou recuperação fora do ruído com referência estática independente, sem regressão nas outras cenas, FPS, p95/p99, pausas, A/V, recursos ou compatibilidade. Exigir também liberação após falha e retorno único a MF com PTS crescente e IDR compatível.
- **12:** confirmar primeiro desvio na escrita compartilhada. Se anterior, corrigir a origem. Só promover isolamento se fila limitada (inicialmente 5×20 ms) preservar ganhos, encerrar na desconexão e entregar tudo ao saudável; após um descarte, salto RTP de 1.920 a 48 kHz. Exigir menos engasgos sem piora de atraso ou A/V. FEC só negociada e medida a 0/2/5% de perda; sem aumentar buffer global. Validar telefone, Wi-Fi e saída separadamente.
- **13:** conferir contadores em sessão real, janelas parciais, trocas e indisponibilidade distinta de zero. Rotular “vídeo estimado” sem áudio ou overhead. Manter 32.000/8.000 kbps.

Antes de mudanças permanentes, comunicar escolhas e lacunas ao usuário. Para produção, exigir regressões com falhas, fmt/Clippy/test/release, revisão e validação em hardware com e sem NVIDIA. Cada rodada externa requer autorização própria: controle, candidato e `/share` nas mesmas cenas, registrando codec e taxa; live de 30 min com 3–4 espectadores, Chromium e Firefox móvel, entrada tardia, restrição e recuperação. Aceite ponta a ponta em aberto.

### 9 — Candidato local de proteção pré-envio (aceite bloqueado)

**Rodada 1.** Prflx remoto não anunciado agora fica incerto, com teto de 8 Mbps sem registrar TURN confirmado. Após 15 relatórios saudáveis e carência simulada, o feedback solicita 4×8 em vez de ficar preso em 3×10 + 1×2. O leve continua até IDR confirmado a 8; reservas observadas 32 → 32 → 26 → 32 Mbps. T5 revalidada em loopback com rota injetada (1–4 diretos, quarto tardio, relay e leve; tetos 8/8/10/8). SPS NVIDIA 1080p e 540p aceitos; 52 prefixos truncados e dimensões divergentes rejeitados. A conferência inclui crop, VUI/HRD e término RBSP, não decodificação completa.

**Retorno.** A captura sem ICE revelou PTS principal datado 10,94 ms antes do preparo da imagem. Um IDR 9,58 ms anterior ao último leve foi rejeitado; novo pedido sujeito a 500 ms. Carimbar só depois da conversão ainda deixou uma inversão de 8,4 µs. Com leitura após forçar IDR e antes de codificar, ida/volta 61,22/17,80 e 61,59/17,28 ms sem rejeições. Nenhuma pausa ou tolerância para PTS antigo. Não reproduzido o extremo de 2,685 s nesta rodada; não há garantia de latência sob carga. Consulta ICE local isolada (1.000): mediana 4,8 µs e p99 9,3 µs. Suíte 684 aprovados/17 ignorados, RTC + bitrate + hardware 61/61, JS 6/6, fmt e Clippy verdes. **Aceite segue bloqueado**: 4.2 configurado no receptor de teste não prova suporte em navegador. Sem mudança de SDP ou validação externa.

#### Histórico da primeira implementação

Revisão: corrigida dependência da ordem das reservas na entrada do quarto espectador após timeout (3×10 → 4×8 Mbps). RTC + bitrate com hardware 53/53, suíte 682 aprovados e 17 ignorados, fmt e Clippy verdes. Na repetição final, captura para loopback 59,11/531,64 ms. Em rodada intermediária, controle com quatro IDRs antigos levou 2,685 s para voltar, entregando 43 quadros durante a espera. Investigar essa variabilidade antes de promover.

Antes da proteção, os dois ensaios negativos receberam um marcador RTP cada (SPS 4.2 em receptor 3.1; principal a 12 Mbps com rota classificada como relay). A verificação passou para o vínculo da track, resposta, formato ativo e referências SPS/PPS/IDR antes da fila. O escritor consulta ICE de novo antes da amostra. Rota ausente ou geração divergente aplica 8 Mbps; cada cópia reserva a taxa do encoder dentro de 32 Mbps. Não há preferência automática por leve para TURN: sem ganho de vazão medido, limitar o principal compatível.

Loopback sem STUN, com TestPattern NVIDIA MFT e dois receptores WebRTC. Oferta `42e01f`, respostas geradas `42e02a` e `42e01f`, modo 1, assimetria bilateral, PT 102. O primeiro recebeu 1080p60 → 540p30 → 1080p60 com timestamps crescentes; o tardio só recebeu o leve. SPS `42c02a` / `42c01f`. Na captura para reapresentação, trocas em 60,83 e 519,30 ms (um IDR anterior ao PTS rejeitado); controle separado 57,31 e 17,76 ms. São tempos locais, não latência de rede. Matriz de limites: quatro diretos 8 Mbps; quatro com relay 8; três principais e um leve a 2 Mbps, 10 no principal direto ou 8 com relay no principal.

Não comprova decodificação, suporte real de navegador a 4.2, TURN em rede, custo de consulta ICE por amostra, tráfego no fio ou comportamento de retransmissões. Se todos responderem 3.1 e o principal emitir 4.2, só há leve compatível; sem ele o vídeo fica bloqueado. Exigir validação externa autorizada e ensaio sem NVIDIA antes de promover.

### 10 - NVENC direto não aprovado

A decisão 8 permanece: sem vitória cega em ≥2/3 e sem par elegível a 60 fps, manter Media Foundation (MF). A bancada permanece no repositório. Em `app/src/video/mod.rs:3–4,15–16`, `bench` exige `test` e `nvenc` exige também x86_64. O carregamento via `KEEP_SHIM` e `nvEncodeAPI64.dll` está em `nvenc.rs:93–98`. A árvore Cargo normal/build travada não trouxe NVENC/CUDA; a adição direta de `async-trait` já constava no lock como transitiva e atende `rtc.rs:180`.

O principal chama `Encoder::hardware` e admite software (`pipeline.rs:649–662`). A fachada enumera MFTs de hardware pelo LUID da GPU (`encoder.rs:112–116,530–541`). O leve retorna `None` com software forçado e abre somente hardware (`pipeline_light.rs:69–71,228,361`). `build.rs` não compila o shim; `scripts/nvenc-shim.cmd` o gera separadamente. O fluxo de release copia apenas `keep.exe` como `keep-portable.exe` e publica o executável e metadados assinados, sem DLL experimental.

`cargo build --release --locked` passou. `keep.d` lista `video/encoder.rs`, sem `video/bench.rs` ou `video/nvenc.*`. Busca ASCII e UTF-16LE em `keep.exe` sem `KEEP_NV`, `KEEP_SHIM`, `keep-nv13.dll` ou `nvEncodeAPI64.dll`.

Inaplicáveis: seleção NVENC, `nvenc_fallback_once`, injeções de falha, recuperação de PTS/IDR e ensaio dual do candidato. Sem repetir matriz ou transmitir. A inspeção não comprova troca de fonte, taxa e reativação do leve em máquinas com e sem NVIDIA.

### 11 — Manter a conversão e a posse atuais

Mantida a decisão 8. A tarefa 2 não identificou operação redundante: Copy a 0% em amostras de 1 s não conta cópias por quadro nem exclui picos. O aumento de encode no dual não identifica o custo de conversão.

Em `app/src/video/`, o principal alterna saídas e mantém `latest` para codificar mesmo sem nova captura (`convert.rs:128–133`, `pipeline.rs:803–847`). O leve usa essa saída sob demanda para gerar NV12 próprio a 960×540 e envia a textura à thread que conserva a última imagem (`pipeline_light.rs:29,146–187,199–208,308–346`). O MFT pode retê-la após `encode` (`convert.rs:135–143`); liberar `pending` ao receber não autoriza sobrescrita.

Nos dois caminhos, `CopyResource` no conversor depende de falha da visão de entrada antes do blit (`convert.rs:160–178,212`). O encoder de hardware recebe a superfície DXGI (`encoder.rs:290–295`); a leitura para CPU usa staging (`encoder.rs:480–491`). A cópia em `desktop_composite.rs:211` pertence ao teste (`:153`).

Reabrir se um rastreio por quadro e perfil demonstrar conversão ou cópia dispensável. Antes de alterar, contar cópias no controle e testar `owned_texture_survives_next_frame` com consumidor atrasado. Reutilizar só após liberação explícita. Repetir teste e matriz; exigir menos cópias, redução de custo fora do ruído, sem atraso adicional ou textura obsoleta. Conferir proporção, cores, minimização, troca de fonte e imagem parada.

### 12 — Isolamento de áudio confirmado em loopback (12/12/2026)

`slow_audio_peer_isolated`: dois receptores WebRTC, pacotes sintéticos identificáveis e barreira no escritor RTP Opus do primeiro, após seis entregas. Com ofertas a cada 20 ms, o primeiro desvio induzido foi a escrita pendente. Em cerca de 100 ms, quatro blocos se acumularam na fila comum. Antes de liberar, o saudável recebeu 6/11; depois da mudança, 11/11 e fila comum vazia. Seu maior intervalo caiu de 119,79 para 20,81 ms (uma pausa >30 ms → zero). No bloco 10, oferta até leitura RTP: 20,93 → 0,70 ms; diferença absoluta para chegada do marcador de vídeo correspondente: 20,20 → 0,011 ms. No controle anterior à barreira, bloco 5: 0,93 → 1,01 ms e 0,014 → 0,012 ms. Medidas pontuais de transporte, sem evidência de piora relevante no controle; não medem sincronismo de reprodução.

Trilha, escritor e fila de cinco blocos por receptor. Descartar vencidos antes da packetização e não drenar em rajada após bloqueio. RTP recebido a 48 kHz: saudável +960; lento +4.800 após quatro descartes, +1.920 após um e +960 no seguinte. Verificadas saturação, interrupção durante escrita, retomada e nova conexão. Mixer e ganhos comuns; sem aumento do buffer global.

`useinbandfec=1` em oferta e resposta. Tom estéreo 440 Hz, Opus 128 kbps, 100 blocos e perdas isoladas de 0/2/5%: zero perdas com LBRR disponível no bloco seguinte; decodificação com FEC idêntica à ocultação convencional nos blocos perdidos. Esperar o próximo bloco custa um intervalo nominal de 20 ms sem ganho neste sinal. Sem ajuste de FEC ou reprodução. Candidato local; telefone, Wi-Fi, captura, saída e causa da queixa móvel continuam em aberto.

**Rodada 1 — reconexão imediata e idade acumulada.** Ao manter a escrita 15 em cancelamento e reconectar duas vezes, a diferença RTP de 14 a 23 era 1.920 em vez de 8.640. Agora a sequência tem um único dono por trilha e o timestamp deriva da posição no mixer. Mesmo SSRC, +8.640, sem consumir a fila intermediária; o outro receptor recebeu 22 e 23 antes da liberação. O bloco 25, antes entregue com mais de 20 ms acumulados, foi descartado só no lento (12 ms simulados na entrada + 11,15 ms locais). O orçamento de 20 ms agora é único até o início da escrita.

Saudável 11/11, intervalo máximo 20,91 ms. Diferença absoluta entre chegadas de áudio e marcador de vídeo: 0,006 ms no controle e 0,098 ms com barreira. O teste exige menos de 20 ms em ambos e aumento de no máximo 10 ms. São limites de regressão no transporte local, não de reprodução.

## Tarefa 13 — qualidade durante a transmissão (12/12/2026)

**Decisão 8 mantida:** orçamento de 32.000 kbps e teto TURN de 8.000 kbps, sem preferência nova. A linha fechada mostra formato, fps e taxa medida do principal. Ao expandir, há taxa codificada e alvo atual por perfil, cópias por perfil, TURN confirmado e rotas desconhecidas. Contam os espectadores conectados no perfil atual, não promoções reservadas. A estimativa soma as taxas medidas multiplicadas pelas cópias (3 × 10 + 1 × 2 = 32 Mbps), sem áudio nem overhead. É payload H.264 antes da fila; descartes e retransmissões podem afastar a estimativa do tráfego real.

**RED → GREEN:** `profile_summary` falhou sem medidor e cálculo; novos testes exigiram contadores independentes da sonda e invalidação entre leituras. Cinco testes verdes. Primeiro tick, intervalo fora de 900–1.500 ms, mudança de geração, formato principal, atividade ou composição do perfil invalidam a amostra afetada. “—” não é zero. Com `KEEP_VIDEO_DIAGNOSTICS=0`, 125.000 bytes em 1 s no sink local deram 1.000 kbps e duas cópias deram 2.000 kbps. No WebRTC local, troca no mesmo RTP confirmou 1 principal e 1 leve diretos; promoção com TURN simulado manteve só o leve contado como TURN.

**Interface:** renderização isolada da seção real em 300 pontos a 100% e 200%, selo GPU e detalhes legíveis, sem corte. A 268 pontos o controle de ajuda existente excedeu a borda; não alteramos as larguras. Sem abrir o aplicativo normal ou transmitir para uma sala. `cargo fmt --check`, Clippy com avisos como erros, `git diff --check`, UI (344), bitrate (23) e suíte (690 passaram, 17 ignorados). Não medimos custo em live nem TURN externo.

### Rodada 1 — validade entre janelas e custo local

Na leitura de 100 ms, o mesmo percurso que conta conexões compara cada receptor de vídeo com a amostra ordenada de 1 s por geração, perfil efetivo e classificação da rota em cache (direta, TURN ou desconhecida). Não consulta ICE nem aloca no caminho rápido. Se houver diferença, inclusive com os mesmos totais, o HUD descarta os perfis e o medidor perde a referência temporal. O próximo fechamento descarta os bytes da janela parcial; só uma nova janela completa pode fornecer a taxa. A comparação também ocorre no fechamento de 1 s. O teste WebRTC local observou dois conectados antes e depois da mudança de perfil e da injeção de TURN. Trocas desfeitas sem serem observadas entre leituras e mudanças de par ICE sem mudança na classificação não são detectadas.

**Microbenchmark sintético** — Ryzen 5 7600, Windows, rustc 1.100.1. Em `app/`, `KEEP_VIDEO_DIAGNOSTICS=0`, `cargo test --release -j 2 --lib profile_metrics_cost -- --ignored --nocapture --test-threads=1`. Um aquecimento por condição e 12 pares com ordem alternada. Mediana [mínimo, máximo] em ns; delta pareado = coleta − controle.

| Unidade | Controle | Coleta | Delta |
|---|---:|---:|---:|
| Quadro no sink | 35,77 [35,66; 39,09] | 36,12 [35,98; 46,38] | 0,39 [−1,68; 10,16] |
| Ciclo de audiência, 4 receptores | 23,32 [23,05; 28,39] | 223,84 [222,63; 251,11] | 200,16 [198,77; 228,06] |
| Ciclo de audiência, 32 receptores | 138,24 [132,31; 160,13] | 1.702,36 [1.675,55; 1.795,63] | 1.566,18 [1.518,86; 1.657,56] |

Por condição e par: 5.000 blocos de 60 + 30 quadros reutilizados de 16.000 bytes no sink e fila locais, sem contadores versus incremento e leitura dos dois contadores por bloco. Separadamente, 20.000 ciclos: contagens sintéticas versus as mesmas contagens com coleta, ordenação, cálculo de taxas e dez verificações rápidas por ciclo. A diferença por quadro ficou dentro da variação, sem demonstrar custo zero. Tempos médios por unidade em uma thread, sem disputa de cache, trava real dos peers, ICE, rede, captura, encoder ou desenho; não inferir carga em live.

**RED → GREEN:** faltavam comparação, estado da audiência e argumento de validade rápida (E0425/E0609/E0061). Sete testes `profile_summary` e `relay_during_promotion` passaram. Suíte: 692 passaram, 18 ignorados (microbenchmark executado à parte), zero falha. Formatação, Clippy e diff sem erros.

## Tarefa 14 — validação local, 12/12/2026

**Não promover.** Manter MF. A proteção impede enviar principal 4.2 a quem anuncia apenas 3.1, mas pode deixar todos no leve ou sem vídeo se o leve faltar. O isolamento de áudio beneficiou o receptor saudável em loopback (T12); a estimativa por perfil (T13) não mede upload. Permanecem a variabilidade de retorno (T9), a possibilidade de descarte no áudio lento e o limite visual a 268 pontos. Não atribuir perda a aparelho não identificado. Nenhuma retirada adicional nesta rodada; ficaram de fora NVENC direto, reuso de textura, mudança de FEC, preferência TURN e orçamento ajustável.

Árvore local sobre `ee77bd90e63334f62576ca41bd60777aea194f16`. SHA-256 por `Get-FileHash`:

| Artefato | SHA-256 |
|---|---|
| `%TEMP%\opencode\keep-video-candidate-fdf78101-93d3-4ddc-90f8-2b69272f5fa1.exe` (controle, antes e depois) | `6903EC0099CC72DFFDB0DB7E64B3266B98C387A3BB0C053A6A3865DB11EC38DE` |
| `app\target\release\keep.exe` e cópia exclusiva `%TEMP%\opencode\keep-task14-705d30b0-eaf4-40e6-b7cb-3b367812bd35.exe` | `7DC6F894022E0749D75BB5C989EE9D4280323C013825C30179FE3D90D1ED6EB1` |

Fmt, Clippy, release e diff passaram (avisos LF→CRLF). Rust 692 aprovados, 18 ignorados, dos quais 14 passaram separadamente. Node 8/8 e recortes 1/1. NVIDIA H.264 Encoder MFT, fonte sintética: ida/volta 69,16/16,10 ms e 64,81/17,74 ms na captura para loopback, sem rejeições. SPS `42c02a` (1920×1080p60) e `42c01f` (960×540p30); só o segundo compatível com 3.1. Recepção RTP com capacidades de teste não comprova decodificação. Diagnóstico ligado, uma passagem local: 3.600 entregas, 59,9997 fps, zero descartes, p95 18,442 ms, acima da faixa da revisão da T1; sem controle pareado para atribuir regressão.

### Matriz externa pendente

Cada célula traz **Chromium / Firefox móvel**, por perfil solicitado. `NA` = 0/3 passagens autorizadas e realizadas; faltam codec/fmtp, resolução, FPS e taxa reais, rota, tempos de apresentação, pausas, perdas, descartes, IDRs, latência, A/V, recursos e avaliação visual. Perfis equivalentes em `/share` não verificados. Sem substituir lacunas por dados históricos.

| Cena | Perfil | Controle | Candidato | `/share` |
|---|---|---|---|---|
| F24 sombras | Principal | NA / NA | NA / NA | NA / NA |
| F24 sombras | Leve | NA / NA | NA / NA | NA / NA |
| P30 panorama | Principal | NA / NA | NA / NA | NA / NA |
| P30 panorama | Leve | NA / NA | NA / NA | NA / NA |
| X60 partículas | Principal | NA / NA | NA / NA | NA / NA |
| X60 partículas | Leve | NA / NA | NA / NA | NA / NA |
| S60 fixa | Principal | NA / NA | NA / NA | NA / NA |
| S60 fixa | Leve | NA / NA | NA / NA | NA / NA |
| S60 sem sobreposição | Principal | NA / NA | NA / NA | NA / NA |
| S60 sem sobreposição | Leve | NA / NA | NA / NA | NA / NA |

Seguir o [protocolo anterior](2026-12-11-video-medicoes.md), inclusive troca em 20/40 s, relógios sincronizados e exportação antes de recargas. Usar `/share` apenas como referência perceptual se formatos, quadros ou taxas (±5%) não forem comparáveis. Live também sem autorização, 0/6 blocos de 5 min: três estáveis, quarto no Firefox móvel, degradação individual, recuperação, restrição agregada e restauração. Faltam retorno dos perfis, liga/desliga do leve, áudio móvel, TURN real, teste sem NVIDIA e revisão independente de licenças, fallback e arquivos novos.

### Rodada 1 da revisão cumulativa — 12/12/2026

**Sem promoção.** A matriz acima continua sem observações externas. O arquivo de build `app\target\release\keep.exe` agora corresponde à cópia exclusiva `%TEMP%\opencode\keep-task14-r1-181c164d-6032-4593-a5e0-d45a4f8cb013.exe`, SHA-256 `EF2877CC910F822063C7D64A0818767000DEC5ABDCB2DF5A724220C26BCB6C39`. Controle e cópia da rodada inicial reconferidos com os hashes da tabela.

| Achado | Evidência local e limites |
|---|---|
| I5 | A coleta entrava em pasta existente e o `finally` removia o fluxo mesmo após erro. A sentinela agora sobrevive: criação exclusiva, `EEXIST` antes do FFmpeg. Só remover o fluxo novo após publicar o resultado. Retomada de seis resultados MF 8.000 pelo script NVENC; pasta incompleta exige outro destino ou arquivamento manual. |
| I2 | O segundo pacote Opus ainda tinha marcador. Em loopback, agora só o primeiro do escritor e a retomada após reconexão o têm. Mesma sequência contínua nos blocos enviados, com salto de timestamp de 1.920 após um descarte, sem marcador. Escrita cancelada consome um número; retorno no mesmo SSRC com +8.640. Sem DTX ou avaliação de reprodução. |
| I1/I3/C1 | O teste contava duas cópias antes do primeiro IDR. Agora o vínculo é revalidado com resposta e codec em qualquer ordem. Em dois conectados, rejeitar um PT deixou uma cópia saudável, teto 32.000, sem reserva, demanda de leve ou novo pedido de IDR pelo rejeitado. Rebind exige IDR. Os dois ticks usam a mesma condição de cópia ativa; conexão não basta. A rota alterada mantém reserva de promoção, mas perde a cópia até nova autorização. Sem segundo encoder e com principal incompatível, zero cópias e aviso de indisponibilidade. Um IDR leve tardio reativava a cópia; passou a ser rejeitado até a retomada. Falta de hardware injetada, sem fallback de software para o leve. |
| I4 | Antes, cinco intervalos misturavam formatos; agora três válidos. `codecId` seleciona o MIME e campos permitidos de fmtp, sem persistir IDs. Dimensões e FPS decodificados separados de FPS e p50/p95/p99 de apresentação por janela visível. Exemplo sintético: 30 fps decodificados, 18,75 apresentados, intervalos 20/20/120 ms, uma pausa. Saltos de `presentedFrames` invalidam percentis e FPS; ausências ficam nulas. `expectedDisplayTime` é previsão, não prova de exibição. |

Fmt, Clippy, release e diff passaram (35 avisos de fim de linha no diff). Rust 694 aprovados, 18 ignorados, cinco destes reexecutados individualmente e aprovados; Node 11/11. Layout a 300 pontos em ambas as escalas coberto pelo teste de resumo; não reavaliada a janela completa. Duas expectativas antigas foram corrigidas para não contar o leve invalidado por rota ou indisponibilidade. Cópia ativa indica admissão local, não entrega; custo das novas verificações por vínculo em live desconhecido.

NVIDIA H.264 Encoder MFT, padrão sintético: ida/volta 72,62/16,32 ms e 73,33/15,32 ms na captura para loopback, sem rejeições. ICE local p99 11,6 µs. Principal `42c02a` continua incompatível com 3.1; leve `42c01f` compatível. **1080p60 bloqueado** até negociação e decodificação reais. Pendentes nova revisão independente, navegadores reais, matriz, live autorizada e máquina sem NVIDIA.

### Rodada 2 da revisão cumulativa — 12/12/2026

**Sem promoção.** `app\target\release\keep.exe` e `%TEMP%\opencode\keep-task14-r2-0d0fb559-2294-4a2b-bc9c-65134d69e8d5.exe`: SHA-256 `08C15F8391D4B94DC0A6792C72153B03108F4B3D8B33E0982E9E76C37BD22A80`. Controle e cópias inicial e R1 preservados, hashes reconferidos.

**I4.** A coleta omitia `max-recv-level=42`. O filtro agora registra valores numéricos de nível H.264, sem exportar campos livres ou IDs. Casos 42 e 52 aceitos; 23, 43, 255, zero, negativos, decimais, zeros à esquerda e conteúdo privado rejeitados. Trata-se de observação do fmtp selecionado, sem modificar negociação nem inferir suporte.

**C1.** Antes, a falha do worker mantinha a geração 1 e a sessão deixava de enxergar a demanda ao suspender o leve. Agora a suspensão revoga a geração, zera taxa e pedido de IDR e informa suspensão sem prometer principal incompatível. A demanda de recuperação é distinta da cópia ativa e da reserva. Após falha persistente local ou quatro segundos observados sem progresso, há até **duas reativações por episódio**, com espera de 5 s e depois 10 s, apenas com demanda válida e worker de hardware disponível. Cada reativação libera a próxima decisão de orçamento e demanda no ciclo de 1 s. Permanecem as três falhas internas com pausa de 500 ms entre tentativas do encoder. O limite reinicia após 30 s de progresso contínuo observado ou 30 s sem demanda. Saída interrompe a espera. Sem fallback de software no leve.

| Ensaio | Evidência |
|---|---|
| Falha persistente, relógio simulado | Demanda com worker desde s=31: liberações em 36 e 47, nenhuma outra até 180. Um quadro isolado não reiniciou o limite. Sem worker ou com software forçado, nenhuma reativação. |
| WebRTC local, capacidades 4.2 e 3.1 de teste, falha simulada | Durante a espera, seis marcadores principais com timestamps crescentes para o saudável e seis pacotes de áudio para cada receptor. Sem pedido de IDR durante a espera. Teto principal 32.000 → 30.000 kbps ao reservar 2.000 para o leve. IDR antigo e delta novo não readmitiram o 3.1; IDR novo compatível sim. Saída durante nova espera cancelou a tentativa. |
| Imagem parada, dois encoders de hardware | Suspensão injetada após a primeira saída real, espera simulada e taxa reaplicada no teste. O MFT reabriu e entregou IDR da geração 2 sem nova captura. Não foi falha física do driver. |

Rust 699 aprovados, 18 ignorados, cinco destes aprovados em série; Node 12/12. Fmt, Clippy, release e diff passaram (35 avisos LF→CRLF). NVIDIA MFT: ida/volta 72,56/15,69 e 68,30/15,75 ms, zero rejeições. ICE local p99 15,1 µs. Apenas o SPS leve coube em 3.1. **Aceite de 1080p60 bloqueado**; a matriz acima continua ausente. Sem validação de navegador, falha real de driver, sessão completa, máquina sem NVIDIA ou revisão independente desta rodada.

### Rodada 3 — geração do SPS leve, 12/12/2026

**Reproduzido e corrigido localmente, sem promoção.** A entrada RTC e o escritor já descartavam quadros obsoletos, mas a decisão de demanda ainda consultava o SPS anterior até chegar outro quadro. Agora o feedback descarta o formato obsoleto antes de decidir a demanda e invalida qualquer reserva ativa desse fluxo. O desligamento por ociosidade identifica a geração que criou: só nesse caso a rejeição anterior impede a reabertura automática pelo mesmo receptor. Novo SPS válido, novo vínculo ou outra geração permitem reavaliar.

`light_sps_does_not_block_the_next_generation` em WebRTC local com Annex B estrutural: leve 4.2 rejeitado pelo receptor 3.1 em G. Antes da correção, G+1 sem quadro continuava bloqueada. Depois, a demanda voltou e o teto passou de 32.000 para 30.000 + 2.000 kbps. Nem IDR de G nem delta de G+1 entraram na fila; o primeiro marcador recebido foi do IDR compatível de G+1. A primeira correção reabria por ociosidade; com a distinção de causa, 65 consultas consecutivas ficaram sem demanda ou pedido de IDR após nova rejeição e desligamento. Outra geração readmitiu o leve por IDR. O principal saudável avançou 9.000 ticks RTP em 100 ms de mídia. Consultas simuladas, não 65 s de live. Mantido o limite de duas reativações da R2.

Rust 700 aprovados, 18 ignorados, cinco destes aprovados em série; Node 12/12. Fmt, Clippy, diff e release passaram (35 avisos LF→CRLF). NVIDIA MFT: reabertura com imagem parada e IDR 1 → 2; trocas 74,67/16,24 e 85,15/16,81 ms, zero rejeições. A negociação e a matriz externa permanecem como antes; RTP local não comprova decodificação de 1080p60.

`app\target\release\keep.exe` e cópia exclusiva `%TEMP%\opencode\keep-task14-r3-3ea269d9-5640-41ef-a4da-3406f54d12a8.exe`: SHA-256 `A77ADD234B23E000AEA6E0B1674D98EABD20D14E6A83796D7D1BF4D8C2A13F0C`. Controle, inicial, R1 e R2 reconferidos nos hashes anteriores.
