#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod core;
mod engines;
mod library;
mod magika;
mod proxy;
mod recognition;
mod store;
mod ui;
mod update;

use directories::ProjectDirs;
use gpui_kit::*;
use std::io;

fn main() -> Result<()> {
    let root = ProjectDirs::from("app", "Gilgamesh", "Gilgamesh")
        .ok_or_else(|| io::Error::other("Missing user data directory"))?
        .data_local_dir()
        .to_path_buf();
    let root = std::env::var_os("GILGAMESH_DATA_DIR")
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_absolute())
        .unwrap_or(root);
    let db = store::Store::open(root.clone());
    let magika = magika::Magika::new(&root);
    let recognition = recognition::Service::new(move || magika.reader().ok());
    let engines = engines::bundled(root);
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-,"
                    } else {
                        "ctrl-,"
                    },
                    OpenSettings,
                    None,
                ),
            ]);
            cx.set_menus([Menu::new("Gilgamesh").items([
                MenuItem::action("检查更新…", CheckUpdates),
                MenuItem::action("设置…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("退出 Gilgamesh", Quit),
            ])]);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1180.), px(780.)),
                    cx,
                ))),
                window_min_size: Some(size(px(840.), px(580.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Gilgamesh".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            match db {
                Ok(store) => open_startup_window(options, cx, move |win, cx| {
                    cx.new(|cx| {
                        ui::Desktop::new(store, std::sync::Arc::new(engines), recognition, win, cx)
                    })
                }),
                Err(error) => {
                    open_startup_window(options, cx, move |_, cx| cx.new(|_| StartupError(error)))
                }
            }
        });
    Ok(())
}

fn open_startup_window<V: Render>(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) {
    let opening = gpui_kit::open_window(options, cx, build);
    cx.spawn(async move |cx| match opening.await {
        Ok(_) => cx.update(|cx| cx.activate(true)),
        Err(error) => {
            eprintln!("Window initialization failed: {error}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

gpui_kit::actions!(gilgamesh, [Quit, OpenSettings, CheckUpdates]);

struct StartupError(io::Error);
impl Render for StartupError {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .flex_col()
            .gap_3()
            .bg(rgb(0x18191b))
            .text_color(rgb(0xedeef0))
            .child("无法打开 Gilgamesh 数据目录")
            .child("请关闭其他实例，检查目录权限与 state.json 后重试。原有数据已保留。")
            .child(self.0.to_string())
    }
}
