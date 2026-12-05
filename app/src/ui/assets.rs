//! Cache centralizada de sprites em pixel art, padrões de dithering e logotipo oficial.
//! Todas as texturas pixel art usam filtragem `NEAREST` para manter bordas nítidas.

use std::collections::HashMap;

use eframe::egui::{
    self, Color32, ColorImage, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelIcon {
    KeepBadge,
    Monitor,
    Window,
    WindowMin,
    Refresh,
    Gear,
    Back,
    MicOn,
    MicOff,
    Speaker,
    AudioApps,
    AudioExcept,
    AudioSystem,
    AudioOff,
    Broadcast,
    Stop,
    Copy,
    Discord,
    Hotkey,
    Tray,
    Cloud,
    Folder,
    Update,
    Help,
    RadioOff,
    RadioWarn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MascotState {
    Idle,
    Prep,
    Live,
    Empty,
    Warn,
    Update,
    Ended,
}

pub struct PixelAssets {
    pub logo: TextureHandle,
    pub dither_tile: TextureHandle,
    icons: HashMap<PixelIcon, TextureHandle>,
    mascot: HashMap<(MascotState, u8), TextureHandle>,
}

impl PixelAssets {
    pub fn load(context: &egui::Context) -> Self {
        let logo = context.load_texture(
            "pixel-logo",
            decode_png(include_bytes!("../../assets/pixel/logo.png")),
            TextureOptions::NEAREST,
        );

        let dither_tile = context.load_texture(
            "pixel-dither",
            build_dither_tile(),
            TextureOptions {
                magnification: TextureFilter::Nearest,
                minification: TextureFilter::Nearest,
                wrap_mode: TextureWrapMode::Repeat,
                mipmap_mode: None,
            },
        );

        let mut icons = HashMap::with_capacity(26);
        let icon_bytes: &[(PixelIcon, &str, &[u8])] = &[
            (
                PixelIcon::KeepBadge,
                "px-keep-badge",
                include_bytes!("../../assets/pixel/keep_badge.png"),
            ),
            (
                PixelIcon::Monitor,
                "px-monitor",
                include_bytes!("../../assets/pixel/icon_monitor.png"),
            ),
            (PixelIcon::Window, "px-window", include_bytes!("../../assets/pixel/icon_window.png")),
            (
                PixelIcon::WindowMin,
                "px-window-min",
                include_bytes!("../../assets/pixel/icon_window_min.png"),
            ),
            (
                PixelIcon::Refresh,
                "px-refresh",
                include_bytes!("../../assets/pixel/icon_refresh.png"),
            ),
            (PixelIcon::Gear, "px-gear", include_bytes!("../../assets/pixel/icon_gear.png")),
            (PixelIcon::Back, "px-back", include_bytes!("../../assets/pixel/icon_back.png")),
            (PixelIcon::MicOn, "px-mic-on", include_bytes!("../../assets/pixel/icon_mic_on.png")),
            (
                PixelIcon::MicOff,
                "px-mic-off",
                include_bytes!("../../assets/pixel/icon_mic_off.png"),
            ),
            (
                PixelIcon::Speaker,
                "px-speaker",
                include_bytes!("../../assets/pixel/icon_speaker.png"),
            ),
            (
                PixelIcon::AudioApps,
                "px-audio-apps",
                include_bytes!("../../assets/pixel/icon_audio_apps.png"),
            ),
            (
                PixelIcon::AudioExcept,
                "px-audio-except",
                include_bytes!("../../assets/pixel/icon_audio_except.png"),
            ),
            (
                PixelIcon::AudioSystem,
                "px-audio-system",
                include_bytes!("../../assets/pixel/icon_audio_system.png"),
            ),
            (
                PixelIcon::AudioOff,
                "px-audio-off",
                include_bytes!("../../assets/pixel/icon_audio_off.png"),
            ),
            (
                PixelIcon::Broadcast,
                "px-broadcast",
                include_bytes!("../../assets/pixel/icon_broadcast.png"),
            ),
            (PixelIcon::Stop, "px-stop", include_bytes!("../../assets/pixel/icon_stop.png")),
            (PixelIcon::Copy, "px-copy", include_bytes!("../../assets/pixel/icon_copy.png")),
            (
                PixelIcon::Discord,
                "px-discord",
                include_bytes!("../../assets/pixel/icon_discord.png"),
            ),
            (PixelIcon::Hotkey, "px-hotkey", include_bytes!("../../assets/pixel/icon_hotkey.png")),
            (PixelIcon::Tray, "px-tray", include_bytes!("../../assets/pixel/icon_tray.png")),
            (PixelIcon::Cloud, "px-cloud", include_bytes!("../../assets/pixel/icon_cloud.png")),
            (PixelIcon::Folder, "px-folder", include_bytes!("../../assets/pixel/icon_folder.png")),
            (PixelIcon::Update, "px-update", include_bytes!("../../assets/pixel/icon_update.png")),
            (PixelIcon::Help, "px-help", include_bytes!("../../assets/pixel/icon_help.png")),
            (
                PixelIcon::RadioOff,
                "px-radio-off",
                include_bytes!("../../assets/pixel/icon_radio_off.png"),
            ),
            (
                PixelIcon::RadioWarn,
                "px-radio-warn",
                include_bytes!("../../assets/pixel/icon_radio_warn.png"),
            ),
        ];
        for (kind, id, bytes) in icon_bytes {
            icons.insert(
                *kind,
                context.load_texture(*id, decode_png(bytes), TextureOptions::NEAREST),
            );
        }

        let mut mascot = HashMap::with_capacity(14);
        let mascot_bytes: &[(MascotState, u8, &str, &[u8])] = &[
            (
                MascotState::Idle,
                0,
                "px-mascot-idle-0",
                include_bytes!("../../assets/pixel/mascot_idle_0.png"),
            ),
            (
                MascotState::Idle,
                1,
                "px-mascot-idle-1",
                include_bytes!("../../assets/pixel/mascot_idle_1.png"),
            ),
            (
                MascotState::Prep,
                0,
                "px-mascot-prep-0",
                include_bytes!("../../assets/pixel/mascot_prep_0.png"),
            ),
            (
                MascotState::Prep,
                1,
                "px-mascot-prep-1",
                include_bytes!("../../assets/pixel/mascot_prep_1.png"),
            ),
            (
                MascotState::Live,
                0,
                "px-mascot-live-0",
                include_bytes!("../../assets/pixel/mascot_live_0.png"),
            ),
            (
                MascotState::Live,
                1,
                "px-mascot-live-1",
                include_bytes!("../../assets/pixel/mascot_live_1.png"),
            ),
            (
                MascotState::Empty,
                0,
                "px-mascot-empty-0",
                include_bytes!("../../assets/pixel/mascot_empty_0.png"),
            ),
            (
                MascotState::Empty,
                1,
                "px-mascot-empty-1",
                include_bytes!("../../assets/pixel/mascot_empty_1.png"),
            ),
            (
                MascotState::Warn,
                0,
                "px-mascot-warn-0",
                include_bytes!("../../assets/pixel/mascot_warn_0.png"),
            ),
            (
                MascotState::Warn,
                1,
                "px-mascot-warn-1",
                include_bytes!("../../assets/pixel/mascot_warn_1.png"),
            ),
            (
                MascotState::Update,
                0,
                "px-mascot-update-0",
                include_bytes!("../../assets/pixel/mascot_update_0.png"),
            ),
            (
                MascotState::Update,
                1,
                "px-mascot-update-1",
                include_bytes!("../../assets/pixel/mascot_update_1.png"),
            ),
            (
                MascotState::Ended,
                0,
                "px-mascot-ended-0",
                include_bytes!("../../assets/pixel/mascot_ended_0.png"),
            ),
            (
                MascotState::Ended,
                1,
                "px-mascot-ended-1",
                include_bytes!("../../assets/pixel/mascot_ended_1.png"),
            ),
        ];
        for (state, frame, id, bytes) in mascot_bytes {
            mascot.insert(
                (*state, *frame),
                context.load_texture(*id, decode_png(bytes), TextureOptions::NEAREST),
            );
        }

        Self { logo, dither_tile, icons, mascot }
    }

    pub fn icon(&self, kind: PixelIcon) -> &TextureHandle {
        self.icons.get(&kind).expect("ícone embutido")
    }

    pub fn mascot(&self, state: MascotState, frame: u8) -> &TextureHandle {
        self.mascot.get(&(state, frame % 2)).expect("quadro do mascote embutido")
    }
}

fn decode_png(bytes: &[u8]) -> ColorImage {
    let image = image::load_from_memory(bytes).expect("sprite pixelado embutido").to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, &image)
}

/// Textura sutil de dithering `8×8` em azul-aço transparente para cabeçalhos e painéis.
fn build_dither_tile() -> ColorImage {
    const SIDE: usize = 8;
    let mut pixels = vec![Color32::TRANSPARENT; SIDE * SIDE];
    for y in 0..SIDE {
        for x in 0..SIDE {
            if (x + y) % 2 == 0 {
                pixels[y * SIDE + x] = Color32::from_rgba_unmultiplied(120, 133, 245, 11);
            }
        }
    }
    ColorImage::new([SIDE, SIDE], pixels)
}
