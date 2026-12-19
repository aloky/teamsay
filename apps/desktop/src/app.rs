//! Main window (PRD §6) with demo data.

use eframe::egui::{
    self, Align, CentralPanel, Color32, Frame, Key, Layout, Margin, Panel, RichText, ScrollArea,
    Ui, vec2,
};
use egui_phosphor::fill as icon;

use crate::theme::{bold, c, icon as icon_font, regular, semibold, size};
use crate::widgets::{self, glyph, secondary, title};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Owner,
    Admin,
    Moderator,
    Member,
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Self::Owner => "Владелец",
            Self::Admin => "Администратор",
            Self::Moderator => "Модератор",
            Self::Member => "Участник",
        }
    }

    /// Badge glyph and colour, if the role has one.
    fn badge(self) -> Option<(&'static str, Color32)> {
        match self {
            Self::Owner => Some((icon::CROWN, c::ORANGE)),
            Self::Admin => Some((icon::SHIELD_CHECK, c::BLUE)),
            Self::Moderator => Some((icon::SHIELD_CHECK, c::GREEN)),
            Self::Member => None,
        }
    }
}

struct User {
    name: String,
    role: Role,
    muted: bool,
    deafened: bool,
    /// Demo: phase of the simulated speech pattern.
    phase: f64,
    volume: u8,
    me: bool,
}

struct Channel {
    name: String,
    locked: bool,
    users: Vec<User>,
}

pub struct App {
    server: String,
    channels: Vec<Channel>,
    joined: usize,
    muted: bool,
    deafened: bool,
    ptt_key: &'static str,
}

fn user(name: &str, role: Role, phase: f64) -> User {
    User {
        name: name.into(),
        role,
        muted: false,
        deafened: false,
        phase,
        volume: 100,
        me: false,
    }
}

impl App {
    pub fn demo() -> Self {
        let mut me = user("Вы", Role::Admin, 0.0);
        me.me = true;
        let mut sleepy = user("Тимур", Role::Member, 0.0);
        sleepy.deafened = true;
        let mut quiet = user("Айгерим", Role::Member, 3.0);
        quiet.muted = true;
        let mut loud = user("Нурлан", Role::Moderator, 1.3);
        loud.volume = 80;
        Self {
            server: "Северный ветер".into(),
            channels: vec![
                Channel {
                    name: "Лобби".into(),
                    locked: false,
                    users: vec![
                        user("Данияр", Role::Member, 2.1),
                        user("Жанна", Role::Member, 4.0),
                    ],
                },
                Channel {
                    name: "Рейд".into(),
                    locked: false,
                    users: vec![
                        me,
                        user("Алихан", Role::Owner, 0.4),
                        loud,
                        quiet,
                        user("Ерлан", Role::Member, 2.6),
                    ],
                },
                Channel {
                    name: "Тактика".into(),
                    locked: true,
                    users: vec![],
                },
                Channel {
                    name: "AFK".into(),
                    locked: false,
                    users: vec![sleepy],
                },
            ],
            joined: 1,
            muted: false,
            deafened: false,
            ptt_key: "CapsLock",
        }
    }

    fn join(&mut self, target: usize) {
        if target == self.joined {
            return;
        }
        let from = &mut self.channels[self.joined].users;
        if let Some(pos) = from.iter().position(|u| u.me) {
            let me = from.remove(pos);
            self.channels[target].users.insert(0, me);
            self.joined = target;
        }
    }
}

/// Demo speech pattern: each user talks in bursts.
fn speaking(u: &User, t: f64, transmitting: bool) -> bool {
    if u.me {
        return transmitting;
    }
    !u.muted
        && !u.deafened
        && ((t * 0.9 + u.phase).sin() + (t * 2.3 + u.phase * 2.0).sin() * 0.4) > 0.9
}

