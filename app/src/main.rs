// Sem janela de console nos builds publicados.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logging;
mod ui;

use eframe::egui;

fn main() -> eframe::Result {
    logging::init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Keep")
            .with_inner_size([440.0, 720.0])
            .with_min_inner_size([380.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native("Keep", options, Box::new(|cc| Ok(Box::new(ui::KeepApp::new(cc)))))
}
