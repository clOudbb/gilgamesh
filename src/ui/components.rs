use super::*;
use crate::magika::{self, Magika, Status};
use gpui_kit::component::Disableable;

#[derive(Default)]
pub(super) struct Component {
    pub status: Option<Status>,
    pub busy: Option<&'static str>,
    error: Option<String>,
}

pub(super) enum Action {
    Startup,
    Install(Option<PathBuf>),
    Remove,
}

impl Desktop {
    pub(super) fn manage(&mut self, action: Action, cx: &mut Cx) {
        if self.component.busy.is_some() {
            return;
        }
        self.component.busy = Some(match action {
            Action::Startup => "正在检查已安装的版本，必要时自动更新…",
            Action::Install(None) => "正在下载并验证安装包…",
            Action::Install(Some(_)) => "正在验证并导入安装包…",
            Action::Remove => "正在卸载…",
        });
        self.component.error = None;
        let app = Magika::new(&self.db.root);
        let job = cx.background_executor().spawn(async move {
            let result = match action {
                Action::Startup => app.reconcile(|| app.install(None)),
                Action::Install(path) => app.install(path.as_deref()),
                Action::Remove => app.uninstall(),
            };
            let state = app.status();
            (
                state.as_ref().ok().copied(),
                result.err().or_else(|| state.err()),
            )
        });
        cx.spawn(async move |view, cx| {
            let (status, error) = job.await;
            let _ = view.update(cx, |s, cx| {
                s.component = Component {
                    status,
                    busy: None,
                    error: error.map(|e| e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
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
        let active = self.component.busy.is_some();
        let (state, action) = match self.component.status {
            Some(Status::Ready) => ("已安装 · 可离线使用", "重新安装"),
            Some(Status::Mismatch) => ("版本或校验不匹配 · 已暂停识别", "更新"),
            Some(Status::Absent) => ("未安装", "下载安装"),
            None => ("暂不可用", "重试安装"),
        };
        let installed = matches!(
            self.component.status,
            Some(Status::Ready | Status::Mismatch)
        );
        let disabled = active || magika::URL.is_none();
        column()
            .gap_3()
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
                            .child(label(self.component.busy.unwrap_or(state), p)),
                    )
                    .when(installed, |v| {
                        v.child(
                            Button::new("remove-magika")
                                .label("卸载")
                                .disabled(active)
                                .on_click(cx.listener(|s, _, _, cx| s.manage(Action::Remove, cx))),
                        )
                    })
                    .child(
                        Button::new("import-magika")
                            .label("导入安装包")
                            .disabled(disabled)
                            .on_click(cx.listener(|s, _, _, cx| s.import_magika(cx))),
                    )
                    .child(
                        primary(
                            Button::new("get-magika").label(action).disabled(disabled),
                            cx,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.manage(Action::Install(None), cx))),
                    ),
            )
            .when_some(self.component.error.clone(), |v, error| {
                v.child(label(error, p).text_color(p.danger_icon))
            })
            .child(label(
                "在本机识别文件格式，文件不会上传。安装后随应用自动更新，卸载不影响资源库。",
                p,
            ))
            .when_some(magika::URL, |v, url| {
                v.child(
                    Button::new("magika-package")
                        .ghost()
                        .label(format!(
                            "获取官方安装包  ↗  {}",
                            url.rsplit('/').next().unwrap_or_default()
                        ))
                        .on_click(move |_, _, cx| cx.open_url(url)),
                )
            })
            .into_any_element()
    }
}
