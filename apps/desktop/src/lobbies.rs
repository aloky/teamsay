//! Public lobbies on the first screen: the list of them and making one (ADR-0030).

use egui::Ui;
use teamsay_protocol::control::lobby::{
    Created, Lobby, MAX_LOBBY_NAME_CHARS, NewLobby, split_address,
};
use teamsay_protocol::control::validate_name;
use teamsay_session::link::certificate_key;
use teamsay_session::lobby;

use super::view::nickname_rule;
use super::*;
use crate::icon;
use crate::widgets::{self, group, hint, value_row};

/// The server that everybody's lobbies are on.
const SERVER: &str = if cfg!(test) { "" } else { "saypublic.novo.kg" };
/// Another one, for trying it out; empty: no lobbies.
const OTHER: &str = "TEAMSAY_LOBBIES";
/// The newest ones, on the first screen. The others are in a sheet.
const FEW: usize = 5;
/// After a lost connection; longer each time.
const AGAIN: Duration = Duration::from_secs(2);
const AGAIN_AT_MOST: Duration = Duration::from_secs(30);

type Answer<T> = Result<(T, Fingerprint), String>;

pub(super) enum LobbyNews {
    List(Answer<Vec<Lobby>>),
    /// With the name it was to have.
    Made(String, Answer<Created>),
}

pub(super) struct Lobbies {
    pub(super) server: String,
    /// `None` until the first answer.
    all: Option<Vec<Lobby>>,
    /// The last question got no answer.
    silent: bool,
    /// Tells of every change while there is somebody to see it.
    watch: Option<tokio::task::AbortHandle>,
    /// The list is in the frame being drawn.
    drawn: bool,
    /// What is looked for by name.
    search: String,
    pub(super) making: bool,
}

/// Whether the lobby is the one looked for: all words are in its name, or it is its id.
fn found(l: &Lobby, search: &str) -> bool {
    let (name, search) = (l.name.to_lowercase(), search.trim().to_lowercase());
    l.id == search || search.split_whitespace().all(|w| name.contains(w))
}

impl Default for Lobbies {
    fn default() -> Self {
        Self {
            server: std::env::var(OTHER).unwrap_or_else(|_| SERVER.into()),
            all: None,
            silent: false,
            watch: None,
            drawn: false,
            search: String::new(),
            making: false,
        }
    }
}

/// Whether the address is that of a lobby.
pub(super) fn is_lobby(address: &str) -> bool {
    split_address(address).1.is_some()
}

impl App {
    fn lobby_trust(&self) -> Trust {
        let known = self.known.get(&certificate_key(&self.lobbies.server));
        known.map_or(Trust::FirstUse, Trust::Pinned)
    }

    /// To be called while the list is shown.
    fn watch_lobbies(&mut self) {
        self.lobbies.drawn = true;
        if self.lobbies.watch.is_some() {
            return;
        }
        let (server, mut trust) = (self.lobbies.server.clone(), self.lobby_trust());
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        let task = self.rt.spawn(async move {
            let mut again = AGAIN;
            loop {
                let mut seen = None;
                let end = lobby::watch(&server, trust, |all, fingerprint| {
                    seen = Some(fingerprint);
                    let _ = tx.send(News::Lobby(LobbyNews::List(Ok((all, fingerprint)))));
                    wake();
                });
                let end = end.await;
                if let Some(fingerprint) = seen {
                    trust = Trust::Pinned(fingerprint);
                    again = AGAIN;
                }
                match end {
                    // A busy server: what it said is still true for a while.
                    Ok(()) => again = AGAIN_AT_MOST / 2,
                    Err(e) => {
                        let _ = tx.send(News::Lobby(LobbyNews::List(Err(format!("{e:#}")))));
                        wake();
                    }
                }
                tokio::time::sleep(again).await;
                again = (again * 2).min(AGAIN_AT_MOST);
            }
        });
        self.lobbies.watch = Some(task.abort_handle());
    }

    /// After every frame: without the list in it the server need not tell of changes.
    pub(super) fn lobbies_drawn(&mut self) {
        if !std::mem::take(&mut self.lobbies.drawn) {
            self.leave_lobbies();
        }
    }

