//! Team Say server CLI (PRD §14). P0: `serve`, `fingerprint`, `version`.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use teamsay_server::relay::{Relay, RelayConfig};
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
        /// Directory for the server certificate and, later, the database.
        #[arg(long, default_value = "data")]
        data_dir: PathBuf,
        /// DNS names or IPs written into a newly created certificate.
        #[arg(long = "name", default_value = "localhost")]
        names: Vec<String>,
        /// Maximum simultaneous connections.
        #[arg(long, default_value_t = RelayConfig::default().max_peers)]
        max_peers: usize,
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
        } => {
            let id = load_identity(&data_dir, names)?;
            let endpoint = teamsay_transport::server_endpoint(bind, &id)
                .with_context(|| format!("cannot listen on {bind}"))?;
            tracing::warn!(
                "P0 spike build: no authentication or channels; every client shares one room"
            );
            tracing::info!(addr = %endpoint.local_addr()?, fingerprint = %id.fingerprint(), "listening");

            let relay = Relay::new(RelayConfig {
                max_peers,
                ..RelayConfig::default()
            });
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
