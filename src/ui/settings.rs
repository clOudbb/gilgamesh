use super::*;
use crate::core::{NumberDefault, NumberField};
use gpui_kit::component::radio::{Radio, RadioGroup};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Section {
    Appearance,
    Downloads,
    Accounts,
    Components,
    Updates,
}

impl Section {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Downloads => "下载设置",
            Self::Accounts => "账号与授权",
            Self::Components => "识别组件",
            Self::Updates => "软件更新",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "palette",
            Self::Downloads => "download",
            Self::Accounts => "user-round",
            Self::Components => "package",
            Self::Updates => "refresh-cw",
        }
    }
}

fn effective_value(field: &NumberField, saved: Option<u32>) -> String {
    match saved.map(NumberDefault::Value).unwrap_or(field.default) {
        NumberDefault::Unlimited => "不限".into(),
        NumberDefault::Disabled => "关闭".into(),
        NumberDefault::Value(n) => format!("{n} {}", field.unit),
    }
}

pub(super) fn inputs(
    db: &Store,
    engines: &crate::core::Engines,
    win: &mut Window,
    cx: &mut Cx,
) -> Vec<Entity<InputState>> {
    let Some(d) = engines.default_engine() else {
        return vec![];
    };
    let current = db.data.numbers(d.id);
    d.numbers
        .iter()
        .map(|f| {
            let value = current.get(f.key).map(u32::to_string).unwrap_or_default();
            cx.new(|cx| {
                InputState::new(win, cx)
                    .placeholder("—")
                    .default_value(value)
            })
        })
        .collect()
}

pub(super) fn appearance(mode: Option<bool>) -> (&'static str, &'static str) {
    match mode {
        None => ("monitor", "跟随系统"),
        Some(true) => ("moon", "深色"),
        Some(false) => ("sun", "浅色"),
    }
}

impl Desktop {
    pub(super) fn change_theme(&mut self, mode: Option<bool>, win: &mut Window, cx: &mut Cx) {
        self.db.data.dark = mode;
        apply_theme(mode, win, cx);
        self.notice = None;
        self.save();
        cx.notify()
    }

