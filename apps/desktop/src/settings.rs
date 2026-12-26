//! The settings of the user and the app. There is no button to save them: what is changed
//! takes effect at once.

use egui::Ui;

use super::view::{app_heading, fault, nickname_rule, profile_heading};
use super::*;
use crate::config::{Corner, OverlayMode};
use crate::icon;
use crate::lang::Lang;
use crate::widgets::{
    self, Head, caption, enter_pressed, field, group, hint, inset, primary_button, secondary, sheet,
};

/// Keys offered for push-to-talk (any `device_query` key name also works in the file).
#[cfg(not(target_os = "macos"))]
const PTT_KEYS: [&str; 12] = [
    "CapsLock", "LAlt", "RAlt", "LControl", "RControl", "LShift", "Grave", "V", "B", "F13",
    "Mouse4", "Mouse5",
];
#[cfg(target_os = "macos")]
const PTT_KEYS: [&str; 10] = [
    "ROption", "LOption", "RCommand", "LControl", "RControl", "LShift", "Grave", "V", "B", "F13",
];

impl App {
    pub(super) fn settings_dialog(&mut self, ui: &Ui) {
        let Some(form) = &mut self.settings else {
            return;
        };
        let was_checking = matches!(&form.check, Some(c) if start::check_level(Some(c)).is_some());
        let page = form.page;
        // The one others see now.
        let shown = match &self.conn {
            Conn::Online(o) => o.face(o.me),
            _ => self.cfg.face.unwrap_or(0),
        };
        let heading = match page {
            SettingsPage::Profile => Head::new(icon::USER, profile_heading()),
            SettingsPage::Voice => Head::new(
                icon::MICROPHONE,
                tr("Microphone and sound", "Микрофон и звук"),
            ),
            SettingsPage::App => Head::new(icon::WRENCH, app_heading()),
        };
        let mut rename = false;
        let (_, gone) = sheet(ui, "settings", &heading, |ui| {
            match page {
                SettingsPage::Profile => {
                    let reel = form.reel.get_or_insert_with(|| Reel::new(shown));
                    group(ui, |ui| {
                        // The row goes on up to the edges.
                        let around = egui::Margin::symmetric(14, 14);
                        let frame = egui::Frame::new().inner_margin(around);
                        frame.show(ui, |ui| reel.show(ui, c::ROW));
                    });
                    let another = tr("Random avatar", "Случайная аватарка");
                    if widgets::sign_button(ui, icon::DICE_FIVE, another).clicked() {
                        reel.spin(ui);
                    }
                    ui.add_space(10.0);
                    let hint = tr("how others see you", "как вас будут видеть");
                    field(ui, hint, &mut form.draft.nickname, "");
                    match validate_nickname(&form.draft.nickname) {
                        None => fault(ui, nickname_rule()),
                        Some(nick) if nick != self.cfg.nickname => {
                            ui.add_space(4.0);
                            let save = tr("Save the nickname", "Сохранить ник");
                            rename = primary_button(ui, save).clicked() || enter_pressed(ui);
                        }
                        Some(_) => {}
                    }
                    return;
                }
                SettingsPage::Voice => {
                    voice_form(ui, form);
                    return;
                }
                SettingsPage::App => {}
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let language = tr("Language", "Язык");
            group(ui, |ui| {
                let now = form.draft.language;
                widgets::pick(
                    ui,
                    icon::GLOBE_HEMISPHERE_WEST,
                    language,
                    now.name(),
                    |ui| {
                        for l in Lang::ALL {
                            if widgets::option(ui, l.name(), now == l).clicked() {
                                form.draft.language = l;
                            }
                        }
                    },
                );
            });
            caption(ui, tr("Window", "Окно"));
            group(ui, |ui| {
                widgets::switch(
                    ui,
                    &mut form.draft.close_to_tray,
                    tr("Keep running when closed", "Работать после закрытия"),
                );
                widgets::switch(
                    ui,
                    &mut form.draft.minimize_to_tray,
                    tr("Minimize to the tray", "Сворачивать в трей"),
                );
            });
            if cfg!(windows) {
                overlay_form(ui, &mut form.draft);
            }
            group(ui, |ui| {
                widgets::switch(
                    ui,
                    &mut form.draft.updates,
                    tr("Look for updates", "Искать обновления"),
                );
            });
        });
        if was_checking != matches!(&form.check, Some(c) if start::check_level(Some(c)).is_some()) {
            self.sync_gate();
        }
        // While something is held it is not chosen yet.
        if !ui.input(|i| i.pointer.any_down()) {
            self.apply_settings(rename);
        }
        // The answer of the server is a notice, and those are under the sheet.
        if gone || rename {
            self.settings = None;
            self.sync_gate();
        }
    }

    /// Everything takes effect as soon as it is changed; a nickname when it is typed to the end.
    fn apply_settings(&mut self, rename: bool) {
        let Some(form) = &self.settings else {
            return;
        };
        let worn = form.reel.as_ref().filter(|r| r.rests()).map(Reel::face);
        let page = form.page;
        let draft = form.draft.clone();
        if let Some(face) = worn {
            let shown = match &self.conn {
                Conn::Online(o) => o.face(o.me),
                _ => self.cfg.face.unwrap_or(0),
            };
            if face != shown {
                self.wear(face);
            }
        }
        if rename && let Some(nick) = validate_nickname(&draft.nickname) {
            self.connect.nickname.clone_from(&nick);
            self.rename(nick);
        }
        let new = Config {
            language: draft.language,
            input: draft.input,
            output: draft.output,
            ptt: draft.ptt,
            voice: draft.voice,
            threshold: draft.threshold,
            denoise: draft.denoise,
            echo: draft.echo,
            even: draft.even,
            sounds: draft.sounds,
            updates: draft.updates,
            // Whoever has seen the switch knows.
            close_asked: self.cfg.close_asked || page == SettingsPage::App,
            close_to_tray: draft.close_to_tray,
            minimize_to_tray: draft.minimize_to_tray,
            overlay: draft.overlay,
            overlay_corner: draft.overlay_corner,
            ..self.cfg.clone()
        };
        if new == self.cfg {
            return;
        }
        let before = self.audio_settings();
        self.cfg = new;
        self.save_config();
        lang::set(self.cfg.language);
        let now = self.audio_settings();
        if now.needs_restart(&before) {
            self.restart_audio();
        } else {
            now.tune(&self.shared.gate);
        }
        self.shared
            .control
            .even
            .store(self.cfg.even, Ordering::Relaxed);
        self.sync_gate();
        self.look_for_update();
    }
}

/// Devices, when the microphone is open, and a check of it.
fn voice_form(ui: &mut Ui, form: &mut SettingsForm) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let draft = &mut form.draft;
    group(ui, |ui| {
        let name = tr("Microphone", "Микрофон");
        device_pick(ui, icon::MICROPHONE, name, &mut draft.input, &form.inputs);
        widgets::switch(
            ui,
            &mut draft.denoise,
            tr("Noise suppression", "Шумоподавление"),
        );
        widgets::switch(
            ui,
            &mut draft.echo,
            tr("Echo cancellation", "Подавление эха"),
        );
    });
    group(ui, |ui| {
        let name = tr("Speakers or headphones", "Динамики или наушники");
        device_pick(ui, icon::HEADPHONES, name, &mut draft.output, &form.outputs);
        widgets::switch(
            ui,
            &mut draft.even,
            tr("Everybody equally loud", "Все одинаково громко"),
        );
        widgets::switch(
            ui,
            &mut draft.sounds,
            tr("Sounds when people come and go", "Звуки входа и выхода"),
        );
    });
    let modes = [
        ("Push-to-talk", false, false),
        (tr("When I talk", "Когда я говорю"), true, false),
        (tr("Always", "Всегда"), true, true),
    ];
    let now = match (draft.ptt.is_empty(), draft.voice) {
        (false, _) => 0,
        (true, true) => 1,
        (true, false) => 2,
    };
    let level = start::check_level(form.check.as_ref());
    group(ui, |ui| {
        let name = tr("Voice transmission", "Передача голоса");
        ui.push_id("mode", |ui| {
            widgets::pick(ui, icon::CHAT_CIRCLE_TEXT, name, modes[now].0, |ui| {
                for (i, (name, free, always)) in modes.into_iter().enumerate() {
                    if widgets::option(ui, name, i == now).clicked() && i != now {
                        draft.ptt = if free {
                            String::new()
                        } else {
                            DEFAULT_PTT.into()
                        };
                        draft.voice = !always;
                    }
                }
            });
        });
        if !draft.ptt.is_empty() {
            let key = draft.ptt.clone();
            widgets::divide(ui);
            inset(ui, |ui| {
                widgets::choice(ui, &key, |ui| {
                    for k in PTT_KEYS {
                        if widgets::option(ui, k, draft.ptt == k).clicked() {
                            draft.ptt = k.to_owned();
                        }
                    }
                });
                ui.label(secondary(tr(
                    "The key also works while the window is in the background or a game is open.",
                    "Клавиша работает и когда окно в фоне или открыта игра.",
                )));
                if cfg!(target_os = "macos") {
                    ui.label(secondary(tr(
                        "Allow this for TeamSay: System Settings → Privacy & Security → Accessibility.",
                        "Разрешите это TeamSay: Системные настройки → Конфиденциальность \
                         и безопасность → Универсальный доступ.",
                    )));
                }
            });
        } else if draft.voice {
            inset(ui, |ui| start::threshold_form(ui, draft, level));
        }
        if let Some(level) = level.filter(|_| !draft.ptt.is_empty() || !draft.voice) {
            inset(ui, |ui| start::meter(ui, level));
        }
    });
    ui.spacing_mut().item_spacing.y = 6.0;
    start::check_form(ui, draft, &mut form.check);
}

