//! Framed control messages on a QUIC stream (ADR-0005).

use quinn::{RecvStream, SendStream};
use teamsay_protocol::channel::Password;
use teamsay_protocol::control::lobby::{Created, Listing, LobbyAsk, NewLobby};
use teamsay_protocol::control::upkeep::{About, Ask, Faces, Renamed};
use teamsay_protocol::control::{FRAME_HEADER_LEN, SealCard, frame_len};

use crate::TransportError;

const UPKEEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Reads one frame body into `buf`. `Ok(false)` on a clean end of stream between
/// frames; an end of stream inside a frame is an error.
///
/// Not cancel-safe: run it in its own task rather than in a `select!` branch.
pub async fn read_frame(recv: &mut RecvStream, buf: &mut Vec<u8>) -> Result<bool, TransportError> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    match recv.read_exact(&mut header).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(false),
        Err(e) => return Err(e.into()),
    }
    let len = frame_len(header)?;
    buf.clear();
    buf.resize(len, 0);
    recv.read_exact(buf).await?;
    Ok(true)
}

/// Writes already encoded frames (see `encode_frame` in `teamsay_protocol::control`).
pub async fn write_frames(send: &mut SendStream, frames: &[u8]) -> Result<(), TransportError> {
    send.write_all(frames).await?;
    Ok(())
}

/// Asks a server that has welcomed the user. `None`: it does not answer, because it is older
/// than 0.6.0 or the user is not the owner.
pub async fn upkeep(conn: &quinn::Connection, ask: Ask) -> Option<About> {
    About::decode(&question(conn, &ask).await?).ok()
}

/// Changes the user's nickname at once. `None`: the server is older than 0.7.1.
pub async fn rename(conn: &quinn::Connection, to: &str) -> Option<Renamed> {
    let ask = Ask::Rename(to.to_owned());
    Renamed::decode(&question(conn, &ask).await?).ok()
}

/// Who has chosen which character; takes `mine` for the user, though not too often: it is in the
/// answer if it was taken. `None`: the server is older than 0.8.0, or was asked too often.
pub async fn faces(conn: &quinn::Connection, mine: Option<u32>) -> Option<Faces> {
    Faces::decode(&question(conn, &Ask::Faces(mine)).await?).ok()
}

/// The lobbies everybody may see, as they change. For connections without the name of a lobby
/// (ADR-0030).
pub struct Lobbies {
    recv: RecvStream,
    buf: Vec<u8>,
}

impl Lobbies {
    pub async fn ask(conn: &quinn::Connection) -> Result<Self, TransportError> {
        let (mut send, recv) = conn.open_bi().await?;
        let mut buf = Vec::new();
        LobbyAsk::List.encode_frame(&mut buf);
        write_frames(&mut send, &buf).await?;
        let _ = send.finish();
        Ok(Self { recv, buf })
    }

    /// The first one comes at once. `None`: the server tells of no more changes. Must not be
    /// cancelled if it is to be called again.
    pub async fn next(&mut self) -> Result<Option<Listing>, TransportError> {
        if !read_frame(&mut self.recv, &mut self.buf).await? {
            return Ok(None);
        }
        Ok(Some(Listing::decode(&self.buf)?))
    }
}

pub async fn create_lobby(conn: &quinn::Connection, new: NewLobby) -> Option<Created> {
    let mut frame = Vec::new();
    LobbyAsk::Create(new).encode_frame(&mut frame);
    Created::decode(&exchange(conn, &frame).await?).ok()
}

async fn question(conn: &quinn::Connection, ask: &Ask) -> Option<Vec<u8>> {
    let mut frame = Vec::new();
    ask.encode_frame(&mut frame);
    exchange(conn, &frame).await
}

