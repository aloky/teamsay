//! A backup is one file (ADR-0022): the database, with the server's certificate and key in
//! a table of their own. With the key the restored server is the same one for the clients.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};
use rusqlite::{Connection, ErrorCode, OpenFlags, params};
use teamsay_transport::identity::{CERT_FILE, KEY_FILE};

use crate::store::Store;

pub const DATABASE: &str = "teamsay.db";
const IDENTITY: [&str; 2] = [CERT_FILE, KEY_FILE];
/// Left by a database that was not closed; without their database they mean nothing.
const JOURNALS: [&str; 2] = ["teamsay.db-wal", "teamsay.db-shm"];

/// Reads the server in `dir`, which may be running.
pub fn make(dir: &Path) -> anyhow::Result<Vec<u8>> {
    let files = IDENTITY.map(|name| (name, fs::read(dir.join(name))));
    let temporary = Temporary::new(dir, "backup")?;
    let source = Connection::open_with_flags(
        dir.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("no database in {}", dir.display()))?;
    source.busy_timeout(std::time::Duration::from_secs(10))?;
    source.execute("VACUUM INTO ?1", [text(&temporary.0)?])?;
    let copy = Connection::open(&temporary.0)?;
    copy.execute_batch("CREATE TABLE backup_files (name TEXT PRIMARY KEY, data BLOB NOT NULL)")?;
    for (name, data) in files {
        let data = data.with_context(|| format!("cannot read {name}"))?;
        copy.execute(
            "INSERT INTO backup_files VALUES (?1, ?2)",
            params![name, data],
        )?;
    }
    copy.close().map_err(|(_, e)| e)?;
    Ok(fs::read(&temporary.0)?)
}

/// Puts the server of `backup` into `dir`. One that is there already must be stopped; with
/// `replace` its files are moved to a directory beside them, which is returned.
pub fn restore(dir: &Path, backup: &[u8], replace: bool) -> anyhow::Result<Option<PathBuf>> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let temporary = Temporary::new(dir, "restore")?;
    fs::write(&temporary.0, backup)?;
    // Everything is checked before anything of the old server is touched.
    let files = unpack(&temporary.0).context("this is not a backup of a TeamSay server")?;
    drop(Store::open(&temporary.0).context("cannot use the database of the backup")?);

    let there: Vec<&str> = [DATABASE]
        .into_iter()
        .chain(IDENTITY)
        .chain(JOURNALS)
        .filter(|name| dir.join(name).exists())
        .collect();
    let mut old = None;
    if !there.is_empty() {
        ensure!(
            replace,
            "there is a server in {} already; add --replace to put the backup in its place",
            dir.display()
        );
        if there.contains(&DATABASE) {
            ensure_stopped(&dir.join(DATABASE))?;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let aside = dir.join(format!("before-restore-{}", now.as_secs()));
        fs::create_dir(&aside)?;
        for name in there {
            match fs::rename(dir.join(name), aside.join(name)) {
                // The journals go away when the database is closed.
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        old = Some(aside);
    }
    for (name, data) in &files {
        create_private(&dir.join(name))?.write_all(data)?;
    }
    fs::rename(&temporary.0, dir.join(DATABASE))?;
    Ok(old)
}

/// Takes the certificate and the key out of the database at `path`.
fn unpack(path: &Path) -> anyhow::Result<Vec<(&'static str, Vec<u8>)>> {
    let db = Connection::open(path)?;
    let mut files = Vec::new();
    for name in IDENTITY {
        let data = db.query_row(
            "SELECT data FROM backup_files WHERE name = ?1",
            [name],
            |r| r.get(0),
        )?;
        files.push((name, data));
    }
    db.execute_batch("DROP TABLE backup_files; VACUUM;")?;
    db.close().map_err(|(_, e)| e)?;
    Ok(files)
}

/// Leaving the WAL mode needs the database for oneself, so it fails beside a running server.
/// A ruined database is no obstacle: it is what backups are for.
fn ensure_stopped(database: &Path) -> anyhow::Result<()> {
    let db = Connection::open(database)?;
    let mode: Result<String, _> = db.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0));
    let stopped = match mode {
        Ok(mode) => mode == "delete",
        Err(e) => matches!(
            e.sqlite_error_code(),
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
        ),
    };
    ensure!(stopped, "the server is running: stop it first");
    Ok(())
}

fn text(path: &Path) -> anyhow::Result<&str> {
    path.to_str().context("the path is not valid Unicode")
}

/// Creates an empty file that only its owner may read: it will hold the server's key.
fn create_private(path: &Path) -> anyhow::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .with_context(|| format!("cannot create {}", path.display()))
}

/// Writes a new file for the owner's eyes only.
pub fn write_private(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    let mut file = create_private(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

struct Temporary(PathBuf);

impl Temporary {
    fn new(dir: &Path, what: &str) -> anyhow::Result<Self> {
        let path = dir.join(format!(".{what}-{}", std::process::id()));
        create_private(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        for end in ["-wal", "-shm", "-journal"] {
            let mut name = self.0.clone().into_os_string();
            name.push(end);
            let _ = fs::remove_file(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use teamsay_transport::ServerIdentity;

    use super::*;

    fn identity(dir: &Path) -> String {
        let id = ServerIdentity::load_or_generate(dir, vec!["localhost".into()]).unwrap();
        id.fingerprint().to_string()
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_server_moves_to_another_place_with_its_data_and_its_key() {
        let root = std::env::temp_dir().join(format!("teamsay-backup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        let print = identity(&a);
        let mut running = Store::open(&a.join(DATABASE)).unwrap();
        running.server_name(Some("Ours")).unwrap();

        // The server goes on running meanwhile.
        let backup = make(&a).unwrap();
        running.server_name(Some("Later")).unwrap();
        assert!(!names(&a).iter().any(|n| n.starts_with('.')));

        assert_eq!(restore(&b, &backup, false).unwrap(), None);
        assert_eq!(names(&b), ["server-cert.der", "server-key.der", DATABASE]);
        assert_eq!(identity(&b), print);
        let name = |dir: &Path| {
            let mut store = Store::open(&dir.join(DATABASE)).unwrap();
            store.server_name(None).unwrap()
        };
        assert_eq!(name(&b).as_deref(), Some("Ours"));

        // Nothing is overwritten by accident or under a running server.
        let refused = |r: anyhow::Result<_>| r.unwrap_err().to_string();
        assert!(refused(restore(&a, &backup, false)).contains("--replace"));
        assert!(refused(restore(&a, &backup, true)).contains("stop it first"));
        assert!(refused(restore(&a, b"something else", true)).contains("not a backup"));
        assert_eq!(running.server_name(None).unwrap().as_deref(), Some("Later"));
        drop(running);

        let old = restore(&a, &backup, true).unwrap().expect("the old files");
        assert_eq!(name(&a).as_deref(), Some("Ours"));
        assert_eq!(name(&old).as_deref(), Some("Later"));
        assert_eq!(identity(&old), print);

        fs::write(b.join(DATABASE), "ruined, and not a database any more").unwrap();
        restore(&b, &backup, true).unwrap();
        assert_eq!(name(&b).as_deref(), Some("Ours"));
        fs::remove_dir_all(&root).unwrap();
    }
}
