//! Network task: outgoing frames → datagrams, datagrams → playout thread.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::SyncSender;

use bytes::Bytes;
use teamsay_protocol::voice::{ClientVoice, SERVER_HEADER_LEN, ServerVoice};
use teamsay_transport::quinn::Connection;

use crate::pipeline::{Incoming, Outgoing, Stats};

/// For measurements only: it does not encrypt, and real clients do not hear it. They use
/// [`crate::link::Link`].
///
/// Runs until a connection closes or the encoder side hangs up.
///
/// `send` and `recv` are the same connection for a normal client. The latency test
/// uses two, because the relay never returns a sender's own frames.
pub async fn run(
    send: Connection,
    recv: Connection,
    mut outgoing: tokio::sync::mpsc::Receiver<Outgoing>,
    incoming: SyncSender<Incoming>,
    stats: Arc<Stats>,
) -> anyhow::Result<()> {
    let mut buf = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
    loop {
        tokio::select! {
            frame = outgoing.recv() => {
                let Some(f) = frame else { return Ok(()) };
                ClientVoice {
                    stream_epoch: f.epoch,
                    sequence: f.sequence,
                    timestamp: f.timestamp,
                    payload: &f.payload,
                }
                .encode(&mut buf);
                // Unreliable: a full send buffer drops the frame like a lost packet.
                let _ = send.send_datagram(Bytes::copy_from_slice(&buf));
            }
            datagram = recv.read_datagram() => {
                let datagram = datagram?;
                let Ok(v) = ServerVoice::decode(&datagram) else {
                    continue;
                };
                let frame = Incoming {
                    sender: v.sender_id,
                    epoch: v.stream_epoch,
                    sequence: v.sequence,
                    payload: datagram.slice(SERVER_HEADER_LEN..),
                    came: std::time::Instant::now(),
                };
                // Playout thread behind: drop, the jitter buffer conceals it.
                if incoming.try_send(frame).is_err() {
                    stats.incoming_dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}
