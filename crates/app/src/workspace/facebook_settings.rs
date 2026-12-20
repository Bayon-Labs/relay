//! Settings > Facebook: setup steps, the developer app's App ID and App
//! Secret, Connect/Disconnect, and the Page list with the Default Page.
//!
//! It renders the core's Facebook read model and sends Facebook commands. The
//! one thing it does itself is the loopback listener's wait, off the UI thread.

use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use vidpipe_core::{Command, Event, FacebookModel, Failure, Page, PageAvailability, PageId};
use vidpipe_publisher_facebook::{
    LoopbackCancel, LoopbackError, LoopbackRedirect, REDIRECT_PORT, setup_steps,
};

use super::{Workspace, failure_line};

/// How long to wait for the browser to come back from Facebook.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The Settings > Facebook view's own state: its text fields, the login's
/// loopback listener, and the last Facebook failure to show inline.
pub struct FacebookSettings {
    app_id: Entity<InputState>,
    app_secret: Entity<InputState>,
    login: Option<LoopbackCancel>,
    failure: Option<Failure>,
}

impl FacebookSettings {
    pub fn new(app_id: Option<&str>, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let app_id_value = app_id.unwrap_or_default().to_owned();
        Self {
            app_id: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("App ID, such as 1234567890123456")
                    .default_value(app_id_value)
            }),
            app_secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("App Secret")
                    .masked(true)
            }),
            login: None,
            failure: None,
        }
    }
}

impl Workspace {
    /// Sends a Facebook command and acts on what comes back.
    fn facebook(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(pipeline) = &mut self.pipeline else {
            return;
        };
        self.facebook_settings.failure = None;
        for event in pipeline.execute(command) {
            match event {
                Event::OpenBrowser { url } => cx.open_url(&url),
                Event::Notice(notice) => {
                    window.push_notification(Notification::warning(notice.message()), cx)
                }
                Event::Failed(failure) => self.show_facebook_failure(failure, window, cx),
                _ => {}
            }
        }
        cx.notify();
    }

    fn show_facebook_failure(
        &mut self,
        failure: Failure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.push_notification(
            Notification::error(failure.cause.clone()).title(failure.title.clone()),
            cx,
        );
        self.facebook_settings.failure = Some(failure);
    }

