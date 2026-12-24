use super::*;
use crate::magika::{self, Magika, Operation, Stage, Status};
use gpui_kit::component::{
    Disableable, Sizable,
    progress::{Progress, ProgressCircle},
    spinner::Spinner,
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Component {
    pub status: Option<Status>,
    pub busy: Option<Arc<Operation>>,
    local: bool,
    feedback: Option<Feedback>,
    task: Option<Task<()>>,
}

enum Feedback {
    Installed { fading: bool },
    Cancelled,
    Failed(Stage, String),
}

pub(super) enum Action {
    Startup,
    Install(Option<PathBuf>),
    Remove,
}

fn download_percent(stage: Stage) -> Option<f32> {
    match stage {
        Stage::Downloading {
            received, total, ..
        } if received <= total && total > 0 => Some((100. * received as f64 / total as f64) as f32),
        _ => None,
    }
}

const STEPS: [&str; 4] = ["校验安装包", "解压组件", "验证组件", "完成安装"];

fn install_step(stage: Stage) -> Option<usize> {
    match stage {
        Stage::VerifyArchive => Some(0),
        Stage::Extract => Some(1),
        Stage::VerifyBinary => Some(2),
        Stage::Activate => Some(3),
        _ => None,
    }
}

impl Component {
    fn stage(&self) -> Option<Stage> {
        self.busy.as_ref().map(|op| op.stage())
    }

    pub(super) fn indicator(&self, p: Palette) -> Option<ProgressCircle> {
        let stage = self.stage()?;
        let percent = download_percent(stage);
        Some(
            ProgressCircle::new("magika-sidebar")
                .accessibility_label("识别组件进度")
                .color(p.accent)
                .value(percent.unwrap_or_default())
                .loading(percent.is_none()),
        )
    }

    fn finish(&mut self, stage: Stage, status: Option<Status>, error: Option<std::io::Error>) {
        self.busy = None;
        self.status = status;
        self.feedback = match (stage, error) {
            (Stage::Cancelling, _) => Some(Feedback::Cancelled),
            (_, Some(e)) => Some(Feedback::Failed(stage, e.to_string())),
            (Stage::Activate, None) if status == Some(Status::Ready) => {
                Some(Feedback::Installed { fading: false })
            }
            (Stage::Activate, None) => {
                Some(Feedback::Failed(stage, "安装后无法验证组件，请重试".into()))
            }
            _ => None,
        };
    }
}

impl Desktop {
    pub(super) fn manage(&mut self, action: Action, cx: &mut Cx) {
        if self.component.busy.is_some() {
            return;
        }
        let initial = match action {
            Action::Startup => Stage::Checking,
            Action::Install(None) => Stage::Connecting,
            Action::Install(Some(_)) => Stage::Importing,
            Action::Remove => Stage::Removing,
        };
        let op = Arc::new(Operation::new(initial));
        self.component.busy = Some(op.clone());
        self.component.local = initial == Stage::Importing;
        self.component.feedback = None;
        let app = Magika::new(&self.db.root);
        let worker = op.clone();
        let job = cx.background_executor().spawn(async move {
            let result = match action {
                Action::Startup => app.reconcile(|| app.install(None, &worker)),
                Action::Install(path) => app.install(path.as_deref(), &worker),
                Action::Remove => app.uninstall(),
            };
            let state = app.status();
            (
                state.as_ref().ok().copied(),
                result.err().or_else(|| state.err()),
            )
        });
        // Replacing this task also dismisses any previous success message.
        self.component.task = Some(cx.spawn(async move |view, cx| {
            let mut last = initial;
            while !job.is_ready() {
                let interval = if last.can_cancel() { 100 } else { 40 };
                cx.background_executor()
                    .timer(Duration::from_millis(interval))
                    .await;
                let stage = op.stage();
                if stage != last {
                    last = stage;
                    if view
                        .update(cx, |s, cx| {
                            if matches!(s.screen, Screen::Settings(_)) {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        op.cancel();
                        return;
                    }
                }
            }
            let (status, error) = job.await;
            let installed = view.update(cx, |s, cx| {
                let stage = op.stage();
                let changed = matches!(stage, Stage::Activate | Stage::Removing) && error.is_none();
                s.component.finish(stage, status, error);
                if changed {
                    s.refresh(cx);
                }
                cx.notify();
                matches!(s.component.feedback, Some(Feedback::Installed { .. }))
            });
            if !installed.unwrap_or(false) {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let fade = view.update(cx, |s, cx| {
                if cx.reduce_motion() || s.screen != Screen::Settings(Section::Components) {
                    return false;
                }
                s.component.feedback = Some(Feedback::Installed { fading: true });
                cx.notify();
                true
            });
            if fade.unwrap_or(false) {
                cx.background_executor().timer(FADE_TIME).await;
            }
            let _ = view.update(cx, |s, cx| {
                s.component.feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn import_magika(&mut self, cx: &mut Cx) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("导入 Magika 官方安装包".into()),
        });
        cx.spawn(async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update(cx, |s, cx| match selected {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        s.manage(Action::Install(Some(path)), cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    s.notice = Some("无法打开文件选择器".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn component_settings(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let component = &self.component;
        let stage = component.stage();
        let (state, action) = match component.status {
            Some(Status::Ready) => ("已安装 · 可离线使用", "重新安装"),
            Some(Status::Mismatch) => ("版本或校验不匹配 · 仅使用内置识别", "更新"),
            Some(Status::Absent) => ("未安装", "下载安装"),
            None => ("暂不可用", "重试安装"),
        };
        let state = match stage {
            Some(Stage::Checking) => "正在检查已安装的版本…",
            Some(Stage::Removing) => "正在卸载…",
            Some(Stage::Importing) => "正在导入本地安装包",
            Some(Stage::Cancelling) => "正在取消下载",
            Some(Stage::Connecting | Stage::Waiting | Stage::Downloading { .. }) => {
                "正在下载识别组件"
            }
            Some(_) => "正在安装识别组件",
            None => state,
        };
        let installed = matches!(component.status, Some(Status::Ready | Status::Mismatch));
        let disabled = stage.is_some() || magika::URL.is_none();
        let retry = matches!(component.feedback, Some(Feedback::Failed(failed, _))
            if !matches!(failed, Stage::Checking | Stage::Removing));
        let button = if stage.is_some_and(Stage::can_cancel) || stage == Some(Stage::Cancelling) {
            Button::new("cancel-magika")
                .label(if stage == Some(Stage::Cancelling) {
                    "正在取消"
                } else {
                    "取消下载"
                })
                .disabled(stage == Some(Stage::Cancelling))
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Some(op) = &s.component.busy {
                        op.cancel();
                        cx.notify();
                    }
                }))
        } else {
            let action = if retry && !component.local {
                "重试安装"
            } else {
                action
            };
            primary(
                Button::new("get-magika").label(action).disabled(disabled),
                cx,
            )
            .on_click(cx.listener(|s, _, _, cx| s.manage(Action::Install(None), cx)))
        };
        column()
            .id("component-settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_4()
            .pr_2()
            .child(
                row()
                    .py_4()
                    .gap_3()
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        column()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Magika  {}", magika::VERSION)),
                            )
                            .child(label(state, p)),
                    )
                    .when(installed, |v| {
                        v.child(
                            Button::new("remove-magika")
                                .label("卸载")
                                .disabled(stage.is_some())
                                .on_click(cx.listener(|s, _, _, cx| s.manage(Action::Remove, cx))),
                        )
                    })
                    .child(
                        Button::new("import-magika")
                            .label(if retry && component.local {
                                "重新导入"
                            } else {
                                "导入安装包"
                            })
                            .disabled(disabled)
                            .on_click(cx.listener(|s, _, _, cx| s.import_magika(cx))),
                    )
                    .child(button),
            )
            .when_some(component.panel(stage, p), |v, panel| v.child(panel))
            .child(label(
                "内置识别支持常见图片。安装后可在本机识别更多格式，文件不会上传。",
                p,
            ))
            .when_some(magika::URL, |v, url| {
                v.child(
                    column()
                        .gap_1()
                        .child(
                            row()
                                .gap_2()
                                .child(label("下载源", p))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("GitHub · google/magika"),
                                )
                                .child(div().flex_1())
                                .child(tool("copy-magika-url", "copy", "复制下载地址").on_click(
                                    cx.listener(move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url.to_owned(),
                                        ));
                                        s.notice = Some("已复制官方安装包下载地址".into());
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    Button::new("magika-package")
                                        .ghost()
                                        .label("获取官方安装包 ↗")
                                        .tooltip(url)
                                        .on_click(move |_, _, cx| cx.open_url(url)),
                                ),
                        )
                        .child(label(url, p).text_size(px(12.)).truncate()),
                )
            })
            .into_any_element()
    }
}

const FADE_TIME: Duration = Duration::from_millis(160);

impl Component {
    fn panel(&self, stage: Option<Stage>, p: Palette) -> Option<AnyElement> {
        let panel = column()
            .gap_4()
            .p_4()
            .rounded_lg()
            .bg(p.panel)
            .border_1()
            .border_color(p.line)
            .flex_shrink_0();
        let first = if self.local { "导入" } else { "下载" };
        let track = |index, failed| phase_track([first, "安装", "完成"], index, failed, p);
        let panel = match &self.feedback {
            Some(Feedback::Installed { fading }) => {
                let done = panel
                    .child(track(3, false))
                    .child(label("Magika 已安装，可识别更多文件格式。", p));
                if *fading {
                    return Some(
                        done.with_animation("magika-fade", Animation::new(FADE_TIME), |v, t| {
                            v.opacity(1. - t)
                        })
                        .into_any_element(),
                    );
                }
                done
            }
            Some(Feedback::Failed(stage, error)) => {
                let step = install_step(*stage);
                let name = match stage {
                    Stage::Checking => "检查版本",
                    Stage::Removing => "卸载",
                    _ => step.map_or(first, |i| STEPS[i]),
                };
                panel
                    .when(!matches!(stage, Stage::Checking | Stage::Removing), |v| {
                        v.child(track(usize::from(step.is_some()), true))
                    })
                    .child(label(format!("{name}失败 · {error}"), p).text_color(p.danger_icon))
            }
            Some(Feedback::Cancelled) => return Some(label("已取消下载", p).into_any_element()),
            None => {
                let stage = stage?;
                if let Some(index) = install_step(stage) {
                    panel.child(track(1, false)).child(installation(index, p))
                } else if matches!(stage, Stage::Checking | Stage::Removing) {
                    return None;
                } else {
                    panel.child(track(0, false)).child(transfer(stage, p))
                }
            }
        };
        Some(panel.into_any_element())
    }
}

fn phase_track(names: [&'static str; 3], current: usize, failed: bool, p: Palette) -> Div {
    let mut track = row().gap_3();
    for (i, name) in names.into_iter().enumerate() {
        let color = if i == current && failed {
            p.danger_icon
        } else if i <= current {
            p.accent
        } else {
            p.muted
        };
        let dot = row().size_5().justify_center().rounded_full();
        let dot = if i < current {
            dot.bg(p.tint).child(glyph("check", 14.))
        } else if i > current {
            dot.border_1()
                .border_color(p.line)
                .child(div().size_1().rounded_full().bg(p.muted))
        } else if failed {
            dot.child(glyph("circle-alert", 17.))
        } else {
            dot.child(Spinner::new().small().color(color))
        };
        track = track
            .when(i != 0, |v| {
                v.child(
                    div()
                        .flex_1()
                        .h_px()
                        .bg(if i <= current { p.accent } else { p.line }),
                )
            })
            .child(
                row()
                    .gap_2()
                    .text_color(color)
                    .font_weight(FontWeight::MEDIUM)
                    .child(dot)
                    .child(name),
            );
    }
    track
}

fn transfer(stage: Stage, p: Palette) -> Div {
    let value = download_percent(stage);
    let (text, rate) = match stage {
        Stage::Downloading {
            received,
            total,
            rate,
        } => (
            format!("{} / {}", files::bytes(received), files::bytes(total)),
            rate.map(|n| format!("{}/s", files::bytes(n))),
        ),
        Stage::Importing => ("正在读取本地安装包…".into(), None),
        Stage::Cancelling => ("正在取消下载…".into(), None),
        Stage::Waiting => ("正在等待下载源响应，尚未收到数据…".into(), None),
        _ => ("正在连接下载源…".into(), None),
    };
    column()
        .gap_2()
        .child(
            row()
                .gap_3()
                .child(label(text, p).text_color(p.ink))
                .when_some(rate, |v, speed| v.child(label(speed, p)))
                .child(div().flex_1())
                .when_some(value, |v, percent| {
                    v.child(
                        div()
                            .text_color(p.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}%", percent.floor() as u32)),
                    )
                }),
        )
        .child(
            Progress::new("magika-transfer")
                .accessibility_label("获取 Magika 安装包")
                .small()
                .color(p.accent)
                .value(value.unwrap_or_default())
                .loading(value.is_none()),
        )
}

fn installation(index: usize, p: Palette) -> Div {
    column()
        .gap_2()
        .child(
            row()
                .justify_between()
                .child(format!("正在{}", STEPS[index]))
                .child(label(format!("第 {} / {} 步", index + 1, STEPS.len()), p)),
        )
        .child(
            row()
                .gap_1()
                .children(STEPS.iter().enumerate().map(|(i, name)| {
                    let color = if i < index {
                        p.accent
                    } else if i == index {
                        p.accent.opacity(0.55)
                    } else {
                        p.line
                    };
                    column()
                        .flex_1()
                        .gap_2()
                        .child(div().h(px(6.)).rounded_full().bg(color))
                        .child(
                            label(*name, p)
                                .text_size(px(12.))
                                .when(i == index, |v| v.text_color(p.accent)),
                        )
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::{Component, Feedback, Stage, Status, download_percent, install_step};

    #[test]
    fn transfer_and_installation_have_separate_progress() {
        let transfer = Stage::Downloading {
            received: 3,
            total: 8,
            rate: None,
        };
        assert_eq!(download_percent(Stage::Connecting), None);
        assert_eq!(download_percent(transfer), Some(37.5));
        assert_eq!(install_step(transfer), None);
        assert_eq!(install_step(Stage::Importing), None);
        for (i, stage) in [
            Stage::VerifyArchive,
            Stage::Extract,
            Stage::VerifyBinary,
            Stage::Activate,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(install_step(stage), Some(i));
            assert_eq!(download_percent(stage), None);
            assert!(!stage.can_cancel());
        }
    }

    #[test]
    fn only_a_verified_install_displays_success() {
        let mut component = Component::default();
        component.finish(Stage::Checking, Some(Status::Ready), None);
        assert!(component.feedback.is_none());
        component.finish(
            Stage::VerifyArchive,
            Some(Status::Ready),
            Some(std::io::Error::other("bad archive")),
        );
        assert!(matches!(
            component.feedback,
            Some(Feedback::Failed(Stage::VerifyArchive, _))
        ));
        component.finish(
            Stage::Cancelling,
            Some(Status::Ready),
            Some(std::io::ErrorKind::Interrupted.into()),
        );
        assert!(matches!(component.feedback, Some(Feedback::Cancelled)));
        assert_eq!(component.status, Some(Status::Ready));
        component.finish(Stage::Activate, Some(Status::Mismatch), None);
        assert!(matches!(
            component.feedback,
            Some(Feedback::Failed(Stage::Activate, _))
        ));
        component.finish(Stage::Activate, Some(Status::Ready), None);
        assert!(matches!(
            component.feedback,
            Some(Feedback::Installed { .. })
        ));
    }
}
