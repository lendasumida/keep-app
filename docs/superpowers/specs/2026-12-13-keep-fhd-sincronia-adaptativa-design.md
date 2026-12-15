# Keep — sincronia adaptativa de baixa latência na bancada Full HD

## Objetivo e recorte

O usuário escolheu sincronização adaptativa, priorizando a menor latência. Nesta etapa a adaptação é **por sessão, no aquecimento**. A bancada já produz H.264 1920×1080p60 por DataChannel/WebCodecs e Opus estéreo 48 kHz por RTP. No experimento de reprodução silenciada com `52823DB5`, o vídeo e a continuidade passaram; 176/180 pares, p95 absoluto 163,79 ms, áudio cerca de 163 ms depois da imagem no início e no fim. Quatro referências de áudio faltaram. A diferença entre as pontas (0,92 ms) não mede toda a oscilação. É um relógio estimado de saída contra desenho no canvas, não latência física.

## Abordagens

- Atraso fixo de 163 ms é simples, mas cobra o mesmo de toda sessão e pode piorar uma conexão já alinhada.
- Só minimizar a espera do áudio não trata o desvio restante e pode comprometer Opus.
- **Escolhida:** medir os componentes disponíveis, tentar reduzir a espera de áudio sob condições saudáveis e compensar no vídeo apenas o residual necessário. Pulsos são instrumentos exclusivos de bancada. O produto precisará de referência independente dos tons sintéticos.

## Proposta técnica

1. Levar o `play()` silenciado do experimento ao receptor de teste. Usar a mesma trilha na sonda antes do ganho zero. Encerrar e liberar recursos em falha, troca de trilha, recusa, ocultação ou fim. Separar nos agregados: espera média no buffer de áudio por diferença de contadores WebRTC, latências de contexto/saída quando disponíveis, tempo até o desenho, avanço/ocultação de amostras, pulsos sem identificação, inválidos por etapa (piloto, símbolo ou CRC), sem relógio, duplicados ou ausentes. Não somar relógios sobrepostos, inferir motivo sem evidência, adivinhar ID ou mascarar ausências. Manter o teste de 511 IDs após Opus real.
2. Nos 30 s após primeiro desenho, observar o padrão inicial até ~10 s. Só pedir `jitterBufferTarget=0` se a propriedade existir, houver atraso de áudio significativo, progresso sem perda/ocultação e espera média observável. É uma sugestão ao navegador. Comparar com um segundo trecho até ~21 s. Aceitar a sugestão só se ainda saudável e houver melhora mensurável; caso contrário restaurar o padrão e usar uma leitura estável após restauração. Campo ausente ou falha da API não é zero. Registrar o que foi tentado e o que foi observado.
3. Usar apenas pares únicos de ID válido e PTS exatamente desenhado, no mesmo relógio monotônico e geração. Mediana assinada áudio menos vídeo, no mínimo cinco pares recentes e estáveis por trecho, sem lacunas de captura ou saltos de ciclo. Se não houver confiança, deixar vídeo sem compensação e informar por quê. Não atrasar áudio. Com áudio atrasado, buscar residual de ~30 ms, tolerar até 50 ms antes de intervir, espera de vídeo de no máximo 150 ms. Fixar o ajuste antes de 30 s. Não realimentar a partir dos pulsos de avaliação nem subtrair a correção das métricas.
4. Reter por prazo curto apenas quadros H.264 completos, já remontados, **antes** de decodificar. Sem segurar superfícies do decoder. Fila por receptor limitada por bytes, tempo e quantidade. Preservar PTS, cadência, limite de quatro entradas no decoder, ACK somente após desenho, proteção do emissor de 250 ms e expiração ICE. Limpar fila e timers em interrupção, lacuna ou salto a IDR, sem enviar deltas órfãos. Recusar a sessão em estouro. Incluir a espera na latência medida. Sem relógio ou com rede degradada, não forçar o alvo.

## Aceite e limites

Simulações determinísticas devem cobrir sinais ausentes, duplicados, fora de ordem, atraso invertido, instabilidade, perda, API opcional, descarte seguro, tempo de fila e encerramento. O aceite real segue o [desenho de 1080p60](2026-12-12-keep-recuperacao-1080p60-design.md): três janelas consecutivas ≥60 s, 1920×1080, ≥57 FPS decodificados e reportar apresentação separada, sem pausa ≥250 ms, áudio contínuo. Referências completas, p95 absoluto ≤100 ms (ideal ≤50 ms), máximo ≤200 ms e variação entre pontas ≤50 ms. Sem referências completas, A/V inconclusivo. Comparar com a rodada anterior e distinguir o que permanece sem explicação.

Somente bancada local, `ajustes-interface` sem commits. Preservar `47BDCFA5`, `52823DB5`, T84 e as evidências. Não alterar produto, `/share`, site, servidor, `bitrate-upload`, prioridades, orçamentos (32.000 kbps na sala, 8.000 por cópia incerta ou TURN), codecs ou limite de dois encoders. Cada sessão real precisa de autorização específica. Não registrar mídia, endereços, portas, identificadores, tokens ou SDP. Ao implementador cabem nomes, organização e limites experimentais mais conservadores; não relaxar o aceite.
