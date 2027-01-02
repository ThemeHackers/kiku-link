//! Appearance and colours: classic Windows 11 or Liquid Glass (Acrylic / Mica,
//! Neutral / Deep Ocean / Neon Cyan), in light, dark, or system mode.
//!
//! [`Palette`] is what the screens draw with (`cx.palette()`); the component
//! library's own theme is set from it, so its controls match.

use std::borrow::Cow;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, Background, BoxShadow, Global, Hsla, Pixels, Rgba, SharedString, WindowAppearance, linear_color_stop,
    linear_gradient, point, px, rgb, rgba,
};

/// Text sizes: hints, the body (the component library's controls take it
/// too), card titles, section titles, the page's title
pub const FS_SMALL: Pixels = px(13.);
pub const FS_BODY: Pixels = px(15.);
pub const FS_LARGE: Pixels = px(17.);
pub const FS_TITLE: Pixels = px(21.);
pub const FS_PAGE: Pixels = px(26.);

/// Spacing (the 4 px grid: --s1 .. --s8)
pub const S1: Pixels = px(4.);
pub const S2: Pixels = px(8.);
pub const S3: Pixels = px(12.);
pub const S4: Pixels = px(16.);
pub const S5: Pixels = px(20.);
pub const S6: Pixels = px(24.);
pub const S8: Pixels = px(32.);

/// Corner radius defaults (classic Windows 11); dynamic glass radii live on [`Palette`]
pub const RADIUS: Pixels = px(4.);
pub const RADIUS_CARD: Pixels = px(8.);
pub const RADIUS_GLASS: Pixels = px(10.);
pub const RADIUS_CARD_GLASS: Pixels = px(16.);

/// Embedded Google Sans variable font (includes Google Sans Thai, SIL OFL 1.1)
const GOOGLE_SANS_FONT: &[u8] = include_bytes!("../resources/fonts/GoogleSans.ttf");

/// The UI font: embedded Google Sans (includes Google Sans Thai); DirectWrite
/// falls back to Windows' system UI fonts for scripts not covered (e.g. CJK)
pub const FONT: &str = "Google Sans";
pub const FONT_DISPLAY: &str = "Google Sans";
pub const FONT_MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "linux") {
    "DejaVu Sans Mono"
} else {
    "Cascadia Mono"
};

/// Registers the embedded UI font with GPUI's text system once at start-up
pub fn register_fonts(cx: &App) {
    if let Err(err) = cx.text_system().add_fonts(vec![Cow::Borrowed(GOOGLE_SANS_FONT)]) {
        tracing::warn!("failed to register embedded Google Sans font: {err:#}");
    }
}

/// Overall visual style of the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiStyle {
    Classic,
    #[default]
    Glass,
}

impl UiStyle {
    pub fn parse(s: &str) -> Self {
        match s {
            "classic" => Self::Classic,
            _ => Self::Glass,
        }
    }
}

/// DWM window backdrop material used in Liquid Glass mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlassBackdrop {
    #[default]
    Acrylic,
    Mica,
}

impl GlassBackdrop {
    pub fn parse(s: &str) -> Self {
        match s {
            "mica" => Self::Mica,
            _ => Self::Acrylic,
        }
    }
}

/// Glass colour tint preset used in Liquid Glass mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlassTone {
    #[default]
    Neutral,
    Ocean,
    Cyan,
}

impl GlassTone {
    pub fn parse(s: &str) -> Self {
        match s {
            "ocean" => Self::Ocean,
            "cyan" => Self::Cyan,
            _ => Self::Neutral,
        }
    }
}

/// Combined UI appearance settings tracked globally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    pub theme: ThemeSetting,
    pub style: UiStyle,
    pub backdrop: GlassBackdrop,
    pub tone: GlassTone,
    /// Window opacity in Liquid Glass mode, percent: 100 is solid
    pub opacity: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeSetting::System,
            style: UiStyle::Glass,
            backdrop: GlassBackdrop::Acrylic,
            tone: GlassTone::Neutral,
            opacity: 100,
        }
    }
}

