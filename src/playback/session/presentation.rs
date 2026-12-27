//! The first paint of a tune's paintable by the player's picture.
//!
//! GTK paints a window from its frame clock: layout, then the paint phase that
//! snapshots every widget queued for drawing and hands the result to the
//! renderer, then `after-paint`. A paintable's new frame queues its picture
//! for drawing, so the first `after-paint` in which the picture is drawable
//! and shows the paintable with a frame follows a paint that drew it. That is
//! the presented-frame observation. It does not prove that the compositor or
//! the display showed the frame, or which decoded frame was drawn.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

/// The after-paint handler on the frame clock the picture painted with.
struct ClockHandler {
    clock: glib::WeakRef<gdk::FrameClock>,
    id: glib::SignalHandlerId,
}

impl ClockHandler {
    fn disconnect(self) {
        if let Some(clock) = self.clock.upgrade() {
            clock.disconnect(self.id);
        }
    }
}

type Presented = Rc<dyn Fn() -> bool>;
type Slot = Rc<RefCell<Option<ClockHandler>>>;

/// Calls `presented` after the first frame-clock paint in which `picture` is
/// drawable and shows `paintable` with a frame, until it returns `true`; a
/// `false` return tries again at the next paint. Holds no strong reference
/// to the picture, the paintable, or its frame clock, and disconnects every
/// handler when dropped.
pub(super) struct PresentationWatch {
    picture: glib::WeakRef<gtk::Picture>,
    realize: Option<glib::SignalHandlerId>,
    after_paint: Slot,
}

impl PresentationWatch {
    pub(super) fn install(
        picture: &gtk::Picture,
        paintable: &gdk::Paintable,
        presented: impl Fn() -> bool + 'static,
    ) -> Self {
        let presented: Presented = Rc::new(presented);
        let after_paint: Slot = Rc::new(RefCell::new(None));
        let paintable = paintable.downgrade();
        watch_clock(picture, &paintable, &after_paint, &presented);
        // A picture realized later, or moved to another window, paints with
        // a new frame clock.
        let realize = {
            let after_paint = Rc::clone(&after_paint);
            picture.connect_realize(move |picture| {
                watch_clock(picture, &paintable, &after_paint, &presented);
            })
        };
        Self {
            picture: picture.downgrade(),
            realize: Some(realize),
            after_paint,
        }
    }
}

impl Drop for PresentationWatch {
    fn drop(&mut self) {
        if let Some(picture) = self.picture.upgrade()
            && let Some(id) = self.realize.take()
        {
            picture.disconnect(id);
        }
        if let Some(handler) = self.after_paint.borrow_mut().take() {
            handler.disconnect();
        }
    }
}

fn watch_clock(
    picture: &gtk::Picture,
    paintable: &glib::WeakRef<gdk::Paintable>,
    after_paint: &Slot,
    presented: &Presented,
) {
    if let Some(previous) = after_paint.borrow_mut().take() {
        previous.disconnect();
    }
    let Some(clock) = picture.frame_clock() else {
        return;
    };
    let id = {
        let picture = picture.downgrade();
        let paintable = paintable.clone();
        let slot = Rc::downgrade(after_paint);
        let presented = Rc::clone(presented);
        clock.connect_after_paint(move |_| {
            let (Some(picture), Some(paintable)) = (picture.upgrade(), paintable.upgrade()) else {
                return;
            };
            if shows_frame(&picture, &paintable)
                && presented()
                && let Some(slot) = slot.upgrade()
                && let Some(handler) = slot.borrow_mut().take()
            {
                handler.disconnect();
            }
        })
    };
    after_paint.replace(Some(ClockHandler {
        clock: clock.downgrade(),
        id,
    }));
}

/// Whether the picture is mapped and visible and shows `paintable` with a
/// frame, which a sink's paintable has only once it received one.
fn shows_frame(picture: &gtk::Picture, paintable: &gdk::Paintable) -> bool {
    picture.is_drawable()
        && picture.paintable().as_ref() == Some(paintable)
        && paintable.intrinsic_width() > 0
        && paintable.intrinsic_height() > 0
}
