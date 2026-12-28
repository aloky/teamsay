//! TeamSay client engine, shared by the desktop app and the console spike.
//!
//! - [`pipeline`]: encoder and playout threads, transmit gate, speaking activity.
//! - [`audio`]: a running pipeline on chosen devices, restartable while connected.
//! - [`link`]: QUIC connection, control stream and voice datagrams.
//! - [`control`]: request ids, revisions and ping on the control stream, without I/O.
//! - [`lobby`]: the list of public lobbies and making one.
//! - [`net`]: bare voice pump over given connections (latency test).
//! - [`ptt`]: push-to-talk by polling key state.
//! - `vault`: the keys that voice and chat are encrypted with, without I/O.

pub mod audio;
pub mod control;
pub mod link;
pub mod lobby;
pub mod net;
pub mod pipeline;
pub mod ptt;
mod vault;
