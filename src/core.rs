use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

pub type Check<T> = Result<T, &'static str>;

pub fn parse_url(value: &str) -> Check<Url> {
    let invalid = "请输入完整的 HTTP 或 HTTPS 链接，每行一条，不能包含账号密码";
    let u = Url::parse(value).map_err(|_| invalid)?;
    if value.len() > 4096
        || value.contains(char::is_whitespace)
        || value.contains(char::is_control)
        || !matches!(u.scheme(), "http" | "https")
        || !u.has_host()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err(invalid);
    }
    Ok(u)
}

pub fn parse_links(
    text: &str,
    mut validate: impl FnMut(&mut Url) -> Check<()>,
) -> Check<(Vec<Url>, Option<String>)> {
    let mut urls = Vec::new();
    let mut first = None;
    let mut count = 0;
    for (index, line) in text.lines().enumerate() {
        let raw = line.trim();
        if raw.is_empty() {
            continue;
        }
        match parse_url(raw).and_then(|mut u| validate(&mut u).map(|()| u)) {
            Ok(u) => urls.push(u),
            Err(msg) => {
                count += 1;
                first.get_or_insert((index + 1, msg));
            }
        }
    }
    if urls.is_empty() {
        return Err(first.map_or("请填写至少一条链接", |(_, m)| m));
    }
    Ok((
        urls,
        first.map(|(i, m)| format!("跳过 {count} 条链接 · 第 {i} 行 {m}")),
    ))
}
fn display_url(url: &Url) -> String {
    let mut u = url.clone();
    u.set_query(None);
    u.set_fragment(None);
    u.into()
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub trait Secrets {
    fn load(&self, id: &str) -> Check<String>;
    fn save(&self, id: &str, secret: &str) -> Check<()>;
    fn forget(&self, id: &str) -> Check<()>;
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub key: String,
    pub name: String,
    pub site: String,
    pub updated: u64,
}
pub struct Site {
    pub key: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub filter_hint: &'static str,
    pub cookies: bool,
}
#[derive(Clone, Copy)]
pub enum NumberDefault {
    Unlimited,
    Disabled,
    Value(u32),
}

pub struct NumberField {
    pub unit: &'static str,
    pub default: NumberDefault,
    pub key: &'static str,
    pub label: &'static str,
    pub min: u32,
    pub max: u32,
}
pub type FormatGroup = (&'static str, &'static [&'static str]);

// gallery-dl util.EXTS_* plus the text formats emitted by Pixiv and X.
// These are shortcuts, not a whitelist of what extractors can download.
pub const FORMATS: &[FormatGroup] = &[
    (
        "图片",
        &[
            "jpg", "jpeg", "png", "webp", "gif", "avif", "heic", "heif", "bmp", "svg", "psd", "ico",
        ],
    ),
    (
        "视频",
        &[
            "mp4", "m4v", "mov", "webm", "mkv", "ogv", "flv", "avi", "wmv",
        ],
    ),
    (
        "压缩包",
        &["zip", "rar", "7z", "tar", "gz", "bz2", "lzma", "xz"],
    ),
    ("文本", &["txt", "htm"]),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Control {
    Date,
    Text,
    Tags,
    NumberRange,
    Formats(&'static [FormatGroup]),
    Choices(&'static [(&'static str, &'static str)]),
    Multiple(&'static [(&'static str, &'static str)]),
}
pub struct FilterField {
    pub control: Control,
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub site: Option<&'static str>,
    pub group: &'static str,
    pub requires: Option<(&'static str, &'static [&'static str])>,
}
impl FilterField {
    pub fn available(
        &self,
        site: Option<&str>,
        selected: impl FnOnce(&str, &[&str]) -> bool,
    ) -> bool {
        (self.site.is_none() || self.site == site)
            && self
                .requires
                .is_none_or(|(key, values)| selected(key, values))
    }
}
pub struct Descriptor {
    pub bundled_version: &'static str,
    pub id: &'static str,
    pub revision: u32,
    pub sites: &'static [Site],
    pub numbers: &'static [NumberField],
    pub filters: &'static [FilterField],
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Options {
    pub fresh: bool,
    pub numbers: BTreeMap<String, u32>,
    // None means individual links. An empty map means all works by the author.
    #[serde(default)]
    pub author: Option<BTreeMap<String, String>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Plan {
    pub engine: String,
    pub revision: u32,
    pub folder: PathBuf,
    pub name: String,
    pub options: Options,
    pub account: Option<Account>,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum State {
    Queued,
    Running,
    Stopping,
    Stopped,
    Interrupted,
    Ended,
    Failed,
}

impl State {
    pub fn live(self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Report {
    pub state: State,
    pub version: Option<String>,
    pub exit: Option<i32>,
    pub added: u64,
    pub skipped: u64,
    pub message: String,
    pub warnings: Vec<String>,
    pub destination: Option<PathBuf>,
}
impl Report {
    fn new(state: State, msg: &str) -> Self {
        Self {
            state,
            version: None,
            exit: None,
            added: 0,
            skipped: 0,
            message: msg.into(),
            warnings: vec![],
            destination: None,
        }
    }
    pub fn ended(code: Option<i32>) -> Self {
        Self {
            exit: code,
            ..Self::new(State::Ended, "引擎已退出，文件数量以引擎报告为准")
        }
    }
    pub fn error(msg: &str) -> Self {
        Self::new(State::Failed, msg)
    }
    pub fn stopped() -> Self {
        Self::new(State::Stopped, "已停止，已保存的文件会保留")
    }
}
pub trait EnginePort: Send + Sync {
    fn describe(&self) -> Descriptor;
    fn site(&self, url: &Url) -> Option<&'static str>;
    fn account_required(&self, url: &Url) -> bool;
    fn prepare_source(&self, url: &mut Url, author: bool) -> Check<()>;
    fn validate_limits(&self, values: &BTreeMap<String, u32>) -> Check<()>;
    fn validate(&self, plan: &Plan, url: &Url) -> Check<()>;
    fn prepare_secret(&self, site: &str, value: &str) -> Check<String>;
    fn version(&self, cancel: &AtomicBool) -> Check<String>;
    fn run(&self, plan: &Plan, url: &Url, secret: Option<&str>, cancel: &AtomicBool) -> Report;
}

#[derive(Default)]
pub struct Engines(Vec<Arc<dyn EnginePort>>);
impl Engines {
    pub fn register(&mut self, engine: impl EnginePort + 'static) {
        self.0.push(Arc::new(engine));
    }
    pub fn get(&self, id: &str) -> Check<Arc<dyn EnginePort>> {
        self.0
            .iter()
            .find(|e| e.describe().id == id)
            .cloned()
            .ok_or("下载引擎不可用，请检查安装")
    }
    pub fn default_engine(&self) -> Option<Descriptor> {
        self.0.first().map(|e| e.describe())
    }
    pub fn check(&self, plan: &Plan, url: &Url) -> Check<()> {
        let engine = self.get(&plan.engine)?;
        let d = engine.describe();
        if d.revision != plan.revision {
            return Err("引擎配置已变更，请新建任务");
        }
        for (key, v) in &plan.options.numbers {
            if !d
                .numbers
                .iter()
                .any(|f| f.key == key && (f.min..=f.max).contains(v))
            {
                return Err("设置超出引擎支持的范围");
            }
        }
        engine.validate_limits(&plan.options.numbers)?;
        if !plan.folder.is_absolute() || !plan.folder.is_dir() {
            return Err("下载目录不可访问，请重新选择");
        }
        engine.validate(plan, url)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Run {
    pub started: u64,
    pub finished: Option<u64>,
    pub report: Report,
}
// A task's plan is immutable across retries. Credentials are resolved by reference at execution.
#[derive(Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub batch: u64,
    pub plan: Plan,
    pub url: String,
    pub url_key: Option<String>,
    pub state: State,
    pub runs: Vec<Run>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Source {
    pub url: String,
    pub url_key: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Remote {
    pub id: u64,
    pub plan: Plan,
    pub sources: Vec<Source>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Queue {
    serial: u64,
    pub tasks: Vec<Task>,
}
#[derive(Clone)]
pub struct Job {
    pub id: u64,
    plan: Plan,
    url: String,
    key: Option<String>,
}
impl Queue {
    pub fn submit(&mut self, plan: Plan, urls: Vec<Url>, secrets: &dyn Secrets) -> Check<()> {
        if urls.is_empty() {
            return Err("请填写至少一条链接");
        }
        let batch = self.serial + 1;
        let mut tasks: Vec<Task> = Vec::new();
        for (index, url) in urls.into_iter().enumerate() {
            let id = batch + index as u64;
            let mut task = Task {
                id,
                batch,
                plan: plan.clone(),
                url: display_url(&url),
                url_key: None,
                state: State::Queued,
                runs: vec![],
            };
            if task.url != url.as_str() {
                let key = format!("link-{}-{id}", now());
                if let Err(e) = secrets.save(&key, url.as_str()) {
                    for t in &tasks {
                        if let Some(k) = &t.url_key {
                            let _ = secrets.forget(k);
                        }
                    }
                    return Err(e);
                }
                task.url_key = Some(key);
            }
            tasks.push(task);
        }
        self.serial += tasks.len() as u64;
        self.tasks.extend(tasks);
        Ok(())
    }
    pub fn sync(&mut self, remote: &Remote, numbers: BTreeMap<String, u32>) -> Check<()> {
        if remote.sources.is_empty() {
            return Err("资源库缺少来源链接");
        }
        if self.tasks.iter().any(|t| {
            t.plan.folder == remote.plan.folder && (t.state.live() || t.state == State::Queued)
        }) {
            return Err("此资源库已有任务在队列中");
        }
        let mut plan = remote.plan.clone();
        plan.options.fresh = false;
        plan.options.numbers = numbers;
        let batch = self.serial + 1;
        for source in &remote.sources {
            self.serial += 1;
            self.tasks.push(Task {
                id: self.serial,
                batch,
                plan: plan.clone(),
                url: source.url.clone(),
                url_key: source.url_key.clone(),
                state: State::Queued,
                runs: Vec::new(),
            });
        }
        Ok(())
    }
    pub fn begin(&mut self) -> Option<Job> {
        if self.tasks.iter().any(|t| t.state.live()) {
            return None;
        }
        let t = self.tasks.iter_mut().find(|t| t.state == State::Queued)?;
        t.state = State::Running;
        t.runs.push(Run {
            started: now(),
            finished: None,
            report: Report::new(State::Running, "正在检查运行环境"),
        });
        Some(Job {
            id: t.id,
            plan: t.plan.clone(),
            url: t.url.clone(),
            key: t.url_key.clone(),
        })
    }
    pub fn finish(&mut self, id: u64, report: Report) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id && t.state.live())
            && let Some(r) = t.runs.last_mut()
        {
            t.state = report.state;
            r.finished = Some(now());
            r.report = report;
        }
    }
    pub fn stop(&mut self, id: u64) -> bool {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            match t.state {
                State::Queued => t.state = State::Stopped,
                State::Running => {
                    t.state = State::Stopping;
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    pub fn retry(&mut self, id: u64) -> bool {
        if let Some(t) = self
            .tasks
            .iter_mut()
            .find(|t| t.id == id && !t.state.live() && t.state != State::Queued)
        {
            t.state = State::Queued;
            return true;
        }
        false
    }
    pub fn remove(&mut self, id: u64) -> bool {
        let n = self.tasks.len();
        self.tasks.retain(|t| t.id != id || t.state.live());
        self.tasks.len() < n
    }
    pub fn recover(&mut self) {
        for t in &mut self.tasks {
            if t.state.live() {
                t.state = State::Interrupted;
                if let Some(run) = t.runs.last_mut() {
                    run.report =
                        Report::new(State::Interrupted, "上次运行中断，请检查目录后重新执行")
                }
            }
        }
    }
}

impl Job {
    fn execute(
        &self,
        engines: &Engines,
        secrets: &dyn Secrets,
        cancel: &AtomicBool,
    ) -> Check<Report> {
        let raw = match &self.key {
            Some(key) => secrets.load(key)?,
            None => self.url.clone(),
        };
        let url = parse_url(&raw)?;
        if display_url(&url) != self.url {
            return Err("链接已改变，请新建任务");
        }
        engines.check(&self.plan, &url)?;
        let engine = engines.get(&self.plan.engine)?;
        let version = engine.version(cancel)?;
        let value = self
            .plan
            .account
            .as_ref()
            .map(|a| secrets.load(&a.key))
            .transpose()?;
        if cancel.load(Ordering::Acquire) {
            return Ok(Report::stopped());
        }
        let mut report = engine.run(&self.plan, &url, value.as_deref(), cancel);
        report.version = Some(version);
        Ok(report)
    }
}

pub struct Active {
    pub id: u64,
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<Report>>,
}
impl Active {
    pub fn launch(
        job: Job,
        engines: Arc<Engines>,
        secrets: impl Secrets + Send + 'static,
    ) -> std::io::Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let id = job.id;
        let worker = thread::Builder::new()
            .name("download".into())
            .spawn(move || match job.execute(&engines, &secrets, &flag) {
                Ok(report) => report,
                Err(_) if flag.load(Ordering::Acquire) => Report::stopped(),
                Err(msg) => Report::error(msg),
            })?;
        Ok(Self {
            id,
            cancel,
            worker: Some(worker),
        })
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release)
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|h| h.is_finished())
    }
    pub fn join(&mut self) -> Report {
        self.worker
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_else(|| Report::error("下载进程意外中断"))
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.stop();
            self.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct NoSecret;
    impl Secrets for NoSecret {
        fn load(&self, _: &str) -> Check<String> {
            Err("missing")
        }
        fn save(&self, _: &str, _: &str) -> Check<()> {
            Err("unavailable")
        }
        fn forget(&self, _: &str) -> Check<()> {
            Ok(())
        }
    }
    fn plan() -> Plan {
        Plan {
            engine: "fixture".into(),
            revision: 1,
            folder: std::env::temp_dir(),
            name: "".into(),
            options: Options::default(),
            account: None,
        }
    }
    fn schedule() -> Queue {
        let mut q = Queue::default();
        q.submit(
            plan(),
            vec![
                Url::parse("https://a.test/").unwrap(),
                Url::parse("https://b.test/").unwrap(),
            ],
            &NoSecret,
        )
        .unwrap();
        q
    }
    #[test]
    fn mixed_batch_keeps_independent_valid_links() {
        let (urls, msg) = parse_links("file:///a\nhttps://a.test/\nhttps://b.test/", |u| {
            if u.host_str() == Some("a.test") {
                Err("site")
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(urls.len(), 1);
        assert_eq!(urls[0].as_str(), "https://b.test/");
        assert!(msg.unwrap().contains("2 条"));
    }
    #[test]
    fn queue_continues_after_failure_and_preserves_run_history() {
        let mut q = schedule();
        let first = q.begin().unwrap();
        assert!(q.begin().is_none());
        assert_eq!(q.tasks[0].batch, q.tasks[1].batch);
        assert!(!q.remove(first.id));
        q.finish(first.id, Report::error("offline"));
        let next = q.begin().unwrap();
        assert_ne!(first.id, next.id);
        q.finish(next.id, Report::ended(Some(0)));
        assert!(q.retry(first.id));
        q.begin().unwrap();
        assert!(q.stop(first.id));
        assert_eq!(q.tasks[0].state, State::Stopping);
        q.finish(first.id, Report::stopped());
        assert_eq!(q.tasks[0].state, State::Stopped);
        assert_eq!(q.tasks[0].runs.len(), 2);
        assert_eq!(q.tasks[0].runs[0].report.message, "offline");
        assert_eq!(q.tasks[1].state, State::Ended);
        assert!(q.remove(first.id));
    }
    #[test]
    fn restart_interrupts_only_active_work() {
        let mut q = schedule();
        q.begin().unwrap();
        let mut restored: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        restored.recover();
        assert_eq!(restored.tasks[0].state, State::Interrupted);
        assert_eq!(restored.tasks[0].runs[0].report.state, State::Interrupted);
        assert_eq!(restored.begin().unwrap().id, q.tasks[1].id);
        assert!(restored.tasks[1].plan.folder.is_absolute());
    }
    #[test]
    fn accept_only_plain_web_urls_and_never_show_query_secrets() {
        for raw in [
            "--config",
            "file:///tmp/test",
            "http://a:b@x.co/",
            "https://x.co/\n--debug",
            "ftp://a/x",
            "",
        ] {
            assert!(parse_url(raw).is_err());
        }
        let url = parse_url("https://host.test/image?k=test-secret#frag").unwrap();
        assert_eq!(display_url(&url), "https://host.test/image");
    }
}
