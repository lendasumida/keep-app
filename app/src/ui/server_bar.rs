//! A barra do servidor, no topo da tela principal: a foto e o nome de onde se transmite, a
//! lista para trocar, onde cada servidor de um admin tem a engrenagem das opções.

use eframe::egui::{
    self, Align2, CornerRadius, Popup, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle,
    Ui, WidgetInfo, pos2, vec2,
};

use super::{
    KeepApp, Photo, Stream,
    guilds::{ADD_KEEP, OPTIONS},
    view::FOOTER_MARGIN,
    widgets::{
        ACCENT, ACCENT_GLOW, BORDER_STEEL, COPPER_LIGHT, INK, PIXEL_RADIUS, PIXEL_SHADOW,
        SURFACE_ELEVATED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, body_font, body_text,
        focus_ring, paint_pixel_box, pixel_font,
    },
};

pub(super) const HEIGHT: f32 = 58.0;
/// O centro da coluna de avatares da barra lateral, logo abaixo.
pub(super) const PHOTO_CENTER: f32 = 36.0;
const PHOTO: f32 = 44.0;
/// Onde o nome começa: a largura da barra lateral mais a margem do conteúdo.
pub(super) const NAME_LEFT: f32 = 68.0 + FOOTER_MARGIN.left as f32;
const GEAR: f32 = 32.0;
const ROW: f32 = 38.0;
const LOCKED: &str = "Pare a transmissão para trocar de servidor.";
const LOCKED_ADMIN: &str =
    "Pare a transmissão para trocar de servidor. Clique para as opções do servidor.";

/// A engrenagem em blocos de 2 px, para não borrar ao ampliar; `o` é o miolo de cobre.
const GEAR_PIXELS: [&str; 12] = [
    ".....##.....",
    ".##.####.##.",
    ".##########.",
    "..###..###..",
    ".###....###.",
    "###..oo..###",
    "###..oo..###",
    ".###....###.",
    "..###..###..",
    ".##########.",
    ".##.####.##.",
    ".....##.....",
];

/// Um servidor como a barra o desenha, copiado para a lista poder mudar a escolha.
struct Entry {
    id: String,
    name: String,
    icon: Option<String>,
    admin: bool,
}