    fn save_limits(&mut self, cx: &App) -> Result<(), String> {
        let d = self.engines.default_engine().ok_or("未找到下载引擎")?;
        let mut values = std::collections::BTreeMap::new();
        for (f, input) in d.numbers.iter().zip(&self.limits) {
            let value = input.read(cx).value();
            if value.trim().is_empty() {
                continue;
            }
            let n = value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (f.min..=f.max).contains(n))
                .ok_or_else(|| format!("{} 请输入 {} 至 {} 的整数", f.label, f.min, f.max))?;
            values.insert(f.key.into(), n);
        }
        self.engines.get(d.id)?.validate_limits(&values)?;
        let before = self.db.data.numbers(d.id);
        self.db.data.settings.insert(d.id.into(), values);
        if self.db.save().is_err() {
            self.db.data.settings.insert(d.id.into(), before);
            return Err("无法保存设置，请检查写入权限".into());
        }
        Ok(())
    }
    pub(super) fn settings_sidebar(&self, sidebar: Div, active: Section, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let back = match self.settings_back {
            Screen::Library => "返回资源库",
            Screen::Downloads => "返回下载管理",
            Screen::Submit => "返回新增下载",
            Screen::Settings(_) => "返回",
        };
        let sections = [
            Section::Appearance,
            Section::Downloads,
            Section::Accounts,
            Section::Components,
            Section::Updates,
        ];
        sidebar
            .child(
                row()
                    .h_12()
                    .gap_2()
                    .mb_4()
                    .child(tool("back-from-settings", "arrow-left", back).on_click(
                        cx.listener(|s, _, win, cx| s.navigate(s.settings_back, win, cx)),
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(17.))
                            .child("设置"),
                    ),
            )
            .children(sections.into_iter().map(|section| {
                let selected = section == active;
                let label = section.title();
                let indicator = if section == Section::Components {
                    self.component.indicator(p)
                } else {
                    None
                };
                let contents = row()
                    .w_full()
                    .gap_3()
                    .child(glyph(section.icon(), 17.))
                    .child(label)
                    .child(div().flex_1())
                    .when(selected && indicator.is_none(), |v| {
                        v.child(glyph("check", 15.))
                    })
                    .when_some(indicator, |v, ring| v.child(ring));
                Button::new(label)
                    .ghost()
                    .w_full()
                    .h_9()
                    .tooltip(label)
                    .when(selected, |b| {
                        b.bg(p.selected)
                            .text_color(p.selected_text)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .child(contents)
                    .on_click(cx.listener(move |s, _, win, cx| {
                        s.navigate(Screen::Settings(section), win, cx)
                    }))
            }))
    }

    pub(super) fn settings(&self, section: Section, cx: &mut Cx) -> AnyElement {
        match section {
            Section::Appearance => self.theme_settings(cx),
            Section::Downloads => self.download_settings(cx),
            Section::Accounts => self.accounts(cx),
            Section::Components => self.component_settings(cx),
            Section::Updates => self.update_settings(cx),
        }
    }

    fn theme_settings(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let modes = [None, Some(false), Some(true)];
        let picker = RadioGroup::horizontal("theme-mode")
            .children(modes.into_iter().map(|mode| {
                let (_, name) = appearance(mode);
                Radio::new(name).label(name)
            }))
            .selected_index(modes.iter().position(|&m| m == self.db.data.dark))
            .on_change(
                cx.listener(move |s, i: &usize, win, cx| s.change_theme(modes[*i], win, cx)),
            );
        column()
            .id("theme-settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pr_2()
            .child(
                row()
                    .justify_between()
                    .gap_3()
                    .py_4()
                    .border_b_1()
                    .border_color(p.line)
                    .child("主题模式")
                    .child(picker),
            )
            .child(label("选择跟随系统后，应用会随系统切换浅色或深色外观。", p).mt_3())
            .into_any_element()
    }

    fn download_settings(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let Some(d) = self.engines.default_engine() else {
            return div().child("下载引擎不可用").into_any_element();
        };
        let saved = self.db.data.numbers(d.id);
        let current = |value: Div| value.w(px(132.)).flex_shrink_0();
        let custom = |value: Div| value.w(px(164.)).flex_shrink_0();
        let header = row()
            .gap_4()
            .pb_3()
            .flex_shrink_0()
            .child(label("下载选项", p).flex_1())
            .child(current(label("当前生效", p)))
            .child(custom(label("自定义值", p)));
        let limits = d.numbers.iter().zip(&self.limits).map(|(f, state)| {
            let value = effective_value(f, saved.get(f.key).copied());
            let input = Input::new(state)
                .aria_label(format!("{}，当前{value}，自定义值（{}）", f.label, f.unit))
                .cleanable(true)
                .suffix(label(f.unit, p));
            row()
                .gap_4()
                .flex_shrink_0()
                .py_3()
                .border_t_1()
                .border_color(p.line)
                .child(div().flex_1().child(f.label))
                .child(current(div().font_weight(FontWeight::MEDIUM).child(value)))
                .child(custom(div().child(input)))
        });
        let reset = Button::new("reset-limits")
            .ghost()
            .label("恢复默认")
            .on_click(cx.listener(|s, _, win, cx| {
                for input in &s.limits {
                    input.update(cx, |i, cx| i.set_value("", win, cx));
                }
                s.notice = Some("已清空自定义值，保存后恢复默认设置".into());
                cx.notify()
            }));
        let save = primary(Button::new("save-limits").label("保存设置"), cx).on_click(cx.listener(
            |s, _, _, cx| {
                s.notice = Some(match s.save_limits(cx) {
                    Ok(()) => "已保存设置".into(),
                    Err(message) => message,
                });
                cx.notify()
            },
        ));
        column()
            .id("download-settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pr_2()
            .pb_6()
            .child(header)
            .children(limits)
            .child(
                column()
                    .flex_shrink_0()
                    .gap_1()
                    .pt_3()
                    .border_t_1()
                    .border_color(p.line)
                    .child(label(
                        "自定义值留空时使用默认设置。保存后应用于新下载和手动同步。",
                        p,
                    ))
                    .child(label("已加入队列的任务和重试仍使用提交时的设置。", p)),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .justify_end()
                    .gap_2()
                    .mt_5()
                    .child(reset)
                    .child(save),
            )
            .into_any_element()
    }
}

impl Desktop {
    pub(super) fn schedule_checks(&self, cx: &mut Cx) {
        if !self.updates.available() {
            return;
        }
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                if view
                    .update(cx, |app, cx| {
                        if app.updates.quit_requested() {
                            cx.quit();
                        } else {
                            if app.updates.installation_blocked() {
                                app.notice = Some("请等待下载任务结束后再安装更新".into());
                                cx.notify();
                            }
                            if crate::update::GATE.resume_pending() {
                                app.notice = None;
                                app.advance(cx);
                            }
                            app.check_updates(false, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn check_updates(&mut self, manual: bool, cx: &mut Cx) {
        if !self.updates.available() {
            if manual {
                cx.open_url(crate::update::RELEASES);
            }
            return;
        }
        if self
            .updates
            .check(&mut self.db.data.updates, crate::core::now(), manual)
        {
            if manual && self.active.is_some() {
                self.notice = Some("下载任务正在运行，请等任务结束后再安装更新".into());
            }
            self.save();
            cx.notify();
        } else if manual {
            self.notice = Some("更新程序正在运行，请稍后重试".into());
            cx.notify();
        }
    }

    fn update_settings(&self, cx: &mut Cx) -> AnyElement {
        use gpui_kit::component::switch::Switch;
        let p = Palette::get(cx);
        let prefs = &self.db.data.updates;
        let native = self.updates.available();
        let check = Button::new("check-updates")
            .label(if native {
                "检查更新"
            } else {
                "查看发布页"
            })
            .on_click(cx.listener(|s, _, _, cx| s.check_updates(true, cx)));
        let detail = if native {
            match prefs
                .last_check
                .map(|t| crate::core::now().saturating_sub(t) / 60)
            {
                None => "尚未检查更新".to_owned(),
                Some(0) => "刚刚检查过更新".to_owned(),
                Some(n @ 1..60) => format!("上次检查 · {n} 分钟前"),
                Some(n @ 60..1440) => format!("上次检查 · {} 小时前", n / 60),
                Some(n) => format!("上次检查 · {} 天前", n / 1440),
            }
        } else {
            "此版本需从 GitHub Releases 手动更新".into()
        };
        column()
            .gap_3()
            .pr_2()
            .child(
                row()
                    .gap_4()
                    .py_4()
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        column()
                            .gap_1()
                            .flex_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("Gilgamesh  {}", env!("CARGO_PKG_VERSION"))),
                            )
                            .when_some(self.engines.default_engine(), |v, engine| {
                                v.child(label(
                                    format!("{}  {}", engine.id, engine.bundled_version),
                                    p,
                                ))
                            })
                            .child(label(detail, p)),
                    )
                    .child(check),
            )
            .when(native, |v| {
                v.child(
                    row()
                        .gap_4()
                        .py_2()
                        .child(
                            column()
                                .gap_1()
                                .flex_1()
                                .child("自动检查更新")
                                .child(label("每天检查一次，安装前会征求你的确认。", p)),
                        )
                        .child(
                            Switch::new("auto-update-checks")
                                .checked(prefs.automatic)
                                .on_click(cx.listener(|s, checked: &bool, _, cx| {
                                    let old = s.db.data.updates.automatic;
                                    s.db.data.updates.automatic = *checked;
                                    if s.db.save().is_err() {
                                        s.db.data.updates.automatic = old;
                                        s.notice =
                                            Some("无法保存更新设置，请检查磁盘空间和权限".into());
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::{NumberDefault, NumberField, effective_value};

    #[test]
    fn effective_values_distinguish_default_limits_and_explicit_zero() {
        let mut field = NumberField {
            key: "attempts",
            label: "重试次数",
            unit: "次",
            min: 0,
            max: 99,
            default: NumberDefault::Value(4),
        };
        assert_eq!(effective_value(&field, None), "4 次");
        assert_eq!(effective_value(&field, Some(0)), "0 次");
        field.default = NumberDefault::Disabled;
        assert_eq!(effective_value(&field, None), "关闭");
        field.default = NumberDefault::Unlimited;
        assert_eq!(effective_value(&field, None), "不限");
        assert_eq!(effective_value(&field, Some(3)), "3 次");
    }
}
