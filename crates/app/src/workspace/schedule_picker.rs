//! The date and time picker in Post options, for scheduling a Job at Review.
//! Days outside Facebook's window are disabled, and a time picked outside it
//! is moved to its nearest end; the core checks the time again.

use std::time::{Duration, SystemTime};

use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::date_picker::{DatePickerEvent, DatePickerState, DateTime};
use gpui_component::time_field::TimePrecision;
use jiff::civil;
use jiff::tz::TimeZone;
use vidpipe_core::{Command, JobId, ScheduleWindow};

use super::Workspace;
use crate::job_view::reviewable;

/// The picker of the Job shown at Review, while it's scheduled.
pub(super) type SchedulePicker = (JobId, Entity<DatePickerState>, Subscription);

impl Workspace {
    /// Keeps a date and time picker for the shown Job while it's at Review
    /// with a scheduled time. Every pick is sent to the core, which saves it.
    pub(super) fn sync_schedule_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(pipeline) = &self.pipeline else {
            self.schedule = None;
            return;
        };
        let shown = self
            .shown_job(pipeline.read_model())
            .filter(|job| reviewable(job))
            .and_then(|job| Some((job.id, job.publish_at?, pipeline.schedule_window(job.id)?)));
        let Some((id, at, range)) = shown else {
            self.schedule = None;
            return;
        };
        if matches!(&self.schedule, Some((picking, _, _)) if *picking == id) {
            return;
        }
        let (first, last) = (
            to_civil(range.earliest).date(),
            to_civil(range.latest).date(),
        );
        let state = cx.new(|cx| {
            let mut state = DatePickerState::new(window, cx)
                .time_precision(TimePrecision::Minute)
                .disabled_matcher(move |day: &civil::Date| *day < first || *day > last);
            state.set_date_time(to_civil(at), window, cx);
            state
        });
        let subscription = cx.subscribe_in(
            &state,
            window,
            move |this, state, event: &DatePickerEvent, window, cx| {
                let DatePickerEvent::Change(DateTime::Single(Some(picked))) = event else {
                    return;
                };
                let Some(picked) = from_civil(*picked) else {
                    return;
                };
                let window_now = this
                    .pipeline
                    .as_ref()
                    .ok()
                    .and_then(|p| p.schedule_window(id));
                let Some(range) = window_now else {
                    return;
                };
                let at = clamp(picked, &range);
                if at != picked {
                    state.update(cx, |state, cx| {
                        state.set_date_time(to_civil(at), window, cx)
                    });
                }
                this.send(
                    Command::SetPublishTime {
                        job: id,
                        at: Some(at),
                    },
                    cx,
                );
            },
        );
        self.schedule = Some((id, state, subscription));
    }
}

/// The first time to offer when the Owner turns on scheduling: the window's
/// start, rounded up to the next quarter hour.
pub fn first_offer(range: &ScheduleWindow) -> SystemTime {
    let quarter = 15 * 60;
    let secs = range
        .earliest
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let rounded = SystemTime::UNIX_EPOCH + Duration::from_secs(secs.div_ceil(quarter) * quarter);
    clamp(rounded, range)
}

/// `at`, moved inside the window. Picks are to the minute, so the window's
/// start is rounded up to the next minute.
fn clamp(at: SystemTime, range: &ScheduleWindow) -> SystemTime {
    let earliest = round_up_to_minute(range.earliest);
    if at < earliest {
        earliest
    } else if at > range.latest {
        range.latest
    } else {
        at
    }
}

fn round_up_to_minute(at: SystemTime) -> SystemTime {
    let secs = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs.div_ceil(60) * 60)
}

fn to_civil(at: SystemTime) -> civil::DateTime {
    jiff::Timestamp::try_from(at)
        .map(|t| t.to_zoned_datetime(TimeZone::system()).datetime())
        .unwrap_or_default()
}

fn from_civil(at: civil::DateTime) -> Option<SystemTime> {
    let zoned = at.to_zoned_datetime(TimeZone::system()).ok()?;
    SystemTime::try_from(zoned.timestamp()).ok()
}
