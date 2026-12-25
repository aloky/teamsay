//! Roles and what they allow (PRD §11), bans and the audit log (ADR-0014).
//!
//! The server decides with these rules; the client uses the same ones to show only
//! what would be allowed.

/// Longest reason for a kick or a ban. May be empty.
pub const MAX_REASON_CHARS: usize = 100;
/// Entries in one [`Bans`](crate::control::ServerMsg::Bans) or
/// [`Audit`](crate::control::ServerMsg::Audit) message; keeps it within a control frame.
pub const PAGE_SIZE: usize = 50;

/// Most roles a server can have.
pub const MAX_ROLES: usize = 20;
pub const MAX_ROLE_NAME_CHARS: usize = 24;
/// [`RoleSettings::color`] is below this; the client has the palette.
pub const ROLE_COLORS: u8 = 8;

/// Identifies a role. Each server has roles of its own (ADR-0018); a new one starts with
/// the three below. The owner is not in the list of roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoleId(pub u32);

impl RoleId {
    /// At most one user; may do everything.
    pub const OWNER: Self = Self(0);
    pub const ADMIN: Self = Self(1);
    pub const MODERATOR: Self = Self(2);
    pub const MEMBER: Self = Self(3);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// To be heard.
    Speak,
    /// To write in the chat.
    Chat,
    /// To create, change, order and delete channels, and to enter every one.
    ChannelEdit,
    /// The server's password.
    ServerEdit,
    UserMute,
    UserKick,
    UserBan,
    /// To give roles and to change them, always only lower ones.
    RoleAssign,
    AuditRead,
}

impl Permission {
    /// In declaration order: the position is the bit in [`Permissions`].
    pub const ALL: [Self; 9] = [
        Self::Speak,
        Self::Chat,
        Self::ChannelEdit,
        Self::ServerEdit,
        Self::UserMute,
        Self::UserKick,
        Self::UserBan,
        Self::RoleAssign,
        Self::AuditRead,
    ];
}

/// A set of [`Permission`]s.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Permissions(u16);

impl Permissions {
    pub const EVERY: Self = Self((1 << Permission::ALL.len()) - 1);

    /// `None` if there are bits without a meaning.
    pub fn from_bits(bits: u16) -> Option<Self> {
        (bits & !Self::EVERY.0 == 0).then_some(Self(bits))
    }

    pub fn bits(self) -> u16 {
        self.0
    }

    pub fn has(self, p: Permission) -> bool {
        self.0 & (1 << p as u16) != 0
    }

    pub fn set(&mut self, p: Permission, on: bool) {
        if on {
            self.0 |= 1 << p as u16;
        } else {
            self.0 &= !(1 << p as u16);
        }
    }

    /// Those that only one of the two has.
    fn difference(self, other: Self) -> Self {
        Self(self.0 ^ other.0)
    }

    fn within(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }
}

impl FromIterator<Permission> for Permissions {
    fn from_iter<I: IntoIterator<Item = Permission>>(all: I) -> Self {
        let mut set = Self::default();
        all.into_iter().for_each(|p| set.set(p, true));
        set
    }
}

impl std::fmt::Debug for Permissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mine = Permission::ALL.into_iter().filter(|&p| self.has(p));
        f.debug_set().entries(mine).finish()
    }
}

/// What can be chosen for a role, except its place.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoleSettings {
    pub name: String,
    pub color: u8,
    pub permissions: Permissions,
}

