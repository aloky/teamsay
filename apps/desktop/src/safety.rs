//! Whether nobody is between the user and the others: keys that are not genuine, and codes to
//! compare (ADR-0031).

use egui::{Color32, RichText, Ui};
use teamsay_transport::seal::{is_genuine, safety_code};

use super::*;
use crate::icon;
use crate::theme::c;
use crate::widgets::{self, group, hint, page_row};

pub(super) fn code_heading() -> &'static str {
    tr("Safety code", "Код безопасности")
}

impl App {
    pub(super) fn check_everybody(&mut self) {
        let all = self.online().map(|o| o.users.keys().copied().collect());
        let all: Vec<u32> = all.unwrap_or_default();
        self.check_keys(&all);
    }

    /// Of those who have just come: warns of keys that are not what they should be.
    pub(super) fn check_keys(&mut self, users: &[u32]) {
        let mut warnings = Vec::new();
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        for id in users.iter().filter(|id| **id != o.me) {
            let Some(u) = o.users.get(id) else {
                continue;
            };
            let name = &u.nickname;
            if is_genuine(&o.link.fingerprint, &u.identity, &u.card) {
                o.doubtful.remove(id);
                if self.compared.is_imitated(&u.identity, name) {
                    warnings.push(tf!(
                        "{name} has another key than the {name} you compared codes with. It is a new key, or somebody else under this name.",
                        "У {name} другой ключ, не тот, что при сверке кодов. Это новый ключ или кто-то другой под этим именем."; name));
                }
            } else {
                o.doubtful.insert(*id);
                warnings.push(tf!(
                    "The encryption key of {name} is not genuine: you will not hear or read each other. Somebody may be intercepting the connection to this server.",
                    "Ключ шифрования {name} не подлинный: вы не услышите и не прочтёте друг друга. Возможно, кто-то перехватывает соединение с этим сервером."; name));
            }
        }
        for text in warnings {
            self.error(text);
        }
    }

    pub(super) fn set_compared(&mut self, user: u32, same: bool) {
        let Some(u) = self.online().and_then(|o| o.users.get(&user)).cloned() else {
            return;
        };
        if let Err(e) = self.compared.set(u.identity, &u.nickname, same) {
            self.error(tf!("Could not save: {e}", "Не удалось сохранить: {e}"; e));
        }
        self.sheet = Some(Sheet::User(user));
    }

    /// For the person's menu.
    pub(super) fn key_fact(&self, o: &Online, u: &User) -> Option<(&'static str, &str, Color32)> {
        if u.id == o.me {
            None
        } else if o.doubtful.contains(&u.id) {
            let text = tr("key not genuine", "ключ не подлинный");
            Some((icon::WARNING, text, c::RED))
        } else if self.compared.has(&u.identity) {
            let text = tr("code compared", "код сверен");
            Some((icon::CHECK_CIRCLE, text, c::GREEN))
        } else {
            None
        }
    }

    pub(super) fn code_row(&self, ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
        // There is nothing to compare: the key is not theirs.
        if o.doubtful.contains(&u.id) {
            return;
        }
        if page_row(ui, icon::LOCK_SIMPLE, code_heading(), "").clicked() {
            act.push(Action::Open(Sheet::Code(u.id)));
        }
    }

    pub(super) fn code_page(&self, ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
        let name = &u.nickname;
        hint(
            ui,
            &tf!(
            "Voice and chat are encrypted from you to {name}; the server cannot open them. To be sure that nobody is in between, compare this code with {name} in person or in another messenger. It must be the same for both.",
            "Голос и чат зашифрованы от вас до {name}, сервер не может их открыть. Чтобы убедиться, что между вами никого нет, сверьте этот код с {name} лично или в другом мессенджере. Он должен совпасть у обоих."; name),
        );
        group(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                for line in safety_code(&o.link.identity, &u.identity).chunks(4) {
                    ui.label(
                        RichText::new(line.join("  "))
                            .font(crate::theme::regular(18.0))
                            .color(c::TEXT),
                    );
                }
                ui.add_space(10.0);
            });
        });
        ui.add_space(4.0);
        if self.compared.has(&u.identity) {
            let forget = tr("Remove the mark", "Снять отметку");
            if widgets::secondary_button(ui, forget).clicked() {
                act.push(Action::Compared(u.id, false));
            }
        } else if widgets::primary_button(ui, tr("The codes match", "Коды совпадают")).clicked()
        {
            act.push(Action::Compared(u.id, true));
        }
    }
}
