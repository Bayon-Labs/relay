//! vidpipe's look: dark mode only, in dark grey rather than near-black.

use gpui::{App, Hsla, Window, rgb};
use gpui_component::{Theme, ThemeMode};

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Switch to the dark theme and lift its surfaces to dark grey.
pub fn apply(window: &mut Window, cx: &mut App) {
    Theme::change(ThemeMode::Dark, Some(window), cx);
    Theme::update(cx, |theme| {
        // Surfaces, darkest to lightest.
        let base = hex(0x2a2a2d); // main workspace
        let side = hex(0x242427); // sidebar, title and status bars
        let raised = hex(0x34343a); // rows, inputs, secondary buttons, popovers
        let hover = hex(0x3d3d44);
        let border = hex(0x45454c);

        theme.colors.background = base;
        theme.colors.list = base;
        theme.colors.list_even = base;
        theme.colors.table = base;
        theme.colors.table_even = base;
        theme.colors.tab_bar = side;
        theme.colors.sidebar = side;
        theme.colors.title_bar = side;
        theme.colors.status_bar = side;
        theme.colors.secondary = raised;
        theme.colors.muted = raised;
        theme.colors.input = border;
        theme.colors.popover = raised;
        theme.colors.list_head = raised;
        theme.colors.table_head = raised;
        theme.colors.group_box = raised;
        theme.colors.secondary_hover = hover;
        theme.colors.list_hover = hover;
        theme.colors.table_hover = hover;
        theme.colors.secondary_active = border;
        theme.colors.border = border;
        theme.colors.sidebar_border = border;
        theme.colors.title_bar_border = border;
        theme.colors.status_bar_border = border;
        theme.colors.table_row_border = border;
        theme.colors.window_border = border;

        // Accent: one blue for everything active or primary, in place of the
        // default white-grey highlight.
        let accent = hex(0x3b82f6);
        let accent_hover = hex(0x5593f7);
        let accent_active = hex(0x2f6fd8);
        let tint = accent.opacity(0.22);
        let tint_border = accent.opacity(0.55);
        let on_accent = hex(0xffffff);

        theme.colors.primary = accent;
        theme.colors.primary_hover = accent_hover;
        theme.colors.primary_active = accent_active;
        theme.colors.primary_foreground = on_accent;
        theme.colors.button_primary = accent;
        theme.colors.button_primary_hover = accent_hover;
        theme.colors.button_primary_active = accent_active;
        theme.colors.button_primary_foreground = on_accent;
        theme.colors.accent = tint;
        theme.colors.accent_foreground = on_accent;
        theme.colors.sidebar_primary = accent;
        theme.colors.sidebar_primary_foreground = on_accent;
        theme.colors.sidebar_accent = tint;
        theme.colors.sidebar_accent_foreground = on_accent;
        theme.colors.list_active = tint;
        theme.colors.list_active_border = tint_border;
        theme.colors.table_active = tint;
        theme.colors.table_active_border = tint_border;
        theme.colors.selection = accent.opacity(0.35);
        theme.colors.ring = accent;
        theme.colors.caret = accent;
        theme.colors.progress_bar = accent;
        theme.colors.slider_bar = accent;
        theme.colors.switch = accent;
        theme.colors.link = accent_hover;
        theme.colors.link_hover = hex(0x7aaaf9);
        theme.colors.link_active = accent;
        theme.colors.tab_active_foreground = on_accent;
    });
}
