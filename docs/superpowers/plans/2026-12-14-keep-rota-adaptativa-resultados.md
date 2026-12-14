# Keep · Qualidade automática por espectador

**Trabalho pausado em 14/12/2026.** O PR #23 está aberto, a última correção do player é local e o teste combinado ainda falha na retomada. Veja [pendências e medições do último teste](#ponto-de-parada-para-o-planejamento).

## Por que todos podiam ficar em 540p

O Edge negociou H.264 nível 3.1 no vídeo nativo. Esse modo comporta o perfil leve de 960 × 540 a 30 fps. Para entregar 1920 × 1080 a 60 fps, o Keep usa canais de dados da mesma conexão WebRTC, decodificação por WebCodecs e desenho em canvas. O áudio continua em Opus por RTP.

Antes de oferecer o vídeo principal, as duas pontas precisam confirmar a rota direta. A confirmação falhava quando uma ponta via um nome mDNS e a outra via o IP, quando a verificação de conectividade chegava antes do anúncio ou quando o navegador descobria o endereço traduzido antes da resposta STUN e deixava de anunciá-lo. Uma conexão rápida podia ficar no vídeo leve sem que o transmissor tentasse oferecer o Full HD.

## Como a conexão é confirmada

- O app usa o endereço contido no registro mDNS e reconcilia anúncios tardios da mesma conexão. O destino real dos pacotes ICE permanece intacto. Para equiparar interfaces locais distintas, exige duas verificações autenticadas na mesma máquina.
- O transmissor ignora candidatos identificados como pertencentes a outra tentativa ICE. A checagem inclui os que chegaram antes da resposta, os embutidos na descrição SDP e os recebidos depois. Clientes antigos que omitem o identificador continuam compatíveis.
- O app envia uma confirmação SHA-256 vinculada à sessão, à rodada e ao candidato anunciado pelo próprio espectador. Para um candidato `prflx`, o player compara essa confirmação com as descrições da conexão e confere novamente a rota ativa. Nenhum IP em texto simples foi acrescentado à mensagem de controle.
- Nas ofertas com canais de dados e candidatos recebidos separadamente, o player espera o mapeamento UDP, o fim da coleta ou o limite de 800 ms. Trocar de oferta cancela essa espera. Uma oferta com candidatos embutidos ou uma conexão sem STUN dispensa a espera.
- Na retomada após atraso ou falta de progresso, o player exige quatro quadros prontos em até 120 ms antes de trocar a imagem. Só confirma quadros efetivamente desenhados. Economia de dados continua individual.

O Full HD exige evidência adicional à porta e à classificação `prflx`. Os desafios continuam a cada 500 ms com validade de 1,5 s. Permaneceram os limites de vídeo de 50 Mbps por sala P2P, 15 Mbps no modo VPS e 8 Mbps por cópia RTP em TURN ou rota incerta. O Full HD ainda depende do formato da fonte, da capacidade do navegador, da rota e da banda disponível.

## Revisão de desempenho

- **Recuperação individual.** Se o temporizador do player expira antes da mensagem de parada do transmissor, a próxima tentativa também precisa dos quatro quadros. Em exibições a 60 Hz, o player pode adiantar o próximo quadro em até 0,5 ms quando ficaria sem desenhar naquele ciclo. Os quadros seguintes mantêm o espaçamento definido pelo transmissor.
- **Estabilidade da rota.** Se o mesmo par já confirmado volta temporariamente ao estado de verificação, o player repete a leitura no máximo duas vezes, a intervalos de 100 ms, dentro do prazo inicial de 400 ms e da validade da confirmação. Só uma leitura bem-sucedida autoriza a renovação. A segunda leitura extra cobre o caso observado com 100 ms de latência adicional, em que o mesmo par continuava em verificação após a primeira repetição. Uma troca de par ou um relay invalida a confirmação.
- **Novas ofertas.** O transmissor envia a oferta antes dos candidatos daquela tentativa. Descarta callbacks de tentativas anteriores. A biblioteca ICE impede que uma inclusão pendente volte a inserir um par da geração anterior durante o reinício.
- **Tentativas em rede limitada.** Os intervalos avançam de 5 para 10, 20 e 30 segundos. A sequência só reinicia após 30 segundos de progresso do vídeo principal. Antes de insistir numa tentativa sem confirmação de exibição, o app leva em conta a fila de envio, o tempo de ida e volta e o volume reservado para os dados em trânsito.
- **Retorno ao vídeo leve.** Quando há espaço na sala, o app pode retomar o RTP enquanto termina de escoar o que já havia enviado por dados. A reserva anterior continua na conta. O teste de quatro espectadores cobre o limite de 50 Mbps. Se não couberem os dois fluxos, a retomada continua sujeita ao orçamento.
- **Partida em redes com latência.** O primeiro envio pode levar mais tempo que o restante. Até a primeira confirmação de exibição, o app espera antes de iniciar outra unidade de vídeo se houver pelo menos 128 KiB pendentes e a primeira chave já foi enviada. O limite temporário vale apenas na primeira tentativa. Depois, a janela volta a 256 KiB. A rota, o teto da sala e o prazo de atraso de 250 ms continuam em vigor.
- **Relógio do player.** Se um quadro independente válido chegaria a esperar mais de quatro períodos de tela a 60 Hz e até 200 ms, o player corrige a referência de tempo mantendo um quadro de folga. O teste com chegadas alternadas em ±2 ms perdeu 29 dos 61 quadros quando o ajuste removia toda a folga. Com a margem, exibiu os 61. O prazo de 200 ms segue contado a partir da chegada.

