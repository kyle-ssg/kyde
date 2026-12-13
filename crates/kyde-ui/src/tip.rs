//! Text tooltips (gpui 0.2.2 ships no ready-made one), styled to match the chrome.

use gpui::prelude::*;
use gpui::{div, px, AnyView, App, Context, SharedString, Window};
use kyde_theme as theme;

/// The tooltip view itself — a small bordered chip of UI text.
pub struct Tip(pub SharedString);

impl gpui::Render for Tip {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.bg_light)
            .border_1()
            .border_color(t.divider)
            .text_color(t.text)
            .font_family(theme::font::ui_family())
            .text_size(px(t.ui_font_size))
            .shadow_lg()
            .child(self.0.clone())
    }
}

/// A tooltip with a bold title line over its text.
pub struct TitledTip {
    /// The bold first line.
    pub title: SharedString,
    /// What follows it.
    pub text: SharedString,
}

impl gpui::Render for TitledTip {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        div()
            .max_w(px(360.0))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.bg_light)
            .border_1()
            .border_color(t.divider)
            .text_color(t.text)
            .font_family(theme::font::ui_family())
            .text_size(px(t.ui_font_size))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .child(div().text_color(t.secondary_text).child(self.text.clone()))
    }
}

/// A [`TitledTip`] builder for `.tooltip(..)`: `el.tooltip(tip_titled("Push", "To origin"))`.
pub fn tip_titled(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (title, text) = (title.into(), text.into());
    move |_w, cx| {
        cx.new(|_| TitledTip {
            title: title.clone(),
            text: text.clone(),
        })
        .into()
    }
}

/// A tooltip builder for `.tooltip(..)`: `el.tooltip(tip("Fetch"))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_w, cx| cx.new(|_| Tip(text.clone())).into()
}