    /// Nobody sees the list any more.
    pub fn leave_lobbies(&mut self) {
        if let Some(watch) = self.lobbies.watch.take() {
            watch.abort();
        }
    }

    pub(super) fn lobby_news(&mut self, news: LobbyNews) {
        match news {
            LobbyNews::List(answer) => {
                self.lobbies.silent = answer.is_err();
                // Old ones would lead nowhere.
                self.lobbies.all = answer.ok().map(|(all, fingerprint)| {
                    self.remember_lobbies(fingerprint);
                    all
                });
            }
            LobbyNews::Made(name, answer) => {
                self.lobbies.making = false;
                let why = match answer {
                    Ok((Created::Done(id), fingerprint)) => {
                        self.remember_lobbies(fingerprint);
                        // Meanwhile the user may have gone elsewhere.
                        if matches!(self.conn, Conn::Idle) {
                            let b = self.lobby_place(&id, name);
                            self.start_connect(b, Password::default());
                        }
                        return;
                    }
                    Ok((Created::Invalid, _)) => tr(
                        "the name or the password is not allowed",
                        "такое название или пароль не подходит",
                    ),
                    Ok((Created::TooMany, _)) => tr(
                        "too many from your network, try again later",
                        "из вашей сети их уже слишком много, попробуйте позже",
                    ),
                    Ok((Created::Full, _)) => tr(
                        "there is no room for another one now, try again later",
                        "сейчас нет места для ещё одного, попробуйте позже",
                    ),
                    Err(_) => tr("the server does not respond", "сервер не отвечает"),
                };
                self.connect.error = Some(tf!(
                    "Lobby not created: {why}",
                    "Лобби не создано: {why}"; why));
                self.connect.look = true;
            }
        }
    }

    fn remember_lobbies(&mut self, fingerprint: Fingerprint) {
        let key = certificate_key(&self.lobbies.server);
        if self.known.get(&key).is_none() {
            // Not saved: the next answer is remembered instead.
            let _ = self.known.remember(&key, fingerprint);
        }
    }

    pub(super) fn lobby_place(&self, id: &str, name: String) -> Bookmark {
        Bookmark {
            name,
            address: format!("{}:{id}", self.lobbies.server),
            fingerprint: String::new(),
        }
    }

    /// Whoever goes to a lobby from the first screen may not have said yet who they are.
    pub(super) fn introduced(&mut self) -> bool {
        if validate_nickname(&self.cfg.nickname).is_some() {
            return true;
        }
        let Some(nick) = validate_nickname(&self.connect.nickname) else {
            self.connect.open = true;
            self.connect.error = Some(nickname_rule().into());
            self.connect.look = true;
            return false;
        };
        self.introduce(nick);
        true
    }

    pub(super) fn new_lobby(&mut self) {
        if !self.introduced() {
            return;
        }
        self.connect.error = None;
        let nick = &self.cfg.nickname;
        let name = tf!("{nick}’s lobby", "Лобби: {nick}"; nick);
        self.admin_dialog = Some(AdminDialog::Lobby {
            name: name.chars().take(MAX_LOBBY_NAME_CHARS).collect(),
            password: String::new(),
            listed: true,
        });
    }

    /// `None`: something is not as it should be.
    pub(super) fn lobby_wanted(name: &str, password: &str, listed: bool) -> Option<Action> {
        let name = validate_name(name, MAX_LOBBY_NAME_CHARS)?;
        let password = Password(password.to_owned());
        password.is_valid().then_some(Action::MakeLobby {
            name,
            password,
            listed,
        })
    }

    pub(super) fn make_lobby(&mut self, name: String, password: Password, listed: bool) {
        if self.lobbies.making {
            return;
        }
        self.lobbies.making = true;
        self.connect.error = None;
        let new = NewLobby {
            name: name.clone(),
            password,
            listed,
            owner: self.load_identity().key.public_key(),
        };
        let (server, trust) = (self.lobbies.server.clone(), self.lobby_trust());
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        self.rt.spawn(async move {
            let made = lobby::create(&server, trust, new).await;
            let made = made.map_err(|e| format!("{e:#}"));
            let _ = tx.send(News::Lobby(LobbyNews::Made(name, made)));
            wake();
        });
    }

