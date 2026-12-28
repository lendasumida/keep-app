//! Registro em `keep.log`, na pasta de dados, preservando a abertura anterior.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use keep::config;
use log::{Level, LevelFilter, Log, Metadata, Record};

/// Bibliotecas de rede que avisam sobre coisas normais o tempo todo.
const NOISY: [&str; 6] = ["webrtc", "dtls", "interceptor", "stun", "turn", "rtc"];
const MAX_LINES: u32 = 20_000;

struct FileLog {
    file: Mutex<(File, u32)>,
    started: Instant,
    video_diagnostics: bool,
}

impl Log for FileLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let target = metadata.target();
        let limit = if self.video_diagnostics && target == "keep::video_diagnostics" {
            Level::Debug
        } else if target.starts_with("keep") {
            Level::Info
        } else if NOISY.iter().any(|name| target.starts_with(name)) {
            Level::Error
        } else {
            Level::Warn
        };
        metadata.level() <= limit
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Uma fonte de reserva pode não ter o caractere pedido. Não grave caracteres
        // de títulos ou nomes só porque a próxima fonte da lista precisou ser tentada.
        if record.target() == "epaint::text::font_provider"
            && record.args().to_string().contains(" from a font provider has no glyph for ")
        {
            return;
        }
        // Formatada antes da trava: se um `Display` entrar em pânico, o gancho de pânico
        // também registra, e não pode esperar por uma trava que este mesmo registro segura.
        let line = format!(
            "{:9.3} {} {}: {}\n",
            self.started.elapsed().as_secs_f64(),
            record.level(),
            record.target(),
            record.args()
        );
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let (file, lines) = &mut *guard;
        if *lines < MAX_LINES {
            *lines += 1;
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// Sem acesso ao disco, o app segue sem registro.
pub fn init() {
    let Ok(file) = config::data_dir().and_then(|dir| Ok(open_log(&dir)?)) else {
        return;
    };
    let video_diagnostics = std::env::var_os("KEEP_VIDEO_DIAGNOSTICS").is_some();
    let logger =
        FileLog { file: Mutex::new((file, 0)), started: Instant::now(), video_diagnostics };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(if video_diagnostics { LevelFilter::Debug } else { LevelFilter::Info });
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        log::info!("Keep {} iniciado em {unix}", env!("CARGO_PKG_VERSION"));
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log::error!("falha interna: {info}");
            default(info);
        }));
    }
}

fn open_log(dir: &Path) -> io::Result<File> {
    let current = dir.join("keep.log");
    // Substitui o anterior sem apagá-lo antes: se falhar, preserva os dois.
    match fs::rename(&current, dir.join("keep.previous.log")) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    File::create(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, fs::OpenOptions, os::windows::fs::OpenOptionsExt};

    fn test_dir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        // Dois testes podem ler a mesma hora. A criação exclusiva também protege contra
        // pastas deixadas por uma execução interrompida com o mesmo PID.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("keep-log-{}-{id}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("não foi possível criar {}: {error}", dir.display()),
            }
        }
    }

    #[test]
    fn reopening_keeps_only_the_previous_log() {
        let dir = test_dir();
        let current = dir.join("keep.log");
        let previous = dir.join("keep.previous.log");
        open_log(&dir).unwrap().write_all(b"primeira abertura").unwrap();
        assert!(!previous.exists());

        let mut file = open_log(&dir).unwrap();
        assert_eq!(fs::read(&previous).unwrap(), b"primeira abertura");
        assert!(fs::read(&current).unwrap().is_empty());
        file.write_all(b"segunda abertura").unwrap();
        drop(file);

        drop(open_log(&dir).unwrap());
        assert_eq!(fs::read(&previous).unwrap(), b"segunda abertura");
        assert!(fs::read(&current).unwrap().is_empty());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        // Uma abertura anterior interrompida pode ter deixado só o registro antigo.
        fs::remove_file(&current).unwrap();
        drop(open_log(&dir).unwrap());
        assert_eq!(fs::read(&previous).unwrap(), b"segunda abertura");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_rotation_does_not_erase_either_log() {
        let dir = test_dir();
        let current = dir.join("keep.log");
        let previous = dir.join("keep.previous.log");
        fs::write(&current, b"atual").unwrap();
        fs::write(&previous, b"anterior").unwrap();
        let locked = OpenOptions::new().read(true).share_mode(0).open(&previous).unwrap();
        assert!(open_log(&dir).is_err());
        drop(locked);
        assert_eq!(fs::read(&current).unwrap(), b"atual");
        assert_eq!(fs::read(&previous).unwrap(), b"anterior");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_fallback_glyph_is_not_written_but_a_broken_font_is() {
        let dir = test_dir();
        let logger = FileLog {
            file: Mutex::new((open_log(&dir).unwrap(), 0)),
            started: Instant::now(),
            video_diagnostics: false,
        };
        let target = "epaint::text::font_provider";
        logger.log(
            &Record::builder()
                .target(target)
                .level(Level::Warn)
                .args(format_args!(
                    "Font \"Segoe UI Symbol\" from a font provider has no glyph for '❖'"
                ))
                .build(),
        );
        logger.log(
            &Record::builder()
                .target(target)
                .level(Level::Warn)
                .args(format_args!("Failed to parse font \"Segoe UI Symbol\" from a font provider"))
                .build(),
        );
        drop(logger);
        let output = fs::read_to_string(dir.join("keep.log")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(!output.contains("❖"));
        assert!(output.contains("Failed to parse font"));
    }

    #[test]
    fn debug_video_diagnostics_requires_opt_in_and_leaves_other_debug_logs_off() {
        let dir = test_dir();
        let mut logger = FileLog {
            file: Mutex::new((open_log(&dir).unwrap(), 0)),
            started: Instant::now(),
            video_diagnostics: false,
        };
        let diagnostic =
            Record::builder().target("keep::video_diagnostics").level(Level::Debug).build();
        let unrelated = Record::builder().target("keep::session").level(Level::Debug).build();
        assert!(!logger.enabled(diagnostic.metadata()));
        logger.video_diagnostics = true;
        assert!(logger.enabled(diagnostic.metadata()));
        assert!(!logger.enabled(unrelated.metadata()));
        drop(logger);
        fs::remove_dir_all(&dir).unwrap();
    }
}
