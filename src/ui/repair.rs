use super::*;
use crate::{
    library::repair::{Plan, Scope, category},
    magika::{Magika, Status},
};
use gpui_kit::component::{Disableable, checkbox::Checkbox};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) enum Repair {
    Options(LibraryKey, bool),
    Scanning(Arc<AtomicBool>),
    Preview(Batch),
    Conflicts(Batch, usize),
    Applying,
    Done(Batch),
}

pub(super) struct Batch {
    key: LibraryKey,
    scope: Scope,
    plan: Plan,
}

impl Desktop {
    pub(super) fn begin_repair(
        &mut self,
        key: LibraryKey,
        file: Option<Entry>,
        win: &mut Window,
        cx: &mut Cx,
    ) {
        self.notice = None;
        win.focus(&self.focus, cx);
        if let Err(e) = self.db.repair_scope(&key) {
            self.notice = Some(e.into());
        } else if self.component.busy.is_some() || self.component.status != Some(Status::Ready) {
            self.navigate(Screen::Settings(Section::Components), win, cx);
            self.notice = Some("校准需要 Magika，请先完成安装或更新".into());
        } else if file.is_some() {
            self.detect_files(key, file, false, cx);
        } else {
            self.show_repair(Repair::Options(key, !self.db.data.repair_root_only), cx);
        }
        cx.notify();
    }

    fn show_repair(&mut self, state: Repair, cx: &mut Cx) {
        self.dialog = Some(Dialog::Repair(Box::new(state)));
        cx.notify();
    }

    fn repair_mut(&mut self) -> Option<&mut Repair> {
        match self.dialog.as_mut()? {
            Dialog::Repair(state) => Some(state),
            _ => None,
        }
    }

    pub(super) fn dismiss_dialog(&mut self, win: &mut Window, cx: &mut Cx) {
        match self.repair_mut() {
            Some(Repair::Scanning(stop)) => stop.store(true, Ordering::Relaxed),
            Some(Repair::Applying) => return,
            _ => {}
        }
        self.dialog = None;
        win.focus(&self.focus, cx);
        cx.notify();
    }

