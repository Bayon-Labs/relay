//! The Review preview: the shown Job's video, played in place of its poster,
//! and a viewer that fills the window with full controls. On macOS AVPlayer
//! decodes the video (and plays its sound); each frame is drawn with GPUI's
//! `surface`. Elsewhere only the poster is shown, and the system player opens.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ObjectFit, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Window, anchored,
    deferred, div, img, point, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::theme::{CONTROL_RADIUS, Palette};

const HEIGHT: f32 = 200.;
/// How far the skip buttons and the arrow keys jump, in seconds.
const SKIP: f64 = 5.;
/// What the speed button steps through.
const SPEEDS: [f32; 5] = [1., 1.25, 1.5, 2., 0.5];
/// How long a jump may take to show its picture before the next one is sent.
const LANDING: Duration = Duration::from_millis(300);

pub struct InlinePlayer {
    file: PathBuf,
    poster: Option<PathBuf>,
    /// Width over height, for letterboxing.
    ratio: f32,
    av: Option<av::Player>,
    frame: Option<av::Frame>,
    /// Whether it should be playing. AVPlayer stops by itself at the end.
    playing: bool,
    /// Where to jump next, and the jump whose picture hasn't come yet. One is
    /// sent at a time, or a quick drag would cancel each before it's drawn.
    jump: Option<f64>,
    landing: Option<(f64, Instant)>,
    speed: f32,
    volume: f32,
    muted: bool,
    looping: bool,
    viewer: Option<Viewer>,
}

/// The viewer that fills the window.
struct Viewer {
    focus: FocusHandle,
    /// What had the focus before, to give it back.
    before: Option<FocusHandle>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// Whether the seek bar is held: then the video follows it.
    dragging: bool,
    _changes: [Subscription; 2],
}

impl InlinePlayer {
    pub fn new(file: PathBuf, poster: Option<PathBuf>, ratio: f32) -> Self {
        Self {
            av: av::Player::open(&file),
            frame: None,
            file,
            poster,
            ratio,
            playing: false,
            jump: None,
            landing: None,
            speed: 1.,
            volume: 1.,
            muted: false,
            looping: false,
            viewer: None,
        }
    }

    /// Shows this video, if it isn't the one shown: another Job's, or the same
    /// Job's once it's dubbed. The viewer stays open.
    pub fn show(
        &mut self,
        file: PathBuf,
        poster: Option<PathBuf>,
        ratio: f32,
        cx: &mut Context<Self>,
    ) {
        if self.file == file {
            return;
        }
        self.av = av::Player::open(&file);
        self.file = file;
        self.poster = poster;
        self.ratio = ratio;
        self.frame = None;
        self.playing = false;
        self.jump = None;
        self.landing = None;
        self.set_sound();
        cx.notify();
    }

    /// Whether the viewer is open.
    pub fn viewing(&self) -> bool {
        self.viewer.is_some()
    }

    fn length(&self) -> f64 {
        self.av.as_ref().map_or(0., av::Player::length)
    }

    /// Where the video is, or is about to be.
    fn position(&self) -> f64 {
        self.jump
            .or(self.landing.map(|(to, _)| to))
            .or_else(|| self.av.as_ref().map(av::Player::time))
            .unwrap_or(0.)
    }

    fn dragging(&self) -> bool {
        self.viewer.as_ref().is_some_and(|v| v.dragging)
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(av) = &self.av else {
            return cx.open_with_system(&self.file);
        };
        self.playing = !self.playing;
        if self.playing {
            av.play(self.speed);
            // From the start once it has ended.
            if self.length() > 0. && self.position() >= self.length() - 0.05 {
                self.jump = Some(0.);
            }
        } else {
            av.pause();
        }
        cx.notify();
    }

    fn jump_to(&mut self, to: f64, cx: &mut Context<Self>) {
        self.jump = Some(to.clamp(0., self.length()));
        cx.notify();
    }

    fn set_sound(&self) {
        if let Some(av) = &self.av {
            av.set_sound(self.volume, self.muted);
        }
    }

    fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        self.muted = false;
        self.set_sound();
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.set_sound();
        cx.notify();
    }

    fn next_speed(&mut self, cx: &mut Context<Self>) {
        let at = SPEEDS.iter().position(|s| *s == self.speed).unwrap_or(0);
        self.speed = SPEEDS[(at + 1) % SPEEDS.len()];
        if let Some(av) = &self.av
            && self.playing
        {
            av.play(self.speed);
        }
        cx.notify();
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.looping = !self.looping;
        cx.notify();
    }

    /// Takes the newest picture, sends the next jump, and notices the end.
    /// Called for every drawn frame.
    fn advance(&mut self) {
        let dragging = self.dragging();
        let Some(av) = &self.av else {
            return;
        };
        if let Some(frame) = av.next_frame() {
            self.frame = Some(frame);
            // While it plays, pictures from before the jump still come in.
            self.landing
                .take_if(|(to, _)| (av.time() - *to).abs() < 0.5);
        }
        self.landing.take_if(|(_, sent)| sent.elapsed() > LANDING);
        if self.landing.is_none()
            && let Some(to) = self.jump.take()
        {
            av.seek(to);
            self.landing = Some((to, Instant::now()));
            if self.playing && !dragging {
                av.play(self.speed);
            }
        }
        if self.playing && !dragging && self.landing.is_none() && !av.running() {
            if self.looping && av.length() > 0. {
                self.jump = Some(0.);
            } else {
                self.playing = false;
            }
        }
    }

    /// The video's newest picture, or its poster before the first.
    fn picture(&self) -> Option<AnyElement> {
        if let Some(frame) = &self.frame {
            return Some(av::picture(frame));
        }
        let poster = self.poster.clone()?;
        Some(
            img(poster)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        )
    }

    fn open_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.av.is_none() {
            return cx.open_with_system(&self.file);
        }
        let seek = cx.new(|_| SliderState::new().max(1.).step(0.01));
        let volume = cx.new(|_| {
            SliderState::new()
                .max(1.)
                .step(0.01)
                .default_value(self.volume)
        });
        let changes = [
            cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(to) => this.drag(f64::from(to.end()), cx),
                SliderEvent::Release(_) => this.end_drag(cx),
            }),
            cx.subscribe(&volume, |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(volume) = event {
                    this.set_volume(volume.end(), cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        self.viewer = Some(Viewer {
            before: window.focused(cx),
            focus: focus.clone(),
            seek,
            volume,
            dragging: false,
            _changes: changes,
        });
        window.focus(&focus, cx);
        // Not watched yet: it's opened to be watched.
        if !self.playing && self.position() == 0. {
            self.toggle(cx);
        }
        cx.notify();
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_drag(cx);
        if let Some(before) = self.viewer.take().and_then(|v| v.before) {
            window.focus(&before, cx);
        }
        cx.notify();
    }

    /// The seek bar is held at `to`: the picture follows it, in silence.
    fn drag(&mut self, to: f64, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            viewer.dragging = true;
        }
        if let Some(av) = &self.av {
            av.pause();
        }
        self.jump_to(to, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            viewer.dragging = false;
        }
        if let Some(av) = &self.av
            && self.playing
        {
            av.play(self.speed);
        }
        cx.notify();
    }

    fn on_viewer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, held) = (&event.keystroke, event.is_held);
        let modifiers = key.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        match key.key.as_str() {
            "left" => self.jump_to(self.position() - SKIP, cx),
            "right" => self.jump_to(self.position() + SKIP, cx),
            "up" => self.set_volume(self.volume + 0.05, cx),
            "down" => self.set_volume(self.volume - 0.05, cx),
            // Held down, these would flicker.
            "space" | "k" | "m" | "l" | "escape" if held => {}
            "space" | "k" => self.toggle(cx),
            "m" => self.toggle_mute(cx),
            "l" => self.toggle_loop(cx),
            "escape" => self.close_viewer(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The seek and volume bars follow the video. Set only when they differ:
    /// each change draws the window again.
    fn sync_bars(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        let (at, length) = (self.position() as f32, self.length() as f32);
        viewer.seek.update(cx, |bar, cx| {
            if length > 0. && bar.max_value() != length {
                bar.set_max(length, window, cx);
            }
            if !viewer.dragging && bar.value().end() != at {
                bar.set_value(at, window, cx);
            }
        });
        let volume = if self.muted { 0. } else { self.volume };
        viewer.volume.update(cx, |bar, cx| {
            if bar.value().end() != volume {
                bar.set_value(volume, window, cx);
            }
        });
    }

    fn render_viewer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let viewer = self.viewer.as_ref()?;
        let size = window.viewport_size();
        let control = |id: &'static str, icon: IconName, name: &'static str| {
            Button::new(id)
                .ghost()
                .icon(icon)
                .tooltip(name)
                .accessibility_label(name)
        };
        let left = h_flex()
            .gap_1()
            .items_center()
            .child(
                control(
                    "viewer-back",
                    IconName::RotateCcw,
                    "Back 5 seconds (\u{2190})",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.jump_to(this.position() - SKIP, cx);
                })),
            )
            .child(
                if self.playing {
                    control("viewer-play", IconName::Pause, "Pause (Space)")
                } else {
                    control("viewer-play", IconName::Play, "Play (Space)")
                }
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx))),
            )
            .child(
                control(
                    "viewer-forward",
                    IconName::RotateCw,
                    "Forward 5 seconds (\u{2192})",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.jump_to(this.position() + SKIP, cx);
                })),
            )
            .child(div().pl_2().text_sm().child(format!(
                "{} / {}",
                clock(self.position()),
                clock(self.length())
            )));
        let right = h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("viewer-speed")
                    .ghost()
                    .label(format!("{}\u{d7}", self.speed))
                    .tooltip("Speed")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next_speed(cx))),
            )
            .child(
                control("viewer-loop", IconName::Repeat, "Loop (L)")
                    .selected(self.looping)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_loop(cx))),
            )
            .child(
                if self.muted || self.volume == 0. {
                    control("viewer-mute", IconName::VolumeX, "Unmute (M)")
                } else {
                    control("viewer-mute", IconName::Volume2, "Mute (M)")
                }
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_mute(cx))),
            )
            .child(
                div().w(px(96.)).pr_2().child(
                    Slider::new(&viewer.volume)
                        .horizontal()
                        .accessibility_label("Volume"),
                ),
            )
            .child(
                control("viewer-close", IconName::Minimize, "Close (Esc)").on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.close_viewer(window, cx)),
                ),
            );
        let whole = v_flex()
            .id("viewer")
            .track_focus(&viewer.focus)
            // Before the buttons and bars, whichever was used last.
            .capture_key_down(cx.listener(Self::on_viewer_key))
            .occlude()
            .w(size.width)
            .h(size.height)
            .bg(gpui::black())
            .text_color(Palette::text())
            .child(
                div()
                    .id("viewer-picture")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx)))
                    .child(div().absolute().inset_0().children(self.picture())),
            )
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .gap_2()
                    .px_6()
                    .pt_4()
                    .pb_3()
                    .bg(Palette::canvas())
                    .child(
                        Slider::new(&viewer.seek)
                            .horizontal()
                            .accessibility_label("Position"),
                    )
                    .child(h_flex().justify_between().child(left).child(right)),
            );
        // Over the whole window, but under dialogs (10 and up).
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(whole))
                .with_priority(1)
                .into_any_element(),
        )
    }
}

