use super::*;
use gpui_kit::component::{
    menu::DropdownMenu,
    scroll::{Scrollbar, ScrollbarMode},
};
use library::PreviewMode;

const TILE: u32 = 2048;
const HEADER: f32 = 56.;
const GUTTER: f32 = 64.;
const PADDING: f32 = 16.;
const STEP: f32 = 1.25;
const LONG_RATIO: f32 = 2.5;

// A single long image can exceed the GPU's maximum texture size. Keep its tiles
// together as frames so GPUI can evict the whole image with one drop_image.
pub(super) fn tile_image(pixels: image::RgbaImage) -> RenderImage {
    let (w, h) = pixels.dimensions();
    if w <= TILE && h <= TILE {
        return RenderImage::new(vec![image::Frame::new(pixels)]);
    }
    let mut tiles = Vec::new();
    for y in (0..h).step_by(TILE as usize) {
        for x in (0..w).step_by(TILE as usize) {
            let tile = image::imageops::crop_imm(&pixels, x, y, TILE.min(w - x), TILE.min(h - y));
            tiles.push(image::Frame::new(tile.to_image()));
        }
    }
    RenderImage::new(tiles)
}

fn picture(image: Arc<RenderImage>, (w, h): (u32, u32)) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let viewport = win.content_mask().bounds;
            let columns = w.div_ceil(TILE) as usize;
            // Adjacent tiles share the same rounded edge, including at fractional zoom.
            let edge = |x: u32, y: u32| {
                bounds.origin
                    + point(
                        bounds.size.width * (x.min(w) as f32 / w as f32),
                        bounds.size.height * (y.min(h) as f32 / h as f32),
                    )
            };
            for i in 0..image.frame_count() {
                let x = (i % columns) as u32 * TILE;
                let y = (i / columns) as u32 * TILE;
                let tile = Bounds::from_corners(edge(x, y), edge(x + TILE, y + TILE));
                if tile.intersects(&viewport) {
                    let _ =
                        win.paint_image(tile, tile, Corners::default(), image.clone(), i, false);
                }
            }
        },
    )
    .size_full()
    .into_any_element()
}

impl PreviewMode {
    const ALL: [Self; 5] = [
        Self::Auto,
        Self::Fit,
        Self::Width,
        Self::Height,
        Self::Actual,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动适应",
            Self::Fit => "适应窗口",
            Self::Width => "适应宽度",
            Self::Height => "适应高度",
            Self::Actual => "实际大小",
        }
    }

    fn scale(self, image: Size<Pixels>, area: Size<Pixels>) -> f32 {
        let width = area.width / image.width;
        let height = area.height / image.height;
        match self {
            Self::Width => width,
            Self::Height => height,
            Self::Actual => 1.,
            Self::Fit => width.min(height),
            Self::Auto if width >= 1. && height >= 1. => 1.,
            Self::Auto if image.height >= image.width * LONG_RATIO && width > height => width,
            Self::Auto if image.width >= image.height * LONG_RATIO && height > width => height,
            Self::Auto => width.min(height),
        }
    }
}

#[derive(Clone, Copy)]
enum Zoom {
    Mode(PreviewMode),
    Manual(f32),
}

pub(super) struct Viewer {
    pub index: usize,
    image: Size<Pixels>,
    zoom: Zoom,
    scroll: ScrollHandle,
    drag: Option<Point<Pixels>>,
}

fn viewport(window: &Window) -> Size<Pixels> {
    let size = window.viewport_size();
    gpui_kit::size(
        (size.width - px(2. * GUTTER)).max(px(1.)),
        (size.height - px(HEADER + 2. * PADDING)).max(px(1.)),
    )
}

// Anchor the same image position under the pointer, including centered margins.
fn zoom_offset(
    view: Pixels,
    before: Pixels,
    after: Pixels,
    offset: Pixels,
    cursor: Pixels,
) -> Pixels {
    let margin = |length: Pixels| ((view - length) / 2.).max(px(0.));
    let fraction = (cursor - margin(before) - offset) / before;
    (cursor - margin(after) - after * fraction).clamp((view - after).min(px(0.)), px(0.))
}

