//! Questions to a server for lobbies (ADR-0030). Each has a short connection of its own.

use teamsay_protocol::control::lobby::{Created, Lobby, NewLobby};
use teamsay_transport::quinn::{Connection, Endpoint};
use teamsay_transport::{Fingerprint, Trust};

use crate::link::reach;

/// The lobbies everybody may see, and the certificate of the server.
pub async fn list(server: &str, trust: Trust) -> anyhow::Result<(Vec<Lobby>, Fingerprint)> {
    let (endpoint, conn, fingerprint) = reach(server, trust).await?;
    let all = teamsay_transport::control::lobbies(&conn).await;
    leave(&endpoint, &conn).await;
    let all = all.ok_or_else(|| anyhow::anyhow!("no answer from {server}"))?;
    Ok((all.0, fingerprint))
}

pub async fn create(
    server: &str,
    trust: Trust,
    new: NewLobby,
) -> anyhow::Result<(Created, Fingerprint)> {
    let (endpoint, conn, fingerprint) = reach(server, trust).await?;
    let made = teamsay_transport::control::create_lobby(&conn, new).await;
    leave(&endpoint, &conn).await;
    let made = made.ok_or_else(|| anyhow::anyhow!("no answer from {server}"))?;
    Ok((made, fingerprint))
}

/// Says goodbye, or the server would wait for the connection to time out.
async fn leave(endpoint: &Endpoint, conn: &Connection) {
    conn.close(0u32.into(), b"bye");
    let gone = std::time::Duration::from_millis(500);
    let _ = tokio::time::timeout(gone, endpoint.wait_idle()).await;
}
