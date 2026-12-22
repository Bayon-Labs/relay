//! The dashboard's building blocks: cards, segmented controls, tags, key
//! hints and the hand-drawn charts (hatched bars, waffle grids, ring
//! gauges). They only draw; colours and sizes come from [`crate::theme`].

use std::ops::Range;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Div, ElementId, HighlightStyle, Hsla,
    InteractiveElement as _, InteractiveText, IntoElement, ParentElement as _, PathBuilder, Pixels,
    SharedString, Stateful, Styled as _, StyledText, UnderlineStyle, canvas, div, ease_out_quint,
    linear_color_stop, linear_gradient, pattern_slash, point, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::{h_flex, v_flex};

use crate::theme::{CARD_RADIUS, CONTROL_RADIUS, NUMBER_SIZE, Palette};

/// A bordered card on the canvas.
pub fn card() -> Div {
    v_flex()
        .min_w_0()
        .min_h_0()
        .bg(Palette::card())
        .border_1()
        .border_color(Palette::border())
        .rounded(CARD_RADIUS)
        .overflow_hidden()
}

/// A row of segments, such as `Day Week Month`.
pub fn segmented() -> Div {
    h_flex().gap_0p5().flex_wrap()
}

/// One segment. The active one has a white outline and white text; the rest
/// are muted, with no fill. Attach `on_click` to it.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_2()
        .py(px(3.))
        .text_xs()
        .rounded(CONTROL_RADIUS)
        .border_1()
        .cursor_pointer()
        .when(active, |this| {
            this.border_color(Palette::white())
                .text_color(Palette::white())
        })
        .when(!active, |this| {
            this.border_color(Hsla::transparent_black())
                .text_color(Palette::muted())
                .hover(|style| style.text_color(Palette::text()).bg(Palette::hover()))
        })
        .child(label.into())
}

/// A segment that can't be picked right now.
pub fn segment_disabled(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_2()
        .py(px(3.))
        .text_xs()
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(Hsla::transparent_black())
        .text_color(Palette::dim().blend(Palette::muted().opacity(0.5)))
        .child(label.into())
}

/// A small outlined status chip.
pub fn tag(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .text_xs()
        .rounded(px(3.))
        .border_1()
        .border_color(color.opacity(0.45))
        .bg(color.opacity(0.06))
        .text_color(color)
        .child(text.into())
}

/// A keyboard hint, such as `⌘V`.
pub fn key_hint(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px_1()
        // Fits inside a small (24px) input: 14px line + 2px border.
        .text_size(px(10.))
        .line_height(px(14.))
        .rounded(px(3.))
        .border_1()
        .border_color(Palette::border_strong())
        .text_color(Palette::muted())
        .child(keys.into())
}

/// Small, muted label text.
pub fn label(text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(Palette::muted())
        .child(text.into())
}

/// Muted placeholder text for an empty card.
pub fn placeholder(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_sm()
        .text_color(Palette::muted())
        .child(text.into())
        .into_any_element()
}

/// A key number with its label above it.
pub fn stat(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    v_flex().gap_0p5().child(label(name)).child(
        div()
            .text_size(NUMBER_SIZE)
            .line_height(relative(1.2))
            .text_color(Palette::white())
            .child(value.into()),
    )
}

/// The mark in the top bar: a tiny waffle.
pub fn mark() -> Div {
    let cell = |on: bool| {
        div().size(px(6.)).rounded(px(1.)).bg(if on {
            Palette::white()
        } else {
            Palette::muted()
        })
    };
    v_flex()
        .gap(px(2.))
        .child(h_flex().gap(px(2.)).child(cell(true)).child(cell(false)))
        .child(h_flex().gap(px(2.)).child(cell(false)).child(cell(true)))
}

/// A diagonal-hatched fill, for a chart's second series.
pub fn hatched(color: Hsla) -> gpui::Background {
    pattern_slash(color, 1.5, 3.)
}

/// A horizontal meter: `fill` (0 to 1) solid, the rest hatched.
pub fn meter(fill: f32, color: Hsla) -> Div {
    h_flex()
        .h(px(10.))
        .w_full()
        .gap(px(2.))
        .child(div().h_full().w(relative(fill.clamp(0., 1.))).bg(color))
        .child(div().h_full().flex_1().bg(hatched(Palette::dim())))
}

/// A [`meter`] for work still going. The white part slides to each new
/// value instead of jumping, and a light grows from its edge to the far end
/// and fades, over and over, so it never looks stuck.
pub fn live_meter(id: &'static str, fill: f32, color: Hsla) -> Div {
    let (from, to) = slide(id, fill.clamp(0., 1.));
    let slide = Animation::new(SLIDE).with_easing(ease_out_quint());
    let grow = Animation::new(Duration::from_millis(1600))
        .repeat()
        .with_easing(ease_out_quint());
    let glow = Hsla {
        a: 0.3,
        ..Palette::white()
    };
    let stretch = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .bg(linear_gradient(
            90.,
            linear_color_stop(glow, 0.),
            linear_color_stop(Hsla { a: 0.05, ..glow }, 1.),
        ))
        .with_animation(id, grow, |this, delta| {
            this.w(relative(delta)).opacity(1. - delta * delta)
        });
    h_flex()
        .h(px(10.))
        .w_full()
        .child(div().h_full().bg(color).with_animation(
            ElementId::NamedInteger(format!("{id}-fill").into(), u64::from(to.to_bits())),
            slide,
            move |this, delta| this.w(relative(from + (to - from) * delta)),
        ))
        .child(
            div()
                .relative()
                .h_full()
                .flex_1()
                .bg(hatched(Palette::dim()))
                .child(stretch),
        )
}

