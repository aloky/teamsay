//! Roles and what they allow (PRD §11), bans and the audit log (ADR-0014).
//!
//! The server decides with these rules; the client uses the same ones to show only
//! what would be allowed.

/// Longest reason for a kick or a ban. May be empty.
pub const MAX_REASON_CHARS: usize = 100;
/// Entries in one [`Bans`](crate::control::ServerMsg::Bans) or
/// [`Audit`](crate::control::ServerMsg::Audit) message; keeps it within a control frame.
pub const PAGE_SIZE: usize = 50;

/// Ordered: a later role outranks an earlier one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Role {
    #[default]
    Member,
    Moderator,
    Admin,
    /// At most one user.
    Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    ChannelCreate,
    ChannelEdit,
    ChannelDelete,
    /// The server's password.
    ServerEdit,
    UserMute,
    UserKick,
    UserBan,
    RoleAssign,
    AuditRead,
}

impl Role {
    pub const ALL: [Self; 4] = [Self::Member, Self::Moderator, Self::Admin, Self::Owner];

    pub fn can(self, p: Permission) -> bool {
        let least = match p {
            Permission::UserMute | Permission::UserKick => Self::Moderator,
            Permission::ChannelCreate
            | Permission::ChannelEdit
            | Permission::ChannelDelete
            | Permission::ServerEdit
            | Permission::UserBan
            | Permission::RoleAssign
            | Permission::AuditRead => Self::Admin,
        };
        self >= least
    }

    /// Whether this role may use `p` on a user with role `target`: only on lower
    /// roles, hence never on oneself.
    pub fn can_over(self, p: Permission, target: Self) -> bool {
        self.can(p) && self > target
    }

    /// Whether this role may change a user's role `from` one `to` another. Only roles
    /// below one's own can be given, except that the owner can hand over ownership.
    pub fn can_assign(self, from: Self, to: Self) -> bool {
        self.can_over(Permission::RoleAssign, from) && (self > to || self == Self::Owner)
    }

    /// Stable name, used in the database and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Moderator => "moderator",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == s)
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
    /// `detail` is the new [`Role::name`].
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
}

impl AuditAction {
    /// In declaration order: the position is the code on the wire.
    pub const ALL: [Self; 13] = [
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
    use Role::{Admin, Member, Moderator, Owner};

    #[test]
    fn roles_allow_what_the_prd_says() {
        for p in [Permission::UserMute, Permission::UserKick] {
            assert!(!Member.can(p) && Moderator.can(p) && Admin.can(p) && Owner.can(p));
        }
        for p in [
            Permission::ChannelCreate,
            Permission::ChannelEdit,
            Permission::ChannelDelete,
            Permission::ServerEdit,
            Permission::UserBan,
            Permission::RoleAssign,
            Permission::AuditRead,
        ] {
            assert!(!Member.can(p) && !Moderator.can(p) && Admin.can(p) && Owner.can(p));
        }
    }

    #[test]
    fn nobody_acts_on_an_equal_or_higher_role() {
        for actor in Role::ALL {
            for target in Role::ALL {
                let may = actor.can_over(Permission::UserKick, target);
                assert_eq!(may, actor >= Moderator && actor > target);
            }
        }
    }

    #[test]
    fn every_role_assignment() {
        let mut allowed = Vec::new();
        for actor in Role::ALL {
            for from in Role::ALL {
                for to in Role::ALL {
                    if from != to && actor.can_assign(from, to) {
                        allowed.push((actor, from, to));
                    }
                }
            }
        }
        assert_eq!(
            allowed,
            [
                (Admin, Member, Moderator),
                (Admin, Moderator, Member),
                (Owner, Member, Moderator),
                (Owner, Member, Admin),
                (Owner, Member, Owner),
                (Owner, Moderator, Member),
                (Owner, Moderator, Admin),
                (Owner, Moderator, Owner),
                (Owner, Admin, Member),
                (Owner, Admin, Moderator),
                (Owner, Admin, Owner),
            ]
        );
    }

    #[test]
    fn names_and_codes_are_consistent() {
        for r in Role::ALL {
            assert_eq!(Role::from_name(r.name()), Some(r));
            assert_eq!(Role::ALL[r as usize], r);
        }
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
