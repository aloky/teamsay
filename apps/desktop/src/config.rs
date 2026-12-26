//! Settings and bookmarks in a small text file (`%APPDATA%\TeamSay\client.cfg`).
//!
//! `key=value` lines; each `[bookmark]` line starts a bookmark. Unknown keys are
//! ignored, so older and newer versions can share the file.

use std::path::PathBuf;

use crate::lang::Lang;

/// CapsLock is out of the way on Windows; on a Mac it is a switch and cannot be held.
pub const DEFAULT_PTT: &str = if cfg!(target_os = "macos") {
    "ROption"
} else {
    "CapsLock"
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub address: String,
    pub fingerprint: String,
}

/// Louder than a quiet room, quieter than a person at a microphone.
pub const DEFAULT_THRESHOLD: i16 = -40;

/// How loud one person is played here.
#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    /// As in `known_servers`.
    pub server: String,
    pub user: u32,
    /// 0 to 200.
    pub percent: u16,
}

impl Volume {
    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.splitn(3, ' ');
        Some(Self {
            user: parts.next()?.parse().ok()?,
            percent: parts.next()?.parse::<u16>().ok()?.min(200),
            server: parts.next()?.to_owned(),
        })
    }
}

/// Whom the overlay shows over other programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayMode {
    #[default]
    Off,
    Talking,
    /// Everyone in the channel.
    Everyone,
}

impl OverlayMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Talking, Self::Everyone];

    fn code(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Talking => "talking",
            Self::Everyone => "everyone",
        }
    }
}

/// Of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    fn code(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }

    pub fn right(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }

    pub fn bottom(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub language: Lang,
    pub nickname: String,
    /// The number the chosen character is made of; without one the server's number of the user.
    pub face: Option<u32>,
    /// Part of the device name; empty = system default.
    pub input: String,
    pub output: String,
    /// Push-to-talk key name; empty: see `voice`.
    pub ptt: String,
    /// Without a key: the microphone opens by voice, otherwise it is always open.
    pub voice: bool,
    /// How loud a voice is, in dBFS.
    pub threshold: i16,
    /// Noise suppression.
    pub denoise: bool,
    /// Echo cancellation.
    pub echo: bool,
    /// Everybody is played about equally loud.
    pub even: bool,
    /// Somebody who comes into the channel or leaves it is heard.
    pub sounds: bool,
    pub muted: bool,
    pub deafened: bool,
    /// Closing the window keeps TeamSay running in the tray.
    pub close_to_tray: bool,
    /// The user has said which of the two they want.
    pub close_asked: bool,
    /// Minimizing closes the window (and frees its memory), leaving the tray icon.
    pub minimize_to_tray: bool,
    pub overlay: OverlayMode,
    pub overlay_corner: Corner,
    /// Look for a new version.
    pub updates: bool,
    pub volumes: Vec<Volume>,
    pub bookmarks: Vec<Bookmark>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: Lang::default(),
            nickname: String::new(),
            face: None,
            input: String::new(),
            output: String::new(),
            ptt: DEFAULT_PTT.into(),
            voice: true,
            threshold: DEFAULT_THRESHOLD,
            denoise: true,
            echo: true,
            even: true,
            sounds: true,
            muted: false,
            deafened: false,
            close_to_tray: true,
            close_asked: false,
            minimize_to_tray: false,
            overlay: OverlayMode::default(),
            overlay_corner: Corner::default(),
            updates: true,
            volumes: Vec::new(),
            bookmarks: Vec::new(),
        }
    }
}

/// `%APPDATA%\TeamSay` (or the XDG config directory elsewhere).
pub fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("TeamSay"))
}

fn path() -> Option<PathBuf> {
    // Tests press "Save" too and must not touch the settings of whoever runs them.
    if cfg!(test) {
        return None;
    }
    Some(dir()?.join("client.cfg"))
}

/// Writes `text` to `path` via a temporary file and a rename, so a crash never
/// leaves half a file.
pub fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