## Como conferir em uma transmissão

1. Encerre o Keep anterior pelo ícone da bandeja antes de abrir o executável revisado. A versão do arquivo é a mesma, 1.2.0. A pasta e o SHA-256 identificam a compilação correta. Abrir outro Keep com o primeiro em execução pode apenas trazer a janela antiga para a frente.
2. Em **Qualidade**, escolha **1080p** em **Resolução** e **60 fps** em **Fluidez**. Use uma fonte que forneça esses quadros e confira a resolução efetiva na transmissão.
3. Recarregue a página da sala em cada aparelho. Em **Qualidade do vídeo**, selecione **Automática**. Mantenha a página visível. A economia do aparelho pode ativar **Leve**. O botão indica a imagem ativa, como **Auto · 1080p**. O elemento nativo de vídeo, sozinho, pode continuar indicando 540p enquanto o canvas mostra 1080p.
4. Selecione **Economizar dados** em apenas um dos espectadores. Confira se o outro continua em Full HD. Retorne a **Automática** para testar a recuperação. Uma mudança manual verifica a preferência individual. O ensaio de limitação real de pacotes está descrito abaixo.

É esperado começar em 540p enquanto a rota e a decodificação são confirmadas. O perfil pode permanecer leve quando a rota direta não fica comprovada, o navegador não oferece WebCodecs com H.264 compatível, o dispositivo pede economia, a janela está em segundo plano, a rede está limitada ou o orçamento de envio se esgotou. Os números do teste de 3,5 Mbps representam uma condição reproduzível da bancada. O software utiliza a entrega dos quadros de cada conexão para decidir quando recuar.

## Medições da versão enviada ao PR #23

O transmissor Rust enviou vídeo sintético com movimento em H.264, com quadros independentes e dependentes, e áudio Opus silencioso. A carga de vídeo simulou cerca de 12 Mbps no fluxo principal e 2 Mbps no leve. Dois contextos independentes do Edge ficaram em modo automático. A passou por uma conexão local direta. B usou um mapeamento UDP local com resposta STUN atrasada em 650 ms e anúncio retido por três rodadas. Quando a banda foi restringida, o limitador atuou nos pacotes enviados a B, inclusive os de áudio e controle.

Em 1080p, a contagem usa confirmações de desenho no canvas. Em 540p, usa quadros decodificados pelo WebRTC. A bancada também mediu os quadros apresentados pelo vídeo nativo e as pausas de pelo menos 150 ms nesse modo. As médias são da janela estável após cada transição. A duração da tabela é a menor das duas janelas. Os tempos de troca têm resolução aproximada de 250 ms. Os [dados brutos selecionados](./2026-12-14-keep-rota-adaptativa-medicoes.json) separam os quadros, o progresso dos pacotes de áudio e os descartes do limitador.

| Condição | Espectador A | Espectador B | Janela |
| --- | --- | --- | --- |
| Ambos sem restrição | 1080p · 59,58 fps | 1080p · 59,68 fps | 60,135 s |
| Só B a 3,5 Mbps | 1080p · 59,80 fps | 540p · 29,56 fps | 60,180 s |
| Após retirar o limite de B | 1080p · 60,00 fps | 1080p · 60,00 fps | 60,163 s |
| Entrada de B já limitada | 1080p · 59,88 fps | 540p · 29,45 fps | 60,203 s |
| Após liberar a entrada de B | 1080p · 59,74 fps | 1080p · 59,79 fps | 60,026 s |

**Limitação durante a transmissão**

B passou a 540p em 0,53 s após a limitação. O fluxo médio foi de 2,102 Mbps na segunda conexão. Intervalos de pelo menos 150 ms entre quadros do vídeo nativo em B somaram 3 ocorrências, com duração máxima de 263 ms. A taxa de apresentação nativa foi 29,56 fps. O limitador descartou 437 datagramas de dados, 0 de vídeo RTP e 2 de áudio na janela. A contagem de pacotes de áudio recebidos por B avançou em 3009 nessa etapa. Ao remover o limite, a volta de B ao principal levou 6,75 s. A permaneceu em 1080p durante as trocas observadas.