    /// On the first screen.
    pub(super) fn lobby_list(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        if self.lobbies.server.is_empty() {
            return;
        }
        self.watch_lobbies();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::caption(ui, tr("Public lobbies", "Публичные лобби"));
            let Some(all) = &self.lobbies.all else {
                hint(ui, self.no_lobbies());
                return;
            };
            if all.is_empty() {
                hint(ui, self.no_lobbies());
                return;
            }
            group(ui, |ui| {
                for l in all.iter().take(FEW) {
                    self.lobby_row(ui, l, act);
                }
                let find = tr("Find a lobby", "Найти лобби");
                let n = all.len().to_string();
                if widgets::page_row(ui, icon::MAGNIFYING_GLASS, find, &n).clicked() {
                    act.push(Action::FindLobby);
                }
            });
        });
        ui.add_space(2.0);
        if self.lobbies.making {
            hint(ui, tr("Creating the lobby…", "Создаём лобби…"));
        } else if self.lobbies.all.is_some() {
            let create = tr("Create a lobby", "Создать лобби");
            if widgets::secondary_button(ui, create).clicked() {
                act.push(Action::NewLobby);
            }
        }
    }

    fn no_lobbies(&self) -> &'static str {
        match &self.lobbies.all {
            Some(_) => tr(
                "Nobody is here yet. Create a lobby and invite your friends.",
                "Пока никого нет. Создайте лобби и позовите друзей.",
            ),
            None if self.lobbies.silent => tr("Not available right now", "Сейчас недоступны"),
            None => tr("Loading…", "Загрузка…"),
        }
    }

    fn lobby_row(&self, ui: &mut Ui, l: &Lobby, act: &mut Vec<Action>) {
        let glyph = if l.locked {
            icon::LOCK_SIMPLE
        } else {
            icon::USERS_THREE
        };
        let people = format!("{}/{}", l.people, l.limit);
        if value_row(ui, glyph, &l.name, &people, false).clicked() {
            act.push(Action::EnterLobby(self.lobby_place(&l.id, l.name.clone())));
        }
    }

    #[cfg(test)]
    pub(super) fn lobbies_watched(&self) -> bool {
        self.lobbies.watch.is_some()
    }

    pub(super) fn look_for_lobbies(&mut self) {
        self.lobbies.search.clear();
        self.sheet = Some(Sheet::Lobbies);
    }

    /// In a sheet: all of them, or those with the name looked for.
    pub(super) fn find_lobby(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        let edit = egui::TextEdit::singleline(&mut self.lobbies.search)
            .hint_text(tr("Name of the lobby", "Название лобби"));
        let r = widgets::input(ui, edit, f32::INFINITY, true);
        if ui.memory(|m| m.focused().is_none()) {
            r.request_focus();
        }
        ui.add_space(8.0);
        // The sheet keeps its height, so that the field does not move while one types.
        let height = (ui.ctx().content_rect().height() - 250.0).clamp(120.0, 420.0);
        let area = egui::ScrollArea::vertical()
            .id_salt("found")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        let area = area.show(ui, |ui| {
            let all = self.lobbies.all.as_deref().unwrap_or_default();
            if all.is_empty() {
                hint(ui, self.no_lobbies());
                return;
            }
            let search = &self.lobbies.search;
            let some = all.iter().filter(|l| found(l, search));
            let some: Vec<_> = some.collect();
            if some.is_empty() {
                hint(ui, tr("No such lobby", "Такого лобби нет"));
                return;
            }
            group(ui, |ui| {
                for l in some {
                    self.lobby_row(ui, l, act);
                }
            });
        });
        widgets::round_ends(ui, &area, crate::theme::c::SECTION);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lobbies_are_found_by_words_and_by_id() {
        let l = Lobby {
            id: "k7f3q2".into(),
            name: "Ночной Рейд 2".into(),
            people: 1,
            limit: 50,
            locked: false,
        };
        for yes in ["", " ", "рейд", "НОЧ", "2 ночной", "K7F3Q2"] {
            assert!(found(&l, yes), "{yes:?}");
        }
        for no in ["день", "рейд 3", "k7f3"] {
            assert!(!found(&l, no), "{no:?}");
        }
    }
}
