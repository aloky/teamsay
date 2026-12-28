//! Drawing: a phone-like window with one screen at a time (`docs/design.md`).
//!
//! Without a connection: the saved servers or the form for a new one. Connected: the
//! channels with their people or the chat, and the microphone below. Everything else is in
//! sheets that slide over the lower part.

use std::time::Duration;

use egui::{
    self, Align, Align2, CentralPanel, Color32, Frame, Key, Layout, Margin, Panel, RichText,
    ScrollArea, TextEdit, Ui, vec2,
};

use super::*;
use crate::icon;
use crate::invite::Invite;
use crate::motion::{Faces, entering};
use crate::reel::Reel;
use crate::theme::{c, regular, semibold, size};
use crate::widgets::{
    self, Answer, Head, Mood, Tone, avatar, caption, enter_pressed, field, group, hint, inset,
    menu_row, page_row, primary_button, question, round_button, row, secondary, secondary_button,
    sheet, title, value_row,
};

const HEADER_BUTTON: f32 = 34.0;
/// Width of the window's edge that changes its size.
const EDGE: f32 = 5.0;

impl App {
    /// Draws one frame into the window's root `Ui`.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.poll();
        self.frame_bar(ui);
        let mut act = Vec::new();
        let enter = entering(ui.ctx(), self.screen());
        match &self.conn {
            Conn::Online(o) => {
                self.header(ui, o, &mut act);
                if !self.chat_open {
                    self.voice_bar(ui, o, enter.1, &mut act);
                }
                self.show_toasts(ui);
                if self.chat_open {
                    self.chat(ui, enter, &mut act);
                } else {
                    page(ui, enter, |ui| self.channels(ui, o, &mut act));
                }
            }
            _ => self.start_screen(ui, enter, &mut act),
        }
        self.sheet(ui, &mut act);
        self.lobbies_drawn();
        self.actions.extend(act);
        self.settings_dialog(ui);
        self.closing_dialog(ui);
        self.cert_changed_dialog(ui);
        self.list_dialog(ui);
        self.admin_dialog(ui);
        self.invite_dialog(ui);
        self.key_dialog(ui);
        self.copy_key_dialog(ui);
        self.run_actions();
        if let Some(text) = self.clipboard.take() {
            ui.ctx().copy_text(text);
        }
        self.window_edges(ui);
    }

    /// Screens in the order in which one gets to them.
    fn screen(&self) -> u8 {
        match &self.conn {
            Conn::Online(_) if self.chat_open => 3,
            Conn::Online(_) => 2,
            _ if self.connect.open || self.cfg.bookmarks.is_empty() => 1,
            _ => 0,
        }
    }

    // ----- the window itself -----

    /// Our own title bar: moves the window, hides, enlarges and closes it.
    fn frame_bar(&mut self, ui: &mut Ui) {
        let mut asked = None;
        Panel::top("frame")
            .resizable(false)
            .exact_size(48.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG))
            .show(ui, |ui| {
                let all = ui.max_rect();
                let grip = ui.interact(
                    all,
                    ui.scope_id().with("grip"),
                    egui::Sense::click_and_drag(),
                );
                if grip.drag_started() {
                    asked = Some(WindowRequest::Move);
                } else if grip.double_clicked() {
                    asked = Some(WindowRequest::Enlarge);
                }
                let line = all.shrink2(vec2(f32::from(size::PAGE), 0.0));
                let child = egui::UiBuilder::new()
                    .max_rect(line)
                    .layout(Layout::right_to_left(Align::Center));
                ui.scope_builder(child, |ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    // Text must not take the drags meant for the bar.
                    ui.style_mut().interaction.selectable_labels = false;
                    let enlarge = if self.enlarged {
                        tr("Restore", "Вернуть размер")
                    } else {
                        tr("Enlarge", "Увеличить")
                    };
                    let buttons = [
                        (
                            icon::MINUS,
                            if self.cfg.minimize_to_tray {
                                tr("Hide to the tray", "Скрыть в трей")
                            } else {
                                tr("Minimize", "Свернуть")
                            },
                        ),
                        (icon::SQUARE, enlarge),
                        (
                            icon::X,
                            if self.cfg.close_to_tray {
                                tr(
                                    "Close the window, TeamSay keeps running",
                                    "Закрыть окно, TeamSay останется работать",
                                )
                            } else {
                                tr("Quit TeamSay", "Закрыть TeamSay")
                            },
                        ),
                    ];
                    let requests = [
                        WindowRequest::Hide,
                        WindowRequest::Enlarge,
                        WindowRequest::Close,
                    ];
                    if let Some(i) = widgets::button_group(ui, &buttons, 2) {
                        asked = Some(requests[i]);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_space(4.0);
                        widgets::logo(ui, 18.0);
                        ui.label(RichText::new("TeamSay").font(semibold(12.0)).color(c::GREY));
                    });
                });
            });
        self.window_requests.extend(asked);
    }

    /// Without the system's frame the edges change the size here.
    fn window_edges(&mut self, ui: &Ui) {
        if self.enlarged || cfg!(target_os = "macos") {
            return;
        }
        let all = ui.ctx().content_rect();
        let Some(at) = ui.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let side =
            |from: f32, to: f32, at: f32| i8::from(at > to - EDGE) - i8::from(at < from + EDGE);
        let (x, y) = (
            side(all.left(), all.right(), at.x),
            side(all.top(), all.bottom(), at.y),
        );
        use egui::CursorIcon as C;
        let cursor = match (x, y) {
            (0, 0) => return,
            (0, _) => C::ResizeVertical,
            (_, 0) => C::ResizeHorizontal,
            _ if x == y => C::ResizeNwSe,
            _ => C::ResizeNeSw,
        };
        ui.ctx().set_cursor_icon(cursor);
        if ui.input(|i| i.pointer.primary_pressed()) {
            // Not a click on, or a drag of, what is under the edge.
            self.window_requests.clear();
            self.window_requests.push(WindowRequest::Resize { x, y });
        }
    }

    // ----- connected -----

    fn header(&self, ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        let (color, status) = if let Some(attempt) = o.reconnecting {
            (
                c::ORANGE,
                tf!(
                    "Reconnecting, attempt {attempt}",
                    "Переподключение, попытка {attempt}"; attempt),
            )
        } else {
            (
                c::GREEN,
                tf!(
                    "{} online · {} ms",
                    "{} в сети · {} мс",
                    o.users.len(),
                    self.live.ping
                ),
            )
        };
        bar(ui, |ui| {
            if self.chat_open {
                if round_button(ui, icon::CARET_LEFT, HEADER_BUTTON, Tone::Soft)
                    .on_hover_text(tr("Back to channels", "К каналам"))
                    .clicked()
                    || (self.no_sheet() && ui.input(|i| i.key_pressed(Key::Escape)))
                {
                    act.push(Action::ShowChat(false));
                }
            } else {
                ui.add_space(4.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.own_button(ui, act);
                let r = round_button(ui, icon::DOTS_THREE, HEADER_BUTTON, Tone::Soft);
                if self.server_update_waits() {
                    widgets::news_dot(ui, r.rect.right_top() + vec2(-7.0, 9.0));
                }
                if r.on_hover_text(tr("Server", "Сервер")).clicked() {
                    act.push(Action::Open(Sheet::Main));
                }
                if round_button(ui, icon::SIGN_OUT, HEADER_BUTTON, Tone::Leave)
                    .on_hover_text(tr("Disconnect from the server", "Отключиться от сервера"))
                    .clicked()
                {
                    act.push(Action::Disconnect);
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(RichText::new(&o.server_name).font(semibold(17.0)))
                            .truncate(),
                    );
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (dot, _) =
                            ui.allocate_exact_size(vec2(7.0, 16.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, color);
                        ui.add(egui::Label::new(secondary(&status)).truncate());
                    });
                });
            });
        });
    }

    /// The user and the app, connected or not.
    fn own_button(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        let r = round_button(ui, icon::GEAR_SIX, HEADER_BUTTON, Tone::Soft);
        if self.update_waits() {
            widgets::news_dot(ui, r.rect.right_top() + vec2(-7.0, 9.0));
        }
        if r.on_hover_text(own_heading()).clicked() {
            act.push(Action::Open(Sheet::Own));
        }
    }

    /// The rooms: the one we are in is open, the others are doors to it.
    fn channels(&self, ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        let mut faces = Faces::new();
        let columns = widgets::columns(ui);
        let list = ui.max_rect();
        for ch in &o.channels {
            let users: Vec<&User> = o.users.values().filter(|u| u.channel == ch.id).collect();
            let mine = ch.id == o.my_channel();
            let r = ui.push_id(("channel", ch.id), |ui| {
                widgets::room(ui, mine, users.len().div_ceil(columns), |ui, open| {
                    // The people are where the room is going, not where it comes from.
                    let faces = (open == mine).then_some(&mut faces);
                    if open {
                        self.room(ui, o, ch, &users, faces, act);
                    } else {
                        self.door(ui, o, ch, &users, faces);
                    }
                })
            });
            if mine {
                continue;
            }
            let r = r.inner.on_hover_text(tr(
                "Join. Right-click for more",
                "Войти. Правая кнопка — ещё",
            ));
            if r.clicked() {
                act.push(Action::Join(ch.id));
            } else if r.secondary_clicked() {
                act.push(Action::Open(Sheet::Channel(ch.id)));
            }
        }
        faces.draw(ui, list);
        if o.users.len() == 1 && o.reconnecting.is_none() {
            ui.add_space(6.0);
            if primary_button(ui, tr("Invite friends", "Пригласить друзей")).clicked()
            {
                act.push(Action::CopyInvite);
            }
        }
    }

    /// A room we are not in.
    fn door(
        &self,
        ui: &mut Ui,
        o: &Online,
        ch: &Channel,
        users: &[&User],
        faces: Option<&mut Faces>,
    ) {
        let people: Vec<_> = users.iter().map(|u| (u.id, self.mood(o, u))).collect();
        widgets::door(ui, &people, faces, |ui| {
            widgets::tile(ui, channel_icon(ch.settings.icon), 32.0, false);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                // As high as the name, so that the signs before it are centred.
                ui.spacing_mut().interact_size.y = 18.0;
                ui.add_space(11.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    for glyph in closed_by(ch) {
                        ui.label(widgets::glyph(glyph, 12.0, c::TEXT_SECONDARY));
                    }
                    // As in the open room, for the way between the two.
                    let mut name = title(&ch.settings.name).font(semibold(16.0));
                    if o.no_access(ch) {
                        name = name.color(c::TEXT_SECONDARY);
                    }
                    ui.add(egui::Label::new(name).truncate());
                });
                let mut who = if o.no_access(ch) {
                    tr("Not for your role", "Не для вашей роли").to_owned()
                } else if users.is_empty() && ch.settings.afk {
                    no_voice().to_owned()
                } else if users.is_empty() {
                    tr("Nobody here", "Никого нет").to_owned()
                } else {
                    let names: Vec<&str> = users.iter().map(|u| u.nickname.as_str()).collect();
                    names.join(", ")
                };
                if ch.settings.limit != 0 {
                    who = format!("{} · {who}", head_count(ch, users.len()));
                }
                ui.add(egui::Label::new(secondary(&who)).truncate());
            });
        });
    }

    fn room(
        &self,
        ui: &mut Ui,
        o: &Online,
        ch: &Channel,
        users: &[&User],
        mut faces: Option<&mut Faces>,
        act: &mut Vec<Action>,
    ) {
        let r = row(ui, size::ROW_HEIGHT, |ui| {
            widgets::tile(ui, channel_icon(ch.settings.icon), 28.0, true);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if round_button(ui, icon::DOTS_THREE, 28.0, Tone::Bare).clicked() {
                    act.push(Action::Open(Sheet::Channel(ch.id)));
                }
                ui.label(secondary(&head_count(ch, users.len())));
                for glyph in closed_by(ch) {
                    ui.label(widgets::glyph(glyph, 13.0, c::TEXT_SECONDARY));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let name = RichText::new(&ch.settings.name).font(semibold(16.0));
                    ui.add(egui::Label::new(name).truncate());
                });
            });
        });
        if r.clicked() || r.secondary_clicked() {
            act.push(Action::Open(Sheet::Channel(ch.id)));
        }
        ui.add_space(2.0);
        let columns = ((ui.available_width() / 80.0) as usize).max(3);
        for line in users.chunks(columns) {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.columns(columns, |ui| {
                for (ui, u) in ui.iter_mut().zip(line) {
                    let corner = if u.server_muted {
                        Some((icon::PROHIBIT, c::RED))
                    } else if u.deafened {
                        Some((icon::SPEAKER_SLASH, c::TEXT))
                    } else if u.muted || !o.roles.can(u.role, Permission::Speak) {
                        Some((icon::MICROPHONE_SLASH, c::TEXT))
                    } else {
                        None
                    };
                    let (mood, rank) = (self.mood(o, u), role_icon(&o.roles, u.role));
                    let faces = faces.as_deref_mut();
                    let me = u.id == o.me;
                    let r = widgets::person(ui, faces, u.id, &u.nickname, me, mood, [corner, rank]);
                    if r.clicked() || r.secondary_clicked() {
                        act.push(Action::Open(Sheet::User(u.id)));
                    }
                }
            });
        }
    }

    fn mood(&self, o: &Online, u: &User) -> Mood {
        Mood {
            voice: self.voice(o, u),
            muted: u.muted || u.server_muted || !o.roles.can(u.role, Permission::Speak),
            face: Some(o.face(u.id)),
        }
    }

    /// The look of the microphone's button and what pressing it does.
    fn microphone(&self, o: &Online) -> (&'static str, Tone, &'static str) {
        let muted = self.muted();
        let glyph = match () {
            () if o.server_muted() || o.mute_role() => icon::PROHIBIT,
            () if muted => icon::MICROPHONE_SLASH,
            () => icon::MICROPHONE,
        };
        let tone = if muted || o.server_muted() || o.mute_role() {
            Tone::Off
        } else if self.shared.stats.transmitting.load(Ordering::Relaxed) {
            Tone::Live
        } else {
            Tone::Plain
        };
        let tip = if muted {
            tr("Unmute microphone", "Включить микрофон")
        } else {
            tr("Mute microphone", "Выключить микрофон")
        };
        (glyph, tone, tip)
    }

    /// Chat, microphone and sound: always at hand.
    fn voice_bar(&self, ui: &mut Ui, o: &Online, there: f32, act: &mut Vec<Action>) {
        let muted = self.muted();
        let talking = self.shared.stats.transmitting.load(Ordering::Relaxed);
        let grey = c::TEXT_SECONDARY;
        let (glyph, tone, tip) = self.microphone(o);
        // Tests have no devices, and the pictures of the site come from a test.
        let (color, text) = if o.audio.is_none() && !cfg!(test) {
            (
                c::ORANGE,
                tr("Audio is not running", "Звук не запущен").to_owned(),
            )
        } else if o.afk() {
            (grey, no_voice().to_owned())
        } else if o.server_muted() {
            (
                c::RED,
                tr("Muted by a moderator", "Вас заглушил модератор").to_owned(),
            )
        } else if o.mute_role() {
            (
                grey,
                tr("Your role only listens", "Ваша роль только слушает").to_owned(),
            )
        } else if muted {
            (grey, tr("Microphone off", "Микрофон выключен").to_owned())
        } else if o.reconnecting.is_some() {
            (
                c::ORANGE,
                tr("Voice is not sent", "Голос не передаётся").to_owned(),
            )
        } else if talking {
            (c::ACCENT, tr("Talking", "Вы говорите").to_owned())
        } else if self.cfg.ptt.is_empty() {
            let text = if self.cfg.voice {
                tr("Just talk", "Просто говорите")
            } else {
                tr("Microphone on", "Микрофон включён")
            };
            (grey, text.to_owned())
        } else {
            (
                grey,
                tf!(
                    "Hold {} to talk",
                    "Удерживайте {}, чтобы говорить",
                    self.cfg.ptt
                ),
            )
        };
        Panel::bottom("voice")
            .resizable(false)
            .exact_size(120.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG))
            .show(ui, |ui| {
                ui.multiply_opacity(there);
                let all = ui.max_rect();
                let mut at = |x: f32, d: f32, glyph: &str, tone: Tone, tip: &str| {
                    let centre = egui::pos2(all.center().x + x, all.top() + 42.0);
                    let rect =
                        egui::Rect::from_center_size(centre, vec2(d, d + widgets::round_depth(d)));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        round_button(ui, glyph, d, tone).on_hover_text(tip)
                    })
                    .inner
                };
                let chat = at(
                    -88.0,
                    46.0,
                    icon::CHAT_CIRCLE_TEXT,
                    Tone::Plain,
                    tr("Chat", "Чат"),
                );
                if chat.clicked() {
                    act.push(Action::ShowChat(!self.chat_open));
                }
                if at(0.0, 64.0, glyph, tone, tip).clicked() {
                    act.push(Action::ToggleMute);
                }
                let (glyph, tone, tip) = if self.cfg.deafened {
                    (
                        icon::SPEAKER_SLASH,
                        Tone::Off,
                        tr("Turn sound on", "Включить звук"),
                    )
                } else {
                    (
                        icon::HEADPHONES,
                        Tone::Plain,
                        tr("Turn sound and microphone off", "Выключить звук и микрофон"),
                    )
                };
                if at(88.0, 46.0, glyph, tone, tip).clicked() {
                    act.push(Action::ToggleDeafen);
                }
                if self.unread.contains(&true) && !self.chat_open {
                    widgets::news_dot(ui, chat.rect.right_top() + vec2(-5.0, 6.0));
                }
                ui.painter().text(
                    egui::pos2(all.center().x, all.top() + 92.0),
                    Align2::CENTER_CENTER,
                    text,
                    regular(12.0),
                    color,
                );
            });
    }

    fn chat(&mut self, ui: &mut Ui, enter: (f32, f32), act: &mut Vec<Action>) {
        let Some(o) = self.online() else {
            return;
        };
        let writes = o.roles.can(o.role(), Permission::Chat);
        let online = o.reconnecting.is_none() && writes;
        let silent = o.reconnecting.is_none() && !writes;
        let channel = o.channel_name(o.my_channel()).to_owned();
        let (glyph, tone, tip) = self.microphone(o);
        let focused = self.no_sheet();
        self.unread[self.tab as usize] = false;
        Panel::bottom("message")
            .resizable(false)
            .exact_size(74.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: size::PAGE,
                right: size::PAGE,
                top: 8,
                bottom: size::BOTTOM,
            }))
            .show(ui, |ui| {
                ui.multiply_opacity(enter.1);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Lights up when there is something to send.
                    let ready = if online && !self.chat_input.trim().is_empty() {
                        Tone::Main
                    } else {
                        Tone::Plain
                    };
                    let send = round_button(ui, icon::PAPER_PLANE_RIGHT, 40.0, ready)
                        .on_hover_text(tr("Send", "Отправить"));
                    let hint = match self.tab {
                        _ if silent => tr("Your role only reads", "Ваша роль только читает"),
                        Tab::Server => tr("Message to everyone", "Сообщение всем"),
                        Tab::Channel => tr("Message to the channel", "Сообщение в канал"),
                    };
                    let edit = TextEdit::singleline(&mut self.chat_input)
                        .hint_text(hint)
                        .char_limit(teamsay_protocol::control::MAX_CHAT_CHARS);
                    let edit = ui
                        .with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if round_button(ui, glyph, 40.0, tone)
                                .on_hover_text(tip)
                                .clicked()
                            {
                                act.push(Action::ToggleMute);
                            }
                            widgets::input(ui, edit, f32::INFINITY, online)
                        })
                        .inner;
                    if online && ((edit.lost_focus() && enter_pressed(ui)) || send.clicked()) {
                        act.push(Action::SendChat);
                        edit.request_focus();
                    }
                    // Ready to type, but the push-to-talk key must not type into it later.
                    if focused && ui.memory(|m| m.focused().is_none()) && ui.input(|i| i.focused) {
                        edit.request_focus();
                    }
                });
            });
        CentralPanel::no_frame()
            .frame(Frame::new().fill(c::BG).inner_margin(arriving(enter)))
            .show(ui, |ui| {
                ui.multiply_opacity(enter.1);
                let names = [
                    (tr("Everyone", "Все"), self.unread[Tab::Server as usize]),
                    (channel.as_str(), self.unread[Tab::Channel as usize]),
                ];
                if let Some(i) = widgets::segments(ui, &names, self.tab as usize) {
                    self.tab = [Tab::Server, Tab::Channel][i];
                    self.chat_end = Some(0.0);
                }
                ui.add_space(4.0);
                let lines: Vec<&Line> = self.log.iter().filter(|l| l.tab == self.tab).collect();
                if lines.is_empty() {
                    no_messages(ui);
                    return;
                }
                // egui's own `stick_to_bottom` lets go when many lines come at once.
                let mut area = ScrollArea::vertical().auto_shrink(false);
                if let Some(end) = self.chat_end {
                    area = area.vertical_scroll_offset(end);
                }
                let face = |user| self.online().map_or(user, |o| o.face(user));
                let r = area.show(ui, |ui| {
                    ui.add_space(8.0);
                    let more = messages(ui, &lines, self.all_events, &face);
                    ui.add_space(8.0);
                    more
                });
                widgets::round_ends(ui, &r, c::BG);
                let (at, end) = (
                    r.state.clamped_offset().y,
                    (r.content_size.y - r.inner_rect.height()).max(0.0),
                );
                self.chat_end = match self.chat_end {
                    // Scrolled up by hand: stays there.
                    Some(asked) if at < asked - 1.0 => None,
                    Some(asked) => {
                        if asked != end {
                            ui.ctx().request_repaint();
                        }
                        Some(end)
                    }
                    None => (at >= end - 1.0).then_some(end),
                };
                if r.inner {
                    self.all_events = true;
                    // Stays where it is while the text above grows.
                    self.chat_end = None;
                }
                if self.chat_end.is_none() {
                    let corner = r.inner_rect.right_bottom() - vec2(38.0, 46.0);
                    let place = egui::Rect::from_min_size(corner, vec2(34.0, 39.0));
                    let down = ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
                        round_button(ui, icon::CARET_DOWN, 34.0, Tone::Plain)
                            .on_hover_text(tr("To the last message", "К последнему сообщению"))
                    });
                    if down.inner.clicked() {
                        self.chat_end = Some(0.0);
                    }
                }
            });
    }

    // ----- not connected -----

    fn start_screen(&mut self, ui: &mut Ui, enter: (f32, f32), act: &mut Vec<Action>) {
        let form = self.connect.open || self.cfg.bookmarks.is_empty();
        page(ui, enter, |ui| {
            // The form has more below.
            let height = if form { 108.0 } else { 126.0 };
            let busy = matches!(self.conn, Conn::Connecting { .. });
            let top = crate::hero::hero(ui, height, self.cfg.face, busy);
            // Beside the logo instead of a line of their own above it.
            let mut corners = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(top.with_max_y(top.top() + HEADER_BUTTON))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if self.connect.open
                && !self.cfg.bookmarks.is_empty()
                && round_button(&mut corners, icon::CARET_LEFT, HEADER_BUTTON, Tone::Soft)
                    .on_hover_text(tr("Back to the servers", "К списку серверов"))
                    .clicked()
            {
                self.connect.open = false;
                self.connect.error = None;
            }
            corners.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.own_button(ui, act);
            });
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("TeamSay").font(semibold(22.0)));
                let words = match validate_nickname(&self.cfg.nickname) {
                    Some(nick) => tf!("Hello, {nick}!", "Привет, {nick}!"; nick),
                    None => tr("Voice chat for your people", "Голосовой чат для своих").into(),
                };
                ui.add(egui::Label::new(secondary(&words)).truncate());
            });
            ui.add_space(6.0);
            if let Conn::Connecting { address, .. } = &self.conn {
                ui.vertical_centered(|ui| {
                    ui.label(secondary(&tf!(
                        "Connecting to {address}…",
                        "Подключение к {address}…"; address)));
                });
                ui.add_space(14.0);
                if secondary_button(ui, tr("Cancel", "Отмена")).clicked() {
                    act.push(Action::Disconnect);
                }
                return;
            }
            if let Some(e) = &self.connect.error {
                let r = ui.label(RichText::new(e).font(regular(13.0)).color(c::RED));
                if std::mem::take(&mut self.connect.look) {
                    r.scroll_to_me(Some(Align::Center));
                }
                ui.add_space(8.0);
            }
            if form {
                group(ui, |ui| self.update_row(ui, act));
                let newcomer = validate_nickname(&self.cfg.nickname).is_none();
                self.connect_form(ui, act);
                ui.add_space(6.0);
                self.lobby_list(ui, act);
                let check = tr("Check the microphone", "Проверить микрофон");
                if (newcomer || self.connect.reel.is_some())
                    && secondary_button(ui, check).clicked()
                {
                    act.push(Action::OpenSettings(SettingsPage::Voice));
                }
            } else {
                group(ui, |ui| self.update_row(ui, act));
                self.saved_servers(ui, act);
                ui.add_space(6.0);
                self.lobby_list(ui, act);
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                widgets::caption(ui, own_heading());
                group(ui, |ui| self.page_rows(ui, act));
            }
        });
    }

    fn saved_servers(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::caption(ui, tr("Your servers", "Ваши серверы"));
        });
        for b in &self.cfg.bookmarks {
            let mut dots = false;
            let r = widgets::plate(ui, |ui| {
                widgets::badge(ui, icon::HARD_DRIVES, 36.0, c::ACCENT);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dots = round_button(ui, icon::DOTS_THREE, 28.0, Tone::Bare).clicked();
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add_space(11.0);
                        ui.add(egui::Label::new(title(&b.name)).truncate());
                        ui.add(egui::Label::new(secondary(&b.address)).truncate());
                    });
                });
            });
            if dots || r.secondary_clicked() {
                act.push(Action::Open(Sheet::Saved(b.address.clone())));
            } else if r.clicked() {
                act.push(Action::Connect(b.clone()));
            }
        }
        ui.add_space(6.0);
        if secondary_button(ui, tr("New server", "Новый сервер")).clicked() {
            act.push(Action::OpenConnect);
        }
    }

    fn connect_form(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        // Who has a nickname already changes it in the profile; it may be taken on a server.
        let first = validate_nickname(&self.cfg.nickname).is_none();
        let f = &mut self.connect;
        field(
            ui,
            tr(
                "Invite link or server address",
                "Приглашение или адрес сервера",
            ),
            &mut f.address,
            "example.org",
        );
        if first || f.error.is_some() || f.reel.is_some() {
            field(
                ui,
                tr("Nickname", "Ник"),
                &mut f.nickname,
                tr("how others see you", "как вас будут видеть"),
            );
        }
        if first && self.cfg.face.is_none() {
            let reel = f.reel.get_or_insert_with(Reel::random);
            ui.label(secondary(tr(
                "Avatar: swipe to choose",
                "Аватарка: листайте",
            )));
            reel.show(ui, c::BG);
        }
        // Invite links bring it; it is typed only to correct it.
        if !f.fingerprint.is_empty() {
            field(
                ui,
                tr("Certificate fingerprint", "Отпечаток сертификата"),
                &mut f.fingerprint,
                tr("may stay empty", "можно не заполнять"),
            );
        }
        ui.add_space(8.0);
        let go = primary_button(ui, tr("Connect", "Подключиться")).clicked();
        if !(go || (enter_pressed(ui) && self.no_sheet())) {
            return;
        }
        let f = &mut self.connect;
        let Some(nick) = validate_nickname(&f.nickname) else {
            f.error = Some(nickname_rule().into());
            return;
        };
        if f.address.trim().is_empty() {
            f.error = Some(
                tr(
                    "Enter an invite link or the server address",
                    "Укажите приглашение или адрес сервера",
                )
                .into(),
            );
            return;
        }
        if let Some(invite) = Invite::parse(&f.address) {
            let mut b = self.invited(&invite);
            let own = self.connect.fingerprint.trim();
            if !own.is_empty() {
                b.fingerprint = own.to_owned();
            }
            self.introduce(nick);
            act.push(Action::Connect(b));
            return;
        }
        if !f.fingerprint.trim().is_empty() && f.fingerprint.trim().parse::<Fingerprint>().is_err()
        {
            f.error = Some(
                tr(
                    "The fingerprint does not look like SHA-256 (64 hex characters)",
                    "Отпечаток не похож на SHA-256 (64 hex-символа)",
                )
                .into(),
            );
            return;
        }
        let b = Bookmark {
            name: f.address.trim().to_owned(),
            address: f.address.trim().to_owned(),
            fingerprint: f.fingerprint.trim().to_owned(),
        };
        self.introduce(nick);
        act.push(Action::Connect(b));
    }

    /// What was typed and chosen on the first screen stays.
    pub(super) fn introduce(&mut self, nick: String) {
        self.cfg.nickname = nick;
        if let Some(reel) = &self.connect.reel {
            self.cfg.face = Some(reel.face());
        }
        self.save_config();
    }

    // ----- sheets -----

    /// Nothing covers the screen.
    pub(super) fn no_sheet(&self) -> bool {
        self.sheet.is_none()
            && self.settings.is_none()
            && self.admin_dialog.is_none()
            && self.list_window.is_none()
            && self.cert_changed.is_none()
            && self.invite.is_none()
            && self.key_dialog.is_none()
            && !self.copying_key
    }

    fn sheet(&mut self, ui: &Ui, act: &mut Vec<Action>) {
        let Some(s) = self.sheet.clone() else {
            return;
        };
        if s == Sheet::Lobbies {
            let head = Head::colored(
                icon::USERS_THREE,
                c::VIOLET,
                tr("Public lobbies", "Публичные лобби"),
            );
            if sheet(ui, "lobbies", &head, |ui| self.find_lobby(ui, act)).1 {
                self.sheet = None;
            }
            return;
        }
        let online = self.online();
        let chosen = act.len();
        let dismissed = match (&s, online) {
            (Sheet::Main, Some(o)) => {
                let head = Head::colored(icon::HARD_DRIVES, c::ACCENT, &o.server_name);
                let head = head.note(&*o.address);
                sheet(ui, "main", &head, |ui| self.server_menu(ui, o, act)).1
            }
            (Sheet::Manage, Some(o)) => {
                let heading = tr("Manage the server", "Управление сервером");
                let head = Head::colored(icon::WRENCH, c::ACCENT, heading).note(&*o.server_name);
                sheet(ui, "manage", &head, |ui| Self::manage_menu(ui, o, act)).1
            }
            (Sheet::Own, _) => {
                let head = match online.and_then(|o| Some((o, o.users.get(&o.me)?))) {
                    Some((o, me)) => Head::person(me.id, self.mood(o, me), own_heading()),
                    None => {
                        let face = self.cfg.face;
                        let mood = Mood {
                            face,
                            ..Mood::default()
                        };
                        Head::person(0, mood, own_heading())
                    }
                };
                let head = head.note(&*self.cfg.nickname);
                sheet(ui, "own", &head, |ui| self.own_menu(ui, act)).1
            }
            (Sheet::Key, _) => {
                let head = Head::new(icon::KEY, tr("My key", "Мой ключ"));
                sheet(ui, "my-key", &head, |ui| Self::key_menu(ui, act)).1
            }
            (Sheet::Saved(address), _) => {
                let b = self.cfg.bookmarks.iter().find(|b| b.address == *address);
                let name = b.map_or("", |b| &b.name);
                let head = Head::colored(icon::HARD_DRIVES, c::ACCENT, name);
                let head = head.note(if name == address { "" } else { address });
                sheet(ui, "saved", &head, |ui| {
                    if let Some(b) = b {
                        let connect = tr("Connect", "Подключиться");
                        if widgets::main_button(ui, icon::SIGN_IN, connect).clicked() {
                            act.push(Action::Connect(b.clone()));
                        }
                        ui.add_space(10.0);
                    }
                    group(ui, |ui| {
                        if menu_row(ui, icon::TRASH, tr("Remove", "Удалить"), true).clicked()
                        {
                            act.push(Action::Forget(address.clone()));
                        }
                    });
                })
                .1
            }
            (Sheet::Channel(id), Some(o)) => {
                let glyph = o.channels.iter().find(|c| c.id == *id);
                let glyph = glyph.map_or(icon::SPEAKER_HIGH, |c| channel_icon(c.settings.icon));
                let mut head = Head::colored(glyph, c::ACCENT, o.channel_name(*id));
                if o.my_channel() == *id {
                    head = head.note(tr("You are in this channel", "Вы в этом канале"));
                }
                sheet(ui, "channel", &head, |ui| {
                    if o.my_channel() != *id {
                        let join = tr("Join channel", "Перейти в канал");
                        if widgets::main_button(ui, icon::SIGN_IN, join).clicked() {
                            act.push(Action::Join(*id));
                        }
                        ui.add_space(10.0);
                    }
                    // People in the other rooms are reached from here.
                    group(ui, |ui| {
                        for u in o.users.values().filter(|u| u.channel == *id) {
                            widgets::divide(ui);
                            let r = row(ui, 40.0, |ui| {
                                avatar(ui, u.id, 24.0, self.mood(o, u));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(6.0);
                                    if let Some((glyph, color)) = role_icon(&o.roles, u.role) {
                                        ui.label(widgets::glyph(glyph, 16.0, color));
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        let name = RichText::new(&u.nickname).font(regular(14.0));
                                        ui.add(egui::Label::new(name).truncate());
                                    });
                                });
                            });
                            if r.clicked() {
                                act.push(Action::Open(Sheet::User(u.id)));
                            }
                        }
                    });
                    channel_menu(ui, o, *id, act);
                })
                .1
            }
            (Sheet::GiveRole(id), Some(o)) => match o.users.get(id) {
                Some(u) => {
                    let head = Head::person(u.id, self.mood(o, u), &u.nickname);
                    let head = head.note(role_name(&o.roles, u.role));
                    sheet(ui, "give-role", &head, |ui| give_role(ui, o, u, act)).1
                }
                None => true,
            },
            (Sheet::Code(id), Some(o)) => match o.users.get(id) {
                Some(u) => {
                    let head = Head::person(u.id, self.mood(o, u), &u.nickname);
                    let head = head.note(super::safety::code_heading());
                    sheet(ui, "code", &head, |ui| self.code_page(ui, o, u, act)).1
                }
                None => true,
            },
            (Sheet::Roles, Some(o)) => {
                let head = Head::new(icon::SHIELD_STAR, tr("Roles", "Роли"));
                sheet(ui, "roles", &head, |ui| roles(ui, o, act)).1
            }
            (Sheet::Role(id), Some(o)) => {
                let (glyph, color) = role_sign(&o.roles, *id);
                let mut head = Head::colored(glyph, color, role_name(&o.roles, *id));
                if *id == o.roles.default {
                    head = head.note(tr("Newcomers get this role.", "Эту роль получают новички."));
                }
                sheet(ui, "role", &head, |ui| role_menu(ui, o, *id, act)).1
            }
            (Sheet::User(id), Some(o)) => match o.users.get(id) {
                Some(u) => {
                    let mut about = format!(
                        "{} · {}",
                        role_name(&o.roles, u.role),
                        o.channel_name(u.channel)
                    );
                    if u.id == o.me {
                        about = format!("{} · {about}", tr("This is you", "Это вы"));
                    }
                    let head = Head::person(u.id, self.mood(o, u), &u.nickname).note(about);
                    sheet(ui, "user", &head, |ui| self.user_menu(ui, o, u, act)).1
                }
                None => true,
            },
            (Sheet::Lobbies, _) | (_, None) => true,
        };
        if dismissed && act.len() == chosen {
            self.sheet = None;
        }
    }

    /// Everything about the server one is connected to.
    fn server_menu(&self, ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        group(ui, |ui| self.server_update_row(ui, act));
        let s = o.link.conn().stats();
        let loss = if s.path.sent_packets > 0 {
            s.path.lost_packets as f64 * 100.0 / s.path.sent_packets as f64
        } else {
            0.0
        };
        let ping = o.link.conn().rtt().as_millis();
        let good = |good: bool, bad: bool| match (good, bad) {
            (true, _) => c::GREEN,
            (_, true) => c::RED,
            _ => c::ORANGE,
        };
        widgets::numbers(
            ui,
            &[
                (o.users.len().to_string(), tr("Online", "В сети"), c::TEXT),
                (
                    ping.to_string(),
                    tr("Ping, ms", "Пинг, мс"),
                    good(ping < 80, ping > 200),
                ),
                (
                    format!("{loss:.1}"),
                    tr("Loss, %", "Потери, %"),
                    good(loss < 1.0, loss > 5.0),
                ),
            ],
        );
        let invite = tr("Invite friends", "Пригласить друзей");
        if widgets::main_button(ui, icon::USER_PLUS, invite).clicked() {
            act.push(Action::CopyInvite);
        }
        ui.add_space(12.0);
        group(ui, |ui| {
            if manages(o) {
                let manage = tr("Manage the server…", "Управление сервером…");
                if menu_row(ui, icon::HARD_DRIVES, manage, false).clicked() {
                    act.push(Action::Open(Sheet::Manage));
                }
            }
            // Nobody has a token for a lobby.
            let claims = !is_lobby(&o.address) && o.role() != RoleId::OWNER;
            if o.reconnecting.is_none() && claims {
                let owner = tr("Become owner…", "Стать владельцем…");
                if menu_row(ui, icon::CROWN_SIMPLE, owner, false).clicked() {
                    act.push(Action::OpenAdmin(AdminDialog::Claim {
                        token: String::new(),
                    }));
                }
            }
            let leave = tr("Disconnect from the server", "Отключиться от сервера");
            if menu_row(ui, icon::SIGN_OUT, leave, false).clicked() {
                act.push(Action::Disconnect);
            }
        });
    }

    /// For those who may: channels, roles, bans.
    fn manage_menu(ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        group(ui, |ui| {
            if o.can(Permission::ChannelEdit)
                && menu_row(
                    ui,
                    icon::PLUS,
                    tr("Create channel…", "Создать канал…"),
                    false,
                )
                .clicked()
            {
                act.push(Action::OpenAdmin(AdminDialog::Channel {
                    id: None,
                    settings: ChannelSettings::default(),
                    lock: Lock::default(),
                }));
            }
            if o.can(Permission::ServerEdit)
                && menu_row(
                    ui,
                    icon::LOCK_SIMPLE,
                    tr("Server password…", "Пароль сервера…"),
                    false,
                )
                .clicked()
            {
                act.push(Action::OpenAdmin(AdminDialog::ServerPassword(Lock::new(
                    o.locked,
                ))));
            }
            if o.can(Permission::RoleAssign)
                && value_row(
                    ui,
                    icon::SHIELD_STAR,
                    tr("Roles…", "Роли…"),
                    &o.roles.list.len().to_string(),
                    false,
                )
                .clicked()
            {
                act.push(Action::Open(Sheet::Roles));
            }
        });
        group(ui, |ui| {
            if o.can(Permission::UserBan)
                && menu_row(ui, icon::PROHIBIT, tr("Bans…", "Баны…"), false).clicked()
            {
                act.push(Action::OpenBans);
            }
            if o.can(Permission::AuditRead)
                && menu_row(ui, icon::CLIPBOARD_TEXT, tr("Audit log…", "Журнал…"), false).clicked()
            {
                act.push(Action::OpenAudit);
            }
        });
    }

    /// Everything about the user and this app; the same on every server.
    fn own_menu(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        group(ui, |ui| self.update_row(ui, act));
        group(ui, |ui| {
            self.page_rows(ui, act);
            if menu_row(ui, icon::KEY, tr("My key…", "Мой ключ…"), false).clicked() {
                act.push(Action::Open(Sheet::Key));
            }
            let quit = tr("Quit TeamSay", "Закрыть TeamSay");
            if menu_row(ui, icon::POWER, quit, false).clicked() {
                act.push(Action::Quit);
            }
        });
        ui.vertical_centered(|ui| {
            let version = env!("CARGO_PKG_VERSION");
            let text = format!("TeamSay {version} · © 2026 novo.kg");
            ui.label(secondary(&text).font(regular(12.0)));
        });
    }

    /// The pages of the settings, each with how it is now.
    fn page_rows(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        let microphone = match &*self.cfg.input {
            "" => tr("Default", "По умолчанию"),
            name => name,
        };
        let pages = [
            (
                icon::USER,
                profile_heading(),
                &*self.cfg.nickname,
                SettingsPage::Profile,
            ),
            (
                icon::MICROPHONE,
                tr("Microphone and sound", "Микрофон и звук"),
                microphone,
                SettingsPage::Voice,
            ),
            (
                icon::WRENCH,
                app_heading(),
                self.cfg.language.name(),
                SettingsPage::App,
            ),
        ];
        for (glyph, text, value, page) in pages {
            if page_row(ui, glyph, text, value).clicked() {
                act.push(Action::OpenSettings(page));
            }
        }
    }

    /// Asked once: closing the window and quitting are not the same.
    fn closing_dialog(&mut self, ui: &Ui) {
        if !self.closing {
            return;
        }
        let heading = tr("Keep TeamSay running?", "Оставить TeamSay работать?");
        let (chosen, gone) = sheet(
            ui,
            "closing",
            &Head::colored(icon::POWER, c::ACCENT, heading).middle(),
            |ui| {
                words(ui, |ui| {
                    ui.label(
                RichText::new(tr(
                    "Its icon stays next to the clock. While you are connected, you hear the others and they hear you. This can be changed in the app settings.",
                    "Значок останется возле часов. Пока вы подключены, вы слышите других, и вас слышат. Это можно изменить в настройках приложения.",
                ))
                .font(regular(14.0))
                .color(c::TEXT_SECONDARY),
            )
                });
                ui.add_space(12.0);
                let stay = primary_button(ui, tr("Keep running", "Оставить")).clicked();
                let quit = tr("Quit TeamSay", "Закрыть TeamSay");
                let quit = secondary_button(ui, quit).clicked();
                (stay || quit).then_some(stay)
            },
        );
        if let Some(stay) = chosen {
            self.cfg.close_to_tray = stay;
            self.cfg.close_asked = true;
            self.save_config();
            self.window_requests.push(WindowRequest::Close);
        }
        if gone || chosen.is_some() {
            self.closing = false;
        }
    }

    fn user_menu(&self, ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut facts = Vec::new();
        // Without the dot they begin with.
        let alone = |text: &'static str| text.trim_start_matches(" · ");
        if u.server_muted {
            let text = tr(" · muted by a moderator", " · заглушён модератором");
            facts.push((icon::PROHIBIT, alone(text), c::RED));
        } else if u.muted {
            let text = tr(" · microphone off", " · микрофон выключен");
            facts.push((icon::MICROPHONE_SLASH, alone(text), c::RED));
        }
        if u.deafened {
            let text = tr(" · sound off", " · звук выключен");
            facts.push((icon::SPEAKER_SLASH, alone(text), c::RED));
        }
        facts.extend(self.key_fact(o, u));
        if !facts.is_empty() {
            widgets::chips(ui, &facts);
            ui.add_space(2.0);
        }
        group(ui, |ui| {
            if u.id == o.me {
                if page_row(ui, icon::PENCIL_SIMPLE, profile_heading(), "").clicked() {
                    act.push(Action::OpenSettings(SettingsPage::Profile));
                }
            } else {
                inset(ui, |ui| self.volume_slider(ui, o, u, act));
                self.code_row(ui, o, u, act);
            }
        });
        user_menu(ui, o, u, act);
    }

    fn admin_dialog(&mut self, ui: &Ui) {
        let Some(d) = &mut self.admin_dialog else {
            return;
        };
        let (mine, roles) = match &self.conn {
            Conn::Online(o) => (o.roles.permissions(o.role()), &o.roles.list[..]),
            _ => Default::default(),
        };
        let (heading, button) = match &*d {
            AdminDialog::Channel { id: None, .. } => {
                (tr("New channel", "Новый канал"), tr("Create", "Создать"))
            }
            AdminDialog::Channel { .. } => (
                tr("Channel settings", "Настройки канала"),
                tr("Save", "Сохранить"),
            ),
            AdminDialog::ServerPassword(_) => (
                tr("Server password", "Пароль сервера"),
                tr("Save", "Сохранить"),
            ),
            AdminDialog::Lobby { .. } => (tr("New lobby", "Новое лобби"), tr("Create", "Создать")),
            AdminDialog::Connect { bookmark, .. } if is_lobby(&bookmark.address) => (
                tr("Password of the lobby", "Пароль лобби"),
                tr("Join", "Войти"),
            ),
            AdminDialog::Connect { .. } => (
                tr("Server password", "Пароль сервера"),
                tr("Connect", "Подключиться"),
            ),
            AdminDialog::Enter { .. } => (
                tr("Password of the channel", "Пароль канала"),
                tr("Join", "Войти"),
            ),
            AdminDialog::Delete { .. } => (
                tr("Delete channel", "Удалить канал"),
                tr("Delete", "Удалить"),
            ),
            AdminDialog::Claim { .. } => (
                tr("Become owner", "Стать владельцем"),
                tr("Confirm", "Подтвердить"),
            ),
            AdminDialog::Kick { .. } => (
                tr("Kick from the server", "Выгнать с сервера"),
                tr("Kick", "Выгнать"),
            ),
            AdminDialog::Ban { .. } => (tr("Ban", "Забанить"), tr("Ban", "Забанить")),
            AdminDialog::Role { id: None, .. } => {
                (tr("New role", "Новая роль"), tr("Create", "Создать"))
            }
            AdminDialog::Role { .. } => (
                tr("Role settings", "Настройки роли"),
                tr("Save", "Сохранить"),
            ),
            AdminDialog::DeleteRole { .. } => {
                (tr("Delete role", "Удалить роль"), tr("Delete", "Удалить"))
            }
            AdminDialog::Transfer { .. } => (
                tr("Transfer the server", "Передать сервер"),
                tr("Transfer", "Передать"),
            ),
            AdminDialog::UpdateServer => (
                tr("Update the server", "Обновить сервер"),
                tr("Update", "Обновить"),
            ),
        };
        // What cannot be undone needs a click.
        let final_step = matches!(
            d,
            AdminDialog::Delete { .. }
                | AdminDialog::DeleteRole { .. }
                | AdminDialog::Transfer { .. }
                | AdminDialog::UpdateServer
        );
        let danger = matches!(
            d,
            AdminDialog::Delete { .. }
                | AdminDialog::DeleteRole { .. }
                | AdminDialog::Kick { .. }
                | AdminDialog::Ban { .. }
        );
        let (glyph, color) = match &*d {
            AdminDialog::Channel { settings, .. } => (channel_icon(settings.icon), c::ACCENT),
            AdminDialog::ServerPassword(_)
            | AdminDialog::Connect { .. }
            | AdminDialog::Enter { .. } => (icon::LOCK_SIMPLE, c::BLUE),
            AdminDialog::Lobby { .. } => (icon::USERS_THREE, c::VIOLET),
            AdminDialog::Delete { .. } | AdminDialog::DeleteRole { .. } => (icon::TRASH, c::RED),
            AdminDialog::Claim { .. } | AdminDialog::Transfer { .. } => {
                (icon::CROWN_SIMPLE, c::YELLOW)
            }
            AdminDialog::Kick { .. } => (icon::USER_MINUS, c::RED),
            AdminDialog::Ban { .. } => (icon::PROHIBIT, c::RED),
            AdminDialog::Role { settings, .. } => {
                let color = usize::from(settings.color) % c::ROLES.len();
                (icon::SHIELD, c::ROLES[color])
            }
            AdminDialog::UpdateServer => (icon::DOWNLOAD_SIMPLE, c::ACCENT),
        };
        let head = Head::colored(glyph, color, heading);
        let head = match &*d {
            // Much to fill in.
            AdminDialog::Channel { .. } | AdminDialog::Role { .. } | AdminDialog::Lobby { .. } => {
                head
            }
            AdminDialog::Enter { name, .. } => head.note(&**name).middle(),
            AdminDialog::Connect { bookmark, .. } if is_lobby(&bookmark.address) => {
                head.note(&*bookmark.name).middle()
            }
            AdminDialog::Connect { bookmark, .. } => head.note(&*bookmark.address).middle(),
            _ => head.middle(),
        };
        let ((), mut chosen) = question(ui, "admin", &head, (button, danger), |ui| match d {
            AdminDialog::Channel { settings, lock, .. } => {
                channel_form(ui, settings, lock, roles);
            }
            AdminDialog::Role {
                settings, exact, ..
            } => role_form(ui, settings, exact, mine),
            AdminDialog::DeleteRole { name, .. } => {
                words(ui, |ui| {
                    ui.label(secondary(&tf!(
                    "Delete role “{name}”? Its people get the role of newcomers.",
                    "Удалить роль «{name}»? Её участники получат роль новичков."; name)))
                });
            }
            AdminDialog::Lobby {
                name,
                password,
                listed,
            } => {
                field(ui, tr("Name", "Название"), name, "");
                field(
                    ui,
                    tr("Password (optional)", "Пароль (необязательно)"),
                    password,
                    tr("without it anybody can join", "без него войдёт любой"),
                );
                ui.add_space(4.0);
                group(ui, |ui| {
                    let text = tr("Show it to everybody", "Показывать всем");
                    widgets::switch(ui, listed, text);
                });
                hint(
                    ui,
                    if *listed {
                        tr(
                            "It is in the list on everybody's first screen. You become the owner. When everybody has left, the lobby disappears.",
                            "Лобби видно всем на главной. Вы станете владельцем. Когда все выйдут, лобби исчезнет.",
                        )
                    } else {
                        tr(
                            "Only those who get the link from you find it. You become the owner. When everybody has left, the lobby disappears.",
                            "Лобби найдёт только тот, кому вы дадите ссылку. Вы станете владельцем. Когда все выйдут, лобби исчезнет.",
                        )
                    },
                );
            }
            AdminDialog::Enter { password, .. } => {
                password_field(ui, password);
            }
            AdminDialog::Connect {
                password, wrong, ..
            } => {
                password_field(ui, password);
                if *wrong {
                    ui.add_space(4.0);
                    let text = tr("wrong password", "неверный пароль");
                    ui.label(RichText::new(text).font(regular(13.0)).color(c::RED));
                }
            }
            AdminDialog::ServerPassword(lock) => {
                group(ui, |ui| {
                    lock_form(ui, lock, tr("Password to connect", "Подключение по паролю"));
                });
                hint(
                    ui,
                    tr(
                        "Asked once from each person, until it changes. Those online now are not asked.",
                        "Каждый вводит его один раз, пока пароль не сменится. Тех, кто сейчас в сети, не спросят.",
                    ),
                );
            }
            AdminDialog::Delete { name, .. } => {
                words(ui, |ui| {
                    ui.label(secondary(&tf!(
                    "Delete channel “{name}”? Its people move to the first channel.",
                    "Удалить канал «{name}»? Его участники перейдут в первый канал."; name)))
                });
            }
            AdminDialog::Claim { token } => {
                field(
                    ui,
                    tr("One-time token", "Одноразовый токен"),
                    token,
                    tr("32 characters", "32 символа"),
                );
                ui.label(secondary(
                        tr("This command on the server prints the token: teamsay-server owner-token. The previous owner gets the highest role.", "Токен печатает команда на сервере: teamsay-server owner-token. \
                         Прежний владелец получит высшую роль."),
                    ));
            }
            AdminDialog::Kick { name, reason, .. } => {
                words(ui, |ui| {
                    ui.label(secondary(&tf!(
                    "“{name}” will be able to connect again.",
                    "«{name}» сможет подключиться снова."; name)))
                });
                ui.add_space(6.0);
                field(
                    ui,
                    tr("Reason (optional)", "Причина (необязательно)"),
                    reason,
                    tr("the user will see it", "её увидит участник"),
                );
            }
            AdminDialog::Ban {
                name,
                reason,
                minutes,
                ..
            } => {
                words(ui, |ui| {
                    ui.label(secondary(&tf!(
                    "“{name}” will not be able to connect.",
                    "«{name}» не сможет подключиться."; name)))
                });
                ui.add_space(6.0);
                ui.add_space(4.0);
                caption(ui, tr("Duration", "Срок"));
                ui.horizontal_wrapped(|ui| {
                    for (m, label) in ban_terms() {
                        if widgets::tab(ui, label, *minutes == m, false).clicked() {
                            *minutes = m;
                        }
                    }
                });
                ui.add_space(4.0);
                field(
                    ui,
                    tr("Reason (optional)", "Причина (необязательно)"),
                    reason,
                    tr("the user will see it", "её увидит участник"),
                );
            }
            AdminDialog::Transfer { name, .. } => {
                words(ui, |ui| {
                    ui.label(secondary(&tf!(
                        "“{name}” becomes the owner and you get the highest role. Only the new owner or a command on the server can give it back.", "Владельцем станет «{name}», а вы получите высшую роль. Вернуть сервер \
                         сможет только новый владелец или команда на сервере."; name)))
                });
            }
            AdminDialog::UpdateServer => {
                words(ui, |ui| {
                    ui.label(secondary(tr(
                    "Everybody is disconnected for a few seconds and then comes back. If the new version does not start, the old one returns with its data.",
                    "Все отключатся на несколько секунд и вернутся сами. Если новая версия не запустится, вернётся старая вместе с данными.",
                )))
                });
            }
        });
        if chosen.is_none() && !final_step && enter_pressed(ui) {
            chosen = Some(Answer::Yes);
        }
        match chosen {
            Some(Answer::Yes) => {}
            Some(Answer::No) => {
                self.admin_dialog = None;
                return;
            }
            None => return,
        }
        if matches!(d, AdminDialog::UpdateServer) {
            self.actions.push(Action::UpdateServer);
            self.admin_dialog = None;
            return;
        }
        if let AdminDialog::Connect {
            bookmark, password, ..
        } = d
        {
            if !password.is_empty() {
                let password = Password(password.clone());
                self.actions
                    .push(Action::ConnectWith(bookmark.clone(), password));
                self.admin_dialog = None;
            }
            return;
        }
        if let AdminDialog::Lobby {
            name,
            password,
            listed,
        } = d
        {
            if let Some(make) = Self::lobby_wanted(name, password, *listed) {
                self.actions.push(make);
                self.admin_dialog = None;
            }
            return;
        }
        let request = match d.clone() {
            AdminDialog::Connect { .. } | AdminDialog::Lobby { .. } => return,
            AdminDialog::ServerPassword(lock) => match lock.change() {
                Ok(Some(password)) => Some(Request::SetServerPassword { password }),
                Ok(None) => {
                    self.admin_dialog = None;
                    return;
                }
                Err(()) => None,
            },
            AdminDialog::Channel { id, settings, lock } => {
                match (id, settings.validated(), lock.change()) {
                    (None, Some(settings), Ok(password)) => Some(Request::CreateChannel {
                        settings,
                        password: password.unwrap_or_default(),
                    }),
                    (Some(channel), Some(settings), Ok(password)) => Some(Request::EditChannel {
                        channel,
                        settings,
                        password,
                    }),
                    _ => None,
                }
            }
            AdminDialog::Enter {
                channel, password, ..
            } => (!password.is_empty()).then_some(Request::Enter {
                channel,
                password: Password(password),
            }),
            AdminDialog::Delete { channel, .. } => Some(Request::DeleteChannel { channel }),
            AdminDialog::Claim { token } => {
                let token = token.trim().to_owned();
                (!token.is_empty()).then_some(Request::ClaimOwner {
                    token: OwnerToken(token),
                })
            }
            AdminDialog::Kick { user, reason, .. } => {
                validate_reason(&reason).map(|reason| Request::Kick { user, reason })
            }
            AdminDialog::Ban {
                user,
                reason,
                minutes,
                ..
            } => validate_reason(&reason).map(|reason| Request::Ban {
                user,
                minutes,
                reason,
            }),
            AdminDialog::Role {
                id, mut settings, ..
            } => {
                // A name that was only shown in the user's language stays as it is.
                let old = id.and_then(|id| roles.iter().find(|r| r.id == id));
                if let Some(old) = old.map(|r| &r.settings.name)
                    && role_text(old) == settings.name.trim()
                {
                    settings.name.clone_from(old);
                }
                settings.validated().map(|settings| match id {
                    None => Request::CreateRole(settings),
                    Some(id) => Request::EditRole(Role { id, settings }),
                })
            }
            AdminDialog::DeleteRole { role, .. } => Some(Request::DeleteRole { role }),
            AdminDialog::UpdateServer => None,
            AdminDialog::Transfer { user, .. } => Some(Request::SetRole {
                user,
                role: RoleId::OWNER,
            }),
        };
        // Not valid yet: the window stays open.
        let Some(request) = request else {
            return;
        };
        self.admin_dialog = None;
        if let Some(o) = self.online() {
            o.link.send(request.clone());
        }
        if matches!(
            request,
            Request::CreateRole(_) | Request::EditRole(_) | Request::DeleteRole { .. }
        ) {
            self.actions.push(Action::Open(Sheet::Roles));
        }
    }

    /// Bans or the audit log.
    fn list_dialog(&mut self, ui: &Ui) {
        let Some(w) = &self.list_window else {
            return;
        };
        let mut act = Vec::new();
        let heading = match w {
            ListWindow::Bans(_) => (icon::PROHIBIT, tr("Bans", "Баны")),
            ListWindow::Audit(_) => (icon::CLIPBOARD_TEXT, tr("Audit log", "Журнал действий")),
        };
        let ((), dismissed) = sheet(ui, "list", &Head::new(heading.0, heading.1), |ui| {
            let next = match w {
                ListWindow::Bans(p) => pages(ui, p, tr("No bans", "Банов нет"), |ui, b| {
                    ban_row(ui, b, &mut act);
                })
                .map(|b| Request::ListBans { before: b.id }),
                ListWindow::Audit(p) => pages(
                    ui,
                    p,
                    tr("Nothing here yet", "Действий пока не было"),
                    audit_row,
                )
                .map(|e| Request::ListAudit { before: e.id }),
            };
            act.extend(next.map(Action::Ask));
        });
        if dismissed {
            self.list_window = None;
        }
        self.actions.extend(act);
    }

    /// Blocks the connection and explains; only an explicit choice trusts the new
    /// certificate (PRD §10).
    fn cert_changed_dialog(&mut self, ui: &Ui) {
        let Some(ch) = &self.cert_changed else {
            return;
        };
        let heading = tr(
            "The server's certificate has changed",
            "Сертификат сервера изменился",
        );
        let trust = (tr("Trust it", "Доверять"), true);
        let ((), chosen) = question(
            ui,
            "cert-changed",
            &Head::colored(icon::WARNING, c::RED, heading).middle(),
            trust,
            |ui| {
                ui.label(
                RichText::new(tf!(
                    "Server {} presented a different certificate than before. This happens when an administrator reinstalled the server, or when someone is intercepting the connection. The connection was stopped.", "Сервер {} предъявил не тот сертификат, что при прошлых подключениях. \
                     Так бывает, если администратор переустановил сервер, — или если \
                     кто-то перехватывает соединение. Подключение остановлено.",
                    ch.bookmark.address.trim()
                ))
                .font(regular(14.0))
                .color(c::TEXT),
            );
                ui.add_space(8.0);
                ui.label(secondary(tr("Before", "Был")));
                ui.label(RichText::new(ch.expected.to_string()).font(regular(11.0)));
                ui.label(secondary(tr("Now", "Сейчас")));
                ui.label(RichText::new(ch.presented.to_string()).font(regular(11.0)));
                ui.add_space(8.0);
                ui.label(secondary(
                tr("Compare the new fingerprint with the administrator (command teamsay-server fingerprint).", "Сверьте новый отпечаток с администратором (команда teamsay-server fingerprint)."),
            ));
            },
        );
        if chosen == Some(Answer::Yes) {
            let ch = self.cert_changed.take().expect("shown above");
            let key = certificate_key(&ch.bookmark.address);
            if let Err(e) = self.known.remember(&key, ch.presented) {
                self.error(tf!(
                    "Could not save the server's fingerprint: {e}",
                    "Не удалось сохранить отпечаток сервера: {e}"; e));
            }
            // A fingerprint pinned in a bookmark is replaced too.
            let mut b = ch.bookmark;
            if !b.fingerprint.trim().is_empty() {
                b.fingerprint = ch.presented.to_string();
                for x in &mut self.cfg.bookmarks {
                    if x.address == b.address {
                        x.fingerprint = b.fingerprint.clone();
                    }
                }
                self.save_config();
            }
            self.info(tf!(
                "The server's new certificate is accepted ({})",
                "Новый сертификат сервера принят ({})",
                short_fp(&ch.presented)
            ));
            self.actions.push(Action::Connect(b));
        } else if chosen.is_some() {
            self.cert_changed = None;
        }
    }
}

