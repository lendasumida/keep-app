# Keep — investigar qualidade e adotar NVENC direto sob condição

## Objetivo e limites

Preservar a fluidez do principal em 1080p60 e reduzir blocos durante movimento prolongado, tempo de recuperação da nitidez e engasgos de áudio. Base: [medições de tet9jlli46](../plans/2026-12-11-video-medicoes.md). No Chromium não houve perdas nem congelamentos; os relatos de áudio móvel não têm telemetria direta. Os picos de GPU e de NVENC ocorreram em momentos distintos. Não presumir uma causa comum.

Worktree `ajustes-interface`, sem commit. Preservar captura compartilhada, ajustes manuais, cadência constante em repouso, áudio com ganhos independentes e dois perfis (leve por hardware sob demanda até 540p30). Sem terceiro encoder, alteração do servidor, novo codec ou dependência obrigatória de NVIDIA. Manter o orçamento padrão de 32 Mbps e teto TURN de 8 Mbps.

## Abordagens

A: ajustar apenas Media Foundation (MF) é mais simples e portátil, mas limita os controles acessíveis. B, escolhida pelo usuário: comparar um backend NVENC direto com o MF atual, mantendo MF nas demais máquinas e como recuperação. MF já usa hardware NVIDIA na RTX 4070 SUPER; comparar controle e resultados, não supor aceleração adicional. A investigação pode concluir que MF continua preferível.

## Investigação primeiro

1. Preservar binário e configuração de referência. Instrumentar por opção de diagnóstico, em janelas de 1 s com relógio comum e IDs efêmeros por receptor. Sem gravar conteúdo pessoal, SDP bruto ou endereços. Medir o custo da instrumentação ligada/desligada.
2. GPU: medir CPU e motores 3D, cópia, vídeo e encode/decode por processo e adaptador. Comparar fonte sozinha, Keep ocioso, prévia se disponível, um e dois perfis, com receptor em outra máquina quando possível. Marcar contadores indisponíveis. Separar custo do gerador, navegador e compositor.
3. Vídeo: usar sequência determinística com legenda, sombras, movimento contínuo e repouso final. Três repetições de 60 s, mesma entrada NV12 e taxa efetiva dentro de ±5%. Primeiro 1080p60 e 30 a 8 Mbps, depois 10, 15 e 20 para finalistas locais. Comparar quadros decodificados alinhados, SSIM por trecho, avaliação visual sem identificar o encoder, tempo até recuperar detalhe, tamanho e posição dos IDRs, picos em 100 ms e 1 s, latência p95/p99 e descartes. Medir recuperação com a mesma imagem final e referência estática; não confundir quadro perdido com detalhe menor.
4. Protótipo local, desligado por padrão: testar carregamento dinâmico da API do driver NVIDIA, versão, dispositivo D3D11, licenças de bindings e suporte a reconfiguração. Comparar primeiro configurações equivalentes, depois uma variável por vez: GOP 4/2/1 s, VBV, CBR versus VBR limitado e quantização adaptativa quando suportada. Sem B-frames ou lookahead que aumentem o atraso nesta rodada.
5. Rede: 1–4 receptores, direto, TURN e misto, entrada tardia e conexão restrita. Separar alteração do teto por cópias, efeito do relay e complexidade da cena. Registrar perfil, taxa pedida/aceita/efetiva, rajadas, perdas, RTT, filas, mudanças e motivo. Validar SPS e limites efetivos da resposta incluindo nível, max-fs e max-mbps. Não inferir decodificação de um teste RTP.
6. Áudio: acompanhar pontualidade de captura, mixer, Opus, fila, escrita e recepção; usar deltas de jitter, descartes, compensação e atraso do buffer. Testar bloqueio de um receptor, variação de rede e carga local separadamente. No Firefox móvel comparar Wi-Fi e saída de som uma variável por vez. Usar estatísticas do próprio receptor quando acessíveis com autorização; caso contrário marcar diagnóstico móvel inconclusivo.
7. Registrar antes/depois, dispersão, custo e decisão por hipótese. Separar protótipos descartáveis de mudanças permanentes. Revisar o diagnóstico antes de implementar em produção.

## Implementação condicionada aos resultados

- Promover NVENC apenas se houver melhora visual repetível acima do ruído na mesma taxa, sem regressão de fluidez, latência, sincronismo, uso de recursos ou compatibilidade. Conservar caminho MF sem DLL NVIDIA. Verificar inicialização, dois perfis, troca de fonte, ajuste de bitrate, IDR e encerramento. Em falha, liberar sessão e voltar a MF com relógio crescente e IDR completo compatível. Não fazer tentativas em ciclo. Se MF não puder abrir o leve, preservar recuperação existente sem software no leve.
- Otimizar cópias ou conversões apenas onde o custo for medido. Preservar enquadramento e posse das texturas.
- Rede: se confirmado, priorizar o leve para quem exige TURN quando o principal ultrapassar o teto; validar compatibilidade e capacidade antes da troca. Com dois perfis não há garantia de qualidade independente para todos. Não exceder limites na transição; se necessário limitar o principal ou renegociar antes de enviar. Testar cliente restrito a 3.1 já na entrada: não enviar 4.2 incompatível. Se nenhum perfil couber, sinalizar incompatibilidade ao invés de simular suporte. Não mudar apenas o SDP.
- Se o áudio revelar bloqueio compartilhado, isolar filas por receptor com atraso limitado e preservar linha do tempo após descarte. Testar FEC Opus e buffer apenas quando negociados e mensuráveis; não adicionar atraso global para mascarar falhas.
- Interface após validar métricas: distinguir taxa efetiva e alvo, espectadores por perfil, uso de TURN e upload total medido ou estimado explicitamente. Só expor orçamento configurável se demonstrar benefício; preservar padrão, validar entrada e manter teto TURN.

## Aceite

Os testes locais podem ser planejados sem transmissão externa. Agendar com o usuário e obter autorização antes de cada rodada externa com controle, candidato ou `/share`. A autorização da live encerrada não se estende às próximas.

Proposta para o caso de nenhum receptor negociar 1080p60: concluir o diagnóstico documentando a limitação, mas manter o aceite do principal em aberto. Investigar negociação compatível antes da promoção; uma sessão inteiramente no leve não valida o objetivo de 1080p60.

Testes de regressão com falhas injetadas, Rust fmt/Clippy/test/release, hardware NVIDIA e caminho sem NVIDIA, revisões por subagentes e reversão individual dos experimentos. Comparar controle, candidato e `/share` com as mesmas cenas, distinguindo codecs e taxas. Live autorizada de 30 minutos com 3–4 espectadores, Chromium e Firefox móvel, entrada tardia, degradação e recuperação. Registrar limitações, inclusive ausência de aparelhos. Sem promover opção não validada. O executor define instrumentação, faixas experimentais seguras e integração interna.
