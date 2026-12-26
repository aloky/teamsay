//! Questions to a server for lobbies (ADR-0030). Each has a connection of its own.

use std::time::Duration;

use teamsay_protocol::control::lobby::{Created, Lobby, NewLobby};
use teamsay_transport::control::Lobbies;
use teamsay_transport::quinn::{Connection, Endpoint};
use teamsay_transport::{Fingerprint, Trust};

use crate::link::reach;

const FIRST_LIST: Duration = Duration::from_secs(5);

/// Tells `each` about the lobbies everybody may see, now and whenever they change, and about the
/// certificate of the server. Ends without an error when the server is too busy to tell of
/// changes. To stop, drop the future: that closes the connection.
pub async fn watch(
    server: &str,
    trust: Trust,
    mut each: impl FnMut(Vec<Lobby>, Fingerprint),
) -> anyhow::Result<()> {
    let (endpoint, conn, fingerprint) = reach(server, trust).await?;
    let first = async {
        let mut lobbies = Lobbies::ask(&conn).await?;
        let all = lobbies.next().await?;
        anyhow::Ok((lobbies, all))
    };
    let (mut lobbies, mut all) = tokio::time::timeout(FIRST_LIST, first).await??;
    anyhow::ensure!(all.is_some(), "no answer from {server}");
    while let Some(list) = all {
        each(list.0, fingerprint);
        all = lobbies.next().await?;
    }
    leave(&endpoint, &conn).await;
    Ok(())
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
    let gone = Duration::from_millis(500);
    let _ = tokio::time::timeout(gone, endpoint.wait_idle()).await;
}
