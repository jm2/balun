//! The last frame of a channel, held on screen while the next one starts.
//!
//! Switching channels tears the predecessor's pipeline down before the
//! successor connects, so without a hold the picture would go blank for the
//! whole switch. The hold shows a copy of the predecessor's last frame
//! instead. The copy is a memory texture that owns its pixels: never the
//! sink's live paintable, and never a GL or DMABuf texture whose memory a
//! decoder or the torn-down pipeline still owns. It lasts until the
//! successor's first frame, a failure, Stop, or [`HOLD_BOUND`], whichever
//! comes first.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib, graphene};

/// The longest a held frame stands in for a successor that shows nothing.
/// Switches usually show the successor's first frame within about a
/// second; a slower start falls back to the connecting page.
pub(crate) const HOLD_BOUND: Duration = Duration::from_secs(3);

/// The largest copy taken. A larger frame is scaled down to fit, keeping its
/// aspect ratio, so a held 4K frame costs at most a 1080p copy.
const MAX_COPY_WIDTH: f64 = 1920.0;
const MAX_COPY_HEIGHT: f64 = 1080.0;

/// The memory format of every copy.
const COPY_FORMAT: gdk::MemoryFormat = gdk::MemoryFormat::R8g8b8a8Premultiplied;

struct HeldFrame {
    texture: gdk::Texture,
    bound: Option<glib::SourceId>,
    /// The successor's paintable, waiting for its first frame.
    successor: Option<(gdk::Paintable, glib::SignalHandlerId)>,
}

impl HeldFrame {
    fn release(mut self) -> Option<gdk::Paintable> {
        if let Some(bound) = self.bound.take() {
            bound.remove();
        }
        self.successor.take().map(|(paintable, handler)| {
            paintable.disconnect(handler);
            paintable
        })
    }
}

/// Presents the player's picture and status page, holding a copied last
/// frame across a channel switch.
pub(crate) struct FramePresenter {
    picture: gtk::Picture,
    status: adw::StatusPage,
    held: Rc<RefCell<Option<HeldFrame>>>,
    bound: Cell<Duration>,
}

impl FramePresenter {
    pub(crate) fn new(picture: gtk::Picture, status: adw::StatusPage) -> Self {
        Self {
            picture,
            status,
            held: Rc::new(RefCell::new(None)),
            bound: Cell::new(HOLD_BOUND),
        }
    }

    /// The picture that shows the live paintable once it has a frame, for
    /// timing its first paint.
    pub(crate) const fn picture(&self) -> &gtk::Picture {
        &self.picture
    }

    /// Shorten the hold bound for display smokes.
    #[cfg(test)]
    pub(crate) fn set_hold_bound(&self, bound: Duration) {
        self.bound.set(bound);
    }

    /// The texture standing in for the successor, if a hold is active.
    #[cfg(test)]
    pub(crate) fn held_texture(&self) -> Option<gdk::Texture> {
        self.held.borrow().as_ref().map(|held| held.texture.clone())
    }

    /// Replace the live frame in the picture with a detached copy of it,
    /// before its pipeline is torn down, and hold the copy until the next
    /// paintable shows a frame. A hold that is still waiting keeps its copy
    /// and restarts its bound. Returns whether a frame is held; there is
    /// nothing to hold when the picture shows no frame, or the window has no
    /// renderer to copy it with.
    pub(crate) fn hold(&self) -> bool {
        let previous = self.held.borrow_mut().take();
        let texture = if let Some(previous) = previous {
            let texture = previous.texture.clone();
            // Its waiting successor is about to be torn down too.
            drop(previous.release());
            texture
        } else {
            let Some(texture) = self
                .picture
                .paintable()
                .and_then(|paintable| detached_copy(&paintable, &self.picture))
            else {
                return false;
            };
            texture
        };
        self.picture.set_paintable(Some(&texture));
        self.picture.set_visible(true);
        let bound = glib::timeout_add_local_once(
            self.bound.get(),
            end_hold(
                Rc::downgrade(&self.held),
                self.picture.downgrade(),
                self.status.downgrade(),
            ),
        );
        self.held.replace(Some(HeldFrame {
            texture,
            bound: Some(bound),
            successor: None,
        }));
        true
    }

