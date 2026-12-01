#![deny(missing_docs)]
//! kyde-ui — reusable, app-agnostic UI building blocks (gpui widgets). Knows nothing about
//! Kyde: buttons, tab pills, badges, checkboxes, context-menu icons, colour + scrollbar maths,
//! and the file-tree row (`tree::item<V>`, generic over the hosting view). Depends only on
//! gpui + kyde-theme.
/// Whether widgets take macOS's native shapes: capsule tabs, a menu's accent highlight in an
/// inset pill, drawn chevrons (the system font's arrow glyphs are tiny), veiled hovers. Off
/// macOS every widget is drawn as it always was.
pub const MAC_LOOK: bool = cfg!(target_os = "macos");

mod badge;
mod button;
mod checkbox;
mod color;
/// Side-by-side diff building blocks (gutter column / rows / glyphs, editor panes).
pub mod diff;
/// The shared find bar (terminal, editor, diff panes). Call sites use the explicit
/// `ui::find::…`.
pub mod find;
mod footer;
mod menu;
/// Keyboard navigation for lists, trees and popups: the shared actions + key contexts.
pub mod nav;
mod panel;
/// Shared list-picker mechanics (bounded nav + the selected/hover row pill). Call sites
/// use the explicit `ui::picker::…`.
pub mod picker;
/// Drag-to-reorder for tab strips (the drag state + its drop line). Call sites use the
/// explicit `ui::reorder::…`.
pub mod reorder;
mod scrollbar;
mod select;
mod stats;
mod tab;
mod tip;
/// Call sites use the explicit `ui::tree::item(…)`.
pub mod tree;

pub use badge::*;
pub use button::*;
pub use checkbox::*;
pub use color::*;
pub use footer::*;
pub use menu::*;
pub use panel::*;
pub use scrollbar::*;
pub use select::*;
pub use stats::*;
pub use tab::*;
pub use tip::*;