    fn detect_files(&mut self, key: LibraryKey, file: Option<Entry>, recursive: bool, cx: &mut Cx) {
        let scope = match self.db.repair_scope(&key) {
            Ok(scope) => scope,
            Err(e) => {
                self.notice = Some(e.into());
                cx.notify();
                return;
            }
        };
        if file.is_none() {
            self.db.data.repair_root_only = !recursive;
            self.save();
        }
        let app = Magika::new(&self.db.root);
        let stop = Arc::new(AtomicBool::new(false));
        self.show_repair(Repair::Scanning(stop.clone()), cx);
        let cancelled = stop.clone();
        let task = cx.background_executor().spawn(async move {
            let plan = scope.scan(file, recursive, &app.reader()?, &stop)?;
            Ok::<_, std::io::Error>(Batch { key, scope, plan })
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |s, cx| {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(batch) => s.show_repair(Repair::Preview(batch), cx),
                    Err(e) => {
                        s.dialog = None;
                        s.notice = Some(format!("检测未完成 · {e}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn apply_repair(&mut self, choice: Option<bool>, cx: &mut Cx) {
        let Some(Dialog::Repair(state)) = self.dialog.take() else {
            return;
        };
        let (Repair::Preview(mut batch) | Repair::Conflicts(mut batch, _)) = *state else {
            return;
        };
        if !self
            .db
            .repair_scope(&batch.key)
            .is_ok_and(|scope| scope == batch.scope)
        {
            self.notice = Some("库范围或下载状态已变化，请重新检测".into());
            cx.notify();
            return;
        }
        self.show_repair(Repair::Applying, cx);
        let task = cx.background_executor().spawn(async move {
            if choice.is_none() {
                let count = batch.plan.conflicts();
                if count > 0 {
                    return Repair::Conflicts(batch, count);
                }
            }
            batch.plan.apply(&batch.scope, choice.unwrap_or(false));
            Repair::Done(batch)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |s, cx| {
                if matches!(result, Repair::Done(_)) {
                    s.refresh(cx);
                }
                s.show_repair(result, cx);
            });
        })
        .detach();
    }

    fn repair_row(&self, i: usize, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let Some(Dialog::Repair(state)) = &self.dialog else {
            return div();
        };
        let (Repair::Preview(batch) | Repair::Done(batch)) = state.as_ref() else {
            return div();
        };
        let item = &batch.plan.rows[i];
        let path = item
            .file
            .path
            .strip_prefix(&batch.scope.root)
            .unwrap_or(&item.file.path);
        let target = item
            .target
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let detail = format!(
            "{} → {target}  {}",
            path.display(),
            item.result.as_deref().unwrap_or_default()
        );
        row()
            .h(px(40.))
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(p.line)
            .when(item.result.is_none(), |v| {
                v.child(
                    Checkbox::new(("change", i))
                        .aria_label(detail.clone())
                        .checked(item.selected)
                        .on_change(cx.listener(move |s, checked: &bool, _, cx| {
                            if let Some(Repair::Preview(b)) = s.repair_mut() {
                                b.plan.rows[i].selected = *checked;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(div().flex_1().truncate().child(path.display().to_string()))
            .child(label(category(path), p))
            .child(glyph("arrow-right", 14.).text_color(p.muted))
            .child(label(category(&item.target), p))
            .child(div().flex_1().truncate().child(target))
            .when_some(item.result.clone(), |v, result| {
                v.child(label(result, p).max_w(px(94.)).truncate())
            })
            .child(tool_for_row(i, detail))
    }

    pub(super) fn repair_modal(&self, state: &Repair, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let mut actions = row().gap_2().justify_end();
        if !matches!(state, Repair::Applying) {
            actions = actions.child(
                Button::new("close-repair")
                    .label(if matches!(state, Repair::Done(_)) {
                        "完成"
                    } else {
                        "取消"
                    })
                    .on_click(cx.listener(|s, _, win, cx| s.dismiss_dialog(win, cx))),
            );
        }
        let mut content = column().gap_3();
        let mut wide = false;
        let heading = match state {
            Repair::Options(key, include) => {
                if let Ok(path) = self.db.data.library_path(key) {
                    content = content.child(
                        div()
                            .id("repair-root")
                            .max_h(px(110.))
                            .overflow_scroll()
                            .child(label(path.display().to_string(), p)),
                    );
                }
                content = content
                    .child("根据文件内容检查扩展名，确认后才会修改。")
                    .child(
                        Checkbox::new("recursive")
                            .label("包含子目录")
                            .checked(*include)
                            .on_change(cx.listener(|s, checked: &bool, _, cx| {
                                if let Some(Repair::Options(_, value)) = s.repair_mut() {
                                    *value = *checked;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(label("独立添加的子库不会参与检测。", p));
                let (key, include) = (key.clone(), *include);
                actions = actions.child(
                    primary(Button::new("detect").label("开始检测"), cx).on_click(cx.listener(
                        move |s, _, _, cx| s.detect_files(key.clone(), None, include, cx),
                    )),
                );
                "校准文件格式"
            }
            Repair::Scanning(_) => {
                content = content.child(label("正在本机检测文件格式，尚未修改文件。", p));
                "正在检测"
            }
            Repair::Applying => {
                content = content.child(label("正在检查重名并处理已选文件，请稍候。", p));
                "正在校准"
            }
            Repair::Conflicts(_, count) => {
                content = content.child(format!("有 {count} 个目标名称冲突。可跳过冲突项，或为其添加 (1)、(2) 等编号。已有文件会保留。"));
                actions = actions
                    .child(
                        Button::new("skip")
                            .label("跳过冲突")
                            .on_click(cx.listener(|s, _, _, cx| s.apply_repair(Some(false), cx))),
                    )
                    .child(
                        primary(Button::new("number").label("自动重命名"), cx)
                            .on_click(cx.listener(|s, _, _, cx| s.apply_repair(Some(true), cx))),
                    );
                "文件名冲突"
            }
            Repair::Preview(batch) | Repair::Done(batch) => {
                wide = true;
                let plan = &batch.plan;
                let count = plan.rows.len();
                let done = matches!(state, Repair::Done(_));
                if done {
                    let skipped = plan
                        .rows
                        .iter()
                        .filter(|r| matches!(r.result.as_deref(), Some("未选择" | "重名跳过")))
                        .count();
                    content = content.child(format!(
                        "已校准 {} 项 · 跳过 {skipped} 项 · 失败 {} 项",
                        plan.changed, plan.failed
                    ));
                } else {
                    let checked = plan.rows.iter().filter(|r| r.selected).count();
                    content = content.child(format!(
                        "检测 {} 项 · 可校准 {count} 项 · 失败 {} 项",
                        plan.total, plan.failed
                    ));
                    if count > 0 {
                        content = content.child(
                            row()
                                .gap_3()
                                .child(
                                    Checkbox::new("all")
                                        .label("全选")
                                        .checked(checked == count)
                                        .on_change(cx.listener(|s, checked: &bool, _, cx| {
                                            if let Some(Repair::Preview(b)) = s.repair_mut() {
                                                for row in &mut b.plan.rows {
                                                    row.selected = *checked;
                                                }
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(label("仅预选同类格式。请核对新名称，校准后无法撤销。", p)),
                        );
                        actions = actions.child(
                            primary(
                                Button::new("apply-repair")
                                    .label(format!("校准 {checked} 项"))
                                    .disabled(checked == 0),
                                cx,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.apply_repair(None, cx))),
                        );
                    } else {
                        content = content.child(label(
                            "没有可明确修正的扩展名。已保留合法后缀、未知及暂不支持的格式。",
                            p,
                        ));
                    }
                }
                if count > 0 {
                    content = content.child(
                        uniform_list(
                            if done { "results" } else { "proposals" },
                            count,
                            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                range.map(|i| s.repair_row(i, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .h(px((count.min(6) * 40) as f32))
                        .w_full()
                        .bg(p.panel),
                    );
                }
                if done { "校准结果" } else { "校准预览" }
            }
        };
        row()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.overlay)
            .justify_center()
            .child(
                column()
                    .w(px(if wide { 698. } else { 472. }))
                    .p_6()
                    .gap_5()
                    .rounded_xl()
                    .shadow_lg()
                    .bg(p.canvas)
                    .child(title(heading))
                    .child(content)
                    .child(actions),
            )
    }
}

fn tool_for_row(index: usize, detail: String) -> Button {
    Button::new(("repair-detail", index))
        .ghost()
        .icon(icon("info"))
        .tooltip(detail)
}
