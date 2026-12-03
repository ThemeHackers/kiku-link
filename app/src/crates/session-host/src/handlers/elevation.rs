//! Group `elevation` in the agent: runs the core's elevated programs in
//! the user's session ([`crate::LocalHost`]). A test agent refuses them
//! ([`refuse_all`]): no test shows a UAC prompt.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::host::elevation::{ElevatedError, ElevationHost, Request};
use crate::wire::{ErrorCode, WireError, decode, reply};
use crate::{AgentContext, Handler, LocalHost, Reply};

static REFUSE: AtomicBool = AtomicBool::new(false);

/// This agent runs nothing as administrator (tests); before
/// [`crate::run_agent`]
pub fn refuse_all() {
    REFUSE.store(true, Ordering::Release);
}

pub(crate) fn new(_ctx: AgentContext) -> Box<dyn Handler> {
    Box::new(Elevation { refuse: REFUSE.load(Ordering::Acquire), runner: Arc::new(LocalHost) })
}

struct Elevation {
    refuse: bool,
    runner: Arc<dyn ElevationHost + Send + Sync>,
}

fn failed(e: ElevatedError) -> WireError {
    let what = match &e {
        ElevatedError::Cancelled => "declined",
        ElevatedError::Failed(_) => "failed",
    };
    tracing::info!("elevation: {what}");
    WireError::failed(what, &e)
}

/// A setup the agent runs for a core: a full path to an .exe that exists
fn setup_ok(program: &Path) -> bool {
    program.is_absolute() && program.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) && program.is_file()
}

fn run_driver_helper(runner: &dyn ElevationHost, args: &[String]) -> Result<Value, WireError> {
    // The runner names the result file itself
    if args.iter().any(|a| a == "--out") {
        return Err(WireError::new(ErrorCode::BadRequest, "--out is the agent's"));
    }
    let run = runner.driver_helper(args).map_err(failed)?;
    tracing::info!("elevation: driver helper exit {} (result: {})", run.code, run.result.is_some());
    reply(run)
}

fn run_setup(runner: &dyn ElevationHost, program: &str, args: &[String]) -> Result<Value, WireError> {
    let program = Path::new(program);
    if !setup_ok(program) {
        return Err(WireError::new(ErrorCode::BadRequest, "not a program"));
    }
    let code = runner.run_setup(program, args).map_err(failed)?;
    tracing::info!("elevation: setup exit {code}");
    reply(code)
}

fn run_core_request(runner: &dyn ElevationHost, request: &str, ticket: &str) -> Result<Value, WireError> {
    if !crate::host::elevation::core_request_ok(request, ticket) {
        return Err(WireError::new(ErrorCode::BadRequest, "not a request for the elevated helper"));
    }
    let code = runner.core_request(request, ticket).map_err(failed)?;
    tracing::info!("elevation: elevated request exit {code}");
    reply(code)
}

impl Handler for Elevation {
    fn request(&mut self, body: Value) -> Result<Value, WireError> {
        let request: Request = decode(body)?;
        if self.refuse {
            tracing::info!("elevation: refused (test agent)");
            return Err(failed(ElevatedError::Failed("this agent runs nothing as administrator".into())));
        }
        match request {
            Request::DriverHelper { args } => run_driver_helper(self.runner.as_ref(), &args),
            Request::RunSetup { program, args } => run_setup(self.runner.as_ref(), &program, &args),
            Request::CoreRequest { request, ticket } => run_core_request(self.runner.as_ref(), &request, &ticket),
        }
    }

