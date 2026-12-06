// Sem janela de console nos builds publicados.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logging;
mod ui;

use eframe::egui;
use keep::{
    instance::{self, Launch},
    update,
};

fn main() -> eframe::Result {
    // A prévia da interface, só em desenvolvimento, convive com o Keep em uso.
    let preview = cfg!(debug_assertions) && std::env::var_os("KEEP_UI_PREVIEW").is_some();
    // Antes do registro: uma segunda abertura não pode trocar o arquivo da primeira.
    let instance = if preview {
        None
    } else {
        let version = env!("CARGO_PKG_VERSION");
        let replacing = update::started_by_updater();
        match instance::launch(instance::NAME, version, replacing, instance::ANSWER_LIMIT) {
            Launch::Proceed(instance) => Some(instance),
            Launch::Shown => return Ok(()),
            Launch::Blocked(text) => {
                instance::show_message(text);
                return Ok(());
            }
            Launch::Unavailable(code) => {
                instance::show_message(&format!(
                    "Não foi possível verificar se o Keep já está aberto ({code})."
                ));
                return Ok(());
            }
        }
    };
    logging::init();
    let options = eframe::NativeOptions { viewport: viewport(), ..Default::default() };
    eframe::run_native(
        "Keep",
        options,
        Box::new(move |cc| Ok(Box::new(ui::KeepApp::new(cc, instance)))),
    )
}

/// A janela principal: título, ícone e tamanhos.
fn viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("Keep")
        // Vazio de propósito: o eframe reaplica o ícone de `with_icon` a cada quadro até a janela
        // ficar ativa, por cima dos ícones do executável que `KeepApp::new` aplica.
        .with_icon(egui::IconData::default())
        .with_inner_size([500.0, 760.0])
        .with_min_inner_size([440.0, 560.0])
}

#[cfg(test)]
mod tests {
    use super::viewport;

    /// Só fixa a configuração; o efeito (ícones do executável na janela) se prova numa janela real.
    #[test]
    fn the_window_icon_is_left_empty_so_eframe_keeps_the_executable_icons() {
        let icon = viewport().icon.expect("o ícone vazio precisa estar definido");
        assert!(icon.rgba.is_empty(), "um ícone com pixels é reaplicado pelo eframe a cada quadro");
    }
}