/// One frame there, one back, on a stream of their own.
async fn exchange(conn: &quinn::Connection, frame: &[u8]) -> Option<Vec<u8>> {
    let answer = async {
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        write_frames(&mut send, frame).await.ok()?;
        let _ = send.finish();
        let mut buf = Vec::new();
        let got = read_frame(&mut recv, &mut buf).await.ok()?;
        got.then_some(buf)
    };
    tokio::time::timeout(UPKEEP_TIMEOUT, answer).await.ok()?
}

/// What the server sent in `Welcome`.
#[derive(Debug, Clone)]
pub struct Welcome {
    pub user_id: u32,
    pub server_name: String,
    /// Revision of `channels` and `users` (ADR-0011).
    pub revision: u64,
    /// The server has a password.
    pub locked: bool,
    pub roles: teamsay_protocol::moderation::Roles,
    pub channels: Vec<teamsay_protocol::control::Channel>,
    pub users: Vec<teamsay_protocol::control::User>,
}

/// [`hello_with`] to a server that asks for no password, without taking part in encrypted
/// talks: for tests and measurements.
pub async fn hello(
    conn: &quinn::Connection,
    nickname: &str,
    key: &crate::auth::ClientKey,
) -> Result<(SendStream, RecvStream, Welcome), TransportError> {
    let nowhere = "00".repeat(32).parse()?;
    let card = crate::seal::Sealer::new(key, &nowhere)?.card();
    hello_with(conn, nickname, key, &Password::default(), card).await
}

/// Opens the control stream, introduces the client and proves its identity
/// (ADR-0009). Returns the stream halves for later messages and the server's
/// `Welcome`.
pub async fn hello_with(
    conn: &quinn::Connection,
    nickname: &str,
    key: &crate::auth::ClientKey,
    password: &Password,
    card: SealCard,
) -> Result<(SendStream, RecvStream, Welcome), TransportError> {
    use teamsay_protocol::control::{CONTROL_VERSION, ClientMsg, ServerMsg};

    let deadline = tokio::time::Instant::now() + crate::HANDSHAKE_TIMEOUT;
    let (mut send, mut recv) = conn.open_bi().await?;
    let mut frame = Vec::new();
    ClientMsg::Hello {
        version: CONTROL_VERSION,
        nickname: nickname.to_owned(),
        public_key: key.public_key(),
        card,
    }
    .encode_frame(&mut frame);
    write_frames(&mut send, &frame).await?;

    let mut body = Vec::new();
    let next = async |recv: &mut RecvStream, body: &mut Vec<u8>| {
        let got = tokio::time::timeout_at(deadline, read_frame(recv, body))
            .await
            .map_err(|_| TransportError::HandshakeTimeout)??;
        if !got {
            return Err(TransportError::UnexpectedMessage);
        }
        Ok(ServerMsg::decode(body)?)
    };
    let nonce = match next(&mut recv, &mut body).await? {
        ServerMsg::Challenge { nonce } => nonce,
        ServerMsg::Refused { reason } => return Err(TransportError::Refused(reason)),
        _ => return Err(TransportError::UnexpectedMessage),
    };
    let exporter = crate::auth::exporter(conn)?;
    frame.clear();
    ClientMsg::Authenticate {
        signature: key.sign_challenge(&exporter, &nonce),
        password: password.clone(),
    }
    .encode_frame(&mut frame);
    write_frames(&mut send, &frame).await?;

    match next(&mut recv, &mut body).await? {
        ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id,
            server_name,
            snapshot,
        } => Ok((
            send,
            recv,
            Welcome {
                user_id,
                server_name,
                revision: snapshot.revision,
                locked: snapshot.locked,
                roles: snapshot.roles,
                channels: snapshot.channels,
                users: snapshot.users,
            },
        )),
        ServerMsg::Welcome { .. } => Err(TransportError::Refused(
            teamsay_protocol::control::RefuseReason::VersionMismatch,
        )),
        ServerMsg::Refused { reason } => Err(TransportError::Refused(reason)),
        _ => Err(TransportError::UnexpectedMessage),
    }
}
