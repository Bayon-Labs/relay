//! Settings > General: the Owner's Channel handle, notifications, and the
//! Queue's keyboard shortcuts.
//!
//! It renders the core's settings and sends settings commands.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::input::{Input, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use vidpipe_core::{Command, Settings};

use super::Workspace;
use crate::ui;

/// The Channel handle field.
pub struct GeneralSettings {
    channel: Entity<InputState>,
}

impl GeneralSettings {
    pub fn new(settings: &Settings, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let handle = settings
            .channel
            .as_deref()
            .map(|h| format!("@{h}"))
            .unwrap_or_default();
        Self {
            channel: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("@yourhandle")
                    .default_value(handle)
            }),
        }
    }
}

/// The keyboard shortcuts, as shown in Settings and the Queue menu.
const SHORTCUTS: [(&str, &str); 6] = [
    ("⌘]", "Next Job ready for Review"),
    ("⌘[", "Previous Job ready for Review"),
    ("⌥⌘↑", "Move the selected waiting Job up"),
    ("⌥⌘↓", "Move the selected waiting Job down"),
    ("⌘.", "Cancel the selected Job"),
    ("⌘⌫", "Remove the selected Job from the Queue"),
];

impl Workspace {
    pub(super) fn render_general_settings(
        &self,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let channel_state = self.general_settings.channel.clone();
        let channel_status = match &settings.channel {
            Some(handle) => {
                format!("Videos from anyone but @{handle} get a warning. They aren't blocked.")
            }
            None => "No Channel set, so no author is checked.".to_owned(),
        };
        let shortcuts = SHORTCUTS.iter().map(|(keys, what)| {
            h_flex()
                .gap_3()
                .py_0p5()
                .child(h_flex().w(px(56.)).child(ui::key_hint(*keys)))
                .child(div().text_xs().child(*what))
        });
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(heading("Your TikTok Channel", cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .w_64()
                                    .child(Input::new(&self.general_settings.channel)),
                            )
                            .child(
                                Button::new("save-channel")
                                    .outline()
                                    .label("Save")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let handle = channel_state.read(cx).value().to_string();
                                        this.send(Command::SetChannel { handle }, cx)
                                    })),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(channel_status)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(heading("Notifications", cx))
                    .child(
                        Switch::new("notifications")
                            .checked(settings.notifications)
                            .label(
                                "Notify me when a Job is ready for Review, is published or fails",
                            )
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                this.send(Command::SetNotifications { enabled: *enabled }, cx)
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        "macOS asks for permission the first time. If you said no, turn \
                         Relay on in System Settings > Notifications.",
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(heading("Keyboard shortcuts", cx))
                    .children(shortcuts),
            )
            .into_any_element()
    }
}

fn heading(text: &'static str, _: &Context<Workspace>) -> gpui::Div {
    ui::field_label(text)
}
