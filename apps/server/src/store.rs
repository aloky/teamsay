//! Server database (PRD §12): SQLite file in the data directory.
//!
//! Migrations run in one transaction each and are numbered by `PRAGMA user_version`;
//! foreign keys are on. Users (ADR-0009), channels and settings (ADR-0013, ADR-0017),
//! roles (ADR-0018), bans and the audit log (ADR-0014).
//!
//! Every administrative change checks the actor's role and writes its audit entry in the
//! same transaction. The database decides, not the running server: a role taken away on
//! the command line is gone at once.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, params};
use teamsay_protocol::channel::{ChannelIcon, ChannelSettings, Password};
use teamsay_protocol::control::{Channel, ErrorCode, MAX_CHANNELS, PublicKey, StateEvent};
use teamsay_protocol::moderation::{
    AuditAction, AuditEntry, Ban, MAX_ROLES, PAGE_SIZE, Permission, Permissions, Role, RoleId,
    RoleSettings, Roles, validate_reason,
};
use teamsay_transport::auth;

/// Each entry moves the schema from version `index` to `index + 1`.
const MIGRATIONS: &[&str] = &[
    // 1: users identified by their Ed25519 public key.
    "CREATE TABLE users (
        id            INTEGER PRIMARY KEY,
        public_key    BLOB    NOT NULL UNIQUE CHECK (length(public_key) = 32),
        display_name  TEXT    NOT NULL,
        created_at    INTEGER NOT NULL,
        last_seen_at  INTEGER NOT NULL
    ) STRICT;",
    // 2: channels, settings, administrators. AUTOINCREMENT: the id of a deleted channel
    // is never reused, so a client returning to its channel cannot end up in another.
    "ALTER TABLE users ADD COLUMN is_admin INTEGER NOT NULL DEFAULT 0
        CHECK (is_admin IN (0, 1));
    CREATE TABLE channels (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        name          TEXT    NOT NULL,
        position      INTEGER NOT NULL,
        created_at    INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE server_settings (
        key           TEXT    PRIMARY KEY,
        value         TEXT    NOT NULL
    ) STRICT;
    CREATE TABLE admin_tokens (
        hash          BLOB    PRIMARY KEY CHECK (length(hash) = 32),
        expires_at    INTEGER NOT NULL
    ) STRICT;",
    // 3: roles instead of the administrator flag, server mute, bans, audit log. Unused
    // tokens were made for administrators; now a token makes an owner.
    "ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'member'
        CHECK (role IN ('member', 'moderator', 'admin', 'owner'));
    UPDATE users SET role = 'admin' WHERE is_admin = 1;
    ALTER TABLE users DROP COLUMN is_admin;
    ALTER TABLE users ADD COLUMN server_muted INTEGER NOT NULL DEFAULT 0
        CHECK (server_muted IN (0, 1));
    CREATE UNIQUE INDEX one_owner ON users (role) WHERE role = 'owner';
    DELETE FROM admin_tokens;
    ALTER TABLE admin_tokens RENAME TO owner_tokens;
    CREATE TABLE bans (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id       INTEGER NOT NULL UNIQUE REFERENCES users (id),
        expires_at    INTEGER,
        reason        TEXT    NOT NULL,
        created_by    INTEGER NOT NULL REFERENCES users (id),
        created_at    INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE audit_log (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        actor_id      INTEGER REFERENCES users (id),
        actor_name    TEXT    NOT NULL,
        action        TEXT    NOT NULL,
        target_id     INTEGER NOT NULL,
        target_name   TEXT    NOT NULL,
        detail        TEXT    NOT NULL,
        minutes       INTEGER NOT NULL,
        created_at    INTEGER NOT NULL
    ) STRICT;",
    // 4: what administrators choose for a channel besides its name.
    "ALTER TABLE channels ADD COLUMN icon TEXT NOT NULL DEFAULT 'speaker';
    ALTER TABLE channels ADD COLUMN people_limit INTEGER NOT NULL DEFAULT 0
        CHECK (people_limit BETWEEN 0 AND 255);
    ALTER TABLE channels ADD COLUMN afk INTEGER NOT NULL DEFAULT 0 CHECK (afk IN (0, 1));
    ALTER TABLE channels ADD COLUMN idle_minutes INTEGER NOT NULL DEFAULT 0
        CHECK (idle_minutes BETWEEN 0 AND 65535);
    ALTER TABLE channels ADD COLUMN password BLOB CHECK (length(password) = 48);
    CREATE TABLE server_password (
        id            INTEGER PRIMARY KEY CHECK (id = 1),
        hash          BLOB    NOT NULL CHECK (length(hash) = 48)
    ) STRICT;
    ALTER TABLE users ADD COLUMN admitted INTEGER NOT NULL DEFAULT 0
        CHECK (admitted IN (0, 1));",
    // 5: roles of the server's own, each user has one or, as NULL, the default one. The ids
    // of the first three are those of `RoleId`. Who may enter a channel.
    "CREATE TABLE roles (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        name          TEXT    NOT NULL,
        color         INTEGER NOT NULL CHECK (color BETWEEN 0 AND 255),
        permissions   INTEGER NOT NULL CHECK (permissions BETWEEN 0 AND 65535),
        position      INTEGER NOT NULL,
        is_default    INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
        created_at    INTEGER NOT NULL
    ) STRICT;
    CREATE UNIQUE INDEX one_default_role ON roles (is_default) WHERE is_default = 1;
    INSERT INTO roles VALUES (1, 'Administrator', 1, 511, 1, 0, unixepoch()),
                             (2, 'Moderator',     2,  51, 2, 0, unixepoch()),
                             (3, 'Member',        0,   3, 3, 1, unixepoch());
    ALTER TABLE users ADD COLUMN is_owner INTEGER NOT NULL DEFAULT 0
        CHECK (is_owner IN (0, 1));
    ALTER TABLE users ADD COLUMN role_id INTEGER REFERENCES roles (id) ON DELETE SET NULL;
    UPDATE users SET is_owner = 1 WHERE role = 'owner';
    UPDATE users SET role_id = 1 WHERE role = 'admin';
    UPDATE users SET role_id = 2 WHERE role = 'moderator';
    DROP INDEX one_owner;
    ALTER TABLE users DROP COLUMN role;
    CREATE UNIQUE INDEX one_owner ON users (is_owner) WHERE is_owner = 1;
    ALTER TABLE channels ADD COLUMN restricted INTEGER NOT NULL DEFAULT 0
        CHECK (restricted IN (0, 1));
    CREATE TABLE channel_access (
        channel_id    INTEGER NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
        role_id       INTEGER NOT NULL REFERENCES roles (id) ON DELETE CASCADE,
        PRIMARY KEY (channel_id, role_id)
    ) STRICT;",
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("database schema version {0} is newer than this server ({1}); upgrade the server")]
    TooNew(u32, u32),
    #[error("no system randomness")]
    NoRandomness,
    #[error("user ids exhausted")]
    IdsExhausted,
    /// The request is not allowed or not possible; nothing was changed.
    #[error("refused: {0:?}")]
    Refused(ErrorCode),
    /// Unix time in seconds, 0: forever.
    #[error("banned until {until}")]
    Banned { until: u64 },
    #[error("server password missing or wrong")]
    PasswordNeeded,
}

