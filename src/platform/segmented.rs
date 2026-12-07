//! macOS: the Agents sidebar's tabs (Code | Issues | Pull Requests | CI) as a real
//! `NSSegmentedControl` — not one drawn to look like it. It lies under gpui's view, as the
//! system sidebar it sits on does (`glass`), so `AppKit` draws it the way the system's own
//! controls look (Liquid Glass on macOS 26+), in the window's light or dark appearance.
//!
//! gpui's view is on top and draws nothing over it, and takes its clicks: the control never
//! sees a mouse event. Kyde lays out one slot per segment, at the widths it gives the
//! segments, and places the control under them on every frame its sidebar is drawn
//! ([`place`]). Given explicit widths, the control is exactly as wide as its segments, so a
//! click lands in the segment drawn under it. A frame that doesn't draw the sidebar hides
//! the control ([`frame_end`]).

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSSegmentStyle, NSSegmentSwitchTracking, NSSegmentedControl, NSView, NSWindowOrderingMode,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};

/// The control, and what it was last given (`AppKit` is told only what changed).
struct Seg {
    control: Retained<NSSegmentedControl>,
    frame: NSRect,
    segments: Vec<(String, f32)>,
    selected: isize,
}

thread_local! {
    /// Views live on the main thread, and so does this.
    static SEG: RefCell<Option<Seg>> = const { RefCell::new(None) };
    /// Whether this frame draws the sidebar ([`drawn`]).
    static DRAWN: Cell<bool> = const { Cell::new(false) };
}

/// A frame of the main window begins: unless it draws the sidebar, the control hides at its
/// end.
pub(crate) fn frame_begin() {
    DRAWN.set(false);
}

/// This frame draws the sidebar, and [`place`]s the control once it's laid out.
pub(crate) fn drawn() {
    DRAWN.set(true);
}

/// A frame of the main window has been built: hide the control unless it drew the sidebar.
pub(crate) fn frame_end() {
    if DRAWN.get() {
        return;
    }
    SEG.with(|s| {
        if let Some(seg) = s.borrow().as_ref() {
            if !seg.control.isHidden() {
                seg.control.setHidden(true);
            }
        }
    });
}

/// Show the control at `bounds` (in `window`, as gpui lays it out) with `segments` — each
/// one's label and width — and `selected` picked. Made on the first call, under gpui's view.
pub(crate) fn place(
    window: &gpui::Window,
    bounds: gpui::Bounds<gpui::Pixels>,
    segments: &[(String, f32)],
    selected: usize,
) {
    // A test's window has no platform window behind it (asking for one panics).
    if cfg!(test) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    // SAFETY: the handle is gpui's own live `NSView` for this window, which outlives this
    // call, and views are only touched on the main thread (`mtm` proves we're on it).
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    // SAFETY: reading the superview of a live view on the main thread.
    let Some(content) = (unsafe { view.superview() }) else {
        return;
    };
    SEG.with(|cell| {
        let mut held = cell.borrow_mut();
        let seg = held.get_or_insert_with(|| {
            let control = NSSegmentedControl::new(mtm);
            control.setSegmentStyle(NSSegmentStyle::Automatic);
            control.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
            // Just under gpui's view: over the sidebar, under everything gpui draws.
            content.addSubview_positioned_relativeTo(
                &control,
                NSWindowOrderingMode::Below,
                Some(view),
            );
            Seg {
                control,
                frame: NSRect::ZERO,
                segments: Vec::new(),
                selected: -1,
            }
        });
        if seg.segments != segments {
            seg.control.setSegmentCount(segments.len() as isize);
            for (at, (label, width)) in segments.iter().enumerate() {
                let at = at as isize;
                seg.control
                    .setLabel_forSegment(&NSString::from_str(label), at);
                seg.control.setWidth_forSegment(f64::from(*width), at);
            }
            seg.segments = segments.to_vec();
            seg.selected = -1;
        }
        let selected = selected as isize;
        if seg.selected != selected {
            seg.control.setSelectedSegment(selected);
            seg.selected = selected;
        }
        // gpui's origin is the top left; the content view's is the bottom left.
        let (left, top) = (f64::from(bounds.origin.x), f64::from(bounds.origin.y));
        let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
        let frame = NSRect::new(
            NSPoint::new(left, content.bounds().size.height - top - height),
            NSSize::new(width, height),
        );
        if seg.frame != frame {
            seg.control.setFrame(frame);
            seg.frame = frame;
        }
        if seg.control.isHidden() {
            seg.control.setHidden(false);
        }
    });
}
