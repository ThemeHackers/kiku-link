//! The island process' own slice of the UI theme: the embedded font and the
//! one text size its page uses. The island is solid black in every theme
//! (its own look, like the Dynamic Island's), so no palette lives here.

use std::borrow::Cow;

use gpui_kit::{App, Pixels, px};

/// Text size of the island page's base text (the UI's FS_SMALL)
pub const FS_SMALL: Pixels = px(13.);

/// Embedded Google Sans variable font (includes Google Sans Thai, SIL OFL 1.1),
/// the same file the window process embeds (app/src/ui/resources/fonts)
const GOOGLE_SANS_FONT: &[u8] = include_bytes!("../../ui/resources/fonts/GoogleSans.ttf");

/// The island's font: embedded Google Sans (includes Google Sans Thai);
/// DirectWrite falls back to Windows' system UI fonts for scripts not covered
pub const FONT: &str = "Google Sans";

/// Registers the embedded font with GPUI's text system once at start-up
pub fn register_fonts(cx: &App) {
    if let Err(err) = cx.text_system().add_fonts(vec![Cow::Borrowed(GOOGLE_SANS_FONT)]) {
        tracing::warn!("[island] failed to register embedded Google Sans font: {err:#}");
    }
}