impl Config {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Self::default, |s| Self::parse(&s))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = path() else {
            return Ok(());
        };
        write_atomic(&p, &self.render())
    }

    fn parse(text: &str) -> Self {
        let mut c = Self {
            // Before there was a choice, no key meant an open microphone.
            voice: false,
            ..Self::default()
        };
        let mut bookmark: Option<Bookmark> = None;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line == "[bookmark]" {
                c.bookmarks.extend(bookmark.take());
                bookmark = Some(Bookmark::default());
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.to_owned();
            match (&mut bookmark, k) {
                (Some(b), "name") => b.name = v,
                (Some(b), "address") => b.address = v,
                (Some(b), "fingerprint") => b.fingerprint = v,
                (None, "language") => c.language = Lang::from_code(&v).unwrap_or_default(),
                (None, "nickname") => c.nickname = v,
                (None, "face") => c.face = v.parse().ok(),
                (None, "input") => c.input = v,
                (None, "output") => c.output = v,
                (None, "ptt") => c.ptt = v,
                (None, "voice") => c.voice = v == "true",
                (None, "threshold") => {
                    c.threshold = v.parse().unwrap_or(DEFAULT_THRESHOLD);
                }
                (None, "denoise") => c.denoise = v == "true",
                (None, "echo") => c.echo = v == "true",
                (None, "even") => c.even = v == "true",
                (None, "sounds") => c.sounds = v == "true",
                (None, "updates") => c.updates = v == "true",
                (None, "volume") => c.volumes.extend(Volume::parse(&v)),
                (None, "muted") => c.muted = v == "true",
                (None, "deafened") => c.deafened = v == "true",
                (None, "close_to_tray") => c.close_to_tray = v == "true",
                (None, "close_asked") => c.close_asked = v == "true",
                // Before 0.7.1 this was `minimize_to_tray`, on for everybody.
                (None, "minimize_hides") => c.minimize_to_tray = v == "true",
                (None, "overlay") => {
                    let found = OverlayMode::ALL.into_iter().find(|m| m.code() == v);
                    c.overlay = found.unwrap_or_default();
                }
                (None, "overlay_corner") => {
                    let found = Corner::ALL.into_iter().find(|x| x.code() == v);
                    c.overlay_corner = found.unwrap_or_default();
                }
                _ => {}
            }
        }
        c.bookmarks.extend(bookmark);
        c
    }

    fn render(&self) -> String {
        // Values come from single-line text fields; strip line breaks anyway.
        let clean = |s: &str| s.replace(['\r', '\n'], " ");
        let mut out = format!(
            "language={}\nnickname={}\ninput={}\noutput={}\nptt={}\nmuted={}\ndeafened={}\n\
             close_to_tray={}\nclose_asked={}\nminimize_hides={}\noverlay={}\noverlay_corner={}\n\
             voice={}\nthreshold={}\ndenoise={}\nupdates={}\n\
             echo={}\neven={}\nsounds={}\n",
            self.language.code(),
            clean(&self.nickname),
            clean(&self.input),
            clean(&self.output),
            clean(&self.ptt),
            self.muted,
            self.deafened,
            self.close_to_tray,
            self.close_asked,
            self.minimize_to_tray,
            self.overlay.code(),
            self.overlay_corner.code(),
            self.voice,
            self.threshold,
            self.denoise,
            self.updates,
            self.echo,
            self.even,
            self.sounds,
        );
        if let Some(face) = self.face {
            out += &format!("face={face}\n");
        }
        for v in &self.volumes {
            out += &format!("volume={} {} {}\n", v.user, v.percent, clean(&v.server));
        }
        for b in &self.bookmarks {
            out += &format!(
                "[bookmark]\nname={}\naddress={}\nfingerprint={}\n",
                clean(&b.name),
                clean(&b.address),
                clean(&b.fingerprint)
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let c = Config {
            language: Lang::Russian,
            nickname: "Алихан".into(),
            face: Some(77),
            input: "HyperX".into(),
            output: String::new(),
            ptt: "Mouse4".into(),
            muted: true,
            deafened: false,
            close_to_tray: false,
            close_asked: true,
            minimize_to_tray: true,
            overlay: OverlayMode::Everyone,
            overlay_corner: Corner::BottomRight,
            voice: true,
            threshold: -52,
            denoise: false,
            echo: false,
            even: false,
            sounds: false,
            updates: false,
            volumes: vec![Volume {
                server: "example.org:7443".into(),
                user: 7,
                percent: 150,
            }],
            bookmarks: vec![
                Bookmark {
                    name: "Дом".into(),
                    address: "example.org:7443".into(),
                    fingerprint: "ab:cd".into(),
                },
                Bookmark {
                    name: "Тест".into(),
                    address: "127.0.0.1".into(),
                    fingerprint: "ef".into(),
                },
            ],
        };
        assert_eq!(Config::parse(&c.render()), c);
    }

    #[test]
    fn tolerates_unknown_and_broken_lines() {
        let c = Config::parse("nickname=x\nfuture=1\ngarbage\n[bookmark]\nname=a=b\n");
        assert_eq!(c.nickname, "x");
        // From before 0.3: an open microphone stays open.
        assert!(!c.voice);
        assert_eq!(c.bookmarks.len(), 1);
        assert_eq!(c.bookmarks[0].name, "a=b");
    }
}