/// As iniciais de um servidor sem ícone: até duas, das palavras com maiúscula.
fn initials(name: &str) -> String {
    let firsts =
        || name.split_whitespace().filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    let capitals: String = firsts().filter(|c| !c.is_lowercase()).take(2).collect();
    if !capitals.is_empty() {
        return capitals;
    }
    firsts().next().map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

impl KeepApp {
    /// Os ícones dos servidores onde dá para transmitir, para baixar junto das outras fotos.
    pub(super) fn server_icons(&self) -> Vec<String> {
        self.streamable_guilds().iter().filter_map(|guild| guild.icon_url.clone()).collect()
    }

    pub(super) fn server_bar(&mut self, ui: &mut Ui) {
        self.refresh_guilds(false);
        self.settle_guild();
        let entry = |guild: &keep::server::Guild| Entry {
            id: guild.id.clone(),
            name: guild.name.clone(),
            icon: guild.icon_url.clone(),
            admin: guild.is_admin,
        };
        let current = self.current_guild().map(entry);
        let list: Vec<Entry> = self.streamable_guilds().into_iter().map(entry).collect();
        let idle = matches!(self.stream, Stream::Idle);
        #[cfg(debug_assertions)]
        let idle = idle && !self.preview_live;

        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
        let mark = pos2(rect.right() - f32::from(FOOTER_MARGIN.right) - 6.0, rect.center().y);
        // No ar a lista só abre para quem tem opções a alcançar por ela.
        let options = list.iter().any(|guild| guild.admin);
        let opens = idle || options;

        // Sem lista não há o que escolher: a barra só diz em que pé está.
        let pickable = !list.is_empty() || !idle;
        let (title, color) = match (&current, &self.guilds) {
            (Some(guild), _) => (guild.name.clone(), TEXT_PRIMARY),
            (None, _) if !idle => ("Servidor indisponível".to_owned(), TEXT_SECONDARY),
            (None, None) => ("Consultando os servidores…".to_owned(), TEXT_MUTED),
            (None, Some((_, Err(_)))) => ("Servidores indisponíveis".to_owned(), TEXT_SECONDARY),
            (None, Some((_, Ok(_)))) => ("Nenhum servidor com Keep".to_owned(), TEXT_SECONDARY),
        };
        let sense = if pickable { Sense::click() } else { Sense::hover() };
        let response = ui.interact(rect, ui.scope_id().with("server"), sense);
        if pickable {
            response.widget_info(|| {
                WidgetInfo::labeled(egui::Role::ComboBox, opens && ui.is_enabled(), &title)
            });
        } else {
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &title));
        }
        let popup = Popup::default_response_id(&response);
        let open = opens && Popup::is_id_open(ui.ctx(), popup);
        if pickable && opens && (response.hovered() || open) {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, SURFACE_ELEVATED);
        }

        let photo = Rect::from_center_size(
            pos2(rect.left() + PHOTO_CENTER, rect.center().y),
            vec2(PHOTO, PHOTO),
        );
        let (icon, name) = current
            .as_ref()
            .map_or((None, "?".to_owned()), |guild| (guild.icon.as_deref(), initials(&guild.name)));
        server_photo(ui, photo, self.server_texture(icon), &name, 14.0);

        let left = rect.left() + NAME_LEFT;
        let mut job =
            egui::text::LayoutJob::simple_singleline(title.clone(), body_font(16.0), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(mark.x - 14.0 - left);
        let galley = ui.painter().layout_job(job);
        let elided = galley.elided;
        ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
        focus_ring(ui, &response, rect.shrink(2.0), CornerRadius::same(PIXEL_RADIUS));

        // A lista é outra área, que não se desabilita com a janela.
        if !ui.is_enabled() {
            Popup::close_id(ui.ctx(), popup);
        }
        let current_id = current.as_ref().map(|guild| guild.id.as_str());
        let width = rect.width() - 16.0;
        if !idle {
            paint_lock(ui, mark);
            if options {
                self.server_list(&response, width, &list, current_id, false);
            } else {
                // Uma lista aberta quando a live começou não pode reabrir depois dela.
                Popup::close_id(ui.ctx(), popup);
            }
            let response = if options {
                response.on_hover_cursor(egui::CursorIcon::PointingHand)
            } else {
                response
            };
            if !open {
                response.on_hover_text(if options { LOCKED_ADMIN } else { LOCKED });
            }
        } else if pickable {
            ui.painter().add(egui::Shape::convex_polygon(
                vec![mark + vec2(-5.0, -3.0), mark + vec2(5.0, -3.0), mark + vec2(0.0, 3.0)],
                TEXT_PRIMARY,
                Stroke::NONE,
            ));
            self.server_list(&response, width, &list, current_id, true);
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            if elided && !open {
                response.on_hover_text(title);
            }
        }
    }

    fn server_texture(&self, url: Option<&str>) -> Option<&TextureHandle> {
        match self.photos.get(url?) {
            Some(Photo::Ready(texture)) => Some(texture),
            _ => None,
        }
    }

    /// A lista aberta pela barra. Sem `switching` (no ar), só as engrenagens respondem.
    fn server_list(
        &mut self,
        bar: &Response,
        width: f32,
        list: &[Entry],
        current: Option<&str>,
        switching: bool,
    ) {
        // Com um pedido em andamento, escolher outro o abandonaria.
        let admin = switching
            && self.adding.is_none()
            && matches!(
                &self.guilds,
                Some((_, Ok(found))) if found.guilds.iter().any(|guild| guild.is_admin)
            );
        let (mut chosen, mut options, mut add) = (None, None, false);
        Popup::menu(bar).width(width).show(|ui| {
            ui.set_width(width);
            if !switching {
                ui.label(body_text(LOCKED, 12.0, TEXT_MUTED));
            }
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for guild in list {
                    let selected = current == Some(guild.id.as_str());
                    // Dois servidores podem ter o mesmo nome.
                    ui.push_id(&guild.id, |ui| {
                        let icon = self.server_texture(guild.icon.as_deref());
                        match server_row(ui, guild, icon, selected, switching) {
                            Some(Picked::Server) => chosen = Some(guild.id.clone()),
                            Some(Picked::Options) => options = Some(guild.id.clone()),
                            None => {}
                        }
                    });
                }
            });
            if admin {
                ui.separator();
                let item = format!("+ {ADD_KEEP}");
                add = ui.add(egui::Button::selectable(false, item)).clicked();
            }
        });
        if let Some(id) = chosen {
            // Outro servidor descarta a troca de áudio em edição, a senha da VPS e a
            // consulta da vaga, mesmo que a pessoa volte ao servidor de antes.
            if self.config.guild_id.as_ref() != Some(&id) {
                self.cancel_exclusion();
                self.forget_vps_check();
                self.vps_room_password.clear();
            }
            self.config.guild_id = Some(id);
            self.guild_notice = None;
        }
        if add {
            self.start_adding();
        }
        if let Some(id) = options {
            // Pelo teclado a lista não fecha sozinha antes de a tela trocar.
            Popup::close_id(&bar.ctx, Popup::default_response_id(bar));
            self.open_guild_admin(id);
        }
    }
}