/// The colours and geometry of the screens
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub glass: bool,
    pub style: UiStyle,
    pub backdrop: GlassBackdrop,
    pub tone: GlassTone,
    pub radius: Pixels,
    pub radius_card: Pixels,
    pub bg: Hsla,
    pub bg_nav: Hsla,
    pub surface: Hsla,
    pub surface_top: Hsla,
    pub surface_bottom: Hsla,
    pub card_floating: Hsla,
    pub surface_2: Hsla,
    pub surface_3: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub glass_rim: Hsla,
    pub shadow_color: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub text_3: Hsla,
    pub strong_bg: Hsla,
    pub strong_fg: Hsla,
    /// Windows' accent colour for fills, and the text on it
    pub accent_fill: Hsla,
    pub on_accent: Hsla,
    pub disabled_text: Hsla,
    pub good: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    /// The status colours as text (darker on light)
    pub good_text: Hsla,
    pub warn_text: Hsla,
    pub bad_text: Hsla,
    /// The status colours as borders
    pub good_line: Hsla,
    pub warn_line: Hsla,
    pub bad_line: Hsla,
    pub focus: Hsla,
    pub overlay: Hsla,
    pub chart_1: Hsla,
    pub chart_2: Hsla,
}

impl Global for Palette {}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

/// "#rrggbb" -> the colour
fn parse_hex(s: &str) -> Option<Hsla> {
    let v = u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?;
    (s.len() == 7).then(|| hex(v))
}

struct GlassTokens {
    bg_hex: u32,
    nav_hex: u32,
    surface_hex: u32,
    surface_top_hex: u32,
    surface_bottom_hex: u32,
    floating_hex: u32,
    tint_hex: u32,
    border_hex: u32,
    border_strong_hex: u32,
    rim_hex: u32,
    shadow_hex: u32,
    text_hex: u32,
    text_2_hex: u32,
    text_3_hex: u32,
    accent_override: Option<(Hsla, Hsla)>,
    chart_1: u32,
    chart_2: u32,
}

fn glass_tokens(dark: bool, tone: GlassTone) -> GlassTokens {
    match (dark, tone) {
        (true, GlassTone::Neutral) => GlassTokens {
            bg_hex: 0x12151a,
            nav_hex: 0x0d1015,
            surface_hex: 0x252b36,
            surface_top_hex: 0x363e4d,
            surface_bottom_hex: 0x1c212b,
            floating_hex: 0x1b2029,
            tint_hex: 0xffffff,
            border_hex: 0xffffff,
            border_strong_hex: 0xffffff,
            rim_hex: 0xffffff,
            shadow_hex: 0x000000,
            text_hex: 0xffffff,
            text_2_hex: 0xd1d5db,
            text_3_hex: 0x9ca3af,
            accent_override: None,
            chart_1: 0x4f8cff,
            chart_2: 0x8b5cf6,
        },
        (true, GlassTone::Ocean) => GlassTokens {
            bg_hex: 0x071426,
            nav_hex: 0x050f1e,
            surface_hex: 0x102849,
            surface_top_hex: 0x1c4274,
            surface_bottom_hex: 0x0b1e38,
            floating_hex: 0x0b1b33,
            tint_hex: 0x60a5fa,
            border_hex: 0x93c5fd,
            border_strong_hex: 0x93c5fd,
            rim_hex: 0xbfdbfe,
            shadow_hex: 0x020814,
            text_hex: 0xf8fafc,
            text_2_hex: 0xcbd5e1,
            text_3_hex: 0x94a3b8,
            accent_override: Some((hex(0x38bdf8), hex(0x041220))),
            chart_1: 0x38bdf8,
            chart_2: 0x818cf8,
        },
        (true, GlassTone::Cyan) => GlassTokens {
            bg_hex: 0x041319,
            nav_hex: 0x030e14,
            surface_hex: 0x082935,
            surface_top_hex: 0x0f4455,
            surface_bottom_hex: 0x061f29,
            floating_hex: 0x061c24,
            tint_hex: 0x22d3ee,
            border_hex: 0x22d3ee,
            border_strong_hex: 0x67e8f9,
            rim_hex: 0x67e8f9,
            shadow_hex: 0x010c10,
            text_hex: 0xf0fdff,
            text_2_hex: 0xcbeaf0,
            text_3_hex: 0x8dbec9,
            accent_override: Some((hex(0x00f2fe), hex(0x03151c))),
            chart_1: 0x00f2fe,
            chart_2: 0x38bdf8,
        },
        (false, GlassTone::Neutral) => GlassTokens {
            bg_hex: 0xeef2f7,
            nav_hex: 0xe4eaf2,
            surface_hex: 0xffffff,
            surface_top_hex: 0xffffff,
            surface_bottom_hex: 0xf1f5f9,
            floating_hex: 0xffffff,
            tint_hex: 0x0f172a,
            border_hex: 0x0f172a,
            border_strong_hex: 0x0f172a,
            rim_hex: 0xffffff,
            shadow_hex: 0x0f172a,
            text_hex: 0x111827,
            text_2_hex: 0x374151,
            text_3_hex: 0x4b5563,
            accent_override: None,
            chart_1: 0x2563eb,
            chart_2: 0x7c3aed,
        },
        (false, GlassTone::Ocean) => GlassTokens {
            bg_hex: 0xdceaff,
            nav_hex: 0xcde0fc,
            surface_hex: 0xf0f7ff,
            surface_top_hex: 0xffffff,
            surface_bottom_hex: 0xdbeafe,
            floating_hex: 0xf4f9ff,
            tint_hex: 0x1d4ed8,
            border_hex: 0x1e40af,
            border_strong_hex: 0x2563eb,
            rim_hex: 0xffffff,
            shadow_hex: 0x0f294d,
            text_hex: 0x0f172a,
            text_2_hex: 0x1e3a5f,
            text_3_hex: 0x3b5578,
            accent_override: Some((hex(0x0284c7), hex(0xffffff))),
            chart_1: 0x0284c7,
            chart_2: 0x4f46e5,
        },
        (false, GlassTone::Cyan) => GlassTokens {
            bg_hex: 0xd2f7fc,
            nav_hex: 0xc2eff7,
            surface_hex: 0xecfeff,
            surface_top_hex: 0xffffff,
            surface_bottom_hex: 0xcffafe,
            floating_hex: 0xf2feff,
            tint_hex: 0x0891b2,
            border_hex: 0x0e7490,
            border_strong_hex: 0x06b6d4,
            rim_hex: 0xffffff,
            shadow_hex: 0x083344,
            text_hex: 0x082f3a,
            text_2_hex: 0x155e75,
            text_3_hex: 0x277087,
            accent_override: Some((hex(0x0891b2), hex(0xffffff))),
            chart_1: 0x0891b2,
            chart_2: 0x0284c7,
        },
    }
}

