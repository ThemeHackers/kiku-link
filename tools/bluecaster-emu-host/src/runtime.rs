//! Runs a host: moves its packets, and lets threads ask it for something and
//! wait for the result.

use std::collections::VecDeque;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::capture::Capture;
use crate::transport::Transport;
use crate::{Event, Failure, Host, Reply, Ticket};

/// What uses a host. It is told of everything that happens, in order, and
/// can use the host at once, but must not wait there.
pub trait Application: Send + 'static {
    fn on_event(&mut self, host: &mut Host, event: Event);

    /// The controller is gone, and with it all links
    fn on_lost(&mut self, _why: &str) {}
}

/// A host with its application; clones are the same one
pub struct Runtime<A>(Arc<Shared<A>>);

impl<A> Clone for Runtime<A> {
    fn clone(&self) -> Self {
        Runtime(self.0.clone())
    }
}

struct Shared<A> {
    state: Mutex<State<A>>,
    /// Something happened: those who wait look again
    changed: Condvar,
}

struct State<A> {
    host: Host,
    app: A,
    to_controller: Sender<Vec<u8>>,
    capture: Option<Capture>,
    lost: Option<String>,
}

const START_TIMEOUT: Duration = Duration::from_secs(20);

impl<A: Application> Runtime<A> {
    /// Starts the host's threads, and waits until its controller is set up
    pub fn start(transport: Transport, host: Host, app: A, capture: Option<Capture>) -> Result<Runtime<A>, String> {
        let Transport { mut sink, mut source } = transport;
        let (to_controller, packets) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for packet in packets {
                if sink.send(&packet).is_err() {
                    break; // the source tells
                }
            }
        });
        let state = Mutex::new(State { host, app, to_controller, capture, lost: None });
        let runtime = Runtime(Arc::new(Shared { state, changed: Condvar::new() }));
        let receiving = runtime.clone();
        std::thread::spawn(move || {
            loop {
                match source.receive() {
                    Ok(packet) => receiving.update(|state| {
                        state.capture(&packet, true);
                        state.host.from_controller(&packet);
                    }),
                    Err(e) => {
                        return receiving.update(|state| {
                            let why = format!("the controller is gone: {e}");
                            state.app.on_lost(&why);
                            state.lost = Some(why);
                        });
                    }
                }
            }
        });
        // What the host wants to send by now
        runtime.update(|_| {});
        match runtime.wait_until(START_TIMEOUT, |_, host| host.is_ready().then_some(())) {
            Some(()) => Ok(runtime),
            None => Err(runtime.lost().unwrap_or_else(|| "the controller does not answer".into())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<A>> {
        self.0.state.lock().expect("no thread panicked with the host")
    }

    fn update<T>(&self, change: impl FnOnce(&mut State<A>) -> T) -> T {
        let mut state = self.lock();
        let result = change(&mut state);
        state.settle();
        self.0.changed.notify_all();
        result
    }

    /// Uses the host and its application
    pub fn with<T>(&self, use_them: impl FnOnce(&mut A, &mut Host) -> T) -> T {
        self.update(|state| use_them(&mut state.app, &mut state.host))
    }

    /// Ends the capture and waits until its file is complete: for the end of
    /// the program
    pub fn end_capture(&self) {
        let capture = self.lock().capture.take();
        drop(capture);
    }

    /// Gives the controller back, and waits until it is: for the end of the
    /// program
    pub fn close(&self) {
        // Without a sender, the thread that writes ends, and with it the way
        // to the controller
        self.lock().to_controller = channel().0;
        self.wait_until(Duration::from_secs(5), |_, _| None::<()>);
        self.end_capture();
    }

    /// Why the controller is gone, once it is
    pub fn lost(&self) -> Option<String> {
        self.lock().lost.clone()
    }

    /// Waits until `look` finds something. None: not in time, or the
    /// controller is gone.
    pub fn wait_until<T>(&self, timeout: Duration, mut look: impl FnMut(&mut A, &mut Host) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            let State { host, app, .. } = &mut *state;
            if let Some(found) = look(app, host) {
                state.settle();
                return Some(found);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || state.lost.is_some() {
                return None;
            }
            state = self.0.changed.wait_timeout(state, left).expect("no thread panicked with the host").0;
        }
    }

    pub fn wait(&self, ticket: Ticket, timeout: Duration) -> Result<Reply, Failure> {
        let result = self.wait_until(timeout, |_, host| host.result(ticket));
        result.unwrap_or_else(|| {
            self.with(|_, host| host.forget(ticket));
            Err(self.lost().map_or(Failure::TimedOut, Failure::Other))
        })
    }

    /// Asks the host for something and waits for the result
    pub fn ask(&self, timeout: Duration, ask: impl FnOnce(&mut Host) -> Ticket) -> Result<Reply, Failure> {
        let ticket = self.with(|_, host| ask(host));
        self.wait(ticket, timeout)
    }
}

impl<A: Application> State<A> {
    fn capture(&mut self, packet: &[u8], from_controller: bool) {
        if let Some(capture) = &mut self.capture {
            capture.write(packet, from_controller);
        }
    }

    /// Passes on what the host has to tell and to send
    fn settle(&mut self) {
        let mut packets = VecDeque::new();
        loop {
            while let Some(event) = self.host.next_event() {
                self.app.on_event(&mut self.host, event);
            }
            packets.extend(std::iter::from_fn(|| self.host.to_controller()));
            let Some(packet) = packets.pop_front() else { return };
            self.capture(&packet, false);
            let _ = self.to_controller.send(packet);
        }
    }
}
