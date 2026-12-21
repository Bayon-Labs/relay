//! The Stats view: numbers about the pipeline itself, by day, week or month.
//! The core computes them from recorded events; this view only holds the
//! chosen period and draws them.

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{h_flex, v_flex};
use jiff::ToSpan as _;
use jiff::civil::Date;
use vidpipe_core::{ReadModel, StatsBucket, StatsPeriod, human_size};

use super::Workspace;
use crate::theme::{GAP, Palette};
use crate::ui::{self, Bars, placeholder, titled_card};

/// How many days, weeks or months the counts show.
const SHOWN: usize = 14;

impl Workspace {
    pub(super) fn render_stats(&self, model: &ReadModel, cx: &mut Context<Self>) -> AnyElement {
        let period = self.stats_period;
        let tz = jiff::tz::TimeZone::system();
        let now = self.now();
        let stats = model.stats(period, &tz, now);
        let periods = StatsPeriod::ALL.into_iter().enumerate().map(|(index, p)| {
            ui::segment(("stats-period", index), p.name(), p == period).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.stats_period = p;
                    cx.notify();
                },
            ))
        });
        let switcher = ui::segmented().children(periods).into_any_element();
        if model.stats_events.is_empty() {
            return titled_card(
                "Overview",
                Some(switcher),
                placeholder("Stats appear once Jobs have run."),
            )
            .flex_1()
            .into_any_element();
        }
        let today = jiff::Timestamp::try_from(now)
            .map(|t| t.to_zoned_datetime(tz.clone()).date())
            .unwrap_or_default();
        let shown = series(&stats.buckets, period, today, SHOWN);
        let current = shown[SHOWN - 1];
        let previous = shown[SHOWN - 2];
        let kpi = |name: &'static str, count: fn(&StatsBucket) -> usize, up_is_good: bool| {
            ui::stat(name, count(&current).to_string()).flex_1().child(
                h_flex()
                    .gap_1()
                    .child(ui::change(count(&current), count(&previous), up_is_good))
                    .child(ui::label(format!(
                        "vs last {}",
                        period.name().to_lowercase()
                    ))),
            )
        };
        let overview = titled_card(
            "Overview",
            Some(switcher),
            h_flex()
                .gap_4()
                .child(kpi("Processed", |b| b.processed, true))
                .child(kpi("Published", |b| b.published(), true))
                .child(kpi("Scheduled", |b| b.scheduled, true))
                .child(kpi("Failed", |b| b.failed, false))
                .child(
                    v_flex()
                        .flex_none()
                        .w(px(180.))
                        .gap_1()
                        .pl_4()
                        .border_l_1()
                        .border_color(Palette::border())
                        .child(ui::fact("Avg download", duration(stats.average_download)))
                        .child(ui::fact("Avg upload", duration(stats.average_upload)))
                        .child(ui::fact(
                            format!("Total, {SHOWN} {}s", period.name().to_lowercase()),
                            shown
                                .iter()
                                .map(|b| b.published())
                                .sum::<usize>()
                                .to_string(),
                        )),
                ),
        )
        .flex_none();

        let groups: Vec<Bars> = shown
            .iter()
            .map(|b| Bars {
                label: short_label(period, b.start).into(),
                first: b.reels as f64,
                second: b.page_videos as f64,
            })
            .collect();
        let legend = h_flex()
            .gap_3()
            .child(legend_key(Palette::white().into(), "Reels"))
            .child(legend_key(
                ui::hatched(Palette::light_grey()),
                "Page Videos",
            ))
            .into_any_element();
        let published =
            titled_card("Published", Some(legend), ui::bar_chart(&groups, px(170.))).flex_1();

        let library = &model.library;
        let usage = library
            .usage
            .or_else(|| stats.library_usage.last().map(|p| p.bytes));
        let gauge: AnyElement = match usage {
            None => placeholder("The Library hasn't been measured yet."),
            Some(bytes) => {
                let fraction = if library.cap == 0 {
                    1.0
                } else {
                    bytes as f32 / library.cap as f32
                };
                h_flex()
                    .gap_4()
                    .child(ui::ring_gauge(
                        fraction,
                        library.over_cap(),
                        px(150.),
                        percent(fraction),
                        "of cap",
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(legend_row(
                                Palette::white().into(),
                                "Used",
                                human_size(bytes),
                            ))
                            .child(legend_row(
                                ui::hatched(Palette::muted()),
                                "Free",
                                human_size(library.cap.saturating_sub(bytes)),
                            ))
                            .child(legend_row(
                                Palette::dim().into(),
                                "Cap",
                                human_size(library.cap),
                            )),
                    )
                    .into_any_element()
            }
        };
        let gauge_card = titled_card("Library", None, gauge).w(px(380.)).flex_none();

        let day_stats = model.stats(StatsPeriod::Day, &tz, now);
        let weeks = 40;
        let activity = titled_card(
            "Activity",
            Some(ui::label(format!("Jobs per day, last {weeks} weeks")).into_any_element()),
            waffle_grid(&day_stats.buckets, today, weeks),
        )
        .flex_1();

        let failures: AnyElement = if stats.failures.is_empty() {
            placeholder("No failures.")
        } else {
            let most = stats
                .failures
                .iter()
                .map(|f| f.count)
                .max()
                .unwrap_or(1)
                .max(1);
            v_flex()
                .gap_2()
                .children(stats.failures.iter().enumerate().map(|(rank, f)| {
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .justify_between()
                                .text_xs()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_color(Palette::muted())
                                                .child(format!("{:02}", rank + 1)),
                                        )
                                        .child(f.category.name()),
                                )
                                .child(div().text_color(Palette::bad()).child(f.count.to_string())),
                        )
                        .child(
                            ui::meter(f.count as f32 / most as f32, Palette::light_grey())
                                .h(px(4.)),
                        )
                }))
                .into_any_element()
        };
        let failures_card = titled_card("Failures by cause", None, failures)
            .w(px(380.))
            .flex_none();

        let rows = shown.iter().rev().map(|b| {
            count_row(
                bucket_label(period, b.start),
                [b.processed, b.reels, b.page_videos, b.scheduled, b.failed],
                false,
            )
        });
        let table = v_flex()
            .child(count_row(
                period.name().to_owned(),
                ["Processed", "Reels", "Page Videos", "Scheduled", "Failed"],
                true,
            ))
            .children(rows);

        div()
            .id("stats")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap(GAP)
                    .child(overview)
                    .child(
                        h_flex()
                            .items_stretch()
                            .gap(GAP)
                            .child(published)
                            .child(gauge_card),
                    )
                    .child(
                        h_flex()
                            .items_stretch()
                            .gap(GAP)
                            .child(activity)
                            .child(failures_card),
                    )
                    .child(titled_card("Counts", None, table)),
            )
            .into_any_element()
    }
}