const SLIDE: Duration = Duration::from_millis(500);

thread_local! {
    /// Each live meter's last slide: from, to, and when it started.
    static SLIDES: std::cell::RefCell<std::collections::HashMap<&'static str, (f32, f32, std::time::Instant)>> =
        Default::default();
}

/// Where meter `id` slides from and to, now that it should show `fill`:
/// from wherever it is drawn at the moment, so a new value mid-slide
/// carries on smoothly.
fn slide(id: &'static str, fill: f32) -> (f32, f32) {
    SLIDES.with_borrow_mut(|slides| {
        let now = std::time::Instant::now();
        let (from, to, started) = *slides.entry(id).or_insert((fill, fill, now));
        if to == fill {
            return (from, to);
        }
        let t = (now - started).as_secs_f32() / SLIDE.as_secs_f32();
        let eased = ease_out_quint()(t.min(1.));
        let shown = from + (to - from) * eased;
        slides.insert(id, (shown, fill, now));
        (shown, fill)
    })
}

/// One bar group of a two-series bar chart.
pub struct Bars {
    pub label: SharedString,
    /// Drawn solid white.
    pub first: f64,
    /// Drawn hatched in light grey.
    pub second: f64,
}

/// A bar chart of two series side by side: the first solid, the second
/// hatched, with a value axis on the left.
pub fn bar_chart(groups: &[Bars], height: Pixels) -> Div {
    let max = groups
        .iter()
        .map(|g| g.first.max(g.second))
        .fold(0.0, f64::max)
        .max(1.0);
    let top = nice_ceiling(max);
    let ticks = [top, top * 0.5, 0.0];
    let axis = v_flex()
        .h(height)
        .justify_between()
        .items_end()
        .pr_1()
        .children(ticks.map(|t| label(format_tick(t))));
    let bar = |value: f64, fill: gpui::Background| {
        div()
            .w(px(14.))
            .h(relative((value / top) as f32))
            .min_h(px(if value > 0.0 { 2. } else { 0. }))
            .bg(fill)
    };
    let columns = groups.iter().map(|g| {
        v_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                h_flex()
                    .h(height)
                    .items_end()
                    .gap(px(3.))
                    .child(bar(g.first, Palette::white().into()))
                    .child(bar(g.second, hatched(Palette::light_grey()))),
            )
            .child(label(g.label.clone()).whitespace_nowrap())
    });
    h_flex().w_full().items_start().child(axis).child(
        h_flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .border_l_1()
            .border_color(Palette::border())
            .children(columns),
    )
}

fn nice_ceiling(max: f64) -> f64 {
    if max <= 4.0 {
        return 4.0;
    }
    let magnitude = 10f64.powf(max.log10().floor());
    for step in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if step * magnitude >= max {
            return step * magnitude;
        }
    }
    10.0 * magnitude
}