impl RoleSettings {
    /// With the name trimmed. `None` if a value is not allowed.
    pub fn validated(&self) -> Option<Self> {
        (self.color < ROLE_COLORS).then_some(())?;
        Some(Self {
            name: crate::control::validate_name(&self.name, MAX_ROLE_NAME_CHARS)?,
            ..*self
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: RoleId,
    pub settings: RoleSettings,
}

/// The roles of a server and what follows from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roles {
    /// Highest first: each outranks those after it, the owner all of them.
    pub list: Vec<Role>,
    /// Of everyone who was not given another one.
    pub default: RoleId,
}

impl Default for Roles {
    /// Those of a new server.
    fn default() -> Self {
        use Permission::{Chat, Speak, UserKick, UserMute};
        let role = |id, name: &str, color, permissions| Role {
            id,
            settings: RoleSettings {
                name: name.into(),
                color,
                permissions,
            },
        };
        let member = [Speak, Chat];
        Self {
            list: vec![
                role(RoleId::ADMIN, "Administrator", 1, Permissions::EVERY),
                role(
                    RoleId::MODERATOR,
                    "Moderator",
                    2,
                    member.into_iter().chain([UserMute, UserKick]).collect(),
                ),
                role(RoleId::MEMBER, "Member", 0, member.into_iter().collect()),
            ],
            default: RoleId::MEMBER,
        }
    }
}

impl Roles {
    pub fn get(&self, id: RoleId) -> Option<&Role> {
        self.list.iter().find(|r| r.id == id)
    }

    /// Empty for the owner and for a role that is gone.
    pub fn name(&self, id: RoleId) -> &str {
        self.get(id).map_or("", |r| r.settings.name.as_str())
    }

    /// 0 for the owner, then by place in the list. A role that is gone ranks lowest.
    pub fn rank(&self, id: RoleId) -> usize {
        if id == RoleId::OWNER {
            return 0;
        }
        let at = self.list.iter().position(|r| r.id == id);
        at.unwrap_or(self.list.len()) + 1
    }

    pub fn permissions(&self, id: RoleId) -> Permissions {
        if id == RoleId::OWNER {
            return Permissions::EVERY;
        }
        self.get(id)
            .map_or(Permissions::default(), |r| r.settings.permissions)
    }

    pub fn can(&self, role: RoleId, p: Permission) -> bool {
        self.permissions(role).has(p)
    }

    /// Whether `role` may use `p` on a user with the role `target`: only on lower ones,
    /// hence never on oneself.
    pub fn can_over(&self, role: RoleId, p: Permission, target: RoleId) -> bool {
        self.can(role, p) && self.rank(role) < self.rank(target)
    }

    /// Whether `role` may change a user's role `from` one `to` another. Only roles below
    /// one's own can be given, except that the owner can hand over ownership.
    pub fn can_assign(&self, role: RoleId, from: RoleId, to: RoleId) -> bool {
        let below = self.get(to).is_some() && self.rank(role) < self.rank(to);
        self.can_over(role, Permission::RoleAssign, from)
            && (below || (role == RoleId::OWNER && to == RoleId::OWNER))
    }

    /// Whether `role` may change, move or delete the role `other`, or make it the default.
    pub fn can_change(&self, role: RoleId, other: RoleId) -> bool {
        self.get(other).is_some() && self.can_over(role, Permission::RoleAssign, other)
    }

    /// Whether `role` may turn the permissions `from` into `to`: nobody gives or takes what
    /// they do not have.
    pub fn can_grant(&self, role: RoleId, from: Permissions, to: Permissions) -> bool {
        from.difference(to).within(self.permissions(role))
    }
}

/// A ban in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ban {
    /// Grows with time; for paging.
    pub id: u32,
    pub user: u32,
    pub nickname: String,
    /// Unix time in seconds, 0: forever.
    pub until: u64,
    pub reason: String,
    /// Nickname of who banned.
    pub by: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    ChannelCreated,
    /// `target_name` is the old name, `detail` the new one.
    ChannelRenamed,
    ChannelDeleted,
    /// `detail` is the name of the new role, empty: the owner. Before ADR-0018: `admin`,
    /// `moderator`, `member` or `owner`.
    RoleChanged,
    /// Became the owner with a token from the command line.
    OwnerClaimed,
    Muted,
    Unmuted,
    /// `detail` is the reason.
    Kicked,
    /// `detail` is the reason, `minutes` the duration.
    Banned,
    Unbanned,
    /// Its icon, limit, AFK mode or place in the list.
    ChannelEdited,
    /// The server got a password or another one.
    ServerLocked,
    ServerUnlocked,
    RoleCreated,
    /// Its name, color, permissions or place, or it became the default.
    RoleEdited,
    RoleDeleted,
}

impl AuditAction {
    /// In declaration order: the position is the code on the wire.
    pub const ALL: [Self; 16] = [
        Self::ChannelCreated,
        Self::ChannelRenamed,
        Self::ChannelDeleted,
        Self::RoleChanged,
        Self::OwnerClaimed,
        Self::Muted,
        Self::Unmuted,
        Self::Kicked,
        Self::Banned,
        Self::Unbanned,
        Self::ChannelEdited,
        Self::ServerLocked,
        Self::ServerUnlocked,
        Self::RoleCreated,
        Self::RoleEdited,
        Self::RoleDeleted,
    ];

