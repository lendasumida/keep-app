//! Confere o workflow de publicação: ferramentas fixadas numa versão exata, tudo o que precisa
//! passar antes e a chave de assinatura só no trabalho protegido, depois de a ferramenta estar
//! pronta.

use std::path::{Path, PathBuf};

const WORKFLOW: &str = include_str!("../../.github/workflows/release.yml");
const KEY: &str = "KEEP_UPDATE_SIGNING_KEY";

/// Cada trabalho do workflow: o nome e o texto dele.
fn jobs() -> Vec<(String, String)> {
    let mut jobs: Vec<(String, String)> = Vec::new();
    for line in WORKFLOW.lines().skip_while(|line| *line != "jobs:").skip(1) {
        match line.strip_prefix("  ").and_then(|rest| rest.strip_suffix(':')) {
            Some(name) if !name.starts_with([' ', '#']) => {
                jobs.push((name.to_owned(), String::new()));
            }
            _ => {
                if let Some((_, body)) = jobs.last_mut() {
                    body.push_str(line);
                    body.push('\n');
                }
            }
        }
    }
    jobs
}

fn job(name: &str) -> String {
    jobs().into_iter().find(|(found, _)| found == name).expect(name).1
}

/// Os comandos do Cargo de um trabalho, um por passo.
fn cargo(body: &str) -> Vec<&str> {
    body.lines()
        .filter_map(|line| line.trim_start().trim_start_matches("- ").strip_prefix("run: "))
        .filter(|command| command.starts_with("cargo "))
        .collect()
}

/// O que há dentro de uma pasta do repositório.
fn list(folder: &str) -> Vec<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(folder);
    std::fs::read_dir(path).expect(folder).map(|entry| entry.expect(folder).path()).collect()
}

#[test]
fn every_action_is_pinned() {
    let actions: Vec<&str> = WORKFLOW
        .lines()
        .filter_map(|line| line.trim_start().trim_start_matches("- ").strip_prefix("uses: "))
        .collect();
    assert!(!actions.is_empty());
    for action in actions {
        let version = action.split_once('@').expect(action).1;
        let commit = version.split_whitespace().next().expect(action);
        assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()), "{action}");
    }
}

#[test]
fn only_the_protected_job_sees_the_key() {
    assert_eq!(WORKFLOW.matches(&format!("secrets.{KEY}")).count(), 1);
    for (name, body) in jobs() {
        assert!(name == "sign" || !body.contains(KEY), "{name}");
    }
    let sign = job("sign");
    assert!(sign.contains("    environment: publicacao\n"));
    assert!(sign.contains("    if: github.ref_type == 'tag'\n"));
    assert!(sign.contains("    needs: [scripts, vendor, test, build]\n"));

    let steps: Vec<&str> = sign.split("\n      - ").collect();
    let with_key: Vec<usize> = (0..steps.len()).filter(|&i| steps[i].contains(KEY)).collect();
    assert_eq!(with_key.len(), 1);
    // Compilar roda código de dependências: só o programa pronto recebe a chave.
    assert!(!steps[with_key[0]].contains("cargo"));
    let compiled = steps
        .iter()
        .position(|step| step.contains("cargo build --release --locked --example sign_update"))
        .expect("a ferramenta é preparada antes");
    assert!(compiled < with_key[0]);
}

#[test]
fn the_key_job_compiles_from_nothing() {
    // Um cache traz arquivos compilados em execuções anteriores, com código de terceiros.
    assert!(!job("sign").contains("actions/cache"));
}

#[test]
fn the_compiler_is_an_exact_version() {
    let toolchain = include_str!("../../rust-toolchain.toml");
    let channel = toolchain
        .lines()
        .find_map(|line| line.strip_prefix("channel = \"")?.strip_suffix('"'))
        .expect("o canal");
    let parts: Vec<&str> = channel.split('.').collect();
    assert!(parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok()), "{channel}");

    // Cada trabalho que compila instala essa versão, e nenhum troca por outra.
    let install = format!("rustup toolchain install {channel} --profile minimal");
    let compile: Vec<String> = jobs()
        .into_iter()
        .filter(|(_, body)| !cargo(body).is_empty())
        .map(|(name, _)| name)
        .collect();
    assert_eq!(compile, ["vendor", "test", "build", "sign"]);
    for name in &compile {
        let body = job(name);
        assert!(body.contains(&install), "{name}");
        assert!(body.contains(&format!("rustup default {channel}")), "{name}");
    }
    assert!(!WORKFLOW.contains("stable"));
}

#[test]
fn a_tag_never_restores_compiled_files() {
    // O executável publicado não pode herdar `target` de outra execução.
    let mut restores = 0;
    for (name, body) in jobs() {
        for step in body.split("\n      - ") {
            if step.contains("actions/cache") && !step.contains("actions/cache/save@") {
                restores += 1;
                assert!(step.contains("\n        if: github.ref_type != 'tag'\n"), "{name}");
            }
        }
    }
    assert!(restores > 0);
}

