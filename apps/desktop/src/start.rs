//! Getting in and staying current: invite links, the user's key on another computer,
//! updates, the microphone check and how loud single people are.

use egui::Ui;
use teamsay_protocol::control::upkeep::{Faces, Renamed};
use teamsay_session::audio::MicCheck;

use super::view::{fault, nickname_rule};
use super::*;
use crate::config::{DEFAULT_THRESHOLD, Volume};
use crate::icon;
use crate::invite::Invite;
use crate::update::{self, Version};
use crate::widgets::{self, Answer, Head, field, group, hint, menu_row, question, secondary};

/// How often to look for a new version, at most.
const LOOK_FOR_UPDATE: Duration = Duration::from_secs(24 * 60 * 60);
/// The quietest end of the meter, dBFS.
const QUIETEST: f32 = -70.0;

/// Where the update is.
#[derive(Default)]
pub(super) enum Update {
    #[default]
    None,
    Found(Version),
    Loading(Version),
}

pub(super) enum News {
    Found(Version),
    Installed,
    Failed(String),
    /// The answer to a question with this number.
    Server(u32, Option<teamsay_protocol::control::upkeep::About>),
    /// What the server said to this nickname; `None`: it is too old to understand.
    Renamed(String, Option<Renamed>),
    /// The connection and who has chosen which character.
    Faces(usize, Option<Faces>),
}

/// Asks before joining: a link may come from anyone.
pub(super) struct InviteDialog {
    invite: Invite,
    nickname: String,
    error: bool,
}

#[derive(Default)]
pub(super) struct KeyDialog {
    code: String,
    wrong: bool,
}

#[cfg(test)]
impl KeyDialog {
    pub(super) fn set(&mut self, code: &str) {
        self.code = code.to_owned();
    }
}

/// The microphone is being checked, or could not be.
pub(super) struct Check {
    running: Result<MicCheck, String>,
    /// Input and output it was started with.
    devices: (String, String),
}

impl App {
    // ----- invites -----

    /// A link from the browser or the command line.
    pub fn open_invite(&mut self, link: &str) {
        match Invite::parse(link) {
            Some(invite) => self.ask_to_join(invite),
            None => {
                let text = tr(
                    "This invite link is damaged",
                    "Эта ссылка-приглашение повреждена",
                );
                self.connect.error = Some(text.into());
                self.error(text.into());
            }
        }
    }

    fn ask_to_join(&mut self, invite: Invite) {
        let key = server_key(&invite.address);
        if self.online().is_some_and(|o| server_key(&o.address) == key) {
            self.info(tr("You are already on this server", "Вы уже на этом сервере").into());
            return;
        }
        self.sheet = None;
        self.invite = Some(InviteDialog {
            invite,
            nickname: self.cfg.nickname.clone(),
            error: false,
        });
    }

    /// What to connect to; a certificate seen before counts more than a link.
    pub(super) fn invited(&self, invite: &Invite) -> Bookmark {
        let known = self.known.get(&server_key(&invite.address)).is_some();
        let fingerprint = invite.fingerprint.filter(|_| !known);
        Bookmark {
            name: invite.address.clone(),
            address: invite.address.clone(),
            fingerprint: fingerprint.map_or_else(String::new, |f| f.to_string()),
        }
    }