/// Top line of a screen.
fn bar(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Panel::top("header")
        .resizable(false)
        .exact_size(54.0)
        .show_separator_line(false)
        .frame(Frame::new().fill(c::BG).inner_margin(Margin {
            left: size::PAGE,
            right: size::PAGE,
            top: 2,
            bottom: 8,
        }))
        .show(ui, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                add(ui);
            });
        });
}

/// The margins of a screen that comes from one side.
fn arriving((side, there): (f32, f32)) -> Margin {
    let off = (side * (1.0 - there) * f32::from(size::PAGE)).round() as i8;
    Margin {
        left: size::PAGE + off,
        right: size::PAGE - off,
        top: 0,
        bottom: 0,
    }
}

/// What scrolls between the top and the bottom.
fn page(ui: &mut Ui, enter: (f32, f32), add: impl FnOnce(&mut Ui)) {
    CentralPanel::no_frame()
        .frame(Frame::new().fill(c::BG).inner_margin(arriving(enter)))
        .show(ui, |ui| {
            ui.multiply_opacity(enter.1);
            let area = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                add(ui);
                ui.add_space(f32::from(size::BOTTOM) - 8.0);
            });
            widgets::round_ends(ui, &area, c::BG);
        });
}

/// A few lines in the middle of a sheet that asks something.
pub(super) fn words(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> egui::Response) {
    ui.vertical_centered(add);
}

