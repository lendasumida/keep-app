//! Só em builds de desenvolvimento: `KEEP_UI_PREVIEW=imagem.png` abre a janela com um
//! usuário fictício, salva uma imagem dela e fecha. Não grava configurações.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use eframe::egui;
use keep::server::{Guild, GuildList, KeepState, TurnSource};

/// Um servidor de mentira, para a tela principal aparecer como no uso.
pub fn guilds() -> GuildList {
    let guild = Guild {
        id: "1".to_owned(),
        name: "Servidor de exemplo".to_owned(),
        icon_url: None,
        is_admin: true,
        keep: KeepState::Approved,
        bot_missing: false,
        announce_channel_id: None,
        turn: TurnSource::None,
        install_url: None,
        requested_by: None,
        requested_at: None,
        legacy: false,
    };
    GuildList { guilds: vec![guild], cloudflare_token_url: String::new() }
}

pub struct Preview {
    path: PathBuf,
    started: Instant,
    requested: bool,
}

impl Preview {
    pub fn from_env() -> Option<Self> {
        Some(Self::new(std::env::var_os("KEEP_UI_PREVIEW")?.into()))
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path, started: Instant::now(), requested: false }
    }

    pub fn step(&mut self, context: &egui::Context) {
        context.request_repaint_after(Duration::from_millis(100));
        if self.requested || self.started.elapsed() < Duration::from_secs(4) {
            return;
        }
        self.requested = true;
        let (path, closing) = (self.path.clone(), context.clone());
        context.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |image| {
                let [width, height] = image.resolution();
                let pixels: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                match image::save_buffer(
                    &path,
                    &pixels,
                    width as u32,
                    height as u32,
                    image::ExtendedColorType::Rgba8,
                ) {
                    Ok(()) => log::info!("prévia salva em {}", path.display()),
                    Err(error) => log::error!("prévia não salva: {error}"),
                }
                closing.send_viewport_cmd(egui::ViewportCommand::Close);
                closing.request_repaint();
            }),
        ));
    }
}
