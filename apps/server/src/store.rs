//! Server database (PRD §12): SQLite file in the data directory.
//!
//! Migrations run in one transaction each and are numbered by `PRAGMA user_version`;
//! foreign keys are on. Users (ADR-0009), channels, settings and administrators
//! (ADR-0013); roles, bans and the audit log follow with their features.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use teamsay_protocol::control::{
    Channel, ErrorCode, MAX_CHANNEL_NAME_CHARS, MAX_CHANNELS, PublicKey, validate_name,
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
}

/// A known or new user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Login {
    /// Persistent; also the user's voice `sender_id`.
    pub id: u32,
    pub admin: bool,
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

    /// Finds or creates the user behind `public_key` and records the visit.
    pub fn login(&mut self, public_key: &PublicKey, nickname: &str) -> Result<Login, StoreError> {
        let now = unix_now();
        let tx = self.db.transaction()?;
        let found: Option<(i64, bool)> = tx
            .query_row(
                "UPDATE users SET display_name = ?2, last_seen_at = ?3
                 WHERE public_key = ?1 RETURNING id, is_admin",
                params![public_key.as_slice(), nickname, now],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (id, admin) = match found {
            Some(v) => v,
            None => tx.query_row(
                "INSERT INTO users (public_key, display_name, created_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?3) RETURNING id, is_admin",
                params![public_key.as_slice(), nickname, now],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
        };
        // 0 means "no sender" in voice datagrams; SQLite starts at 1.
        let id = u32::try_from(id)
            .ok()
            .filter(|&id| id != 0)
            .ok_or(StoreError::IdsExhausted)?;
        tx.commit()?;
        Ok(Login { id, admin })
    }

    /// The stored channels in display order. A database without any gets `initial`.
    pub fn channels_or_init(&mut self, initial: &[String]) -> Result<Vec<Channel>, StoreError> {
        let tx = self.db.transaction()?;
        let mut channels = channels(&tx)?;
        if channels.is_empty() {
            for name in initial {
                channels.push(insert_channel(&tx, &channels, name)?);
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

    /// Creates a channel at the end of the list for the administrator `actor`.
    pub fn create_channel(&mut self, actor: u32, name: &str) -> Result<Channel, StoreError> {
        let tx = self.db.transaction()?;
        require_admin(&tx, actor)?;
        let channel = insert_channel(&tx, &channels(&tx)?, name)?;
        tx.commit()?;
        Ok(channel)
    }

    /// Returns the channel with its new name.
    pub fn rename_channel(
        &mut self,
        actor: u32,
        id: u32,
        name: &str,
    ) -> Result<Channel, StoreError> {
        let tx = self.db.transaction()?;
        require_admin(&tx, actor)?;
        let mut others = channels(&tx)?;
        let n = others.len();
        others.retain(|c| c.id != id);
        if others.len() == n {
            return Err(StoreError::Refused(ErrorCode::UnknownChannel));
        }
        let name = free_name(&others, name)?;
        tx.execute(
            "UPDATE channels SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        tx.commit()?;
        Ok(Channel { id, name })
    }

    pub fn delete_channel(&mut self, actor: u32, id: u32) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        require_admin(&tx, actor)?;
        let all = channels(&tx)?;
        if !all.iter().any(|c| c.id == id) {
            return Err(StoreError::Refused(ErrorCode::UnknownChannel));
        }
        if all.len() == 1 {
            return Err(StoreError::Refused(ErrorCode::LastChannel));
        }
        tx.execute("DELETE FROM channels WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Makes a one-time administrator token valid for `ttl`; earlier unused tokens
    /// stop working. Only its hash is stored.
    pub fn new_admin_token(&mut self, ttl: Duration) -> Result<String, StoreError> {
        let token = auth::new_token().map_err(|_| StoreError::NoRandomness)?;
        let expires = unix_now().saturating_add_unsigned(ttl.as_secs());
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM admin_tokens", [])?;
        tx.execute(
            "INSERT INTO admin_tokens (hash, expires_at) VALUES (?1, ?2)",
            params![auth::token_hash(&token).as_slice(), expires],
        )?;
        tx.commit()?;
        Ok(token)
    }

    /// Uses up `token` and makes `user` an administrator.
    pub fn claim_admin(&mut self, user: u32, token: &str) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        let used = tx.execute(
            "DELETE FROM admin_tokens WHERE hash = ?1 AND expires_at > ?2",
            params![auth::token_hash(token).as_slice(), unix_now()],
        )?;
        if used == 0 {
            return Err(StoreError::Refused(ErrorCode::InvalidToken));
        }
        tx.execute("UPDATE users SET is_admin = 1 WHERE id = ?1", [user])?;
        tx.commit()?;
        Ok(())
    }

    /// Ids and last nicknames of all administrators.
    pub fn admins(&self) -> Result<Vec<(u32, String)>, StoreError> {
        let mut q = self
            .db
            .prepare("SELECT id, display_name FROM users WHERE is_admin = 1 ORDER BY id")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Returns whether `user` was an administrator.
    pub fn revoke_admin(&mut self, user: u32) -> Result<bool, StoreError> {
        let n = self.db.execute(
            "UPDATE users SET is_admin = 0 WHERE id = ?1 AND is_admin = 1",
            [user],
        )?;
        Ok(n > 0)
    }

    pub fn user_count(&self) -> Result<u64, StoreError> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
        Ok(n.unsigned_abs())
    }
}

fn channels(db: &Connection) -> Result<Vec<Channel>, StoreError> {
    let mut q = db.prepare("SELECT id, name FROM channels ORDER BY position, id")?;
    let rows = q.query_map([], |r| {
        Ok(Channel {
            id: r.get(0)?,
            name: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The name trimmed, if valid and not used by `others`. SQLite compares only ASCII
/// ignoring case, hence here.
fn free_name(others: &[Channel], name: &str) -> Result<String, StoreError> {
    let name = validate_name(name, MAX_CHANNEL_NAME_CHARS)
        .ok_or(StoreError::Refused(ErrorCode::InvalidName))?;
    let lower = name.to_lowercase();
    if others.iter().any(|c| c.name.to_lowercase() == lower) {
        return Err(StoreError::Refused(ErrorCode::NameTaken));
    }
    Ok(name)
}

fn insert_channel(
    db: &Connection,
    existing: &[Channel],
    name: &str,
) -> Result<Channel, StoreError> {
    if existing.len() >= MAX_CHANNELS {
        return Err(StoreError::Refused(ErrorCode::TooManyChannels));
    }
    let name = free_name(existing, name)?;
    let id = db.query_row(
        "INSERT INTO channels (name, position, created_at)
         VALUES (?1, (SELECT coalesce(max(position), 0) + 1 FROM channels), ?2) RETURNING id",
        params![name, unix_now()],
        |r| r.get(0),
    )?;
    Ok(Channel { id, name })
}

/// The database decides, not the running server: a revoked administrator loses the
/// rights at once.
fn require_admin(db: &Connection, user: u32) -> Result<(), StoreError> {
    let admin: Option<bool> = db
        .query_row("SELECT is_admin FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?;
    match admin {
        Some(true) => Ok(()),
        _ => Err(StoreError::Refused(ErrorCode::Forbidden)),
    }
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

    #[test]
    fn admin_tokens_work_once_and_expire() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.login(&[1; 32], "a").unwrap();
        let b = s.login(&[2; 32], "b").unwrap();
        assert!(!a.admin);
        assert_eq!(
            refused(s.claim_admin(a.id, "guess")),
            ErrorCode::InvalidToken
        );

        let old = s.new_admin_token(Duration::from_secs(60)).unwrap();
        let token = s.new_admin_token(Duration::from_secs(60)).unwrap();
        assert_eq!(refused(s.claim_admin(a.id, &old)), ErrorCode::InvalidToken);
        s.claim_admin(a.id, &format!(" {token}\n")).unwrap();
        assert_eq!(
            refused(s.claim_admin(b.id, &token)),
            ErrorCode::InvalidToken
        );
        assert!(s.login(&[1; 32], "a").unwrap().admin);
        assert!(!s.login(&[2; 32], "b").unwrap().admin);

        let expired = s.new_admin_token(Duration::ZERO).unwrap();
        assert_eq!(
            refused(s.claim_admin(b.id, &expired)),
            ErrorCode::InvalidToken
        );

        assert_eq!(s.admins().unwrap(), [(a.id, "a".to_owned())]);
        assert!(s.revoke_admin(a.id).unwrap());
        assert!(!s.revoke_admin(a.id).unwrap());
        assert_eq!(refused(s.create_channel(a.id, "x")), ErrorCode::Forbidden);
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
        assert_eq!(refused(s.create_channel(a, "x")), ErrorCode::Forbidden);
        assert_eq!(
            refused(s.rename_channel(a, raid, "x")),
            ErrorCode::Forbidden
        );
        assert_eq!(refused(s.delete_channel(a, raid)), ErrorCode::Forbidden);
        let token = s.new_admin_token(Duration::from_secs(60)).unwrap();
        s.claim_admin(a, &token).unwrap();

        assert_eq!(refused(s.create_channel(a, " рЕЙД ")), ErrorCode::NameTaken);
        assert_eq!(refused(s.create_channel(a, "  ")), ErrorCode::InvalidName);
        assert_eq!(
            refused(s.rename_channel(a, raid, "лобби")),
            ErrorCode::NameTaken
        );
        assert_eq!(s.rename_channel(a, raid, " РЕЙД ").unwrap().name, "РЕЙД");
        assert_eq!(
            refused(s.rename_channel(a, 99, "x")),
            ErrorCode::UnknownChannel
        );
        s.delete_channel(a, raid).unwrap();
        assert_eq!(
            refused(s.delete_channel(a, raid)),
            ErrorCode::UnknownChannel
        );
        assert_eq!(refused(s.delete_channel(a, lobby)), ErrorCode::LastChannel);
        let new = s.create_channel(a, "AFK").unwrap();
        assert!(new.id > raid, "ids are not reused");

        for i in 2..MAX_CHANNELS {
            s.create_channel(a, &format!("c{i}")).unwrap();
        }
        assert_eq!(
            refused(s.create_channel(a, "ещё")),
            ErrorCode::TooManyChannels
        );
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
        assert_eq!(
            login,
            Login {
                id: 5,
                admin: false
            }
        );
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
