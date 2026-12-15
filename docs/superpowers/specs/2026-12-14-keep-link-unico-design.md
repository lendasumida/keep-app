# Keep — dois perfis em um link

## Decisão e experiência

O espectador entra pela página normal de sala. A transmissão começa com a negociação WebRTC existente. O player acompanha a qualidade de cada espectador e permite economizar dados. O anfitrião continua escolhendo a fonte, o mixer e a qualidade no app Windows. Não há um segundo convite, cadastro, instalação ou transmissão paralela. O redesenho dos botões fica para outra rodada.

Consideramos convites separados, que simplificam a seleção mas exigem escolher papéis manualmente; e um link com negociação entre app e navegador, escolhido por manter a entrada existente. Um segundo serviço de mídia não é necessário: o Keep já oferece uma conexão WebRTC por pessoa. A preferência do usuário foi prosseguir direto com o plano e a implementação local do link único após experimentar a prévia.

**Decisão adicional do anfitrião:** retirar “Imagem → Original / Esticada (16:9)” da seção Qualidade do app e usar automaticamente o modo esticado em toda transmissão iniciada por ele. Usar a regra existente para imagens horizontais mais estreitas que 16:9, como 4:3, 5:4 e 16:10. Preservar a proporção das demais fontes e a opção “Original” de resolução. O valor legado de `stretch` não deve interferir nem invalidar outras preferências; não exigir edição manual da configuração.

## Fluxo proposto

- Manter Media Foundation H.264, captura de janela/monitor, mixer e Opus. A mesma imagem alimenta o principal e, sob demanda, o leve. Na substituição do principal, reservar capacidade antes de criar o substituto; uma falha deve deixar a fonte anterior utilizável. Não confirmar uma troca de formato com um IDR que não possa iniciar a reprodução.
- Preservar a prioridade RTP e a negociação H.264. Quando o navegador não puder receber o principal por RTP, iniciar com o leve se compatível. Em 1920 × 1080 a 60 fps, com leve estabelecido, permitir o envio do principal pelos canais de dados da mesma conexão apenas após prova de rota direta, capacidade do navegador e saldo da sala. Nunca reinterpretar a resposta RTP como permissão para enviar um formato incompatível.
- A preferência e a capacidade chegam pelo canal de controle, sem alteração no servidor. Desafios sucessivos correlacionam a resposta com o par ICE atual. Verificar os dois lados; rota TURN, incerta, obsoleta ou alterada impede o transporte de dados. A informação do receptor não substitui a verificação local do anfitrião.
- Reutilizar o protocolo v1, a validação Annex B, a remontagem limitada, WebCodecs e a confirmação após desenho. Só mudar a imagem exibida ao apresentar um quadro completo. Manter o vídeo RTP e seu áudio ligados; ao perder capacidade, rota, saldo, visibilidade ou progresso, retirar os dados e recuperar RTP com IDR. A seleção automática pode tentar novamente após estabilização. A opção de economia age apenas naquele espectador.
- O player mantém os controles do site, zoom, giro, volume e tela cheia. Só acrescentar a indicação funcional de qualidade/seleção; sem os controles de simulação da prévia. Mostrar estado observado, sem prometer FPS medidos. Quando não houver suporte ao canal, manter a experiência convencional.

## Contrato entre repositórios

Controle ordenado confiável `keep-fhd-control-v1` e vídeo não ordenado sem retransmissão `keep-fhd-video-v1`. Além das mensagens v1 da bancada, o controle da sessão comum usa estes objetos JSON, sem dados de rede ou de identidade:

```json
{"type":"route_check","round":1}
{"type":"route_status","round":1,"direct":true,"preference":"auto","full":true}
```

`round` é inteiro positivo representável exatamente em JS, monotônico por conexão. `preference` vale `auto` ou `light`. `full` indica elegibilidade para tentar WebCodecs, não a autorização final. Checar em intervalos de 500 ms; validade estrita de 1.500 ms desde o envio do desafio respondido. Validar geração, par, rodada e tipos. O navegador só declara direto se observar o transporte ativo e candidatos diretos conhecidos; prflx não confirmado não é prova. O app deve também checar o par selecionado por fragmento. Sem prova ou com economia ativa, nunca começar/manter dados Full HD. Não transmitir um manifesto de capacidades fora da conexão.

Na oferta `hello` confirmar o `codec` exato derivado do SPS por `VideoDecoder.isConfigSupported`, versão 1, `annex-b`, mensagem máxima de 16 KiB, quadro máximo de 2 MiB e cabeçalho de 26 bytes. `ready` ecoa os campos negociados. `presented` confirma época, sequência e PTS em microssegundos de um quadro realmente desenhado. `reject`, `need_idr` e `stop` mantêm os significados da bancada. Um encerramento, troca de época ou reentrada invalida trabalho assíncrono anterior.

## Limites e evidência

Até dois encoders, 50.000 kbps de vídeo por sala e 8.000 kbps por cópia em TURN/rota incerta. H.264 exclusivo, Opus pelo caminho do mixer, sem alterar T84, bandeja ou atalhos. Preservar o orçamento inclusive durante escrita em voo e drenagem. O modo de teste conserva isolamento de convites, servidores, injeções e provas sintéticas. Não importar a calibração por pulsos artificiais para o áudio real.

Aprovação local exige testes de regressão no Rust, testes do receptor, verificações de tipos, builds e revisão cruzada do contrato. A prévia visual e o resultado sintético da rodada 15 não validam captura, latência, sincronismo do mixer ou recuperação em rede real desta versão. Uma futura validação remota depende de autorização específica. Antes de recomendar adoção, manter as três janelas ≥60 s, principal ≥57 fps, leve ≥28,5 fps, pausas <250 ms, lacunas de áudio <100 ms, todos os pares A/V (mínimo de 180), p95 ≤100 ms, máximo ≤200 ms e variação ≤50 ms. Separar diagnóstico parcial, apresentação comprovada e veredito.

## Adendo autorizado — publicação do player e 50 Mbps

O site público tinha o receptor convencional, impedindo a segunda via para navegadores com RTP incompatível. Publicar o player integrado no site normal pelo fluxo oficial. Verificar os arquivos públicos sem entrar em salas. A autorização de publicação abrange a versão web; entregar o executável Windows localmente.

**Abordagem:** elevar a capacidade agregada de vídeo de 32 para 50 Mbps nos dois emissores, mantendo os limites individuais existentes. O controle de sala será feito depois: agora o teto segue fixo. Elevar a qualidade individual não aumentaria o número de vagas. O limite se refere à soma das reservas de vídeo, não inclui áudio, cabeçalhos ou reenvios. Os cenários anteriores de 32 Mbps continuam válidos como provas sob restrição menor.

**VPS:** o teto de **15 Mbps** do PR #41 é obrigatório, tanto na abertura quanto durante a transmissão. Ele se aplica apenas à publicação única na VPS. A preferência de bitrate do P2P deve ser preservada quando a publicação termina ou é cancelada.
