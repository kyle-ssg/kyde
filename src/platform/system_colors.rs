//! macOS: the system's own colours, for Kyde's built-in themes. Read from `AppKit`'s semantic
//! colours — the window and content backgrounds, the label colours, the separator, the user's
//! accent, an unfocused selection — once for the dark appearance and once for the light one,
//! and handed to the theme (`theme::set_system_colors`), which draws a built-in palette with
//! them. So Kyde follows the accent colour picked in System Settings and whatever greys the
//! running macOS uses, instead of carrying copies of them.

use crate::theme;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSColor, NSColorSpace,
};
use std::cell::Cell;

/// Read the system's colours for both appearances and hand them to the theme. Cheap (a few
/// colour lookups), so it runs at launch and again whenever the window becomes active or the
/// system's appearance changes — which is how a new accent colour is picked up.
pub(crate) fn sync() {
    theme::set_system_colors(read(true), read(false));
}

/// The system's colours as its dark (or light) appearance resolves them.
fn read(dark: bool) -> Option<theme::SystemColors> {
    // SAFETY: `AppKit`'s appearance-name constants are immutable statics, valid for the life of
    // the process.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name)?;
    // The semantic colours are dynamic: they only become numbers inside a drawing pass of the
    // appearance asked for.
    let out = Cell::new(None);
    let block = block2::StackBlock::new(|| out.set(resolve()));
    appearance.performAsCurrentDrawingAppearance(&block);
    out.get()
}

/// The semantic colours as sRGB numbers, for the appearance currently being drawn.
fn resolve() -> Option<theme::SystemColors> {
    let space = NSColorSpace::sRGBColorSpace();
    #[allow(clippy::cast_possible_truncation)] // colour channels: f64 in, f32 is plenty
    let rgba = |c: Retained<NSColor>| {
        let c = c.colorUsingColorSpace(&space)?;
        Some(kyde_color::Color {
            r: c.redComponent() as f32,
            g: c.greenComponent() as f32,
            b: c.blueComponent() as f32,
            a: c.alphaComponent() as f32,
        })
    };
    Some(theme::SystemColors {
        window: rgba(NSColor::windowBackgroundColor())?,
        content: rgba(NSColor::controlBackgroundColor())?,
        label: rgba(NSColor::labelColor())?,
        secondary_label: rgba(NSColor::secondaryLabelColor())?,
        tertiary_label: rgba(NSColor::tertiaryLabelColor())?,
        separator: rgba(NSColor::separatorColor())?,
        accent: rgba(NSColor::controlAccentColor())?,
        selection: rgba(NSColor::unemphasizedSelectedContentBackgroundColor())?,
        green: rgba(NSColor::systemGreenColor())?,
        blue: rgba(NSColor::systemBlueColor())?,
        red: rgba(NSColor::systemRedColor())?,
        orange: rgba(NSColor::systemOrangeColor())?,
    })
}
