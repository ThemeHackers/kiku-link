//! A command of this program to the core that runs (`--quit`, `--resync`):
//! one request over the IPC, as any other client sends it. Which cores there
//! are and how they are reached is the system's: mutexes and Named Pipes on
//! Windows (windows/client.rs), a Unix domain socket elsewhere
//! (portable/client.rs).

use std::io;
use std::time::Duration;

use ipc::{ClientMessage, Method, PROTOCOL_VERSION};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

/// The mutexes and the pipes, or the socket
#[cfg_attr(windows, path = "windows/client.rs")]
#[cfg_attr(not(windows), path = "portable/client.rs")]
mod system;
pub(crate) use system::*;

/// Connecting and the answer
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// The cores a command is for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cores {
    /// Of this version's kind only
    Current,
    /// Also a 2.0.x core, which only Windows has
    AndOld,
}

/// How a core answered
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Done,
    /// The error's code
    Failed(String),
    /// The connection ended without an answer: the core exits
    Gone,
}

/// Sends `call` to the core at the other end of `stream`, as the client
/// `name`, and waits for its answer
pub(crate) async fn ask<S: AsyncRead + AsyncWrite>(stream: S, name: &str, call: Method) -> io::Result<Answer> {
    let (mut rd, mut wr) = tokio::io::split(stream);
    let io = |e: ipc::FrameError| io::Error::other(e.to_string());
    let client = format!("{name}/{}", env!("CARGO_PKG_VERSION"));
    let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client };
    ipc::write_frame(&mut wr, &hello).await.map_err(io)?;
    ipc::write_frame(&mut wr, &ClientMessage::Request { id: 1, call }).await.map_err(io)?;
    loop {
        let msg: Option<Value> = ipc::read_frame(&mut rd).await.map_err(io)?;
        let Some(msg) = msg else { return Ok(Answer::Gone) };
        match msg.get("type").and_then(Value::as_str) {
            Some("reject") => {
                let reason = msg.get("reason").and_then(Value::as_str).unwrap_or("");
                return Err(io::Error::other(format!("rejected: {reason}")));
            }
            Some("response") if msg.get("id").and_then(Value::as_u64) == Some(1) => {
                return Ok(match msg.pointer("/error/code").and_then(Value::as_str) {
                    Some(code) => Answer::Failed(code.to_owned()),
                    None => Answer::Done,
                });
            }
            _ if msg.pointer("/event/kind").and_then(Value::as_str) == Some("bye") => return Ok(Answer::Gone),
            _ => {}
        }
    }
}

/// [`ask`] one of `cores`, on a runtime of its own
pub(crate) fn request(cores: Cores, name: &str, call: Method) -> io::Result<Answer> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let asked = async { ask(connect(cores).await?, name, call).await };
    rt.block_on(async { tokio::time::timeout(REQUEST_TIMEOUT, asked).await })
        .unwrap_or_else(|_| Err(io::Error::other("no answer")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`ask`] with a core that reads the hello and the request, then sends
    /// `replies` and closes the connection
    async fn answered(replies: &[Value]) -> io::Result<Answer> {
        let (client, mut core) = tokio::io::duplex(4096);
        let serve = async move {
            let hello: Value = ipc::read_frame(&mut core).await.unwrap().unwrap();
            assert_eq!(hello["type"], "hello");
            let request: Value = ipc::read_frame(&mut core).await.unwrap().unwrap();
            assert_eq!((request["id"].as_u64(), request["method"].as_str()), (Some(1), Some("app.quit")));
            for r in replies {
                ipc::write_frame(&mut core, r).await.unwrap();
            }
        };
        tokio::join!(ask(client, "test", Method::AppQuit), serve).0
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_kind_of_answer() {
        use serde_json::json;
        let welcome = json!({"type": "welcome"});
        let ok = json!({"type": "response", "id": 1, "result": null, "error": null});
        assert_eq!(answered(&[welcome.clone(), ok]).await.unwrap(), Answer::Done);
        let failed = json!({"type": "response", "id": 1, "error": {"code": "x.y"}});
        assert_eq!(answered(&[welcome.clone(), failed]).await.unwrap(), Answer::Failed("x.y".into()));
        let bye = json!({"type": "event", "rev": 1, "event": {"kind": "bye"}});
        assert_eq!(answered(&[welcome.clone(), bye]).await.unwrap(), Answer::Gone);
        assert_eq!(answered(&[welcome]).await.unwrap(), Answer::Gone);
        assert!(answered(&[json!({"type": "reject", "reason": "no"})]).await.is_err());
    }
}
