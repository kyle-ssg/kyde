//! The image preview: a picture scaled down to fit its pane, which can be zoomed (the corner
//! controls, ⌘-scroll, double-click) and then panned by scrolling. Browse shows it for an
//! image tab, the commit view for a changed image.

use crate::*;
use gpui::{point, size, ObjectFit, ScrollWheelEvent, Size, StyledImage};

/// Space kept clear around the picture, on every side.
const PAD: f32 = 16.0;
/// The closest zoom: points per image pixel.
const MAX_SCALE: f32 = 16.0;
/// One press of the − / + buttons.
const STEP: f32 = 1.25;

/// Which pane a preview is drawn in: each keeps its own zoom.
#[derive(Clone, Copy)]
pub(crate) enum ImagePane {
    /// Browse's editor area.
    Browse,
    /// The commit view's diff island.
    Diff,
}

/// A change of zoom.
#[derive(Clone, Copy)]
enum ZoomTo {
    /// Closer (above 1.0) or further by this factor.
    By(f32),
    /// One image pixel per point.
    Actual,
    /// The whole picture in the pane.
    Fit,
}

/// How one pane's image preview is scaled and scrolled.
#[derive(Default)]
pub(crate) struct ImageZoom {
    /// The image this belongs to: showing another one starts it back at fit.
    path: Option<PathBuf>,
    /// `None` = scaled to fit the pane; else points per image pixel (1.0 = actual size).
    scale: Option<f32>,
    /// The pane's scroll: pans a zoomed picture, and says how big the pane is.
    scroll: ScrollHandle,
    /// The pane size the last frame was drawn for (it is only known once painted).
    drawn_for: Size<Pixels>,
}

impl ImageZoom {
    /// Show `path` at `scale`, as if zoomed there by hand (screenshot states).
    pub(crate) fn preset(&mut self, path: PathBuf, scale: f32) {
        self.path = Some(path);
        self.scale = Some(scale);
    }

    /// Where the pane was last painted.
    #[cfg(test)]
    pub(crate) fn pane_bounds(&self) -> Bounds<Pixels> {
        self.scroll.bounds()
    }
}

/// The scale at which `image` just fits `pane`: never above 1.0, a small picture isn't
/// blown up.
fn fit_scale(image: Size<f32>, pane: Size<f32>) -> f32 {
    if image.width <= 0.0 || image.height <= 0.0 {
        return 1.0;
    }
    (pane.width / image.width)
        .min(pane.height / image.height)
        .clamp(0.01, 1.0)
}

/// The scale after zooming `current` by `factor`, where `fit` is the scale that fits the
/// pane. `None` = back to fit: zooming out stops there. A step across actual size lands on
/// it exactly.
fn zoomed(current: f32, factor: f32, fit: f32) -> Option<f32> {
    let mut next = (current * factor).min(MAX_SCALE);
    if (current - 1.0) * (next - 1.0) < 0.0 {
        next = 1.0;
    }
    (next > fit * 1.001).then_some(next)
}

/// Where the picture's edge sits along one axis of the scrolled content: centred when it is
/// smaller than the pane, else after the padding.
fn image_origin(pane: f32, image: f32) -> f32 {
    ((pane - image) / 2.0).max(PAD)
}

/// The scroll offset, along one axis, that keeps the image point under `anchor` (measured
/// from the pane's edge) where it is while the scale goes from `from` to `to`. `image` is the
/// picture's size at scale 1; offsets are gpui's: 0 at the start, negative when scrolled.
fn anchored_offset(pane: f32, image: f32, from: f32, to: f32, offset: f32, anchor: f32) -> f32 {
    let at = (anchor - offset - image_origin(pane, image * from)) / from;
    let overflow = (image * to + 2.0 * PAD - pane).max(0.0);
    (anchor - image_origin(pane, image * to) - at * to).clamp(-overflow, 0.0)
}

impl Kyde {
    /// The zoom of the preview in `pane`.
    pub(crate) fn image_zoom(&mut self, pane: ImagePane) -> &mut ImageZoom {
        match pane {
            ImagePane::Browse => &mut self.browse.image_zoom,
            ImagePane::Diff => &mut self.diff.image_zoom,
        }
    }