/// A moldura de um servidor, com o ícone ou as iniciais.
fn server_photo(ui: &Ui, rect: Rect, icon: Option<&TextureHandle>, initials: &str, font: f32) {
    let radius = CornerRadius::same(PIXEL_RADIUS);
    ui.painter().rect_filled(rect, radius, INK);
    ui.painter().rect_filled(rect.shrink(1.0), radius, TEXT_MUTED);
    let inner = rect.shrink(3.0);
    match icon {
        Some(texture) => egui::Image::new(texture).paint_at(ui, inner),
        None => {
            ui.painter().rect_filled(inner, CornerRadius::ZERO, ACCENT);
            ui.painter().text(
                inner.center(),
                Align2::CENTER_CENTER,
                initials,
                pixel_font(font),
                TEXT_PRIMARY,
            );
        }
    }
}

/// O que foi clicado numa linha da lista.
enum Picked {
    Server,
    Options,
}

/// Uma linha da lista: o servidor e, para um admin dele, a engrenagem das opções.
fn server_row(
    ui: &mut Ui,
    guild: &Entry,
    icon: Option<&TextureHandle>,
    selected: bool,
    switching: bool,
) -> Option<Picked> {
    let sense = if switching { Sense::click() } else { Sense::hover() };
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
    response.widget_info(|| {
        let enabled = switching && ui.is_enabled();
        WidgetInfo::selected(egui::Role::Button, enabled, selected, &guild.name)
    });
    if selected || (switching && response.hovered()) {
        let fill = if selected { ACCENT } else { SURFACE_ELEVATED };
        ui.painter().rect_filled(row, CornerRadius::same(PIXEL_RADIUS), fill);
    }
    let photo = Rect::from_center_size(pos2(row.left() + 19.0, row.center().y), vec2(30.0, 30.0));
    server_photo(ui, photo, icon, &initials(&guild.name), 11.0);
    let left = row.left() + 46.0;
    let mut job =
        egui::text::LayoutJob::simple_singleline(guild.name.clone(), body_font(14.0), TEXT_PRIMARY);
    let right = row.right() - if guild.admin { GEAR + 14.0 } else { 8.0 };
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(pos2(left, row.center().y - galley.size().y / 2.0), galley, TEXT_PRIMARY);
    focus_ring(ui, &response, row, CornerRadius::same(PIXEL_RADIUS));
    reveal_focus(ui, &response);
    let clicked = response.clicked();
    if elided {
        response.on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(&guild.name);
        });
    }
    // Depois da linha: o clique na engrenagem é dela, e não troca de servidor.
    if guild.admin {
        let center = pos2(row.right() - GEAR / 2.0 - 4.0, row.center().y);
        let area = Rect::from_center_size(center, vec2(GEAR, GEAR));
        let gear = gear_button(ui, area, &guild.name);
        reveal_focus(ui, &gear);
        if gear.clicked() {
            return Some(Picked::Options);
        }
    }
    clicked.then_some(Picked::Server)
}