/// What is wrong, in red.
pub(super) fn fault(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(regular(13.0)).color(c::RED));
    ui.add_space(4.0);
}

fn own_heading() -> &'static str {
    tr("Profile and settings", "Профиль и настройки")
}

pub(super) fn app_heading() -> &'static str {
    tr("App settings", "Настройки приложения")
}

pub(super) fn nickname_rule() -> &'static str {
    tr(
        "Nickname: 1 to 32 characters, no control characters",
        "Ник: от 1 до 32 символов, без управляющих символов",
    )
}

fn channel_menu(ui: &mut Ui, o: &Online, channel: u32, act: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let Some(at) = o.channels.iter().position(|c| c.id == channel) else {
        return;
    };
    let settings = &o.channels[at].settings;
    group(ui, |ui| {
        if o.can(Permission::ChannelEdit)
            && menu_row(
                ui,
                icon::PENCIL_SIMPLE,
                tr("Channel settings…", "Настройки канала…"),
                false,
            )
            .clicked()
        {
            act.push(Action::OpenAdmin(AdminDialog::Channel {
                id: Some(channel),
                settings: settings.clone(),
                lock: Lock::new(o.channels[at].locked),
            }));
        }
        if o.can(Permission::ChannelEdit) {
            let up = (icon::ARROW_UP, tr("Move up", "Поднять выше"));
            let down = (icon::ARROW_DOWN, tr("Move down", "Опустить ниже"));
            let last = o.channels.len() - 1;
            let places = [(up, at.checked_sub(1)), (down, Some(at + 1))];
            for ((glyph, text), to) in places {
                let Some(to) = to.filter(|&to| to <= last) else {
                    continue;
                };
                if menu_row(ui, glyph, text, false).clicked() {
                    let to = u16::try_from(to).unwrap_or(u16::MAX);
                    act.push(Action::Ask(Request::MoveChannel { channel, to }));
                    // Still open: it may have further to go.
                    act.push(Action::Open(Sheet::Channel(channel)));
                }
            }
        }
    });
    group(ui, |ui| {
        // The last channel stays.
        if o.can(Permission::ChannelEdit)
            && o.channels.len() > 1
            && menu_row(ui, icon::TRASH, tr("Delete…", "Удалить…"), true).clicked()
        {
            act.push(Action::OpenAdmin(AdminDialog::Delete {
                channel,
                name: settings.name.clone(),
            }));
        }
    });
}