/// The last `count` buckets up to the period that contains `today`, empty
/// periods included, oldest first.
fn series(
    buckets: &[StatsBucket],
    period: StatsPeriod,
    today: Date,
    count: usize,
) -> Vec<StatsBucket> {
    let mut start = period_start(period, today);
    let mut shown = Vec::with_capacity(count);
    for _ in 0..count {
        shown.push(
            buckets
                .iter()
                .find(|b| b.start == start)
                .copied()
                .unwrap_or(StatsBucket {
                    start,
                    processed: 0,
                    reels: 0,
                    page_videos: 0,
                    scheduled: 0,
                    failed: 0,
                }),
        );
        let back = match period {
            StatsPeriod::Day => 1.day(),
            StatsPeriod::Week => 1.week(),
            StatsPeriod::Month => 1.month(),
        };
        start = start.checked_sub(back).unwrap_or(start);
    }
    shown.reverse();
    shown
}

fn period_start(period: StatsPeriod, day: Date) -> Date {
    match period {
        StatsPeriod::Day => day,
        StatsPeriod::Week => {
            let back = i64::from(day.weekday().to_monday_zero_offset());
            day.checked_sub(back.days()).unwrap_or(day)
        }
        StatsPeriod::Month => day.first_of_month(),
    }
}

/// One square per day, a column per week (Monday on top), brighter the more
/// Jobs that day: processed, published and failed together.
fn waffle_grid(days: &[StatsBucket], today: Date, weeks: usize) -> AnyElement {
    let first = period_start(StatsPeriod::Week, today)
        .checked_sub(((weeks - 1) as i64).weeks())
        .unwrap_or(today);
    let count = |day: Date| {
        days.iter()
            .find(|b| b.start == day)
            .map_or(0, |b| b.processed + b.published() + b.failed)
    };
    let busiest = days
        .iter()
        .map(|b| b.processed + b.published() + b.failed)
        .max()
        .unwrap_or(0)
        .max(1);
    let mut columns = Vec::with_capacity(weeks);
    let mut months = Vec::with_capacity(weeks);
    for week in 0..weeks {
        let monday = first.checked_add((week as i64).weeks()).unwrap_or(first);
        let column = (0..7)
            .map(|d| {
                let day = monday.checked_add((d as i64).days()).unwrap_or(monday);
                (day <= today).then(|| count(day) as f32 / busiest as f32)
            })
            .collect();
        columns.push(column);
        let label = (monday.day() <= 7).then(|| monday.strftime("%b").to_string());
        months.push(label);
    }
    let cell = px(16.);
    v_flex()
        .gap_1()
        .child(ui::waffle(&columns, cell))
        .child(h_flex().gap(px(3.)).children(months.into_iter().map(|m| {
            div()
                .w(cell)
                .flex_none()
                .whitespace_nowrap()
                .child(ui::label(m.unwrap_or_default()))
        })))
        .child(
            h_flex()
                .gap_1()
                .pt_1()
                .child(ui::label("Less"))
                .children([0.0, 0.3, 0.6, 1.0].map(|v| ui::waffle(&[vec![Some(v)]], px(10.))))
                .child(ui::label("More")),
        )
        .into_any_element()
}