    pub(super) fn invite_dialog(&mut self, ui: &Ui) {
        let leaving = self.online().map(|o| o.server_name.clone());
        let Some(d) = &mut self.invite else {
            return;
        };
        let known = self.cfg.bookmarks.iter().find(|b| {
            b.name != b.address && server_key(&b.address) == server_key(&d.invite.address)
        });
        let heading = tr("Join this server?", "Войти на этот сервер?");
        let join = (tr("Join", "Войти"), false);
        let head = Head::new(icon::USER_PLUS, heading).middle();
        let head = head.note(match known {
            Some(b) => format!("{} · {}", b.name, d.invite.address),
            None => d.invite.address.clone(),
        });
        let ((), mut chosen) = question(ui, "invite", &head, join, |ui| {
            field(
                ui,
                tr("Nickname", "Ник"),
                &mut d.nickname,
                tr("how others see you", "как вас будут видеть"),
            );
            if d.error {
                fault(ui, nickname_rule());
            }
            if let Some(name) = &leaving {
                ui.label(secondary(&tf!(
                    "You will leave “{name}”.",
                    "Вы выйдете с «{name}»."; name)));
            }
        });
        if chosen.is_none() && widgets::enter_pressed(ui) {
            chosen = Some(Answer::Yes);
        }
        match chosen {
            Some(Answer::Yes) => {
                let Some(nick) = validate_nickname(&d.nickname) else {
                    d.error = true;
                    return;
                };
                let invite = d.invite.clone();
                self.invite = None;
                self.connect.nickname.clone_from(&nick);
                self.cfg.nickname = nick;
                self.save_config();
                let b = self.invited(&invite);
                self.actions.push(Action::Connect(b));
            }
            Some(Answer::No) => self.invite = None,
            None => {}
        }
    }

    pub(super) fn copy_invite(&mut self) {
        let Some(o) = self.online() else {
            return;
        };
        let invite = Invite {
            address: o.address.clone(),
            fingerprint: Some(o.link.fingerprint),
        };
        self.clipboard = Some(invite.link());
        self.done(if invite.is_local() {
            tr(
                "Invite link copied. It works only inside your network",
                "Ссылка скопирована. Она работает только внутри вашей сети",
            )
            .into()
        } else {
            tr(
                "Invite link copied, send it to your friends",
                "Ссылка скопирована, отправьте её друзьям",
            )
            .into()
        });
    }

    // ----- the key -----

    fn load_identity(&mut self) -> &crate::identity::Identity {
        self.identity
            .get_or_insert_with(crate::identity::load_or_create)
    }

    pub(super) fn key_menu(ui: &mut Ui, act: &mut Vec<Action>) {
        hint(
            ui,
            tr(
                "Servers know you by a secret key on this computer. Take it to another one to stay the same person there, with your role.",
                "Серверы узнают вас по секретному ключу на этом компьютере. Перенесите его на другой, чтобы остаться собой и сохранить роль.",
            ),
        );
        group(ui, |ui| {
            let copy = tr("Copy my key…", "Скопировать мой ключ…");
            if menu_row(ui, icon::KEY, copy, false).clicked() {
                act.push(Action::CopyKey);
            }
            let enter = tr(
                "Use a key from another computer…",
                "Ввести ключ с другого компьютера…",
            );
            if menu_row(ui, icon::PENCIL_SIMPLE, enter, false).clicked() {
                act.push(Action::EnterKey);
            }
        });
    }

    /// What the key is worth is said before it is copied, not after.
    pub(super) fn copy_key_dialog(&mut self, ui: &Ui) {
        if !self.copying_key {
            return;
        }
        let heading = tr("Copy the key?", "Скопировать ключ?");
        let yes = (tr("Copy", "Скопировать"), true);
        let ((), chosen) = question(
            ui,
            "copy-key",
            &Head::new(icon::KEY, heading).middle(),
            yes,
            |ui| {
                super::view::words(ui, |ui| {
                    ui.label(secondary(tr(
                "Whoever has this key can act as you on every server, with your role. It is only for your own computers: never send it to anybody, whoever asks.",
                "С этим ключом можно войти от вашего имени на любой сервер и с вашей ролью. Он только для ваших компьютеров: никому его не отправляйте, кто бы ни просил.",
            )))
                });
            },
        );
        match chosen {
            Some(Answer::Yes) => {
                self.copying_key = false;
                self.copy_key();
            }
            Some(Answer::No) => self.copying_key = false,
            None => {}
        }
    }

    fn copy_key(&mut self) {
        let copied = self.load_identity().key.to_code();
        match copied
            .map_err(|e| e.to_string())
            .and_then(crate::identity::copy)
        {
            Ok(()) => self.done(
                tr(
                    "Key copied. In a minute it is gone from the clipboard",
                    "Ключ скопирован. Через минуту он исчезнет из буфера обмена",
                )
                .into(),
            ),
            Err(e) => self.error(e),
        }
    }

