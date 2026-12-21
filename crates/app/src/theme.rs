//! vidpipe's look: a dense, monochrome dark dashboard in a bundled monospace
//! typeface. Dark mode only. Every colour, size and radius the app uses is
//! here, so the palette can be tweaked in one place.

use std::borrow::Cow;

use gpui::{App, Hsla, Pixels, Window, px, rgb};
use gpui_component::{Theme, ThemeMode};

/// The app's name as the Owner sees it. Crates, paths and Keychain
/// services keep the internal name `vidpipe`, so existing data still loads.
pub const APP_NAME: &str = "Relay";

/// The bundled typeface, JetBrains Mono (SIL Open Font License 1.1; the
/// licence is `assets/fonts/OFL.txt`).
pub const FONT_FAMILY: &str = "JetBrains Mono";

const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
];

/// Base text size; Tailwind-style sizes (`text_sm`, `text_xs`) scale from it.
pub const FONT_SIZE: Pixels = px(14.);
/// Card titles.
pub const TITLE_SIZE: Pixels = px(13.);
/// Key numbers, such as the Stats KPIs and the ring gauge's percentage.
pub const NUMBER_SIZE: Pixels = px(24.);
/// Cards' corner radius.
pub const CARD_RADIUS: Pixels = px(8.);
/// Controls' corner radius: buttons, inputs, segments, tags.
pub const CONTROL_RADIUS: Pixels = px(4.);
/// The space between cards and around the window's edge.
pub const GAP: Pixels = px(8.);

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// The palette. Monochrome: white and light grey are the only "active"
/// colours. Green and red mark good and bad, sparingly; amber is for
/// warnings only.
pub struct Palette;

impl Palette {
    /// The window behind the cards.
    pub fn canvas() -> Hsla {
        hex(0x0e0e10)
    }
    /// A card's surface.
    pub fn card() -> Hsla {
        hex(0x161618)
    }
    /// Inputs, rows and other surfaces raised inside a card.
    pub fn raised() -> Hsla {
        hex(0x1d1d20)
    }
    pub fn hover() -> Hsla {
        hex(0x242428)
    }
    /// Card and control borders.
    pub fn border() -> Hsla {
        hex(0x2a2a2e)
    }
    /// Borders that need to stand out a little, such as a hovered control.
    pub fn border_strong() -> Hsla {
        hex(0x3c3c42)
    }
    /// Body text.
    pub fn text() -> Hsla {
        hex(0xe6e6e8)
    }
    /// Titles, active controls, the first chart series.
    pub fn white() -> Hsla {
        hex(0xffffff)
    }
    /// The second chart series and secondary emphasis.
    pub fn light_grey() -> Hsla {
        hex(0xb4b4ba)
    }
    /// Labels and secondary text.
    pub fn muted() -> Hsla {
        hex(0x8a8a92)
    }
    /// Empty waffle squares, gauge tracks, placeholders.
    pub fn dim() -> Hsla {
        hex(0x2e2e33)
    }
    pub fn good() -> Hsla {
        hex(0x4ade80)
    }
    pub fn bad() -> Hsla {
        hex(0xf87171)
    }
    pub fn warning() -> Hsla {
        hex(0xd4a85a)
    }
}

/// Registers the bundled typeface. Call once at startup, before any window.
pub fn register_fonts(cx: &mut App) {
    let fonts = FONTS.iter().map(|font| Cow::Borrowed(*font)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("vidpipe: couldn't load the bundled font: {error}");
    }
}