/// Names over games and other programs.
fn overlay_form(ui: &mut Ui, draft: &mut Config) {
    let mode = |m: OverlayMode| match m {
        OverlayMode::Off => tr("Off", "Выключен"),
        OverlayMode::Talking => tr("Those who are talking", "Кто говорит"),
        OverlayMode::Everyone => tr("Everyone in the channel", "Все в канале"),
    };
    let corner = |x: Corner| match x {
        Corner::TopLeft => tr("Top left", "Слева сверху"),
        Corner::TopRight => tr("Top right", "Справа сверху"),
        Corner::BottomLeft => tr("Bottom left", "Слева снизу"),
        Corner::BottomRight => tr("Bottom right", "Справа снизу"),
    };
    group(ui, |ui| {
        let name = tr("Overlay in games", "Оверлей в играх");
        widgets::pick(ui, icon::GAME_CONTROLLER, name, mode(draft.overlay), |ui| {
            for m in OverlayMode::ALL {
                if widgets::option(ui, mode(m), draft.overlay == m).clicked() {
                    draft.overlay = m;
                }
            }
        });
        if draft.overlay != OverlayMode::Off {
            inset(ui, |ui| {
                widgets::choice(ui, corner(draft.overlay_corner), |ui| {
                    for x in Corner::ALL {
                        if widgets::option(ui, corner(x), draft.overlay_corner == x).clicked() {
                            draft.overlay_corner = x;
                        }
                    }
                });
            });
        }
    });
    if draft.overlay != OverlayMode::Off {
        hint(
            ui,
            tr(
                "Shown while another program is in front. In the game choose a borderless window: exclusive full screen covers it.",
                "Виден, пока открыта другая программа. В игре выберите окно без рамки: полноэкранный режим его закроет.",
            ),
        );
    }
}

fn device_pick(ui: &mut Ui, glyph: &str, name: &str, value: &mut String, names: &[String]) {
    let default = tr("Default", "По умолчанию");
    let shown = if value.is_empty() {
        default.to_owned()
    } else {
        value.clone()
    };
    ui.push_id(name, |ui| {
        widgets::pick(ui, glyph, name, &shown, |ui| {
            if widgets::option(ui, default, value.is_empty()).clicked() {
                value.clear();
            }
            for n in names {
                if widgets::option(ui, n, value == n).clicked() {
                    value.clone_from(n);
                }
            }
        });
    });
}