    /// Zoom the preview in `pane`, keeping the image point under `anchor` (a window
    /// position; `None` = the middle of the pane) where it is. `image` is the picture's size
    /// at scale 1.
    fn zoom_image(
        &mut self,
        pane: ImagePane,
        image: Size<f32>,
        change: ZoomTo,
        anchor: Option<Point<Pixels>>,
    ) {
        let zoom = self.image_zoom(pane);
        let bounds = zoom.scroll.bounds();
        let view = size(f32::from(bounds.size.width), f32::from(bounds.size.height));
        let fit = fit_scale(image, size(view.width - 2.0 * PAD, view.height - 2.0 * PAD));
        let from = zoom.scale.unwrap_or(fit);
        let to = match change {
            ZoomTo::By(factor) => zoomed(from, factor, fit),
            ZoomTo::Actual => (fit < 1.0).then_some(1.0),
            ZoomTo::Fit => None,
        };
        // A picture at fit isn't scrolled, whatever the handle still holds.
        let offset = zoom.scale.map_or(point(0.0, 0.0), |_| {
            let o = zoom.scroll.offset();
            point(f32::from(o.x), f32::from(o.y))
        });
        let anchor = anchor.map_or(point(view.width / 2.0, view.height / 2.0), |p| {
            point(
                f32::from(p.x - bounds.origin.x),
                f32::from(p.y - bounds.origin.y),
            )
        });
        let next = to.map_or(point(0.0, 0.0), |to| {
            point(
                anchored_offset(view.width, image.width, from, to, offset.x, anchor.x),
                anchored_offset(view.height, image.height, from, to, offset.y, anchor.y),
            )
        });
        zoom.scale = to;
        zoom.scroll.set_offset(point(px(next.x), px(next.y)));
    }

