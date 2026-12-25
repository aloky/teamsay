//! What a channel looks like and how it behaves (ADR-0017).

use crate::control::{MAX_CHANNEL_NAME_CHARS, validate_name};
use crate::moderation::{MAX_ROLES, RoleId};

/// Highest [`ChannelSettings::limit`].
pub const MAX_CHANNEL_LIMIT: u8 = 99;
pub const MAX_PASSWORD_CHARS: usize = 64;
/// Highest [`ChannelSettings::idle_minutes`]: a day.
pub const MAX_IDLE_MINUTES: u16 = 24 * 60;

/// The picture of a channel, from a fixed set: the client carries the glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelIcon {
    #[default]
    Speaker,
    People,
    Home,
    Globe,
    Game,
    Sword,
    Target,
    Skull,
    Trophy,
    Dice,
    Puzzle,
    Rocket,
    Fire,
    Lightning,
    Star,
    Heart,
    Music,
    Headphones,
    Film,
    Book,
    Briefcase,
    Wrench,
    Coffee,
    Moon,
}

impl ChannelIcon {
    /// In declaration order: the position is the code on the wire.
    pub const ALL: [Self; 24] = [
        Self::Speaker,
        Self::People,
        Self::Home,
        Self::Globe,
        Self::Game,
        Self::Sword,
        Self::Target,
        Self::Skull,
        Self::Trophy,
        Self::Dice,
        Self::Puzzle,
        Self::Rocket,
        Self::Fire,
        Self::Lightning,
        Self::Star,
        Self::Heart,
        Self::Music,
        Self::Headphones,
        Self::Film,
        Self::Book,
        Self::Briefcase,
        Self::Wrench,
        Self::Coffee,
        Self::Moon,
    ];

    /// Stable name, used in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Speaker => "speaker",
            Self::People => "people",
            Self::Home => "home",
            Self::Globe => "globe",
            Self::Game => "game",
            Self::Sword => "sword",
            Self::Target => "target",
            Self::Skull => "skull",
            Self::Trophy => "trophy",
            Self::Dice => "dice",
            Self::Puzzle => "puzzle",
            Self::Rocket => "rocket",
            Self::Fire => "fire",
            Self::Lightning => "lightning",
            Self::Star => "star",
            Self::Heart => "heart",
            Self::Music => "music",
            Self::Headphones => "headphones",
            Self::Film => "film",
            Self::Book => "book",
            Self::Briefcase => "briefcase",
            Self::Wrench => "wrench",
            Self::Coffee => "coffee",
            Self::Moon => "moon",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.name() == s)
    }
}

/// Everything about a channel that its administrators choose, except its place in the
/// list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChannelSettings {
    pub name: String,
    pub icon: ChannelIcon,
    /// Most people in it at a time, 0: any number. Who may edit channels enters anyway.
    pub limit: u8,
    /// A place to be away: no voice is relayed in it.
    pub afk: bool,
    /// For an AFK channel: people away for so long are moved to it, 0: nobody is.
    pub idle_minutes: u16,
    /// The roles that may enter, `None`: every one. Who may edit channels enters anyway.
    pub access: Option<Vec<RoleId>>,
}

impl ChannelSettings {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// With the name trimmed and every value within its limits. `None` if the name is
    /// empty, too long or has control characters.
    pub fn validated(&self) -> Option<Self> {
        Some(Self {
            name: validate_name(&self.name, MAX_CHANNEL_NAME_CHARS)?,
            icon: self.icon,
            limit: self.limit.min(MAX_CHANNEL_LIMIT),
            afk: self.afk,
            idle_minutes: if self.afk {
                self.idle_minutes.min(MAX_IDLE_MINUTES)
            } else {
                0
            },
            access: self.access.clone().map(|mut roles| {
                roles.truncate(MAX_ROLES);
                roles
            }),
        })
    }

    /// Whether nobody without special rights can enter while `people` are in it.
    pub fn is_full(&self, people: usize) -> bool {
        self.limit != 0 && people >= usize::from(self.limit)
    }
}

/// Of a channel. Secret: `Debug` does not show it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Password(pub String);

impl Password {
    /// Short enough and without control characters. Spaces count, as in any password.
    pub fn is_valid(&self) -> bool {
        self.0.chars().count() <= MAX_PASSWORD_CHARS && !self.0.chars().any(char::is_control)
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_names_and_codes_are_consistent() {
        for i in ChannelIcon::ALL {
            assert_eq!(ChannelIcon::from_name(i.name()), Some(i));
            assert_eq!(ChannelIcon::ALL[i as usize], i);
        }
    }

    #[test]
    fn settings_are_brought_within_their_limits() {
        let mut s = ChannelSettings {
            limit: 200,
            idle_minutes: 9999,
            ..ChannelSettings::named(" AFK ")
        };
        let v = s.validated().unwrap();
        assert_eq!((v.name.as_str(), v.limit, v.idle_minutes), ("AFK", 99, 0));
        s.afk = true;
        assert_eq!(s.validated().unwrap().idle_minutes, MAX_IDLE_MINUTES);
        assert_eq!(ChannelSettings::named(" ").validated(), None);
    }

    #[test]
    fn passwords_are_checked_and_not_printed() {
        assert!(Password(" a b ".into()).is_valid());
        assert!(!Password("a\n".into()).is_valid());
        assert!(!Password("я".repeat(65)).is_valid());
        assert!(!format!("{:?}", Password("s3cret".into())).contains("s3cret"));
    }

    #[test]
    fn no_limit_is_never_full() {
        let mut s = ChannelSettings::default();
        assert!(!s.is_full(1000));
        s.limit = 2;
        assert!(!s.is_full(1) && s.is_full(2));
    }
}
