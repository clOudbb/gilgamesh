use super::formats::FormatPicker;
use super::*;
use crate::core::{Control, FilterField};
use crate::{
    core::{self, Account, Options, Plan, Secrets, State},
    store::{Enqueue, FolderStamp, Vault},
};
use gpui_kit::component::{
    Sizable,
    date_picker::{DatePicker, DatePickerState},
    input::{Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
};
use std::time::Duration;

fn toggle(selected: &mut Vec<&'static str>, value: &'static str) {
    if let Some(index) = selected.iter().position(|&v| v == value) {
        selected.remove(index);
    } else {
        selected.push(value);
    }
}

fn tag_values(input: &str) -> impl Iterator<Item = &str> {
    input
        .split([' ', ',', '，'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn append_tag(input: &str, tag: &str) -> Option<String> {
    if tag_values(input).any(|item| item == tag) {
        return None;
    }
    let separator = if input.is_empty() || input.ends_with([' ', ',', '，']) {
        ""
    } else {
        " "
    };
    Some(format!("{input}{separator}{tag}"))
}

// Mixed batches validate each line independently and keep all account choices available.
fn required_site(engine: &dyn core::EnginePort, links: &str) -> Option<&'static str> {
    let mut urls = links
        .lines()
        .filter_map(|line| core::parse_url(line.trim()).ok());
    let first = urls.next()?;
    let site = engine.site(&first)?;
    (engine.account_required(&first)
        && urls.all(|url| engine.site(&url) == Some(site) && engine.account_required(&url)))
    .then_some(site)
}

enum FilterInput {
    Text(Entity<InputState>),
    Date(Entity<DatePickerState>),
    Choice(Vec<&'static str>),
    NumberRange(Entity<InputState>, Entity<InputState>),
    Formats(Entity<FormatPicker>),
}
impl FilterInput {
    fn value(&self, cx: &App) -> String {
        match self {
            Self::Text(e) => e.read(cx).value().trim().into(),
            Self::Date(e) => e
                .read(cx)
                .date_time()
                .start()
                .map(|v| v.date().to_string())
                .unwrap_or_default(),
            Self::Choice(v) => v.join(","),
            Self::NumberRange(min, max) => {
                let (a, b) = (min.read(cx).value(), max.read(cx).value());
                let (a, b) = (a.trim(), b.trim());
                if a.is_empty() && b.is_empty() {
                    String::new()
                } else {
                    format!("{a}..{b}")
                }
            }
            Self::Formats(picker) => picker.read(cx).value(cx),
        }
    }
}

pub(super) struct Form {
    urls: Entity<TextareaState>,
    name: Entity<InputState>,
    author: bool,
    author_url: Entity<InputState>,
    filters: Vec<FilterInput>,
    tag_target: Option<usize>,
    open_groups: Vec<&'static str>,
    validation_timer: Option<Task<()>>,
    validation_attempt: usize,
    scroll: ScrollHandle,
    pub(super) folder: Option<PathBuf>,
    fresh: bool,
    account: Option<String>,
    site: usize,
    account_name: Entity<InputState>,
    credential: Entity<InputState>,

    expanded: Option<u64>,
    confirm: Option<String>,
}

fn input(hint: &'static str, win: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| InputState::new(win, cx).placeholder(hint))
}
fn masked(win: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(win, cx)
            .masked(true)
            .placeholder("仅存入系统凭据存储")
    })
}

impl Form {
    pub(super) fn new(engines: &core::Engines, win: &mut Window, cx: &mut Cx) -> Self {
        let urls = cx.new(|cx| {
            TextareaState::new(win, cx)
                .rows(3)
                .placeholder("粘贴单张图片或作品的链接，可每行一条")
        });
        cx.subscribe(&urls, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let author_url = input("粘贴作者主页链接", win, cx);
        cx.subscribe(&author_url, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let filters = engines
            .default_engine()
            .into_iter()
            .flat_map(|d| d.filters)
            .map(|f| match f.control {
                Control::Date => FilterInput::Date(
                    cx.new(|cx| DatePickerState::new(win, cx).date_format("%Y-%m-%d")),
                ),
                Control::Text => FilterInput::Text(input(f.hint, win, cx)),
                Control::Tags => {
                    let field = input(f.hint, win, cx);
                    cx.subscribe(&field, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Focus | InputEvent::Change) {
                            cx.notify();
                        }
                    })
                    .detach();
                    FilterInput::Text(field)
                }
                Control::NumberRange => {
                    FilterInput::NumberRange(input("最低", win, cx), input("最高", win, cx))
                }
                Control::Formats(groups) => {
                    FilterInput::Formats(cx.new(|cx| FormatPicker::new(groups, f.hint, win, cx)))
                }
                _ => FilterInput::Choice(vec![]),
            })
            .collect();
        Self {
            urls,
            name: input("留空时根据来源自动命名", win, cx),
            author: false,
            author_url,
            filters,
            tag_target: None,
            open_groups: Vec::new(),
            validation_timer: None,
            validation_attempt: 0,
            scroll: ScrollHandle::new(),
            folder: None,
            fresh: false,
            account: None,
            site: 0,
            account_name: input("例如  工作账号", win, cx),
            credential: masked(win, cx),

            expanded: None,
            confirm: None,
        }
    }

    fn links(&self, cx: &App) -> SharedString {
        if self.author {
            self.author_url.read(cx).value()
        } else {
            self.urls.read(cx).value()
        }
    }

    fn available_filters(
        &self,
        fields: &'static [FilterField],
        site: Option<&'static str>,
    ) -> impl Iterator<Item = (usize, &'static FilterField)> + '_ {
        fields.iter().enumerate().filter(move |(_, f)| {
            f.available(site, |parent, any| {
                fields.iter().zip(&self.filters).any(|(field, input)| {
                    field.key == parent && matches!(input, FilterInput::Choice(v) if v.iter().any(|k| any.contains(k)))
                })
            })
        })
    }
}
fn status(state: State) -> &'static str {
    match state {
        State::Queued => "排队中",
        State::Running => "运行中",
        State::Stopping => "正在停止",
        State::Stopped => "已停止",
        State::Interrupted => "中断待重试",
        State::Ended => "已结束",
        State::Failed => "异常",
    }
}
impl Desktop {
    pub(super) fn navigate(&mut self, screen: Screen, win: &mut Window, cx: &mut Cx) {
        self.notice = None;
        self.form.validation_timer = None;
        self.form.confirm = None;
        let origin = if matches!(self.screen, Screen::Settings(_)) {
            self.settings_back
        } else {
            self.screen
        };
        match screen {
            Screen::Settings(_) => self.settings_back = origin,
            Screen::Submit if origin != Screen::Submit => self.back_to = origin,
            _ => {}
        }
        self.screen = screen;
        self.preview = None;
        if screen != Screen::Settings(Section::Accounts) {
            self.form.credential = masked(win, cx);
        }
        if screen == Screen::Submit {
            self.focus_url(win, cx)
        } else {
            win.focus(&self.focus, cx)
        }
        cx.notify()
    }
    fn focus_url(&self, win: &mut Window, cx: &mut Cx) {
        if self.form.author {
            win.focus(&self.form.author_url.focus_handle(cx), cx)
        } else {
            win.focus(&self.form.urls.focus_handle(cx), cx)
        }
    }
    fn author_site(&self, id: &str, cx: &App) -> Option<&'static str> {
        let url = core::parse_url(self.form.author_url.read(cx).value().trim()).ok()?;
        self.engines.get(id).ok()?.site(&url)
    }
    fn required_account(&self, cx: &App) -> (Option<&'static str>, Option<&Account>) {
        let site = self
            .engines
            .default_engine()
            .and_then(|d| self.engines.get(d.id).ok())
            .and_then(|engine| required_site(engine.as_ref(), &self.form.links(cx)));
        let choice = self.db.data.accounts.iter().find(|a| {
            Some(&a.key) == self.form.account.as_ref() && site.is_none_or(|key| a.site == key)
        });
        (site, choice)
    }
    pub(super) fn edit_download_name(
        &mut self,
        path: &std::path::Path,
        win: &mut Window,
        cx: &mut Cx,
    ) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.form
            .name
            .update(cx, |field, cx| field.set_value(name, win, cx));
        self.form.scroll.set_offset(Point::default());
        win.focus(&self.form.name.focus_handle(cx), cx);
        cx.notify();
    }
    pub(super) fn join_queue(
        &mut self,
        replace: Option<&FolderStamp>,
        win: &mut Window,
        cx: &mut Cx,
    ) {
        if let Err(e) = self.submit(replace, win, cx) {
            let missing_url = self.form.links(cx).trim().is_empty();
            let missing_account = matches!(self.required_account(cx), (Some(_), None));
            if missing_url
                || missing_account
                || (self.form.folder.is_none() && self.db.data.parent().is_none())
            {
                self.form.scroll.set_offset(Point::default());
                if missing_url {
                    self.focus_url(win, cx);
                }
            }
            self.show_validation_error(e, cx);
        }
    }
    fn submit(
        &mut self,
        replace: Option<&FolderStamp>,
        win: &mut Window,
        cx: &mut Cx,
    ) -> core::Check<()> {
        let d = self.engines.default_engine().ok_or("未找到下载引擎")?;
        let site = self.author_site(d.id, cx);
        let mut tags = Vec::new();
        let options = Options {
            fresh: self.form.fresh,
            numbers: self.db.data.numbers(d.id),
            author: self.form.author.then(|| {
                self.form
                    .available_filters(d.filters, site)
                    .map(|(i, f)| {
                        let mut value = self.form.filters[i].value(cx);
                        if f.control == Control::Tags {
                            // Keep saved plans comma-separated so older multi-word tags still replay unchanged.
                            let parts: Vec<_> = tag_values(&value).collect();
                            tags.extend(parts.iter().map(|s| (*s).to_owned()));
                            value = parts.join(",");
                        }
                        (f.key.to_owned(), value)
                    })
                    .filter(|(_, v)| !v.is_empty())
                    .collect()
            }),
        };
        let account = self
            .form
            .account
            .as_ref()
            .map(|id| {
                self.db
                    .data
                    .accounts
                    .iter()
                    .find(|a| &a.key == id)
                    .cloned()
                    .ok_or("请重新选择账号")
            })
            .transpose()?;
        let plan = Plan {
            folder: self
                .form
                .folder
                .as_deref()
                .or_else(|| self.db.data.parent())
                .ok_or("请先选择保存位置")?
                .to_owned(),
            name: self.form.name.read(cx).value().trim().into(),
            engine: d.id.into(),
            revision: d.revision,
            options,
            account,
        };
        let links = self.form.links(cx);
        let engine = self.engines.get(d.id)?;
        let (urls, notice) = core::parse_links(&links, |url| {
            engine.prepare_source(url, self.form.author)?;
            self.engines.check(&plan, url)
        })?;
        let warning = match self.db.enqueue(plan, urls, &Vault, replace, tags)? {
            Enqueue::Queued(warning) => warning,
            Enqueue::Conflict(target) => {
                self.dialog = Some(Dialog::Conflict {
                    target,
                    checked: false,
                });
                self.notice = None;
                win.focus(&self.focus, cx);
                cx.notify();
                return Ok(());
            }
        };
        self.reset_library(win, cx);
        self.form = Form::new(&self.engines, win, cx);
        self.navigate(Screen::Downloads, win, cx);
        self.notice = warning.map(String::from).or(notice);
        self.advance(cx);
        Ok(())
    }
    pub(super) fn advance(&mut self, cx: &mut Cx) {
        if self.active.is_some() {
            self.save();
            return;
        }
        if !crate::update::GATE.begin_download() {
            self.notice = Some("正在准备更新，取消后或重新启动时将继续队列".into());
            self.save();
            cx.notify();
            return;
        }
        self.start_next(cx);
        if self.active.is_none() {
            crate::update::GATE.end_download();
        }
    }
    fn start_next(&mut self, cx: &mut Cx) {
        if let Some(job) = self.db.data.queue.begin() {
            if let Err(e) = self.db.save() {
                self.db
                    .data
                    .queue
                    .finish(job.id, core::Report::error("无法保存任务状态"));
                self.notice = Some(format!("队列已暂停，无法保存 · {e}"));
                cx.notify();
                return;
            }
            let id = job.id;
            match core::Active::launch(job, self.engines.clone(), Vault) {
                Ok(handle) => self.active = Some(handle),
                Err(_) => {
                    self.db
                        .data
                        .queue
                        .finish(id, core::Report::error("无法启动下载线程"));
                    self.save();
                    cx.notify();
                    return;
                }
            }
            cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(180))
                        .await;
                    if view
                        .update(cx, |app, cx| {
                            if app
                                .active
                                .as_ref()
                                .is_some_and(|a| a.id == id && !a.finished())
                            {
                                return false;
                            }
                            if app.active.as_ref().is_some_and(|a| a.id == id) {
                                app.settle();
                                app.advance(cx);
                                if app.active.is_none() {
                                    app.refresh(cx)
                                }
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(true)
                    {
                        break;
                    }
                }
            })
            .detach();
        } else {
            self.save()
        }
        cx.notify()
    }
    fn settle(&mut self) {
        if let Some(mut active) = self.active.take() {
            self.db.data.queue.finish(active.id, active.join());
            self.save();
            crate::update::GATE.end_download();
        }
    }
    pub(super) fn shutdown(&mut self) {
        if let Some(active) = &self.active {
            active.stop();
        }
        self.settle()
    }
    fn halt(&mut self, id: u64, cx: &mut Cx) {
        if self.db.data.queue.stop(id)
            && let Some(active) = &self.active
            && active.id == id
        {
            active.stop()
        }
        self.save();
        cx.notify()
    }
    fn remove(&mut self, id: u64, cx: &mut Cx) {
        if let Err(e) = self.db.remove(id, &Vault) {
            self.notice = Some(e.into());
        }
        self.form.confirm = None;
        cx.notify()
    }

    fn show_validation_error(&mut self, message: &'static str, cx: &mut Cx) {
        self.form.validation_attempt += 1;
        self.notice = Some(message.into());
        // Replacing the task restarts the timer even for the same error.
        self.form.validation_timer = Some(cx.spawn(async move |view, cx| {
            let seconds = if message.chars().count() <= 16 { 2 } else { 4 };
            cx.background_executor()
                .timer(Duration::from_secs(seconds))
                .await;
            let _ = view.update(cx, |s, cx| {
                if s.notice.as_deref() == Some(message) {
                    s.notice = None;
                    cx.notify();
                }
            });
        }));
        cx.notify()
    }

    pub(super) fn submit_actions(&self, cx: &mut Cx) -> Div {
        row()
            .gap_2()
            .child(
                Button::new("back")
                    .ghost()
                    .icon(icon("arrow-left"))
                    .label("返回")
                    .on_click(cx.listener(|s, _, win, cx| s.navigate(s.back_to, win, cx))),
            )
            .child(
                primary(
                    Button::new("enqueue")
                        .icon(icon("download"))
                        .label("加入队列"),
                    cx,
                )
                .on_click(cx.listener(|s, _, win, cx| s.join_queue(None, win, cx))),
            )
    }
    pub(super) fn criteria(&self, plan: &Plan) -> Vec<String> {
        let Some(fields) = &plan.options.author else {
            return Vec::new();
        };
        let Ok(engine) = self.engines.get(&plan.engine) else {
            return Vec::new();
        };
        engine
            .describe()
            .filters
            .iter()
            .filter_map(|f| {
                let value = fields.get(f.key)?;
                let display = match f.control {
                    Control::NumberRange => match value.split_once("..") {
                        Some(("", hi)) => format!("≤ {hi}"),
                        Some((lo, "")) => format!("≥ {lo}"),
                        Some((lo, hi)) => format!("{lo} – {hi}"),
                        None => value.clone(),
                    },
                    Control::Formats(_) => value.replace([',', '，'], "、").to_ascii_uppercase(),
                    Control::Tags => value.replace([',', '，'], "、"),
                    Control::Choices(items) | Control::Multiple(items) => value
                        .split(',')
                        .map(|k| items.iter().find(|i| i.0 == k).map_or(k, |i| i.1))
                        .collect::<Vec<_>>()
                        .join("、"),
                    _ => value.clone(),
                };
                Some(format!("{}  {display}", f.label))
            })
            .collect()
    }
    fn recent_tags(&self, field: &Entity<InputState>, target: &'static str, cx: &mut Cx) -> Div {
        let p = Palette::get(cx);
        let text = field.read(cx).value();
        let tags = self
            .db
            .data
            .recent_tags
            .iter()
            .enumerate()
            .map(|(index, tag)| {
                let selected = tag_values(&text).any(|v| v == tag);
                let field = field.clone();
                let tag = tag.clone();
                Button::new(("recent-tag", index))
                    .label(tag.clone())
                    .tooltip(format!("填入{target} · {tag}"))
                    .accessibility_label(format!("{target} · {tag}"))
                    .small()
                    .compact()
                    .max_w(px(188.))
                    .when(selected, |b| b.icon(icon("check")).primary())
                    .on_click(cx.listener(move |_, _, win, cx| {
                        let text = field.read(cx).value();
                        if let Some(value) = append_tag(&text, &tag) {
                            field.update(cx, |input, cx| input.replace_all(value, win, cx));
                        }
                        win.focus(&field.focus_handle(cx), cx);
                        cx.notify();
                    }))
            });
        row()
            .gap_2()
            .flex_shrink_0()
            .items_start()
            .child(label("最近使用", p).w(px(92.)).pt_1().flex_shrink_0())
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .flex_wrap()
                    .child(label(format!("填入{target}"), p).mr_1())
                    .children(tags),
            )
    }

    fn filter_control(&self, index: usize, f: &'static FilterField, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        match &self.form.filters[index] {
            FilterInput::Text(e) => Input::new(e).aria_label(f.label).into_any_element(),
            FilterInput::NumberRange(min, max) => {
                let bound = |state: &Entity<InputState>, name: &str| {
                    div().flex_1().min_w_0().child(
                        Input::new(state)
                            .aria_label(format!("{}{}，{}", f.label, name, f.hint))
                            .cleanable(true),
                    )
                };
                row()
                    .gap_2()
                    .child(bound(min, "下限"))
                    .child(label("至", p))
                    .child(bound(max, "上限"))
                    .when(!f.hint.is_empty(), |v| v.child(label(f.hint, p)))
                    .into_any_element()
            }
            FilterInput::Formats(picker) => picker.clone().into_any_element(),
            FilterInput::Date(e) => DatePicker::new(e)
                .placeholder(f.hint)
                .cleanable(true)
                .into_any_element(),
            FilterInput::Choice(values) => {
                let (many, choices) = match f.control {
                    Control::Choices(v) => (false, v),
                    Control::Multiple(v) => (true, v),
                    _ => return div().into_any_element(),
                };
                let mut buttons = row().flex_wrap().gap_1();
                if !many {
                    buttons = buttons.child(
                        Button::new(("auto", index))
                            .label("默认")
                            .when(values.is_empty(), |v| v.primary())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.form.filters[index] = FilterInput::Choice(vec![]);
                                cx.notify()
                            })),
                    )
                }
                for (i, &(value, name)) in choices.iter().enumerate() {
                    let selected = values.contains(&value);
                    buttons = buttons.child(
                        Button::new((f.key, i))
                            .label(name)
                            .when(selected, |v| v.primary())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let FilterInput::Choice(current) = &mut s.form.filters[index] {
                                    if !many {
                                        current.clear();
                                    }
                                    if many || !selected {
                                        toggle(current, value);
                                    }
                                }
                                cx.notify()
                            })),
                    );
                }
                buttons
                    .when(many && values.is_empty(), |b| {
                        b.child(label(f.hint, p).ml_2())
                    })
                    .into_any_element()
            }
        }
    }
    pub(super) fn composer(&mut self, window: &Window, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let Some(d) = self.engines.default_engine() else {
            return div().child("引擎不可用").into_any_element();
        };
        let site = self.author_site(d.id, cx);
        let author = self.form.author;
        let source = d.sites.iter().find(|s| author && Some(s.key) == site);
        let (required_site, selected_account) = self.required_account(cx);
        let path = self
            .form
            .folder
            .as_deref()
            .or_else(|| self.db.data.parent())
            .map_or("请选择保存位置".into(), |v| {
                v.to_string_lossy().into_owned()
            });
        let list = &self.db.data.accounts;
        let account_label = |a: &Account| format!("{} · {}", a.site, a.name);
        let empty = if required_site.is_some() {
            "请选择站点账号"
        } else {
            "不使用账号"
        };
        let selected = selected_account.map_or_else(|| empty.to_owned(), account_label);
        let accounts = required_site
            .is_none()
            .then(|| (None, "不使用账号".to_owned()))
            .into_iter()
            .chain(
                list.iter()
                    .filter(|a| required_site.is_none_or(|key| a.site == key))
                    .map(|a| (Some(a.key.clone()), account_label(a))),
            )
            .collect::<Vec<_>>();
        let view = cx.weak_entity();
        let required = |name: &'static str, missing: bool| {
            let title = row()
                .gap_1()
                .font_weight(FontWeight::MEDIUM)
                .child(name)
                .child(
                    div()
                        .text_color(p.danger_icon)
                        .font_weight(FontWeight::BOLD)
                        .child("*"),
                );
            if self.form.validation_attempt == 0 || !missing {
                return title.into_any_element();
            }
            title
                .relative()
                .text_color(p.danger_icon)
                .child(glyph("circle-alert", 14.))
                .with_animation(
                    (name, self.form.validation_attempt),
                    Animation::new(Duration::from_millis(360)),
                    |v, t| v.left(px((t * std::f32::consts::TAU * 3.).sin() * (1. - t) * 6.)),
                )
                .into_any_element()
        };
        let field = |name: &'static str| {
            div()
                .w(px(92.))
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .child(name)
        };
        let mode =
            |value: bool, id: &'static str, name: &'static str, symbol: &str, cx: &mut Cx| {
                Button::new(id)
                    .label(name)
                    .icon(icon(symbol))
                    .when(author == value, |b| b.primary())
                    .when(author != value, |b| b.ghost())
                    .on_click(cx.listener(move |s, _, win, cx| {
                        s.form.author = value;
                        s.form.validation_attempt = 0;
                        s.notice = None;
                        s.focus_url(win, cx);
                        cx.notify()
                    }))
            };
        let mut body = column()
            .id("compose")
            .track_scroll(&self.form.scroll)
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .gap_4()
            .pr_2()
            .pb_6()
            .child(
                row()
                    .flex_shrink_0()
                    .justify_between()
                    .child(
                        row()
                            .gap_1()
                            .rounded_lg()
                            .bg(p.tile)
                            .p_1()
                            .child(mode(false, "single", "单图 / 作品", "image", cx))
                            .child(mode(true, "author", "作者主页", "user-round", cx)),
                    )
                    .child(label(
                        format!("{}   ·   * 必填", source.map_or(d.id, |s| s.name)),
                        p,
                    )),
            )
            .child(
                column()
                    .gap_2()
                    .flex_shrink_0()
                    .child(required(
                        if author {
                            "作者链接"
                        } else {
                            "图片或作品链接"
                        },
                        self.form.links(cx).trim().is_empty(),
                    ))
                    .when(author, |v| {
                        v.child(Input::new(&self.form.author_url).aria_label("作者链接，必填"))
                    })
                    .when(!author, |v| {
                        v.child(Textarea::new(&self.form.urls).aria_label("图片或作品链接，必填"))
                    }),
            )
            .child(
                row()
                    .gap_2()
                    .flex_shrink_0()
                    .child(field("远端库名称"))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.form.name).aria_label("远端库名称")),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .flex_shrink_0()
                    .child(div().w(px(92.)).flex_shrink_0().child(required(
                        "保存到",
                        self.form.folder.is_none() && self.db.data.parent().is_none(),
                    )))
                    .child(div().flex_1().truncate().child(path))
                    .child(
                        Button::new("choose-parent")
                            .label("选择目录")
                            .tooltip("保存位置必填")
                            .icon(icon("folder-open"))
                            .on_click(cx.listener(|s, _, win, cx| s.choose(true, win, cx))),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .flex_shrink_0()
                    .child(if required_site.is_some() {
                        div()
                            .w(px(92.))
                            .flex_shrink_0()
                            .child(required("站点账号", selected_account.is_none()))
                    } else {
                        field("站点账号")
                    })
                    .when(accounts.is_empty(), |v| {
                        v.child(label("请先添加对应站点的账号", p))
                    })
                    .when(!accounts.is_empty(), |v| {
                        v.child(
                            Button::new("account")
                                .label(selected)
                                .icon(icon("chevron-down"))
                                .dropdown_menu(move |mut menu, _, _| {
                                    for (id, title) in accounts.clone() {
                                        let view = view.clone();
                                        menu = menu.item(PopupMenuItem::new(title).on_click(
                                            move |_, _, cx| {
                                                let _ = view.update(cx, |s, cx| {
                                                    s.form.account = id.clone();
                                                    cx.notify()
                                                });
                                            },
                                        ))
                                    }
                                    menu
                                }),
                        )
                    })
                    .child(
                        Button::new("manage-accounts")
                            .ghost()
                            .label("管理账号")
                            .on_click(cx.listener(|s, _, win, cx| {
                                s.navigate(Screen::Settings(Section::Accounts), win, cx)
                            })),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .flex_shrink_0()
                    .child(field("已有文件"))
                    .child(
                        Button::new("fresh")
                            .icon(icon(if self.form.fresh {
                                "copy"
                            } else {
                                "check-check"
                            }))
                            .label(if self.form.fresh {
                                "重新下载副本"
                            } else {
                                "跳过已下载"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.form.fresh = !s.form.fresh;
                                cx.notify()
                            })),
                    )
                    .child(label(
                        if self.form.fresh {
                            "仅本次另存副本"
                        } else {
                            "共享下载记录，删除文件后仍会跳过"
                        },
                        p,
                    )),
            )
            .child(
                label(
                    "远端库名称也是新建的文件夹名称。遇到重名时，可改名或确认覆盖。",
                    p,
                )
                .flex_shrink_0(),
            );
        if author {
            body = body.child(
                column()
                    .gap_1()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(p.line)
                    .pt_4()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("作品筛选"))
                    .child(label("日期包含起止当天（UTC）。数值上下限可单独填写，缺少所选数值的作品会被跳过。", p))
                    .child(label(source.map_or("填写作者主页后会显示可用的站点选项。其他站点可使用通用条件。", |s| s.filter_hint), p)),
            );
            let mut dates = row().gap_2().flex_shrink_0().child(field("发布日期"));
            for (i, f) in d
                .filters
                .iter()
                .enumerate()
                .filter(|(_, f)| f.control == Control::Date)
            {
                dates = dates.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.filter_control(i, f, cx)),
                )
            }
            body = body.child(dates);
            let available = self
                .form
                .available_filters(d.filters, site)
                .filter(|(_, f)| f.control != Control::Date)
                .collect::<Vec<_>>();
            for group in available.chunk_by(|(_, a), (_, b)| a.group == b.group) {
                let name = group[0].1.group;
                if !name.is_empty() {
                    let open = self.form.open_groups.contains(&name);
                    let count = group
                        .iter()
                        .filter(|(i, _)| !self.form.filters[*i].value(cx).is_empty())
                        .count();
                    body = body.child(
                        row()
                            .flex_shrink_0()
                            .gap_2()
                            .border_t_1()
                            .border_color(p.line)
                            .pt_2()
                            .child(
                                Button::new(name)
                                    .ghost()
                                    .label(name)
                                    .icon(icon(if open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    }))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        toggle(&mut s.form.open_groups, name);
                                        cx.notify()
                                    })),
                            )
                            .when(!open && count > 0, |v| {
                                v.child(label(format!("已设置 {count} 项"), p))
                            }),
                    );
                    if !open {
                        continue;
                    }
                }
                let last_tags = group
                    .iter()
                    .rfind(|(_, f)| f.control == Control::Tags)
                    .map(|(i, _)| *i);
                let mut target = None;
                for &(i, f) in group {
                    if f.control == Control::Tags
                        && let FilterInput::Text(input) = &self.form.filters[i]
                    {
                        // Keep the last input as the destination while a suggestion has focus.
                        if input.focus_handle(cx).is_focused(window) {
                            self.form.tag_target = Some(i);
                        }
                        if target.is_none() || self.form.tag_target == Some(i) {
                            target = Some((input, f.label));
                        }
                    }
                    body = body.child(
                        row().gap_2().flex_shrink_0().child(field(f.label)).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.filter_control(i, f, cx)),
                        ),
                    );
                    if last_tags == Some(i)
                        && !self.db.data.recent_tags.is_empty()
                        && let Some((input, label)) = target
                    {
                        body = body.child(self.recent_tags(input, label, cx));
                    }
                }
            }
        }
        body.into_any_element()
    }
    pub(super) fn downloads(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::get(cx);
        let queue = &self.db.data.queue.tasks;
        if queue.is_empty() {
            return column()
                .flex_1()
                .gap_3()
                .items_center()
                .justify_center()
                .pb_12()
                .child(glyph("download", 36.).text_color(p.accent))
                .child(title("还没有下载任务"))
                .child(label("添加作品或作者链接，下载的文件会显示在资源库中。", p))
                .child(self.add_button(cx))
                .into_any_element();
        }
        let remaining = queue.iter().filter(|t| t.state == State::Queued).count();
        column()
            .flex_1()
            .min_h_0()
            .child(
                row()
                    .gap_2()
                    .pb_4()
                    .child(label(
                        format!("{} 个任务   ·   {} 个排队中", queue.len(), remaining),
                        p,
                    ))
                    .when(remaining > 0 && self.active.is_none(), |v| {
                        v.child(
                            Button::new("resume")
                                .label("继续队列")
                                .on_click(cx.listener(|s, _, _, cx| s.advance(cx))),
                        )
                    }),
            )
            .child(
                column()
                    .id("tasks")
                    .overflow_y_scroll()
                    .flex_1()
                    .pb_5()
                    .children(queue.iter().rev().map(|t| {
                        let id = t.id;
                        let key = id as usize;
                        let details = self.form.expanded == Some(id);
                        let confirm = self.form.confirm.as_deref() == Some(&format!("task-{id}"));
                        let color = match t.state {
                            State::Failed => p.danger,
                            State::Interrupted => p.warning,
                            State::Running | State::Stopping => p.info,
                            _ => p.muted,
                        };
                        let folder = t.plan.folder.clone();
                        let latest = t.runs.last().map(|r| &r.report);
                        let subtitle = if let Some(r) = latest
                            && !t.state.live()
                            && t.state != State::Queued
                        {
                            if t.state == State::Failed {
                                r.warnings.first().unwrap_or(&r.message).to_string()
                            } else {
                                format!(
                                    "新增 {}   ·   跳过 {}   ·   第 {} 次运行",
                                    r.added,
                                    r.skipped,
                                    t.runs.len()
                                )
                            }
                        } else {
                            format!("{}   ·   批次 {}", t.plan.engine, t.batch)
                        };
                        column()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(p.line)
                            .py_3()
                            .gap_2()
                            .child(
                                row()
                                    .gap_3()
                                    .child(
                                        row()
                                            .h_10()
                                            .w_10()
                                            .flex_shrink_0()
                                            .bg(if t.state.live() { p.tint } else { p.tile })
                                            .rounded_lg()
                                            .justify_center()
                                            .text_color(color)
                                            .child(glyph(
                                                if t.state == State::Failed {
                                                    "circle-alert"
                                                } else if t.state.live() {
                                                    "download"
                                                } else {
                                                    "link-2"
                                                },
                                                18.,
                                            )),
                                    )
                                    .child(
                                        column()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .truncate()
                                                    .child(if t.plan.name.is_empty() {
                                                        t.url.clone()
                                                    } else {
                                                        t.plan.name.clone()
                                                    }),
                                            )
                                            .child(label(subtitle, p).truncate()),
                                    )
                                    .child(
                                        div()
                                            .text_color(color)
                                            .text_size(px(13.))
                                            .child(status(t.state)),
                                    )
                                    .when(matches!(t.state, State::Running | State::Queued), |v| {
                                        v.child(Button::new(("stop", key)).label("停止").on_click(
                                            cx.listener(move |s, _, _, cx| s.halt(id, cx)),
                                        ))
                                    })
                                    .when(!t.state.live() && t.state != State::Queued, |v| {
                                        v.child(
                                            Button::new(("again", key))
                                                .ghost()
                                                .icon(icon("rotate-ccw"))
                                                .tooltip("按原设置重新执行")
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    s.db.data.queue.retry(id);
                                                    s.advance(cx)
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new(("details", key))
                                            .ghost()
                                            .icon(icon(if details {
                                                "chevron-up"
                                            } else {
                                                "chevron-down"
                                            }))
                                            .tooltip("设置与运行记录")
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.form.expanded = (!details).then_some(id);
                                                s.form.confirm = None;
                                                cx.notify()
                                            })),
                                    ),
                            )
                            .when(details, |v| {
                                v.child(
                                    column()
                                        .gap_2()
                                        .pl(px(52.))
                                        .pb_2()
                                        .child(label(t.url.clone(), p).truncate())
                                        .child(label(
                                            format!(
                                                "批次 {}  ·  {}  ·  {}  ·  {}",
                                                t.batch,
                                                t.plan.engine,
                                                t.plan
                                                    .account
                                                    .as_ref()
                                                    .map_or("未登录", |a| a.name.as_str()),
                                                if t.plan.options.fresh {
                                                    "新建副本"
                                                } else {
                                                    "跳过已下载"
                                                }
                                            ),
                                            p,
                                        ))
                                        .child(
                                            label(folder.to_string_lossy().into_owned(), p)
                                                .truncate(),
                                        )
                                        .children(
                                            self.engines
                                                .get(&t.plan.engine)
                                                .ok()
                                                .into_iter()
                                                .flat_map(|e| e.describe().numbers)
                                                .filter_map(|f| {
                                                    t.plan.options.numbers.get(f.key).map(|n| {
                                                        label(
                                                            format!("{}  {n} {}", f.label, f.unit),
                                                            p,
                                                        )
                                                    })
                                                }),
                                        )
                                        .when(t.plan.options.author.is_some(), |v| {
                                            v.child(label("作者主页", p)).children(
                                                self.criteria(&t.plan)
                                                    .into_iter()
                                                    .map(|s| label(s, p).truncate()),
                                            )
                                        })
                                        .children(t.runs.iter().enumerate().rev().map(|(i, r)| {
                                            let result = &r.report;
                                            let version = result.version.as_deref().unwrap_or("—");
                                            let code =
                                                result.exit.map_or("—".into(), |v| v.to_string());
                                            let duration = r.finished.map_or("".into(), |end| {
                                                format!("  ·  {} 秒", end.saturating_sub(r.started))
                                            });
                                            column()
                                            .gap_1()
                                            .pt_2()
                                            .border_t_1()
                                            .border_color(p.line)
                                            .child(format!(
                                                "第 {} 次  ·  {}  ·  新增 {}  ·  跳过 {}{}",
                                                i + 1,
                                                status(result.state),
                                                result.added,
                                                result.skipped,
                                                duration
                                            ))
                                            .child(label(
                                                format!(
                                                    "版本 {version}   ·   退出码 {code}   ·   {}",
                                                    result.message
                                                ),
                                                p,
                                            ))
                                            .when_some(
                                                result
                                                    .destination
                                                    .as_ref()
                                                    .filter(|d| *d != &folder),
                                                |v, dir| {
                                                    v.child(
                                                        label(
                                                            dir.to_string_lossy().into_owned(),
                                                            p,
                                                        )
                                                        .truncate(),
                                                    )
                                                },
                                            )
                                            .children(
                                                result.warnings.iter().map(|m| {
                                                    label(m.clone(), p).text_color(p.danger)
                                                }),
                                            )
                                        }))
                                        .child(
                                            row()
                                                .pt_1()
                                                .gap_2()
                                                .child(
                                                    Button::new(("folder", key))
                                                        .label("打开目录")
                                                        .on_click(move |_, _, cx| {
                                                            cx.open_with_system(&folder)
                                                        }),
                                                )
                                                .child(div().flex_1())
                                                .when(confirm, |v| {
                                                    v.child(label("文件与归档保留", p)).child(
                                                        Button::new(("cancel-remove", key))
                                                            .ghost()
                                                            .label("取消")
                                                            .on_click(cx.listener(
                                                                |s, _, _, cx| {
                                                                    s.form.confirm = None;
                                                                    cx.notify()
                                                                },
                                                            )),
                                                    )
                                                })
                                                .when(!t.state.live(), |v| {
                                                    v.child(
                                                        Button::new(("remove", key))
                                                            .ghost()
                                                            .label(if confirm {
                                                                "确认移除"
                                                            } else {
                                                                "移除任务"
                                                            })
                                                            .on_click(cx.listener(
                                                                move |s, _, _, cx| {
                                                                    if confirm {
                                                                        s.remove(id, cx)
                                                                    } else {
                                                                        s.form.confirm = Some(
                                                                            format!("task-{id}"),
                                                                        );
                                                                        cx.notify()
                                                                    }
                                                                },
                                                            )),
                                                    )
                                                }),
                                        ),
                                )
                            })
                    })),
            )
            .into_any_element()
    }
    fn save_account(&mut self, win: &mut Window, cx: &mut Cx) -> core::Check<()> {
        let d = self.engines.default_engine().ok_or("引擎不可用")?;
        let site = d.sites.get(self.form.site).ok_or("请选择站点")?;
        let name = self.form.account_name.read(cx).value().trim().to_string();
        if name.is_empty() || name.chars().count() > 30 {
            return Err("请填写 1 到 30 个字符的账号别名");
        }
        let engine = self.engines.get(d.id)?;
        let secret = engine.prepare_secret(site.key, &self.form.credential.read(cx).value())?;
        let existing = self
            .db
            .data
            .accounts
            .iter()
            .position(|a| a.name == name && a.site == site.key);
        let key = match existing {
            Some(i) => self.db.data.accounts[i].key.clone(),
            None => format!(
                "account-{}-{}",
                site.key,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
        };
        Vault.save(&key, &secret)?;
        let a = Account {
            key: key.clone(),
            name,
            site: site.key.into(),
            updated: core::now(),
        };
        if let Some(i) = existing {
            self.db.data.accounts[i] = a
        } else {
            self.db.data.accounts.push(a)
        }
        self.form.account = Some(key);
        self.form.credential = masked(win, cx);
        self.form.account_name = input("账号别名", win, cx);
        self.notice = Some("已保存到系统凭据存储，登录状态将在下载时验证".into());
        self.save();
        Ok(())
    }

    fn import(&self, win: &mut Window, cx: &mut Cx) {
        let Some(d) = self.engines.default_engine() else {
            return;
        };
        let Some(site) = d.sites.get(self.form.site) else {
            return;
        };
        let Ok(engine) = self.engines.get(d.id) else {
            return;
        };
        let pending = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("导入 cookies.txt".into()),
        });
        let state = self.form.credential.clone();
        cx.spawn_in(win, async move |view, cx| {
            let result = match pending.await {
                Ok(Ok(Some(paths))) => paths
                    .first()
                    .and_then(|p| std::fs::File::open(p).ok())
                    .and_then(|file| {
                        use std::io::Read;
                        let mut text = String::new();
                        file.take(1048577).read_to_string(&mut text).ok()?;
                        (text.len() <= 1048576).then_some(text)
                    })
                    .ok_or("请选择小于 1 MiB 的文本文件")
                    .and_then(|s| engine.prepare_secret(site.key, &s)),
                Ok(Ok(None)) => return,
                _ => Err("无法读取文件"),
            };
            let _ = view.update_in(cx, |app, win, cx| {
                if app.form.credential != state {
                    return;
                }
                match result {
                    Ok(value) => state.update(cx, |field, cx| field.set_value(value, win, cx)),
                    Err(msg) => app.notice = Some(msg.into()),
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn accounts(&self, cx: &mut Cx) -> AnyElement {
        let Some(d) = self.engines.default_engine() else {
            return div().child("引擎不可用").into_any_element();
        };
        let p = Palette::get(cx);
        let mut body = column()
            .id("accounts")
            .overflow_y_scroll()
            .flex_1()
            .gap_4()
            .pb_6()
            .child(label(
                "授权仅用于对应站点。使用相同站点和别名保存可更新授权。",
                p,
            ));
        if let Some(site) = d.sites.get(self.form.site) {
            body = body
                .child(
                    row()
                        .gap_2()
                        .children(d.sites.iter().enumerate().map(|(i, item)| {
                            let btn =
                                Button::new(("site", i))
                                    .label(item.name)
                                    .on_click(cx.listener(move |s, _, win, cx| {
                                        if s.form.site != i {
                                            s.form.site = i;
                                            s.form.credential = masked(win, cx);
                                            cx.notify()
                                        }
                                    }));
                            if i == self.form.site {
                                primary(btn, cx)
                            } else {
                                btn
                            }
                        })),
                )
                .child(
                    column()
                        .gap_2()
                        .child("账号别名")
                        .child(Input::new(&self.form.account_name)),
                )
                .child(
                    column()
                        .gap_2()
                        .child(site.hint)
                        .child(Input::new(&self.form.credential)),
                )
                .child(
                    row()
                        .gap_2()
                        .when(site.cookies, |v| {
                            v.child(
                                Button::new("import")
                                    .label("导入 cookies.txt")
                                    .on_click(cx.listener(|s, _, win, cx| s.import(win, cx))),
                            )
                        })
                        .child(div().flex_1())
                        .child(
                            primary(Button::new("save-account").label("保存授权"), cx).on_click(
                                cx.listener(|s, _, win, cx| {
                                    if let Err(e) = s.save_account(win, cx) {
                                        s.notice = Some(e.into())
                                    }
                                    cx.notify()
                                }),
                            ),
                        ),
                );
        }
        body.child(
            div()
                .mt_5()
                .font_weight(FontWeight::SEMIBOLD)
                .child("已保存账号"),
        )
        .children(self.db.data.accounts.iter().enumerate().map(|(i, a)| {
            let key = a.key.clone();
            let confirmed = self.form.confirm.as_ref() == Some(&key);
            let site = d
                .sites
                .iter()
                .find(|site| site.key == a.site)
                .map_or("—", |s| s.name);
            row()
                .gap_3()
                .border_t_1()
                .border_color(p.line)
                .pt_3()
                .child(glyph("user-round", 17.).text_color(p.muted))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .child(format!("{site}   ·   {}", a.name)),
                )
                .when(confirmed, |v| {
                    v.child(label("原任务将无法使用此授权", p)).child(
                        Button::new(("cancel", i))
                            .label("取消")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.form.confirm = None;
                                cx.notify()
                            })),
                    )
                })
                .child(
                    Button::new(("forget", i))
                        .ghost()
                        .label(if confirmed {
                            "确认移除"
                        } else {
                            "移除授权"
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if confirmed {
                                match Vault.forget(&key) {
                                    Ok(()) => {
                                        s.db.data.accounts.retain(|a| a.key != key);
                                        if s.form.account.as_ref() == Some(&key) {
                                            s.form.account = None
                                        }
                                        s.notice = None;
                                        s.save()
                                    }
                                    Err(msg) => s.notice = Some(msg.into()),
                                }
                                s.form.confirm = None;
                            } else {
                                s.form.confirm = Some(key.clone())
                            }
                            cx.notify()
                        })),
                )
        }))
        .into_any_element()
    }
}

#[cfg(test)]
mod tag_tests {
    use super::{append_tag, tag_values};

    #[test]
    fn tag_separators_can_be_mixed_without_empty_values() {
        let tags = tag_values("  #夜 景,,blue， sky  ，").collect::<Vec<_>>();
        assert_eq!(tags, ["#夜", "景", "blue", "sky"]);
        assert!(tag_values(" ,， ").next().is_none());
    }

    #[test]
    fn selecting_a_recent_tag_preserves_input_and_avoids_duplicate_tokens() {
        assert_eq!(append_tag("", "海").as_deref(), Some("海"));
        assert_eq!(append_tag("山，", "海").as_deref(), Some("山，海"));
        assert_eq!(append_tag("海边,山", "海").as_deref(), Some("海边,山 海"));
        assert_eq!(append_tag("海边,山 海", "海"), None);
    }
}
