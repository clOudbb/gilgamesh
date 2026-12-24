use super::*;
use library::{Kind, Order};

use crate::store::{FolderConflict, FolderStamp, Vault};
use gpui_kit::component::{Disableable, checkbox::Checkbox, menu::PopupMenu};

pub(super) fn library_menu(
    key: LibraryKey,
    view: WeakEntity<Desktop>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |menu, _, _| {
        let key = key.clone();
        let view = view.clone();
        let target = key.clone();
        let owner = view.clone();
        menu.item(
            PopupMenuItem::new("校准文件格式…")
                .icon(icon("scan"))
                .on_click(move |_, win, cx| {
                    let _ = owner.update(cx, |s, cx| s.begin_repair(target.clone(), None, win, cx));
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new("删除库")
                .icon(icon("trash"))
                .on_click(move |_, win, cx| {
                    let _ = view.update(cx, |s, cx| s.confirm_removal(key.clone(), win, cx));
                }),
        )
    }
}

pub(super) fn file_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<Desktop>,
    file: &Entry,
    index: usize,
    cx: &mut App,
) -> PopupMenu {
    let _ = view.update(cx, |s, cx| {
        if s.library.items.get(index) == Some(file) {
            s.selection = Some(index);
            cx.notify();
        }
    });
    let item = |name: &'static str,
                symbol: &str,
                action: fn(&mut Desktop, usize, &mut Window, &mut Cx)| {
        let view = view.clone();
        let file = file.clone();
        PopupMenuItem::new(name)
            .icon(icon(symbol))
            .on_click(move |_, win, cx| {
                let _ = view.update(cx, |s, cx| {
                    if s.library.items.get(index) != Some(&file) {
                        s.notice = Some("文件列表已变化，请重新选择文件".into());
                    } else {
                        s.selection = Some(index);
                        win.focus(&s.focus, cx);
                        action(s, index, win, cx);
                    }
                    cx.notify()
                });
            })
    };
    if file.dimensions.is_some() {
        menu = menu.item(item("快速预览", "maximize-2", |s, i, _, _| {
            s.open_preview(i)
        }));
    }
    menu.item(item("打开文件", "external-link", |s, i, _, cx| {
        cx.open_with_system(&s.library.items[i].path)
    }))
    .item(item("显示所在位置", "folder-open", |s, i, _, cx| {
        cx.reveal_path(&s.library.items[i].path)
    }))
    .separator()
    .item(item("校准文件格式…", "scan", |s, i, win, cx| {
        let key =
            s.db.data
                .selected
                .map(LibraryKey::Remote)
                .or_else(|| s.db.data.folder.clone().map(LibraryKey::Local));
        if let Some(key) = key {
            s.begin_repair(key, Some(s.library.items[i].clone()), win, cx);
        }
    }))
    .item(item("重命名", "pencil", |s, _, win, cx| {
        s.rename(win, cx)
    }))
    .item(item(
        if cfg!(target_os = "macos") {
            "移至废纸篓"
        } else {
            "移至回收站"
        },
        "trash",
        |s, _, _, cx| s.delete(cx),
    ))
}

pub(super) enum Dialog {
    Repair(Box<repair::Repair>),
    Rename(Entry, Entity<InputState>),
    Delete(Entry),
    RemoveLibrary {
        key: LibraryKey,
        path: PathBuf,
        delete: crate::core::Check<FolderStamp>,
        checked: bool,
    },
    Conflict {
        target: FolderConflict,
        checked: bool,
    },
}
pub(super) fn label(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_color(p.muted)
        .text_size(px(13.))
        .child(text.into())
}

pub(super) fn bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1048576.)
    }
}

