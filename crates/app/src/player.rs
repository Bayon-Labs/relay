//! The Review preview, played in place of the poster. On macOS AVPlayer
//! decodes the video (and plays its sound); each frame is drawn with GPUI's
//! `surface`. Expand opens the file in the system player, which has full
//! controls and fullscreen. Elsewhere only the poster is shown.

use std::path::PathBuf;

use gpui::{
    ClickEvent, Context, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, img, px,
};
use gpui_component::button::Button;
use gpui_component::{IconName, Sizable as _, h_flex};

use crate::theme::{CONTROL_RADIUS, Palette};

const HEIGHT: f32 = 200.;

pub struct InlinePlayer {
    file: PathBuf,
    poster: Option<PathBuf>,
    /// Width over height, for letterboxing.
    ratio: f32,
    #[cfg(target_os = "macos")]
    av: Option<av::Player>,
    #[cfg(target_os = "macos")]
    frame: Option<objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>>,
}

impl InlinePlayer {
    pub fn new(file: PathBuf, poster: Option<PathBuf>, ratio: f32) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            av: av::Player::open(&file),
            #[cfg(target_os = "macos")]
            frame: None,
            file,
            poster,
            ratio,
        }
    }

    fn playing(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.av.as_ref().is_some_and(av::Player::playing);
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(av) = &self.av {
            av.toggle();
            cx.notify();
            return;
        }
        cx.open_with_system(&self.file);
    }

    fn expand(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(av) = &self.av {
            av.pause();
        }
        cx.open_with_system(&self.file);
        cx.notify();
    }
}

impl Render for InlinePlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playing = self.playing();
        let width = HEIGHT * self.ratio;
        let mut picture = h_flex().h(px(HEIGHT)).w(px(width)).flex_none();
        #[cfg(target_os = "macos")]
        {
            if let Some(av) = &self.av
                && let Some(frame) = av.next_frame()
            {
                self.frame = Some(frame);
            }
            if playing {
                window.request_animation_frame();
            }
            if let Some(frame) = self.frame.clone() {
                picture = picture.child(
                    gpui::surface(frame)
                        .h(px(HEIGHT))
                        .w(px(width))
                        .object_fit(ObjectFit::Contain),
                );
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = window;
        if !picture_has_frame(self)
            && let Some(poster) = self.poster.clone()
        {
            picture = picture.child(
                img(poster)
                    .h(px(HEIGHT))
                    .w(px(width))
                    .object_fit(ObjectFit::Contain),
            );
        }
        let controls = h_flex()
            .absolute()
            .bottom_2()
            .left_2()
            .right_2()
            .justify_between()
            .child(
                Button::new("preview-play")
                    .xsmall()
                    .icon(if playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .tooltip(if playing { "Pause" } else { "Play" })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx))),
            )
            .child(
                Button::new("preview-expand")
                    .xsmall()
                    .icon(IconName::Maximize)
                    .tooltip("Open in the full player")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.expand(cx))),
            );
        h_flex()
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
            .child(picture)
            .child(controls)
    }
}

fn picture_has_frame(_player: &InlinePlayer) -> bool {
    #[cfg(target_os = "macos")]
    return _player.frame.is_some();
    #[cfg(not(target_os = "macos"))]
    false
}

impl Drop for InlinePlayer {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(av) = &self.av {
            av.pause();
        }
    }
}

#[cfg(target_os = "macos")]
mod av {
    use std::path::Path;
    use std::ptr::NonNull;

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

    /// An AVPlayer for one file, with a video output that hands out frames in
    /// the one pixel format GPUI's `surface` draws.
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

        pub fn playing(&self) -> bool {
            // SAFETY: a property read on the main thread.
            unsafe { self.player.rate() != 0.0 }
        }

        pub fn pause(&self) {
            // SAFETY: as above.
            unsafe { self.player.pause() }
        }

        /// Plays from where it paused, or from the start once it has ended.
        pub fn toggle(&self) {
            if self.playing() {
                return self.pause();
            }
            // SAFETY: as above.
            unsafe {
                let at_end = self.item.currentTime().compare(self.item.duration()) >= 0;
                if at_end {
                    self.player.seekToTime(kCMTimeZero);
                }
                self.player.play();
            }
        }

        /// The frame for the current time, if it's new since the last call.
        pub fn next_frame(&self) -> Option<CFRetained<CVPixelBuffer>> {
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
}
