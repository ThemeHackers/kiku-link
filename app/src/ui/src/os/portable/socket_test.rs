//! The window against a core on a socket, without a screen: the main window
//! on GPUI's test platform, the real connection of ui-host, and a core that
//! only greets, sends its state and records what it is asked.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, TestAppContext};
use ipc::{ClientMessage, read_frame, write_frame};
use serde_json::{Value, json};
use tokio::net::UnixListener;

use crate::core::Core;
use crate::shell::MainWindow;
use crate::testing::{device, snapshot};

/// The methods asked for so far
type Asked = Arc<Mutex<Vec<String>>>;

/// Serves one window at `socket` until it goes away
async fn serve(socket: PathBuf, state: Value, asked: Asked) {
    let (listener, file) = ipc::socket::bind(&socket).unwrap();
    let listener = UnixListener::from_std(listener).unwrap();
    let mut client = ipc::socket::accept(&listener, file.owner()).await.unwrap();
    let hello = read_frame::<_, ClientMessage>(&mut client).await.unwrap();
    assert!(matches!(hello, Some(ClientMessage::Hello { .. })), "{hello:?}");
    write_frame(&mut client, &json!({ "type": "welcome", "protocol": 1, "server": "test" })).await.unwrap();
    write_frame(&mut client, &json!({ "type": "snapshot", "rev": 1, "state": state })).await.unwrap();
    while let Ok(Some(request)) = read_frame::<_, Value>(&mut client).await {
        asked.lock().unwrap().push(request["method"].as_str().unwrap_or_default().to_owned());
        let answer = json!({ "type": "response", "id": request["id"],
            "error": { "code": "test.unanswered", "message": { "key": "", "args": [] } } });
        if write_frame(&mut client, &answer).await.is_err() {
            break;
        }
    }
}

#[gpui_kit::test]
fn the_window_shows_the_state_of_a_core_on_a_socket(cx: &mut TestAppContext) {
    // In /tmp: macOS' own temporary folder has a long path
    let dir = PathBuf::from(format!("/tmp/bc-ui-socket-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let socket = dir.join("run").join("core-test.sock");
    let asked = Asked::default();
    let mut state = snapshot();
    state["devices"] = json!([device("00:A2:D0:00:00:02", "Test Headphones")]);
    std::thread::spawn({
        let (socket, asked) = (socket.clone(), asked.clone());
        move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(serve(socket, state, asked));
        }
    });

    // As main.rs starts, but for the socket's place
    let (host, mut events) = ui_host::connection::start_at(socket);
    let core = cx.update(|cx| {
        gpui_kit::init(cx);
        let core = cx.new(|_| Core::new(Arc::new(crate::host::Connection(host.clone()))));
        crate::app::init(core.clone(), cx);
        crate::host::init(Some(host), cx);
        crate::theme::apply(crate::theme::ThemeSetting::Light, cx);
        gpui_kit::open_window(Default::default(), cx, |window, cx| cx.new(|cx| MainWindow::new(window, cx)))
            .expect("the main window opens");
        core
    });

    // The connection runs on threads of its own, so in real time
    let limit = Instant::now() + Duration::from_secs(20);
    let subscribed = || asked.lock().unwrap().iter().any(|m| m == "diag.subscribe");
    while !(core.read_with(cx, |core, _| core.ready()) && subscribed()) {
        assert!(Instant::now() < limit, "not connected; asked for {:?}", asked.lock().unwrap());
        while let Ok(event) = events.try_recv() {
            cx.update(|cx| crate::on_host_event(event, cx));
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    core.read_with(cx, |core, _| {
        let devices = &core.snap().expect("the state").devices;
        assert_eq!(devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Test Headphones"]);
    });
    let _ = std::fs::remove_dir_all(&dir);
}
