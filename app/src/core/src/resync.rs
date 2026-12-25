//! `bluecaster-core --resync`: asks the running core of this user to
//! restart the A2DP stream (stream.resync over the IPC): headphones that
//! grew their playout buffer on their own start it from scratch, with about
//! 50 ms of silence instead of a reconnection. Meant for a shortcut key.
//!
//! Exit code 0 when the stream restarts, 2 when no core runs, 1 otherwise
//! (no A2DP stream streams, no answer).

use ipc::Method;

use crate::client::{Answer, Cores, core_running, request};

pub fn run() -> i32 {
    if !core_running(Cores::Current) {
        eprintln!("bluecaster-core --resync: BlueCaster is not running");
        return 2;
    }
    let why = match request(Cores::Current, "bluecaster-resync", Method::StreamResync) {
        Ok(Answer::Done) => return 0,
        Ok(Answer::Failed(code)) => code,
        Ok(Answer::Gone) => "BlueCaster closed the connection".into(),
        Err(e) => e.to_string(),
    };
    eprintln!("bluecaster-core --resync: {why}");
    1
}