fn people(n: usize) -> String {
    let word = match (n % 10, n % 100) {
        (1, r) if r != 11 => "участник",
        (2..=4, r) if !(12..=14).contains(&r) => "участника",
        _ => "участников",
    };
    format!("{n} {word}")
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let t = ui.input(|i| i.time);
        // Demo PTT: hold Space while the window is focused, or press the PTT button.
        let key_down = ui.input(|i| i.key_down(Key::Space));
        let ptt_id = ui.scope_id().with("ptt");
        let button_down = ui
            .ctx()
            .read_response(ptt_id)
            .is_some_and(|r| r.is_pointer_button_down_on());
        let transmitting = (key_down || button_down) && !self.muted;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));

        self.top_bar(ui);
        self.control_bar(ui, transmitting, ptt_id);
        self.channel_panel(ui, t, transmitting);
        CentralPanel::no_frame()
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: 0,
                right: size::PAGE as i8,
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    self.channel_view(ui, t, transmitting);
                });
            });
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut Ui) {
        Panel::top("top")
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: 20,
                right: size::PAGE as i8,
                top: 14,
                bottom: 10,
            }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(secondary("Сервер"));
                        ui.label(
                            RichText::new(&self.server)
                                .font(bold(30.0))
                                .color(c::TEXT_STRONG),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        widgets::round_button(ui, icon::DOTS_THREE, size::ROUND_BUTTON + 6.0)
                            .on_hover_text("Настройки");
                        widgets::round_button(ui, icon::BOOKMARK_SIMPLE, size::ROUND_BUTTON + 6.0)
                            .on_hover_text("Закладки");
                        ui.add_space(6.0);
                        widgets::pill(ui, icon::CIRCLE, c::GREEN, "Подключено · 24 мс")
                            .on_hover_text("QUIC · TLS 1.3 · сертификат подтверждён");
                    });
                });
            });
    }

    fn control_bar(&mut self, ui: &mut Ui, transmitting: bool, ptt_id: egui::Id) {
        Panel::bottom("controls")
            .resizable(false)
            .exact_size(90.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(c::BG)
                    .inner_margin(Margin::symmetric(size::PAGE as i8, 12)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Floating bar with toggles, as novo-auto's tab bar.
                    Frame::new()
                        .fill(c::NAV)
                        .corner_radius(30)
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let mic = if self.muted {
                                    icon::MICROPHONE_SLASH
                                } else {
                                    icon::MICROPHONE
                                };
                                if bar_item(
                                    ui,
                                    mic,
                                    if self.muted {
                                        "Выключен"
                                    } else {
                                        "Микрофон"
                                    },
                                    self.muted,
                                )
                                .clicked()
                                {
                                    self.muted = !self.muted;
                                }
                                let hp = if self.deafened {
                                    icon::SPEAKER_SLASH
                                } else {
                                    icon::HEADPHONES
                                };
                                if bar_item(
                                    ui,
                                    hp,
                                    if self.deafened {
                                        "Без звука"
                                    } else {
                                        "Звук"
                                    },
                                    self.deafened,
                                )
                                .clicked()
                                {
                                    self.deafened = !self.deafened;
                                }
                                bar_item(ui, icon::GEAR_SIX, "Настройки", false);
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let d = 60.0;
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(d, d), egui::Sense::click_and_drag());
                        let resp = ui
                            .interact(rect, ptt_id, egui::Sense::click_and_drag())
                            .union(resp);
                        let p = ui.painter();
                        let (fill, fg) = if transmitting {
                            (c::ACCENT, c::ON_ACCENT)
                        } else if resp.hovered() {
                            (c::RAISED, c::TEXT_STRONG)
                        } else {
                            (c::NAV, c::TEXT_STRONG)
                        };
                        p.circle_filled(rect.center(), d / 2.0, fill);
                        if transmitting {
                            p.circle_stroke(
                                rect.center(),
                                d / 2.0 + 4.0,
                                egui::Stroke::new(2.0, c::ACCENT.gamma_multiply(0.4)),
                            );
                        }
                        p.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::MICROPHONE,
                            icon_font(icon::MICROPHONE, 26.0),
                            fg,
                        );
                        ui.add_space(10.0);
                        ui.with_layout(Layout::top_down(Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add_space(10.0);
                            if self.muted {
                                ui.label(
                                    RichText::new("Микрофон выключен")
                                        .font(semibold(14.0))
                                        .color(c::RED),
                                );
                            } else if transmitting {
                                ui.label(
                                    RichText::new("Говорите")
                                        .font(semibold(14.0))
                                        .color(c::ACCENT_TEXT),
                                );
                            } else {
                                ui.label(title("Push-to-talk"));
                            }
                            ui.label(secondary(&format!(
                                "Удерживайте {} или Пробел",
                                self.ptt_key
                            )));
                        });
                    });
                });
            });
    }

    fn channel_panel(&mut self, ui: &mut Ui, t: f64, transmitting: bool) {
        let mut join = None;
        Panel::left("channels")
            .resizable(false)
            .exact_size(350.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: size::PAGE as i8,
                right: 6,
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    widgets::section(
                        ui,
                        icon::SPEAKER_HIGH,
                        c::ACCENT,
                        "Каналы",
                        |ui| {
                            widgets::round_button(ui, icon::PLUS, 32.0)
                                .on_hover_text("Создать канал");
                        },
                        |ui| {
                            for (i, ch) in self.channels.iter().enumerate() {
                                let joined = i == self.joined;
                                let (fill, hover) = if joined {
                                    (c::ACCENT_TINT, c::ACCENT_TINT)
                                } else {
                                    (c::ROW, c::RAISED)
                                };
                                let resp =
                                    widgets::card(ui, fill, Some(hover), Margin::same(10), |ui| {
                                        ui.horizontal(|ui| {
                                            let (g, gc, cc) = match (joined, ch.locked) {
                                                (true, _) => (
                                                    icon::SPEAKER_HIGH,
                                                    c::ACCENT,
                                                    c::ACCENT_CIRCLE,
                                                ),
                                                (false, true) => {
                                                    (icon::LOCK_SIMPLE, c::ORANGE, c::ORANGE_CIRCLE)
                                                }
                                                (false, false) => {
                                                    (icon::SPEAKER_HIGH, c::GREY, c::GREY_CIRCLE)
                                                }
                                            };
                                            widgets::icon_circle(ui, g, gc, cc, size::ICON_CIRCLE);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                ui.label(title(&ch.name));
                                                let sub = if ch.users.is_empty() {
                                                    "пусто".to_string()
                                                } else {
                                                    people(ch.users.len())
                                                };
                                                ui.label(secondary(&sub));
                                            });
                                        });
                                        if !ch.users.is_empty() {
                                            ui.add_space(4.0);
                                            for u in &ch.users {
                                                user_line(ui, u, speaking(u, t, transmitting));
                                            }
                                        }
                                    });
                                if resp.double_clicked() || (resp.clicked() && !joined) {
                                    join = Some(i);
                                }
                            }
                        },
                    );
                    ui.add_space(size::SECTION_GAP);
                });
            });
        if let Some(i) = join {
            self.join(i);
        }
    }

    fn channel_view(&mut self, ui: &mut Ui, t: f64, transmitting: bool) {
        let ch = &self.channels[self.joined];
        let talking = ch
            .users
            .iter()
            .filter(|u| speaking(u, t, transmitting))
            .count();

        widgets::section(
            ui,
            icon::SPEAKER_HIGH,
            c::ACCENT,
            &ch.name,
            |ui| {
                widgets::pill(ui, icon::WAVEFORM, c::TEXT_SECONDARY, "Opus · 32 кбит/с");
            },
            |ui| {
                widgets::hero(
                    ui,
                    "Сейчас в канале",
                    &ch.users.len().to_string(),
                    &format!(" · говорят {talking}"),
                );
                ui.add_space(2.0);
                ui.columns(3, |cols| {
                    widgets::tile(&mut cols[0], "24 мс", icon::WIFI_HIGH, c::GREEN, "Пинг");
                    widgets::tile(&mut cols[1], "0 %", icon::CHART_BAR, c::BLUE, "Потери");
                    widgets::tile(&mut cols[2], "40 мс", icon::CLOCK, c::ORANGE, "Буфер");
                });
            },
        );
        ui.add_space(size::SECTION_GAP);

        Frame::new()
            .fill(c::SECTION)
            .corner_radius(size::SECTION_RADIUS)
            .inner_margin(Margin::same(size::SECTION_PAD))
            .show(ui, |ui| {
                ui.columns(2, |cols| {
                    tinted_card(
                        &mut cols[0],
                        c::GREEN_CARD,
                        icon::GAUGE,
                        c::GREEN,
                        c::GREEN_CIRCLE,
                        "Качество связи",
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Отлично")
                                        .font(semibold(26.0))
                                        .color(c::TEXT_STRONG),
                                );
                                widgets::chip(ui, "p95 31 мс", c::GREEN, c::GREEN_CHIP);
                            });
                            ui.horizontal(|ui| {
                                ui.label(glyph(icon::LIGHTNING, 14.0, c::GREEN));
                                ui.label(secondary("QUIC · TLS 1.3 · UDP 7443"));
                            });
                        },
                    );
                    tinted_card(
                        &mut cols[1],
                        c::BLUE_CARD,
                        icon::WAVEFORM,
                        c::BLUE,
                        c::BLUE_CIRCLE,
                        "Голос",
                        |ui| {
                            ui.label(
                                RichText::new("Opus, 20 мс")
                                    .font(semibold(22.0))
                                    .color(c::TEXT_STRONG),
                            );
                            ui.horizontal(|ui| {
                                ui.label(glyph(icon::CLOCK, 14.0, c::BLUE));
                                ui.label(secondary("буфер 40 из 120 мс"));
                            });
                            widgets::progress(ui, 40.0 / 120.0, c::BLUE, c::BLUE_TRACK);
                        },
                    );
                });
            });
        ui.add_space(size::SECTION_GAP);

        widgets::section(
            ui,
            icon::USERS,
            c::BLUE,
            "Участники",
            |ui| {
                widgets::pill(ui, icon::CARET_DOWN, c::TEXT_SECONDARY, "По активности");
            },
            |ui| {
                for u in &self.channels[self.joined].users {
                    let talking = speaking(u, t, transmitting);
                    widgets::card(
                        ui,
                        c::ROW,
                        Some(c::RAISED),
                        Margin::symmetric(12, 10),
                        |ui| {
                            ui.horizontal(|ui| {
                                let (fg, bg) = avatar_colors(u);
                                widgets::avatar(ui, &u.name, fg, bg, 40.0, talking);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.horizontal(|ui| {
                                        ui.label(title(&u.name));
                                        if let Some((g, col)) = u.role.badge() {
                                            ui.label(glyph(g, 14.0, col));
                                        }
                                    });
                                    let status = if u.deafened {
                                        "звук выключен"
                                    } else if u.muted {
                                        "микрофон выключен"
                                    } else if talking {
                                        "говорит"
                                    } else {
                                        u.role.label()
                                    };
                                    let color = if u.muted || u.deafened {
                                        c::RED
                                    } else if talking {
                                        c::GREEN
                                    } else {
                                        c::TEXT_SECONDARY
                                    };
                                    ui.label(
                                        RichText::new(status).font(regular(13.0)).color(color),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !u.me {
                                        ui.label(
                                            RichText::new(format!("{} %", u.volume))
                                                .font(semibold(17.0))
                                                .color(c::TEXT),
                                        );
                                        ui.label(glyph(
                                            icon::SPEAKER_HIGH,
                                            15.0,
                                            c::TEXT_SECONDARY,
                                        ));
                                    }
                                });
                            });
                        },
                    );
                }
            },
        );
        ui.add_space(size::SECTION_GAP);
    }
}