impl Viewer {
    fn new(index: usize, (w, h): (u32, u32), mode: PreviewMode) -> Self {
        Self {
            index,
            image: size(px(w as f32), px(h as f32)),
            zoom: Zoom::Mode(mode),
            scroll: ScrollHandle::new(),
            drag: None,
        }
    }
    fn scale(&self, area: Size<Pixels>) -> f32 {
        match self.zoom {
            Zoom::Mode(mode) => mode.scale(self.image, area),
            Zoom::Manual(scale) => scale,
        }
    }

    fn display_size(&self, area: Size<Pixels>) -> Size<Pixels> {
        let scale = self.scale(area);
        self.image.map(|n| (n * scale).round().max(px(1.)))
    }

    fn pan(&self, delta: Point<Pixels>) {
        let limit = self.scroll.max_offset();
        self.scroll
            .set_offset((self.scroll.offset() + delta).clamp(&(-limit), &Point::default()));
    }

    fn zoom_at(&mut self, zoom: Zoom, anchor: Point<Pixels>) {
        let area = self.scroll.bounds().size;
        if area.width <= px(0.) || area.height <= px(0.) {
            return;
        }
        let before = self.display_size(area);
        self.zoom = zoom;
        self.drag = None;
        let after = self.display_size(area);
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(
            zoom_offset(area.width, before.width, after.width, offset.x, anchor.x),
            zoom_offset(area.height, before.height, after.height, offset.y, anchor.y),
        ));
    }
    fn zoom_by(&mut self, factor: f32, pointer: Option<Point<Pixels>>) {
        let bounds = self.scroll.bounds();
        let anchor = pointer.unwrap_or_else(|| bounds.center()) - bounds.origin;
        let scale = self.scale(bounds.size);
        let fit = PreviewMode::Fit.scale(self.image, bounds.size);
        let next = (scale * factor).clamp(0.05_f32.min(fit).min(scale), 16_f32.max(scale));
        if next != scale {
            self.zoom_at(Zoom::Manual(next), anchor);
        }
    }
    fn double_click(&mut self, position: Point<Pixels>) {
        let bounds = self.scroll.bounds();
        let mode = if (self.scale(bounds.size) - 1.).abs() < 0.001 {
            PreviewMode::Fit
        } else {
            PreviewMode::Actual
        };
        self.zoom_at(Zoom::Mode(mode), position - bounds.origin);
    }
}

impl Desktop {
    pub(super) fn open_preview(&mut self, index: usize) {
        let dimensions = self.library.items[index].dimensions.unwrap_or((1, 1));
        self.preview = Some(Viewer::new(index, dimensions, self.db.data.preview_mode));
    }

