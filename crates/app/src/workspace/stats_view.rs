//! The Stats view: numbers about the pipeline itself, by day, week or month.
//! The core computes them from recorded events; this view only holds the
//! chosen period and draws them.

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::Button;
use gpui_component::chart::{BarChart, LineChart};
use gpui_component::{
    ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use jiff::civil::Date;
use vidpipe_core::{ReadModel, StatsBucket, StatsPeriod, human_size};

use super::{Workspace, local_time};

/// How many days, weeks or months the counts show.
const SHOWN: usize = 14;

impl Workspace {
    pub(super) fn render_stats(&self, model: &ReadModel, cx: &mut Context<Self>) -> AnyElement {
        let period = self.stats_period;
        let stats = model.stats(period, &jiff::tz::TimeZone::system(), self.now());
        let periods = StatsPeriod::ALL.into_iter().enumerate().map(|(index, p)| {
            Button::new(("stats-period", index))
                .xsmall()
                .label(p.name())
                .selected(p == period)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.stats_period = p;
                    cx.notify();
                }))
        });
        let header = h_flex().gap_1().children(periods);
        if model.stats_events.is_empty() {
            return v_flex()
                .gap_2()
                .child(header)
                .child(muted("Stats appear once Jobs have run.", cx))
                .into_any_element();
        }

        let shown: Vec<StatsBucket> = stats
            .buckets
            .iter()
            .rev()
            .take(SHOWN)
            .rev()
            .copied()
            .collect();
        let total = |count: fn(&StatsBucket) -> usize| shown.iter().map(count).sum::<usize>();
        let tiles = h_flex()
            .flex_wrap()
            .gap_2()
            .child(tile("Processed", total(|b| b.processed).to_string(), cx))
            .child(tile("Reels", total(|b| b.reels).to_string(), cx))
            .child(tile(
                "Page Videos",
                total(|b| b.page_videos).to_string(),
                cx,
            ))
            .child(tile("Scheduled", total(|b| b.scheduled).to_string(), cx))
            .child(tile("Failed", total(|b| b.failed).to_string(), cx))
            .child(tile("Avg download", duration(stats.average_download), cx))
            .child(tile("Avg upload", duration(stats.average_upload), cx));

        let chart_data: Vec<(String, f64)> = shown
            .iter()
            .map(|b| (bucket_label(period, b.start), b.published() as f64))
            .collect();
        let published_chart = BarChart::new(chart_data)
            .id("stats-published")
            .band(|(label, _): &(String, f64)| label.clone())
            .value(|(_, value): &(String, f64)| *value)
            .value_axis(true);

        let rows = shown.iter().rev().map(|b| {
            count_row(
                bucket_label(period, b.start),
                [b.processed, b.reels, b.page_videos, b.scheduled, b.failed],
                false,
                cx,
            )
        });
        let table = v_flex()
            .gap_1()
            .child(count_row(
                period.name().to_owned(),
                ["Processed", "Reels", "Page Videos", "Scheduled", "Failed"],
                true,
                cx,
            ))
            .children(rows);

        let failures: AnyElement = if stats.failures.is_empty() {
            muted("No failures.", cx)
        } else {
            v_flex()
                .gap_1()
                .children(stats.failures.iter().map(|f| {
                    h_flex()
                        .justify_between()
                        .text_sm()
                        .child(f.category.name())
                        .child(div().font_semibold().child(f.count.to_string()))
                }))
                .into_any_element()
        };

        let usage: AnyElement = if stats.library_usage.is_empty() {
            muted("The Library hasn't been measured yet.", cx)
        } else {
            let points: Vec<(String, f64)> = stats
                .library_usage
                .iter()
                .map(|p| (local_time(p.at), p.bytes as f64 / 1e9))
                .collect();
            let latest = stats.library_usage.last().map_or(0, |p| p.bytes);
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Now {}", human_size(latest))),
                )
                .child(
                    div().h(px(180.)).child(
                        LineChart::new(points)
                            .id("stats-library")
                            .x(|(label, _): &(String, f64)| label.clone())
                            .y(|(_, gb): &(String, f64)| *gb)
                            .x_axis(false)
                            .y_axis(true)
                            .y_tick_format(|gb| format!("{gb:.1} GB"))
                            .tooltip_value(|_, gb| format!("{gb:.2} GB").into())
                            .linear()
                            .dot(),
                    ),
                )
                .into_any_element()
        };

        v_flex()
            .id("stats")
            .size_full()
            .overflow_y_scroll()
            .gap_4()
            .child(header)
            .child(tiles)
            .child(section(
                "Published",
                div().h(px(180.)).child(published_chart).into_any_element(),
                cx,
            ))
            .child(section("Counts", table.into_any_element(), cx))
            .child(section("Failures by cause", failures, cx))
            .child(section("Library disk use", usage, cx))
            .into_any_element()
    }
}

fn bucket_label(period: StatsPeriod, start: Date) -> String {
    match period {
        StatsPeriod::Day => start.strftime("%b %-d").to_string(),
        StatsPeriod::Week => format!("Wk {}", start.strftime("%b %-d")),
        StatsPeriod::Month => start.strftime("%b %Y").to_string(),
    }
}

fn duration(duration: Option<Duration>) -> String {
    let Some(duration) = duration else {
        return "–".to_owned();
    };
    let secs = duration.as_secs();
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{:.1}s", duration.as_secs_f64())
    }
}

fn tile(label: &'static str, value: String, cx: &Context<Workspace>) -> AnyElement {
    v_flex()
        .min_w(px(96.))
        .px_3()
        .py_2()
        .rounded_md()
        .bg(cx.theme().muted)
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().text_lg().font_semibold().child(value))
        .into_any_element()
}

fn count_row(
    label: String,
    cells: [impl ToString; 5],
    header: bool,
    cx: &Context<Workspace>,
) -> AnyElement {
    let row = h_flex()
        .gap_2()
        .text_sm()
        .child(div().w(px(110.)).child(label))
        .children(cells.map(|c| div().w(px(90.)).text_right().child(c.to_string())));
    if header {
        row.text_xs()
            .text_color(cx.theme().muted_foreground)
            .into_any_element()
    } else {
        row.into_any_element()
    }
}

fn section(title: &'static str, body: AnyElement, cx: &Context<Workspace>) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(body)
        .into_any_element()
}

fn muted(text: &'static str, cx: &Context<Workspace>) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}