    fn save_facebook_app(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let app_id = self.facebook_settings.app_id.read(cx).value().to_string();
        let app_secret = self
            .facebook_settings
            .app_secret
            .read(cx)
            .value()
            .to_string();
        self.facebook(Command::SaveFacebookApp { app_id, app_secret }, window, cx);
        if self.facebook_settings.failure.is_none() {
            // Don't keep the secret on screen once it's in the Keychain.
            self.facebook_settings
                .app_secret
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Listens on the loopback redirect, opens the login in the browser, and
    /// finishes the login when the browser comes back.
    fn connect_facebook(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let redirect = match LoopbackRedirect::bind(REDIRECT_PORT) {
            Ok(redirect) => redirect,
            Err(error) => return self.show_facebook_failure(error.failure(), window, cx),
        };
        let redirect_uri = redirect.redirect_uri();
        self.facebook(Command::ConnectFacebook { redirect_uri }, window, cx);
        let waiting = self
            .read_model()
            .is_some_and(|m| m.facebook.login_url.is_some());
        if !waiting {
            return;
        }
        self.facebook_settings.login = Some(redirect.cancel_handle());
        let wait = cx
            .background_executor()
            .spawn(async move { redirect.wait(LOGIN_TIMEOUT) });
        cx.spawn_in(window, async move |this, cx| {
            let result = wait.await;
            this.update_in(cx, |this, window, cx| {
                this.facebook_settings.login = None;
                match result {
                    Ok(redirect_url) => {
                        this.facebook(Command::FinishFacebookLogin { redirect_url }, window, cx)
                    }
                    // The Owner pressed Cancel, which already told the core.
                    Err(LoopbackError::Cancelled) => {}
                    Err(error) => {
                        this.facebook(Command::CancelFacebookLogin, window, cx);
                        this.show_facebook_failure(error.failure(), window, cx);
                    }
                }
            })
        })
        .detach();
    }

    fn cancel_facebook_login(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(login) = self.facebook_settings.login.take() {
            login.cancel();
        }
        self.facebook(Command::CancelFacebookLogin, window, cx);
    }

    fn read_model(&self) -> Option<&vidpipe_core::ReadModel> {
        self.pipeline.as_ref().ok().map(|p| p.read_model())
    }

    pub(super) fn render_facebook_settings(
        &self,
        facebook: &FacebookModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let steps = setup_steps()
            .into_iter()
            .enumerate()
            .map(|(i, step)| div().text_sm().child(format!("{}. {step}", i + 1)));

        let app_status: SharedString = match &facebook.app_id {
            Some(id) => format!("Saved in your Keychain: App ID {id} and its App Secret.").into(),
            None => "No developer app saved yet.".into(),
        };
        let app_form = v_flex()
            .gap_2()
            .child(heading("Your Facebook app", cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w_64()
                            .child(Input::new(&self.facebook_settings.app_id)),
                    )
                    .child(
                        div()
                            .w_64()
                            .child(Input::new(&self.facebook_settings.app_secret)),
                    )
                    .child(
                        Button::new("facebook-save-app")
                            .label("Save")
                            .small()
                            .on_click(cx.listener(Self::save_facebook_app)),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(app_status));

        let connection = match (&facebook.account, &facebook.login_url) {
            (_, Some(_)) => h_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child("Waiting for you to finish logging in to Facebook in your browser…"),
                )
                .child(
                    Button::new("facebook-cancel")
                        .label("Cancel")
                        .small()
                        .on_click(cx.listener(Self::cancel_facebook_login)),
                ),
            (Some(account), None) => h_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child(format!("Connected as {}", account.name)),
                )
                .child(
                    Button::new("facebook-refresh")
                        .label("Refresh Pages")
                        .small()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.facebook(Command::RefreshPages, window, cx)
                        })),
                )
                .child(
                    Button::new("facebook-disconnect")
                        .label("Disconnect")
                        .small()
                        .danger()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.facebook(Command::DisconnectFacebook, window, cx)
                        })),
                ),
            (None, None) => h_flex()
                .gap_2()
                .child(div().text_sm().child("Not connected."))
                .child(
                    Button::new("facebook-connect")
                        .label("Connect Facebook")
                        .small()
                        .primary()
                        .disabled(facebook.app_id.is_none())
                        .on_click(cx.listener(Self::connect_facebook)),
                ),
        };

        let pages: AnyElement = if facebook.account.is_none() {
            div().into_any_element()
        } else if facebook.pages.is_empty() {
            div()
                .text_sm()
                .text_color(muted)
                .child(
                    "Facebook lists no Pages for this account. If you manage Pages, connect \
                     again and allow every Page and permission vidpipe asks for.",
                )
                .into_any_element()
        } else {
            v_flex()
                .gap_1()
                .children(
                    facebook
                        .pages
                        .iter()
                        .map(|page| self.render_page(page, facebook.default_page.as_ref(), cx)),
                )
                .into_any_element()
        };

        let connected = facebook.account.is_some();
        let mut setup = Some(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child("Set up your own Facebook app"),
                )
                .children(steps),
        );
        v_flex()
            .child(
                v_flex()
                    .max_w(px(760.))
                    .gap_4()
                    .child(heading("Facebook", cx))
                    // Setup comes first until Facebook is connected.
                    .when(!connected, |this| this.child(setup.take().unwrap()))
                    .child(app_form)
                    .child(
                        v_flex()
                            .gap_2()
                            .child(heading("Connection", cx))
                            .child(connection)
                            .when_some(self.facebook_settings.failure.as_ref(), |this, failure| {
                                this.child(failure_line(failure, &self.shown_details, cx))
                            }),
                    )
                    .when(connected, |this| {
                        this.child(v_flex().gap_2().child(heading("Pages", cx)).child(pages))
                    })
                    .when_some(setup, |this, setup| this.child(setup)),
            )
            .into_any_element()
    }

    fn render_page(
        &self,
        page: &Page,
        default_page: Option<&PageId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_default = default_page == Some(&page.id);
        let id = page.id.clone();
        let right: AnyElement = match page.availability {
            PageAvailability::Available if is_default => div()
                .text_xs()
                .font_semibold()
                .child("Default Page")
                .into_any_element(),
            PageAvailability::Available => {
                Button::new(SharedString::from(format!("default-{}", page.id.0)))
                    .label("Make Default Page")
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.facebook(Command::SetDefaultPage { page: id.clone() }, window, cx)
                    }))
                    .into_any_element()
            }
            unavailable => div()
                .max_w_96()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "Unavailable: {}",
                    unavailable.reason().unwrap_or_default()
                ))
                .into_any_element(),
        };
        h_flex()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().muted)
            .child(div().text_sm().child(page.name.clone()))
            .child(right)
            .into_any_element()
    }
}

fn heading(text: &'static str, cx: &Context<Workspace>) -> gpui::Div {
    div()
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
