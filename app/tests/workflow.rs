//! Confere o workflow de publicação: ferramentas fixadas numa versão exata e a chave de
//! assinatura só no trabalho protegido, depois de a ferramenta estar pronta.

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
    assert!(sign.contains("    needs: [test, build]\n"));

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
    for name in ["test", "build", "sign"] {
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