**Entrada com o limite já ativo**

B apresentou 2 quadros em 1080p antes de estabilizar em 540p. Intervalos de pelo menos 150 ms entre quadros do vídeo nativo em B somaram 4 ocorrências, com duração máxima de 471 ms. A taxa de apresentação nativa foi 29,43 fps. O limitador descartou 296 datagramas de dados, 3 de vídeo RTP e 0 de áudio na janela. A contagem de pacotes de áudio recebidos por B avançou em 3011 nessa etapa. Ao liberar o tráfego, B voltou a 1080p em 6,54 s. A bancada exige que, durante cada janela limitada, nenhum quadro extra em Full HD seja apresentado.

**Latência e interrupção do vídeo**

- Com 60 ms adicionais de ida e volta em B, a bancada encontrou os dois clientes em 1080p após 5,48 s. A manteve 59,99 fps e B manteve 59,99 fps durante pelo menos um minuto.
- Com 100 ms adicionais de ida e volta em B, a bancada encontrou os dois clientes em 1080p após 11,35 s. A manteve 59,87 fps e B manteve 59,85 fps durante pelo menos um minuto. A primeira tentativa em B mostrou um único quadro em Full HD e voltou ao leve antes de estabilizar.
- Ao bloquear no receptor apenas os fragmentos de vídeo principal de B, o segundo player retornou ao leve em 0,27 s. A janela em 540p durou pelo menos três segundos. Uma vez liberados os fragmentos, o 1080p voltou em 2,86 s. A permaneceu em 1080p.

As amostras não medem a taxa física do monitor nem o sincronismo com áudio audível. O teste ocorreu em um computador com duas conexões WebRTC e vídeo sintético. Faltam medições entre provedores distintos e com captura real nos aparelhos dos espectadores. A recuperação pode produzir pausas curtas no vídeo leve. Em ensaios de desenvolvimento, observei uma pausa de cerca de meio segundo. A banda útil, a capacidade do aparelho e as perdas influenciam esses tempos.

## Executável e testes locais

- O [Keep.exe revisado](../../../dist/keep-rota-revisada/Keep.exe) é um aplicativo gráfico Windows x64, versão 1.2.0, com 23332352 bytes. O [arquivo de verificação](../../../dist/keep-rota-revisada/Keep.exe.sha256) contém o SHA-256 `4b3ba24ce399563b4d9c2a7db0f42af5919e11be0ea24af4c34340069821c273`. A cópia entregue coincide com a saída da compilação otimizada.
- A aplicação usa a base local combinada de VPS e P2P em `keep-app-rota`, no ramo `fix/keep-rota-adaptativa-local`. O commit da bancada e do código entregue é `d0932ccb59e8e6d981a853dd3f09af40b44524dc`. Só o player foi enviado ao GitHub. A compilação local não consulta atualizações automáticas de releases.
- No executável, conferi arquitetura, versão, servidor e identificadores dos canais. A biblioteca do build passou em quatro cenários de configuração do servidor, cobrindo perfil novo, perfil salvo, campo legado vazio e servidor alternativo explícito. Mantive a instalação aberta do usuário intacta. A abertura e o encerramento com perfil temporário foram testados na compilação anterior. A versão revisada não foi aberta em paralelo porque o Keep permite uma só instância.
- Os testes do app em Rust registraram 956 aprovações e 29 testes ignorados por padrão. A bancada do Edge foi executada à parte em modo otimizado. Clippy com avisos tratados como erros, formatação, 106 testes da biblioteca ICE, 32 da biblioteca mDNS e 450 testes de scripts passaram.

## Ponto de parada para o planejamento