fn avatar_colors(u: &User) -> (Color32, Color32) {
    match u.role {
        Role::Owner => (c::ORANGE, c::ORANGE_CIRCLE),
        Role::Admin => (c::ACCENT, c::ACCENT_CIRCLE),
        Role::Moderator => (c::GREEN, c::GREEN_CIRCLE),
        Role::Member => (c::BLUE, c::BLUE_CIRCLE),
    }
}

/// Participant line nested in a channel row.
fn user_line(ui: &mut Ui, u: &User, talking: bool) {
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        let (fg, bg) = avatar_colors(u);
        widgets::avatar(ui, &u.name, fg, bg, 24.0, talking);
        let name = RichText::new(&u.name).font(if u.me { semibold(14.0) } else { regular(14.0) });
        ui.label(if talking {
            name.color(c::TEXT_STRONG)
        } else {
            name.color(c::TEXT)
        });
        if let Some((g, col)) = u.role.badge() {
            ui.label(glyph(g, 12.0, col));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(4.0);
            if u.deafened {
                ui.label(glyph(icon::SPEAKER_SLASH, 14.0, c::RED));
            }
            if u.muted {
                ui.label(glyph(icon::MICROPHONE_SLASH, 14.0, c::RED));
            }
            if talking {
                ui.label(glyph(icon::WAVEFORM, 14.0, c::GREEN));
            }
        });
    });
}