/// A known or new user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Login {
    /// Persistent; also the user's voice `sender_id`.
    pub id: u32,
    pub role: RoleId,
    pub server_muted: bool,
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut db: Connection) -> Result<Self, StoreError> {
        db.pragma_update(None, "foreign_keys", true)?;
        // WAL: readers do not block the writer; a crash cannot corrupt the file.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        migrate(&mut db)?;
        Ok(Self { db })
    }

    #[cfg(test)]
    pub fn login(&mut self, public_key: &PublicKey, nickname: &str) -> Result<Login, StoreError> {
        self.login_with(public_key, nickname, &Password::default())
    }

    /// The nickname that is shown where the user is not online.
    pub fn rename(&mut self, id: u32, nickname: &str) -> Result<(), StoreError> {
        self.db.execute(
            "UPDATE users SET display_name = ?2 WHERE id = ?1",
            params![id, nickname],
        )?;
        Ok(())
    }

    /// Makes `public_key` the owner of a server that nobody has entered yet.
    pub fn found(&mut self, public_key: &PublicKey, password: &Password) -> Result<(), StoreError> {
        let owner = self.login_with(public_key, "", &Password::default())?.id;
        let tx = self.db.transaction()?;
        make_owner(&tx, owner)?;
        if !password.0.is_empty() {
            store_server_password(&tx, owner, password, &[])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Finds or creates the user behind `public_key` and records the visit. A banned
    /// user gets [`StoreError::Banned`]; one who does not know the server's password, and
    /// is neither the owner nor remembered to have known it, [`StoreError::PasswordNeeded`].
    pub fn login_with(
        &mut self,
        public_key: &PublicKey,
        nickname: &str,
        password: &Password,
    ) -> Result<Login, StoreError> {
        let now = unix_now();
        let tx = self.db.transaction()?;
        let ban: Option<Option<i64>> = tx
            .query_row(
                "SELECT expires_at FROM bans JOIN users ON users.id = user_id
                 WHERE public_key = ?1 AND (expires_at IS NULL OR expires_at > ?2)",
                params![public_key.as_slice(), now],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(expires) = ban {
            return Err(StoreError::Banned {
                until: expires.map_or(0, i64::unsigned_abs),
            });
        }
        let admitted: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM users WHERE public_key = ?1
                            AND (admitted = 1 OR is_owner = 1))",
            [public_key.as_slice()],
            |r| r.get(0),
        )?;
        let hash = server_password(&tx)?.filter(|_| !admitted);
        let wrong = |h: &Vec<u8>| password.0.is_empty() || !crate::password::verify(&password.0, h);
        if hash.as_ref().is_some_and(wrong) {
            return Err(StoreError::PasswordNeeded);
        }
        let read = |r: &rusqlite::Row| Ok((r.get(0)?, get_role(r, 1)?, r.get(2)?));
        let found: Option<(i64, RoleId, bool)> = tx
            .query_row(
                &format!(
                    "UPDATE users SET display_name = ?2, last_seen_at = ?3
                 WHERE public_key = ?1 RETURNING id, {ROLE}, server_muted"
                ),
                params![public_key.as_slice(), nickname, now],
                read,
            )
            .optional()?;
        let (id, role, server_muted) = match found {
            Some(v) => v,
            None => tx.query_row(
                &format!(
                    "INSERT INTO users (public_key, display_name, created_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?3) RETURNING id, {ROLE}, server_muted"
                ),
                params![public_key.as_slice(), nickname, now],
                read,
            )?,
        };
        if hash.is_some() {
            tx.execute("UPDATE users SET admitted = 1 WHERE id = ?1", [id])?;
        }
        // 0 means "no sender" in voice datagrams; SQLite starts at 1.
        let id = u32::try_from(id)
            .ok()
            .filter(|&id| id != 0)
            .ok_or(StoreError::IdsExhausted)?;
        tx.commit()?;
        Ok(Login {
            id,
            role,
            server_muted,
        })
    }

    /// The stored channels in display order. A database without any gets `initial`.
    pub fn channels_or_init(&mut self, initial: &[String]) -> Result<Vec<Channel>, StoreError> {
        let tx = self.db.transaction()?;
        let mut channels = channels(&tx)?;
        if channels.is_empty() {
            for name in initial {
                channels.push(insert_channel(
                    &tx,
                    &channels,
                    &ChannelSettings::named(name),
                    None,
                )?);
            }
        }
        tx.commit()?;
        Ok(channels)
    }

    /// Stores `name` if given; returns the stored name, if any.
    pub fn server_name(&mut self, name: Option<&str>) -> Result<Option<String>, StoreError> {
        if let Some(name) = name {
            self.db.execute(
                "INSERT INTO server_settings (key, value) VALUES ('server_name', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [name],
            )?;
        }
        Ok(self
            .db
            .query_row(
                "SELECT value FROM server_settings WHERE key = 'server_name'",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn has_password(&self) -> Result<bool, StoreError> {
        Ok(server_password(&self.db)?.is_some())
    }

    /// An empty password removes it. `online` are the users who need not give the new one.
    pub fn set_server_password(
        &mut self,
        actor: u32,
        password: &Password,
        online: &[u32],
    ) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        require(&tx, actor, Permission::ServerEdit)?;
        store_server_password(&tx, actor, password, online)?;
        tx.commit()?;
        Ok(())
    }

    /// From the command line, whose user may do anything. A running server asks for it at
    /// once.
    pub fn set_server_password_from_console(
        &mut self,
        password: &Password,
    ) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        store_server_password(&tx, CONSOLE, password, &[])?;
        tx.commit()?;
        Ok(())
    }

    /// Creates a channel at the end of the list for the user `actor`.
    pub fn create_channel(
        &mut self,
        actor: u32,
        settings: &ChannelSettings,
        password: &Password,
    ) -> Result<Channel, StoreError> {
        let tx = self.db.transaction()?;
        require(&tx, actor, Permission::ChannelEdit)?;
        let hash = password_hash(password)?;
        let channel = insert_channel(&tx, &channels(&tx)?, settings, hash)?;
        Record::new(
            AuditAction::ChannelCreated,
            channel.id,
            &channel.settings.name,
        )
        .write(&tx, actor)?;
        tx.commit()?;
        Ok(channel)
    }

    /// `password` as in `Request::EditChannel`. Returns the channel as stored, or `None`
    /// if nothing changed.
    pub fn edit_channel(
        &mut self,
        actor: u32,
        id: u32,
        settings: &ChannelSettings,
        password: Option<&Password>,
    ) -> Result<Option<Channel>, StoreError> {
        let tx = self.db.transaction()?;
        require(&tx, actor, Permission::ChannelEdit)?;
        let mut others = channels(&tx)?;
        let Some(at) = others.iter().position(|c| c.id == id) else {
            return Err(StoreError::Refused(ErrorCode::UnknownChannel));
        };
        let old = others.remove(at);
        let settings = checked_settings(&tx, &others, settings)?;
        // Only a password that is given can differ; the old one is not known.
        let password = password.filter(|p| old.locked || !p.0.is_empty());
        if settings == old.settings && password.is_none() {
            return Ok(None);
        }
        let mut locked = old.locked;
        if let Some(p) = password {
            let hash = password_hash(p)?;
            locked = hash.is_some();
            tx.execute(
                "UPDATE channels SET password = ?2 WHERE id = ?1",
                params![id, hash],
            )?;
        }
        let changed = Channel {
            id,
            settings,
            locked,
        };
        others.push(changed);
        if !others.iter().any(is_open) {
            return Err(StoreError::Refused(ErrorCode::LastOpenChannel));
        }
        let settings = others.pop().expect("just pushed").settings;
        store_access(&tx, id, settings.access.as_ref())?;
        let old = old.settings;
        tx.execute(
            "UPDATE channels SET name = ?2, icon = ?3, people_limit = ?4, afk = ?5,
                                 idle_minutes = ?6 WHERE id = ?1",
            params![
                id,
                settings.name,
                settings.icon.name(),
                settings.limit,
                settings.afk,
                settings.idle_minutes
            ],
        )?;
        if settings.name != old.name {
            Record {
                detail: &settings.name,
                ..Record::new(AuditAction::ChannelRenamed, id, &old.name)
            }
            .write(&tx, actor)?;
        }
        let renamed = ChannelSettings {
            name: settings.name.clone(),
            ..old
        };
        if settings != renamed || password.is_some() {
            Record::new(AuditAction::ChannelEdited, id, &settings.name).write(&tx, actor)?;
        }
        tx.commit()?;
        Ok(Some(Channel {
            id,
            settings,
            locked,
        }))
    }

    /// See [`crate::password`]. `None` if the channel has no password.
    pub fn channel_password(&self, id: u32) -> Result<Option<Vec<u8>>, StoreError> {
        let stored = self
            .db
            .query_row("SELECT password FROM channels WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(stored.flatten())
    }

    /// Puts a channel at the place `to` of the list, or at its end if there are fewer.
    /// Returns the place, or `None` if it was there already.
    pub fn move_channel(
        &mut self,
        actor: u32,
        id: u32,
        to: u16,
    ) -> Result<Option<u16>, StoreError> {
        let tx = self.db.transaction()?;
        require(&tx, actor, Permission::ChannelEdit)?;
        let mut all = channels(&tx)?;
        let Some(from) = all.iter().position(|c| c.id == id) else {
            return Err(StoreError::Refused(ErrorCode::UnknownChannel));
        };
        let to = usize::from(to).min(all.len() - 1);
        if to == from {
            return Ok(None);
        }
        let channel = all.remove(from);
        Record::new(AuditAction::ChannelEdited, id, &channel.settings.name).write(&tx, actor)?;
        all.insert(to, channel);
        for (position, c) in (1u32..).zip(&all) {
            tx.execute(
                "UPDATE channels SET position = ?2 WHERE id = ?1",
                params![c.id, position],
            )?;
        }
        tx.commit()?;
        Ok(Some(u16::try_from(to).expect("at most MAX_CHANNELS")))
    }

    pub fn delete_channel(&mut self, actor: u32, id: u32) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        require(&tx, actor, Permission::ChannelEdit)?;
        let all = channels(&tx)?;
        let Some(channel) = all.iter().find(|c| c.id == id) else {
            return Err(StoreError::Refused(ErrorCode::UnknownChannel));
        };
        if all.len() == 1 {
            return Err(StoreError::Refused(ErrorCode::LastChannel));
        }
        if !all.iter().any(|c| c.id != id && is_open(c)) {
            return Err(StoreError::Refused(ErrorCode::LastOpenChannel));
        }
        tx.execute("DELETE FROM channels WHERE id = ?1", [id])?;
        Record::new(AuditAction::ChannelDeleted, id, &channel.settings.name).write(&tx, actor)?;
        tx.commit()?;
        Ok(())
    }

    /// Makes a one-time owner token valid for `ttl`; earlier unused tokens
    /// stop working. Only its hash is stored.
    pub fn new_owner_token(&mut self, ttl: Duration) -> Result<String, StoreError> {
        let token = auth::new_token().map_err(|_| StoreError::NoRandomness)?;
        let expires = unix_now().saturating_add_unsigned(ttl.as_secs());
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM owner_tokens", [])?;
        tx.execute(
            "INSERT INTO owner_tokens (hash, expires_at) VALUES (?1, ?2)",
            params![auth::token_hash(&token).as_slice(), expires],
        )?;
        tx.commit()?;
        Ok(token)
    }

    /// Lets `token`, chosen by whoever set the server up, make the first owner. It works until
    /// there is one. Returns false if there is already.
    pub fn offer_owner_token(&mut self, token: &str) -> Result<bool, StoreError> {
        let tx = self.db.transaction()?;
        let owned: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM users WHERE is_owner = 1)",
            [],
            |r| r.get(0),
        )?;
        if owned {
            return Ok(false);
        }
        tx.execute("DELETE FROM owner_tokens", [])?;
        tx.execute(
            "INSERT INTO owner_tokens (hash, expires_at) VALUES (?1, ?2)",
            params![auth::token_hash(token).as_slice(), i64::MAX],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Uses up `token` and makes `user` the owner. The events are what changed.
    pub fn claim_owner(&mut self, user: u32, token: &str) -> Result<Vec<StateEvent>, StoreError> {
        let tx = self.db.transaction()?;
        let used = tx.execute(
            "DELETE FROM owner_tokens WHERE hash = ?1 AND expires_at > ?2",
            params![auth::token_hash(token).as_slice(), unix_now()],
        )?;
        if used == 0 {
            return Err(StoreError::Refused(ErrorCode::InvalidToken));
        }
        let me = target(&tx, user)?;
        let events = make_owner(&tx, user)?;
        Record::new(AuditAction::OwnerClaimed, user, &me.name).write(&tx, user)?;
        tx.commit()?;
        Ok(events)
    }

    /// The events are what changed, none if `user` had the role already.
    pub fn set_role(
        &mut self,
        actor: u32,
        user: u32,
        role: RoleId,
    ) -> Result<Vec<StateEvent>, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require(&tx, actor, Permission::RoleAssign)?;
        let t = target(&tx, user)?;
        if role != RoleId::OWNER && mine.roles.get(role).is_none() {
            return Err(StoreError::Refused(ErrorCode::UnknownRole));
        }
        if !mine.roles.can_assign(mine.role, t.role, role) {
            return Err(StoreError::Refused(ErrorCode::Forbidden));
        }
        if t.role == role {
            return Ok(Vec::new());
        }
        let events = if role == RoleId::OWNER {
            make_owner(&tx, user)?
        } else {
            store_role(&tx, user, role)?;
            vec![StateEvent::UserRole { user, role }]
        };
        Record {
            detail: mine.roles.name(role),
            ..Record::new(AuditAction::RoleChanged, user, &t.name)
        }
        .write(&tx, actor)?;
        tx.commit()?;
        Ok(events)
    }

    /// From the command line, whose user may do anything; an owner is made with a token
    /// so that a mistyped id cannot give the server away. Returns whether it changed.
    pub fn set_role_from_console(&mut self, user: u32, name: &str) -> Result<bool, StoreError> {
        let tx = self.db.transaction()?;
        let roles = roles(&tx)?;
        let lower = name.trim().to_lowercase();
        let named = |r: &&Role| r.settings.name.to_lowercase() == lower;
        let Some(role) = roles.list.iter().find(named) else {
            return Err(StoreError::Refused(ErrorCode::UnknownRole));
        };
        let t = target(&tx, user)?;
        if t.role == role.id {
            return Ok(false);
        }
        store_role(&tx, user, role.id)?;
        Record {
            detail: &role.settings.name,
            ..Record::new(AuditAction::RoleChanged, user, &t.name)
        }
        .write(&tx, CONSOLE)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn roles(&self) -> Result<Roles, StoreError> {
        roles(&self.db)
    }

    /// Creates a role below all others. Returns all roles.
    pub fn create_role(
        &mut self,
        actor: u32,
        settings: &RoleSettings,
    ) -> Result<Roles, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require(&tx, actor, Permission::RoleAssign)?;
        if mine.roles.list.len() >= MAX_ROLES {
            return Err(StoreError::Refused(ErrorCode::TooManyRoles));
        }
        let new = checked_role(&mine.roles.list, settings)?;
        let nothing = Permissions::default();
        if !mine.roles.can_grant(mine.role, nothing, new.permissions) {
            return Err(StoreError::Refused(ErrorCode::Forbidden));
        }
        let id: u32 = tx.query_row(
            "INSERT INTO roles (name, color, permissions, created_at, position)
             VALUES (?1, ?2, ?3, ?4, (SELECT max(position) + 1 FROM roles)) RETURNING id",
            params![new.name, new.color, new.permissions.bits(), unix_now()],
            |r| r.get(0),
        )?;
        Record::new(AuditAction::RoleCreated, id, &new.name).write(&tx, actor)?;
        let all = roles(&tx)?;
        tx.commit()?;
        Ok(all)
    }

    /// Returns all roles, or `None` if nothing changed.
    pub fn edit_role(&mut self, actor: u32, role: &Role) -> Result<Option<Roles>, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require_over(&tx, actor, role.id)?;
        let mut others = mine.roles.list.clone();
        let at = mine.roles.rank(role.id) - 1;
        let old = others.remove(at).settings;
        let new = checked_role(&others, &role.settings)?;
        if !mine
            .roles
            .can_grant(mine.role, old.permissions, new.permissions)
        {
            return Err(StoreError::Refused(ErrorCode::Forbidden));
        }
        if new == old {
            return Ok(None);
        }
        tx.execute(
            "UPDATE roles SET name = ?2, color = ?3, permissions = ?4 WHERE id = ?1",
            params![role.id.0, new.name, new.color, new.permissions.bits()],
        )?;
        let detail = if new.name == old.name { "" } else { &new.name };
        Record {
            detail,
            ..Record::new(AuditAction::RoleEdited, role.id.0, &old.name)
        }
        .write(&tx, actor)?;
        let all = roles(&tx)?;
        tx.commit()?;
        Ok(Some(all))
    }

    /// Puts a role at the place `to`, or at the end if there are fewer. Nobody can put one
    /// above their own.
    pub fn move_role(
        &mut self,
        actor: u32,
        role: RoleId,
        to: u16,
    ) -> Result<Option<Roles>, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require_over(&tx, actor, role)?;
        let mut all = mine.roles.clone();
        let to = usize::from(to).min(all.list.len() - 1);
        let from = all.rank(role) - 1;
        // The place 0 has the rank 1.
        if to < all.rank(mine.role) {
            return Err(StoreError::Refused(ErrorCode::Forbidden));
        }
        if to == from {
            return Ok(None);
        }
        let moved = all.list.remove(from);
        Record::new(AuditAction::RoleEdited, role.0, &moved.settings.name).write(&tx, actor)?;
        all.list.insert(to, moved);
        for (position, r) in (1u32..).zip(&all.list) {
            tx.execute(
                "UPDATE roles SET position = ?2 WHERE id = ?1",
                params![r.id.0, position],
            )?;
        }
        tx.commit()?;
        Ok(Some(all))
    }

    /// Its users get the default role. The events are what changed; `online` is everyone
    /// whose role is to be announced.
    pub fn delete_role(
        &mut self,
        actor: u32,
        role: RoleId,
        online: &[u32],
    ) -> Result<Vec<StateEvent>, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require_over(&tx, actor, role)?;
        if role == mine.roles.default {
            return Err(StoreError::Refused(ErrorCode::DefaultRole));
        }
        let before = (channels(&tx)?, online_roles(&tx, online)?);
        tx.execute("DELETE FROM roles WHERE id = ?1", [role.0])?;
        Record::new(AuditAction::RoleDeleted, role.0, mine.roles.name(role)).write(&tx, actor)?;
        let mut events = role_events(&tx, online, &before.1)?;
        for (old, new) in before.0.iter().zip(channels(&tx)?) {
            if *old != new {
                events.push(StateEvent::ChannelChanged(new));
            }
        }
        events.push(StateEvent::RolesChanged(roles(&tx)?));
        tx.commit()?;
        Ok(events)
    }

    /// Like [`Store::delete_role`].
    pub fn set_default_role(
        &mut self,
        actor: u32,
        role: RoleId,
        online: &[u32],
    ) -> Result<Vec<StateEvent>, StoreError> {
        let tx = self.db.transaction()?;
        let mine = require_over(&tx, actor, role)?;
        if role == mine.roles.default {
            return Ok(Vec::new());
        }
        let before = online_roles(&tx, online)?;
        tx.execute("UPDATE roles SET is_default = 0", [])?;
        tx.execute("UPDATE roles SET is_default = 1 WHERE id = ?1", [role.0])?;
        Record::new(AuditAction::RoleEdited, role.0, mine.roles.name(role)).write(&tx, actor)?;
        let mut events = role_events(&tx, online, &before)?;
        events.push(StateEvent::RolesChanged(roles(&tx)?));
        tx.commit()?;
        Ok(events)
    }

    /// Returns whether it changed.
    pub fn set_server_mute(
        &mut self,
        actor: u32,
        user: u32,
        muted: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.db.transaction()?;
        let t = target_under(&tx, actor, Permission::UserMute, user)?;
        let changed = tx.execute(
            "UPDATE users SET server_muted = ?2 WHERE id = ?1 AND server_muted <> ?2",
            params![user, muted],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let action = if muted {
            AuditAction::Muted
        } else {
            AuditAction::Unmuted
        };
        Record::new(action, user, &t.name).write(&tx, actor)?;
        tx.commit()?;
        Ok(true)
    }

    /// Checks and records a kick; the caller disconnects the user. Returns the reason
    /// trimmed.
    pub fn kick(&mut self, actor: u32, user: u32, reason: &str) -> Result<String, StoreError> {
        let tx = self.db.transaction()?;
        let t = target_under(&tx, actor, Permission::UserKick, user)?;
        let reason = checked_reason(reason)?;
        Record {
            detail: &reason,
            ..Record::new(AuditAction::Kicked, user, &t.name)
        }
        .write(&tx, actor)?;
        tx.commit()?;
        Ok(reason)
    }

    /// Bans a user for `minutes`, 0: forever; replaces an earlier ban. The caller
    /// disconnects the user. Returns the reason trimmed.
    pub fn ban(
        &mut self,
        actor: u32,
        user: u32,
        minutes: u32,
        reason: &str,
    ) -> Result<String, StoreError> {
        let tx = self.db.transaction()?;
        let t = target_under(&tx, actor, Permission::UserBan, user)?;
        let reason = checked_reason(reason)?;
        let now = unix_now();
        let expires = (minutes != 0).then(|| now.saturating_add(i64::from(minutes) * 60));
        tx.execute(
            "DELETE FROM bans WHERE user_id = ?1 OR expires_at <= ?2",
            params![user, now],
        )?;
        tx.execute(
            "INSERT INTO bans (user_id, expires_at, reason, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![user, expires, reason, actor, now],
        )?;
        Record {
            detail: &reason,
            minutes,
            ..Record::new(AuditAction::Banned, user, &t.name)
        }
        .write(&tx, actor)?;
        tx.commit()?;
        Ok(reason)
    }

    /// Lifting a ban that is not there is a success without an audit entry.
    pub fn unban(&mut self, actor: u32, user: u32) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        let t = target_under(&tx, actor, Permission::UserBan, user)?;
        if tx.execute("DELETE FROM bans WHERE user_id = ?1", [user])? > 0 {
            Record::new(AuditAction::Unbanned, user, &t.name).write(&tx, actor)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns whether there was a ban.
    pub fn unban_from_console(&mut self, user: u32) -> Result<bool, StoreError> {
        let tx = self.db.transaction()?;
        let t = target(&tx, user)?;
        let found = tx.execute("DELETE FROM bans WHERE user_id = ?1", [user])? > 0;
        if found {
            Record::new(AuditAction::Unbanned, user, &t.name).write(&tx, CONSOLE)?;
        }
        tx.commit()?;
        Ok(found)
    }

    /// Bans in force with an id below `before` (0: any), newest first, one page.
    pub fn bans(&self, before: u32) -> Result<Vec<Ban>, StoreError> {
        let mut q = self.db.prepare(
            "SELECT b.id, b.user_id, u.display_name, coalesce(b.expires_at, 0), b.reason,
                    a.display_name
             FROM bans b JOIN users u ON u.id = b.user_id JOIN users a ON a.id = b.created_by
             WHERE (?1 = 0 OR b.id < ?1) AND (b.expires_at IS NULL OR b.expires_at > ?2)
             ORDER BY b.id DESC LIMIT ?3",
        )?;
        let rows = q.query_map(params![before, unix_now(), PAGE_SIZE as i64], |r| {
            Ok(Ban {
                id: r.get(0)?,
                user: r.get(1)?,
                nickname: r.get(2)?,
                until: r.get::<_, i64>(3)?.unsigned_abs(),
                reason: r.get(4)?,
                by: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Like [`Store::bans`] for a user of the running server, who must be allowed to.
    pub fn bans_for(&self, actor: u32, before: u32) -> Result<Vec<Ban>, StoreError> {
        require(&self.db, actor, Permission::UserBan)?;
        self.bans(before)
    }

    /// Administrative actions with an id below `before` (0: any), newest first, one page.
    pub fn audit(&self, before: u32) -> Result<Vec<AuditEntry>, StoreError> {
        let mut q = self.db.prepare(
            "SELECT id, created_at, coalesce(actor_id, 0), actor_name, action, target_id,
                    target_name, detail, minutes
             FROM audit_log WHERE ?1 = 0 OR id < ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = q.query_map(params![before, PAGE_SIZE as i64], |r| {
            Ok(AuditEntry {
                id: r.get(0)?,
                time: r.get::<_, i64>(1)?.unsigned_abs(),
                actor: r.get(2)?,
                actor_name: r.get(3)?,
                action: parsed(4, &r.get::<_, String>(4)?, AuditAction::from_name)?,
                target: r.get(5)?,
                target_name: r.get(6)?,
                detail: r.get(7)?,
                minutes: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Like [`Store::audit`] for a user of the running server, who must be allowed to.
    pub fn audit_for(&self, actor: u32, before: u32) -> Result<Vec<AuditEntry>, StoreError> {
        require(&self.db, actor, Permission::AuditRead)?;
        self.audit(before)
    }

    /// Everyone who was given a role, and the owner, highest first: id, role, last nickname.
    pub fn staff(&self) -> Result<Vec<(u32, RoleId, String)>, StoreError> {
        let roles = roles(&self.db)?;
        let mut q = self.db.prepare(&format!(
            "SELECT id, {ROLE}, display_name FROM users WHERE is_owner = 1 OR role_id IS NOT NULL"
        ))?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, get_role(r, 1)?, r.get(2)?)))?;
        let mut staff: Vec<(u32, RoleId, String)> = rows.collect::<Result<_, _>>()?;
        staff.sort_by_key(|&(id, role, _)| (roles.rank(role), id));
        Ok(staff)
    }

    /// A Unix time as local date and time, for the command line.
    pub fn local_time(&self, unix: u64) -> Result<String, StoreError> {
        Ok(self.db.query_row(
            "SELECT coalesce(datetime(?1, 'unixepoch', 'localtime'), '?')",
            [i64::try_from(unix).unwrap_or(i64::MAX)],
            |r| r.get(0),
        )?)
    }

    pub fn user_count(&self) -> Result<u64, StoreError> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
        Ok(n.unsigned_abs())
    }
}

fn channels(db: &Connection) -> Result<Vec<Channel>, StoreError> {
    let mut q = db.prepare(
        "SELECT id, name, icon, people_limit, afk, idle_minutes, password IS NOT NULL,
                restricted
         FROM channels
         ORDER BY position, id",
    )?;
    let rows = q.query_map([], |r| {
        Ok(Channel {
            id: r.get(0)?,
            settings: ChannelSettings {
                name: r.get(1)?,
                icon: parsed(2, &r.get::<_, String>(2)?, ChannelIcon::from_name)?,
                limit: r.get(3)?,
                afk: r.get(4)?,
                idle_minutes: r.get(5)?,
                access: r.get::<_, bool>(7)?.then(Vec::new),
            },
            locked: r.get(6)?,
        })
    })?;
    let mut all: Vec<Channel> = rows.collect::<Result<_, _>>()?;
    let mut q =
        db.prepare("SELECT role_id FROM channel_access WHERE channel_id = ?1 ORDER BY 1")?;
    for c in &mut all {
        if let Some(access) = &mut c.settings.access {
            let ids = q.query_map([c.id], |r| r.get(0).map(RoleId))?;
            *access = ids.collect::<Result<_, _>>()?;
        }
    }
    Ok(all)
}

fn store_access(
    db: &Connection,
    channel: u32,
    access: Option<&Vec<RoleId>>,
) -> Result<(), StoreError> {
    db.execute(
        "UPDATE channels SET restricted = ?2 WHERE id = ?1",
        params![channel, access.is_some()],
    )?;
    db.execute(
        "DELETE FROM channel_access WHERE channel_id = ?1",
        [channel],
    )?;
    for role in access.into_iter().flatten() {
        db.execute(
            "INSERT INTO channel_access VALUES (?1, ?2)",
            params![channel, role.0],
        )?;
    }
    Ok(())
}

fn server_password(db: &Connection) -> Result<Option<Vec<u8>>, StoreError> {
    Ok(db
        .query_row("SELECT hash FROM server_password", [], |r| r.get(0))
        .optional()?)
}

fn store_server_password(
    db: &Connection,
    actor: u32,
    password: &Password,
    online: &[u32],
) -> Result<(), StoreError> {
    let hash = password_hash(password)?;
    db.execute("DELETE FROM server_password", [])?;
    db.execute("UPDATE users SET admitted = 0", [])?;
    let action = if let Some(hash) = hash {
        db.execute("INSERT INTO server_password VALUES (1, ?1)", [hash])?;
        for user in online {
            db.execute("UPDATE users SET admitted = 1 WHERE id = ?1", [user])?;
        }
        AuditAction::ServerLocked
    } else {
        AuditAction::ServerUnlocked
    };
    Record::new(action, 0, "").write(db, actor)
}

/// What to store for a password, `None` for an empty one.
fn password_hash(p: &Password) -> Result<Option<Vec<u8>>, StoreError> {
    if p.0.is_empty() {
        return Ok(None);
    }
    if !p.is_valid() {
        return Err(StoreError::Refused(ErrorCode::InvalidText));
    }
    let hash = crate::password::hash(&p.0).ok_or(StoreError::NoRandomness)?;
    Ok(Some(hash))
}

/// Everyone can enter: where newcomers go.
fn is_open(c: &Channel) -> bool {
    !c.locked && c.settings.access.is_none()
}

/// The settings within their limits, if the name is valid and not used by `others`.
/// SQLite compares only ASCII ignoring case, hence here.
fn checked_settings(
    db: &Connection,
    others: &[Channel],
    settings: &ChannelSettings,
) -> Result<ChannelSettings, StoreError> {
    let mut settings = settings
        .validated()
        .ok_or(StoreError::Refused(ErrorCode::InvalidName))?;
    if let Some(access) = &mut settings.access {
        // As they are stored; a role may just have been deleted.
        let roles = roles(db)?;
        access.retain(|&r| roles.get(r).is_some());
        access.sort_by_key(|r| r.0);
        access.dedup();
    }
    let lower = settings.name.to_lowercase();
    if others
        .iter()
        .any(|c| c.settings.name.to_lowercase() == lower)
    {
        return Err(StoreError::Refused(ErrorCode::NameTaken));
    }
    Ok(settings)
}

fn insert_channel(
    db: &Connection,
    existing: &[Channel],
    settings: &ChannelSettings,
    password: Option<Vec<u8>>,
) -> Result<Channel, StoreError> {
    if existing.len() >= MAX_CHANNELS {
        return Err(StoreError::Refused(ErrorCode::TooManyChannels));
    }
    let settings = checked_settings(db, existing, settings)?;
    let id = db.query_row(
        "INSERT INTO channels (name, icon, people_limit, afk, idle_minutes, created_at, password,
                               position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                 (SELECT coalesce(max(position), 0) + 1 FROM channels)) RETURNING id",
        params![
            settings.name,
            settings.icon.name(),
            settings.limit,
            settings.afk,
            settings.idle_minutes,
            unix_now(),
            password
        ],
        |r| r.get(0),
    )?;
    store_access(db, id, settings.access.as_ref())?;
    Ok(Channel {
        id,
        settings,
        locked: password.is_some(),
    })
}

/// Actor of changes made on the command line; user ids start at 1.
const CONSOLE: u32 = 0;

/// An audit entry to be written.
struct Record<'a> {
    action: AuditAction,
    target: u32,
    target_name: &'a str,
    detail: &'a str,
    minutes: u32,
}

impl<'a> Record<'a> {
    fn new(action: AuditAction, target: u32, target_name: &'a str) -> Self {
        Self {
            action,
            target,
            target_name,
            detail: "",
            minutes: 0,
        }
    }

    fn write(&self, db: &Connection, actor: u32) -> Result<(), StoreError> {
        db.execute(
            "INSERT INTO audit_log (actor_id, actor_name, action, target_id, target_name,
                                    detail, minutes, created_at)
             VALUES (nullif(?1, 0),
                     coalesce((SELECT display_name FROM users WHERE id = ?1), ''),
                     ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                actor,
                self.action.name(),
                self.target,
                self.target_name,
                self.detail,
                self.minutes,
                unix_now()
            ],
        )?;
        Ok(())
    }
}

/// The role of a row of `users` as an id, the owner's being 0.
const ROLE: &str = "CASE WHEN is_owner = 1 THEN 0
         ELSE coalesce(role_id, (SELECT id FROM roles WHERE is_default = 1)) END";

/// A user about to be acted on.
struct Target {
    role: RoleId,
    name: String,
}

fn target(db: &Connection, user: u32) -> Result<Target, StoreError> {
    db.query_row(
        &format!("SELECT {ROLE}, display_name FROM users WHERE id = ?1"),
        [user],
        |r| {
            Ok(Target {
                role: get_role(r, 0)?,
                name: r.get(1)?,
            })
        },
    )
    .optional()?
    .ok_or(StoreError::Refused(ErrorCode::UnknownUser))
}

/// Who asks for a change.
struct Actor {
    role: RoleId,
    roles: Roles,
}

/// `actor`, if their role allows `p`.
fn require(db: &Connection, actor: u32, p: Permission) -> Result<Actor, StoreError> {
    let roles = roles(db)?;
    match target(db, actor) {
        Ok(t) if roles.can(t.role, p) => Ok(Actor {
            role: t.role,
            roles,
        }),
        Ok(_) | Err(StoreError::Refused(_)) => Err(StoreError::Refused(ErrorCode::Forbidden)),
        Err(e) => Err(e),
    }
}

/// `actor`, if they may change the role `role`.
fn require_over(db: &Connection, actor: u32, role: RoleId) -> Result<Actor, StoreError> {
    let mine = require(db, actor, Permission::RoleAssign)?;
    if mine.roles.can_change(mine.role, role) {
        Ok(mine)
    } else if role != RoleId::OWNER && mine.roles.get(role).is_none() {
        Err(StoreError::Refused(ErrorCode::UnknownRole))
    } else {
        Err(StoreError::Refused(ErrorCode::Forbidden))
    }
}

/// `user`, if `actor` may use `p` on them.
fn target_under(
    db: &Connection,
    actor: u32,
    p: Permission,
    user: u32,
) -> Result<Target, StoreError> {
    let mine = require(db, actor, p)?;
    let t = target(db, user)?;
    if mine.roles.can_over(mine.role, p, t.role) {
        Ok(t)
    } else {
        Err(StoreError::Refused(ErrorCode::Forbidden))
    }
}

fn roles(db: &Connection) -> Result<Roles, StoreError> {
    let mut q = db.prepare(
        "SELECT id, name, color, permissions, is_default FROM roles ORDER BY position, id",
    )?;
    let mut default = RoleId::MEMBER;
    let rows = q.query_map([], |r| {
        let id = RoleId(r.get(0)?);
        if r.get(4)? {
            default = id;
        }
        // Bits this version does not know are lost, never gained.
        let bits: u16 = r.get(3)?;
        let settings = RoleSettings {
            name: r.get(1)?,
            color: r.get(2)?,
            permissions: Permissions::from_bits(bits & Permissions::EVERY.bits())
                .unwrap_or_default(),
        };
        Ok(Role { id, settings })
    })?;
    let list = rows.collect::<Result<_, _>>()?;
    Ok(Roles { list, default })
}

/// The settings, if they are valid and the name is not used by `others`.
fn checked_role(others: &[Role], settings: &RoleSettings) -> Result<RoleSettings, StoreError> {
    let settings = settings
        .validated()
        .ok_or(StoreError::Refused(ErrorCode::InvalidName))?;
    let lower = settings.name.to_lowercase();
    if others
        .iter()
        .any(|r| r.settings.name.to_lowercase() == lower)
    {
        return Err(StoreError::Refused(ErrorCode::NameTaken));
    }
    Ok(settings)
}

fn online_roles(db: &Connection, online: &[u32]) -> Result<Vec<RoleId>, StoreError> {
    online
        .iter()
        .map(|&user| Ok(target(db, user)?.role))
        .collect()
}

/// For those whose role is no longer the one in `before`.
fn role_events(
    db: &Connection,
    online: &[u32],
    before: &[RoleId],
) -> Result<Vec<StateEvent>, StoreError> {
    let now = online_roles(db, online)?;
    let changed = online.iter().zip(before).zip(now);
    Ok(changed
        .filter(|((_, before), now)| *before != now)
        .map(|((&user, _), role)| StateEvent::UserRole { user, role })
        .collect())
}

/// Not for ownership. The default role is stored as none, so that it follows the default.
fn store_role(db: &Connection, user: u32, role: RoleId) -> Result<(), StoreError> {
    db.execute(
        "UPDATE users SET is_owner = 0,
             role_id = (SELECT id FROM roles WHERE id = ?2 AND is_default = 0)
         WHERE id = ?1",
        params![user, role.0],
    )?;
    Ok(())
}

/// Makes `user` the only owner; the previous one gets the highest role. Nobody outranks an
/// owner, so a server mute would stay forever and is lifted.
fn make_owner(db: &Connection, user: u32) -> Result<Vec<StateEvent>, StoreError> {
    let mut events = Vec::new();
    let previous: Option<u32> = db
        .query_row("SELECT id FROM users WHERE is_owner = 1", [], |r| r.get(0))
        .optional()?;
    if previous == Some(user) {
        return Ok(events);
    }
    if let Some(previous) = previous {
        let role = roles(db)?.list[0].id;
        store_role(db, previous, role)?;
        events.push(StateEvent::UserRole {
            user: previous,
            role,
        });
    }
    db.execute(
        "UPDATE users SET is_owner = 1, role_id = NULL WHERE id = ?1",
        [user],
    )?;
    events.push(StateEvent::UserRole {
        user,
        role: RoleId::OWNER,
    });
    let unmuted = db.execute(
        "UPDATE users SET server_muted = 0 WHERE id = ?1 AND server_muted = 1",
        [user],
    )?;
    if unmuted > 0 {
        events.push(StateEvent::UserServerMuted { user, muted: false });
    }
    Ok(events)
}

fn checked_reason(reason: &str) -> Result<String, StoreError> {
    validate_reason(reason).ok_or(StoreError::Refused(ErrorCode::InvalidText))
}

fn get_role(r: &rusqlite::Row, column: usize) -> rusqlite::Result<RoleId> {
    r.get(column).map(RoleId)
}

fn parsed<T>(column: usize, name: &str, f: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    f(name).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            Type::Text,
            format!("unknown name {name:?}").into(),
        )
    })
}

fn migrate(db: &mut Connection) -> Result<(), StoreError> {
    let latest = MIGRATIONS.len() as u32;
    let current: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > latest {
        return Err(StoreError::TooNew(current, latest));
    }
    for (version, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = db.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version as u32 + 1)?;
        tx.commit()?;
        tracing::info!(version = version + 1, "database migrated");
    }
    Ok(())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_same_id_other_key_new_id() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.login(&[1; 32], "Айдин").unwrap().id;
        let b = s.login(&[2; 32], "Ерлан").unwrap().id;
        assert_ne!(a, b);
        assert_ne!(a, 0);
        assert_eq!(s.login(&[1; 32], "Айдин2").unwrap().id, a);
        assert_eq!(s.user_count().unwrap(), 2);
    }

    fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>) -> ErrorCode {
        match r {
            Err(StoreError::Refused(code)) => code,
            r => panic!("expected a refusal, got {r:?}"),
        }
    }

    /// A store with users 1 owner, 2 and 3 admins, 4 moderator, 5 and 6 members.
    fn named(name: &str) -> ChannelSettings {
        ChannelSettings::named(name)
    }

    fn channel(id: u32, name: &str) -> Channel {
        Channel {
            id,
            settings: named(name),
            locked: false,
        }
    }

    fn staffed() -> Store {
        let mut s = Store::open_in_memory().unwrap();
        for i in 1..=6 {
            assert_eq!(s.login(&[i; 32], &format!("u{i}")).unwrap().id, i.into());
        }
        let token = s.new_owner_token(Duration::from_secs(60)).unwrap();
        s.claim_owner(1, &token).unwrap();
        for (user, role) in [
            (2, RoleId::ADMIN),
            (3, RoleId::ADMIN),
            (4, RoleId::MODERATOR),
        ] {
            assert_eq!(
                s.set_role(1, user, role).unwrap(),
                [StateEvent::UserRole { user, role }]
            );
        }
        s
    }

    fn roles(s: &Store) -> Vec<(u32, RoleId)> {
        let staff = s.staff().unwrap();
        staff.into_iter().map(|(id, role, _)| (id, role)).collect()
    }

    fn actions(s: &Store) -> Vec<AuditAction> {
        let log = s.audit(0).unwrap();
        log.iter().rev().map(|e| e.action).collect()
    }

    #[test]
    fn owner_tokens_work_once_and_expire() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.login(&[1; 32], "a").unwrap();
        let b = s.login(&[2; 32], "b").unwrap();
        assert_eq!(a.role, RoleId::MEMBER);
        assert_eq!(
            refused(s.claim_owner(a.id, "guess")),
            ErrorCode::InvalidToken
        );

        let old = s.new_owner_token(Duration::from_secs(60)).unwrap();
        let token = s.new_owner_token(Duration::from_secs(60)).unwrap();
        assert_eq!(refused(s.claim_owner(a.id, &old)), ErrorCode::InvalidToken);
        s.claim_owner(a.id, &format!(" {token}\n")).unwrap();
        assert_eq!(
            refused(s.claim_owner(b.id, &token)),
            ErrorCode::InvalidToken
        );
        assert_eq!(s.login(&[1; 32], "a").unwrap().role, RoleId::OWNER);
        assert_eq!(s.login(&[2; 32], "b").unwrap().role, RoleId::MEMBER);

        let expired = s.new_owner_token(Duration::ZERO).unwrap();
        assert_eq!(
            refused(s.claim_owner(b.id, &expired)),
            ErrorCode::InvalidToken
        );
        // A lost owner key: the next token moves ownership.
        let token = s.new_owner_token(Duration::from_secs(60)).unwrap();
        s.claim_owner(b.id, &token).unwrap();
        assert_eq!(roles(&s), [(b.id, RoleId::OWNER), (a.id, RoleId::ADMIN)]);
    }

    #[test]
    fn a_chosen_owner_token_makes_only_the_first_owner() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.login(&[1; 32], "a").unwrap();
        let b = s.login(&[2; 32], "b").unwrap();
        // Every start offers it again.
        assert!(s.offer_owner_token("chosen").unwrap());
        assert!(s.offer_owner_token("chosen").unwrap());
        s.claim_owner(a.id, "chosen").unwrap();
        assert!(!s.offer_owner_token("chosen").unwrap());
        assert_eq!(
            refused(s.claim_owner(b.id, "chosen")),
            ErrorCode::InvalidToken
        );
        assert_eq!(roles(&s), [(a.id, RoleId::OWNER)]);
    }

    #[test]
    fn roles_cannot_be_raised_or_taken_without_the_rank() {
        let mut s = staffed();
        let before = roles(&s);
        for (actor, user, role) in [
            (5, 5, RoleId::OWNER),
            (5, 6, RoleId::MODERATOR),
            (4, 4, RoleId::ADMIN),
            (4, 5, RoleId::MODERATOR),
            (2, 2, RoleId::OWNER),
            (2, 2, RoleId::MEMBER),
            (2, 5, RoleId::ADMIN),
            (2, 5, RoleId::OWNER),
            (2, 3, RoleId::MEMBER),
            (2, 1, RoleId::MEMBER),
            (1, 1, RoleId::MEMBER),
            (99, 5, RoleId::MODERATOR),
        ] {
            assert_eq!(
                refused(s.set_role(actor, user, role)),
                ErrorCode::Forbidden,
                "{actor} gives {user} {role:?}"
            );
        }
        assert_eq!(roles(&s), before);
        assert_eq!(
            refused(s.set_role(1, 99, RoleId::ADMIN)),
            ErrorCode::UnknownUser
        );

        s.set_role(2, 5, RoleId::MODERATOR).unwrap();
        assert_eq!(s.set_role(2, 5, RoleId::MODERATOR).unwrap(), []);
        s.set_role(2, 5, RoleId::MEMBER).unwrap();
        // Handing over ownership.
        s.set_role(1, 2, RoleId::OWNER).unwrap();
        assert_eq!(
            roles(&s),
            [
                (2, RoleId::OWNER),
                (1, RoleId::ADMIN),
                (3, RoleId::ADMIN),
                (4, RoleId::MODERATOR)
            ]
        );
        // The command line outranks everyone but gives no ownership.
        assert_eq!(
            refused(s.set_role_from_console(5, "owner")),
            ErrorCode::UnknownRole
        );
        assert!(s.set_role_from_console(2, "member").unwrap());
        assert!(!s.set_role_from_console(2, "member").unwrap());
        let last = &s.audit(0).unwrap()[0];
        assert_eq!((last.actor, last.actor_name.as_str()), (0, ""));
    }

    #[test]
    fn a_new_server_has_the_first_roles() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.roles().unwrap(), Roles::default());
    }

    #[test]
    fn roles_are_made_changed_and_deleted_from_above() {
        let mut s = staffed();
        let role = |name: &str, all: &[Permission]| RoleSettings {
            name: name.into(),
            color: 3,
            permissions: all.iter().copied().collect(),
        };
        let vip = role(" VIP ", &[Permission::Speak]);
        assert_eq!(refused(s.create_role(4, &vip)), ErrorCode::Forbidden);
        let all = s.create_role(2, &vip).unwrap();
        let id = all.list[3].id;
        assert_eq!(all.list[3].settings.name, "VIP");
        let twice = refused(s.create_role(2, &role("vip", &[])));
        assert_eq!(twice, ErrorCode::NameTaken);
        assert_eq!(
            refused(s.create_role(2, &role("", &[]))),
            ErrorCode::InvalidName
        );

        // Up to below one's own, not further; the owner may do more.
        assert_eq!(refused(s.move_role(2, id, 0)), ErrorCode::Forbidden);
        let all = s.move_role(2, id, 1).unwrap().unwrap();
        assert_eq!(all.rank(id), 2);
        assert!(s.move_role(1, id, 0).unwrap().is_some());
        assert_eq!(refused(s.move_role(2, id, 3)), ErrorCode::Forbidden);
        s.move_role(1, id, 2).unwrap();

        // An administrator without a permission can neither give nor take it.
        let some = role(
            "Administrator",
            &[Permission::RoleAssign, Permission::Speak],
        );
        let edit = |id, settings| Role { id, settings };
        s.edit_role(1, &edit(RoleId::ADMIN, some)).unwrap().unwrap();
        let chat = role("VIP", &[Permission::Speak, Permission::Chat]);
        assert_eq!(
            refused(s.edit_role(2, &edit(id, chat.clone()))),
            ErrorCode::Forbidden
        );
        assert_eq!(
            refused(s.create_role(2, &role("x", &[Permission::Chat]))),
            ErrorCode::Forbidden
        );
        assert!(
            s.edit_role(2, &edit(id, role("Guest", &[])))
                .unwrap()
                .is_some()
        );
        assert_eq!(s.edit_role(2, &edit(id, role("Guest", &[]))).unwrap(), None);
        s.edit_role(1, &edit(id, chat)).unwrap();

        // The default role is what everyone without another one has.
        let events = s.set_default_role(1, id, &[1, 4, 5]).unwrap();
        assert_eq!(events[0], StateEvent::UserRole { user: 5, role: id });
        assert!(matches!(&events[1..], [StateEvent::RolesChanged(r)] if r.default == id));
        assert_eq!(s.login(&[6; 32], "u6").unwrap().role, id);
        assert_eq!(refused(s.delete_role(1, id, &[])), ErrorCode::DefaultRole);

        // Its users fall back to the default, and channels forget it without opening.
        let c = s.channels_or_init(&["a".into(), "b".into()]).unwrap()[1].id;
        let only = ChannelSettings {
            access: Some(vec![RoleId(99), RoleId::MODERATOR]),
            ..named("b")
        };
        let c = s.edit_channel(1, c, &only, None).unwrap().unwrap();
        assert_eq!(c.settings.access, Some(vec![RoleId::MODERATOR]));
        let events = s.delete_role(1, RoleId::MODERATOR, &[4, 5]).unwrap();
        assert_eq!(events[0], StateEvent::UserRole { user: 4, role: id });
        let StateEvent::ChannelChanged(c) = &events[1] else {
            panic!("expected ChannelChanged, got {events:?}");
        };
        assert_eq!(c.settings.access, Some(vec![]));
        assert_eq!(
            refused(s.set_role(1, 5, RoleId::MODERATOR)),
            ErrorCode::UnknownRole
        );
        let open = s.channels_or_init(&[]).unwrap()[0].id;
        let last = refused(s.delete_channel(1, open));
        assert_eq!(last, ErrorCode::LastOpenChannel);
    }

    #[test]
    fn moderators_mute_and_kick_only_members_and_do_not_ban() {
        let mut s = staffed();
        for user in [1, 2, 4] {
            assert_eq!(
                refused(s.set_server_mute(4, user, true)),
                ErrorCode::Forbidden
            );
            assert_eq!(refused(s.kick(4, user, "")), ErrorCode::Forbidden);
        }
        assert_eq!(refused(s.kick(5, 6, "")), ErrorCode::Forbidden);
        assert_eq!(refused(s.ban(4, 5, 0, "")), ErrorCode::Forbidden);
        assert_eq!(refused(s.unban(4, 5)), ErrorCode::Forbidden);
        assert_eq!(refused(s.bans_for(4, 0)), ErrorCode::Forbidden);
        assert_eq!(refused(s.audit_for(4, 0)), ErrorCode::Forbidden);
        assert_eq!(refused(s.kick(4, 5, "a\nb")), ErrorCode::InvalidText);
        let before = actions(&s).len();

        assert!(s.set_server_mute(4, 5, true).unwrap());
        assert!(!s.set_server_mute(4, 5, true).unwrap());
        assert!(s.login(&[5; 32], "u5").unwrap().server_muted);
        assert_eq!(s.kick(4, 5, " шум ").unwrap(), "шум");
        assert!(s.set_server_mute(2, 5, false).unwrap());
        assert_eq!(
            actions(&s)[before..],
            [
                AuditAction::Muted,
                AuditAction::Kicked,
                AuditAction::Unmuted
            ]
        );
    }

    #[test]
    fn a_new_owner_is_not_left_muted() {
        let mut s = staffed();
        s.set_server_mute(1, 2, true).unwrap();
        let events = s.set_role(1, 2, RoleId::OWNER).unwrap();
        assert!(events.contains(&StateEvent::UserServerMuted {
            user: 2,
            muted: false
        }));
        assert!(!s.login(&[2; 32], "u2").unwrap().server_muted);
    }

    #[test]
    fn bans_hold_until_they_expire_or_are_lifted() {
        let mut s = staffed();
        s.ban(2, 5, 0, "спам").unwrap();
        assert!(matches!(
            s.login(&[5; 32], "другой ник"),
            Err(StoreError::Banned { until: 0 })
        ));
        // A new ban replaces the old one.
        s.ban(2, 5, 60, "").unwrap();
        let until = match s.login(&[5; 32], "u5") {
            Err(StoreError::Banned { until }) => until,
            r => panic!("expected a ban, got {r:?}"),
        };
        assert!((3590..=3600).contains(&(until - unix_now().unsigned_abs())));
        let bans = s.bans_for(2, 0).unwrap();
        assert_eq!(bans.len(), 1);
        assert_eq!((bans[0].user, bans[0].until), (5, until));
        assert_eq!((&*bans[0].nickname, &*bans[0].by), ("u5", "u2"));

        s.db.execute("UPDATE bans SET expires_at = ?1", [unix_now()])
            .unwrap();
        s.login(&[5; 32], "u5").unwrap();
        assert_eq!(s.bans(0).unwrap(), []);

        s.ban(1, 3, 0, "").unwrap();
        // An equal administrator cannot lift the owner's ban.
        assert_eq!(refused(s.unban(2, 3)), ErrorCode::Forbidden);
        s.unban(1, 3).unwrap();
        assert_eq!(s.login(&[3; 32], "u3").unwrap().role, RoleId::ADMIN);
        let n = actions(&s).len();
        s.unban(1, 3).unwrap();
        assert_eq!(actions(&s).len(), n);
        s.ban(1, 3, 0, "").unwrap();
        assert!(s.unban_from_console(3).unwrap());
        assert!(!s.unban_from_console(3).unwrap());
    }

    #[test]
    fn the_audit_log_is_paged_and_keeps_old_names() {
        let mut s = staffed();
        let c = s
            .create_channel(2, &named("Рейд"), &Password::default())
            .unwrap();
        s.edit_channel(2, c.id, &named("Босс"), None).unwrap();
        s.login(&[2; 32], "новый ник").unwrap();
        let e = s.audit_for(2, 0).unwrap().swap_remove(0);
        assert_eq!(e.action, AuditAction::ChannelRenamed);
        assert_eq!((&*e.actor_name, &*e.target_name), ("u2", "Рейд"));
        assert_eq!(e.detail, "Босс");
        assert!(s.local_time(e.time).unwrap().starts_with("20"));

        for _ in 0..PAGE_SIZE {
            s.kick(4, 5, "").unwrap();
        }
        let first = s.audit(0).unwrap();
        assert_eq!(first.len(), PAGE_SIZE);
        let second = s.audit(first[PAGE_SIZE - 1].id).unwrap();
        assert_eq!(second[0], e);
    }

    #[test]
    fn channels_are_seeded_once_and_follow_the_rules() {
        let mut s = Store::open_in_memory().unwrap();
        let first = s
            .channels_or_init(&["Лобби".into(), "Рейд".into()])
            .unwrap();
        assert_eq!(s.channels_or_init(&["Другой".into()]).unwrap(), first);
        let (lobby, raid) = (first[0].id, first[1].id);

        let a = s.login(&[1; 32], "a").unwrap().id;
        assert_eq!(
            refused(s.create_channel(a, &named("x"), &Password::default())),
            ErrorCode::Forbidden
        );
        assert_eq!(
            refused(s.edit_channel(a, raid, &named("x"), None)),
            ErrorCode::Forbidden
        );
        assert_eq!(refused(s.delete_channel(a, raid)), ErrorCode::Forbidden);
        let token = s.new_owner_token(Duration::from_secs(60)).unwrap();
        s.claim_owner(a, &token).unwrap();

        assert_eq!(
            refused(s.create_channel(a, &named(" рЕЙД "), &Password::default())),
            ErrorCode::NameTaken
        );
        assert_eq!(
            refused(s.create_channel(a, &named("  "), &Password::default())),
            ErrorCode::InvalidName
        );
        assert_eq!(
            refused(s.edit_channel(a, raid, &named("лобби"), None)),
            ErrorCode::NameTaken
        );
        let edited = s.edit_channel(a, raid, &named(" РЕЙД "), None).unwrap();
        assert_eq!(edited, Some(channel(raid, "РЕЙД")));
        let again = s.edit_channel(a, raid, &named("РЕЙД"), None).unwrap();
        assert_eq!(again, None);
        assert_eq!(
            refused(s.edit_channel(a, 99, &named("x"), None)),
            ErrorCode::UnknownChannel
        );
        s.delete_channel(a, raid).unwrap();
        assert_eq!(
            refused(s.delete_channel(a, raid)),
            ErrorCode::UnknownChannel
        );
        assert_eq!(refused(s.delete_channel(a, lobby)), ErrorCode::LastChannel);
        let new = s
            .create_channel(a, &named("AFK"), &Password::default())
            .unwrap();
        assert!(new.id > raid, "ids are not reused");

        for i in 2..MAX_CHANNELS {
            s.create_channel(a, &named(&format!("c{i}")), &Password::default())
                .unwrap();
        }
        assert_eq!(
            refused(s.create_channel(a, &named("ещё"), &Password::default())),
            ErrorCode::TooManyChannels
        );
    }

    #[test]
    fn channels_keep_their_settings_and_order() {
        let mut s = staffed();
        let ids: Vec<u32> = s
            .channels_or_init(&["a".into(), "b".into(), "c".into()])
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
        let afk = Channel {
            id: ids[2],
            settings: ChannelSettings {
                name: "AFK".into(),
                icon: ChannelIcon::Moon,
                limit: 7,
                afk: true,
                idle_minutes: 15,
                access: Some(vec![RoleId::MODERATOR]),
            },
            locked: false,
        };
        assert_eq!(
            s.edit_channel(2, ids[2], &afk.settings, None)
                .unwrap()
                .as_ref(),
            Some(&afk)
        );
        // The name and the rest are separate entries.
        assert!(actions(&s).ends_with(&[AuditAction::ChannelRenamed, AuditAction::ChannelEdited]));

        assert_eq!(s.move_channel(2, ids[2], 0).unwrap(), Some(0));
        assert_eq!(s.move_channel(2, ids[2], 0).unwrap(), None);
        assert_eq!(s.move_channel(2, ids[0], 99).unwrap(), Some(2));
        assert_eq!(refused(s.move_channel(2, 99, 0)), ErrorCode::UnknownChannel);
        assert_eq!(refused(s.move_channel(4, ids[0], 0)), ErrorCode::Forbidden);
        let stored = s.channels_or_init(&[]).unwrap();
        assert_eq!(stored[0], afk);
        let order: Vec<u32> = stored.iter().map(|c| c.id).collect();
        assert_eq!(order, [ids[2], ids[1], ids[0]]);
    }

    #[test]
    fn one_channel_stays_without_a_password() {
        let mut s = staffed();
        let ids: Vec<u32> = s
            .channels_or_init(&["a".into(), "b".into()])
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
        let secret = Password("пароль".into());
        let none = Password::default();
        let set = |s: &mut Store, id, name, p| s.edit_channel(2, id, &named(name), p);
        assert_eq!(set(&mut s, ids[1], "b", Some(&none)).unwrap(), None);
        let locked = set(&mut s, ids[1], "b", Some(&secret)).unwrap().unwrap();
        assert!(locked.locked);
        assert_eq!(actions(&s).last(), Some(&AuditAction::ChannelEdited));
        let stored = s.channel_password(ids[1]).unwrap().unwrap();
        assert!(crate::password::verify("пароль", &stored));

        // Other settings change without touching it.
        let c = set(&mut s, ids[1], "c", None).unwrap().unwrap();
        assert!(c.locked && s.channels_or_init(&[]).unwrap()[1].locked);
        assert_eq!(s.channel_password(ids[1]).unwrap(), Some(stored));

        let last = ErrorCode::LastOpenChannel;
        assert_eq!(refused(set(&mut s, ids[0], "a", Some(&secret))), last);
        assert_eq!(refused(s.delete_channel(2, ids[0])), last);
        let long = Password("x".repeat(65));
        assert_eq!(
            refused(set(&mut s, ids[1], "c", Some(&long))),
            ErrorCode::InvalidText
        );

        let open = set(&mut s, ids[1], "c", Some(&none)).unwrap().unwrap();
        assert!(!open.locked);
        assert_eq!(s.channel_password(ids[1]).unwrap(), None);
        let d = s.create_channel(2, &named("d"), &secret).unwrap();
        assert!(d.locked);
    }

    #[test]
    fn channels_and_roles_of_a_version_3_database_stay() {
        let mut db = Connection::open_in_memory().unwrap();
        for m in &MIGRATIONS[..3] {
            db.execute_batch(m).unwrap();
        }
        db.pragma_update(None, "user_version", 3).unwrap();
        db.execute("INSERT INTO channels VALUES (4, 'Рейд', 1, 0)", [])
            .unwrap();
        for (id, role) in (1u8..).zip(["owner", "admin", "moderator", "member"]) {
            db.execute(
                "INSERT INTO users (id, public_key, display_name, created_at, last_seen_at, role)
                 VALUES (?1, ?2, 'x', 0, 0, ?3)",
                params![id, [id - 1; 32].as_slice(), role],
            )
            .unwrap();
        }
        migrate(&mut db).unwrap();
        let mut s = Store { db };
        let stored = s.channels_or_init(&["x".into()]).unwrap();
        assert_eq!(stored, [channel(4, "Рейд")]);
        let staff = [
            (1, RoleId::OWNER),
            (2, RoleId::ADMIN),
            (3, RoleId::MODERATOR),
        ];
        assert_eq!(roles(&s), staff);
        assert_eq!(s.login(&[3; 32], "x").unwrap().role, RoleId::MEMBER);
    }

    #[test]
    fn a_version_1_database_is_upgraded_with_its_users() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute(
            "INSERT INTO users VALUES (5, ?1, 'old', 0, 0)",
            [[9u8; 32].as_slice()],
        )
        .unwrap();
        migrate(&mut db).unwrap();
        let mut s = Store { db };
        let login = s.login(&[9; 32], "old").unwrap();
        assert_eq!((login.id, login.role), (5, RoleId::MEMBER));
    }

    #[test]
    fn administrators_of_a_version_2_database_keep_their_rights() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.execute_batch(MIGRATIONS[1]).unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
        for (id, admin) in [(1u8, true), (2, true), (3, false)] {
            db.execute(
                "INSERT INTO users VALUES (?1, ?2, 'x', 0, 0, ?3)",
                params![id, [id; 32].as_slice(), admin],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO admin_tokens VALUES (?1, ?2)",
            params![auth::token_hash("t").as_slice(), i64::MAX],
        )
        .unwrap();
        migrate(&mut db).unwrap();
        let mut s = Store { db };
        assert_eq!(roles(&s), [(1, RoleId::ADMIN), (2, RoleId::ADMIN)]);
        assert_eq!(refused(s.claim_owner(3, "t")), ErrorCode::InvalidToken);
    }

    #[test]
    fn the_server_name_is_kept() {
        let mut s = Store::open_in_memory().unwrap();
        assert_eq!(s.server_name(None).unwrap(), None);
        s.server_name(Some("Наш")).unwrap();
        s.server_name(Some("Новый")).unwrap();
        assert_eq!(s.server_name(None).unwrap().as_deref(), Some("Новый"));
    }

    #[test]
    fn ids_survive_reopening_and_schema_is_versioned() {
        let dir = std::env::temp_dir().join(format!("teamsay-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let _ = std::fs::remove_file(&path);
        let id = Store::open(&path).unwrap().login(&[7; 32], "x").unwrap();
        let mut again = Store::open(&path).unwrap();
        assert_eq!(again.login(&[7; 32], "x").unwrap(), id);
        let v: u32 = again
            .db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // A database from a newer server is refused, not modified.
        again.db.pragma_update(None, "user_version", 99).unwrap();
        drop(again);
        assert!(matches!(Store::open(&path), Err(StoreError::TooNew(99, _))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
