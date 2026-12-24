mod components;
mod files;
mod formats;
mod preview;
mod repair;
mod settings;
use settings::Section;
mod tasks;
use crate::{
    library::{self, Entry, Library},
    store::{LibraryKey, Store},
};
use files::{Dialog, label};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme, Icon, Theme,
    button::{Button, ButtonVariants},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

type Cx<'a> = Context<'a, Desktop>;

#[derive(Clone, Copy)]
struct Palette {
    canvas: Hsla,
    panel: Hsla,
    tile: Hsla,
    line: Hsla,
    ink: Hsla,
    muted: Hsla,
    tint: Hsla,
    accent: Hsla,
    primary: Hsla,
    primary_hover: Hsla,
    primary_pressed: Hsla,
    selected: Hsla,
    selected_text: Hsla,
    overlay: Hsla,
    hover: Hsla,
    danger: Hsla,
    danger_icon: Hsla,
    info: Hsla,
    warning: Hsla,
}

impl Palette {
    fn get(cx: &App) -> Self {
        let is_dark = cx.theme().is_dark();
        let color = |light, dark| Hsla::from(rgb(if is_dark { dark } else { light }));
        Self {
            canvas: color(0xfcfcfd, 0x111113),
            panel: color(0xf9f9fb, 0x18191b),
            tile: color(0xf0f0f3, 0x212225),
            line: color(0xd9d9e0, 0x363a3f),
            ink: color(0x1c2024, 0xedeef0),
            muted: color(0x60646c, 0xb0b4ba),
            tint: color(0xedf2fe, 0x182449),
            accent: color(0x3a5bc7, 0x9eb1ff),
            primary: rgb(0x3e63dd).into(),
            primary_hover: color(0x3358d4, 0x435db1),
            primary_pressed: color(0x3a5bc7, 0x3a4f97),
            selected: color(0xd2deff, 0x253974),
            selected_text: color(0x1f2d5c, 0xd6e1ff),
            overlay: black().opacity(if is_dark { 0.6 } else { 0.4 }),
            hover: color(0xe8e8ec, 0x272a2d),
            danger: color(0x641723, 0xffd1d9),
            danger_icon: color(0xce2c31, 0xff9592),
            info: color(0x113264, 0xc2e6ff),
            warning: color(0x4f3422, 0xffe7b3),
        }
    }
}

fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col()
}
fn icon(name: &str) -> Icon {
    Icon::default().path(format!("icons/{name}.svg"))
}
fn glyph(name: &str, sz: f32) -> Icon {
    icon(name).size(px(sz)).flex_shrink_0()
}
fn title(label: impl Into<SharedString>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(20.))
        .child(label.into())
}
fn primary(btn: Button, _: &App) -> Button {
    btn.primary()
}
fn tool(id: &'static str, name: &str, tip: &'static str) -> Button {
    Button::new(id).ghost().icon(icon(name)).tooltip(tip)
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Photo {
    path: PathBuf,
    modified: Option<std::time::SystemTime>,
    size: u64,
    preview: bool,
}

impl Photo {
    fn new(file: &Entry, preview: bool) -> Self {
        Self {
            path: file.path.clone(),
            modified: file.modified,
            size: file.size,
            preview,
        }
    }
}

impl Asset for Photo {
    type Source = Self;
    type Output = Option<Arc<RenderImage>>;
    fn load(source: Self, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        decode(source)
    }
}

async fn decode(source: Photo) -> Option<Arc<RenderImage>> {
    const THUMBNAIL: u32 = 512;
    const MAX_BYTES: u64 = 192 * 1024 * 1024;
    let mut reader = crate::recognition::image_reader(&source.path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BYTES);
    limits.max_image_width = Some(24000);
    limits.max_image_height = Some(24000);
    reader.limits(limits);
    let mut photo = reader.decode().ok()?;
    if !source.preview && photo.width().max(photo.height()) > THUMBNAIL {
        photo = photo.thumbnail(THUMBNAIL, THUMBNAIL);
    }
    if u64::from(photo.width()) * u64::from(photo.height()) * 4 > MAX_BYTES {
        return None;
    }
    let mut pixels = photo.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(if source.preview {
        preview::tile_image(pixels)
    } else {
        RenderImage::new(vec![image::Frame::new(pixels)])
    }))
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Library,
    Downloads,
    Submit,
    Settings(Section),
}
impl Screen {
    fn entry_label(self) -> &'static str {
        match self {
            Self::Settings(Section::Appearance) => "设置",
            _ => self.title(),
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Library => "资源库",
            Self::Downloads => "下载管理",
            Self::Submit => "新增下载",
            Self::Settings(section) => section.title(),
        }
    }
}
fn apply_theme(dark: Option<bool>, win: &mut Window, cx: &mut Cx) {
    use gpui_kit::component::ThemeMode;
    let mode = dark.map_or_else(
        || ThemeMode::from(win.appearance()),
        |v| if v { ThemeMode::Dark } else { ThemeMode::Light },
    );
    Theme::change(mode, Some(win), cx);
    let p = Palette::get(cx);
    Theme::update(cx, |theme| {
        theme.button_primary = p.primary;
        theme.button_primary_foreground = white();
        theme.button_primary_hover = p.primary_hover;
        theme.button_primary_active = p.primary_pressed;
        theme.ring = p.accent;
    })
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.refresh_stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.shutdown()
    }
}
impl Desktop {
    fn add_button(&self, cx: &mut Cx) -> Button {
        primary(Button::new("add").label("新增下载").icon(icon("plus")), cx)
            .on_click(cx.listener(|s, _, win, cx| s.navigate(Screen::Submit, win, cx)))
    }
    fn nav(
        &self,
        screen: Screen,
        symbol: &str,
        count: Option<usize>,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = Palette::get(cx);
        let active = self.screen == screen;
        row()
            .id(screen.entry_label())
            .role(Role::Button)
            .aria_label(screen.entry_label())
            .h_9()
            .px_3()
            .rounded_md()
            .gap_3()
            .cursor_pointer()
            .when(active, |v| {
                v.bg(p.selected)
                    .text_color(p.selected_text)
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!active, |v| v.hover(move |el| el.bg(p.hover)))
            .child(glyph(symbol, 17.))
            .child(screen.entry_label())
            .child(div().flex_1())
            .when_some(count, |v, n| {
                v.child(div().text_size(px(12.)).child(n.to_string()))
            })
            .on_click(cx.listener(move |s, _, win, cx| s.navigate(screen, win, cx)))
    }
}
pub struct Desktop {
    updates: crate::update::UpdateCoordinator,
    component: components::Component,
    screen: Screen,
    engines: Arc<crate::core::Engines>,
    active: Option<crate::core::Active>,
    form: tasks::Form,
    back_to: Screen,
    settings_back: Screen,
    limits: Vec<Entity<InputState>>,
    db: Store,
    search: Entity<InputState>,
    kind: library::Kind,
    order: library::Order,
    height: f32,
    inspect: bool,
    source_details: bool,
    preview: Option<preview::Viewer>,
    preview_asset: Option<Photo>,
    reveal: bool,
    dialog: Option<Dialog>,
    library: Arc<Library>,
    recognition: crate::recognition::Service,
    indices: Vec<usize>,
    selection: Option<usize>,
    busy: bool,
    refresh_stop: Arc<AtomicBool>,
    notice: Option<String>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    photos: VecDeque<Photo>,
}

impl Desktop {
    pub fn new(
        db: Store,
        engines: Arc<crate::core::Engines>,
        recognition: crate::recognition::Service,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        apply_theme(db.data.dark, window, cx);
        cx.on_app_quit(|s, _| {
            s.shutdown();
            async {}
        })
        .detach();
        cx.observe_window_appearance(window, |s, win, cx| apply_theme(s.db.data.dark, win, cx))
            .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索文件名"));
        cx.subscribe(&search, |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                app.filter(cx)
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut app = Self {
            updates: crate::update::UpdateCoordinator::default(),
            component: components::Component::default(),
            limits: settings::inputs(&db, &engines, window, cx),
            back_to: Screen::Library,
            settings_back: Screen::Library,
            db,
            screen: Screen::Library,
            form: tasks::Form::new(&engines, window, cx),
            engines,
            active: None,
            search,
            kind: library::Kind::All,
            order: library::Order::Recent,
            height: 168.,
            inspect: false,
            source_details: false,
            preview: None,
            preview_asset: None,
            reveal: false,
            dialog: None,
            library: Arc::default(),
            recognition,
            indices: Vec::new(),
            selection: None,
            busy: false,
            refresh_stop: Arc::default(),
            notice: None,
            focus,
            scroll: UniformListScrollHandle::new(),
            photos: VecDeque::new(),
        };
        app.manage(components::Action::Startup, cx);
        app.refresh(cx);
        app.advance(cx);
        // Defer native initialization until GPUI has opened the main window.
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = view.update(cx, |app, cx| {
                app.updates.start();
                app.schedule_checks(cx);
                cx.notify();
            });
        });
        app
    }