impl Render for InlinePlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.advance();
        // Also until a new video's first picture is in, as its length isn't known.
        let opening = self.viewing() && self.frame.is_none();
        if self.playing || opening || self.jump.is_some() || self.landing.is_some() {
            window.request_animation_frame();
        }
        self.sync_bars(window, cx);
        let controls = h_flex()
            .absolute()
            .bottom_2()
            .left_2()
            .right_2()
            .justify_between()
            .child(
                Button::new("preview-play")
                    .xsmall()
                    .icon(if self.playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .tooltip(if self.playing { "Pause" } else { "Play" })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        // Or the picture behind it would be clicked as well.
                        cx.stop_propagation();
                        this.toggle(cx);
                    })),
            )
            .child(
                Button::new("preview-expand")
                    .xsmall()
                    .icon(IconName::Maximize)
                    .tooltip("Full screen")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_viewer(window, cx);
                    })),
            );
        let small = h_flex()
            .id("preview")
            .relative()
            .justify_center()
            .w_full()
            .h(px(HEIGHT))
            .flex_none()
            .rounded(CONTROL_RADIUS)
            .border_1()
            .border_color(Palette::border())
            .overflow_hidden()
            .bg(Palette::canvas())
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx)))
            .child(
                div()
                    .h(px(HEIGHT))
                    .w(px(HEIGHT * self.ratio))
                    .flex_none()
                    .children(self.picture()),
            )
            .child(controls);
        div()
            .w_full()
            .flex_none()
            .child(small)
            .children(self.render_viewer(window, cx))
    }
}

/// `0:07`, or `1:02:03` for an hour or more.
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

#[cfg(target_os = "macos")]
mod av {
    use std::path::Path;
    use std::ptr::NonNull;

