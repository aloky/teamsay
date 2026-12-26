//! The button that updates the server (ADR-0024). Only its owner sees it.

use egui::Ui;
use teamsay_protocol::control::upkeep::{About, Ask};
use teamsay_transport::control::upkeep;

use super::*;
use crate::icon;
use crate::update::Version;
use crate::widgets::menu_row;

const ASK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 3000 });
/// The server gives up after 15 minutes.
const LONGEST: Duration = Duration::from_secs(16 * 60);
const HELP: &str = "https://teamsay.novo.kg/#server";

/// What the owner knows about the server they are connected to.
#[derive(Default)]
pub(super) struct Upkeep {
    about: Option<About>,
    /// The question under way or answered; 0: not asked on this connection.
    question: u32,
    /// The version it is to get, and since when.
    updating: Option<(Version, Instant)>,
}

impl Upkeep {
    /// Another connection: the answer may be another one.
    pub(super) fn forget(&mut self) {
        self.question = 0;
    }
}

impl Online {
    /// An older version than `newest`.
    fn outdated(&self, newest: Version) -> Option<&About> {
        let about = self.upkeep.about.as_ref()?;
        let old = Version::parse(&about.version)? < newest;
        (old && self.role() == RoleId::OWNER).then_some(about)
    }
}

impl App {
    /// The newest version this app knows of.
    fn newest(&self) -> Version {
        match self.update {
            Update::Found(v) | Update::Loading(v) => v.max(Version::current()),
            Update::None => Version::current(),
        }
    }

    pub(super) fn ask_server_once(&mut self) {
        // The owner of a lobby has no server to update.
        let due = |o: &Online| {
            o.upkeep.question == 0 && o.role() == RoleId::OWNER && !is_lobby(&o.address)
        };
        if self.online().is_some_and(due) {
            self.ask_server(Ask::About, Duration::ZERO);
        }
    }

    fn ask_server(&mut self, ask: Ask, after: Duration) {
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        self.questions += 1;
        let question = self.questions;
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        o.upkeep.question = question;
        let conn = o.link.conn();
        self.rt.spawn(async move {
            tokio::time::sleep(after).await;
            let about = upkeep(&conn, ask).await;
            let _ = tx.send(News::Server(question, about));
            wake();
        });
    }

    pub(super) fn update_server(&mut self) {
        let to = self.newest();
        if let Conn::Online(o) = &mut self.conn {
            o.upkeep.updating = Some((to, Instant::now()));
            self.ask_server(Ask::Update, Duration::ZERO);
        }
    }

    pub(super) fn server_answered(&mut self, question: u32, about: Option<About>) {
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        if o.upkeep.question != question {
            return;
        }
        if about.is_some() {
            o.upkeep.about.clone_from(&about);
        }
        let Some((to, since)) = o.upkeep.updating else {
            return;
        };
        let late = since.elapsed() > LONGEST;
        // No answer: it is just starting again.
        if about.as_ref().is_none_or(|a| a.busy) && !late {
            self.ask_server(Ask::About, ASK_AGAIN);
            return;
        }
        o.upkeep.updating = None;
        let about = about.unwrap_or_default();
        match Version::parse(&about.version) {
            Some(v) if v >= to => {
                self.done(tf!("The server is updated to {v}", "Сервер обновлён до {v}"; v));
            }
            _ => {
                let mut why = about.problem;
                if why.is_empty() {
                    why = tr("no answer", "нет ответа").into();
                    if !late {
                        why = tr("the new version is not there yet", "новой версии ещё нет").into();
                    }
                }
                self.error(tf!(
                    "The server was not updated: {why}",
                    "Сервер не обновлён: {why}"; why));
            }
        }
    }

    pub(super) fn server_update_waits(&self) -> bool {
        self.online()
            .is_some_and(|o| o.outdated(self.newest()).is_some())
    }

    pub(super) fn server_update_row(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        let Some(o) = self.online() else {
            return;
        };
        let v = self.newest();
        if o.upkeep.updating.is_some() {
            let text = tr("Updating the server…", "Обновление сервера…");
            crate::widgets::busy_row(ui, icon::DOWNLOAD_SIMPLE, text);
            return;
        }
        let Some(about) = o.outdated(v) else {
            return;
        };
        let text = if about.can_update {
            tf!("Update the server to {v}…", "Обновить сервер до {v}…"; v)
        } else {
            tf!("New server version {v}: how to update", "Новая версия сервера {v}: как обновить"; v)
        };
        if menu_row(ui, icon::DOWNLOAD_SIMPLE, &text, false).clicked() {
            if about.can_update {
                act.push(Action::OpenAdmin(AdminDialog::UpdateServer));
            } else {
                crate::platform::open_page(HELP);
            }
        }
    }
}
