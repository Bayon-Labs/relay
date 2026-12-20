//! The History view: every finished Job, newest first, with text search and
//! filters for Page, date and status. The core does the matching; this view
//! only holds what the Owner typed and picked.

use std::time::{Duration, SystemTime};

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{
    ActiveTheme as _, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use vidpipe_core::{HistoryFilter, HistoryRow, HistoryStatus, PageId, ReadModel};

use super::Workspace;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How far back History is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Period {
    AnyTime,
    Today,
    Week,
    Month,
}

impl Period {
    const ALL: [Period; 4] = [Period::AnyTime, Period::Today, Period::Week, Period::Month];

    fn label(self) -> &'static str {
        match self {
            Period::AnyTime => "Any time",
            Period::Today => "Today",
            Period::Week => "Last 7 days",
            Period::Month => "Last 30 days",
        }
    }

    /// The start of the period, in local time.
    fn since(self) -> Option<SystemTime> {
        let days = match self {
            Period::AnyTime => return None,
            Period::Today => 0,
            Period::Week => 6,
            Period::Month => 29,
        };
        let midnight = jiff::ZonedDateTime::now().start_of_day().ok()?;
        let seconds = u64::try_from(midnight.timestamp().as_second()).ok()?;
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds) - DAY * days)
    }
}

/// What the Owner typed and picked in the History view.
pub struct HistoryView {
    search: Entity<InputState>,
    _search_changed: Subscription,
    page: Option<PageId>,
    period: Period,
    status: Option<HistoryStatus>,
}

impl HistoryView {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search video, link or Page"));
        let _search_changed =
            cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
        Self {
            search,
            _search_changed,
            page: None,
            period: Period::AnyTime,
            status: None,
        }
    }

    fn filter(&self, cx: &Context<Workspace>) -> HistoryFilter {
        HistoryFilter {
            text: self.search.read(cx).value().to_string(),
            page: self.page.clone(),
            since: self.period.since(),
            until: None,
            status: self.status,
        }
    }
}

impl Workspace {
    pub(super) fn render_history(&self, model: &ReadModel, cx: &mut Context<Self>) -> AnyElement {
        let view = &self.history;
        let rows = model.find_history_at(&view.filter(cx), self.now());
        let list: AnyElement = if model.history.is_empty() {
            muted("Published videos appear here.", cx)
        } else if rows.is_empty() {
            muted("Nothing in History matches.", cx)
        } else {
            v_flex()
                .gap_1()
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(i, row)| history_row(i, row, cx)),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                Input::new(&view.search)
                    .prefix(IconName::Search)
                    .cleanable(true),
            )
            .child(self.render_history_filters(model, cx))
            .child(
                div()
                    .id("history-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .into_any_element()
    }

    fn render_history_filters(&self, model: &ReadModel, cx: &mut Context<Self>) -> AnyElement {
        let view = &self.history;
        let pages = std::iter::once((None, "All Pages".to_owned()))
            .chain(
                model
                    .facebook
                    .pages
                    .iter()
                    .map(|p| (Some(p.id.clone()), p.name.clone())),
            )
            .enumerate()
            .map(|(index, (page, label))| {
                Button::new(("history-page", index))
                    .xsmall()
                    .label(label)
                    .selected(view.page == page)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.history.page = page.clone();
                        cx.notify();
                    }))
            });
        let periods = Period::ALL.into_iter().enumerate().map(|(index, period)| {
            Button::new(("history-period", index))
                .xsmall()
                .label(period.label())
                .selected(view.period == period)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.history.period = period;
                    cx.notify();
                }))
        });
        let statuses = std::iter::once(None)
            .chain(HistoryStatus::ALL.map(Some))
            .enumerate()
            .map(|(index, status)| {
                Button::new(("history-status", index))
                    .xsmall()
                    .label(status.map_or("Any status", HistoryStatus::name))
                    .selected(view.status == status)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.history.status = status;
                        cx.notify();
                    }))
            });
        v_flex()
            .gap_1()
            .child(h_flex().flex_wrap().gap_1().children(pages))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(periods)
                    .child(div().w(px(8.)))
                    .children(statuses),
            )
            .into_any_element()
    }
}

/// One finished Job: video, Page, post type, time, status and link.
fn history_row(index: usize, row: &HistoryRow, cx: &mut Context<Workspace>) -> AnyElement {
    let entry = row.entry;
    let link = entry.post.link.clone();
    h_flex()
        .id(("history", index))
        .justify_between()
        .gap_3()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(cx.theme().muted)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(format!("Video {}", entry.video_id)))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(entry.source_url.clone()),
                ),
        )
        .child(
            h_flex()
                .gap_3()
                .flex_none()
                .text_xs()
                .child(div().font_semibold().child(entry.page_name.clone()))
                .child(entry.post.post_type.name())
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(local_time(entry.post.published_at)),
                )
                .child(
                    div()
                        .text_color(match row.status {
                            HistoryStatus::PostedAgain => cx.theme().warning,
                            HistoryStatus::Scheduled => cx.theme().info,
                            HistoryStatus::Published => cx.theme().success,
                        })
                        .child(row.status.name()),
                )
                .child(
                    Button::new(("history-open", index))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .label("Open post")
                        .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&link)),
                ),
        )
        .into_any_element()
}

/// `time` in the Mac's time zone, such as "2026-12-20 14:05".
pub fn local_time(time: SystemTime) -> String {
    jiff::Timestamp::try_from(time)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
        .map(|z| z.strftime("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn muted(text: &'static str, cx: &Context<Workspace>) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}