    /// Show `paintable`, or the status page when there is none.
    ///
    /// `None` ends any hold at once: failure, Stop, and teardown never
    /// leave a held frame behind. A successor that has no frame yet waits
    /// behind the held copy and replaces it with its first frame. Returns
    /// whether the picture shows video.
    pub(crate) fn present(&self, paintable: Option<&gdk::Paintable>) -> bool {
        let held = self.held.borrow_mut().take();
        match (held, paintable) {
            (Some(mut held), Some(successor)) if !has_frame(successor) => {
                if let Some((previous, handler)) = held.successor.take() {
                    previous.disconnect(handler);
                }
                let handler = successor.connect_invalidate_contents(first_frame(
                    Rc::downgrade(&self.held),
                    self.picture.downgrade(),
                ));
                held.successor = Some((successor.clone(), handler));
                self.held.replace(Some(held));
            }
            (held, _) => {
                if let Some(held) = held {
                    drop(held.release());
                }
                self.picture.set_paintable(paintable);
            }
        }
        let has_video = paintable.is_some();
        self.picture.set_visible(has_video);
        self.status.set_visible(!has_video);
        has_video
    }
}

impl Drop for FramePresenter {
    fn drop(&mut self) {
        if let Some(held) = self.held.borrow_mut().take() {
            drop(held.release());
        }
    }
}

fn has_frame(paintable: &gdk::Paintable) -> bool {
    paintable.intrinsic_width() > 0 && paintable.intrinsic_height() > 0
}

/// Swap the waiting successor in once it reports a frame.
fn first_frame(
    held: Weak<RefCell<Option<HeldFrame>>>,
    picture: glib::WeakRef<gtk::Picture>,
) -> impl Fn(&gdk::Paintable) + 'static {
    move |successor| {
        if !has_frame(successor) {
            return;
        }
        let (Some(held), Some(picture)) = (held.upgrade(), picture.upgrade()) else {
            return;
        };
        let Some(frame) = held.borrow_mut().take() else {
            return;
        };
        if let Some(successor) = frame.release() {
            picture.set_paintable(Some(&successor));
        }
    }
}

/// End a hold whose successor showed nothing within the bound: show the
/// successor if it has arrived, or else the status page.
fn end_hold(
    held: Weak<RefCell<Option<HeldFrame>>>,
    picture: glib::WeakRef<gtk::Picture>,
    status: glib::WeakRef<adw::StatusPage>,
) -> impl FnOnce() + 'static {
    move || {
        let (Some(held), Some(picture), Some(status)) =
            (held.upgrade(), picture.upgrade(), status.upgrade())
        else {
            return;
        };
        let Some(mut frame) = held.borrow_mut().take() else {
            return;
        };
        // This source is the one finishing; GLib removes it on return.
        frame.bound = None;
        let successor = frame.release();
        picture.set_paintable(successor.as_ref());
        picture.set_visible(successor.is_some());
        if successor.is_none() {
            status.set_visible(true);
        }
    }
}

/// Render `paintable`'s current frame and download it into a new memory
/// texture that shares nothing with the paintable, its pipeline, or the GPU.
fn detached_copy(
    paintable: &gdk::Paintable,
    widget: &impl IsA<gtk::Widget>,
) -> Option<gdk::Texture> {
    if !has_frame(paintable) {
        return None;
    }
    let (width, height) = copy_size(paintable.intrinsic_width(), paintable.intrinsic_height());
    let renderer = widget.native()?.renderer()?;
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot.to_node()?;
    #[allow(clippy::cast_precision_loss)]
    let viewport = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    let rendered = renderer.render_texture(&node, Some(&viewport));
    let mut downloader = gdk::TextureDownloader::new(&rendered);
    downloader.set_format(COPY_FORMAT);
    let (bytes, stride) = downloader.download_bytes();
    // The downloader allocates the bytes; the copy owns them alone.
    Some(gdk::MemoryTexture::new(width, height, COPY_FORMAT, &bytes, stride).upcast())
}

/// The copy's size: the frame's own, scaled down to fit the largest copy.
fn copy_size(width: i32, height: i32) -> (i32, i32) {
    let (width_f, height_f) = (f64::from(width), f64::from(height));
    let scale = (MAX_COPY_WIDTH / width_f)
        .min(MAX_COPY_HEIGHT / height_f)
        .min(1.0);
    #[allow(clippy::cast_possible_truncation)]
    let scaled = |length: f64| ((length * scale).round() as i32).max(1);
    (scaled(width_f), scaled(height_f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_keep_small_frames_and_fit_large_ones_within_1080p() {
        assert_eq!(copy_size(160, 96), (160, 96));
        assert_eq!(copy_size(1920, 1080), (1920, 1080));
        assert_eq!(copy_size(3840, 2160), (1920, 1080));
        assert_eq!(copy_size(1440, 1080), (1440, 1080));
        assert_eq!(copy_size(4096, 1080), (1920, 506));
        assert_eq!(copy_size(1, 100_000), (1, 1080));
    }
}
