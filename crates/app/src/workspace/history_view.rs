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
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use vidpipe_core::{HistoryFilter, HistoryRow, HistoryStatus, PageId, ReadModel};

use super::Workspace;
use crate::theme::Palette;
use crate::ui::{self, placeholder, titled_card};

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
            placeholder("Published videos appear here.")
        } else if rows.is_empty() {
            placeholder("Nothing in History matches.")
        } else {
            v_flex()
                .child(header_row())
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(i, row)| history_row(i, row, cx)),
                )
                .into_any_element()
        };
        let periods = Period::ALL.into_iter().enumerate().map(|(index, period)| {
            ui::segment(
                ("history-period", index),
                period.label(),
                view.period == period,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.history.period = period;
                cx.notify();
            }))
        });
        let right = h_flex()
            .gap_3()
            .child(ui::label(format!(
                "{} of {}",
                rows.len(),
                model.history.len()
            )))
            .child(ui::segmented().children(periods))
            .into_any_element();
        titled_card(
            "History",
            Some(right),
            v_flex()
                .size_full()
                .gap_3()
                .child(self.render_history_filters(model, cx))
                .child(
                    div()
                        .id("history-rows")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(list),
                ),
        )
        .flex_1()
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
                let active = view.page == page;
                ui::segment(("history-page", index), label, active).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.history.page = page.clone();
                        cx.notify();
                    },
                ))
            });
        let statuses = std::iter::once(None)
            .chain(HistoryStatus::ALL.map(Some))
            .enumerate()
            .map(|(index, status)| {
                ui::segment(
                    ("history-status", index),
                    status.map_or("Any status", HistoryStatus::name),
                    view.status == status,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.history.status = status;
                    cx.notify();
                }))
            });
        h_flex()
            .flex_wrap()
            .gap_3()
            .child(
                div().w(px(320.)).child(
                    Input::new(&view.search)
                        .small()
                        .prefix(IconName::Search)
                        .cleanable(true),
                ),
            )
            .child(ui::segmented().children(pages))
            .child(div().w(px(1.)).h(px(16.)).bg(Palette::border()))
            .child(ui::segmented().children(statuses))
            .into_any_element()
    }
}

const PAGE_W: f32 = 170.;
const TYPE_W: f32 = 100.;
const TIME_W: f32 = 140.;
const STATUS_W: f32 = 110.;
const OPEN_W: f32 = 100.;

fn header_row() -> impl IntoElement {
    h_flex()
        .gap_3()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(Palette::border())
        .text_xs()
        .text_color(Palette::muted())
        .child(div().flex_1().child("Video"))
        .child(div().w(px(PAGE_W)).child("Page"))
        .child(div().w(px(TYPE_W)).child("Type"))
        .child(div().w(px(TIME_W)).child("Time"))
        .child(div().w(px(STATUS_W)).child("Status"))
        .child(div().w(px(OPEN_W)))
}

/// One finished Job: video, Page, post type, time, status and link.
fn history_row(index: usize, row: &HistoryRow, _cx: &mut Context<Workspace>) -> AnyElement {
    let entry = row.entry;
    let link = entry.post.link.clone();
    let status = match row.status {
        HistoryStatus::PostedAgain => Palette::warning(),
        HistoryStatus::Scheduled => Palette::light_grey(),
        HistoryStatus::Published => Palette::good(),
    };
    h_flex()
        .id(("history", index))
        .gap_3()
        .px_2()
        .py(px(6.))
        .border_b_1()
        .border_color(Palette::border())
        .hover(|s| s.bg(Palette::hover()))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .text_color(Palette::white())
                        .child(format!("Video {}", entry.video_id)),
                )
                .child(
                    ui::label(entry.source_url.clone())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis(),
                ),
        )
        .child(div().w(px(PAGE_W)).text_xs().child(entry.page_name.clone()))
        .child(
            h_flex()
                .w(px(TYPE_W))
                .child(ui::tag(entry.post.post_type.name(), Palette::text())),
        )
        .child(
            div()
                .w(px(TIME_W))
                .text_xs()
                .text_color(Palette::muted())
                .child(local_time(entry.post.published_at)),
        )
        .child(
            h_flex()
                .w(px(STATUS_W))
                .child(ui::tag(row.status.name(), status)),
        )
        .child(
            div().w(px(OPEN_W)).child(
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
