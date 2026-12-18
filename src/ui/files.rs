use super::*;
use library::{Kind, Order};

pub(super) enum Dialog {
    Rename(Entry, Entity<InputState>),
    Delete(Entry),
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
        if self.dialog.is_none()
            && (e.keystroke.modifiers.platform || e.keystroke.modifiers.control)
        {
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
            self.dialog = None;
            self.preview = None;
            win.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.dialog.is_some() || !self.focus.is_focused(win) {
            return;
        }
        match key {
            "right" | "down" => self.change_selection(1, cx),
            "left" | "up" => self.change_selection(-1, cx),
            "f2" if self.preview.is_none() => self.rename(win, cx),
            "delete" | "backspace" if self.preview.is_none() => self.delete(cx),
            "space" if self.selection.is_some() => {
                self.preview = if self.preview.is_some() {
                    None
                } else {
                    self.selection
                };
                cx.notify()
            }
            "enter" if let Some(i) = self.preview.or(self.selection) => {
                cx.open_with_system(&self.library.items[i].path)
            }
            _ => {}
        }
    }

    fn change_selection(&mut self, delta: isize, cx: &mut Cx) {
        if self.preview.is_some() {
            self.preview = library::adjacent(&self.indices, self.preview, delta)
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
                        .child(
                            tool("rename", "pencil", "重命名")
                                .on_click(cx.listener(|s, _, win, cx| s.rename(win, cx))),
                        )
                        .child(
                            tool("trash", "trash", "移至废纸篓或回收站")
                                .on_click(cx.listener(|s, _, _, cx| s.delete(cx))),
                        )
                        .child(
                            tool("preview", "maximize-2", "预览 · 空格").on_click(cx.listener(
                                |s, _, win, cx| {
                                    s.preview = s.selection;
                                    win.focus(&s.focus, cx);
                                    cx.notify()
                                },
                            )),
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

    pub(super) fn viewer(&mut self, i: usize, win: &mut Window, cx: &mut Cx) -> Div {
        let photo = self.photo(i, true, win, cx);
        column()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgb(0x111113))
            .text_color(white())
            .p_5()
            .child(
                row()
                    .gap_4()
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .child(self.library.items[i].name()),
                    )
                    .child(
                        tool("exit-preview", "x", "返回 · Esc").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.preview = None;
                                cx.notify()
                            },
                        )),
                    ),
            )
            .child(
                row()
                    .min_h_0()
                    .flex_1()
                    .gap_4()
                    .py_4()
                    .child(
                        tool("previous", "chevron-left", "上一张")
                            .on_click(cx.listener(|s, _, _, cx| s.change_selection(-1, cx))),
                    )
                    .child(div().h_full().min_w_0().flex_1().child(photo))
                    .child(
                        tool("next", "chevron-right", "下一张")
                            .on_click(cx.listener(|s, _, _, cx| s.change_selection(1, cx))),
                    ),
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
    pub(super) fn modal(&self, d: &Dialog, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let (title_text, body, accept) = match d {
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
                            .child(accept.on_click(cx.listener(|s, _, win, cx| {
                                let Some(root) = s.db.data.current_folder() else {
                                    return;
                                };
                                let result = match &s.dialog {
                                    Some(Dialog::Rename(file, field)) => file
                                        .rename(root, &s.db.root, &field.read(cx).value())
                                        .map(|_| ()),
                                    Some(Dialog::Delete(file)) => file.trash(root, &s.db.root),
                                    None => return,
                                };
                                if let Err(e) = result {
                                    s.notice = Some(format!("未完成操作 · {e}"))
                                } else {
                                    s.dialog = None;
                                    s.notice = None;
                                    win.focus(&s.focus, cx);
                                    s.refresh(cx)
                                }
                                cx.notify()
                            }))),
                    ),
            )
    }
}