**A correção ainda não está em produção.** O [PR #22](https://github.com/lendasumida/keep-worker/pull/22) foi incorporado no commit `b98dbbe5df72b17005abc50662e7e69861d5c5d6`. Na [verificação de main](https://github.com/lendasumida/keep-worker/actions/runs/49413880079), o teste do aviso de link copiado no Firefox falhou. Doze repetições locais passaram. Uma segunda execução atingiu o limite de 25 minutos ao baixar dependências do Ubuntu. O fluxo de publicação exige o commit exato de main com verificação aprovada.

O [PR #23](https://github.com/lendasumida/keep-worker/pull/23) ficou aberto em `ed887252b2bfd9fd76e36d94b3fd93bca2935766`. O [fluxo do PR](https://github.com/lendasumida/keep-worker/actions/runs/49420529333) passou nos 149 cenários. O [fluxo do push](https://github.com/lendasumida/keep-worker/actions/runs/49420521024) falhou em dois cenários WebKit de tela estreita, nas linhas 554 e 576 de `tests/browser/fhd.spec.ts`. Uma nova execução foi solicitada antes da pausa. Conferir o resultado no GitHub. No Windows passaram 716 testes de `pnpm check` e os 129 de navegador aplicáveis. Os 20 cenários de WebKit ficam para Linux.

**A última correção existe só no player local** no commit `de7482272eb393b7771211fb4a317f2881666657` de `peek-main`, ramo `fix/keep-fhd-ritmo-inicial`. Ela preserva a identificação da última tentativa recusada para tratar um aviso de atraso que chega depois da expiração da rota, sem renovar a permissão. Uma nova oferta descarta a identificação. Dois testes reproduziram o problema antes dessa correção. Os 142 testes direcionados passaram depois dela. As baterias completas acima correspondem ao commit remoto anterior.

### Falha restante em B com banda limitada e latência simultâneas

Com a banda de B em 3,5 Mbps e 60 ms adicionais de ida e volta, a versão do PR recebeu o aviso de atraso 1.564 ms após a resposta de prontidão, 63 ms depois de já ter rejeitado a tentativa. Na tentativa seguinte, B exibiu um quadro isolado em Full HD durante a limitação.

Com a correção local, B desenhou três quadros em Full HD antes de estabilizar. Na janela seguinte de 60,225 s, A sustentou 1080p a 59,88 fps e B ficou em 540p a 29,12 fps. B teve quatro intervalos de 388 a 454 ms entre quadros. Ao liberar a banda mantendo a latência, B chegou a desenhar 69 quadros em Full HD, depois recuou a 540p e ainda estava em 540p ao fim de 30 s de observação. A bancada falhou com `unexpected-B-state-start`.

A contagem de verificações de rota permaneceu em 145 até o último registro anterior à rejeição. A primeira imagem apareceu aos 172 ms, o player rejeitou aos 1.502 ms e recebeu a parada do transmissor aos 1.576 ms. O momento coincide com a validade de 1,5 s. Resta distinguir atraso do canal de controle, bloqueio no transmissor e perda de atualização da rota. Não há comprovação suficiente para aumentar os prazos.

### Pendências

1. Repetir o teste combinado no commit local com `KEEP_TEST_COLD=1`, `KEEP_ROUTE_ONLY=1`, `KEEP_TEST_RTT_MS=60` e `KEEP_TEST_TRACE=1`, além das variáveis de carga da reprodução abaixo. Medir a emissão, o recebimento e a resposta de cada verificação durante a retomada. Verificar a estabilidade em 1080p por pelo menos um minuto e as pausas em 540p.
2. Validar o resultado final com os testes completos e repetir no Linux os dois cenários WebKit. Enviar a correção pelo PR, revisar as verificações do novo commit e só então concluir o merge.
3. Conferir o novo commit de main, executar o fluxo oficial de publicação e comparar os módulos públicos com o build aprovado. Ainda falta uma transmissão real com dois espectadores em redes diferentes e uma verificação de sincronismo com áudio audível.

## Reprodução da bancada

No Windows com Edge e as dependências dos dois projetos instaladas, executar a partir de `keep-app-rota/app`. A bancada usa os módulos do checkout do player. Para repetir as medições da tabela, usar o commit `ed887252b2bfd9fd76e36d94b3fd93bca2935766` do player.

```powershell
$env:KEEP_WEB_TEST = (Resolve-Path ../../peek-main).Path
$env:KEEP_SAMPLE_MS = "60000"
$env:KEEP_TEST_NET = "1"
$env:KEEP_TEST_LOAD = "1"
$env:KEEP_TEST_GOP = "1"
$env:KEEP_TEST_COLD = "0"
$env:KEEP_ROUTE_ONLY = "0"
cargo test --release --locked --lib edge_adaptive_two_viewers -- --ignored --nocapture --test-threads=1
```

Para testar a entrada com banda limitada, definir `KEEP_TEST_COLD=1` e `KEEP_ROUTE_ONLY=1` antes de repetir. A variável `KEEP_TEST_RTT_MS` permite acrescentar atraso de ida e volta em B. Para testar economia manual e descoberta STUN com a configuração do app, abrir outro terminal e usar apenas `KEEP_WEB_TEST`, `KEEP_SAMPLE_MS`, `KEEP_TEST_LOAD=1` e `KEEP_TEST_STUN=1`.

Para gerar o executável local no mesmo diretório de fontes, definir `$env:KEEP_SERVER_URL = "https://keep.lendasumida.workers.dev"` e executar `cargo build --release --locked`. Essa compilação local conserva o número de versão do projeto e as preferências existentes. O app usa o servidor do build em instalações novas ou quando o campo está vazio. Uma substituição explícita no perfil continua valendo.
