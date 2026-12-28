# Como conferir o vídeo H.264 na VPS

## Reprodução local

No Windows, execute os comandos na pasta `app`. Os testes usam duas pontas
WebRTC locais e dispensam uma sala pública.

```powershell
cargo test --locked --lib whip -- --test-threads=1
```

O teste de IDR lento bloqueia o último fragmento por 250 ms. Confira se o
quadro chega inteiro, se as nove imagens seguintes mantêm a sequência RTP
e se a renovação espera um segundo a partir do fim do envio, mesmo com a
tela parada. Os testes de RTCP verificam a recuperação por perda nova de
vídeo, inclusive quando o áudio e o vídeo aparecem no mesmo relatório.

Para medir os tempos reais, use uma compilação otimizada e execute os
testes em série, fora de uma transmissão. Os dois últimos usam o encoder
H.264 de hardware.

```powershell
cargo test --locked --release --lib whip_keeps_the_pace -- --ignored --nocapture
cargo test --locked --release --lib whip_motion_after_still -- --ignored --nocapture
cargo test --locked --release --lib whip_hardware_round_trip -- --ignored --nocapture
```

- Em `whip_keeps_the_pace_at_every_heavy_rate`, espere, em cada taxa, 360 quadros (180 a 30 fps) em cerca de seis segundos,
  sem recusas nem lacunas na sequência RTP. Essa medição inclui a espera
  do Windows entre os lotes de pacotes.
- Em `whip_motion_after_still`, confira o maior tempo de envio ao sair
  de uma tela parada, inclusive depois de reduzir a taxa para 3 Mbps.
- Em `whip_hardware_round_trip`, o pedido de quadro completo (PLI) no
  quadro 35 deve antecipar o próximo IDR. O teste reconstrói 300 quadros.

## Quando a captura ou o encoder para de responder

O vídeo principal usa a mesma proteção na transmissão direta e na VPS.
Estes testes usam o encoder do Windows com imagem sintética e dispensam
uma sala. Execute em série, fora de uma transmissão.

```powershell
cargo test --locked --lib -- --ignored --test-threads=1 --nocapture a_blocked_video_loop the_picture_comes_back_when_the_encoder encoders_that_stay_silent a_silent_capture_failure a_silent_failure_after_each a_reopened_stage_still
```

Um encoder que recebe quadros e devolve respostas vazias ainda pode ser
reaberto. Se uma chamada bloquear o laço de vídeo por cerca de 20 segundos,
a sessão encerra a transmissão e pede para reiniciar o Keep. Uma janela
minimizada pode ficar sem imagens novas enquanto o laço continua rodando.

O teste `a_blocked_video_loop` bloqueia a saída e adianta o relógio da
sessão. Ao liberar a saída, confira que nenhum outro quadro chega.
O encerramento espera a thread de vídeo por até um segundo. Se o driver
continuar preso, os recursos dele podem ficar ocupados até o processo sair.
Mesmo ao clicar em Parar antes dos 20 segundos, o Keep deve avisar se a
captura ainda não tiver sido liberada. Depois de uma suspensão prolongada
do computador, o vídeo recebe um novo prazo para responder.

## Conferência em uma live

Alterne abas e deixe a tela parada. Depois, mantenha movimento contínuo
para medir a fluidez. Anote os horários e a taxa efetiva configurada no
Keep. Compare as linhas `VPS kbps=` de `%APPDATA%\Keep\keep.log` com
as estatísticas de vídeo do espectador no mesmo intervalo.

- `envio_max_ms` mede o maior tempo gasto pelo escritor RTP em um quadro.
  A espera anterior na fila e o tempo até a reprodução ficam fora da medida.
- `descartes` conta descartes locais. Separe o período de conexão dos
  intervalos com a publicação já estabelecida.
- `pli_recebidos` e `fir_recebidos` contam pedidos recebidos do servidor.
  `pedidos_por_perda_rr` conta pedidos gerados pelo próprio Keep ao detectar
  aumento da perda informada pelo servidor.

No espectador, confira as diferenças entre leituras de `packetsLost`,
`framesDropped` e `freezeCount`. Meça também o intervalo entre quadros
decodificados. Uma pausa curta pode passar sem incrementar `freezeCount`.
Para localizar a pausa, compare os tempos de captura, chegada e
decodificação do mesmo quadro. Só o máximo de uma janela de envio não
permite identificar em que etapa ocorreu o atraso.
