//! Notices above the buttons: who or what, and what happened (`docs/design.md` → Notices).

use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, Galley, Id, LayerId, Order, Painter, Pos2, Rect, Ui, pos2, vec2};

use super::{App, Kind, Sender, Tab};
use crate::icon;
use crate::motion::{self, glide};
use crate::theme::{c, icon as sign_font, regular, semibold, size};
use crate::widgets::{Mood, face};

/// Shown at a time.
const MOST: usize = 3;
const STAY: Duration = Duration::from_secs(4);
/// What went wrong and long texts take longer to read.
const STAY_LONG: Duration = Duration::from_secs(7);
const COME: f32 = 0.35;
const GO: f32 = 0.2;

const WIDTH: f32 = 250.0;
const PICTURE: f32 = 26.0;
const PAD: f32 = 6.0;
const GAP: f32 = 4.0;
const DEPTH: f32 = 2.0;

pub(super) enum Picture {
    Sign(&'static str, Color32),
    /// The character with a small sign on its corner.
    Person(u32, &'static str, Color32),
}

/// What a notice says.
pub(super) struct Note {
    pub picture: Picture,
    pub title: Option<String>,
    pub text: String,
}

impl Note {
    pub(super) fn person(
        user: u32,
        (glyph, color): (&'static str, Color32),
        name: String,
        text: String,
    ) -> Self {
        Self {
            picture: Picture::Person(user, glyph, color),
            title: Some(name),
            text,
        }
    }

    pub(super) fn thing(glyph: &'static str, name: String, text: String) -> Self {
        Self {
            picture: Picture::Sign(glyph, c::ACCENT),
            title: Some(name),
            text,
        }
    }

    pub(super) fn plain(kind: Kind, text: String) -> Self {
        let (glyph, color) = match kind {
            Kind::Error => (icon::WARNING, c::RED),
            _ => (icon::INFO, c::ACCENT),
        };
        Self {
            picture: Picture::Sign(glyph, color),
            title: None,
            text,
        }
    }
}

/// The next notice on the same topic takes the place of the last one.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Topic {
    /// Where somebody is.
    Whereabouts(u32),
    Said(Tab, u32),
}

pub(super) struct Toast {
    id: u64,
    note: Note,
    topic: Option<Topic>,
    since: Instant,
    until: Instant,
}

impl Toast {
    fn leaving(&self, now: Instant) -> bool {
        (self.until - now).as_secs_f32() <= GO
    }

    /// How much of it can be seen and how far below its place it is.
    fn presence(&self, now: Instant) -> (f32, f32) {
        let come = ((now - self.since).as_secs_f32() / COME).min(1.0);
        let go = ((self.until - now).as_secs_f32() / GO).min(1.0);
        // A little too far and back.
        let left = come - 1.0;
        let there = 1.0 + 2.7 * left.powi(3) + 1.7 * left.powi(2);
        let below = (1.0 - there) * 30.0 + (1.0 - go) * 10.0;
        ((come * 2.0).min(1.0) * go, below)
    }
}

impl App {
    /// Shows a notice, if the user is on a server and does not see the same in the chat.
    pub(super) fn toast(&mut self, note: Note, topic: Option<Topic>) {
        let now = Instant::now();
        let error = matches!(note.picture, Picture::Sign(icon::WARNING, _));
        let long = error || note.text.chars().count() > 60;
        let until = now + if long { STAY_LONG } else { STAY };
        self.toasts.retain(|t| t.until > now);
        let same = |t: &&mut Toast| topic.is_some() && t.topic == topic && !t.leaving(now);
        if let Some(t) = self.toasts.iter_mut().find(same) {
            (t.note, t.until) = (note, until);
            return;
        }
        let here = self.toasts.iter().filter(|t| !t.leaving(now)).count();
        if here >= MOST
            && let Some(first) = self.toasts.iter_mut().find(|t| !t.leaving(now))
        {
            first.until = now + Duration::from_secs_f32(GO);
        }
        self.toast_id += 1;
        self.toasts.push(Toast {
            id: self.toast_id,
            note,
            topic,
            since: now,
            until,
        });
    }

    /// Something the user wanted has worked.
    pub(super) fn done(&mut self, text: String) {
        let mut note = Note::plain(Kind::Info, text.clone());
        note.picture = Picture::Sign(icon::CHECK_CIRCLE, c::GREEN);
        self.push_noted(Tab::Server, Kind::Info, None, text, (note, None));
    }

    pub(super) fn said(from: &Sender, tab: Tab, text: &str) -> (Note, Option<Topic>) {
        let sign = (icon::CHAT_CIRCLE_TEXT, c::ACCENT);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (
            Note::person(from.id, sign, from.name.clone(), text),
            Some(Topic::Said(tab, from.id)),
        )
    }

    pub(super) fn show_toasts(&self, ui: &Ui) {
        let now = Instant::now();
        let read = self.chat_open.then_some(self.tab);
        let shown = |t: &&Toast| {
            let seen = matches!(t.topic, Some(Topic::Said(tab, _)) if Some(tab) == read);
            t.until > now && !seen
        };
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let layer = LayerId::new(Order::Middle, Id::unique("toasts"));
        let width = (screen.width() - 2.0 * f32::from(size::PAGE)).min(WIDTH);
        // Above the buttons or the message. The newest is the lowest.
        let mut above = if self.chat_open { 80.0 } else { 124.0 };
        for t in self.toasts.iter().rev().filter(shown) {
            let mut p = ctx.layer_painter(layer);
            let (opacity, below) = t.presence(now);
            let card = Card::lay_out(&p, &t.note, width);
            let height = card.height();
            let at = glide(ctx, layer.id.with(t.id), above + height, 0.3);
            if t.leaving(now) || below != 0.0 || opacity < 1.0 {
                ctx.request_repaint();
            } else {
                // Asleep while nothing changes.
                let go = Duration::from_secs_f32(GO);
                ctx.request_repaint_after((t.until - now).saturating_sub(go));
            }
            let below = if motion::is_calm(ctx) { 0.0 } else { below };
            let corner = pos2(
                screen.center().x - width / 2.0,
                screen.bottom() - at + below,
            );
            p.multiply_opacity(opacity);
            let face = |user| self.online().map_or(user, |o| o.face(user));
            card.draw(&p, &t.note, corner, width, &face);
            // The others already move into the place of one who goes.
            if !t.leaving(now) {
                above += height + GAP;
            }
        }
    }
}

/// The texts of a notice, ready to draw.
struct Card {
    title: Option<std::sync::Arc<Galley>>,
    text: std::sync::Arc<Galley>,
}

impl Card {
    fn lay_out(p: &Painter, note: &Note, width: f32) -> Self {
        let room = width - PICTURE - 3.0 * PAD - 6.0;
        let lines = |text: &str, font, color, rows| {
            let mut job = LayoutJob::simple(text.to_owned(), font, color, room);
            job.wrap = TextWrapping {
                max_width: room,
                max_rows: rows,
                break_anywhere: false,
                ..TextWrapping::default()
            };
            p.layout_job(job)
        };
        let title = note.title.as_ref();
        let (color, rows) = match title {
            Some(_) => (c::TEXT_SECONDARY, 2),
            None => (c::TEXT, 5),
        };
        Self {
            title: title.map(|t| lines(t, semibold(12.0), c::TEXT, 1)),
            text: lines(&note.text, regular(11.5), color, rows),
        }
    }

    fn texts(&self) -> f32 {
        self.title.as_ref().map_or(0.0, |t| t.size().y + 1.0) + self.text.size().y
    }

    fn height(&self) -> f32 {
        self.texts().max(PICTURE) + 2.0 * PAD + DEPTH
    }

    fn draw(
        &self,
        p: &Painter,
        note: &Note,
        corner: Pos2,
        width: f32,
        face_of: &dyn Fn(u32) -> u32,
    ) {
        let rect = Rect::from_min_size(corner, vec2(width, self.height() - DEPTH));
        let round = 13.0;
        p.rect_filled(rect.translate(vec2(0.0, DEPTH)), round, c::BLACK);
        p.rect_filled(rect, round, c::RAISED);
        let centre = pos2(rect.left() + PAD + 3.0 + PICTURE / 2.0, rect.center().y);
        let sign = |at, glyph, d, color| {
            p.text(at, Align2::CENTER_CENTER, glyph, sign_font(glyph, d), color);
        };
        match note.picture {
            Picture::Sign(glyph, color) => {
                p.circle_filled(centre, PICTURE / 2.0, color.gamma_multiply(0.2));
                sign(centre, glyph, 15.0, color);
            }
            Picture::Person(user, glyph, color) => {
                let mood = Mood {
                    face: Some(face_of(user)),
                    ..Mood::default()
                };
                face(p, centre, PICTURE, user, mood);
                let at = centre + vec2(10.0, 9.0);
                p.circle_filled(at, 8.0, c::RAISED);
                p.circle_filled(at, 7.0, c::BG);
                sign(at, glyph, 9.0, color);
            }
        }
        let mut at = pos2(
            centre.x + PICTURE / 2.0 + PAD + 1.0,
            rect.center().y - self.texts() / 2.0,
        );
        for part in self.title.iter().chain([&self.text]) {
            p.galley(at, part.clone(), c::TEXT);
            at.y += part.size().y + 1.0;
        }
    }
}
