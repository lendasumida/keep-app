# Keep • Correção da qualidade automática • Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal** Permitir 1080p60 para o espectador apto mesmo quando o ICE descobre um endereço antes do anúncio, mantendo a recuperação individual em 540p30.

**Architecture** O agente associa nomes mDNS e anúncios posteriores ao endereço UDP selecionado na mesma sessão, sem alterar o destino do transporte. Para o caso ambíguo no navegador, o app acrescenta uma prova opcional ao desafio de rota. O player compara o candidato que realmente enviou e o destino recebido, invalida a prova se o par mudar e preserva os controles do fluxo de mídia.

**Tech Stack** Rust 2024, webrtc-ice 0.17.3 incorporado, TypeScript, WebCrypto, Vitest, Playwright, WebRTC, WebCodecs e Cloudflare Workers.

**Spec** [Contrato do Keep](../specs/2026-12-14-keep-link-unico-design.md) e [diagnóstico e ensaios](../../../../docs/diagnosticos/keep-540p-2026-12-14.md). A solicitação atual autoriza o player via PR e a entrega local do executável.

## Global Constraints

- Conservar H.264, áudio Opus, o vídeo leve, o orçamento P2P de 50.000 kbps e a publicação VPS de até 15.000 kbps.
- Preservar a restrição de 8.000 kbps por cópia RTP com TURN ou rota incerta. Nunca liberar dados Full HD sem prova direta. Não aceitar uma porta isolada ou todo `prflx`.
- Desafios a cada 500 ms e validade estrita de 1.500 ms. Mensagens de controle com até 512 bytes. Não emitir IP, porta, nome mDNS ou SDP no canal de controle ou nos registros de diagnóstico.
- Versões antigas mantêm o funcionamento anterior. Não atrasar a conexão por um temporizador fixo. Não alterar preferências individuais.
- App local em `keep-app-rota` com as fontes combinadas identificadas no diagnóstico. Player em `peek-main` a partir de `c98dd61`. O app usa o ramo local `fix/keep-rota-adaptativa-local`. Para o player, o [PR #22](https://github.com/lendasumida/keep-worker/pull/22) usa `fix/keep-rota-adaptativa` e o [PR #23](https://github.com/lendasumida/keep-worker/pull/23) usa `fix/keep-fhd-ritmo-inicial`.

## Review Focus

1. Pacote chega antes do anúncio mDNS ou numérico. A recuperação só ocorre no mesmo endereço, protocolo, componente e geração ICE.
2. Endereço de relay também aparece como reflexivo. A evidência de TURN prevalece e a rota ambígua continua restrita.
3. Candidato local do navegador vem mascarado. Apenas evidência correspondente do transmissor e candidato anunciado pelo navegador autorizam a exceção.
4. Estatística ou cálculo assíncrono antigo termina depois de uma troca. Ignorar resultado obsoleto e retornar ao leve se não houver confirmação atual.
5. Um espectador ativa economia ou perde capacidade. Só ele deve recuar, com recuperação em automático quando apto.

---

### Task 1: Corrigir a identidade ICE no app

**Files** `app/vendor/webrtc-ice/src/agent/{mod.rs,agent_internal.rs,agent_test.rs}`, `app/vendor/webrtc-ice/KEEP.md`, `app/src/rtc.rs` e `app/src/rtc_fhd_live_test.rs`.

**Interfaces** A leitura de `get_selected_candidate_pair()` mantém o tipo de retorno da biblioteca. O par visto pela aplicação identifica o candidato direto somente após equivalência inequívoca de endpoint. O pareamento e os sockets internos do ICE continuam intactos.

- [x] Reproduzir o erro com `resolved_mdns_host_matches_only_its_own_udp_endpoint`, o anúncio tardio e as recusas com IP, porta, componente, protocolo, geração, conflito ou relay divergentes.
- [x] Executar `cargo test --manifest-path vendor/webrtc-ice/Cargo.toml --lib keep_` e o teste mDNS. Confirmar que os casos positivos falham antes da correção.
- [x] Comparar o IP resolvido e reconciliar candidato remoto tardio na leitura da rota. Priorizar relay, preservar evidência insuficiente como incerta e impedir reaproveitamento na reinicialização.
- [x] Repetir testes ICE e validar o Host com `cargo test --locked --lib fhd_live_ -- --test-threads=1`. Conferir `hello` após candidato tardio e ausência quando incerto.
- [x] Revisar o diff e criar o commit local do app.

### Task 2: Confirmar o mesmo caminho no app e no player

**Files** App em `app/src/rtc_fhd_live.rs`, `app/src/rtc_fhd_live_test.rs` e, se necessário, `app/src/rtc.rs`. Site em `src/app/fhdRoute.ts`, `src/app/fhdViewer.ts`, módulo de evidência de rota e testes em `tests/fhdViewer.test.ts` e `tests/fhdRoute.test.ts`.

**Interfaces** `route_check` preserva `round` e aceita um campo opcional `proof`. SHA-256 de uma representação canônica com versão, contexto da conexão, rodada, protocolo UDP, componente, tipo e endpoint que o espectador anunciou. `route_status` permanece compatível. O caminho comum continua funcionando sem WebCrypto.

- [x] Criar testes negativos e positivos com vetor compartilhado, candidato de cada lado, nome oculto, identidade trocada, anúncio tardio, TURN, economia e resposta assíncrona obsoleta.
- [x] Executar `pnpm exec vitest run tests/fhdViewer.test.ts tests/fhdRoute.test.ts` e os testes Rust de autorização. Identificar as falhas do código anterior.
- [x] Gerar prova no par autorizado pelo Host. No navegador, conferir o par selecionado, candidatos da mesma conexão e a prova quando necessária. Conferir a validade de novo após cada espera e revogar na mudança de rota.
- [x] Repetir os testes, confirmar o mesmo vetor nos dois lados e fazer commits separados. Nenhuma mudança de servidor de sinalização.

### Task 3: Validar entrega, reversão e executável

**Files** Teste de integração local sob `scripts/` e/ou `app/src/rtc_fhd_live_test.rs`, artefatos ignorados na pasta de execução e executável em `dist/keep-rota-adaptativa/keep.exe`.

**Interfaces** O teste usa o Host adaptativo real, o módulo WebRTC real do player e quadros H.264 sintéticos válidos. Observa dimensões do vídeo e canvas, mensagens `presented`, estados e recuperação sem expor endereços.

- [x] Testar o Edge com mDNS ativo, ordem normal e invertida, dois espectadores e transições automático → leve → automático. Confirmar que o outro mantém Full HD. Verificar recusa de rota não confirmada e recuperação.
- [x] Executar `cargo test --offline --locked -- --test-threads=1`, Clippy, formatação direcionada, `pnpm types`, `pnpm check` e testes de navegador aplicáveis. Registrar qualquer limitação de ambiente.
- [x] Montar `cargo build --release --locked` com a base VPS do usuário e confirmar o executável, o hash e os orçamentos. Revisar e registrar o resultado por repositório.

### Task 4: Entregar via PR e Cloudflare

**Files** PR somente do `lendasumida/keep-worker` e resultado em `docs/superpowers/plans/`. O executável do app permanece local.

**Interfaces** Fluxo atual `scripts/publish.mjs` com o identificador do commit de `main`. Sem migração e sem alterar segredos.

- [ ] Revisar o conjunto, abrir PR com testes e limites, acompanhar o Check, corrigir regressões e mesclar após as verificações.
- [ ] Conferir o Check do commit de `main`, publicar com `pnpm run deploy --confirmar <sha>` em base limpa e verificar o módulo público e sua versão.
- [ ] Entregar os caminhos locais, o PR e as evidências, distinguindo a bancada local da validação por redes externas.
