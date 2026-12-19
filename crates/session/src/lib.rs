//! Team Say client engine, shared by the desktop app and the console spike.
//!
//! - [`pipeline`]: encoder and playout threads, transmit gate, speaking activity.
//! - [`audio`]: a running pipeline on chosen devices, restartable while connected.
//! - [`link`]: QUIC connection, control stream and voice datagrams.
//! - [`net`]: bare voice pump over given connections (latency test).
//! - [`ptt`]: push-to-talk by polling key state.

pub mod audio;
pub mod link;
pub mod net;
pub mod pipeline;
pub mod ptt;
