//! One kikulink.exe per user session. A second launch (the tray icon, the
//! Start menu, the core opening the flyout) forwards what it was asked to
//! show (`--flyout`, `--quick-settings`, `--adapter`, or nothing: the main window) to
//! the running one and exits.
//!
//! On Windows (windows/endpoint.rs) the running instance holds a named mutex
//! (session-local, `<identifier>-sim`: the name the Tauri window of 3.0.x took from its single-instance plugin,
//! so that a 3.0.x window and this one exclude each other, and the installer
//! finds either) and serves a Named Pipe of its own, open only to
//! this user (and SYSTEM), named after the user and the session. A second
//! launch hands the foreground right it got from the user's click to the
//! running one (so that its window can come to the front), sends its
//! arguments over the pipe and waits for the answer.
//!
//! On other systems (portable/endpoint.rs) the running instance listens on a
//! socket in the settings folder, which only this user can enter. Listening
//! there is what makes it the running one. On Linux a second launch also hands
//! over the desktop's token for the click ([`Token`]), which is Wayland's
//! foreground right.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// What makes one process the running one, and how the others reach it
#[cfg_attr(windows, path = "windows/endpoint.rs")]
#[cfg_attr(not(windows), path = "portable/endpoint.rs")]
mod endpoint;

/// The installed app's identifier: the AppUserModelID of its windows and of
/// the installer's shortcuts (installer/KikuLink.iss AppUserModelId)
pub const IDENTIFIER: &str = "io.github.themehackers.kikulink";
/// Development: another identifier, so that a development build runs beside
/// the installed app
pub const IDENTIFIER_ENV: &str = "KIKULINK_UI_IDENTIFIER";
/// How long a second launch waits for the running one to take its arguments
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a second launch looks for the running one's pipe (it may be
/// starting, or exiting: then this launch becomes the running one)
const FIND_RUNNING: Duration = Duration::from_secs(5);
/// A forwarded message is at most this long
const MAX_MESSAGE: usize = 4096;
/// A longer token is not one
const MAX_TOKEN: usize = 1024;
/// The token in a forwarded message
const TOKEN_ARG: &str = "--activation-token=";

/// What a launch asks to show
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// No argument: the main window
    Main,
    /// `--flyout`: the tray flyout (the core starts the UI this way when
    /// the tray icon is clicked)
    Flyout,
    /// `--quick-settings`: the flyout above Quick Settings, which just opened
    QuickSettings,
    /// `--diagnostics`: the main window, on the Diagnostics screen (the
    /// island's menu asks for it that way)
    Diagnostics,
    /// `--settings` / `--codecs` / `--devices` / `--processes`: the main
    /// window, on that screen (the island's menu asks for those that way;
    /// the name is a route name, see the UI's parse_route)
    Screen(&'static str),
    /// `--adapter`: the main window on its Adapters page
    Adapter,
}

impl Launch {
    /// From a launch's arguments (without the program's own path);
    /// `--quick-settings` wins over `--flyout`
    pub fn from_args<I, S>(args: I) -> Launch
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut launch = Launch::Main;
        for a in args {
            match a.as_ref() {
                "--quick-settings" => return Launch::QuickSettings,
                "--flyout" => launch = Launch::Flyout,
                "--diagnostics" => launch = Launch::Diagnostics,
                "--settings" => launch = Launch::Screen("settings"),
                "--codecs" => launch = Launch::Screen("codecs"),
                "--devices" => launch = Launch::Screen("devices"),
                "--processes" => launch = Launch::Screen("processes"),
                "--adapter" => launch = Launch::Adapter,
                _ => {}
            }
        }
        launch
    }

    /// The arguments that ask for it
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Launch::Main => &[],
            Launch::Flyout => &["--flyout"],
            Launch::QuickSettings => &["--quick-settings"],
            Launch::Diagnostics => &["--diagnostics"],
            Launch::Screen("settings") => &["--settings"],
            Launch::Screen("codecs") => &["--codecs"],
            Launch::Screen("devices") => &["--devices"],
            Launch::Screen("processes") => &["--processes"],
            Launch::Screen(_) => &[],
            Launch::Adapter => &["--adapter"],
        }
    }
}

/// Lets a window come to the front on Wayland: the desktop gives one to each
/// program it starts for the user, in XDG_ACTIVATION_TOKEN
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// This launch's own. It stays in the environment, where the window's
    /// toolkit takes it for the first window.
    pub fn of_this_launch() -> Option<Token> {
        Token::new(&std::env::var("XDG_ACTIVATION_TOKEN").ok()?)
    }

    fn new(token: &str) -> Option<Token> {
        let fits = (1..=MAX_TOKEN).contains(&token.len()) && !token.contains(char::is_control);
        fits.then(|| Token(token.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Not in the log
impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token")
    }
}

/// What a later launch asks of the running instance
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub launch: Launch,
    pub token: Option<Token>,
}