    pub(super) fn key_dialog(&mut self, ui: &Ui) {
        let Some(d) = &mut self.key_dialog else {
            return;
        };
        let heading = tr("Key from another computer", "Ключ с другого компьютера");
        let yes = (tr("Replace", "Заменить"), true);
        let ((), chosen) = question(
            ui,
            "key",
            &Head::new(icon::KEY, heading).middle(),
            yes,
            |ui| {
                field(ui, tr("Key", "Ключ"), &mut d.code, "teamsay-key-…");
                if d.wrong {
                    fault(
                        ui,
                        tr(
                            "This is not a complete key. Copy it again on the other computer.",
                            "Это не ключ или он скопирован не полностью. Скопируйте его ещё раз на другом компьютере.",
                        ),
                    );
                }
                ui.label(secondary(tr(
                "The key of this computer will be replaced. If you still need it, copy it first.",
                "Ключ этого компьютера будет заменён. Если он ещё нужен, сначала скопируйте его.",
            )));
            },
        );
        match chosen {
            Some(Answer::Yes) => {
                let Some(id) = crate::identity::replace(&d.code) else {
                    d.wrong = true;
                    return;
                };
                self.key_dialog = None;
                let problem = id.problem.clone();
                self.identity = Some(id);
                match problem {
                    Some(p) => self.error(p),
                    None => self.done(tr("The key is replaced", "Ключ заменён").into()),
                }
                // As the other user now.
                if let Some(b) = self.online().map(|o| o.bookmark.clone()) {
                    self.actions.push(Action::Connect(b));
                }
            }
            Some(Answer::No) => self.key_dialog = None,
            None => {}
        }
    }

    // ----- the nickname -----

    /// Online the server decides: the nickname must be free there.
    pub(super) fn rename(&mut self, to: String) {
        let Some(o) = self.online().filter(|o| o.reconnecting.is_none()) else {
            self.cfg.nickname = to;
            self.save_config();
            return;
        };
        let conn = o.link.conn();
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        self.rt.spawn(async move {
            let answer = teamsay_transport::control::rename(&conn, &to).await;
            let _ = tx.send(News::Renamed(to, answer));
            wake();
        });
    }

    fn renamed(&mut self, to: String, answer: Option<Renamed>) {
        match answer {
            Some(Renamed::Taken) => {
                return self.error(tf!(
                    "Somebody here is called {to} already",
                    "Ник {to} здесь уже занят"; to));
            }
            Some(Renamed::Refused) => {
                return self.error(
                    tr(
                        "The nickname was not changed, try again",
                        "Ник не изменён, попробуйте ещё раз",
                    )
                    .into(),
                );
            }
            Some(Renamed::Done) => {}
            None => self.info(
                tr(
                    "This server is older: it shows the new nickname when you connect again",
                    "Сервер старой версии: он покажет новый ник после переподключения",
                )
                .into(),
            ),
        }
        if let Some(o) = self.online() {
            o.link.renamed(&to);
        }
        self.connect.nickname.clone_from(&to);
        self.cfg.nickname = to;
        self.save_config();
    }

    // ----- updates -----

    /// Asks GitHub for the latest version, once a day at most.
    pub fn look_for_update(&mut self) {
        let recent = self
            .update_looked
            .is_some_and(|t| t.elapsed() < LOOK_FOR_UPDATE);
        if !self.cfg.updates || recent || !matches!(self.update, Update::None) {
            return;
        }
        self.update_looked = Some(Instant::now());
        self.in_background(|| {
            // No network, no news: tried again another day.
            update::look().ok().flatten().map(News::Found)
        });
    }

    fn in_background(&self, work: impl FnOnce() -> Option<News> + Send + 'static) {
        let (tx, wake) = (self.news.0.clone(), Arc::clone(&self.wake));
        self.rt.spawn_blocking(move || {
            if let Some(n) = work() {
                let _ = tx.send(n);
                wake();
            }
        });
    }