    fn choose_mode(&mut self, mode: PreviewMode, win: &mut Window, cx: &mut Cx) {
        if let Some(v) = self.preview.as_mut() {
            v.zoom = Zoom::Mode(mode);
            v.drag = None;
            v.scroll.set_offset(Point::default());
            if self.db.data.preview_mode != mode {
                self.db.data.preview_mode = mode;
                self.save();
            }
            win.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(super) fn preview_key(&mut self, key: &str, win: &mut Window, cx: &mut Cx) -> bool {
        let Some(v) = self.preview.as_mut() else {
            return false;
        };
        if self.library.items[v.index].dimensions.is_none() {
            return false;
        }
        match key {
            "+" | "=" => v.zoom_by(STEP, None),
            "-" => v.zoom_by(1. / STEP, None),
            "0" => {
                self.choose_mode(PreviewMode::Auto, win, cx);
                return true;
            }
            "up" | "down" if v.scroll.max_offset().y > px(0.) => {
                v.pan(point(px(0.), px(if key == "up" { 64. } else { -64. })));
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn preview_tools(&self, area: Size<Pixels>, cx: &mut Cx) -> Div {
        let Some(v) = &self.preview else { return row() };
        let percent = v.scale(area) * 100.;
        let mode = match v.zoom {
            Zoom::Mode(mode) => Some(mode),
            Zoom::Manual(_) => None,
        };
        let view = cx.weak_entity();
        let zoom = |id, symbol, tip, factor, cx: &mut Cx| {
            tool(id, symbol, tip).on_click(cx.listener(move |s, _, win, cx| {
                if let Some(v) = &mut s.preview {
                    v.zoom_by(factor, None);
                    win.focus(&s.focus, cx);
                    cx.notify();
                }
            }))
        };
        row()
            .gap_1()
            .child(zoom("zoom-out", "minus", "缩小 · −", 1. / STEP, cx))
            .child(
                div()
                    .w(px(68.))
                    .text_center()
                    .child(format!("{percent:.0}%")),
            )
            .child(zoom("zoom-in", "plus", "放大 · +", STEP, cx))
            .child(
                Button::new("preview-mode")
                    .label(mode.map_or("手动缩放", PreviewMode::label))
                    .icon(icon("chevron-down"))
                    .dropdown_menu(move |mut menu, _, _| {
                        for choice in PreviewMode::ALL {
                            let view = view.clone();
                            let label = if choice == PreviewMode::Actual {
                                "实际大小（100%）"
                            } else {
                                choice.label()
                            };
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(mode == Some(choice))
                                    .on_click(move |_, win, cx| {
                                        let _ =
                                            view.update(cx, |s, cx| s.choose_mode(choice, win, cx));
                                    }),
                            );
                        }
                        menu
                    }),
            )
    }

    fn preview_area(&self, photo: AnyElement, area: Size<Pixels>, cx: &mut Cx) -> Div {
        let Some(v) = &self.preview else { return div() };
        let display = v.display_size(area);
        let content = area.max(&display);
        let surface = row()
            .w(content.width)
            .h(content.height)
            .flex_none()
            .justify_center()
            .when(content != area, |el| {
                el.cursor(if v.drag.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
            })
            .child(
                div()
                    .flex_none()
                    .w(display.width)
                    .h(display.height)
                    .child(photo),
            )
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                let Some(v) = &mut s.preview else { return };
                let delta = e.delta.pixel_delta(px(40.));
                if e.modifiers.platform || e.modifiers.control {
                    v.zoom_by(
                        (f32::from(delta.y) * 0.005).clamp(-1., 1.).exp(),
                        Some(e.position),
                    );
                } else if v.scroll.max_offset().y == px(0.) && delta.x == px(0.) {
                    v.pan(point(delta.y, px(0.)));
                } else {
                    v.pan(delta);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_pinch(cx.listener(|s, e: &PinchEvent, _, cx| {
                if let Some(v) = &mut s.preview {
                    v.zoom_by(1. + e.delta, Some(e.position));
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, win, cx| {
                    if let Some(v) = &mut s.preview {
                        win.focus(&s.focus, cx);
                        if e.click_count == 2 {
                            v.double_click(e.position);
                        } else {
                            v.drag = Some(e.position);
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if let Some(v) = &mut s.preview
                    && let Some(previous) = v.drag
                {
                    if e.dragging() {
                        v.pan(e.position - previous);
                        v.drag = Some(e.position);
                    } else {
                        v.drag = None;
                    }
                    cx.notify();
                }
            }));
        let release = |s: &mut Desktop, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx| {
            if let Some(v) = &mut s.preview
                && v.drag.take().is_some()
            {
                cx.notify();
            }
        };
        div()
            .relative()
            .w(area.width)
            .h(area.height)
            .flex_none()
            .on_mouse_up(MouseButton::Left, cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release))
            .child(
                div()
                    .id("preview-scroll")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&v.scroll)
                    .child(surface),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&v.scroll)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            )
    }

    pub(super) fn viewer(&mut self, i: usize, win: &mut Window, cx: &mut Cx) -> Div {
        let area = viewport(win);
        let p = Palette::get(cx);
        let dimensions = self.library.items[i].dimensions;
        let placeholder = || row().w(area.width).h(area.height).justify_center();
        let content = if let Some(dimensions) = dimensions {
            let key = Photo::new(&self.library.items[i], true);
            if self.preview_asset.as_ref() != Some(&key) {
                self.release_preview(win, cx);
                self.preview_asset = Some(key.clone());
            }
            match win.use_asset::<Photo>(&key, cx) {
                Some(Some(image)) => self.preview_area(picture(image, dimensions), area, cx),
                Some(None) => {
                    placeholder().child(label("无法载入预览，请按 Enter 用系统应用打开原图", p))
                }
                None => placeholder().child(label("正在载入图片…", p)),
            }
        } else {
            self.release_preview(win, cx);
            placeholder().child(self.thumbnail(i, win, cx))
        };
        let nav =
            |id, symbol, tip, delta, cx: &mut Cx| {
                row().w(px(GUTTER)).justify_center().flex_none().child(
                    tool(id, symbol, tip).on_click(cx.listener(move |s, _, win, cx| {
                        win.focus(&s.focus, cx);
                        s.change_selection(delta, cx)
                    })),
                )
            };
        column()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.panel)
            .text_color(p.ink)
            .child(
                row()
                    .px_4()
                    .gap_3()
                    .h(px(HEADER))
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.library.items[i].name()),
                    )
                    .when(dimensions.is_some(), |r| {
                        r.child(self.preview_tools(area, cx))
                    })
                    .child(
                        tool("exit-preview", "x", "返回 · Esc").on_click(cx.listener(
                            |s, _, win, cx| {
                                s.preview = None;
                                win.focus(&s.focus, cx);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                row()
                    .py(px(PADDING))
                    .child(nav("previous", "chevron-left", "上一张", -1, cx))
                    .child(content)
                    .child(nav("next", "chevron-right", "下一张", 1, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{PreviewMode, TILE, Viewer, tile_image, zoom_offset};
    use gpui_kit::{px, size};

    #[test]
    fn auto_fits_regular_photos_and_does_not_enlarge_small_images() {
        let area = size(px(1000.), px(600.));
        let display = |w, h| Viewer::new(0, (w, h), PreviewMode::Auto).display_size(area);
        assert_eq!(display(1080, 1920), size(px(338.), px(600.)));
        assert_eq!(display(2000, 1000), size(px(1000.), px(500.)));
        assert_eq!(display(180, 180), size(px(180.), px(180.)));
        assert_eq!(display(100, 500), size(px(100.), px(500.)));
        assert_eq!(display(1000, 2499).height, area.height);
        assert_eq!(display(1000, 2500).width, area.width);
    }

    #[test]
    fn long_images_scroll_along_the_long_axis_unless_the_window_is_even_longer() {
        let area = size(px(1000.), px(600.));
        let strip = Viewer::new(0, (500, 5000), PreviewMode::Auto);
        let panorama = Viewer::new(0, (5000, 500), PreviewMode::Auto);
        assert_eq!(strip.display_size(area), size(px(1000.), px(10000.)));
        assert_eq!(panorama.display_size(area), size(px(6000.), px(600.)));
        assert_eq!(
            strip.display_size(size(px(200.), px(2400.))),
            size(px(200.), px(2000.))
        );
    }

    #[test]
    fn explicit_modes_override_auto_and_recalculate_on_resize() {
        let area = size(px(1000.), px(600.));
        let strip = size(px(500.), px(5000.));
        assert_eq!(PreviewMode::Fit.scale(strip, area), 0.12);
        assert_eq!(PreviewMode::Height.scale(strip, area), 0.12);
        assert_eq!(PreviewMode::Actual.scale(strip, area), 1.);
        let width = Viewer::new(0, (500, 5000), PreviewMode::Width);
        assert_eq!(width.scale(area), 2.);
        assert_eq!(width.scale(size(px(750.), px(600.))), 1.5);
    }

    #[test]
    fn pointer_zoom_accounts_for_margins_and_clamps_to_the_edges() {
        let offset = |before, after, start, cursor| {
            zoom_offset(px(600.), px(before), px(after), px(start), px(cursor))
        };
        assert_eq!(offset(400., 1200., 0., 200.), px(-100.));
        assert_eq!(offset(1200., 2400., -100., 200.), px(-400.));
        assert_eq!(offset(400., 1200., 0., 580.), px(-600.));
        assert_eq!(offset(1200., 400., -600., 300.), px(0.));
    }

    #[test]
    fn tiling_keeps_the_last_pixel_of_partial_rows_and_columns() {
        for (width, height) in [(3, 18000), (18000, 3)] {
            let mut pixels = image::RgbaImage::new(width, height);
            pixels.put_pixel(width - 1, height - 1, image::Rgba([1, 2, 3, 4]));
            let image = tile_image(pixels);
            assert_eq!(image.frame_count(), 9);
            assert_eq!(
                image.size(8),
                size((width % TILE).into(), (height % TILE).into())
            );
            assert!(image.as_bytes(8).unwrap().ends_with(&[1, 2, 3, 4]));
        }
    }
}