/// Switches to the dark theme and repaints it in vidpipe's palette.
pub fn apply(window: &mut Window, cx: &mut App) {
    Theme::change(ThemeMode::Dark, Some(window), cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT_FAMILY.into();
        theme.mono_font_family = FONT_FAMILY.into();
        theme.font_size = FONT_SIZE;
        theme.mono_font_size = px(13.);
        theme.radius = CONTROL_RADIUS;
        theme.radius_lg = CARD_RADIUS;
        theme.shadow = false;

        // Surfaces, darkest to lightest.
        let canvas = Palette::canvas();
        let card = Palette::card();
        let raised = Palette::raised();
        let hover = Palette::hover();
        let border = Palette::border();
        let strong = Palette::border_strong();

        theme.colors.background = canvas;
        theme.colors.list = card;
        theme.colors.list_even = card;
        theme.colors.table = card;
        theme.colors.table_even = card;
        theme.colors.tab_bar = card;
        theme.colors.sidebar = card;
        theme.colors.title_bar = canvas;
        theme.colors.status_bar = canvas;
        theme.colors.secondary = raised;
        theme.colors.muted = raised;
        theme.colors.input = border;
        theme.colors.popover = card;
        theme.colors.list_head = raised;
        theme.colors.table_head = raised;
        theme.colors.group_box = raised;
        theme.colors.secondary_hover = hover;
        theme.colors.list_hover = hover;
        theme.colors.table_hover = hover;
        theme.colors.secondary_active = strong;
        theme.colors.border = border;
        theme.colors.sidebar_border = border;
        theme.colors.title_bar_border = border;
        theme.colors.status_bar_border = border;
        theme.colors.table_row_border = border;
        theme.colors.window_border = border;

        // Text.
        theme.colors.foreground = Palette::text();
        theme.colors.muted_foreground = Palette::muted();
        theme.colors.popover_foreground = Palette::text();
        theme.colors.secondary_foreground = Palette::text();

        // "Active" is white and light grey: no colour accent.
        let white = Palette::white();
        let light = Palette::light_grey();
        let pressed = hex(0xd6d6da);
        let on_white = Palette::canvas();
        let tint = hex(0xffffff).opacity(0.08);
        let tint_border = hex(0xffffff).opacity(0.7);

        theme.colors.primary = white;
        theme.colors.primary_hover = hex(0xececee);
        theme.colors.primary_active = pressed;
        theme.colors.primary_foreground = on_white;
        theme.colors.button_primary = white;
        theme.colors.button_primary_hover = hex(0xececee);
        theme.colors.button_primary_active = pressed;
        theme.colors.button_primary_foreground = on_white;
        theme.colors.accent = tint;
        theme.colors.accent_foreground = white;
        theme.colors.sidebar_primary = white;
        theme.colors.sidebar_primary_foreground = on_white;
        theme.colors.sidebar_accent = tint;
        theme.colors.sidebar_accent_foreground = white;
        theme.colors.list_active = tint;
        theme.colors.list_active_border = tint_border;
        theme.colors.table_active = tint;
        theme.colors.table_active_border = tint_border;
        theme.colors.selection = white.opacity(0.25);
        theme.colors.ring = light;
        theme.colors.caret = white;
        theme.colors.progress_bar = white;
        theme.colors.slider_bar = white;
        theme.colors.switch = light;
        theme.colors.link = light;
        theme.colors.link_hover = white;
        theme.colors.link_active = white;
        theme.colors.tab_active_foreground = white;

        // Status colours: green good, red bad, amber warning; "info" is grey.
        theme.colors.success = Palette::good();
        theme.colors.danger = Palette::bad();
        theme.colors.danger_hover = hex(0xfa8a8a);
        theme.colors.danger_active = hex(0xe56262);
        theme.colors.danger_foreground = on_white;
        theme.colors.warning = Palette::warning();
        theme.colors.warning_foreground = on_white;
        theme.colors.info = light;
        theme.colors.info_foreground = on_white;
        theme.colors.button_danger = Palette::bad();
        theme.colors.button_danger_hover = hex(0xfa8a8a);
        theme.colors.button_danger_active = hex(0xe56262);
        theme.colors.button_danger_foreground = on_white;
        theme.colors.button_warning = Palette::warning();
        theme.colors.button_warning_foreground = on_white;
        theme.colors.button_info = light;
        theme.colors.button_info_foreground = on_white;

        // Charts.
        theme.colors.chart_1 = white;
        theme.colors.chart_2 = light;
        theme.colors.chart_3 = Palette::muted();
        theme.colors.chart_4 = strong;
        theme.colors.chart_5 = border;
        theme.colors.chart_grid = border;
        theme.colors.chart_bullish = Palette::good();
        theme.colors.chart_bearish = Palette::bad();
        theme.colors.blue = light;
        theme.colors.blue_light = light.opacity(0.2);

        // A panel that scrolls always shows its scrollbar.
        theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
        theme.colors.scrollbar = Hsla::transparent_black();
        theme.colors.scrollbar_thumb = strong;
        theme.colors.scrollbar_thumb_hover = Palette::muted();
        theme.colors.skeleton = raised;
        theme.colors.overlay = canvas.opacity(0.7);
    });
}