    pub(super) fn poll_update(&mut self) {
        while let Ok(n) = self.news.1.try_recv() {
            match (n, &self.update) {
                (News::Found(v), _) => self.update = Update::Found(v),
                (News::Server(n, about), _) => self.server_answered(n, about),
                (News::Renamed(to, answer), _) => self.renamed(to, answer),
                (News::Faces(conn, faces), _) => self.faces_came(conn, faces),
                (News::Installed, _) => {
                    let mut args = Vec::new();
                    if let Some(o) = self.online() {
                        args.extend(["--connect".to_owned(), o.address.clone()]);
                    }
                    if self.hidden {
                        args.push("--tray".into());
                    }
                    self.restart = Some(args);
                    self.quit = true;
                }
                (News::Failed(e), Update::Loading(v)) => {
                    self.update = Update::Found(*v);
                    self.error(tf!(
                        "Could not update: {e}. The new version is on teamsay.novo.kg",
                        "Не удалось обновить: {e}. Новая версия есть на teamsay.novo.kg"; e));
                }
                (News::Failed(_), _) => {}
            }
        }
    }

    pub(super) fn install_update(&mut self) {
        let Update::Found(v) = self.update else {
            return;
        };
        if !update::CAN_INSTALL {
            crate::platform::open_page(update::SITE);
            return;
        }
        self.update = Update::Loading(v);
        self.in_background(move || {
            Some(match update::install(v) {
                Ok(()) => News::Installed,
                Err(e) => News::Failed(format!("{e:#}")),
            })
        });
    }

    /// Says that the first start after an update went well.
    pub fn note_updated(&mut self) {
        let v = Version::current();
        self.done(tf!("TeamSay is updated to {v}", "TeamSay обновлён до {v}"; v));
        if cfg!(target_os = "macos") && !self.cfg.ptt.is_empty() {
            self.info(
                tr(
                    "For the push-to-talk key allow TeamSay under Accessibility once more.",
                    "Для клавиши разговора снова разрешите TeamSay в «Универсальном доступе».",
                )
                .into(),
            );
        }
    }

    pub(super) fn update_waits(&self) -> bool {
        !matches!(self.update, Update::None)
    }

    /// The new version, if there is one.
    pub(super) fn update_row(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        let text = match &self.update {
            Update::None => return,
            Update::Found(v) => tf!("Update to {v}", "Обновить до {v}"; v),
            Update::Loading(v) => tf!("Downloading {v}…", "Загрузка {v}…"; v),
        };
        if matches!(self.update, Update::Loading(_)) {
            return widgets::busy_row(ui, icon::DOWNLOAD_SIMPLE, &text);
        }
        if menu_row(ui, icon::DOWNLOAD_SIMPLE, &text, false).clicked() {
            act.push(Action::InstallUpdate);
        }
    }

    // ----- how loud others are -----

    fn volume(&self, o: &Online, user: u32) -> u16 {
        let server = server_key(&o.address);
        let mut all = self.cfg.volumes.iter();
        all.find(|v| v.user == user && v.server == server)
            .map_or(100, |v| v.percent)
    }

    pub(super) fn volume_slider(&self, ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
        let percent = self.volume(o, u.id);
        let label = tf!(
            "Volume for you: {percent} %",
            "Громкость для вас: {percent} %"; percent);
        ui.label(secondary(&label));
        let mut at = f32::from(percent) / 200.0;
        let r = widgets::slider(ui, &mut at, None);
        let mut new = (at * 40.0).round() as u16 * 5;
        if r.double_clicked() {
            new = 100;
        }
        let done = r.drag_stopped() || r.clicked();
        if new != percent || done {
            act.push(Action::SetVolume {
                user: u.id,
                percent: new,
                done,
            });
        }
    }

    pub(super) fn set_volume(&mut self, user: u32, percent: u16, done: bool) {
        let Some(server) = self.online().map(|o| server_key(&o.address)) else {
            return;
        };
        let all = &mut self.cfg.volumes;
        all.retain(|v| v.user != user || v.server != server);
        if percent != 100 {
            all.push(Volume {
                server,
                user,
                percent,
            });
        }
        self.apply_volumes();
        if done {
            self.save_config();
        }
    }