fn format_tick(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// A waffle grid: one column per inner `Vec`, one small square per value
/// (0 to 1), brighter the larger. `None` draws nothing (a day not yet come).
pub fn waffle(columns: &[Vec<Option<f32>>], cell: Pixels) -> Div {
    h_flex()
        .gap(px(3.))
        .items_start()
        .children(columns.iter().map(|column| {
            v_flex().gap(px(3.)).children(column.iter().map(|value| {
                let square = div().size(cell).rounded(px(1.));
                match value {
                    None => square,
                    Some(v) if *v <= 0.0 => square.bg(Palette::dim()),
                    Some(v) => square.bg(Palette::white().opacity(0.3 + 0.7 * v.min(1.0))),
                }
            }))
        }))
}

/// A ring gauge: `fraction` of the ring solid white, the rest drawn as fine
/// ticks, with `center` (a big percentage) and `caption` inside.
pub fn ring_gauge(
    fraction: f32,
    over: bool,
    size: Pixels,
    center: impl Into<SharedString>,
    caption: impl Into<SharedString>,
) -> Div {
    let fraction = fraction.clamp(0.0, 1.0);
    let fill = if over {
        Palette::bad()
    } else {
        Palette::white()
    };
    let ring = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = bounds.size.width.min(bounds.size.height) / 2.0 - px(8.);
            let thickness = px(10.);
            let at = |angle: f32, r: Pixels| {
                // Start at the top and go clockwise.
                let a = angle - std::f32::consts::FRAC_PI_2;
                point(center.x + r * a.cos(), center.y + r * a.sin())
            };
            // The unused part: radial ticks, like a hatched band.
            let ticks = 120;
            let mut path = PathBuilder::stroke(px(1.));
            for i in 0..ticks {
                let t = i as f32 / ticks as f32;
                if t < fraction {
                    continue;
                }
                let angle = t * std::f32::consts::TAU;
                path.move_to(at(angle, radius - thickness / 2.0));
                path.line_to(at(angle, radius + thickness / 2.0));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, Palette::muted().opacity(0.6));
            }
            // The used part: a solid arc.
            if fraction > 0.0 {
                let steps = (fraction * 180.0).ceil().max(2.0) as usize;
                let mut arc = PathBuilder::stroke(thickness);
                arc.move_to(at(0.0, radius));
                for i in 1..=steps {
                    let angle = fraction * std::f32::consts::TAU * i as f32 / steps as f32;
                    arc.line_to(at(angle, radius));
                }
                if let Ok(arc) = arc.build() {
                    window.paint_path(arc, fill);
                }
            }
            // A thin inner circle, as in the reference gauges.
            let mut inner = PathBuilder::stroke(px(1.));
            let r = radius - thickness - px(6.);
            inner.move_to(at(0.0, r));
            for i in 1..=120 {
                inner.line_to(at(i as f32 / 120.0 * std::f32::consts::TAU, r));
            }
            if let Ok(inner) = inner.build() {
                window.paint_path(inner, Palette::border_strong());
            }
        },
    )
    .absolute()
    .size_full();
    div().relative().flex_none().size(size).child(ring).child(
        v_flex()
            .absolute()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(NUMBER_SIZE + px(4.))
                    .text_color(if over {
                        Palette::bad()
                    } else {
                        Palette::white()
                    })
                    .child(center.into()),
            )
            .child(label(caption)),
    )
}

/// "↑ 25.0%" in green or "↓ 5.5%" in red: `now` against `before`.
pub fn change(now: usize, before: usize, up_is_good: bool) -> AnyElement {
    let (text, up) = match (now, before) {
        (n, b) if n == b => ("± 0%".to_owned(), None),
        (n, 0) => (format!("↑ {n} new"), Some(true)),
        (n, b) => {
            let pct = (n as f64 - b as f64) / b as f64 * 100.0;
            let arrow = if pct >= 0.0 { "↑" } else { "↓" };
            (format!("{arrow} {:.1}%", pct.abs()), Some(pct >= 0.0))
        }
    };
    let color = match up {
        None => Palette::muted(),
        Some(up) if up == up_is_good => Palette::good(),
        Some(_) => Palette::bad(),
    };
    div()
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// Two columns of label and value, for facts like the video's size.
pub fn fact(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    h_flex()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(div().text_color(Palette::muted()).child(name.into()))
        .child(
            div()
                .min_w_0()
                .text_color(Palette::text())
                .child(value.into()),
        )
}

/// Bold-ish small heading inside a card, such as "Page" in Post options.
pub fn field_label(text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(Palette::muted())
        .child(text.into())
}

/// `text` with every link in it underlined; ⌘-click opens the link.
pub fn linked_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> InteractiveText {
    let text: SharedString = text.into();
    let links = find_links(&text);
    let underline = HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        ..Default::default()
    };
    let styled =
        StyledText::new(text).with_highlights(links.iter().map(|(r, _)| (r.clone(), underline)));
    let ranges = links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, url)| url).collect();
    InteractiveText::new(id, styled).on_click(ranges, move |i, window, cx| {
        if window.modifiers().platform {
            cx.open_url(&urls[i]);
        }
    })
}

/// Byte ranges of the links in `text`, each with the URL to open. A link is
/// a word starting with http(s):// or a bare domain such as
/// developers.facebook.com/apps.
fn find_links(text: &str) -> Vec<(Range<usize>, String)> {
    text.split(char::is_whitespace)
        .filter_map(|word| {
            let word = word
                .trim_start_matches(['(', '"', '\''])
                .trim_end_matches(['.', ',', ';', ':', ')', '!', '?', '"', '\'']);
            let start = word.as_ptr() as usize - text.as_ptr() as usize;
            let url = if word.starts_with("http://") || word.starts_with("https://") {
                word.to_owned()
            } else if is_domain(word.split('/').next().unwrap_or_default()) {
                format!("https://{word}")
            } else {
                return None;
            };
            Some((start..start + word.len(), url))
        })
        .collect()
}

fn is_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let tld = labels.last().copied().unwrap_or_default();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::find_links;

    #[test]
    fn finds_links() {
        let text = "Go to developers.facebook.com/apps, then http://localhost:47863/cb. \
                    Not e.g. or Settings > Basic. or 9.1-https://x.de or main.rs.";
        let found: Vec<_> = find_links(text)
            .into_iter()
            .map(|(r, url)| (&text[r], url))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "developers.facebook.com/apps",
                    "https://developers.facebook.com/apps".to_owned()
                ),
                (
                    "http://localhost:47863/cb",
                    "http://localhost:47863/cb".to_owned()
                ),
                ("main.rs", "https://main.rs".to_owned()),
            ]
        );
    }
}