/// Item of the bottom control bar; `alert` paints it red (muted/deafened).
fn bar_item(ui: &mut Ui, g: &str, label: &str, alert: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(96.0, 54.0), egui::Sense::click());
    let (fill, fg, text) = match (alert, resp.hovered()) {
        (true, _) => (c::RED_CIRCLE, c::RED, c::RED),
        (false, true) => (c::RAISED, c::TEXT_STRONG, c::TEXT),
        (false, false) => (Color32::TRANSPARENT, c::TEXT_STRONG, c::TEXT),
    };
    let p = ui.painter();
    p.rect_filled(rect, 24, fill);
    let top = rect.center_top();
    p.text(
        top + vec2(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        g,
        icon_font(g, 21.0),
        fg,
    );
    p.text(
        top + vec2(0.0, 41.0),
        egui::Align2::CENTER_CENTER,
        label,
        semibold(12.0),
        text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Green/blue tinted card as in novo-auto's "Пробег" / "Следующее ТО".
fn tinted_card(
    ui: &mut Ui,
    fill: Color32,
    g: &str,
    glyph_color: Color32,
    circle: Color32,
    heading: &str,
    body: impl FnOnce(&mut Ui),
) {
    Frame::new()
        .fill(fill)
        .corner_radius(size::ROW_RADIUS + 2)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::icon_circle(ui, g, glyph_color, circle, size::ICON_CIRCLE);
                ui.label(
                    RichText::new(heading)
                        .font(semibold(16.0))
                        .color(c::TEXT_STRONG),
                );
            });
            ui.add_space(10.0);
            body(ui);
        });
}

#[cfg(test)]
mod tests {
    use super::people;

    #[test]
    fn russian_plurals() {
        for (n, word) in [
            (1, "участник"),
            (2, "участника"),
            (4, "участника"),
            (5, "участников"),
            (11, "участников"),
            (12, "участников"),
            (21, "участник"),
            (22, "участника"),
            (111, "участников"),
        ] {
            assert_eq!(people(n), format!("{n} {word}"));
        }
    }
}
