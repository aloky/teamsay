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
use crate::widgets::{self, group, hint, menu_row, value_row};

/// The server that everybody's lobbies are on.
const SERVER: &str = if cfg!(test) { "" } else { "teamsay.global" };
/// Another one, for trying it out; empty: no lobbies.
const OTHER: &str = "TEAMSAY_LOBBIES";
/// While the first screen is looked at.
const ASK_EVERY: Duration = Duration::from_secs(15);
/// More are shown on request.
const FEW: usize = 6;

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
    asked: Option<Instant>,
    asking: bool,
    /// Every lobby is shown, not only the first ones.
    unfolded: bool,
    pub(super) making: bool,
}

impl Default for Lobbies {
    fn default() -> Self {
        Self {
            server: std::env::var(OTHER).unwrap_or_else(|_| SERVER.into()),
            all: None,
            silent: false,
            asked: None,
            asking: false,
            unfolded: false,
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

    /// Asks for the list now and then. To be called while it is shown.
    fn ask_lobbies(&mut self, ui: &Ui) {
        // Nobody looks: the server need not know.
        if self.lobbies.asking || !ui.input(|i| i.focused) {
            return;
        }
        if let Some(wait) = self
            .lobbies
            .asked
            .and_then(|t| ASK_EVERY.checked_sub(t.elapsed()))
        {
            ui.ctx().request_repaint_after(wait);
            return;
        }
        self.lobbies.asking = true;
        self.lobbies.asked = Some(Instant::now());
        let (server, trust) = (self.lobbies.server.clone(), self.lobby_trust());
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        self.rt.spawn(async move {
            let all = lobby::list(&server, trust).await;
            let all = all.map_err(|e| format!("{e:#}"));
            let _ = tx.send(News::Lobby(LobbyNews::List(all)));
            wake();
        });
    }

    /// The list is asked for anew when it is shown again.
    pub(super) fn lobbies_changed(&mut self) {
        self.lobbies.asked = None;
    }

    pub(super) fn lobby_news(&mut self, news: LobbyNews) {
        match news {
            LobbyNews::List(answer) => {
                self.lobbies.asking = false;
                self.lobbies.silent = answer.is_err();
                // Old ones would lead nowhere.
                self.lobbies.all = answer.ok().map(|(all, fingerprint)| {
                    self.remember_lobbies(fingerprint);
                    all
                });
            }
            LobbyNews::Made(name, answer) => {
                self.lobbies.making = false;
                self.lobbies_changed();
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
        self.ask_lobbies(ui);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::caption(ui, tr("Public lobbies", "Публичные лобби"));
            let Some(all) = &self.lobbies.all else {
                hint(
                    ui,
                    if self.lobbies.silent {
                        tr("Not available right now", "Сейчас недоступны")
                    } else {
                        tr("Loading…", "Загрузка…")
                    },
                );
                return;
            };
            if all.is_empty() {
                hint(
                    ui,
                    tr(
                        "Nobody is here yet. Create a lobby and invite your friends.",
                        "Пока никого нет. Создайте лобби и позовите друзей.",
                    ),
                );
            }
            // One more line would say as much as the line it takes.
            let unfold = !self.lobbies.unfolded && all.len() > FEW + 1;
            let shown = if unfold { FEW } else { all.len() };
            let mut whole = false;
            group(ui, |ui| {
                for l in &all[..shown] {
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
                if unfold {
                    let n = all.len();
                    let text = tf!("Show all: {n}", "Показать все: {n}"; n);
                    whole = menu_row(ui, icon::ARROW_DOWN, &text, false).clicked();
                }
            });
            self.lobbies.unfolded |= whole;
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
}
