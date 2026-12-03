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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Keep")
            .with_icon(window_icon())
            .with_inner_size([480.0, 720.0])
            .with_min_inner_size([420.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Keep",
        options,
        Box::new(move |cc| Ok(Box::new(ui::KeepApp::new(cc, instance)))),
    )
}

fn window_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/keep.png"))
        .expect("ícone embutido")
        .to_rgba8();
    let (width, height) = image.dimensions();
    egui::IconData { rgba: image.into_raw(), width, height }
}