/// What keeps some people out.
fn closed_by(ch: &Channel) -> impl Iterator<Item = &'static str> {
    let roles = ch.settings.access.as_ref().map(|_| icon::SHIELD);
    ch.locked
        .then_some(icon::LOCK_SIMPLE)
        .into_iter()
        .chain(roles)
}

/// Shown where nobody is heard.
fn no_voice() -> &'static str {
    tr("AFK, no voice here", "AFK, здесь без голоса")
}

/// How many are in the channel, and of how many if it has a limit.
fn head_count(ch: &Channel, people: usize) -> String {
    match ch.settings.limit {
        0 => people.to_string(),
        limit => format!("{people}/{limit}"),
    }
}

pub(super) fn channel_icon(i: ChannelIcon) -> &'static str {
    match i {
        ChannelIcon::Speaker => icon::SPEAKER_HIGH,
        ChannelIcon::People => icon::USERS_THREE,
        ChannelIcon::Home => icon::HOUSE,
        ChannelIcon::Globe => icon::GLOBE_HEMISPHERE_WEST,
        ChannelIcon::Game => icon::GAME_CONTROLLER,
        ChannelIcon::Sword => icon::SWORD,
        ChannelIcon::Target => icon::CROSSHAIR,
        ChannelIcon::Skull => icon::SKULL,
        ChannelIcon::Trophy => icon::TROPHY,
        ChannelIcon::Dice => icon::DICE_FIVE,
        ChannelIcon::Puzzle => icon::PUZZLE_PIECE,
        ChannelIcon::Rocket => icon::ROCKET,
        ChannelIcon::Fire => icon::FIRE,
        ChannelIcon::Lightning => icon::LIGHTNING,
        ChannelIcon::Star => icon::STAR,
        ChannelIcon::Heart => icon::HEART,
        ChannelIcon::Music => icon::MUSIC_NOTES,
        ChannelIcon::Headphones => icon::HEADPHONES,
        ChannelIcon::Film => icon::FILM_SLATE,
        ChannelIcon::Book => icon::BOOK_OPEN,
        ChannelIcon::Briefcase => icon::BRIEFCASE,
        ChannelIcon::Wrench => icon::WRENCH,
        ChannelIcon::Coffee => icon::COFFEE,
        ChannelIcon::Moon => icon::MOON,
    }
}