    pub(super) fn apply_volumes(&self) {
        let Some(server) = self.online().map(|o| server_key(&o.address)) else {
            return;
        };
        let here = self.cfg.volumes.iter().filter(|v| v.server == server);
        let gains = here.map(|v| (v.user, f32::from(v.percent) / 100.0));
        self.shared.control.set_volumes(gains.collect());
    }

    // ----- the microphone -----

    pub(super) fn checking(&self) -> bool {
        self.settings
            .as_ref()
            .and_then(|s| s.check.as_ref())
            .is_some_and(|c| c.running.is_ok())
    }
}

/// `None`: always open.
fn threshold(draft: &Config) -> Option<f32> {
    (draft.ptt.is_empty() && draft.voice).then(|| f32::from(draft.threshold))
}

/// When the microphone opens by itself.
pub(super) fn threshold_form(ui: &mut Ui, draft: &mut Config, level: Option<f32>) {
    ui.label(secondary(tr(
        "Louder than the mark: others hear you",
        "Громче отметки: вас слышно",
    )));
    let place = |db: f32| ((db - QUIETEST) / -QUIETEST).clamp(0.0, 1.0);
    let mut at = place(f32::from(draft.threshold));
    let r = widgets::slider(ui, &mut at, Some(level.map_or(0.0, place)));
    if r.double_clicked() {
        draft.threshold = DEFAULT_THRESHOLD;
    } else if r.dragged() || r.clicked() {
        draft.threshold = (QUIETEST - at * QUIETEST).round() as i16;
    }
}

/// Lets the user hear themselves.
pub(super) fn check_form(ui: &mut Ui, draft: &Config, check: &mut Option<Check>) {
    let devices = (draft.input.clone(), draft.output.clone());
    let begin = || Check {
        running: MicCheck::start(&check_settings(draft)).map_err(|e| format!("{e:#}")),
        devices: devices.clone(),
    };
    // Another device was chosen meanwhile.
    if check.as_ref().is_some_and(|c| c.devices != devices) {
        *check = Some(begin());
    }
    if let Some(c) = check
        && c.running.as_ref().is_ok_and(MicCheck::lost)
    {
        c.running = Err(tr(
            "the device was disconnected or has changed, try again",
            "устройство отключилось или изменилось, попробуйте ещё раз",
        )
        .into());
    }
    let running = matches!(check, Some(c) if c.running.is_ok());
    let label = if running {
        tr("Stop the check", "Закончить проверку")
    } else {
        tr("Check the microphone", "Проверить микрофон")
    };
    ui.add_space(4.0);
    if widgets::secondary_button(ui, label).clicked() {
        *check = if running { None } else { Some(begin()) };
    }
    match check {
        Some(Check { running: Ok(m), .. }) => {
            m.set_voice(threshold(draft));
            m.set_denoise(draft.denoise);
            // The meter moves.
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            ui.label(secondary(tr(
                "Say something: you hear yourself as others would. Use headphones, or it will echo.",
                "Скажите что-нибудь: вы слышите себя так, как вас слышали бы другие. Наденьте наушники, иначе будет эхо.",
            )));
        }
        Some(Check {
            running: Err(e), ..
        }) => fault(
            ui,
            &tf!("Audio did not start: {e}", "Звук не запущен: {e}"; e),
        ),
        None => {}
    }
}

fn check_settings(draft: &Config) -> AudioSettings {
    let name = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
    AudioSettings {
        input: name(&draft.input),
        output: name(&draft.output),
        voice: threshold(draft),
        denoise: draft.denoise,
        ..AudioSettings::default()
    }
}

/// How loud the microphone is now, if it is being checked.
pub(super) fn check_level(check: Option<&Check>) -> Option<f32> {
    let m = check?.running.as_ref().ok()?;
    Some(m.stats.mic_peak_db())
}

/// Shows the level alone, for those whose microphone does not open by voice.
pub(super) fn meter(ui: &mut Ui, level: f32) {
    let at = ((level - QUIETEST) / -QUIETEST).clamp(0.0, 1.0);
    widgets::meter(ui, at);
}