    fn save(&mut self) {
        if let Err(err) = self.db.save() {
            self.notice = Some(format!("无法保存设置 · {err}"))
        }
    }

    fn reset_library(&mut self, win: &mut Window, cx: &mut Cx) {
        self.preview = None;
        self.dialog = None;
        self.source_details = false;
        self.library = Arc::default();
        self.selection = None;
        self.indices.clear();
        self.kind = library::Kind::All;
        self.search.update(cx, |i, cx| i.set_value("", win, cx));
        self.refresh(cx);
    }
    fn choose(&mut self, download: bool, win: &mut Window, cx: &mut Cx) {
        let pending = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                if download {
                    "选择保存位置"
                } else {
                    "添加本地库"
                }
                .into(),
            ),
        });
        cx.spawn_in(win, async move |view, cx| {
            let result = pending.await;
            let _ = view.update_in(cx, |app, win, cx| {
                match result {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            if let Err(e) = library::validate_folder(&path, &app.db.root) {
                                app.notice = Some(e.to_string());
                                cx.notify();
                                return;
                            }
                            if download {
                                app.form.folder = Some(path);
                                app.notice = None;
                            } else {
                                app.db.data.select_local(path);
                                app.navigate(Screen::Library, win, cx);
                                app.save();
                                app.reset_library(win, cx);
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => app.notice = Some("无法打开文件夹选择器".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Cx) {
        use std::sync::atomic::Ordering;
        self.refresh_stop.store(true, Ordering::Relaxed);
        let Some(dir) = self.db.data.current_folder().map(PathBuf::from) else {
            self.busy = false;
            cx.notify();
            return;
        };
        self.refresh_stop = Arc::default();
        let stop = self.refresh_stop.clone();
        let cancelled = stop.clone();
        let recognition = self.recognition.clone();
        let previous = self.library.clone();
        self.busy = true;
        let private = self.db.root.clone();
        let scan = cx
            .background_executor()
            .spawn(async move { previous.refresh(&dir, &private, &recognition, &stop) });
        cx.spawn(async move |view, cx| {
            let result = scan.await;
            let _ = view.update(cx, |app, cx| {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                app.busy = false;
                match result {
                    Ok(library) => {
                        if library.unreadable > 0 {
                            app.notice = Some(format!("有 {} 项无法读取", library.unreadable))
                        }
                        let path = app.selection.map(|i| &app.library.items[i].path);
                        app.selection = path
                            .and_then(|path| library.items.iter().position(|i| &i.path == path));
                        app.preview = None;
                        app.library = Arc::new(library);
                        app.filter(cx);
                    }
                    Err(e) => app.notice = Some(format!("无法读取目录 · {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn thumbnail(&mut self, i: usize, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let file = &self.library.items[i];
        let p = Palette::get(cx);
        let fallback = |file: &Entry| {
            column()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .gap_2()
                .child(glyph("file", 26.))
                .child(file.name())
                .overflow_hidden()
                .into_any_element()
        };
        if file.dimensions.is_none() {
            return fallback(file);
        }
        let key = Photo::new(file, false);
        if let Some(pos) = self.photos.iter().position(|k| k == &key) {
            self.photos.remove(pos);
        }
        self.photos.push_back(key.clone());
        if self.photos.len() > 160
            && let Some(old) = self.photos.pop_front()
        {
            Self::release_photo(&old, window, cx);
        }
        match window.use_asset::<Photo>(&key, cx) {
            Some(Some(image)) => img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Some(None) => fallback(file),
            None => div().size_full().bg(p.tile).into_any_element(),
        }
    }

    fn release_photo(key: &Photo, window: &mut Window, cx: &mut Cx) {
        if let Some(Some(img)) = cx.fetch_asset::<Photo>(key) {
            cx.drop_image(img, Some(window));
        }
        cx.remove_asset::<Photo>(key);
    }

    fn release_preview(&mut self, window: &mut Window, cx: &mut Cx) {
        if let Some(key) = self.preview_asset.take() {
            Self::release_photo(&key, window, cx);
        }
    }

    fn gallery(&mut self, width: f32, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        if self.indices.is_empty() {
            let (symbol, heading, body) = if !self.library.items.is_empty() {
                return column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(glyph("search", 24.))
                    .child("未找到匹配的文件")
                    .child(label("试试其他名称或切换文件类型", p))
                    .into_any_element();
            } else if self.busy {
                ("loader", "正在读取文件夹", "正在整理图片和附件…")
            } else if self.db.data.current_folder().is_none() {
                (
                    "images",
                    "从一份收藏开始",
                    "添加已有图片文件夹，或新建下载以创建远端库。",
                )
            } else if self.db.data.remote().is_some() {
                (
                    "cloud-download",
                    "这个远端库还没有文件",
                    "可在下载管理查看进度。已归档的文件会自动跳过。",
                )
            } else {
                (
                    "folder-open",
                    "这个文件夹还没有内容",
                    "将文件放入此文件夹后，点右上角的刷新。",
                )
            };
            return column()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .pb_12()
                .child(
                    row()
                        .justify_center()
                        .size(px(72.))
                        .rounded(px(21.))
                        .text_color(p.accent)
                        .bg(p.tint)
                        .child(glyph(symbol, 32.)),
                )
                .child(title(heading).mt_2())
                .child(div().text_color(p.muted).mb_2().child(body))
                .when(!self.busy && self.db.data.current_folder().is_none(), |v| {
                    v.child(primary(
                        Button::new("choose")
                            .label("添加本地库")
                            .icon(icon("folder-open"))
                            .on_click(cx.listener(|s, _, win, cx| s.choose(false, win, cx))),
                        cx,
                    ))
                })
                .into_any_element();
        }
        let height = self.height;
        let rows = library::layout(&self.library.items, &self.indices, width, height);
        if std::mem::take(&mut self.reveal)
            && let Some(i) = self.selection
            && let Some(index) = rows.iter().position(|r| r.iter().any(|(k, _)| *k == i))
        {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest)
        }
        let list = uniform_list(
            "photos",
            rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, win, cx| {
                range
                    .map(|r| {
                        row()
                            .h(px(height + library::GAP))
                            .gap(px(library::GAP))
                            .children(rows[r].iter().map(|&(i, w)| {
                                let view = cx.weak_entity();
                                let file = s.library.items[i].clone();
                                row()
                                    .id(("file", i))
                                    .role(Role::Button)
                                    .aria_label(s.library.items[i].name())
                                    .h(px(height))
                                    .w(px(w))
                                    .rounded_md()
                                    .bg(p.tile)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .when(s.selection == Some(i), |el| {
                                        el.border_2().border_color(p.accent)
                                    })
                                    .child(s.thumbnail(i, win, cx))
                                    .on_click(cx.listener(move |s, event: &ClickEvent, win, cx| {
                                        if matches!(event, ClickEvent::Mouse(m) if m.up.button == MouseButton::Left)
                                            && event.click_count() == 2
                                            && s.selection == Some(i)
                                            && s.library.items[i].dimensions.is_some()
                                        {
                                            s.open_preview(i);
                                        }
                                        s.selection = Some(i);
                                        win.focus(&s.focus, cx);
                                        cx.notify()
                                    }))
                                    .context_menu(move |menu, _, cx| {
                                        files::file_menu(menu, &view, &file, i, cx)
                                    })
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div().min_h_0().flex_1().child(list).into_any_element()
    }
}

impl Desktop {
    fn libraries(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let entry = |name: String, remote: bool, active: bool, index: usize| {
            row()
                .id((if remote { "remote" } else { "local" }, index))
                .role(Role::Button)
                .aria_label(name.clone())
                .h_9()
                .px_3()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .flex_shrink_0()
                .when(active && self.screen == Screen::Library, |v| {
                    v.bg(p.tint).text_color(p.accent)
                })
                .hover(move |v| v.bg(p.hover))
                .child(glyph(if remote { "cloud" } else { "folder" }, 16.))
                .child(div().flex_1().truncate().child(name))
        };
        let data = &self.db.data;
        column()
            .id("library-list")
            .mt_4()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .child(
                row()
                    .h_8()
                    .flex_shrink_0()
                    .pl_3()
                    .justify_between()
                    .child(label("本地库", p))
                    .child(
                        tool("add-local", "plus", "添加本地库")
                            .on_click(cx.listener(|s, _, win, cx| s.choose(false, win, cx))),
                    ),
            )
            .when(data.locals.is_empty(), |v| {
                v.child(label("尚未添加文件夹", p).px_3().py_1())
            })
            .children(data.locals.iter().enumerate().map(|(i, path)| {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                let path = path.clone();
                let menu = files::library_menu(LibraryKey::Local(path.clone()), cx.weak_entity());
                entry(
                    name,
                    false,
                    data.selected.is_none() && data.folder.as_ref() == Some(&path),
                    i,
                )
                .on_click(cx.listener(move |s, _, win, cx| {
                    s.db.data.select_local(path.clone());
                    s.navigate(Screen::Library, win, cx);
                    s.save();
                    s.reset_library(win, cx);
                }))
                .context_menu(menu)
            }))
            .child(
                row()
                    .h_8()
                    .mt_3()
                    .flex_shrink_0()
                    .pl_3()
                    .justify_between()
                    .child(label("远端库", p))
                    .child(tool("new-remote", "plus", "新增下载").on_click(
                        cx.listener(|s, _, win, cx| s.navigate(Screen::Submit, win, cx)),
                    )),
            )
            .when(data.remotes.is_empty(), |v| {
                v.child(label("暂无下载来源", p).px_3().py_1())
            })
            .children(data.remotes.iter().enumerate().rev().map(|(i, r)| {
                let id = r.id;
                entry(r.plan.name.clone(), true, data.selected == Some(id), i)
                    .on_click(cx.listener(move |s, _, win, cx| {
                        s.db.data.selected = Some(id);
                        s.navigate(Screen::Library, win, cx);
                        s.save();
                        s.reset_library(win, cx);
                    }))
                    .context_menu(files::library_menu(
                        LibraryKey::Remote(id),
                        cx.weak_entity(),
                    ))
            }))
            .into_any_element()
    }
    fn source_panel(&self, remote: &crate::core::Remote, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let plan = &remote.plan;
        let mode = if plan.options.author.is_some() {
            "作者主页"
        } else {
            "单图 / 作品"
        };
        let account = plan
            .account
            .as_ref()
            .map_or("不使用账号", |a| a.name.as_str());
        let criteria = self.criteria(plan);
        column()
            .id("library-sources")
            .flex_shrink_0()
            .max_h(px(148.))
            .overflow_y_scroll()
            .border_b_1()
            .border_color(p.line)
            .pb_3()
            .mb_4()
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .flex_shrink_0()
                    .child(format!(
                        "{mode}   ·   {} 个来源   ·   {account}",
                        remote.sources.len()
                    ))
                    .child(
                        tool("hide-source", "x", "收起同步条件").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.source_details = false;
                                cx.notify()
                            },
                        )),
                    ),
            )
            .child(label(format!("本地目录  {}", plan.folder.display()), p).flex_shrink_0())
            .children(
                remote
                    .sources
                    .iter()
                    .map(|s| label(s.url.clone(), p).flex_shrink_0()),
            )
            .when(!criteria.is_empty(), |v| {
                v.child(label(criteria.join("   ·   "), p).flex_shrink_0())
            })
            .into_any_element()
    }
    fn sync(&mut self, cx: &mut Cx) {
        match self.db.sync() {
            Ok(()) => {
                self.notice = Some("已加入同步队列，可在下载管理中查看".into());
                self.advance(cx)
            }
            Err(e) => self.notice = Some(e.into()),
        }
        cx.notify();
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let p = Palette::get(cx);
        if self.preview.is_none() {
            self.release_preview(window, cx);
        }
        let width = f32::from(window.viewport_size().width);
        let side = if width < 1000. { 182. } else { 216. };

        let sidebar = column()
            .w(px(side))
            .flex_shrink_0()
            .h_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.line)
            .p_3()
            .gap_1();
        let sidebar = if let Screen::Settings(section) = self.screen {
            self.settings_sidebar(sidebar, section, cx)
        } else {
            let (symbol, tip) = settings::appearance(self.db.data.dark);
            sidebar
                .child(
                    row()
                        .h_12()
                        .gap_2()
                        .px_2()
                        .mb_4()
                        .child(
                            row()
                                .size_7()
                                .rounded_lg()
                                .bg(p.primary)
                                .text_color(white())
                                .justify_center()
                                .child(glyph("layers", 18.)),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(17.))
                                .child("Gilgamesh"),
                        ),
                )
                .child(self.nav(
                    Screen::Library,
                    "images",
                    Some(self.library.items.len()),
                    cx,
                ))
                .child(self.nav(
                    Screen::Downloads,
                    "download",
                    Some(self.db.data.queue.tasks.len()),
                    cx,
                ))
                .child(self.libraries(cx))
                .child(self.nav(Screen::Settings(Section::Accounts), "user-round", None, cx))
                .child(
                    row()
                        .gap_1()
                        .child(div().flex_1().child(self.nav(
                            Screen::Settings(Section::Appearance),
                            "settings",
                            None,
                            cx,
                        )))
                        .child(tool("theme", symbol, tip).on_click(cx.listener(
                            |s, _, win, cx| {
                                let next = match s.db.data.dark {
                                    None => Some(true),
                                    Some(true) => Some(false),
                                    Some(false) => None,
                                };
                                s.change_theme(next, win, cx)
                            },
                        ))),
                )
        };
        let page = match self.screen {
            Screen::Library => self.browser(width - side - 49., cx).into_any_element(),
            Screen::Downloads => self.downloads(cx),
            Screen::Submit => self.composer(window, cx),
            Screen::Settings(section) => self.settings(section, cx),
        };
        let body = column()
            .flex_1()
            .min_w_0()
            .h_full()
            .px_6()
            .child(
                row()
                    .h(px(76.))
                    .flex_shrink_0()
                    .gap_2()
                    .when(
                        self.screen != Screen::Library || self.db.data.current_folder().is_none(),
                        |v| v.child(title(self.screen.title())),
                    )
                    .when(
                        self.screen == Screen::Library && self.db.data.current_folder().is_some(),
                        |v| {
                            let remote = self.db.data.remote();
                            let folder = self
                                .db
                                .data
                                .current_folder()
                                .unwrap_or_else(|| std::path::Path::new(""));
                            let name = remote.map_or_else(
                                || {
                                    folder
                                        .file_name()
                                        .unwrap_or(folder.as_os_str())
                                        .to_string_lossy()
                                        .into_owned()
                                },
                                |r| r.plan.name.clone(),
                            );
                            let detail = match remote.and_then(|r| r.sources.first()) {
                                Some(source) => format!("远端库  ·  {}", source.url),
                                None => format!("本地库  ·  {}", folder.display()),
                            };
                            v.child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(title(name).truncate())
                                    .child(label(detail, p).truncate()),
                            )
                            .when(remote.is_some(), |v| {
                                v.child(tool("view-source", "info", "查看来源和同步条件").on_click(
                                    cx.listener(|s, _, _, cx| {
                                        s.source_details = !s.source_details;
                                        cx.notify()
                                    }),
                                ))
                            })
                            .child(
                                Button::new("refresh")
                                    .ghost()
                                    .icon(icon("refresh-cw"))
                                    .label("刷新")
                                    .tooltip("重新扫描本地文件夹")
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.notice = None;
                                        s.refresh(cx)
                                    })),
                            )
                            .when(
                                remote.is_some_and(|r| !r.sources.is_empty()),
                                |v| {
                                    v.child(
                                        Button::new("sync")
                                            .icon(icon("cloud-sync"))
                                            .label("同步")
                                            .tooltip("按原条件下载新增内容")
                                            .on_click(cx.listener(|s, _, _, cx| s.sync(cx))),
                                    )
                                },
                            )
                        },
                    )
                    .when(
                        self.screen != Screen::Library || self.db.data.current_folder().is_none(),
                        |v| v.child(div().flex_1()),
                    )
                    .when(self.screen == Screen::Submit, |v| {
                        v.child(self.submit_actions(cx))
                    })
                    .when(
                        self.screen == Screen::Library
                            || (self.screen == Screen::Downloads
                                && !self.db.data.queue.tasks.is_empty()),
                        |v| v.child(self.add_button(cx)),
                    ),
            )
            .when(self.screen == Screen::Library && self.source_details, |v| {
                v.when_some(self.db.data.remote(), |v, r| {
                    v.child(self.source_panel(r, cx))
                })
            })
            .child(page);
        row()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|s, _: &crate::CheckUpdates, _, cx| {
                s.check_updates(true, cx);
            }))
            .on_action(cx.listener(|s, _: &crate::OpenSettings, win, cx| {
                if s.dialog.is_none() && !matches!(s.screen, Screen::Settings(_)) {
                    s.navigate(Screen::Settings(Section::Appearance), win, cx)
                }
            }))
            .size_full()
            .text_size(px(14.))
            .bg(p.canvas)
            .text_color(p.ink)
            .child(sidebar)
            .child(body)
            .when_some(self.preview.as_ref().map(|v| v.index), |v, i| {
                v.child(self.viewer(i, window, cx))
            })
            .when_some(self.dialog.as_ref(), |v, d| v.child(self.modal(d, cx)))
            .when_some(self.notice.clone(), |root, message| {
                root.child(
                    row()
                        .absolute()
                        .bottom_5()
                        .right_5()
                        .p_3()
                        .gap_3()
                        .rounded_lg()
                        .bg(p.ink)
                        .text_color(p.canvas)
                        .child(message)
                        .child(tool("dismiss", "x", "关闭提示").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.notice = None;
                                cx.notify()
                            },
                        ))),
                )
            })
    }
}

#[cfg(test)]
mod photo_tests {
    use super::{Photo, decode};
    use crate::library::{self, Kind, Order};
    use std::{
        fs,
        future::Future,
        task::{Context, Poll, Waker},
    };

    #[test]
    fn external_extension_change_keeps_the_image_visible_and_decodable() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("photo.png");
        let renamed = root.path().join("photo.jpg");
        image::RgbImage::new(8, 5).save(&original).unwrap();
        let before = library::scan(root.path()).unwrap();
        fs::rename(&original, &renamed).unwrap();
        let after = library::scan(root.path()).unwrap();
        assert_eq!(after.items.len(), 1);
        let entry = &after.items[0];
        assert_eq!(entry.path, renamed);
        assert_eq!(entry.dimensions, before.items[0].dimensions);
        assert_eq!(entry.detected.as_deref(), Some("png"));
        assert_eq!(after.find("", Kind::Images, Order::Name), [0]);
        for preview in [false, true] {
            let mut load = std::pin::pin!(decode(Photo::new(entry, preview)));
            assert!(matches!(
                load.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Some(_))
            ));
        }
    }
}