impl Asked {
    /// An instance that does not know the token's argument leaves it out
    fn from_args(args: &[String]) -> Asked {
        let token = args.iter().find_map(|a| a.strip_prefix(TOKEN_ARG));
        Asked { launch: Launch::from_args(args), token: token.and_then(Token::new) }
    }

    fn args(&self) -> Vec<String> {
        let token = self.token.iter().map(|t| format!("{TOKEN_ARG}{}", t.0));
        self.launch.args().iter().map(ToString::to_string).chain(token).collect()
    }
}

/// The identifier: [`IDENTIFIER_ENV`] when set, else [`IDENTIFIER`]
pub fn identifier() -> String {
    std::env::var(IDENTIFIER_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| IDENTIFIER.to_string())
}

/// An identifier usable in the name of a mutex, a pipe or a file
fn sanitized(identifier: &str) -> String {
    identifier.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect()
}

/// This launch's role
pub enum Instance {
    /// The running instance: keep it for the life of the process
    Primary(Primary),
    /// Another instance runs and has taken this launch's arguments (or did
    /// not answer in time): exit
    Secondary,
}

/// The running instance: holds the mutex and serves the pipe (or the
/// socket). Dropping it lets both go (before [`crate::recovery::relaunch_if_due`]).
pub struct Primary {
    launches: Option<mpsc::UnboundedReceiver<Asked>>,
    stop: Option<oneshot::Sender<()>>,
    listener: Option<std::thread::JoinHandle<()>>,
    _guard: Option<endpoint::Guard>,
}

impl Primary {
    /// What later launches ask to show, in order (once: the receiver is
    /// taken). Its `recv().await` works on any executor.
    pub fn launches(&mut self) -> Option<mpsc::UnboundedReceiver<Asked>> {
        self.launches.take()
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

/// Becomes the running instance, or forwards this process' arguments to
/// the running one ([`Instance::Secondary`]: exit then)
pub fn acquire(identifier: &str) -> Instance {
    let launch = Launch::from_args(std::env::args().skip(1));
    acquire_with(identifier, &Asked { launch, token: Token::of_this_launch() })
}

/// [`acquire`], forwarding `asked`
pub fn acquire_with(identifier: &str, asked: &Asked) -> Instance {
    let launch = asked.launch;
    let id = sanitized(identifier);
    let address = match endpoint::address(&id) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("single instance: no pipe name ({:?}); running without", e.kind());
            return Instance::Primary(Primary { launches: None, stop: None, listener: None, _guard: None });
        }
    };
    let deadline = Instant::now() + FIND_RUNNING;
    loop {
        match endpoint::acquire(&address) {
            Ok(Some(guard)) => return Instance::Primary(serve(guard, address)),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("single instance: no mutex ({e}); running without");
                return Instance::Primary(Primary { launches: None, stop: None, listener: None, _guard: None });
            }
        }
        match forward(&address, asked) {
            Ok(()) => {
                tracing::info!("another kikulink runs; {launch:?} forwarded to it");
                return Instance::Secondary;
            }
            // Starting (no pipe yet), busy, or exiting (the mutex goes next)
            Err(e) if endpoint::retry(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(e) => {
                tracing::warn!("another kikulink runs but did not take {launch:?} ({:?})", e.kind());
                return Instance::Secondary;
            }
        }
    }
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()
}

/// The running instance: the pipe served on a thread of its own
fn serve(guard: endpoint::Guard, address: endpoint::Address) -> Primary {
    let (tx, rx) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel();
    let (ready_tx, ready) = std::sync::mpsc::channel();
    let server = endpoint::server(&guard, address);
    let listener = std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || listen(server, &tx, stopped, &ready_tx))
        .inspect_err(|e| tracing::warn!("single instance: no listener thread ({e})"))
        .ok();
    if listener.is_some() {
        match ready.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("single instance: cannot serve the pipe ({:?})", e.kind()),
            Err(_) => tracing::warn!("single instance: the pipe did not come up"),
        }
    }
    Primary { launches: Some(rx), stop: Some(stop), listener, _guard: Some(guard) }
}

/// `ready` hears once whether the pipe is served
fn listen(
    server: std::io::Result<endpoint::Server>,
    tx: &mpsc::UnboundedSender<Asked>,
    stopped: oneshot::Receiver<()>,
    ready: &std::sync::mpsc::Sender<std::io::Result<()>>,
) {
    let started = server.and_then(|s| Ok((s, runtime()?)));
    let (server, rt) = match started {
        Ok(started) => started,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    rt.block_on(endpoint::listen(server, tx, stopped, ready));
}

/// Reads one forwarded launch (its arguments as a JSON array, one line)
/// and answers it
async fn take(mut pipe: impl AsyncRead + AsyncWrite + Unpin, tx: &mpsc::UnboundedSender<Asked>) {
    let mut message = Vec::new();
    let mut buf = [0u8; 512];
    while !message.contains(&b'\n') {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => message.extend_from_slice(&buf[..n]),
        }
        if message.len() > MAX_MESSAGE {
            return;
        }
    }
    let line = message.split(|b| *b == b'\n').next().unwrap_or_default();
    let Ok(args) = serde_json::from_slice::<Vec<String>>(line) else { return };
    let asked = Asked::from_args(&args);
    tracing::info!("another launch asks for {:?}", asked.launch);
    let _ = tx.send(asked);
    let _ = pipe.write_all(b"ok\n").await;
    let _ = pipe.flush().await;
}

