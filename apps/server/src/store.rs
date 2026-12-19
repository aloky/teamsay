//! Server database (PRD §12): SQLite file in the data directory.
//!
//! Migrations run in one transaction each and are numbered by `PRAGMA user_version`;
//! foreign keys are on. Only `users` exists so far (ADR-0009); roles, channels,
//! bans and the audit log follow with their features.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use teamsay_protocol::control::PublicKey;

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
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("database schema version {0} is newer than this server ({1}); upgrade the server")]
    TooNew(u32, u32),
    #[error("user ids exhausted")]
    IdsExhausted,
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
    /// Returns its persistent id, which is also its voice `sender_id`.
    pub fn login(&mut self, public_key: &PublicKey, nickname: &str) -> Result<u32, StoreError> {
        let now = unix_now();
        let tx = self.db.transaction()?;
        let id: Option<i64> = tx
            .query_row(
                "UPDATE users SET display_name = ?2, last_seen_at = ?3
                 WHERE public_key = ?1 RETURNING id",
                params![public_key.as_slice(), nickname, now],
                |r| r.get(0),
            )
            .optional()?;
        let id = match id {
            Some(id) => id,
            None => tx.query_row(
                "INSERT INTO users (public_key, display_name, created_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?3) RETURNING id",
                params![public_key.as_slice(), nickname, now],
                |r| r.get(0),
            )?,
        };
        // 0 means "no sender" in voice datagrams; SQLite starts at 1.
        let id = u32::try_from(id)
            .ok()
            .filter(|&id| id != 0)
            .ok_or(StoreError::IdsExhausted)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn user_count(&self) -> Result<u64, StoreError> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
        Ok(n.unsigned_abs())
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
        let a = s.login(&[1; 32], "Айдин").unwrap();
        let b = s.login(&[2; 32], "Ерлан").unwrap();
        assert_ne!(a, b);
        assert_ne!(a, 0);
        assert_eq!(s.login(&[1; 32], "Айдин2").unwrap(), a);
        assert_eq!(s.user_count().unwrap(), 2);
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
