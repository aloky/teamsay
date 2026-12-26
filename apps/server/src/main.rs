//! TeamSay server CLI (PRD §14): `serve`, `fingerprint`, `owner-token`, `staff`,
//! `set-role`, `bans`, `unban`, `audit`, `set-password`, `backup`, `restore`, `version`.

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use teamsay_protocol::channel::Password;
use teamsay_protocol::control::{MAX_CHANNEL_NAME_CHARS, MAX_SERVER_NAME_CHARS, validate_name};
use teamsay_protocol::moderation::{AuditAction, RoleId};
use teamsay_server::backup;
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_server::upkeep::Upkeep;
use teamsay_transport::ServerIdentity;

/// With more users a full snapshot might not fit one control frame.
const MAX_PEERS: usize = 200;
/// Environment variable for control panels, which make up a secret and show it to their user.
const OWNER_TOKEN: &str = "TEAMSAY_OWNER_TOKEN";
const MIN_OWNER_TOKEN: usize = 24;

#[derive(Parser)]
#[command(name = "teamsay-server", version, about = "TeamSay voice server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the voice server. While it has no owner, the token in the environment variable
    /// TEAMSAY_OWNER_TOKEN makes one, as a token from `owner-token` does.
    Serve {
        /// UDP address to listen on.
        #[arg(long, default_value_t = SocketAddr::from(([0, 0, 0, 0], teamsay_transport::DEFAULT_PORT)))]
        bind: SocketAddr,
        /// Directory for the server certificate and the database (teamsay.db).
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        /// DNS names or IPs written into a newly created certificate.
        #[arg(long = "name", default_value = "localhost")]
        names: Vec<String>,
        /// Maximum simultaneous connections.
        #[arg(long, default_value_t = RelayConfig::default().max_peers)]
        max_peers: usize,
        /// Server name shown to clients; remembered for later starts.
        #[arg(long)]
        server_name: Option<String>,
        /// Channel of a new server, repeat for more; new users join the first. Later
        /// channels are managed by administrators in the client and this is ignored.
        #[arg(long = "channel", default_values_t = ["Lobby".to_string(), "AFK".to_string()])]
        channels: Vec<String>,
    },
    /// Name the server; clients see it after its next start.
    SetName {
        name: String,
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Print the certificate fingerprint clients must confirm, creating the certificate if needed.
    Fingerprint {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        #[arg(long = "name", default_value = "localhost")]
        names: Vec<String>,
    },
    /// Print a one-time token that makes a user the server's owner: in the client, menu
    /// "⋯ → Become owner". A previous owner becomes an administrator. Works while the
    /// server is running, like the commands below.
    #[command(alias = "admin-token")]
    OwnerToken {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        /// Minutes until the token expires.
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=10080))]
        minutes: u32,
    },
    /// List everyone with a role: user id, role and last nickname.
    Staff {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Change a user's role. The rights change at once, what clients show at the user's
    /// next connection.
    SetRole {
        /// User id, see `staff`.
        user: u32,
        /// Name of one of the server's roles, such as "Moderator".
        role: String,
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// List bans in force: user id, nickname, end, who banned, reason.
    Bans {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Lift a ban.
    Unban {
        /// User id, see `bans`.
        user: u32,
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Print the latest administrative actions, newest first.
    Audit {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Ask for a password when someone new connects. Reads it from the standard input;
    /// an empty line removes it.
    SetPassword {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Save the whole server in one file: channels, roles, people and the server's key. The
    /// server may be running. Keep the file secret.
    Backup {
        /// Without it the backup goes to the standard output.
        file: Option<PathBuf>,
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
    },
    /// Bring a server back from a backup, here or on another computer. Stop the server first.
    Restore {
        /// Without it the backup is read from the standard input.
        file: Option<PathBuf>,
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        /// Put it in the place of the server that is there; the old files are kept beside it.
        #[arg(long)]
        replace: bool,
    },
    /// Print the server and protocol version.
    Version,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    match Cli::parse().command {
        Command::Version => {
            println!(
                "teamsay-server {} (protocol {})",
                env!("CARGO_PKG_VERSION"),
                String::from_utf8_lossy(teamsay_protocol::ALPN)
            );
        }
        Command::SetName { name, data_dir } => {
            let name = checked_server_name(&name)?;
            std::fs::create_dir_all(&data_dir)
                .with_context(|| format!("cannot create {}", data_dir.display()))?;
            let db = data_dir.join("teamsay.db");
            Store::open(&db)
                .with_context(|| format!("cannot open database {}", db.display()))?
                .server_name(Some(&name))?;
            println!("The server is called {name:?} from its next start.");
        }
        Command::Fingerprint { data_dir, names } => {
            let id = load_identity(&data_dir, names)?;
            println!("{}", id.fingerprint());
        }
        Command::OwnerToken { data_dir, minutes } => {
            let ttl = Duration::from_secs(u64::from(minutes) * 60);
            println!("{}", existing_store(&data_dir)?.new_owner_token(ttl)?);
            eprintln!("Valid for {minutes} min, for one user. Keep it secret.");
        }
        Command::Staff { data_dir } => {
            let store = existing_store(&data_dir)?;
            let roles = store.roles()?;
            for (id, role, name) in store.staff()? {
                let role = match role {
                    RoleId::OWNER => "(owner)",
                    role => roles.name(role),
                };
                println!("{id}\t{role}\t{name}");
            }
        }
        Command::SetRole {
            user,
            role,
            data_dir,
        } => {
            let mut store = existing_store(&data_dir)?;
            let names: Vec<String> = store
                .roles()?
                .list
                .into_iter()
                .map(|r| r.settings.name)
                .collect();
            let changed = store.set_role_from_console(user, &role).with_context(|| {
                let names = names.join(", ");
                format!("cannot change the role of user {user} (roles: {names})")
            })?;
            let now = if changed { "is now" } else { "already is" };
            println!("user {user} {now} {role}");
        }
        Command::SetPassword { data_dir } => {
            let mut store = existing_store(&data_dir)?;
            eprintln!("New server password, empty for none:");
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let password = Password(line.trim_end_matches(['\r', '\n']).to_owned());
            store
                .set_server_password_from_console(&password)
                .context("the password must be at most 64 characters")?;
            let now = if password.0.is_empty() {
                "no longer has a password"
            } else {
                "asks everyone but the owner for the password"
            };
            println!("The server {now}.");
        }
        Command::Backup { file, data_dir } => {
            // A mistyped directory is an error before anything is written.
            drop(existing_store(&data_dir)?);
            let mut out = std::io::stdout();
            anyhow::ensure!(
                file.is_some() || !out.is_terminal(),
                "give a file: teamsay-server backup teamsay.backup"
            );
            let backup = backup::make(&data_dir)?;
            match file {
                Some(f) => {
                    backup::write_private(&f, &backup)?;
                    println!(
                        "Saved to {}. Keep it secret: it holds the server's key.",
                        f.display()
                    );
                }
                None => {
                    out.write_all(&backup)?;
                    out.flush()?;
                }
            }
        }
        Command::Restore {
            file,
            data_dir,
            replace,
        } => {
            let backup = match file {
                Some(f) => {
                    std::fs::read(&f).with_context(|| format!("cannot read {}", f.display()))?
                }
                None => {
                    let mut all = Vec::new();
                    std::io::stdin().read_to_end(&mut all)?;
                    all
                }
            };
            if let Some(old) = backup::restore(&data_dir, &backup, replace)? {
                println!("The files of the old server are in {}.", old.display());
            }
            println!("The server is restored. It is the same one for everybody's app.");
        }
        Command::Bans { data_dir } => {
            let store = existing_store(&data_dir)?;
            let mut before = 0;
            loop {
                let page = store.bans(before)?;
                let Some(last) = page.last() else { break };
                before = last.id;
                for b in &page {
                    let until = match b.until {
                        0 => "forever".to_owned(),
                        t => store.local_time(t)?,
                    };
                    println!(
                        "{}\t{}\t{until}\t{}\t{}",
                        b.user, b.nickname, b.by, b.reason
                    );
                }
            }
        }
        Command::Unban { user, data_dir } => {
            let found = existing_store(&data_dir)?
                .unban_from_console(user)
                .with_context(|| format!("cannot unban user {user}"))?;
            anyhow::ensure!(found, "user {user} is not banned");
            println!("user {user} is no longer banned");
        }
        Command::Audit { data_dir, limit } => {
            let store = existing_store(&data_dir)?;
            let (mut before, mut left) = (0, limit);
            while left > 0 {
                let page = store.audit(before)?;
                let Some(last) = page.last() else { break };
                before = last.id;
                for e in page.iter().take(left) {
                    let actor = match e.actor {
                        0 => "console".to_owned(),
                        id => format!("{} (#{id})", e.actor_name),
                    };
                    let duration = match (e.action, e.minutes) {
                        (AuditAction::Banned, 0) => "forever ".to_owned(),
                        (AuditAction::Banned, m) => format!("{m} min "),
                        _ => String::new(),
                    };
                    println!(
                        "{}\t{actor}\t{}\t{} (#{})\t{duration}{}",
                        store.local_time(e.time)?,
                        e.action.name(),
                        e.target_name,
                        e.target,
                        e.detail
                    );
                }
                left -= page.len().min(left);
            }
        }
        Command::Serve {
            bind,
            data_dir,
            names,
            max_peers,
            server_name,
            channels,
        } => {
            anyhow::ensure!(
                (1..=MAX_PEERS).contains(&max_peers),
                "max-peers must be 1-{MAX_PEERS}"
            );
            let server_name = server_name.map(|n| checked_server_name(&n)).transpose()?;
            let mut checked: Vec<String> = Vec::new();
            for c in &channels {
                let name = validate_name(c, MAX_CHANNEL_NAME_CHARS).with_context(|| {
                    format!("channel name {c:?} must be 1-40 characters without control characters")
                })?;
                anyhow::ensure!(!checked.contains(&name), "duplicate channel {name:?}");
                checked.push(name);
            }
            let id = load_identity(&data_dir, names)?;
            let db = data_dir.join("teamsay.db");
            let mut store = Store::open(&db)
                .with_context(|| format!("cannot open database {}", db.display()))?;
            let server_name = store
                .server_name(server_name.as_deref())?
                .unwrap_or_else(|| RelayConfig::default().server_name);
            offer_owner_token(&mut store)?;
            let endpoint = teamsay_transport::server_endpoint(bind, &id)
                .with_context(|| format!("cannot listen on {bind}"))?;
            if !store.has_password()? {
                tracing::warn!("no server password: anyone with the address can join");
            }
            tracing::info!(addr = %endpoint.local_addr()?, fingerprint = %id.fingerprint(), "listening");

            let relay = Relay::new(
                RelayConfig {
                    max_peers,
                    server_name,
                    channels: checked,
                    upkeep: Upkeep::from_env(),
                    ..RelayConfig::default()
                },
                store,
            )?;
            tracing::info!(server = %relay.server_name(), channels = ?relay.channel_names(), "ready");
            tokio::select! {
                () = relay.serve(endpoint.clone()) => {}
                res = asked_to_stop() => {
                    res.context("cannot listen for shutdown signal")?;
                    tracing::info!("shutting down");
                }
            }
            endpoint.close(0u32.into(), b"server shutting down");
            endpoint.wait_idle().await;
        }
    }
    Ok(())
}

/// SIGINT or, on Unix, SIGTERM: the first process of a container would ignore it.
async fn asked_to_stop() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => res,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

fn offer_owner_token(store: &mut Store) -> anyhow::Result<()> {
    let token = std::env::var(OWNER_TOKEN).unwrap_or_default();
    let token = token.trim();
    if token.is_empty() {
        return Ok(());
    }
    anyhow::ensure!(
        token.len() >= MIN_OWNER_TOKEN,
        "{OWNER_TOKEN} must be random and have at least {MIN_OWNER_TOKEN} characters"
    );
    if store.offer_owner_token(token)? {
        tracing::info!("no owner yet: the token in {OWNER_TOKEN} makes one");
    }
    Ok(())
}

fn checked_server_name(name: &str) -> anyhow::Result<String> {
    validate_name(name, MAX_SERVER_NAME_CHARS)
        .context("server name must be 1-64 characters without control characters")
}

/// The database of a server that has been started before; a mistyped directory is an
/// error rather than a new empty database.
fn existing_store(data_dir: &Path) -> anyhow::Result<Store> {
    let db = data_dir.join("teamsay.db");
    anyhow::ensure!(
        db.is_file(),
        "no database {}: check --data-dir, or start the server once",
        db.display()
    );
    Store::open(&db).with_context(|| format!("cannot open database {}", db.display()))
}

fn load_identity(data_dir: &Path, names: Vec<String>) -> anyhow::Result<ServerIdentity> {
    ServerIdentity::load_or_generate(data_dir, names)
        .with_context(|| format!("cannot load server certificate from {}", data_dir.display()))
}