fn legend_key(fill: gpui::Background, name: &'static str) -> impl IntoElement {
    h_flex()
        .gap_1()
        .child(div().size(px(10.)).bg(fill))
        .child(ui::label(name))
}

fn legend_row(fill: gpui::Background, name: &'static str, value: String) -> impl IntoElement {
    h_flex()
        .justify_between()
        .text_xs()
        .child(
            h_flex()
                .gap_2()
                .child(div().size(px(10.)).bg(fill))
                .child(div().text_color(Palette::text()).child(name)),
        )
        .child(div().text_color(Palette::muted()).child(value))
}

fn short_label(period: StatsPeriod, start: Date) -> String {
    match period {
        StatsPeriod::Day | StatsPeriod::Week => start.strftime("%-d/%-m").to_string(),
        StatsPeriod::Month => start.strftime("%b").to_string(),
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

fn count_row(label: String, cells: [impl ToString; 5], header: bool) -> AnyElement {
    h_flex()
        .gap_2()
        .py_1()
        .border_b_1()
        .border_color(Palette::border())
        .text_xs()
        .text_color(if header {
            Palette::muted()
        } else {
            Palette::text()
        })
        .child(div().w(px(140.)).child(label))
        .children(cells.map(|c| div().w(px(110.)).text_right().child(c.to_string())))
        .into_any_element()
}

/// "34%", or "0.4%" below 10%, so a nearly empty Library doesn't read 0%.
fn percent(fraction: f32) -> String {
    let pct = fraction * 100.0;
    if pct > 0.0 && pct < 10.0 {
        format!("{pct:.1}%")
    } else {
        format!("{pct:.0}%")
    }
}