/// Sends `asked` to the running instance over its pipe and waits for its
/// answer
fn forward(address: &endpoint::Address, asked: &Asked) -> std::io::Result<()> {
    runtime()?.block_on(async {
        let mut client = endpoint::open(address).await?;
        let mut message = serde_json::to_vec(&asked.args()).map_err(std::io::Error::other)?;
        message.push(b'\n');
        let exchange = async {
            client.write_all(&message).await?;
            client.flush().await?;
            let mut answer = [0u8; 3];
            client.read_exact(&mut answer).await?;
            if &answer == b"ok\n" { Ok(()) } else { Err(std::io::Error::other("unexpected answer")) }
        };
        tokio::time::timeout(FORWARD_TIMEOUT, exchange)
            .await
            .map_err(|_| std::io::Error::new(ErrorKind::TimedOut, "no answer"))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_from_their_arguments() {
        assert_eq!(Launch::from_args(Vec::<String>::new()), Launch::Main);
        assert_eq!(Launch::from_args(["--flyout"]), Launch::Flyout);
        assert_eq!(Launch::from_args(["--flyout", "--quick-settings"]), Launch::QuickSettings);
        assert_eq!(Launch::from_args(["--quick-settings", "--flyout"]), Launch::QuickSettings);
        assert_eq!(Launch::from_args(["--diagnostics"]), Launch::Diagnostics);
        assert_eq!(Launch::from_args(["--diagnostics", "--quick-settings"]), Launch::QuickSettings);
        assert_eq!(Launch::from_args(["--settings"]), Launch::Screen("settings"));
        assert_eq!(Launch::from_args(["--codecs"]), Launch::Screen("codecs"));
        assert_eq!(Launch::from_args(["--other"]), Launch::Main);
        for l in [
            Launch::Main,
            Launch::Flyout,
            Launch::QuickSettings,
            Launch::Diagnostics,
            Launch::Screen("settings"),
            Launch::Screen("codecs"),
            Launch::Screen("devices"),
            Launch::Screen("processes"),
            Launch::Adapter,
        ] {
            assert_eq!(Launch::from_args(l.args()), l);
        }
    }

    #[test]
    fn a_token_goes_with_the_launch() {
        let token = Token::new("a b\"c").unwrap();
        for launch in [Launch::Main, Launch::Flyout, Launch::QuickSettings] {
            for token in [None, Some(token.clone())] {
                let asked = Asked { launch, token };
                assert_eq!(Asked::from_args(&asked.args()), asked);
            }
        }
        // A window of an earlier version reads the same message
        let args = Asked { launch: Launch::Main, token: Some(token.clone()) }.args();
        assert_eq!(Launch::from_args(&args), Launch::Main);
        assert_eq!(format!("{token:?}"), "Token");
        for bad in ["", "a\nb", &"x".repeat(MAX_TOKEN + 1)] {
            assert_eq!(Token::new(bad), None);
        }
    }

    #[test]
    fn identifiers_fit_in_names() {
        assert_eq!(sanitized(IDENTIFIER), IDENTIFIER);
        assert_eq!(sanitized(r"dev\build one"), "dev_build_one");
    }

    /// A second launch forwards its arguments to the first and is told to
    /// exit; once the first has gone, the next launch runs itself
    #[test]
    fn a_second_launch_forwards_to_the_first() {
        let ask = |launch| Asked { launch, token: None };
        let id = format!("kikulink-test-ui-host-si-{}", std::process::id());
        let Instance::Primary(mut first) = acquire_with(&id, &ask(Launch::Main)) else {
            panic!("the first launch runs");
        };
        let mut launches = first.launches().expect("the receiver");
        assert!(first.launches().is_none(), "taken once");
        let id2 = id.clone();
        let flyout = Asked { launch: Launch::Flyout, token: Token::new("token") };
        let sent = flyout.clone();
        let second = std::thread::spawn(move || matches!(acquire_with(&id2, &sent), Instance::Secondary));
        assert!(second.join().unwrap(), "the second launch exits");
        assert_eq!(launches.blocking_recv(), Some(flyout));
        let id3 = id.clone();
        let third =
            std::thread::spawn(move || matches!(acquire_with(&id3, &ask(Launch::QuickSettings)), Instance::Secondary));
        assert!(third.join().unwrap());
        assert_eq!(launches.blocking_recv(), Some(ask(Launch::QuickSettings)));
        drop(first);
        assert!(matches!(acquire_with(&id, &ask(Launch::Main)), Instance::Primary(_)), "the first has gone");
    }
}
