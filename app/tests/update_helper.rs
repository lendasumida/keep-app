//! Exercita o auxiliar real numa pasta temporária, sem tocar numa instalação do Keep.
#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[test]
fn portable_helper_swaps_and_waits_for_ack() {
    run_helper(false);
}

#[test]
fn portable_helper_restores_previous_version_when_new_app_fails() {
    run_helper(true);
}

fn run_helper(fail: bool) {
    let root = std::env::temp_dir().join(format!("keep update ' ação-{}", rand::random::<u64>()));
    let stage = root.join(".keep-update");
    fs::create_dir_all(&stage).unwrap();
    // Um executável mínimo simula a nova interface e confirma abertura.
    let source = root.join("probe.rs");
    fs::write(
        &source,
        r#"fn main() {
        let args: Vec<_> = std::env::args_os().collect();
        if args.len() == 3 { std::fs::write(&args[2], b"ready").unwrap(); }
    }"#,
    )
    .unwrap();
    let payload = stage.join("payload.exe");
    assert!(Command::new("rustc").arg(&source).arg("-o").arg(&payload).status().unwrap().success());
    let target = root.join("keep.exe");
    fs::copy(&payload, &target).unwrap();
    let old = fs::read(&target).unwrap();
    if fail {
        fs::write(&source, "fn main() { std::process::exit(1); }").unwrap();
        assert!(
            Command::new("rustc").arg(&source).arg("-o").arg(&payload).status().unwrap().success()
        );
    }
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("config.toml"), "preserve-me").unwrap();
    fs::write(root.join("portable.txt"), "portable").unwrap();
    let hash = format!("{:x}", Sha256::digest(fs::read(&payload).unwrap()));
    fs::write(
        stage.join("job.json"),
        serde_json::to_vec(&serde_json::json!({
            "pid": 0, "target": target, "payload": payload, "portable": true, "hash": hash
        }))
        .unwrap(),
    )
    .unwrap();
    let script = stage.join("apply.ps1");
    fs::write(&script, format!("\u{feff}{}", include_str!("../src/update.ps1"))).unwrap();
    // PID zero é um processo do sistema: remova a espera só neste fixture.
    let script_text = fs::read_to_string(&script).unwrap().replace(
        "$parent = Get-Process -Id $job.pid -ErrorAction SilentlyContinue",
        "$parent = $null",
    ).replace(
        "[System.Windows.Forms.MessageBox]::Show(\"A atualização não foi concluída: $message\", 'Keep')",
        "Write-Output \"Falha esperada no teste: $message\""
    );
    fs::write(&script, script_text).unwrap();
    assert!(
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .status()
            .unwrap()
            .success()
    );
    assert!(!stage.exists(), "o auxiliar deve limpar a pasta após a confirmação");
    if fail {
        assert_eq!(
            fs::read(&target).unwrap(),
            old,
            "deve recuperar exatamente o executável anterior"
        );
    } else {
        assert_eq!(format!("{:x}", Sha256::digest(fs::read(&target).unwrap())), hash);
    }
    assert_eq!(fs::read_to_string(data.join("config.toml")).unwrap(), "preserve-me");
    assert_eq!(fs::read_to_string(root.join("portable.txt")).unwrap(), "portable");
    // No rollback, a reabertura do fixture anterior pode ainda estar encerrando.
    for _ in 0..50 {
        if fs::remove_dir_all(&root).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("não foi possível limpar {}", root.display());
}
