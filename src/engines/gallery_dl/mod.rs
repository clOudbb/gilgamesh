mod filters;
use crate::core::{Check, Descriptor, EnginePort, NumberDefault, NumberField, Plan, Report, Site};
use process_wrap::std::CommandWrap;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::Url;

const VERSION: &str = env!("GALLERY_DL_VERSION");
const SITES: &[Site] = &[
    Site {
        key: "pixiv",
        name: "Pixiv",
        hint: "Refresh Token",
        filter_hint: "收藏数与点赞数不同，当前引擎未提供独立点赞数。动图默认下载为 ZIP。",
        cookies: false,
    },
    Site {
        key: "twitter",
        name: "X / Twitter",
        hint: "Cookie 字符串或导入 cookies.txt",
        filter_hint: "互动数据按帖子筛选。话题标签可带 #。回复和转发时间线会强制包含对应内容。",
        cookies: true,
    },
    Site {
        key: "pawchive",
        name: "Pawchive",
        hint: "Cookie 字符串或导入 cookies.txt",
        filter_hint: "按帖子选择主文件、附件或正文图片。历史版本和补全帖子会增加请求次数。",
        cookies: true,
    },
];
const FIELDS: &[NumberField] = &[
    NumberField {
        key: "limit",
        label: "文件数量上限",
        unit: "个",
        default: NumberDefault::Unlimited,
        min: 1,
        max: 999999,
    },
    NumberField {
        key: "min",
        label: "单文件大小下限",
        unit: "MiB",
        default: NumberDefault::Unlimited,
        min: 1,
        max: 999999,
    },
    NumberField {
        key: "max",
        label: "单文件大小上限",
        unit: "MiB",
        default: NumberDefault::Unlimited,
        min: 1,
        max: 999999,
    },
    NumberField {
        key: "rate",
        label: "下载限速",
        unit: "KiB/s",
        default: NumberDefault::Unlimited,
        min: 1,
        max: 999999,
    },
    NumberField {
        key: "retries",
        label: "重试次数",
        unit: "次",
        default: NumberDefault::Value(4),
        min: 0,
        max: 99,
    },
    NumberField {
        key: "stop",
        label: "连续跳过多少个文件后停止",
        unit: "个",
        default: NumberDefault::Disabled,
        min: 1,
        max: 999999,
    },
];

fn site_for(host: &str) -> Option<&'static str> {
    match host.trim_start_matches("www.") {
        "pixiv.net" | "touch.pixiv.net" => Some("pixiv"),
        "x.com" | "twitter.com" | "mobile.twitter.com" | "mobile.x.com" => Some("twitter"),
        "pawchive.pw" | "pawchive.st" => Some("pawchive"),
        _ => None,
    }
}

fn credential(site: &str, value: &str) -> Check<Value> {
    let value = value.trim();
    if site == "pixiv" {
        if value.is_empty() || value.contains(char::is_whitespace) {
            return Err("请填写有效的 Refresh Token");
        }
        return Ok(json!(value));
    }
    if !SITES.iter().any(|s| s.key == site && s.cookies) {
        return Err("暂不支持此授权类型");
    }
    let invalid = "请填写 Cookie（name=value），或选择该站点的 Netscape cookies.txt";
    let mut pairs = serde_json::Map::new();
    if value.contains('\t') {
        for line in value.lines() {
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<_> = line.splitn(7, '\t').collect();
            if fields.len() != 7 {
                return Err(invalid);
            }
            if site_for(fields[0].trim_start_matches('.')) == Some(site) {
                pairs.insert(fields[5].into(), json!(fields[6]));
            }
        }
    } else {
        for item in value
            .strip_prefix("Cookie:")
            .unwrap_or(value)
            .split(';')
            .filter(|s| !s.trim().is_empty())
        {
            let (key, val) = item.trim().split_once('=').ok_or(invalid)?;
            if key.is_empty() || key.contains(char::is_whitespace) || val.contains(char::is_control)
            {
                return Err(invalid);
            }
            pairs.insert(key.into(), json!(val));
        }
    }
    if pairs.is_empty() {
        return Err(invalid);
    }
    Ok(Value::Object(pairs))
}