impl Palette {
    #[cfg(test)]
    pub fn new(dark: bool, accent: Option<Hsla>) -> Palette {
        Self::for_appearance(dark, accent, UiStyle::Classic, GlassBackdrop::Acrylic, GlassTone::Neutral, true, 100)
    }

    pub fn for_appearance(
        dark: bool,
        accent: Option<Hsla>,
        style: UiStyle,
        backdrop: GlassBackdrop,
        tone: GlassTone,
        translucent_window: bool,
        opacity: u8,
    ) -> Palette {
        let good = hex(0x34d399);
        let warn = hex(0xfbbf24);
        let bad = hex(0xf87171);
        if style == UiStyle::Classic {
            if dark {
                let surface = hex(0x2b2b2b);
                return Palette {
                    dark,
                    glass: false,
                    style,
                    backdrop,
                    tone,
                    radius: RADIUS,
                    radius_card: RADIUS_CARD,
                    bg: hex(0x202020),
                    bg_nav: hex(0x202020),
                    surface,
                    surface_top: surface,
                    surface_bottom: surface,
                    card_floating: surface,
                    surface_2: hex(0x343434),
                    surface_3: hex(0x3d3d3d),
                    border: hex(0x383838),
                    border_strong: hex(0x4a4a4a),
                    glass_rim: gpui_kit::transparent_black(),
                    shadow_color: gpui_kit::transparent_black(),
                    text: hex(0xffffff),
                    text_2: hex(0xc5c5c5),
                    text_3: hex(0x9a9a9a),
                    strong_bg: hex(0xffffff),
                    strong_fg: hex(0x202020),
                    accent_fill: accent.unwrap_or(hex(0x60cdff)),
                    on_accent: hex(0x000000),
                    disabled_text: rgba(0xffffff5c).into(),
                    good,
                    warn,
                    bad,
                    good_text: good,
                    warn_text: warn,
                    bad_text: bad,
                    good_line: alpha(good, 0.55),
                    warn_line: alpha(warn, 0.55),
                    bad_line: alpha(bad, 0.55),
                    focus: hex(0xffffff),
                    overlay: rgba(0x0000008c).into(),
                    chart_1: hex(0x4f8cff),
                    chart_2: hex(0x8b5cf6),
                };
            }
            let (good_text, warn_text, bad_text) = (hex(0x047857), hex(0x92400e), hex(0xb91c1c));
            let surface = hex(0xfbfbfb);
            return Palette {
                dark,
                glass: false,
                style,
                backdrop,
                tone,
                radius: RADIUS,
                radius_card: RADIUS_CARD,
                bg: hex(0xf3f3f3),
                bg_nav: hex(0xf3f3f3),
                surface,
                surface_top: surface,
                surface_bottom: surface,
                card_floating: surface,
                surface_2: hex(0xececec),
                surface_3: hex(0xe2e2e2),
                border: hex(0xe5e5e5),
                border_strong: hex(0xcccccc),
                glass_rim: gpui_kit::transparent_black(),
                shadow_color: gpui_kit::transparent_black(),
                text: hex(0x1b1b1b),
                text_2: hex(0x5c5c5c),
                text_3: hex(0x6b6b6b),
                strong_bg: hex(0x1b1b1b),
                strong_fg: hex(0xffffff),
                accent_fill: accent.unwrap_or(hex(0x005fb8)),
                on_accent: hex(0xffffff),
                disabled_text: rgba(0x0000005c).into(),
                good,
                warn,
                bad,
                good_text,
                warn_text,
                bad_text,
                good_line: good_text,
                warn_line: warn_text,
                bad_line: bad_text,
                focus: hex(0x1b1b1b),
                overlay: Rgba { r: 20. / 255., g: 22. / 255., b: 28. / 255., a: 0.35 }.into(),
                chart_1: hex(0x4f8cff),
                chart_2: hex(0x8b5cf6),
            };
        }

        // Liquid Glass palette
        let gt = glass_tokens(dark, tone);
        let (bg_a, nav_a) = if !translucent_window {
            (1.0, 0.94)
        } else {
            match (dark, backdrop, tone) {
                (true, GlassBackdrop::Acrylic, GlassTone::Neutral) => (0.62, 0.50),
                (true, GlassBackdrop::Acrylic, _) => (0.68, 0.56),
                (true, GlassBackdrop::Mica, GlassTone::Neutral) => (0.36, 0.28),
                (true, GlassBackdrop::Mica, _) => (0.48, 0.40),
                (false, GlassBackdrop::Acrylic, _) => (0.72, 0.62),
                (false, GlassBackdrop::Mica, GlassTone::Neutral) => (0.42, 0.34),
                (false, GlassBackdrop::Mica, _) => (0.50, 0.42),
            }
        };
        let (surf_a, top_a, bot_a, float_a) = if dark { (0.56, 0.62, 0.50, 0.92) } else { (0.72, 0.86, 0.66, 0.94) };
        // The opacity setting: 100% is solid, lower lets the desktop through
        let lift = f32::from(opacity.min(100)) / 100.;
        let veil = |a: f32| a + (1. - a) * lift;
        let (bg_a, nav_a) = if translucent_window { (veil(bg_a), veil(nav_a)) } else { (1.0, 1.0) };
        let (surf_a, top_a, bot_a, float_a) = (veil(surf_a), veil(top_a), veil(bot_a), veil(float_a));
        let (s2_a, s3_a) = match (dark, tone) {
            (true, GlassTone::Neutral) => (0.11, 0.18),
            (true, _) => (0.15, 0.24),
            (false, GlassTone::Neutral) => (0.06, 0.11),
            (false, _) => (0.10, 0.17),
        };
        let (b_a, bs_a, rim_a, sh_a) = match (dark, tone) {
            (true, GlassTone::Neutral) => (0.15, 0.28, 0.22, 0.36),
            (true, GlassTone::Ocean) => (0.22, 0.38, 0.28, 0.44),
            (true, GlassTone::Cyan) => (0.28, 0.46, 0.34, 0.46),
            (false, GlassTone::Neutral) => (0.11, 0.22, 0.90, 0.09),
            (false, GlassTone::Ocean) => (0.15, 0.32, 0.92, 0.11),
            (false, GlassTone::Cyan) => (0.18, 0.38, 0.92, 0.11),
        };
        let default_accent = if dark { hex(0x60cdff) } else { hex(0x005fb8) };
        let default_on_accent = if dark { hex(0x000000) } else { hex(0xffffff) };
        let (accent_fill, on_accent) =
            gt.accent_override.unwrap_or((accent.unwrap_or(default_accent), default_on_accent));
        let (good_text, warn_text, bad_text, good_line, warn_line, bad_line) = if dark {
            (good, warn, bad, alpha(good, 0.58), alpha(warn, 0.58), alpha(bad, 0.58))
        } else {
            let (gt_c, wt_c, bt_c) = (hex(0x047857), hex(0x92400e), hex(0xb91c1c));
            (gt_c, wt_c, bt_c, gt_c, wt_c, bt_c)
        };
        Palette {
            dark,
            glass: true,
            style,
            backdrop,
            tone,
            radius: RADIUS_GLASS,
            radius_card: RADIUS_CARD_GLASS,
            bg: alpha(hex(gt.bg_hex), bg_a),
            bg_nav: alpha(hex(gt.nav_hex), nav_a),
            surface: alpha(hex(gt.surface_hex), surf_a),
            surface_top: alpha(hex(gt.surface_top_hex), top_a),
            surface_bottom: alpha(hex(gt.surface_bottom_hex), bot_a),
            card_floating: alpha(hex(gt.floating_hex), float_a),
            surface_2: alpha(hex(gt.tint_hex), s2_a),
            surface_3: alpha(hex(gt.tint_hex), s3_a),
            border: alpha(hex(gt.border_hex), b_a),
            border_strong: alpha(hex(gt.border_strong_hex), bs_a),
            glass_rim: alpha(hex(gt.rim_hex), rim_a),
            shadow_color: alpha(hex(gt.shadow_hex), sh_a),
            text: hex(gt.text_hex),
            text_2: hex(gt.text_2_hex),
            text_3: hex(gt.text_3_hex),
            strong_bg: if dark { hex(0xffffff) } else { hex(gt.text_hex) },
            strong_fg: if dark { hex(0x111827) } else { hex(0xffffff) },
            accent_fill,
            on_accent,
            disabled_text: if dark { rgba(0xffffff62).into() } else { rgba(0x00000062).into() },
            good,
            warn,
            bad,
            good_text,
            warn_text,
            bad_text,
            good_line,
            warn_line,
            bad_line,
            focus: if dark { accent_fill } else { hex(gt.text_hex) },
            overlay: if dark {
                rgba(0x04081296).into()
            } else {
                Rgba { r: 15. / 255., g: 23. / 255., b: 42. / 255., a: 0.32 }.into()
            },
            chart_1: hex(gt.chart_1),
            chart_2: hex(gt.chart_2),
        }
    }
}

