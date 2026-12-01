//! Tab pill (the git view's Commit/Push tabs etc.). Caller chains `.on_mouse_down(...)`.
use gpui::prelude::*;
use gpui::{div, px, SharedString};
use kyde_theme as theme;

/// One pill of a tab strip: active = subtle filled bg (a borderless capsule on macOS, a
/// rounded rectangle with a faint border elsewhere); inactive = transparent with a hover bg. A `count` badge shows when > 0 (accent-filled when active).
pub fn tab_pill(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    count: usize,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let t = theme::get();
    tab_pill_on(
        id,
        label,
        count,
        active,
        t.bg_light,
        t.bg_mid,
        t.line_number,
    )
}

/// [`tab_pill`] with its colours given: `fill` behind the active tab, `hover` under the pointer
/// on the others, `idle` for their labels — for a strip that sits on something other than a
/// solid panel.
pub fn tab_pill_on(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    count: usize,
    active: bool,
    fill: kyde_color::Color,
    hover: kyde_color::Color,
    idle: kyde_color::Color,
) -> gpui::Stateful<gpui::Div> {
    let t = theme::get();
    let mut d = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px_3()
        .py_1()
        .map(|d| {
            if crate::MAC_LOOK {
                d.rounded_full()
            } else {
                d.rounded_md()
            }
        })
        .cursor_pointer()
        .when(active, |d| {
            d.bg(fill)
                .text_color(t.text)
                .when(!crate::MAC_LOOK, |d| d.border_1().border_color(t.divider))
        })
        .when(!active, |d| d.text_color(idle).hover(move |d| d.bg(hover)))
        .child(label.into());
    if count > 0 {
        d = d.child(
            div()
                .flex_none()
                .px(px(5.0))
                .rounded_sm()
                .bg(if active { t.primary } else { t.bg_light })
                .text_size(px(10.0))
                .text_color(if active {
                    t.primary_text
                } else {
                    t.secondary_text
                })
                .child(SharedString::from(count.to_string())),
        );
    }
    d
}