impl Desktop {
    pub(super) fn filter(&mut self, cx: &mut Cx) {
        self.indices = self
            .library
            .find(&self.search.read(cx).value(), self.kind, self.order);
        self.selection = self.selection.filter(|i| self.indices.contains(i));
        self.preview = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn key(&mut self, e: &KeyDownEvent, win: &mut Window, cx: &mut Cx) {
        let key = e.keystroke.key.as_str();
        if self.dialog.is_some() {
            if key == "escape" {
                self.dismiss_dialog(win, cx);
            }
            return;
        }
        if self.preview.is_some() && self.preview_key(key, win, cx) {
            return;
        }
        if e.keystroke.modifiers.platform || e.keystroke.modifiers.control {
            match key {
                "1" => self.navigate(Screen::Library, win, cx),
                "2" => self.navigate(Screen::Downloads, win, cx),
                "3" => self.navigate(Screen::Settings(Section::Accounts), win, cx),
                "n" => self.navigate(Screen::Submit, win, cx),
                "o" => self.choose(self.screen == Screen::Submit, win, cx),
                "f" if self.screen == Screen::Library && self.preview.is_none() => {
                    win.focus(&self.search.focus_handle(cx), cx)
                }
                "r" if self.screen == Screen::Library => self.refresh(cx),
                _ => return,
            }
            return;
        }
        if self.screen != Screen::Library {
            if key == "escape" {
                match self.screen {
                    Screen::Submit => self.navigate(self.back_to, win, cx),
                    Screen::Settings(_) => self.navigate(self.settings_back, win, cx),
                    _ => {}
                }
            }
            return;
        }
        if key == "escape" {
            self.preview = None;
            win.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if !self.focus.is_focused(win) {
            return;
        }
        match key {
            "right" | "down" => self.change_selection(1, cx),
            "left" | "up" => self.change_selection(-1, cx),
            "f2" if self.preview.is_none() => self.rename(win, cx),
            "delete" | "backspace" if self.preview.is_none() => self.delete(cx),
            "space" if let Some(i) = self.selection => {
                if self.preview.is_some() {
                    self.preview = None;
                } else {
                    self.open_preview(i);
                }
                cx.notify()
            }
            "enter" if let Some(i) = self.preview.as_ref().map(|v| v.index).or(self.selection) => {
                cx.open_with_system(&self.library.items[i].path)
            }
            _ => {}
        }
    }

    pub(super) fn change_selection(&mut self, delta: isize, cx: &mut Cx) {
        if let Some(viewer) = &self.preview {
            if let Some(next) = library::adjacent(&self.indices, Some(viewer.index), delta)
                && next != viewer.index
            {
                self.open_preview(next);
            }
        } else {
            self.selection = library::adjacent(&self.indices, self.selection, delta);
            self.reveal = true;
        }
        cx.notify();
    }

    pub(super) fn browser(&mut self, width: f32, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let filter = match self.kind {
            Kind::All => "全部",
            Kind::Images => "图片",
            Kind::Files => "附件",
        };
        let order = match self.order {
            Order::Recent => "最近修改",
            Order::Name => "名称",
            Order::Size => "文件大小",
        };
        let detail = self.selection.filter(|_| self.inspect);
        let tools = row()
            .gap_2()
            .pb_4()
            .flex_shrink_0()
            .child(
                div().w(px(232.)).min_w(px(104.)).child(
                    Input::new(&self.search)
                        .prefix(icon("search"))
                        .cleanable(true),
                ),
            )
            .child(
                Button::new("filter")
                    .ghost()
                    .icon(icon("list-filter"))
                    .label(filter)
                    .tooltip("切换类型")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.kind = match s.kind {
                            Kind::All => Kind::Images,
                            Kind::Images => Kind::Files,
                            Kind::Files => Kind::All,
                        };
                        s.filter(cx)
                    })),
            )
            .child(
                Button::new("sort")
                    .ghost()
                    .icon(icon("arrow-down-wide-narrow"))
                    .label(order)
                    .tooltip("切换排序")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.order = match s.order {
                            Order::Recent => Order::Name,
                            Order::Name => Order::Size,
                            Order::Size => Order::Recent,
                        };
                        s.filter(cx)
                    })),
            )
            .child(div().flex_1())
            .child(
                tool("less", "minus", "缩小缩略图").on_click(cx.listener(|s, _, _, cx| {
                    s.height = (s.height - 28.).max(84.);
                    s.reveal = true;
                    cx.notify()
                })),
            )
            .child(glyph("image", 16.).text_color(p.muted))
            .child(
                tool("more", "plus", "放大缩略图").on_click(cx.listener(|s, _, _, cx| {
                    s.height = (s.height + 28.).min(336.);
                    s.reveal = true;
                    cx.notify()
                })),
            )
            .child(
                tool("inspect", "panel-right", "切换文件详情").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.inspect = !s.inspect;
                        if s.inspect && s.selection.is_none() {
                            s.selection = s.indices.first().copied()
                        }
                        s.reveal = true;
                        cx.notify()
                    },
                )),
            );
        let grid = self.gallery(width - if detail.is_some() { 252. } else { 0. }, cx);
        column()
            .min_h_0()
            .flex_1()
            .child(tools)
            .child(
                row()
                    .min_h_0()
                    .flex_1()
                    .items_stretch()
                    .child(grid)
                    .when_some(detail, |v, i| v.child(self.inspector(i, cx))),
            )
            .child(
                row()
                    .gap_2()
                    .h_10()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(if self.busy {
                        "正在读取…".into()
                    } else {
                        format!("{} 个文件", self.indices.len())
                    })
                    .when_some(self.selection, |v, i| {
                        v.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(format!("·  {}", self.library.items[i].name())),
                        )
                    }),
            )
    }

    fn inspector(&self, i: usize, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let e = &self.library.items[i];
        let file = e.path.clone();
        let path = file.clone();
        column()
            .ml_4()
            .pl_4()
            .w(px(236.))
            .border_l_1()
            .border_color(p.line)
            .gap_3()
            .flex_shrink_0()
            .child(row().justify_between().child("文件详情").child(
                tool("collapse", "x", "收起").on_click(cx.listener(|s, _, _, cx| {
                    s.inspect = false;
                    cx.notify()
                })),
            ))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(e.name()),
            )
            .child(label(
                format!("{}   ·   {}", e.extension().to_uppercase(), bytes(e.size)),
                p,
            ))
            .when_some(e.detected.as_deref(), |v, format| {
                v.child(label(format!("识别格式  {}", format.to_uppercase()), p))
            })
            .when_some(e.dimensions, |v, (w, h)| {
                v.child(label(format!("{w} × {h} px"), p))
            })
            .child(div().mt_2().child("位置"))
            .child(
                label(
                    file.parent()
                        .unwrap_or(&file)
                        .to_string_lossy()
                        .into_owned(),
                    p,
                )
                .overflow_hidden()
                .max_h(px(110.)),
            )
            .child(
                Button::new("open")
                    .label("打开文件")
                    .icon(icon("external-link"))
                    .on_click(move |_, _, cx| cx.open_with_system(&file)),
            )
            .child(
                Button::new("reveal")
                    .label("显示所在位置")
                    .icon(icon("folder-open"))
                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
            )
    }

    fn rename(&mut self, win: &mut Window, cx: &mut Cx) {
        if let Some(i) = self.selection {
            let e = self.library.items[i].clone();
            let input = cx.new(|cx| InputState::new(win, cx).default_value(e.name()));
            win.focus(&input.focus_handle(cx), cx);
            self.dialog = Some(Dialog::Rename(e, input));
            cx.notify()
        }
    }
    fn delete(&mut self, cx: &mut Cx) {
        if let Some(i) = self.selection {
            self.dialog = Some(Dialog::Delete(self.library.items[i].clone()));
            cx.notify()
        }
    }
    fn confirm_removal(&mut self, key: LibraryKey, win: &mut Window, cx: &mut Cx) {
        let Ok(folder) = self.db.data.library_path(&key) else {
            return;
        };
        let path = folder.to_owned();
        let delete = self.db.folder_stamp(&path, Some(&key));
        self.dialog = Some(Dialog::RemoveLibrary {
            key,
            path,
            delete,
            checked: false,
        });
        self.notice = None;
        win.focus(&self.focus, cx);
        cx.notify();
    }

    fn accept_dialog(&mut self, win: &mut Window, cx: &mut Cx) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        win.focus(&self.focus, cx);
        self.notice = None;
        match &dialog {
            Dialog::Repair(_) => return,
            Dialog::Conflict { target, checked } => {
                if *checked && let Ok(stamp) = &target.replace {
                    self.join_queue(Some(stamp), win, cx);
                }
            }
            Dialog::RemoveLibrary {
                key,
                delete,
                checked,
                ..
            } => {
                let stamp = if *checked {
                    let Ok(stamp) = delete else { return };
                    Some(stamp)
                } else {
                    None
                };
                let active = (self.db.data.selected, self.db.data.folder.clone());
                if let Err(e) = self.db.remove_library(key, stamp, &Vault) {
                    self.notice = Some(e.into());
                }
                if active != (self.db.data.selected, self.db.data.folder.clone()) {
                    self.reset_library(win, cx);
                } else if *checked {
                    self.refresh(cx);
                }
            }
            Dialog::Rename(file, _) | Dialog::Delete(file) => {
                let Some(root) = self.db.data.current_folder() else {
                    return;
                };
                let result = if let Dialog::Rename(_, field) = &dialog {
                    file.rename(root, &self.db.root, &field.read(cx).value())
                        .map(|_| ())
                } else {
                    file.trash(root, &self.db.root)
                };
                if let Err(e) = result {
                    self.notice = Some(format!("未完成操作 · {e}"));
                    self.dialog = Some(dialog);
                } else {
                    self.refresh(cx)
                }
            }
        }
        cx.notify();
    }

    pub(super) fn modal(&self, d: &Dialog, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let trash = if cfg!(target_os = "macos") {
            "废纸篓"
        } else {
            "回收站"
        };
        let path_label = |path: &std::path::Path| {
            div()
                .id("dialog-path")
                .max_h(px(112.))
                .overflow_scroll()
                .p_2()
                .rounded_md()
                .bg(p.tile)
                .child(path.display().to_string())
        };
        let check = |text: &'static str, value: bool, disabled: bool, cx: &mut Cx| {
            Checkbox::new("confirm-files")
                .label(text)
                .checked(value)
                .disabled(disabled)
                .on_change(cx.listener(|s, value: &bool, _, cx| {
                    if let Some(
                        Dialog::RemoveLibrary { checked, .. } | Dialog::Conflict { checked, .. },
                    ) = &mut s.dialog
                    {
                        *checked = *value;
                        cx.notify();
                    }
                }))
        };
        let (title_text, body, accept) = match d {
            Dialog::Repair(state) => return self.repair_modal(state, cx),
            Dialog::Rename(_, field) => (
                "重命名文件",
                Input::new(field).into_any_element(),
                primary(Button::new("apply").label("保存"), cx),
            ),
            Dialog::Delete(file) => (
                "移至废纸篓或回收站？",
                column()
                    .gap_2()
                    .child(div().truncate().child(file.name()))
                    .child(label("本地文件将被移除。下载记录和去重归档会保留。", p))
                    .into_any_element(),
                Button::new("apply").danger().label("移除文件"),
            ),
            Dialog::RemoveLibrary { key, path, delete, checked } => (
                match key {
                    LibraryKey::Local(_) => "删除本地库？",
                    LibraryKey::Remote(_) => "删除远端库？",
                },
                column().gap_3()
                    .child(path_label(path))
                    .child(label("默认只解除 Gilgamesh 与文件夹的关联。下载任务和历史记录会保留。", p))
                    .child(check("同时删除本地文件", *checked, delete.is_err(), cx))
                    .child(match delete {
                        Ok(_) => label(format!("勾选后，整个文件夹及其全部内容（包括未显示的文件）将移至{trash}。"), p)
                            .when(*checked, |v| v.text_color(p.danger_icon)),
                        Err(reason) => label(*reason, p).text_color(p.warning),
                    })
                    .into_any_element(),
                Button::new("apply").danger().label(if *checked { "删除库和文件夹" } else { "仅解除关联" }),
            ),
            Dialog::Conflict { target, checked } => (
                "保存位置已存在同名项目",
                column().gap_3()
                    .child(path_label(&target.path))
                    .child("返回修改远端库名称可保留原有内容。")
                    .child(match &target.replace {
                        Ok(stamp) => column().gap_3()
                            .when_some(stamp.linked.as_ref(), |v, key| v.child(label(match key {
                                LibraryKey::Remote(_) => "这也会替换原远端库及其同步来源，下载记录保留。",
                                LibraryKey::Local(_) => "该文件夹已关联本地库，该库的内容也将被替换。",
                            }, p)))
                            .child(label(format!("加入队列时会将原文件夹及全部内容移至{trash}，再新建同名文件夹。下载仍按所选去重规则执行，失败或跳过时不会自动恢复。"), p).text_color(p.danger_icon))
                            .child(check("我确认覆盖整个文件夹", *checked, false, cx)),
                        Err(reason) => column().child(label(*reason, p).text_color(p.warning)),
                    })
                    .into_any_element(),
                Button::new("apply").danger().label("覆盖并加入队列").disabled(!*checked || target.replace.is_err()),
            ),
        };
        row()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.overlay)
            .justify_center()
            .child(
                column()
                    .w(px(432.))
                    .p_6()
                    .gap_5()
                    .rounded_xl()
                    .shadow_lg()
                    .bg(p.canvas)
                    .child(title(title_text))
                    .child(body)
                    .child(
                        row()
                            .gap_2()
                            .justify_end()
                            .child(Button::new("cancel").label("取消").on_click(cx.listener(
                                |s, _, win, cx| {
                                    s.dialog = None;
                                    win.focus(&s.focus, cx);
                                    cx.notify()
                                },
                            )))
                            .when(matches!(d, Dialog::Conflict { .. }), |row| {
                                row.child(primary(Button::new("change-name").label("返回改名"), cx)
                                    .on_click(cx.listener(|s, _, win, cx| {
                                        if let Some(Dialog::Conflict { target, .. }) = s.dialog.take() {
                                            s.edit_download_name(&target.path, win, cx);
                                        }
                                    })))
                            })
                            .when(!matches!(d, Dialog::Conflict { target, .. } if target.replace.is_err()), |row| {
                                row.child(accept.on_click(cx.listener(|s, _, win, cx| s.accept_dialog(win, cx))))
                            }),
                    ),
            )
    }
}