// gallery-dl consumes these per-URL JSON options on stdin, after category mapping.
fn private_settings(site: &str, secret: &str) -> Check<String> {
    let value = credential(site, secret)?;
    if site == "pixiv" {
        Ok(format!(
            "-extractor.pixiv.refresh-token={value}\n-extractor.pixiv-novel.refresh-token={value}\n"
        ))
    } else {
        Ok(format!("-extractor.{site}.cookies={value}\n"))
    }
}
fn check_archive(path: &Path) -> Check<()> {
    let msg = "去重归档不可用，请检查应用数据目录和权限";
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_file() => {
            let mut f = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|_| msg)?;
            if meta.len() > 0 {
                let mut signature = [0; 16];
                f.read_exact(&mut signature).map_err(|_| msg)?;
                if signature != *b"SQLite format 3\0" {
                    return Err(msg);
                }
            }
            Ok(())
        }
        _ => Err(msg),
    }
}
pub(super) struct Gallery {
    bin: PathBuf,
    data: PathBuf,
}
impl Gallery {
    pub(super) fn new(data: PathBuf) -> Self {
        let exe = format!("gallery-dl{}", env::consts::EXE_SUFFIX);
        let bin = env::var_os("GILGAMESH_GALLERY_DL")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                env::current_exe().ok().and_then(|p| {
                    let dir = p.parent()?;
                    #[cfg(target_os = "macos")]
                    if dir.ends_with("Contents/MacOS") {
                        return Some(dir.parent()?.join("Resources/engine").join(&exe));
                    }
                    Some(dir.join("engine").join(&exe))
                })
            })
            .unwrap_or_default();
        Self { bin, data }
    }
    fn invoke(
        &self,
        dir: &Path,
        config: Option<&Path>,
        input: &str,
        cancel: &AtomicBool,
    ) -> io::Result<Output> {
        let mut command = Command::new(&self.bin);
        command
            .current_dir(dir)
            .arg("--config-ignore")
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONSAFEPATH", "1")
            .env_remove("PYTHONPATH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = config {
            crate::proxy::Client::Requests.configure(&mut command);
            command.arg("--config-json").arg(path).args([
                "--no-input",
                "--no-colors",
                "--Print",
                "after:added file",
                "--Print",
                "skip:skipped file",
                "-i",
                "-",
            ]);
        } else {
            command.arg("--version");
        }
        let mut wrapped = CommandWrap::from(command);
        #[cfg(unix)]
        wrapped.wrap(process_wrap::std::ProcessGroup::leader());
        #[cfg(windows)]
        wrapped
            .wrap(process_wrap::std::CreationFlags(0x08000000))
            .wrap(process_wrap::std::JobObject);
        let mut child = wrapped.spawn()?;
        let stdin = child.stdin().take();
        let stdout = child.stdout().take();
        let stderr = child.stderr().take();
        thread::scope(|scope| {
            let out = scope.spawn(|| consume(stdout.ok_or_else(io::Error::last_os_error)?, false));
            let err = scope.spawn(|| consume(stderr.ok_or_else(io::Error::last_os_error)?, true));
            let write = scope.spawn(|| {
                let mut pipe = stdin.ok_or_else(io::Error::last_os_error)?;
                if !input.is_empty() {
                    writeln!(pipe, "{input}")?;
                }
                io::Result::Ok(())
            });
            let start = Instant::now();
            let mut stopped = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => {}
                    Err(e) => {
                        let _ = child.kill();
                        return Err(e);
                    }
                }
                if cancel.load(Ordering::Acquire)
                    || (config.is_none() && start.elapsed() > Duration::from_secs(15))
                {
                    stopped = child.start_kill().is_ok();
                    break child.wait()?;
                }
                thread::sleep(Duration::from_millis(50));
            };
            let sent = write.join().map_err(|_| io::Error::other("stdin"))?;
            if status.success() && !stopped {
                sent?
            }
            let mut events = out.join().map_err(|_| io::Error::other("stdout"))??;
            events.warnings = err
                .join()
                .map_err(|_| io::Error::other("stderr"))??
                .warnings;
            Ok(Output {
                events,
                status,
                stopped,
            })
        })
    }
    fn download(
        &self,
        plan: &Plan,
        url: &Url,
        secret: Option<&str>,
        cancel: &AtomicBool,
    ) -> Check<Report> {
        let err = "无法创建临时配置或副本目录，请检查磁盘权限";
        let temp = tempfile::Builder::new()
            .prefix("run-")
            .tempdir_in(&self.data)
            .map_err(|_| err)?;
        let config = temp.path().join("config.json");
        let mut cfg = json!({
            "base-directory":".","skip":!plan.options.fresh,
            "output":{"mode":"null","progress":false},"cache":{"file":":memory:"},
            "extractor":{"twitter":{"size":"orig","previews":false},"pawchive":{"previews":false}},
        });
        let archive = self.data.join("archive.sqlite3");
        check_archive(&archive)?;
        cfg["archive"] = json!(archive);
        let mut input = String::new();
        if let Some(account) = &plan.account {
            input = private_settings(&account.site, secret.ok_or("请更新账号授权")?)?;
        }
        for (field, val) in &plan.options.numbers {
            match field.as_str() {
                "limit" => cfg["file-range"] = json!(format!("1-{val}")),
                "min" => cfg["filesize-min"] = json!(format!("{val}M")),
                "stop" if !plan.options.fresh => cfg["skip"] = json!(format!("terminate:{val}")),
                "stop" => (),
                "max" => cfg["filesize-max"] = json!(format!("{val}M")),
                "rate" => cfg["rate"] = json!(format!("{val}k")),
                "retries" => cfg["retries"] = json!(val),
                _ => return Err("不支持此配置"),
            }
        }
        filters::apply(&plan.options, url, &mut cfg)?;
        let mut opts = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts
            .create_new(true)
            .write(true)
            .open(&config)
            .map_err(|_| err)?;
        serde_json::to_writer(file, &cfg).map_err(|_| err)?;
        let dest = if plan.options.fresh {
            tempfile::Builder::new()
                .prefix("Copy-")
                .tempdir_in(&plan.folder)
                .map_err(|_| err)?
                .keep()
        } else {
            plan.folder.clone()
        };
        input.push_str(url.as_str());
        let result = self
            .invoke(&dest, Some(&config), &input, cancel)
            .map_err(|_| "下载引擎执行异常，请检查安装和目录权限")?;
        let mut report = if result.stopped {
            Report::stopped()
        } else if result.status.success() {
            Report::ended(result.status.code())
        } else {
            Report::error("引擎异常退出，请检查链接、网络和授权")
        };
        report.exit = result.status.code();
        report.destination = Some(dest);
        report.added = result.events.added;
        report.skipped = result.events.skipped;
        report.warnings = result.events.warnings;
        Ok(report)
    }
}