#[test]
fn a_check_that_fails_stops_the_job() {
    for line in WORKFLOW.lines().filter(|line| !line.trim_start().starts_with('#')) {
        assert!(!line.contains("continue-on-error") && !line.contains("||"), "{line}");
    }
    // Um passo pulado também conta como certo: só a conferência da tag tem condição.
    let conditional: Vec<String> = jobs()
        .iter()
        .flat_map(|(_, body)| body.split("\n      - ").skip(1))
        .filter(|step| step.contains("\n        run: ") && step.contains("\n        if: "))
        .map(|step| step.lines().next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(conditional, ["name: Tag na main"]);
}

#[test]
fn every_build_uses_the_locked_versions() {
    for (name, body) in jobs() {
        for command in cargo(&body) {
            let locked = command == "cargo fmt --check" || command.contains(" --locked");
            assert!(locked, "{name}: {command}");
        }
    }
}

#[test]
fn every_job_has_a_time_limit() {
    // Sem limite, um trabalho travado só é encerrado depois de seis horas.
    for (name, body) in jobs() {
        let limits: Vec<u32> = body
            .lines()
            .filter_map(|line| line.strip_prefix("    timeout-minutes: "))
            .map(|limit| limit.parse().expect(&name))
            .collect();
        assert!(matches!(limits[..], [1..=60]), "{name}: {limits:?}");
    }
}

#[test]
fn the_scripts_are_tested() {
    let scripts = job("scripts");
    // Os testes do script de licenças chamam o Windows PowerShell: noutro sistema são pulados.
    assert!(scripts.contains("    runs-on: windows-latest\n"));
    assert!(scripts.contains("uses: actions/setup-node@"));
    let command = r#"        run: node --test "scripts/**/*.test.mjs" "design/**/*.test.mjs""#;
    assert!(scripts.lines().any(|line| line == command));
    // O Node termina bem quando um padrão não encontra nenhum arquivo.
    for folder in ["scripts", "design"] {
        let found = list(folder).iter().any(|f| f.to_string_lossy().ends_with(".test.mjs"));
        assert!(found, "{folder}");
    }
}

#[test]
fn the_adjusted_libraries_are_tested() {
    let vendor = job("vendor");
    // O Keep só existe no Windows, e os ajustes tratam de diferenças dele.
    assert!(vendor.contains("    runs-on: windows-latest\n"));
    let commands = cargo(&vendor);
    let expected = [
        "webrtc-ice/Cargo.toml --features keep-wire-test --lib -- keep_ resolved_mdns_host",
        "webrtc-mdns/Cargo.toml --lib -- keep_mdns_",
        // A configuração publicada e a da variante `standby`.
        "webrtc-sctp/Cargo.toml --features keep-control --lib -- --skip fuzz_artifact_test",
        "webrtc-sctp/Cargo.toml --features keep-pending --lib -- --skip fuzz_artifact_test",
    ]
    .map(|test| format!("cargo test --locked --manifest-path vendor/{test}"));
    assert_eq!(commands, expected);
    for path in list("app/vendor") {
        let name = path.file_name().expect("o nome").to_string_lossy().into_owned();
        assert!(commands.iter().any(|c| c.contains(&format!(" vendor/{name}/"))), "{name}");
        // Sem ele, `--locked` recusa a cópia.
        assert!(path.join("Cargo.lock").is_file(), "{name}");
    }

    // Um filtro que não encontra nenhum teste também passa.
    let ice = include_str!("../vendor/webrtc-ice/src/agent/agent_test.rs");
    let wire = include_str!("../vendor/webrtc-ice/src/keep_wire.rs");
    let mdns = include_str!("../vendor/webrtc-mdns/src/conn/conn_test.rs");
    for (source, test) in [
        (ice, " fn keep_"),
        (ice, " fn resolved_mdns_host"),
        (wire, " fn keep_wire_"),
        (mdns, " fn keep_mdns_"),
    ] {
        assert!(source.contains(test), "{test}");
    }
}

#[test]
fn the_app_is_tested() {
    let expected = [
        "cargo fmt --check",
        "cargo clippy --all-targets --locked -- -D warnings",
        "cargo clippy --all-targets --locked --features standby -- -D warnings",
        "cargo test --locked",
    ];
    assert_eq!(cargo(&job("test")), expected);
}

#[test]
fn a_tag_outside_main_is_refused() {
    let build = job("build");
    let steps: Vec<&str> = build.split("\n      - ").collect();
    let find = |text: &str| steps.iter().position(|step| step.contains(text)).expect(text);

    // Sem o histórico, a `main` nem existe na cópia do trabalho.
    let checkout = steps[find("uses: actions/checkout@")];
    assert!(checkout.contains("\n          fetch-depth: 0\n"));
    let refuse = find("name: Tag na main\n");
    assert!(steps[refuse].contains("\n        if: github.ref_type == 'tag'\n"));
    assert!(steps[refuse].contains(concat!(
        "\n        run: |\n          git merge-base --is-ancestor HEAD origin/main",
        "\n          if ($LASTEXITCODE -ne 0) { throw ",
    )));
    // Recusa antes de compilar.
    assert!(refuse < find("rustup toolchain install"));
}

#[test]
fn updates_are_grouped_only_when_small() {
    let config = include_str!("../../.github/dependabot.yml").replace("\r\n", "\n");
    let (cargo, actions) =
        config.split_once("package-ecosystem: github-actions").expect("as duas seções");
    // No Cargo, de 0.17 para 0.21 conta como "minor" e pode não compilar: só correções.
    assert!(cargo.contains("update-types: [patch]"));
    assert!(!cargo.contains("update-types: [minor"));
    // As duas andam juntas, e o webrtc depende da cópia ajustada em vendor.
    assert!(cargo.contains(r#"patterns: ["windows", "windows-core"]"#));
    assert!(cargo.contains("- dependency-name: webrtc\n"));
    // Uma versão grande de uma ação só é testada na publicação: um Pull Request cada.
    assert!(actions.contains("update-types: [minor, patch]"));
}

#[test]
fn release_waits_for_the_signature() {
    let release = job("release");
    assert!(release.contains("    needs: [sign]\n"));
    assert!(release.contains("    if: github.ref_type == 'tag'\n"));
    assert!(release.contains("name: keep-signed"));
    assert!(job("sign").contains("name: keep-signed"));
    assert!(!job("build").contains("update.sig"));
}
