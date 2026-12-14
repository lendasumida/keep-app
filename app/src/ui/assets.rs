//! Cache centralizada de sprites em pixel art e logotipo oficial.
//! Todas as texturas pixel art usam filtragem `NEAREST` para manter bordas nítidas.

use std::collections::HashMap;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelIcon {
    KeepBadge,
    KeepDogBack,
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

pub struct PixelAssets {
    pub logo: TextureHandle,
    icons: HashMap<PixelIcon, TextureHandle>,
}

impl PixelAssets {
    pub fn load(context: &egui::Context) -> Self {
        let logo = context.load_texture(
            "pixel-logo",
            decode_png(include_bytes!("../../assets/pixel/logo.png")),
            TextureOptions::NEAREST,
        );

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
        let mut icons = HashMap::with_capacity(1 + icon_bytes.len());
        for (kind, id, bytes) in icon_bytes {
            icons.insert(
                *kind,
                context.load_texture(*id, decode_png(bytes), TextureOptions::NEAREST),
            );
        }
        icons.insert(
            PixelIcon::KeepDogBack,
            context.load_texture("px-keep-dog-back", dog_from_behind(), TextureOptions::NEAREST),
        );

        Self { logo, icons }
    }

    pub fn icon(&self, kind: PixelIcon) -> &TextureHandle {
        self.icons.get(&kind).expect("ícone embutido")
    }
}

fn decode_png(bytes: &[u8]) -> ColorImage {
    let image = image::load_from_memory(bytes).expect("sprite pixelado embutido").to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, &image)
}

/// Chapéu de GRIDS[32], em design/pixel/icon.mjs.
const DOG_HAT: [&str; 10] = [
    "..........KKKKKKKKKKKK..........",
    ".........KccCCCCCCBBBBK.........",
    "........KcccCCCCCCCBBBBK........",
    "........KccCCCCCCCCCBBBK........",
    "...Kc...KKKKKKKKKKKKKKKK...cK...",
    "..KBcc..KKKKKKKKKKKKKKKK..ccBK..",
    "KBBBccccCCCCCCCCCCCCCCCCccccBBBK",
    "KBBBccCCCCCCCCCCCCCCCCCCCCccBBBK",
    "..KbbbBBBBBBBBBBBBBBBBBBBBbbbK..",
    "...KbbbbbbbbbbbbbbbbbbbbbbbbK...",
];

/// Cada linha guarda a metade esquerda do corpo; a direita é o espelho.
const DOG_BODY: [&str; 26] = [
    "..Kfffffffffffff",
    ".KfFFFFFFFFFFFFF",
    "KFFFFFFFFFFFFFFF",
    "KFFFFFFFFFFFFFFF",
    "KffFFFFFFFFFFFFF",
    "KffFFFFFFFFFFFFF",
    ".KffFFFFFFFFFFFF",
    "..KKKKKKKKKKKKKK",
    "....KRRRRRRRRRRR",
    "....KRrRRRrRRKRq",
    "...KFFKKKKKKKRqq",
    "..KFFFFFFFFFKRKK",
    ".KFFFFFFFFFFFKFF",
    ".KFFFFFFFFFFFFKf",
    "KFFFFwwwwFFFFKwK",
    "KFFwwwwwwwwFFKww",
    "KFwwwwwwwwwwFKww",
    "KFwwwwwwwwwwfKfw",
    "KFFwwwwwwwwffKKf",
    "KfFFwwwwwwffffKK",
    "KffFFFFfffffKKff",
    ".KffffffffffKfff",
    "..KffffffKKKKKKK",
    "..KFFFFFFK......",
    "..KfFFFFfK......",
    "..KKKKKKKK......",
];

fn dog_from_behind() -> ColorImage {
    let mut image = ColorImage::filled([32, 36], Color32::TRANSPARENT);
    for (y, row) in DOG_HAT.iter().chain(&DOG_BODY).enumerate() {
        let row = row.as_bytes();
        for x in 0..32 {
            let column = if x < row.len() { x } else { 31 - x };
            image[(x, y)] = match row[column] {
                b'K' => Color32::from_rgb(0x16, 0x13, 0x17),
                b'F' => Color32::from_rgb(0xEA, 0xB5, 0x6E),
                b'f' => Color32::from_rgb(0xC9, 0x8A, 0x4B),
                b'w' => Color32::from_rgb(0xF7, 0xE1, 0xB5),
                b'R' => Color32::from_rgb(0x9C, 0x23, 0x32),
                b'q' => Color32::from_rgb(0x5E, 0x16, 0x22),
                b'r' => Color32::from_rgb(0xF0, 0xD7, 0xA1),
                b'C' => Color32::from_rgb(0xBD, 0x7A, 0x48),
                b'c' => Color32::from_rgb(0xE6, 0xA8, 0x73),
                b'B' => Color32::from_rgb(0x95, 0x55, 0x30),
                b'b' => Color32::from_rgb(0x5E, 0x31, 0x18),
                _ => Color32::TRANSPARENT,
            };
        }
    }
    image
}