/// Card surface fill: vertical specular glass gradient in Liquid Glass mode,
/// flat surface colour in Classic mode.
pub fn card_fill(p: &Palette) -> Background {
    if p.glass {
        linear_gradient(180., linear_color_stop(p.surface_top, 0.), linear_color_stop(p.surface_bottom, 1.))
    } else {
        p.surface.into()
    }
}

/// Top inner specular highlight + soft ambient elevation shadow for Glass cards.
pub fn card_shadows(p: &Palette) -> Vec<BoxShadow> {
    if !p.glass {
        return Vec::new();
    }
    vec![
        BoxShadow {
            color: p.glass_rim,
            offset: point(px(0.), px(1.)),
            blur_radius: px(1.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: p.shadow_color,
            offset: point(px(0.), px(6.)),
            blur_radius: px(18.),
            spread_radius: px(-4.),
            inset: false,
        },
    ]
}

/// Soft elevation shadow for floating toasts and flyout actions.
pub fn floating_shadows(p: &Palette) -> Vec<BoxShadow> {
    if !p.glass {
        return Vec::new();
    }
    vec![
        BoxShadow {
            color: p.glass_rim,
            offset: point(px(0.), px(1.)),
            blur_radius: px(1.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: p.shadow_color,
            offset: point(px(0.), px(8.)),
            blur_radius: px(22.),
            spread_radius: px(-3.),
            inset: false,
        },
    ]
}

/// `cx.palette()`
pub trait ActivePalette {
    fn palette(&self) -> &Palette;
}

impl ActivePalette for App {
    fn palette(&self) -> &Palette {
        self.global::<Palette>()
    }
}

/// Mixes `over` onto `base` (0.0 = base, 1.0 = over), for hover and pressed fills
pub fn mix(base: Hsla, over: Hsla, amount: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (base.into(), over.into());
    let m = |x: f32, y: f32| x + (y - x) * amount;
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }.into()
}

/// The theme setting as saved: anything but "light" and "system" is dark,
/// as v1 read it (v1 files may say e.g. "white")
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSetting {
    Dark,
    Light,
    System,
}

impl ThemeSetting {
    pub fn parse(s: &str) -> ThemeSetting {
        match s {
            "light" => ThemeSetting::Light,
            "system" => ThemeSetting::System,
            _ => ThemeSetting::Dark,
        }
    }
}

/// The setting in force, kept so that a change of Windows' own theme or
/// accent applies again
struct Current(Appearance);
impl Global for Current {}

/// Current active appearance configuration (or default if not set yet).
pub fn current_appearance(cx: &App) -> Appearance {
    cx.try_global::<Current>().map_or_else(Appearance::default, |c| c.0)
}

/// Applies the theme setting while keeping the active style/backdrop/tone.
#[cfg(test)]
pub fn apply(setting: ThemeSetting, cx: &mut App) {
    let mut app = current_appearance(cx);
    app.theme = setting;
    apply_appearance(app, cx);
}

/// Applies the full appearance configuration (theme + style + backdrop + tone).
pub fn apply_appearance(appearance: Appearance, cx: &mut App) {
    cx.set_global(Current(appearance));
    refresh(cx);
}

/// Reads Windows' theme, transparency setting and accent again: when the window
/// gets the focus, so a change in Windows Settings shows, and when Windows
/// says its theme changed
pub fn refresh(cx: &mut App) {
    let appearance = current_appearance(cx);
    let dark = match appearance.theme {
        ThemeSetting::Dark => true,
        ThemeSetting::Light => false,
        ThemeSetting::System => {
            matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
        }
    };
    // Tests keep to the default accent and opaque canvas: no OS queries.
    let (accent, translucent) = if cfg!(test) {
        (None, false)
    } else {
        (
            crate::system::accent_colors().and_then(|a| parse_hex(if dark { &a.dark } else { &a.light })),
            crate::windows::glass_backdrop_available(appearance.backdrop),
        )
    };
    let palette = Palette::for_appearance(
        dark,
        accent,
        appearance.style,
        appearance.backdrop,
        appearance.tone,
        translucent,
        appearance.opacity,
    );
    if cx.try_global::<Palette>() == Some(&palette) {
        crate::windows::apply_theme(cx);
        return;
    }
    cx.set_global(palette);
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |t| style_components(t, &palette));
    crate::windows::apply_theme(cx);
}