/// Whether there is a password, and which: lines of a [`group`].
fn lock_form(ui: &mut Ui, lock: &mut Lock, label: &str) {
    widgets::switch(ui, &mut lock.on, label);
    if lock.on {
        let hint = if lock.was {
            tr("unchanged, type a new one", "прежний, можно ввести новый")
        } else {
            tr("password for everyone", "один пароль для всех")
        };
        inset(ui, |ui| {
            let edit = TextEdit::singleline(&mut lock.password).hint_text(hint);
            widgets::input(ui, edit, f32::INFINITY, true);
        });
    }
}

/// The only field of its sheet, ready to type into.
fn password_field(ui: &mut Ui, password: &mut String) {
    let edit = TextEdit::singleline(password).password(true);
    let r = widgets::input(ui, edit, f32::INFINITY, true);
    if ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
}

/// Everything about a channel that can be chosen.
fn channel_form(ui: &mut Ui, s: &mut ChannelSettings, lock: &mut Lock, roles: &[Role]) {
    const LIMITS: [u8; 11] = [0, 2, 3, 4, 5, 6, 8, 10, 15, 20, 50];
    const IDLE: [u16; 5] = [0, 5, 15, 30, 60];
    field(
        ui,
        tr("Name", "Название"),
        &mut s.name,
        tr("up to 40 characters", "до 40 символов"),
    );
    ui.add_space(4.0);
    caption(ui, tr("Icon", "Значок"));
    let glyphs = ChannelIcon::ALL.map(channel_icon);
    if let Some(i) = widgets::glyphs(ui, &glyphs, s.icon as usize) {
        s.icon = ChannelIcon::ALL[i];
    }
    ui.add_space(6.0);
    let was = s.afk;
    let afk = tr("AFK channel, no voice", "AFK-канал, без голоса");
    if !was {
        ui.add_space(6.0);
        group(ui, |ui| {
            widgets::switch(ui, &mut s.afk, afk);
            if s.afk {
                return;
            }
            lock_form(ui, lock, tr("Password to join", "Вход по паролю"));
            let people = |n: u8| match n {
                0 => tr("No limit", "Без лимита").to_owned(),
                n => n.to_string(),
            };
            let most = tr("Most people at a time", "Лимит участников");
            widgets::pick(ui, icon::USERS_THREE, most, &people(s.limit), |ui| {
                for n in LIMITS {
                    if widgets::option(ui, &people(n), n == s.limit).clicked() {
                        s.limit = n;
                    }
                }
            });
        });
    }
    if !s.afk {
        access_form(ui, &mut s.access, roles);
        return;
    }
    if !was {
        s.idle_minutes = 30;
        s.limit = 0;
        lock.on = false;
        if s.icon == ChannelIcon::default() {
            s.icon = ChannelIcon::Moon;
        }
        if s.name.is_empty() {
            s.name = "AFK".into();
        }
    }
    let after = |n: u16| match n {
        0 => tr("never", "никогда").to_owned(),
        n => tf!("after {n} min", "через {n} мин"; n),
    };
    if was {
        ui.add_space(6.0);
        group(ui, |ui| {
            widgets::switch(ui, &mut s.afk, afk);
            let move_here = tr("Move here people who are away", "Переносить сюда отошедших");
            widgets::pick(ui, icon::MOON, move_here, &after(s.idle_minutes), |ui| {
                for n in IDLE {
                    if widgets::option(ui, &after(n), n == s.idle_minutes).clicked() {
                        s.idle_minutes = n;
                    }
                }
            });
        });
        hint(
            ui,
            tr(
                "Away: silent and not using the keyboard or the mouse.",
                "Отошёл — значит молчит и не трогает клавиатуру и мышь.",
            ),
        );
    }
    access_form(ui, &mut s.access, roles);
}

