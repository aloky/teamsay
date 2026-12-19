//! Framed control messages on a QUIC stream (ADR-0005).

use quinn::{RecvStream, SendStream};
use teamsay_protocol::control::{FRAME_HEADER_LEN, frame_len};

use crate::TransportError;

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

/// What the server sent in `Welcome`.
#[derive(Debug, Clone)]
pub struct Welcome {
    pub user_id: u32,
    pub server_name: String,
    pub channels: Vec<teamsay_protocol::control::Channel>,
    pub users: Vec<teamsay_protocol::control::User>,
}

/// Opens the control stream and introduces the client. Returns the stream halves
/// for later messages and the server's `Welcome`.
pub async fn hello(
    conn: &quinn::Connection,
    nickname: &str,
) -> Result<(SendStream, RecvStream, Welcome), TransportError> {
    use teamsay_protocol::control::{CONTROL_VERSION, ClientMsg, ServerMsg};

    let (mut send, mut recv) = conn.open_bi().await?;
    let mut frame = Vec::new();
    ClientMsg::Hello {
        version: CONTROL_VERSION,
        nickname: nickname.to_owned(),
    }
    .encode_frame(&mut frame);
    write_frames(&mut send, &frame).await?;

    let mut body = Vec::new();
    let got = tokio::time::timeout(crate::HANDSHAKE_TIMEOUT, read_frame(&mut recv, &mut body))
        .await
        .map_err(|_| TransportError::HandshakeTimeout)??;
    if !got {
        return Err(TransportError::UnexpectedMessage);
    }
    match ServerMsg::decode(&body)? {
        ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id,
            server_name,
            channels,
            users,
        } => Ok((
            send,
            recv,
            Welcome {
                user_id,
                server_name,
                channels,
                users,
            },
        )),
        ServerMsg::Welcome { .. } => Err(TransportError::Refused(
            teamsay_protocol::control::RefuseReason::VersionMismatch,
        )),
        ServerMsg::Refused { reason } => Err(TransportError::Refused(reason)),
        _ => Err(TransportError::UnexpectedMessage),
    }
}