    /// Stable name, used in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::ChannelCreated => "channel.create",
            Self::ChannelRenamed => "channel.rename",
            Self::ChannelDeleted => "channel.delete",
            Self::RoleChanged => "role.assign",
            Self::OwnerClaimed => "owner.claim",
            Self::Muted => "user.mute",
            Self::Unmuted => "user.unmute",
            Self::Kicked => "user.kick",
            Self::Banned => "user.ban",
            Self::Unbanned => "user.unban",
            Self::ChannelEdited => "channel.edit",
            Self::ServerLocked => "server.lock",
            Self::ServerUnlocked => "server.unlock",
            Self::RoleCreated => "role.create",
            Self::RoleEdited => "role.edit",
            Self::RoleDeleted => "role.delete",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// One administrative action. Names are those at the time of the action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: u32,
    /// Unix time in seconds.
    pub time: u64,
    /// User id, 0: the server's command line.
    pub actor: u32,
    pub actor_name: String,
    pub action: AuditAction,
    /// User or channel id, depending on the action.
    pub target: u32,
    pub target_name: String,
    /// See [`AuditAction`]; otherwise empty.
    pub detail: String,
    /// Duration of a ban, 0: forever.
    pub minutes: u32,
}

/// Trims and checks a reason: at most [`MAX_REASON_CHARS`], no control characters.
pub fn validate_reason(s: &str) -> Option<String> {
    let s = s.trim();
    let ok = s.chars().count() <= MAX_REASON_CHARS && !s.chars().any(char::is_control);
    ok.then(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: RoleId = RoleId::OWNER;
    const ADMIN: RoleId = RoleId::ADMIN;
    const MODERATOR: RoleId = RoleId::MODERATOR;
    const MEMBER: RoleId = RoleId::MEMBER;
    const EVERYONE: [RoleId; 4] = [MEMBER, MODERATOR, ADMIN, OWNER];

    #[test]
    fn the_first_roles_allow_what_the_prd_says() {
        let r = Roles::default();
        let who = |p| EVERYONE.map(|id| r.can(id, p));
        for p in Permission::ALL {
            let want = match p {
                Permission::Speak | Permission::Chat => [true; 4],
                Permission::UserMute | Permission::UserKick => [false, true, true, true],
                _ => [false, false, true, true],
            };
            assert_eq!(who(p), want, "{p:?}");
        }
        assert!(!r.can(RoleId(77), Permission::Speak));
    }

    #[test]
    fn nobody_acts_on_an_equal_or_higher_role() {
        let r = Roles::default();
        for (a, &actor) in EVERYONE.iter().enumerate() {
            for (t, &target) in EVERYONE.iter().enumerate() {
                let may = r.can_over(actor, Permission::UserKick, target);
                assert_eq!(may, a >= 1 && a > t);
            }
        }
        // Whoever has a role that is gone can be dealt with.
        assert!(r.can_over(MODERATOR, Permission::UserKick, RoleId(77)));
    }

    #[test]
    fn every_role_assignment() {
        let r = Roles::default();
        let mut allowed = Vec::new();
        for actor in EVERYONE {
            for from in EVERYONE {
                for to in EVERYONE {
                    if from != to && r.can_assign(actor, from, to) {
                        allowed.push((actor, from, to));
                    }
                }
            }
        }
        assert_eq!(
            allowed,
            [
                (ADMIN, MEMBER, MODERATOR),
                (ADMIN, MODERATOR, MEMBER),
                (OWNER, MEMBER, MODERATOR),
                (OWNER, MEMBER, ADMIN),
                (OWNER, MEMBER, OWNER),
                (OWNER, MODERATOR, MEMBER),
                (OWNER, MODERATOR, ADMIN),
                (OWNER, MODERATOR, OWNER),
                (OWNER, ADMIN, MEMBER),
                (OWNER, ADMIN, MODERATOR),
                (OWNER, ADMIN, OWNER),
            ]
        );
        assert!(!r.can_assign(OWNER, MEMBER, RoleId(77)));
    }

    #[test]
    fn roles_are_changed_only_from_above_and_with_what_one_has() {
        let mut r = Roles::default();
        assert!(r.can_change(OWNER, ADMIN) && !r.can_change(OWNER, OWNER));
        assert!(r.can_change(ADMIN, MODERATOR) && !r.can_change(ADMIN, ADMIN));
        assert!(!r.can_change(MODERATOR, MEMBER));
        r.list[0]
            .settings
            .permissions
            .set(Permission::UserBan, false);
        let (none, ban) = (
            Permissions::default(),
            Permissions::from_iter([Permission::UserBan]),
        );
        let kick = Permissions::from_iter([Permission::UserKick]);
        assert!(r.can_grant(ADMIN, none, kick) && r.can_grant(OWNER, none, ban));
        assert!(!r.can_grant(ADMIN, none, ban) && !r.can_grant(ADMIN, ban, none));
        assert!(r.can_grant(ADMIN, ban, ban));
    }

    #[test]
    fn permissions_are_a_set() {
        for (i, p) in Permission::ALL.into_iter().enumerate() {
            assert_eq!(p as usize, i);
            let mut s = Permissions::EVERY;
            s.set(p, false);
            assert!(!s.has(p) && Permissions::EVERY.has(p));
        }
        assert_eq!(Permissions::from_bits(u16::MAX), None);
        let every = Permissions::EVERY;
        assert_eq!(Permissions::from_bits(every.bits()), Some(every));
    }

    #[test]
    fn names_and_codes_are_consistent() {
        for a in AuditAction::ALL {
            assert_eq!(AuditAction::from_name(a.name()), Some(a));
            assert_eq!(AuditAction::ALL[a as usize], a);
        }
    }

    #[test]
    fn reasons_may_be_empty_but_not_long() {
        assert_eq!(validate_reason("  "), Some(String::new()));
        assert_eq!(validate_reason(" спам "), Some("спам".into()));
        assert_eq!(validate_reason("a\nb"), None);
        assert_eq!(validate_reason(&"я".repeat(101)), None);
    }
}