/// The component library's controls in the screens' colours and shapes
fn style_components(t: &mut Theme, p: &Palette) {
    t.font_family = SharedString::new_static(FONT);
    t.font_size = FS_BODY;
    t.mono_font_family = SharedString::new_static(FONT_MONO);
    t.mono_font_size = px(13.);
    t.radius = p.radius;
    t.radius_lg = p.radius_card;
    t.shadow = p.glass;

    let c = &mut t.colors;
    c.background = p.bg;
    c.foreground = p.text;
    c.border = p.border;
    c.muted = p.surface_2;
    c.muted_foreground = p.text_2;
    c.ring = p.focus;
    c.caret = p.text;
    c.selection = alpha(p.accent_fill, 0.35);
    c.overlay = p.overlay;

    // The accent: primary buttons, switches, sliders, what is selected
    c.primary = p.accent_fill;
    c.primary_hover = mix(p.accent_fill, p.bg, 0.10);
    c.primary_active = mix(p.accent_fill, p.bg, 0.20);
    c.primary_foreground = p.on_accent;
    c.button_primary = p.accent_fill;
    c.button_primary_hover = c.primary_hover;
    c.button_primary_active = c.primary_active;
    c.button_primary_foreground = p.on_accent;
    // Off: a grey track the thumb stands out on, as Windows' own
    c.switch = p.text_3;
    c.slider_bar = p.accent_fill;
    c.slider_thumb = p.accent_fill;
    c.progress_bar = p.accent_fill;
    c.link = p.accent_fill;
    c.link_hover = p.accent_fill;
    c.link_active = p.accent_fill;

    // Windows' standard button / translucent glass button
    c.secondary = p.surface_2;
    c.secondary_hover = p.surface_3;
    c.secondary_active = mix(p.surface_3, p.bg, 0.4);
    c.secondary_foreground = p.text;
    c.button = p.surface_2;
    c.button_hover = p.surface_3;
    c.button_active = mix(p.surface_3, p.bg, 0.4);
    c.button_foreground = p.text;
    c.button_secondary = p.surface_2;
    c.button_secondary_hover = p.surface_3;
    c.button_secondary_active = mix(p.surface_3, p.bg, 0.4);
    c.button_secondary_foreground = p.text;
    c.accent = p.surface_3;
    c.accent_foreground = p.text;

    c.danger = p.bad;
    c.danger_hover = mix(p.bad, p.bg, 0.10);
    c.danger_active = mix(p.bad, p.bg, 0.20);
    c.danger_foreground = hex(0x000000);
    c.button_danger = p.bad;
    c.button_danger_hover = c.danger_hover;
    c.button_danger_active = c.danger_active;
    c.button_danger_foreground = hex(0x000000);
    c.success = p.good;
    c.warning = p.warn;

    c.input = p.border_strong;
    c.popover = p.card_floating;
    c.popover_foreground = p.text;
    c.list = p.card_floating;
    c.list_hover = p.surface_2;
    c.list_active = p.surface_3;
    c.group_box = p.surface;
    c.group_box_foreground = p.text;
    c.sidebar = p.bg_nav;
    c.sidebar_foreground = p.text;
    c.sidebar_border = p.border;
    c.sidebar_accent = p.surface_2;
    c.sidebar_accent_foreground = p.text;
    c.tab = gpui_kit::transparent_black();
    c.tab_bar = gpui_kit::transparent_black();
    // The segmented choice: a glass well in glass mode, window grey in classic
    c.tab_bar_segmented = if p.glass {
        p.surface_2
    } else if p.dark {
        hex(0x161616)
    } else {
        p.surface_3
    };
    c.tab_active = if p.glass { p.surface } else { p.surface_2 };
    c.tab_active_foreground = p.text;
    c.tab_foreground = p.text_2;
    c.title_bar = p.bg_nav;
    c.title_bar_border = p.border;
    c.scrollbar = gpui_kit::transparent_black();
    c.scrollbar_thumb = p.border_strong;
    c.scrollbar_thumb_hover = p.text_3;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_google_sans_font_is_valid_ttf() {
        assert_eq!(FONT, "Google Sans");
        assert_eq!(FONT_DISPLAY, "Google Sans");
        // TrueType sfnt version 1.0 (0x00010000)
        assert!(GOOGLE_SANS_FONT.starts_with(&[0x00, 0x01, 0x00, 0x00]));
    }

    #[test]
    fn glass_and_classic_palettes_shape_and_tones_differ() {
        let classic = Palette::new(true, None);
        assert!(!classic.glass);
        assert_eq!(classic.radius, RADIUS);
        assert_eq!(classic.radius_card, RADIUS_CARD);
        assert_eq!(classic.bg.a, 1.0);

        let acrylic_neutral =
            Palette::for_appearance(true, None, UiStyle::Glass, GlassBackdrop::Acrylic, GlassTone::Neutral, true, 100);
        let mica_ocean =
            Palette::for_appearance(true, None, UiStyle::Glass, GlassBackdrop::Mica, GlassTone::Ocean, true, 60);
        let acrylic_cyan_light =
            Palette::for_appearance(false, None, UiStyle::Glass, GlassBackdrop::Acrylic, GlassTone::Cyan, true, 100);
        let opaque_fallback =
            Palette::for_appearance(true, None, UiStyle::Glass, GlassBackdrop::Acrylic, GlassTone::Ocean, false, 40);

        assert!(acrylic_neutral.glass);
        assert_eq!(acrylic_neutral.radius, RADIUS_GLASS);
        assert_eq!(acrylic_neutral.radius_card, RADIUS_CARD_GLASS);
        // 100% is solid: the default glass is readable over any backdrop
        assert_eq!(acrylic_neutral.bg.a, 1.0);
        assert_eq!(acrylic_neutral.surface.a, 1.0);
        assert!(mica_ocean.bg.a < acrylic_neutral.bg.a);
        assert!(mica_ocean.surface.a < 1.0);
        assert_ne!(acrylic_neutral.accent_fill, mica_ocean.accent_fill);
        assert_ne!(mica_ocean.accent_fill, acrylic_cyan_light.accent_fill);
        // Without a translucent window the canvas stays opaque
        assert_eq!(opaque_fallback.bg.a, 1.0);
        assert!(opaque_fallback.surface.a < 1.0);
        assert_ne!(card_shadows(&acrylic_neutral).len(), 0);
        assert!(card_shadows(&classic).is_empty());
    }
}