/// Which roles may enter a channel.
fn access_form(ui: &mut Ui, access: &mut Option<Vec<RoleId>>, roles: &[Role]) {
    let mut some = access.is_some();
    let was = some;
    group(ui, |ui| {
        let only = tr("Only for some roles", "Только для некоторых ролей");
        widgets::switch(ui, &mut some, only);
        if some != was {
            *access = some.then(Vec::new);
        }
        let Some(access) = access else {
            return;
        };
        let everywhere = |r: &&Role| r.settings.permissions.has(Permission::ChannelEdit);
        for r in roles.iter().filter(|r| !everywhere(r)) {
            let mut on = access.contains(&r.id);
            let before = on;
            widgets::divide(ui);
            ui.push_id(r.id.0, |ui| {
                widgets::switch(ui, &mut on, role_text(&r.settings.name));
            });
            if on && !before {
                access.push(r.id);
            } else if !on {
                access.retain(|a| *a != r.id);
            }
        }
    });
    if some {
        hint(
            ui,
            tr(
                "Those who manage channels can always join.",
                "Кто управляет каналами, может войти всегда.",
            ),
        );
    }
    if some && !was {
        // The list has just appeared, maybe below what is visible.
        ui.scroll_to_cursor(Some(Align::BOTTOM));
    }
}

