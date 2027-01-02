//! The screens of the main window, one module each, and the pieces around
//! them (status.rs: what the navigation and the top of every screen show).

pub mod about;
pub mod adapter;
pub mod auracast;
pub mod auracast_mixer;
pub mod chip_tools;
pub mod codec_test;
pub mod codecs;
pub mod developer;
pub mod devices;
pub mod diagnostics;
// Only Windows has the flyout (os/windows/flyout_window.rs)
#[cfg_attr(not(windows), allow(dead_code))]
pub mod flyout;
pub mod gaia;
pub mod hid_enable_dialog;
pub mod hid_host;
pub mod home;
pub mod le_sink;
pub mod measure;
pub mod mixer;
pub mod more_headphones;
pub mod own_driver_dialog;
pub mod pc_link;
pub mod processes;
pub mod rate_test;
pub mod receiver_test;
pub mod service_addon;
pub mod settings;
pub mod setup;
pub mod shared_radio;
pub mod shortcut_keys;
pub mod sink;
pub mod status;
pub mod tws;
pub mod verify;

use gpui_kit::{AnyView, App, AppContext as _, Window};

use crate::app::RouteName;

/// Makes the screen of `name`
pub fn open(name: RouteName, window: &mut Window, cx: &mut App) -> AnyView {
    match name {
        // Setup never reaches open() (the shell redirects it to
        // Settings); it shares the arm so every route has a screen
        RouteName::Settings | RouteName::Setup => cx.new(|cx| settings::Settings::new(window, cx)).into(),
        RouteName::Adapter => cx.new(|cx| adapter::Adapter::new(window, cx)).into(),
        RouteName::Developer => cx.new(|cx| developer::Developer::new(window, cx)).into(),
        RouteName::Tools => cx.new(|cx| developer::Developer::tools_page(window, cx)).into(),
        RouteName::About => cx.new(|cx| about::About::new(window, cx)).into(),
        RouteName::Mixer => cx.new(|cx| mixer::Mixer::new(window, cx)).into(),
        RouteName::Diagnostics => cx.new(|cx| diagnostics::Diagnostics::new(window, cx)).into(),
        RouteName::Processes => cx.new(|cx| processes::Processes::new(window, cx)).into(),
        RouteName::Home => cx.new(|cx| home::Home::new(window, cx)).into(),
        RouteName::Devices => cx.new(|cx| devices::Devices::new(window, cx)).into(),
        RouteName::Codecs => cx.new(|cx| codecs::Codecs::new(window, cx)).into(),
    }
}