/// Rola a lista até o que acabou de receber o foco do teclado. As setas resolvem o foco no
/// fim do quadro, depois de `gained_focus`: por isso a comparação com o anterior.
fn reveal_focus(ui: &Ui, response: &Response) {
    if !response.has_focus() {
        return;
    }
    let key = egui::Id::unique("server-list-focus");
    let last = ui.data(|data| data.get_temp::<egui::Id>(key));
    if last != Some(response.id) || response.gained_focus() {
        response.scroll_to_me(None);
        ui.data_mut(|data| data.insert_temp(key, response.id));
    }
}

/// Cadeado de pixels: não dá para trocar de servidor no ar.
fn paint_lock(ui: &Ui, center: egui::Pos2) {
    let shackle = Rect::from_center_size(center - vec2(0.0, 4.0), vec2(8.0, 10.0));
    let stroke = Stroke::new(2.0, TEXT_MUTED);
    ui.painter().rect_stroke(shackle, CornerRadius::ZERO, stroke, StrokeKind::Middle);
    let body = Rect::from_center_size(center + vec2(0.0, 3.0), vec2(14.0, 10.0));
    ui.painter().rect_filled(body, CornerRadius::ZERO, TEXT_MUTED);
}

/// O botão em relevo das opções do servidor; afunda enquanto apertado.
fn gear_button(ui: &mut Ui, area: Rect, server: &str) -> Response {
    let response = ui.interact(area, ui.scope_id().with("options"), Sense::click());
    response.widget_info(|| {
        // Uma engrenagem por servidor: o nome diz de qual é.
        let name = format!("{OPTIONS}: {server}");
        WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
    });
    let hot = response.hovered() || response.has_focus();
    let pressed = response.is_pointer_button_down_on();
    let face = area.translate(vec2(0.0, if pressed { 2.0 } else { 0.0 }));
    let (fill, light, ink) = if hot {
        (ACCENT, ACCENT_GLOW, TEXT_PRIMARY)
    } else {
        (SURFACE_ELEVATED, BORDER_STEEL, TEXT_SECONDARY)
    };
    let shadow = (!pressed).then_some(PIXEL_SHADOW);
    paint_pixel_box(ui, face, fill, INK, Some(light), shadow, None);
    focus_ring(ui, &response, face, CornerRadius::same(PIXEL_RADIUS));
    let origin = face.center() - vec2(12.0, 12.0);
    for (y, row) in GEAR_PIXELS.iter().enumerate() {
        for (x, cell) in row.chars().enumerate() {
            let color = match cell {
                '#' => ink,
                'o' => COPPER_LIGHT,
                _ => continue,
            };
            let at = origin + vec2(x as f32 * 2.0, y as f32 * 2.0);
            let block = Rect::from_min_size(at, vec2(2.0, 2.0));
            ui.painter().rect_filled(block, CornerRadius::ZERO, color);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(OPTIONS)
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_come_from_the_capitalized_words() {
        assert_eq!(initials("Havaiana com Prego"), "HP");
        assert_eq!(initials("🔥 Clan Top Show"), "CT");
        assert_eq!(initials("galera do fundão"), "G");
        assert_eq!(initials("100 Noção"), "1N");
        assert_eq!(initials("***"), "?");
    }
}