fn permission_text(p: Permission) -> &'static str {
    match p {
        Permission::Speak => tr("Talk", "Говорить"),
        Permission::Chat => tr("Write in the chat", "Писать в чат"),
        Permission::ChannelEdit => tr(
            "Manage and enter all channels",
            "Все каналы: менять и входить",
        ),
        Permission::ServerEdit => tr("Set the server password", "Менять пароль сервера"),
        Permission::UserMute => tr("Mute people", "Заглушать участников"),
        Permission::UserKick => tr("Kick people", "Выгонять участников"),
        Permission::UserBan => tr("Ban people", "Банить участников"),
        Permission::RoleAssign => tr("Give and change lower roles", "Выдавать и менять роли ниже"),
        Permission::AuditRead => tr("Read the audit log", "Смотреть журнал"),
    }
}

/// Has something to do in [`App::manage_menu`].
fn manages(o: &Online) -> bool {
    use Permission::{AuditRead, ChannelEdit, RoleAssign, ServerEdit, UserBan};
    let any = [ChannelEdit, ServerEdit, RoleAssign, UserBan, AuditRead];
    any.into_iter().any(|p| o.can(p))
}

/// What a role usually allows: the roles of a new server, the lowest first.
fn usual_kinds() -> Vec<(&'static str, Permissions)> {
    let texts = [
        tr("Member: talks and writes", "Участник: говорит и пишет"),
        tr(
            "Moderator: also mutes and kicks",
            "Модератор: ещё заглушает и выгоняет",
        ),
        tr("Administrator: everything", "Администратор: всё"),
    ];
    let list = Roles::default().list;
    let allows = list.iter().rev().map(|r| r.settings.permissions);
    texts.into_iter().zip(allows).collect()
}

/// Everything about a role that can be chosen; only the permissions one has. `exact`: each
/// permission by itself.
fn role_form(ui: &mut Ui, s: &mut RoleSettings, exact: &mut bool, mine: Permissions) {
    field(
        ui,
        tr("Name", "Название"),
        &mut s.name,
        tr("up to 24 characters", "до 24 символов"),
    );
    ui.add_space(4.0);
    caption(ui, tr("Color", "Цвет"));
    if let Some(i) = widgets::swatches(ui, &c::ROLES, usize::from(s.color)) {
        s.color = i as u8;
    }
    ui.add_space(6.0);
    let mut kinds = usual_kinds();
    kinds.retain(|(_, p)| {
        Permission::ALL
            .into_iter()
            .all(|x| mine.has(x) || !p.has(x))
    });
    let is = kinds.iter().find(|(_, p)| *p == s.permissions);
    let own = tr("I choose myself", "Выберу сам");
    let now = is.filter(|_| !*exact).map(|(text, _)| *text);
    ui.add_space(4.0);
    group(ui, |ui| {
        let allows = tr("What it allows", "Что разрешено");
        widgets::pick(ui, icon::SHIELD, allows, now.unwrap_or(own), |ui| {
            for (text, p) in &kinds {
                if widgets::option(ui, text, now == Some(*text)).clicked() {
                    (s.permissions, *exact) = (*p, false);
                }
            }
            if widgets::option(ui, own, now.is_none()).clicked() {
                *exact = true;
            }
        });
        if now.is_some() {
            return;
        }
        for p in Permission::ALL {
            if mine.has(p) {
                let mut on = s.permissions.has(p);
                widgets::switch(ui, &mut on, permission_text(p));
                s.permissions.set(p, on);
            }
        }
    });
}

/// The sign of a role; the one that everyone has gets one too.
fn role_sign(roles: &Roles, id: RoleId) -> (&'static str, Color32) {
    let color = roles.get(id).map_or(c::GREY, role_color);
    role_icon(roles, id).unwrap_or((icon::USER, color))
}

/// A line of a list of roles.
fn role_row(ui: &mut Ui, o: &Online, r: &Role, value: &str, leads: bool) -> egui::Response {
    let (glyph, color) = role_sign(&o.roles, r.id);
    let line = widgets::Line {
        glyph,
        color,
        text: role_text(&r.settings.name),
        value,
        leads,
        danger: false,
    };
    widgets::line(ui, &line)
}

/// All roles, highest first.
fn roles(ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    group(ui, |ui| {
        for r in &o.roles.list {
            let note = if r.id == o.roles.default {
                tr("for newcomers", "для новичков")
            } else {
                ""
            };
            if role_row(ui, o, r, note, true).clicked() {
                act.push(Action::Open(Sheet::Role(r.id)));
            }
        }
    });
    hint(
        ui,
        tr(
            "Each role is above those below it in the list.",
            "Каждая роль старше тех, что ниже в списке.",
        ),
    );
    group(ui, |ui| {
        if menu_row(ui, icon::PLUS, tr("Create role…", "Создать роль…"), false).clicked()
        {
            let mine = o.roles.permissions(o.role());
            let usual = [Permission::Speak, Permission::Chat];
            act.push(Action::OpenAdmin(AdminDialog::Role {
                id: None,
                exact: false,
                settings: RoleSettings {
                    permissions: usual.into_iter().filter(|&p| mine.has(p)).collect(),
                    ..RoleSettings::default()
                },
            }));
        }
    });
}

fn role_menu(ui: &mut Ui, o: &Online, id: RoleId, act: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let Some(r) = o.roles.get(id) else {
        return;
    };
    let change = o.roles.can_change(o.role(), id);
    if !change {
        ui.label(secondary(tr(
            "Only a higher role can change this one.",
            "Изменить её может только роль выше.",
        )));
    }
    group(ui, |ui| {
        if !change {
            return;
        }
        if menu_row(
            ui,
            icon::PENCIL_SIMPLE,
            tr("Role settings…", "Настройки роли…"),
            false,
        )
        .clicked()
        {
            act.push(Action::OpenAdmin(AdminDialog::Role {
                id: Some(id),
                exact: false,
                settings: RoleSettings {
                    name: role_text(&r.settings.name).to_owned(),
                    ..r.settings.clone()
                },
            }));
        }
        let at = o.roles.rank(id) - 1;
        let up = (icon::ARROW_UP, tr("Move up", "Поднять выше"));
        let down = (icon::ARROW_DOWN, tr("Move down", "Опустить ниже"));
        // Not above one's own.
        let above = at.checked_sub(1).filter(|&to| to >= o.roles.rank(o.role()));
        let below = Some(at + 1).filter(|&to| to < o.roles.list.len());
        for ((glyph, text), to) in [(up, above), (down, below)] {
            let Some(to) = to else {
                continue;
            };
            if menu_row(ui, glyph, text, false).clicked() {
                let to = u16::try_from(to).unwrap_or(u16::MAX);
                act.push(Action::Ask(Request::MoveRole { role: id, to }));
                act.push(Action::Open(Sheet::Roles));
            }
        }
        if id != o.roles.default {
            let give = tr("Give to newcomers", "Выдавать новичкам");
            if menu_row(ui, icon::USER, give, false).clicked() {
                act.push(Action::Ask(Request::SetDefaultRole { role: id }));
                act.push(Action::Open(Sheet::Roles));
            }
        }
    });
    group(ui, |ui| {
        if change
            && id != o.roles.default
            && menu_row(ui, icon::TRASH, tr("Delete…", "Удалить…"), true).clicked()
        {
            act.push(Action::OpenAdmin(AdminDialog::DeleteRole {
                role: id,
                name: role_text(&r.settings.name).to_owned(),
            }));
        }
    });
}

/// The roles that `u` can be given.
fn give_role(ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    group(ui, |ui| {
        for r in &o.roles.list {
            let has = r.id == u.role;
            if !has && !o.roles.can_assign(o.role(), u.role, r.id) {
                continue;
            }
            let note = if has {
                tr("current", "сейчас")
            } else {
                ""
            };
            if role_row(ui, o, r, note, false).clicked() && !has {
                let (user, role) = (u.id, r.id);
                act.push(Action::Ask(Request::SetRole { user, role }));
            }
        }
    });
}