    /// The preview of the image at `abs`, filling its parent: the whole picture, scaled down
    /// to fit, until it is zoomed.
    pub(crate) fn render_image_preview(
        &mut self,
        pane: ImagePane,
        abs: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let image = crate::widgets::safe_img::local_size(&abs, window, cx);
        let zoom = self.image_zoom(pane);
        if zoom.path.as_ref() != Some(&abs) {
            zoom.path = Some(abs.clone());
            zoom.scale = None;
            zoom.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        // The pane's size is known once it has painted: draw again when it turns out to
        // differ from what this frame was drawn for (the first frame, a resize), so the zoom
        // shown is the real one. It settles the frame after the layout does.
        let view = zoom.scroll.bounds().size;
        if view != zoom.drawn_for {
            zoom.drawn_for = view;
            let entity = cx.entity();
            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
        }
        let scale = zoom.scale;
        let scroll = zoom.scroll.clone();
        let id = match pane {
            ImagePane::Browse => "image-scroll",
            ImagePane::Diff => "diff-image-scroll",
        };
        let img = crate::widgets::safe_img::local(abs).debug_selector(|| "image-preview".into());

        // ⌘-scroll zooms about the pointer; a double-click flips between fit and actual size.
        // Both sit on the content, inside the scrolling pane, so a zoom is taken before the
        // pane would scroll.
        let on_wheel = cx.listener(move |this, e: &ScrollWheelEvent, window, cx| {
            let Some(image) = image.filter(|_| e.modifiers.secondary()) else {
                return;
            };
            let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
            let by = ZoomTo::By((dy / 200.0).exp());
            this.zoom_image(pane, image, by, Some(e.position));
            cx.stop_propagation();
            cx.notify();
        });
        let on_double = cx.listener(move |this, e: &gpui::MouseDownEvent, _w, cx| {
            let Some(image) = image.filter(|_| e.click_count == 2) else {
                return;
            };
            match this.image_zoom(pane).scale {
                Some(_) => this.zoom_image(pane, image, ZoomTo::Fit, None),
                None => this.zoom_image(pane, image, ZoomTo::Actual, Some(e.position)),
            }
            cx.notify();
        });

        let content = match (scale, image) {
            // Zoomed: the picture at its scaled size inside a box at least as big as the
            // pane, so it stays centred while smaller and scrolls once bigger.
            (Some(scale), Some(image)) => div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .min_w_full()
                .min_h_full()
                .p(px(PAD))
                .child(
                    img.flex_none()
                        .w(px(image.width * scale))
                        .h(px(image.height * scale)),
                ),
            // Fit: the layout scales it down to the pane, nothing to measure. `flex` is
            // load-bearing: a picture in a block box takes the box's width and its own shape,
            // whatever height it is given, so a tall one hung out of the bottom of the pane.
            _ => div()
                .size_full()
                .flex()
                .p(px(PAD))
                .child(img.size_full().object_fit(ObjectFit::ScaleDown)),
        }
        .on_scroll_wheel(on_wheel)
        .on_mouse_down(MouseButton::Left, on_double);

        let fit = image.map(|image| {
            fit_scale(
                image,
                size(
                    f32::from(view.width) - 2.0 * PAD,
                    f32::from(view.height) - 2.0 * PAD,
                ),
            )
        });
        div()
            .relative()
            .size_full()
            .child(
                // `absolute` is load-bearing: in the flow, a wide picture (fitted or zoomed)
                // stretched the pane past the window's edge, so it was fitted to a pane far
                // wider than the one on screen, with its far side and the controls cut off.
                div()
                    .id(id)
                    .absolute()
                    .size_full()
                    .flex()
                    .items_start()
                    .overflow_scroll()
                    .track_scroll(&scroll)
                    .child(content),
            )
            .children(
                image
                    .zip(fit)
                    .filter(|_| view.width > px(0.0))
                    .map(|(image, fit)| self.render_image_controls(pane, image, scale, fit, cx)),
            )
    }

    /// The preview's corner strip: the picture's size, its zoom, and − / + / fit buttons.
    fn render_image_controls(
        &self,
        pane: ImagePane,
        image: Size<f32>,
        scale: Option<f32>,
        fit: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = theme::get();
        let shown = scale.unwrap_or(fit);
        let step = |id: &'static str, icon: &'static str, tip: &'static str, change: ZoomTo| {
            ui::icon_btn(id, 22.0)
                .tooltip(ui::tip(tip))
                .child(svg().path(icon).size(px(14.0)).text_color(t.line_number))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        this.zoom_image(pane, image, change, None);
                        cx.notify();
                    }),
                )
        };
        // Fit ⇄ actual size. A picture that fits at actual size has nothing to flip to.
        let flip = (scale.is_some() || fit < 1.0).then(|| {
            let (icon, tip, change) = match scale {
                Some(_) => ("icons/minimize-2.svg", "Fit to pane", ZoomTo::Fit),
                None => ("icons/maximize-2.svg", "Actual size", ZoomTo::Actual),
            };
            step("image-zoom-flip", icon, tip, change)
        });
        div()
            .absolute()
            // Its own surface: a click or scroll on it isn't one on the picture beneath.
            .occlude()
            .right(px(12.0))
            .bottom(px(12.0))
            .flex()
            .items_center()
            .gap_1()
            .pl_3()
            .pr_1()
            .py_1()
            .rounded_md()
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.divider)
            .font_family(theme::font::ui_family())
            .text_size(px(12.0))
            .text_color(t.secondary_text)
            .child(format!("{} × {}", image.width, image.height))
            .child(
                div()
                    .w(px(48.0))
                    .flex()
                    .justify_end()
                    .pr_1()
                    .text_color(t.text)
                    .child(format!("{:.0}%", shown * 100.0)),
            )
            .child(step(
                "image-zoom-out",
                "icons/minus.svg",
                "Zoom out",
                ZoomTo::By(1.0 / STEP),
            ))
            .child(step(
                "image-zoom-in",
                "icons/plus.svg",
                "Zoom in",
                ZoomTo::By(STEP),
            ))
            .children(flip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture bigger than its pane opens scaled down to fit it; zooming in and back out
    /// ends at fit again, passing through actual size exactly; and the point under the
    /// pointer stays put through a zoom.
    #[test]
    fn a_big_image_fits_its_pane_and_zooms_about_the_pointer() {
        let (image, pane) = (size(3000.0, 1000.0), size(600.0, 400.0));
        let fit = fit_scale(image, pane);
        assert!((fit - 0.2).abs() < 1e-6, "{fit}");
        assert!((fit_scale(size(32.0, 32.0), pane) - 1.0).abs() < 1e-6);

        assert_eq!(zoomed(0.9, STEP, fit), Some(1.0));
        assert_eq!(zoomed(fit * STEP, 1.0 / STEP, fit), None);
        assert_eq!(zoomed(MAX_SCALE, STEP, fit), Some(MAX_SCALE));

        // Zoom 1× → 2× about a point 100 into a 632-wide pane (the picture overflows it at
        // both scales): the image point there before is the one there after.
        let (view, from, to, offset, anchor) = (632.0, 1.0, 2.0, -500.0, 100.0);
        let at = |scale: f32, offset: f32| (anchor - offset - PAD) / scale;
        let next = anchored_offset(view, image.width, from, to, offset, anchor);
        assert!((at(to, next) - at(from, offset)).abs() < 1e-3);
    }
}
