//! Team Say server CLI (PRD §14): `serve`, `fingerprint`, `version`.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use teamsay_protocol::control::{MAX_CHANNEL_NAME_CHARS, MAX_SERVER_NAME_CHARS, validate_name};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_transport::ServerIdentity;

#[derive(Parser)]
#[command(name = "teamsay-server", version, about = "Team Say voice server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the voice server.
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
        /// Server name shown to clients.
        #[arg(long, default_value = "Team Say")]
        server_name: String,
        /// Channel, repeat for more; new users join the first.
        #[arg(long = "channel", default_values_t = ["Лобби".to_string(), "AFK".to_string()])]
        channels: Vec<String>,
    },
    /// Print the certificate fingerprint clients must confirm, creating the certificate if needed.
    Fingerprint {
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        #[arg(long = "name", default_value = "localhost")]
        names: Vec<String>,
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
        Command::Fingerprint { data_dir, names } => {
            let id = load_identity(&data_dir, names)?;
            println!("{}", id.fingerprint());
        }
        Command::Serve {
            bind,
            data_dir,
            names,
            max_peers,
            server_name,
            channels,
        } => {
            let server_name = validate_name(&server_name, MAX_SERVER_NAME_CHARS)
                .context("server name must be 1-64 characters without control characters")?;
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
            let store = Store::open(&db)
                .with_context(|| format!("cannot open database {}", db.display()))?;
            let endpoint = teamsay_transport::server_endpoint(bind, &id)
                .with_context(|| format!("cannot listen on {bind}"))?;
            tracing::warn!(
                "no server password or permissions yet: anyone with the address and \
                 fingerprint can join (users are identified by their keys)"
            );
            tracing::info!(addr = %endpoint.local_addr()?, fingerprint = %id.fingerprint(), "listening");

            tracing::info!(server = %server_name, channels = ?checked, "channels");
            let relay = Relay::new(
                RelayConfig {
                    max_peers,
                    server_name,
                    channels: checked,
                    ..RelayConfig::default()
                },
                store,
            );
            tokio::select! {
                () = relay.serve(endpoint.clone()) => {}
                res = tokio::signal::ctrl_c() => {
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

fn load_identity(data_dir: &std::path::Path, names: Vec<String>) -> anyhow::Result<ServerIdentity> {
    ServerIdentity::load_or_generate(data_dir, names)
        .with_context(|| format!("cannot load server certificate from {}", data_dir.display()))
}