    fn handle(&mut self, body: Value, done: Reply) {
        let request: Request = match decode(body) {
            Ok(r) => r,
            Err(e) => return done.send(Err(e)),
        };
        if self.refuse {
            tracing::info!("elevation: refused (test agent)");
            return done.send(Err(failed(ElevatedError::Failed("this agent runs nothing as administrator".into()))));
        }
        match request {
            // CoreRequest starts `bluecaster-core.exe --request`, which sends
            // its call back to the service; that call (driver assign/restore,
            // Windows key import, VB-CABLE setup) may itself send DriverHelper
            // or RunSetup on this same group. Running CoreRequest off the
            // single `agent-elevation` worker thread prevents a deadlock while
            // keeping DriverHelper and RunSetup serialized on the worker.
            Request::CoreRequest { request, ticket } => {
                if !crate::host::elevation::core_request_ok(&request, &ticket) {
                    return done.send(Err(WireError::new(
                        ErrorCode::BadRequest,
                        "not a request for the elevated helper",
                    )));
                }
                let runner = self.runner.clone();
                done.spawn(
                    "agent-core-request",
                    move || {
                        runner.core_request(&request, &ticket).map_err(failed).and_then(|code| {
                            tracing::info!("elevation: elevated request exit {code}");
                            reply(code)
                        })
                    },
                    |e| {
                        tracing::warn!("elevation: cannot start elevated request thread: {e}");
                        failed(ElevatedError::Failed(e.to_string()))
                    },
                );
            }
            Request::DriverHelper { args } => done.send(run_driver_helper(self.runner.as_ref(), &args)),
            Request::RunSetup { program, args } => done.send(run_setup(self.runner.as_ref(), &program, &args)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::agent::Dispatcher;
    use crate::host::elevation::{GROUP, HelperRun};
    use crate::peer::{self, Peer};

    #[test]
    fn a_test_agent_refuses_and_bad_requests_are_refused() {
        // Never runs anything: refused first, or not a program
        let mut h = Elevation { refuse: true, runner: Arc::new(LocalHost) };
        let e = h.request(serde_json::json!({"op": "driver_helper", "args": ["assign", "X"]})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Failed);
        assert!(matches!(e.detail_as::<ElevatedError>(), Some(ElevatedError::Failed(_))));
        let mut h = Elevation { refuse: false, runner: Arc::new(LocalHost) };
        let out = serde_json::json!({"op": "driver_helper", "args": ["list", "--out", "x.json"]});
        assert_eq!(h.request(out).unwrap_err().code, ErrorCode::BadRequest);
        let setup = serde_json::json!({"op": "run_setup", "program": "relative.exe", "args": []});
        assert_eq!(h.request(setup).unwrap_err().code, ErrorCode::BadRequest);
        let missing = serde_json::json!({"op": "run_setup", "program": r"C:\no\such\setup.exe", "args": []});
        assert_eq!(h.request(missing).unwrap_err().code, ErrorCode::BadRequest);
        assert!(!setup_ok(Path::new(r"C:\Windows")));
        let plain =
            serde_json::json!({"op": "core_request", "request": r#"{"method":"state.snapshot"}"#, "ticket": "ab"});
        assert_eq!(h.request(plain).unwrap_err().code, ErrorCode::BadRequest);
        // A test agent refuses the helper too
        let mut t = Elevation { refuse: true, runner: Arc::new(LocalHost) };
        let admin = serde_json::json!({"op": "core_request", "request": r#"{"method":"hid.code"}"#, "ticket": "ab"});
        assert_eq!(t.request(admin).unwrap_err().code, ErrorCode::Failed);
    }

    /// Simulates service mode's `adapter.assign_winusb` / `audio.install_vb_cable`:
    /// `core_request` blocks until a nested `driver_helper` or `run_setup` call
    /// finishes on the same `elevation` group.
    struct NestedRunner {
        started: mpsc::Sender<()>,
        release: std::sync::Mutex<Option<mpsc::Receiver<()>>>,
        unblock: mpsc::Sender<()>,
    }

    impl ElevationHost for NestedRunner {
        fn driver_helper(&self, args: &[String]) -> Result<HelperRun, ElevatedError> {
            let _ = self.unblock.send(());
            Ok(HelperRun { code: 0, result: Some(serde_json::json!({ "ok": true, "args": args })) })
        }

        fn run_setup(&self, _program: &Path, _args: &[String]) -> Result<u32, ElevatedError> {
            let _ = self.unblock.send(());
            Ok(0)
        }

        fn core_request(&self, _request: &str, _ticket: &str) -> Result<u32, ElevatedError> {
            let _ = self.started.send(());
            let rx = self.release.lock().unwrap().take().expect("one core_request");
            rx.recv_timeout(Duration::from_secs(5)).map_err(|_| ElevatedError::Failed("timed out".into()))?;
            Ok(0)
        }
    }

    fn run_nested(nested_body: Value) -> Value {
        let (started_tx, started_rx) = mpsc::channel();
        let (unblock_tx, unblock_rx) = mpsc::channel();
        let runner = Arc::new(NestedRunner {
            started: started_tx,
            release: std::sync::Mutex::new(Some(unblock_rx)),
            unblock: unblock_tx,
        });
        let (core_stream, agent_stream) = tokio::io::duplex(1 << 16);
        let (core_peer, core_rx) = Peer::new();
        let (agent_peer, agent_rx) = Peer::new();
        let dispatcher = Arc::new(Dispatcher::from_handlers(
            agent_peer.clone(),
            vec![(GROUP, Box::new(Elevation { refuse: false, runner }))],
        ));
        let core_t = {
            let p = core_peer.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                rt.block_on(peer::run(p, core_rx, core_stream, |_| {}))
            })
        };
        let agent_t = {
            let p = agent_peer.clone();
            let d = dispatcher.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                rt.block_on(peer::run(p.clone(), agent_rx, agent_stream, move |msg| d.dispatch(&p, msg)))
            })
        };
        let assign_call = serde_json::json!({
            "method": "adapter.assign_winusb",
            "params": { "instance_id": r"USB\VID_0BDA&PID_8771\00E04C" }
        })
        .to_string();
        let core_req = {
            let p = core_peer.clone();
            std::thread::spawn(move || {
                p.request(
                    GROUP,
                    serde_json::json!({ "op": "core_request", "request": assign_call, "ticket": "ab12" }),
                    Duration::from_secs(5),
                )
            })
        };
        started_rx.recv_timeout(Duration::from_secs(5)).expect("core_request started");
        // While core_request is still waiting, the nested elevation request must run without deadlocking
        let nested_reply = core_peer.request(GROUP, nested_body, Duration::from_secs(5)).expect("nested request ok");
        assert_eq!(core_req.join().unwrap().expect("core_request ok"), serde_json::json!(0));
        core_peer.send(crate::wire::Frame::Bye);
        let _ = core_t.join();
        let _ = agent_t.join();
        if let Ok(d) = Arc::try_unwrap(dispatcher) {
            d.finish();
        }
        nested_reply
    }

    #[test]
    fn core_request_does_not_deadlock_nested_driver_helper() {
        let reply = run_nested(serde_json::json!({
            "op": "driver_helper",
            "args": ["assign", r"USB\VID_0BDA&PID_8771\00E04C"],
        }));
        let run: HelperRun = serde_json::from_value(reply).unwrap();
        assert_eq!(run.code, 0);
        assert_eq!(run.result.unwrap()["ok"], true);
    }

    #[test]
    fn core_request_does_not_deadlock_nested_run_setup() {
        let exe = std::env::current_exe().unwrap();
        let reply = run_nested(serde_json::json!({
            "op": "run_setup",
            "program": exe.to_string_lossy(),
            "args": ["-i", "-h"],
        }));
        assert_eq!(reply, serde_json::json!(0));
    }
}
