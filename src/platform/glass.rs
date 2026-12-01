//! macOS: a real system sidebar under the left side of Kyde's window. Not a material picked to
//! look like one: an `NSSplitViewController` with a sidebar item — the component Finder's
//! sidebar is — placed under gpui's view, so `AppKit` itself draws the sidebar (Liquid Glass on
//! macOS 26+, the vibrant sidebar before it), and it changes when the system's does.
//!
//! (A bare `NSGlassEffectView` or `NSVisualEffectView` does not come out the same: measured
//! against Finder at the same spot on screen, a plain glass view is some twenty levels
//! lighter than a sidebar's, whatever is put beneath it. Only the split view's own sidebar
//! matched.)
//!
//! gpui's view lies above the split view and draws nothing over the sidebar, so what shows
//! there is the system's; right of it Kyde paints its solid content. The split view never
//! sees a mouse event (gpui's view is on top): Kyde sets the sidebar's width itself, to its
//! own side panel's, on every render.

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSSplitViewController, NSSplitViewItem,
    NSView, NSViewController, NSWindowOrderingMode,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the sidebar is in place under the main window.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The split view under the window and its sidebar item, kept alive for the window's life.
struct Side {
    _split: Retained<NSSplitViewController>,
    item: Retained<NSSplitViewItem>,
}

thread_local! {
    /// Views live on the main thread, and so does this.
    static SIDE: RefCell<Option<Side>> = const { RefCell::new(None) };
    /// The width the sidebar was last given.
    static WIDTH: Cell<f32> = const { Cell::new(-1.0) };
    /// The appearance each window was last told to have, by its view's address: telling it
    /// again every frame would have it announce a change every frame.
    static DARK: RefCell<Vec<(usize, bool)>> = const { RefCell::new(Vec::new()) };
}

/// Tell macOS `window` is a dark (or light) one, so everything the system draws in it — the
/// sidebar, the traffic lights, the title bar — matches Kyde's theme and not the system's own
/// mode. For any of Kyde's windows, on every render (a no-op until the theme's kind changes).
pub(crate) fn set_window_dark(window: &gpui::Window, dark: bool) {
    // A test's window has no platform window behind it (asking for one panics).
    if cfg!(test) {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    let key = appkit.ns_view.as_ptr() as usize;
    let unchanged = DARK.with(|d| d.borrow().iter().any(|&(k, v)| k == key && v == dark));
    if unchanged || MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: the handle is gpui's own live `NSView` for this window, which outlives this
    // call, and views are only touched on the main thread (checked just above).
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    let Some(ns_window) = view.window() else {
        return;
    };
    // SAFETY: `AppKit`'s appearance-name constants are immutable statics, valid for the life of
    // the process.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    ns_window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    DARK.with(|d| {
        let mut d = d.borrow_mut();
        d.retain(|&(k, _)| k != key);
        d.push((key, dark));
    });
}

/// Whether Kyde can leave its left side undrawn: only once the sidebar is really under it.
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Put the split view, with its sidebar, under `window`'s content. The sidebar starts
/// collapsed; [`set_side_width`] sizes it to Kyde's side panel on every render.
pub(crate) fn install(window: &gpui::Window) {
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
    // gpui made the window clear so its own layer could be see-through; the window itself is
    // opaque, as every native window is — a sidebar shows the window, not what's behind it.
    if let Some(ns_window) = view.window() {
        ns_window.setOpaque(true);
        ns_window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    }

    let pane = || {
        let vc = NSViewController::new(mtm);
        vc.setView(&NSView::new(mtm));
        vc
    };
    let split = NSSplitViewController::new(mtm);
    let item = NSSplitViewItem::sidebarWithViewController(&pane());
    item.setCanCollapse(true);
    item.setCollapsed(true);
    split.addSplitViewItem(&item);
    split.addSplitViewItem(&NSSplitViewItem::splitViewItemWithViewController(&pane()));

    let under = split.view();
    under.setFrame(content.bounds());
    under.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview_positioned_relativeTo(&under, NSWindowOrderingMode::Below, None);
    SIDE.with(|s| {
        *s.borrow_mut() = Some(Side {
            _split: split,
            item,
        });
    });
    ACTIVE.store(true, Ordering::Relaxed);
}

/// Size the sidebar to Kyde's side panel: `width` from the window's left edge (0 hides it).
pub(crate) fn set_side_width(width: f32) {
    if WIDTH.get().to_bits() == width.to_bits() {
        return;
    }
    SIDE.with(|s| {
        let side = s.borrow();
        let Some(side) = side.as_ref() else {
            return;
        };
        if width <= 0.0 {
            side.item.setCollapsed(true);
        } else {
            let w = f64::from(width);
            // Pinned to exactly `w`. Loosen the bound that would otherwise cross first.
            side.item.setMinimumThickness(0.0);
            side.item.setMaximumThickness(w);
            side.item.setMinimumThickness(w);
            side.item.setCollapsed(false);
        }
        WIDTH.set(width);
    });
}

// ── A glass panel: the finder's own window ──────────────────────────────────────────────

thread_local! {
    /// The glass behind the finder's window (one such window at a time).
    static PANEL: RefCell<Option<Retained<NSGlassEffectView>>> = const { RefCell::new(None) };
}

/// Whether this macOS has Liquid Glass (26 and later).
pub(crate) fn has_glass() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

/// Back a borderless, see-through window (the finder's) with a Liquid Glass panel under
/// gpui's view, its corners rounded to `radius`. The panel starts as tall as the window;
/// [`set_panel_height`] fits it to what's drawn, keeping its top edge at the window's.
pub(crate) fn install_panel(window: &gpui::Window, radius: f32) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if !has_glass() {
        return;
    }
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
    if let Some(ns_window) = view.window() {
        // Only the glass is there to see; the window casts its shadow.
        ns_window.setOpaque(false);
        ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
        ns_window.setHasShadow(true);
    }
    let glass = NSGlassEffectView::initWithFrame(mtm.alloc(), content.bounds());
    glass.setCornerRadius(f64::from(radius));
    // As wide as the window, pinned to its top (the origin is bottom-left).
    glass.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    content.addSubview_positioned_relativeTo(&glass, NSWindowOrderingMode::Below, None);
    PANEL.with(|p| *p.borrow_mut() = Some(glass));
}

/// Make the finder's glass `height` tall, from the top of its window down (0 leaves none).
pub(crate) fn set_panel_height(height: f32) {
    PANEL.with(|p| {
        let panel = p.borrow();
        let Some(glass) = panel.as_ref() else {
            return;
        };
        // SAFETY: reading the superview of a live view on the main thread (this thread-local
        // only exists there).
        let Some(content) = (unsafe { glass.superview() }) else {
            return;
        };
        let mut frame = content.bounds();
        let h = f64::from(height);
        frame.origin.y = frame.size.height - h;
        frame.size.height = h;
        if glass.frame() != frame {
            glass.setFrame(frame);
        }
    });
}