/// What one's role allows to do to `u`; nothing for most people.
fn user_menu(ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
    let user = u.id;
    let name = || u.nickname.clone();
    let mut add =
        |ui: &mut Ui, glyph: &str, label: &str, danger: bool, action: &dyn Fn() -> Action| {
            if menu_row(ui, glyph, label, danger).clicked() {
                act.push(action());
            }
        };
    group(ui, |ui| {
        if o.can_over(Permission::UserMute, u) {
            let (g, mute) = if u.server_muted {
                (icon::MICROPHONE, tr("Unmute", "Вернуть голос"))
            } else {
                (
                    icon::MICROPHONE_SLASH,
                    tr("Mute for everyone", "Заглушить для всех"),
                )
            };
            add(ui, g, mute, false, &|| {
                Action::Ask(Request::SetServerMute {
                    user,
                    muted: !u.server_muted,
                })
            });
        }
        if o.can_over(Permission::RoleAssign, u) {
            let label = tr("Change role…", "Сменить роль…");
            add(ui, icon::SHIELD, label, false, &|| {
                Action::Open(Sheet::GiveRole(user))
            });
        }
        if o.role() == RoleId::OWNER && user != o.me {
            add(
                ui,
                icon::CROWN_SIMPLE,
                tr("Transfer the server…", "Передать сервер…"),
                false,
                &|| Action::OpenAdmin(AdminDialog::Transfer { user, name: name() }),
            );
        }
    });
    group(ui, |ui| {
        if o.can_over(Permission::UserKick, u) {
            add(
                ui,
                icon::USER_MINUS,
                tr("Kick…", "Выгнать…"),
                true,
                &|| {
                    Action::OpenAdmin(AdminDialog::Kick {
                        user,
                        name: name(),
                        reason: String::new(),
                    })
                },
            );
        }
        if o.can_over(Permission::UserBan, u) {
            add(
                ui,
                icon::PROHIBIT,
                tr("Ban…", "Забанить…"),
                true,
                &|| {
                    Action::OpenAdmin(AdminDialog::Ban {
                        user,
                        name: name(),
                        reason: String::new(),
                        minutes: ban_terms()[0].0,
                    })
                },
            );
        }
    });
}

/// The sign of a role; none for the one that everyone has.
pub(super) fn role_icon(roles: &Roles, id: RoleId) -> Option<(&'static str, Color32)> {
    if id == RoleId::OWNER {
        return Some((icon::CROWN_SIMPLE, c::YELLOW));
    }
    let r = roles.get(id).filter(|r| r.id != roles.default)?;
    let has = |p| r.settings.permissions.has(p);
    let glyph = if has(Permission::RoleAssign) {
        icon::SHIELD_STAR
    } else if has(Permission::UserMute) || has(Permission::UserKick) || has(Permission::UserBan) {
        icon::SHIELD
    } else {
        icon::STAR
    };
    Some((glyph, role_color(r)))
}

fn role_color(r: &Role) -> Color32 {
    c::ROLES[usize::from(r.settings.color) % c::ROLES.len()]
}

/// Draws the loaded rows; returns the last one if the user asks for more.
fn pages<'a, T>(
    ui: &mut Ui,
    p: &'a Pages<T>,
    empty: &str,
    mut row: impl FnMut(&mut Ui, &T),
) -> Option<&'a T> {
    let Some(items) = &p.items else {
        ui.label(secondary(tr("Loading…", "Загрузка…")));
        return None;
    };
    group(ui, |ui| {
        if items.is_empty() {
            inset(ui, |ui| ui.label(secondary(empty)));
        }
        for i in items {
            inset(ui, |ui| row(ui, i));
        }
    });
    if p.more && secondary_button(ui, tr("Show more", "Показать ещё")).clicked() {
        items.last()
    } else {
        None
    }
}

fn ban_row(ui: &mut Ui, b: &Ban, act: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 100.0).max(100.0));
            ui.label(title(&b.nickname));
            let term = match b.until {
                0 => tr("forever", "навсегда").to_owned(),
                t => tf!("{} left", "осталось {}", time_left(t)),
            };
            let mut text = tf!("{term} · banned by {}", "{term} · забанил {}", b.by; term);
            if !b.reason.is_empty() {
                text += &format!(" · {}", b.reason);
            }
            ui.label(secondary(&text));
        });
        if widgets::tab(ui, tr("Unban", "Снять бан"), false, false).clicked() {
            act.push(Action::Ask(Request::Unban { user: b.user }));
            act.push(Action::Ask(Request::ListBans { before: 0 }));
        }
    });
}

fn audit_row(ui: &mut Ui, e: &AuditEntry) {
    let actor = match e.actor {
        0 => tr("Server console", "Консоль сервера"),
        _ => &e.actor_name,
    };
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(secondary(&time_ago(e.time)).font(regular(12.0)));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let actor = RichText::new(actor).font(semibold(14.0)).color(c::TEXT);
                ui.add(egui::Label::new(actor).truncate());
            });
        });
    });
    ui.label(secondary(&audit_text(e)));
}

fn audit_text(e: &AuditEntry) -> String {
    let (target, detail) = (&e.target_name, &e.detail);
    let because = if detail.is_empty() {
        String::new()
    } else {
        tf!(", reason: {detail}", ", причина: {detail}"; detail)
    };
    match e.action {
        AuditAction::ChannelCreated => {
            tf!("created channel “{target}”", "создание канала «{target}»"; target)
        }
        AuditAction::ChannelRenamed => tf!(
            "renamed channel “{target}” to “{detail}”",
            "переименование канала «{target}» в «{detail}»"; target, detail),
        AuditAction::ChannelDeleted => {
            tf!("deleted channel “{target}”", "удаление канала «{target}»"; target)
        }
        AuditAction::ChannelEdited => {
            tf!("changed channel “{target}”", "изменение канала «{target}»"; target)
        }
        AuditAction::ServerLocked => {
            tr("set the server password", "установка пароля сервера").into()
        }
        AuditAction::ServerUnlocked => {
            tr("removed the server password", "снятие пароля сервера").into()
        }
        AuditAction::RoleChanged => {
            // Before there were roles of the server's own, their names were these.
            let role = match detail.as_str() {
                "" | "owner" => role_name(&Roles::default(), RoleId::OWNER).to_owned(),
                "admin" => role_text("Administrator").to_owned(),
                "moderator" => role_text("Moderator").to_owned(),
                "member" => role_text("Member").to_owned(),
                name => role_text(name).to_owned(),
            };
            tf!("role for {target}: {role}", "роль для {target}: {role}"; target, role)
        }
        AuditAction::RoleCreated => {
            tf!("created role “{target}”", "создание роли «{target}»"; target)
        }
        AuditAction::RoleEdited if detail.is_empty() => {
            tf!("changed role “{target}”", "изменение роли «{target}»"; target)
        }
        AuditAction::RoleEdited => tf!(
            "renamed role “{target}” to “{detail}”",
            "переименование роли «{target}» в «{detail}»"; target, detail),
        AuditAction::RoleDeleted => {
            tf!("deleted role “{target}”", "удаление роли «{target}»"; target)
        }
        AuditAction::OwnerClaimed => tr(
            "became the owner with a token",
            "получение прав владельца по токену",
        )
        .into(),
        AuditAction::Muted => tf!("muted {target}", "заглушение {target}"; target),
        AuditAction::Unmuted => tf!("unmuted {target}", "возврат голоса {target}"; target),
        AuditAction::Kicked => {
            tf!("kicked {target}{because}", "удаление с сервера: {target}{because}"; target, because)
        }
        AuditAction::Banned => {
            let term = match e.minutes {
                0 => tr("forever", "навсегда").to_owned(),
                m => tf!("for {}", "на {}", duration(u64::from(m) * 60)),
            };
            tf!(
                "banned {target} {term}{because}",
                "бан {target} {term}{because}"; target, term, because)
        }
        AuditAction::Unbanned => tf!("unbanned {target}", "снятие бана с {target}"; target),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Until a Unix time. By this computer's clock, so only roughly.
pub(super) fn time_left(until: u64) -> String {
    duration(until.saturating_sub(unix_now()))
}

fn time_ago(time: u64) -> String {
    match unix_now().saturating_sub(time) {
        0..60 => tr("just now", "только что").into(),
        s => tf!("{} ago", "{} назад", duration(s)),
    }
}

/// In the largest whole unit, at least a minute.
pub(super) fn duration(seconds: u64) -> String {
    match seconds / 60 {
        0 => tr("1 min", "1 мин").into(),
        m @ 1..60 => tf!("{m} min", "{m} мин"; m),
        m @ 60..1440 => tf!("{} h", "{} ч", m / 60),
        m => tf!("{} d", "{} дн.", m / 1440),
    }
}

/// Messages in bubbles and events between them. True if all events were asked for.
fn messages(ui: &mut Ui, lines: &[&Line], all_events: bool, face: &dyn Fn(u32) -> u32) -> bool {
    /// Events in a row shown without asking.
    const EVENTS: usize = 2;
    /// A later message starts anew, with the name and the character.
    const PAUSE: Duration = Duration::from_secs(5 * 60);
    ui.spacing_mut().item_spacing.y = 0.0;
    let together = |a: &Line, b: &Line| {
        a.kind == Kind::Chat
            && b.kind == Kind::Chat
            && a.from.as_ref().map(|s| s.id) == b.from.as_ref().map(|s| s.id)
            && b.since.duration_since(a.since) < PAUSE
    };
    let (mut asked, mut i) = (false, 0);
    while let Some(l) = lines.get(i) {
        let before = i.checked_sub(1).map(|i| lines[i]);
        let first = before.is_none_or(|b| !together(b, l));
        if before.is_some() {
            ui.add_space(if first { 10.0 } else { 3.0 });
        }
        if l.kind == Kind::Info {
            let row = lines[i..].iter().take_while(|l| l.kind == Kind::Info);
            let row = row.count();
            let hidden = if all_events {
                0
            } else {
                row.saturating_sub(EVENTS)
            };
            if hidden > 0 {
                ui.vertical_centered(|ui| {
                    let text = tf!("Earlier events: {hidden}", "Ещё события: {hidden}"; hidden);
                    asked |= widgets::link(ui, &text).clicked();
                });
            }
            for (n, l) in lines[i + hidden..i + row].iter().enumerate() {
                if n > 0 {
                    ui.add_space(4.0);
                }
                widgets::event(ui, &l.text, false);
            }
            i += row;
            continue;
        }
        match &l.from {
            Some(from) if l.kind == Kind::Chat => {
                let last = lines.get(i + 1).is_none_or(|n| !together(l, n));
                widgets::bubble(
                    ui,
                    &widgets::Bubble {
                        face: face(from.id),
                        name: &from.name,
                        text: &l.text,
                        time: &format!("{:02}:{:02}", l.time.0, l.time.1),
                        me: from.me,
                        first,
                        last,
                    },
                );
            }
            _ => widgets::event(ui, &l.text, l.kind == Kind::Error),
        }
        i += 1;
    }
    asked
}

pub(super) fn profile_heading() -> &'static str {
    tr("Nickname and avatar", "Ник и аватарка")
}

fn no_messages(ui: &mut Ui) {
    let centre = ui.max_rect().center();
    let p = ui.painter();
    for (x, y, user) in [(-46.0, -34.0, 3), (46.0, -34.0, 5), (0.0, -44.0, 1)] {
        widgets::face(p, centre + vec2(x, y), 48.0, user, Mood::default());
    }
    let text = |y: f32, text: &str, font, color| {
        p.text(
            centre + vec2(0.0, y),
            Align2::CENTER_CENTER,
            text,
            font,
            color,
        );
    };
    text(
        16.0,
        tr("No messages yet", "Сообщений пока нет"),
        semibold(16.0),
        c::TEXT,
    );
    text(
        38.0,
        tr("Write the first one", "Напишите первое"),
        regular(13.0),
        c::TEXT_SECONDARY,
    );
}