    use gpui::{AnyElement, IntoElement as _, ObjectFit, Styled as _};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread as _, MainThreadMarker};
    use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVPlayerItemVideoOutput};
    use objc2_core_foundation::CFRetained;
    use objc2_core_media::{CMTime, kCMTimeZero};
    use objc2_core_video::{
        CVPixelBuffer, kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

    pub type Frame = CFRetained<CVPixelBuffer>;

    pub fn picture(frame: &Frame) -> AnyElement {
        gpui::surface(frame.clone())
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    }

    /// An AVPlayer for one file, with a video output that hands out frames in
    /// the one pixel format GPUI's `surface` draws. Dropping it stops it.
    pub struct Player {
        player: Retained<AVPlayer>,
        item: Retained<AVPlayerItem>,
        output: Retained<AVPlayerItemVideoOutput>,
    }

    impl Player {
        pub fn open(file: &Path) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let path = NSString::from_str(file.to_str()?);
            // SAFETY: plain AVFoundation calls on the main thread, with
            // arguments of the types the headers declare.
            unsafe {
                let url = NSURL::fileURLWithPath(&path);
                let item = AVPlayerItem::playerItemWithURL(&url, mtm);
                // CFString keys are toll-free bridged to NSString.
                let format_key: &NSString =
                    &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
                let metal_key: &NSString =
                    &*(kCVPixelBufferMetalCompatibilityKey as *const _ as *const NSString);
                let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
                let metal = NSNumber::new_bool(true);
                let attributes: Retained<NSDictionary<NSString, AnyObject>> =
                    NSDictionary::from_slices(
                        &[format_key, metal_key],
                        &[format.as_ref() as &AnyObject, metal.as_ref() as &AnyObject],
                    );
                let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                    AVPlayerItemVideoOutput::alloc(),
                    Some(&attributes),
                );
                item.addOutput(&output);
                let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
                Some(Self {
                    player,
                    item,
                    output,
                })
            }
        }

        /// Whether it's playing: false once it has ended.
        pub fn running(&self) -> bool {
            // SAFETY: a property read on the main thread.
            unsafe { self.player.rate() != 0.0 }
        }

        pub fn play(&self, speed: f32) {
            // SAFETY: as above.
            unsafe { self.player.setRate(speed) }
        }

        pub fn pause(&self) {
            // SAFETY: as above.
            unsafe { self.player.pause() }
        }

        /// In seconds.
        pub fn time(&self) -> f64 {
            // SAFETY: as above.
            let time = unsafe { self.item.currentTime().seconds() };
            if time.is_finite() { time } else { 0. }
        }

        /// In seconds; 0 until the file is read.
        pub fn length(&self) -> f64 {
            // SAFETY: as above.
            let length = unsafe { self.item.duration().seconds() };
            if length.is_finite() { length } else { 0. }
        }

        /// Jumps to the very frame at `to` seconds.
        pub fn seek(&self, to: f64) {
            // SAFETY: as above.
            unsafe {
                self.player.seekToTime_toleranceBefore_toleranceAfter(
                    CMTime::with_seconds(to, 600),
                    kCMTimeZero,
                    kCMTimeZero,
                );
            }
        }

        pub fn set_sound(&self, volume: f32, muted: bool) {
            // SAFETY: as above.
            unsafe {
                self.player.setVolume(volume);
                self.player.setMuted(muted);
            }
        }

        /// The frame for the current time, if it's new since the last call.
        pub fn next_frame(&self) -> Option<Frame> {
            // SAFETY: as above; `copyPixelBuffer` returns +1, which
            // `CFRetained::from_raw` takes over.
            unsafe {
                let time: CMTime = self.item.currentTime();
                if !self.output.hasNewPixelBufferForItemTime(time) {
                    return None;
                }
                let buffer = self
                    .output
                    .copyPixelBufferForItemTime_itemTimeForDisplay(time, std::ptr::null_mut())?;
                let raw = Retained::into_raw(buffer);
                Some(CFRetained::from_raw(NonNull::new(raw)?))
            }
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            self.pause();
        }
    }
}

/// No player off macOS: `open` never gives one.
#[cfg(not(target_os = "macos"))]
mod av {
    use std::path::Path;

    use gpui::AnyElement;

    pub enum Frame {}
    pub enum Player {}

    pub fn picture(frame: &Frame) -> AnyElement {
        match *frame {}
    }

    impl Player {
        pub fn open(_: &Path) -> Option<Self> {
            None
        }
        pub fn running(&self) -> bool {
            match *self {}
        }
        pub fn play(&self, _: f32) {
            match *self {}
        }
        pub fn pause(&self) {
            match *self {}
        }
        pub fn time(&self) -> f64 {
            match *self {}
        }
        pub fn length(&self) -> f64 {
            match *self {}
        }
        pub fn seek(&self, _: f64) {
            match *self {}
        }
        pub fn set_sound(&self, _: f32, _: bool) {
            match *self {}
        }
        pub fn next_frame(&self) -> Option<Frame> {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn the_clock_shows_hours_only_when_there_are_any() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(67.9), "1:07");
        assert_eq!(clock(3723.), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
    }
}