impl EnginePort for Gallery {
    fn describe(&self) -> Descriptor {
        Descriptor {
            id: "gallery-dl",
            bundled_version: VERSION,
            revision: 1,
            sites: SITES,
            numbers: FIELDS,
            filters: filters::FIELDS,
        }
    }
    fn site(&self, url: &Url) -> Option<&'static str> {
        site_for(url.host_str()?)
    }
    fn account_required(&self, url: &Url) -> bool {
        // Pixiv's app API requires a refresh token. Unlisted works use the web API.
        if self.site(url) != Some("pixiv") {
            return false;
        }
        let path = url.path().trim_start_matches('/').trim_end_matches('/');
        let path = path.strip_prefix("en/").unwrap_or(path);
        match path.split_once('/') {
            Some(("users" | "u" | "artworks" | "i", rest)) => {
                let id = rest.split('/').next().unwrap_or_default();
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
            }
            _ => {
                matches!(path, "member.php" | "member_illust.php" | "novel/show.php")
                    && url
                        .query_pairs()
                        .any(|(k, _)| matches!(k.as_ref(), "id" | "illust_id"))
            }
        }
    }
    fn validate_limits(&self, values: &std::collections::BTreeMap<String, u32>) -> Check<()> {
        if let (Some(min), Some(max)) = (values.get("min"), values.get("max"))
            && min > max
        {
            return Err("单文件下限不能超过上限");
        }
        Ok(())
    }
    fn prepare_source(&self, url: &mut Url, author: bool) -> Check<()> {
        let path = url.path().trim_end_matches('/');
        let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
        let site = self.site(url);
        // Only classify unambiguous URLs. Keep other extractors available and legacy retries unchanged.
        let profile = match site {
            Some("pixiv") => {
                matches!(
                    parts.as_slice(),
                    ["users" | "u", _] | ["en", "users" | "u", _]
                ) || (path == "/member.php" && url.query_pairs().any(|(k, _)| k == "id"))
            }
            Some("twitter") => {
                matches!(parts.as_slice(), [name] if !name.is_empty()&&!matches!(*name,"home"|"search"|"explore"|"i"|"notifications"))
                    || matches!(parts.as_slice(), ["i", "user", _])
            }
            Some("pawchive") => matches!(parts.as_slice(), [_, "user", _]),
            _ => false,
        };
        if profile {
            if !author {
                return Err("这是作者主页，请切换到作者模式");
            }
            if site == Some("pixiv") && url.path().ends_with('/') {
                let normalized = path.to_owned();
                url.set_path(&normalized)
            }
            return Ok(());
        }
        if author
            && (matches!(
                parts.as_slice(),
                ["artworks", _]
                    | ["en", "artworks", _]
                    | [_, "status" | "statuses", _, ..]
                    | [_, "user", _, "post", _, ..]
            ) || path.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "jpeg" | "jpg" | "gif" | "png" | "bmp" | "webp" | "mp4" | "avif" | "heic"
                )
            }))
        {
            return Err("这是图片或作品链接，请切换到单图模式");
        }
        Ok(())
    }
    fn validate(&self, plan: &Plan, url: &Url) -> Check<()> {
        crate::library::validate_folder(&plan.folder, &self.data)
            .map_err(|_| "请选择应用数据目录之外的文件夹")?;
        if plan.account.is_none() && self.account_required(url) {
            return Err("请先选择 Pixiv 账号");
        }
        if let Some(a) = &plan.account
            && (url.scheme() != "https"
                || site_for(url.host_str().unwrap_or_default()) != Some(a.site.as_str()))
        {
            return Err("账号只能用于对应站点的 HTTPS 链接");
        }
        filters::apply(&plan.options, url, &mut json!({}))
    }
    fn prepare_secret(&self, site: &str, value: &str) -> Check<String> {
        match credential(site, value)? {
            Value::String(token) => Ok(token),
            Value::Object(pairs) => Ok(pairs
                .iter()
                .map(|(k, v)| format!("{}={}", k, v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join("; ")),
            _ => Err("未知授权格式"),
        }
    }
    fn version(&self, cancel: &AtomicBool) -> Check<String> {
        let out = self
            .invoke(&self.data, None, "", cancel)
            .map_err(|_| "无法启动 gallery-dl，请检查内置引擎或开发环境路径")?;
        if !out.status.success() || !out.events.version {
            return Err(concat!(
                "需要 gallery-dl ",
                env!("GALLERY_DL_VERSION"),
                "，请检查内置引擎版本"
            ));
        }
        Ok(VERSION.into())
    }
    fn run(&self, plan: &Plan, url: &Url, secret: Option<&str>, cancel: &AtomicBool) -> Report {
        self.download(plan, url, secret, cancel)
            .unwrap_or_else(Report::error)
    }
}

struct Output {
    events: Events,
    status: ExitStatus,
    stopped: bool,
}
#[derive(Default)]
struct Events {
    added: u64,
    skipped: u64,
    version: bool,
    warnings: Vec<String>,
}

// Never retain arbitrary CLI text. Discard long lines incrementally, including when a stream lacks newlines.
fn consume(mut pipe: impl Read, diagnostic: bool) -> io::Result<Events> {
    let mut events = Events::default();
    let mut block = [0; 8192];
    let mut line = Vec::new();
    loop {
        let n = pipe.read(&mut block)?;
        if n == 0 {
            break;
        }
        for &c in &block[..n] {
            if c != b'\n' {
                if line.len() < 2048 {
                    line.push(c)
                }
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if !diagnostic {
                match text {
                    "added file" => events.added += 1,
                    "skipped file" => events.skipped += 1,
                    VERSION => events.version = true,
                    _ => {}
                }
            } else if !text.is_empty() && events.warnings.len() < 8 {
                let v = text.to_ascii_lowercase();
                let msg = if v.contains("archive") {
                    "下载归档不可用，去重结果可能不完整"
                } else if v.contains("401")
                    || v.contains("403")
                    || v.contains("login")
                    || v.contains("token")
                    || v.contains("auth")
                {
                    "访问受限，请检查账号授权和链接权限"
                } else if v.contains("429") {
                    "站点限制请求频率，请稍后重试"
                } else if v.contains("unsupported") {
                    "引擎不支持此链接"
                } else if v.contains("404") {
                    "未找到文件或页面"
                } else if v.contains("timeout") || v.contains("connection") {
                    "连接失败，请检查网络"
                } else if v.contains("permission") {
                    "没有写入权限"
                } else if v.contains("[error]") {
                    "引擎报告错误，部分文件可能未保存"
                } else {
                    "引擎有额外提示，请检查保存结果"
                };
                if !events.warnings.iter().any(|w| w == msg) {
                    events.warnings.push(msg.into())
                }
            }
            line.clear();
        }
    }
    Ok(events)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Account, Options};
    fn plan(folder: &Path) -> Plan {
        Plan {
            engine: "gallery-dl".into(),
            revision: 1,
            folder: folder.into(),
            name: String::new(),
            options: Options::default(),
            account: None,
        }
    }
    #[test]
    fn pixiv_token_is_scoped_to_both_supported_categories() {
        let lines = private_settings("pixiv", "placeholder-token").unwrap();
        assert_eq!(
            lines,
            "-extractor.pixiv.refresh-token=\"placeholder-token\"\n-extractor.pixiv-novel.refresh-token=\"placeholder-token\"\n"
        );
        assert!(private_settings("pixiv", "value\n-another=true").is_err());
        let cookies = private_settings("twitter", "auth_token=abc").unwrap();
        assert_eq!(cookies.lines().count(), 1);
        assert!(cookies.starts_with("-extractor.twitter.cookies="));
    }
    #[test]
    fn require_a_pixiv_account_only_for_known_app_api_links() {
        let root = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let engine = Gallery::new(root.path().into());
        let mut p = plan(folder.path());
        for link in [
            "https://www.pixiv.net/en/users/1234/",
            "https://www.pixiv.net/artworks/5678",
            "https://www.pixiv.net/member.php?id=42",
        ] {
            let url = Url::parse(link).unwrap();
            assert!(engine.account_required(&url));
            assert_eq!(engine.validate(&p, &url), Err("请先选择 Pixiv 账号"));
        }
        for link in [
            "https://www.pixiv.net/artworks/unlisted/xyz",
            "https://example.org/users/123",
            "https://x.com/artist",
        ] {
            assert!(!engine.account_required(&Url::parse(link).unwrap()));
        }
        p.account = Some(Account {
            key: "p".into(),
            site: "pixiv".into(),
            name: "Pixiv".into(),
            updated: 0,
        });
        assert!(
            engine
                .validate(&p, &Url::parse("https://www.pixiv.net/users/42").unwrap())
                .is_ok()
        );
    }

    #[test]
    fn credentials_cannot_follow_unrelated_links() {
        let data = tempfile::tempdir().unwrap();
        let engine = Gallery::new(data.path().into());
        let folder = tempfile::tempdir().unwrap();
        let mut p = plan(folder.path());
        p.account = Some(Account {
            key: "a".into(),
            site: "twitter".into(),
            name: "X".into(),
            updated: 0,
        });
        for invalid in [
            "https://x.com.evil.test/",
            "https://example.com/",
            "http://x.com/",
            "https://pixiv.net/",
        ] {
            assert!(engine.validate(&p, &Url::parse(invalid).unwrap()).is_err());
        }
        assert!(
            engine
                .validate(&p, &Url::parse("https://x.com/test").unwrap())
                .is_ok()
        );
        let cookies=credential("twitter","# Netscape HTTP Cookie File\n.x.com\tTRUE\t/\tTRUE\t0\tauth_token\tfixture\n.other.com\tTRUE\t/\tFALSE\t0\tother\tprivate").unwrap();
        assert_eq!(cookies, json!({"auth_token":"fixture"}));
        assert!(credential("twitter", "no cookies").is_err());
    }
    #[test]
    fn stdout_counts_only_known_events_and_diagnostics_never_echo_secrets() {
        let input = "added file\r\nskipped file\nhttps://example.com/?secret\n";
        let out = consume(input.as_bytes(), false).unwrap();
        assert_eq!((out.added, out.skipped), (1, 1));
        let errors =
            "[twitter][error] HTTP 403 https://x.com/private?access=abc Cookie: abc\n".repeat(5000);
        let read = consume(errors.as_bytes(), true).unwrap();
        assert!(!read.warnings.is_empty());
        assert!(read.warnings.len() <= 8);
        assert!(!read.warnings.join(" ").contains("abc"));
    }
    #[test]
    #[ignore = "set GILGAMESH_GALLERY_DL to the packaged binary"]
    fn loopback_download_skip_copy_and_stop() {
        use crate::core::State;
        use std::net::TcpListener;
        let root = tempfile::tempdir().unwrap();
        let pictures = root.path().join("图片 目录");
        fs::create_dir(&pictures).unwrap();
        let data = root.path().join("state");
        fs::create_dir(&data).unwrap();
        let engine = Gallery::new(data);
        let cancel = AtomicBool::new(false);
        assert_eq!(engine.version(&cancel), Ok(VERSION.into()));
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        server.set_nonblocking(true).unwrap();
        let host = server.local_addr().unwrap();
        let url = Url::parse(&format!("http://{host}/fixture.png")).unwrap();
        let mut p = plan(&pictures);
        let start = Instant::now();
        let server = thread::spawn(move || {
            let mut count = 0;
            while count < 2 && start.elapsed() < Duration::from_secs(30) {
                if let Ok((mut stream, _)) = server.accept() {
                    let mut request = [0; 4096];
                    let n = stream.read(&mut request).unwrap();
                    assert!(request[..n].starts_with(b"GET /fixture.png"));
                    stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: image/png\r\nContent-Length: 9\r\n\r\nPNG-image").unwrap();
                    count += 1;
                } else {
                    thread::sleep(Duration::from_millis(10))
                }
            }
            count
        });
        let run = |p: &Plan| engine.run(p, &url, None, &cancel);
        p.options.author = Some([("types".into(), "jpg".into())].into());
        let filtered = run(&p);
        assert_eq!(filtered.state, State::Ended, "{:?}", filtered.warnings);
        assert_eq!(filtered.added, 0);
        p.options.author = Some(
            [
                ("types".into(), "png".into()),
                ("file_rule".into(), "extension == png".into()),
            ]
            .into(),
        );
        // Exercise store, queue, worker, CLI and archive together with a deterministic file fixture.
        use crate::{
            core::{Active, Engines},
            store::{Store, Vault},
        };
        let mut engines = Engines::default();
        engines.register(Gallery::new(engine.data.clone()));
        let engines = std::sync::Arc::new(engines);
        let execute = |db: &mut Store| {
            let job = db.data.queue.begin().unwrap();
            let id = job.id;
            let result = Active::launch(job, engines.clone(), Vault).unwrap().join();
            db.data.queue.finish(id, result.clone());
            db.save().unwrap();
            result
        };
        let mut db = Store::open(engine.data.clone()).unwrap();
        assert!(matches!(
            db.enqueue(p.clone(), vec![url.clone()], &Vault, None, vec![])
                .unwrap(),
            crate::store::Enqueue::Queued(None)
        ));
        let first = execute(&mut db);
        p.options.author = None;
        assert_eq!(
            first.state,
            State::Ended,
            "{:?} {:?}",
            first.exit,
            first.warnings
        );
        assert_eq!(first.added, 1);
        let list = crate::library::scan(&pictures).unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(fs::read(&list.items[0].path).unwrap(), b"PNG-image");
        fs::rename(&list.items[0].path, root.path().join("moved.png")).unwrap();
        db.remove(1, &Vault).unwrap();
        drop(db);
        let mut db = Store::open(engine.data.clone()).unwrap();
        assert!(db.data.queue.tasks.is_empty());
        db.sync().unwrap();
        let second = execute(&mut db);
        assert_eq!((second.added, second.skipped), (0, 1));
        assert!(crate::library::scan(&pictures).unwrap().items.is_empty());
        p.options.fresh = true;
        assert_eq!(run(&p).added, 1);
        assert_eq!(server.join().unwrap(), 2);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = Url::parse(&format!(
            "http://{}/stop.png",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        thread::scope(|scope| {
            let running = scope.spawn(|| engine.run(&p, &url, None, &cancel));
            let start = Instant::now();
            let connection = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break Some(socket);
                }
                if start.elapsed() > Duration::from_secs(12) {
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            };
            cancel.store(true, Ordering::Release);
            assert!(connection.is_some());
            assert_eq!(running.join().unwrap().state, State::Stopped);
        });
        assert!(
            !root.path().read_dir().unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("run-"))
        );
    }
}
