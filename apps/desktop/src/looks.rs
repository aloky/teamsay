//! Which characters the people on the server have chosen (ADR-0026).

use std::collections::BTreeMap;
use std::time::Duration;

use teamsay_protocol::control::upkeep::Faces;

use super::{App, Conn, Online, tr};
use crate::app::start::News;

/// The server takes a new character once in a second.
const AGAIN: Duration = Duration::from_millis(1100);
const TRIES: u32 = 3;

#[derive(Default)]
pub(super) struct Looks {
    /// Also of people who have left: their messages are still there.
    chosen: BTreeMap<u32, u32>,
    asking: bool,
    /// Something has changed since the question.
    again: bool,
    /// The server is older than this.
    unknown: bool,
    /// The user has just chosen one and wants to know.
    told: bool,
}

impl Looks {
    /// After connecting again it may be another server program.
    pub(super) fn forget(&mut self) {
        (self.asking, self.again, self.unknown) = (false, false, false);
    }
}

impl Online {
    /// The number the character of this user is made of.
    pub(super) fn face(&self, user: u32) -> u32 {
        self.looks.chosen.get(&user).copied().unwrap_or(user)
    }
}

impl App {
    /// The user has chosen another character.
    pub(super) fn wear(&mut self, face: u32) {
        self.cfg.face = Some(face);
        self.save_config();
        if let Conn::Online(o) = &mut self.conn {
            o.looks.told = true;
        }
        self.ask_faces();
    }

    /// Asks the server for the characters and tells it ours.
    pub(super) fn ask_faces(&mut self) {
        let mine = self.cfg.face;
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        if let Some(face) = mine {
            o.looks.chosen.insert(o.me, face);
        }
        if o.reconnecting.is_some() {
            return;
        }
        if o.looks.unknown {
            return self.faces_answered(None);
        }
        if std::mem::replace(&mut o.looks.asking, true) {
            o.looks.again = true;
            return;
        }
        let (conn, me) = (o.link.conn(), o.me);
        let (tx, wake) = (self.news.0.clone(), std::sync::Arc::clone(&self.wake));
        self.rt.spawn(async move {
            let mut got = None;
            for left in (0..TRIES).rev() {
                got = teamsay_transport::control::faces(&conn, mine).await.or(got);
                let done = |f: &Faces| mine.is_none_or(|face| f.0.contains(&(me, face)));
                if left == 0 || got.as_ref().is_some_and(done) {
                    break;
                }
                tokio::time::sleep(AGAIN).await;
            }
            let _ = tx.send(News::Faces(conn.stable_id(), got));
            wake();
        });
    }

    /// `conn`: which connection the answer came from.
    pub(super) fn faces_came(&mut self, conn: usize, faces: Option<Faces>) {
        let current = |o: &Online| o.link.conn().stable_id() == conn;
        if self.online().is_some_and(current) {
            self.faces_answered(faces);
        }
    }

    fn faces_answered(&mut self, faces: Option<Faces>) {
        let mine = self.cfg.face;
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        o.looks.asking = false;
        let told = std::mem::take(&mut o.looks.told);
        let Some(Faces(faces)) = faces else {
            o.looks.unknown = true;
            if told {
                self.info(
                    tr(
                        "This server is older: only you see your new avatar",
                        "Сервер старой версии: новую аватарку видите только вы",
                    )
                    .into(),
                );
            }
            return;
        };
        let here = &o.users;
        o.looks.chosen.retain(|user, _| !here.contains_key(user));
        o.looks.chosen.extend(faces);
        if let Some(face) = mine {
            o.looks.chosen.insert(o.me, face);
        }
        if std::mem::take(&mut o.looks.again) {
            self.ask_faces();
        }
    }
}
