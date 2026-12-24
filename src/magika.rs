use crate::recognition::Identifier;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("MAGIKA_VERSION");
pub const URL: Option<&str> = option_env!("MAGIKA_URL");
const BINARY: &str = if cfg!(windows) {
    "magika.exe"
} else {
    "magika"
};
const MAX_PACKAGE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Absent,
    Mismatch,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Checking,
    Connecting,
    Waiting,
    Downloading {
        received: u64,
        total: u64,
        rate: Option<u64>,
    },
    Cancelling,
    Importing,
    VerifyArchive,
    Extract,
    VerifyBinary,
    Activate,
    Removing,
}

impl Stage {
    pub fn can_cancel(self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::Waiting | Self::Downloading { .. }
        )
    }
}

// The download-to-install transition and cancel must agree on who won the race.
pub struct Operation(Mutex<Stage>);

impl Operation {
    pub fn new(stage: Stage) -> Self {
        Self(Mutex::new(stage))
    }

    fn lock(&self) -> MutexGuard<'_, Stage> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stage(&self) -> Stage {
        *self.lock()
    }

    pub fn cancel(&self) {
        let mut stage = self.lock();
        if stage.can_cancel() {
            *stage = Stage::Cancelling;
        }
    }

    fn advance(&self, next: Stage) -> io::Result<()> {
        let mut stage = self.lock();
        if *stage == Stage::Cancelling {
            return Err(io::ErrorKind::Interrupted.into());
        }
        *stage = next;
        Ok(())
    }
}

fn locked_size(value: Option<&str>) -> Option<u64> {
    value?.parse().ok()
}

#[derive(Clone)]
pub struct Magika {
    exe: PathBuf,
}

fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    cmd
}

fn system(name: &str) -> io::Result<Command> {
    #[cfg(windows)]
    let path = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
        .join("System32")
        .join(format!("{name}.exe"));
    #[cfg(not(windows))]
    let path = Path::new("/usr/bin").join(name);
    Ok(command(path))
}

fn matches_digest(path: &Path, expected: &str) -> io::Result<bool> {
    #[cfg(windows)]
    let result = system("certutil")?
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()?;
    #[cfg(not(windows))]
    let result = system("shasum")?
        .args(["-a", "256"])
        .stdin(File::open(path)?)
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other("无法计算 SHA-256"));
    }
    let output = String::from_utf8_lossy(&result.stdout);
    let digest = output
        .split_whitespace()
        .find(|word| word.len() == 64 && word.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| io::Error::other("无法读取 SHA-256"))?;
    Ok(digest.eq_ignore_ascii_case(expected))
}

fn wait_for_download(
    child: &mut Child,
    archive: &Path,
    total: u64,
    op: &Operation,
) -> io::Result<()> {
    let result = monitor_download(child, archive, total, op);
    if result.is_err() {
        // Release the output file before the staging directory is removed on Windows.
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn download_error(code: Option<i32>, response: &str) -> io::Error {
    let mut codes = response
        .split_whitespace()
        .filter_map(|n| n.parse::<u16>().ok());
    let http = codes.next().unwrap_or_default();
    let tunnel = codes.next().unwrap_or_default();
    if tunnel == 407 || http == 407 {
        return io::Error::other("代理要求身份验证，请检查代理设置");
    }
    if tunnel >= 400 {
        return io::Error::other(format!("代理连接失败（HTTP {tunnel}）"));
    }
    if http >= 400 {
        return io::Error::other(format!(
            "下载源返回 HTTP {http}，请稍后重试或导入官方安装包"
        ));
    }
    io::Error::other(match code {
        Some(5 | 97) => "代理服务器不可用，请检查代理设置",
        Some(6) => "无法解析下载源域名，请检查网络或 DNS",
        Some(7) => "无法连接下载源或代理服务器",
        Some(23) => "无法写入安装包，请检查磁盘空间和写入权限",
        Some(28) => "下载超时，请检查网络和代理设置",
        Some(35 | 60) => "无法建立安全连接，请检查系统时间、证书和代理设置",
        _ => "请检查网络后重试，或导入官方安装包",
    })
}

fn check_idle(received: u64, idle: Duration) -> io::Result<()> {
    if received == 0 && idle >= Duration::from_secs(20) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "20 秒内未收到安装包数据，请检查网络和代理设置",
        ));
    }
    if idle >= Duration::from_secs(30) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "下载已停滞 30 秒，请检查网络后重试",
        ));
    }
    Ok(())
}

fn monitor_download(
    child: &mut Child,
    archive: &Path,
    total: u64,
    op: &Operation,
) -> io::Result<()> {
    let mut sample = Instant::now();
    let mut last_write = sample;
    let mut last_size = 0;
    let mut previous = 0;
    let mut rate = None;
    loop {
        if op.stage() == Stage::Cancelling {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                // Only read curl's numeric status codes. Never expose signed redirects or credentials.
                let mut response = String::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(32).read_to_string(&mut response);
                }
                Err(download_error(status.code(), &response))
            };
        }
        // curl creates the file only after connecting. Sample disk writes, not its localized meter.
        let received = match archive.metadata() {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        if received > total {
            return Err(io::Error::other("安装包大小与当前版本不符"));
        }
        if received > last_size {
            last_write = Instant::now();
            last_size = received;
        }
        let idle = last_write.elapsed();
        check_idle(received, idle)?;
        if received == 0 {
            if idle >= Duration::from_secs(2) && op.stage() == Stage::Connecting {
                op.advance(Stage::Waiting)?;
            }
            sample = Instant::now();
        } else {
            let elapsed = sample.elapsed();
            if (rate.is_none() && elapsed >= Duration::from_millis(100))
                || elapsed >= Duration::from_millis(500)
            {
                rate =
                    Some((received.saturating_sub(previous) as f64 / elapsed.as_secs_f64()) as u64);
                previous = received;
                sample = Instant::now();
            }
            op.advance(Stage::Downloading {
                received,
                total,
                rate,
            })?;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl Magika {
    pub fn new(root: &Path) -> Self {
        Self {
            exe: root.join(BINARY),
        }
    }

    pub fn status(&self) -> io::Result<Status> {
        match self.exe.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Status::Absent),
            Err(e) => return Err(e),
            Ok(meta) if !meta.is_file() => return Err(io::Error::other("组件路径异常")),
            Ok(meta) if Some(meta.len()) != locked_size(option_env!("MAGIKA_BINARY_SIZE")) => {
                return Ok(Status::Mismatch);
            }
            _ => {}
        }
        if let Some(expected) = option_env!("MAGIKA_BINARY_SHA256")
            && matches_digest(&self.exe, expected)?
        {
            return Ok(Status::Ready);
        }
        Ok(Status::Mismatch)
    }

    pub fn reconcile(&self, update: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        if self.status()? == Status::Mismatch {
            update()?;
        }
        Ok(())
    }

    pub fn reader(&self) -> io::Result<Box<dyn Identifier>> {
        let modified = self.exe.symlink_metadata()?.modified()?;
        if self.status()? != Status::Ready {
            return Err(io::Error::other("请在设置中安装或修复识别组件"));
        }
        Ok(Box::new(Reader {
            exe: self.exe.clone(),
            modified,
        }))
    }

    pub fn uninstall(&self) -> io::Result<()> {
        fs::remove_file(&self.exe)
    }

    pub fn install(&self, local: Option<&Path>, op: &Operation) -> io::Result<()> {
        op.advance(if local.is_some() {
            Stage::Importing
        } else {
            Stage::Connecting
        })?;
        let total = locked_size(option_env!("MAGIKA_SIZE"))
            .ok_or_else(|| io::Error::other("此平台暂不支持 Magika"))?;
        let url = URL.ok_or_else(|| io::Error::other("此平台暂不支持 Magika"))?;
        let stage = tempfile::tempdir_in(self.exe.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let archive = stage.path().join("archive");
        if let Some(path) = local {
            if !path.is_file() {
                return Err(io::Error::other("请选择官方安装包"));
            }
            let mut source = File::open(path)?.take(MAX_PACKAGE + 1);
            if io::copy(&mut source, &mut File::create(&archive)?)? > MAX_PACKAGE {
                return Err(io::Error::other("安装包过大"));
            }
        } else {
            let mut curl = system("curl")?;
            crate::proxy::Client::CurlHttps.configure(&mut curl);
            let mut child = curl
                .args([
                    "-q",
                    "--fail",
                    "--silent",
                    "--location",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--connect-timeout",
                    "12",
                    "--max-time",
                    "180",
                    "--max-filesize",
                    &MAX_PACKAGE.to_string(),
                    "--write-out",
                    "%{http_code} %{http_connect}",
                    "--output",
                ])
                .arg(&archive)
                .arg(url)
                .stdout(Stdio::piped())
                .spawn()?;
            wait_for_download(&mut child, &archive, total, op)?;
        }
        op.advance(Stage::VerifyArchive)?;
        if archive.metadata()?.len() != total
            || !matches_digest(&archive, option_env!("MAGIKA_SHA256").unwrap_or_default())?
        {
            return Err(io::Error::other("请核对安装包的版本和平台"));
        }
        op.advance(Stage::Extract)?;
        // Extract only the pinned member to a new file, never paths supplied by the archive.
        let candidate = Self::new(stage.path());
        if !system("tar")?
            .arg("-xOf")
            .arg(&archive)
            .arg(option_env!("MAGIKA_MEMBER").unwrap_or_default())
            .stdout(File::create(&candidate.exe)?)
            .status()?
            .success()
        {
            return Err(io::Error::other("无法解压组件"));
        }
        op.advance(Stage::VerifyBinary)?;
        if candidate.status()? != Status::Ready {
            return Err(io::Error::other("组件校验失败"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&candidate.exe, fs::Permissions::from_mode(0o700))?;
        }
        let probe = command(&candidate.exe).arg("--version").output()?;
        let version = String::from_utf8_lossy(&probe.stdout);
        if !probe.status.success() || !version.split_whitespace().take(2).eq(["magika", VERSION]) {
            return Err(io::Error::other("Magika 版本或运行环境不匹配"));
        }
        op.advance(Stage::Activate)?;
        // Both paths are on the same volume. Keep a working installation until the last step.
        fs::rename(candidate.exe, &self.exe)
    }
}

struct Reader {
    exe: PathBuf,
    modified: std::time::SystemTime,
}

impl Identifier for Reader {
    fn cache_key(&self) -> Option<&'static str> {
        option_env!("MAGIKA_BINARY_SHA256")
    }

    fn identify(&self, files: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>> {
        // A scan may span many processes. Stop using a component replaced mid-scan.
        let meta = self.exe.symlink_metadata()?;
        if !meta.is_file()
            || Some(meta.len()) != locked_size(option_env!("MAGIKA_BINARY_SIZE"))
            || meta.modified()? != self.modified
        {
            return Err(io::Error::other("识别组件已变更"));
        }
        let output = command(&self.exe)
            .args(["--jsonl", "--no-dereference", "--"])
            .args(files)
            .output()?;
        let mut results = Vec::with_capacity(files.len());
        let protocol = || io::Error::other("Magika 返回的识别结果与文件不匹配");
        for line in output
            .stdout
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
        {
            let row: serde_json::Value = serde_json::from_slice(line)?;
            let file = files.get(results.len()).ok_or_else(protocol)?;
            if row["path"].as_str() != Some(file.to_string_lossy().as_ref()) {
                return Err(protocol());
            }
            let result = &row["result"];
            if result["status"].as_str().ok_or_else(protocol)? != "ok" {
                results.push(None);
                continue;
            }
            // Only the resolved output is authoritative. Never apply a raw model prediction.
            let extensions = result
                .pointer("/value/output/extensions")
                .and_then(|e| e.as_array())
                .ok_or_else(protocol)?
                .iter()
                .map(|e| e.as_str().map(String::from).ok_or_else(protocol))
                .collect::<io::Result<Vec<_>>>()?;
            results.push(Some(extensions));
        }
        // The CLI exits 1 if any individual input fails. Keep the other rows
        // only when we can account for every path and the exit status.
        if results.len() != files.len()
            || (!output.status.success()
                && (output.status.code() != Some(1) || !results.iter().any(Option::is_none)))
        {
            return Err(protocol());
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_timeouts_distinguish_no_data_from_a_stall() {
        assert!(Stage::Waiting.can_cancel());
        assert!(check_idle(0, Duration::from_secs(19)).is_ok());
        assert_eq!(
            check_idle(0, Duration::from_secs(20)).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(check_idle(100, Duration::from_secs(20)).is_ok());
        assert_eq!(
            check_idle(100, Duration::from_secs(30)).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn network_errors_distinguish_proxy_from_origin() {
        assert!(
            download_error(Some(22), "403 200")
                .to_string()
                .contains("下载源返回 HTTP 403")
        );
        assert!(
            download_error(Some(56), "000 407")
                .to_string()
                .contains("代理要求身份验证")
        );
        assert!(
            download_error(Some(97), "000 000")
                .to_string()
                .contains("代理")
        );
        assert!(download_error(Some(28), "").to_string().contains("超时"));
    }

    #[test]
    #[ignore = "downloads the official release twice; also run without proxy environment variables"]
    fn online_install_and_reinstall() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        for before in [Status::Absent, Status::Ready] {
            assert_eq!(app.status()?, before);
            let op = Operation::new(Stage::Connecting);
            let start = Instant::now();
            app.install(None, &op)?;
            assert_eq!(op.stage(), Stage::Activate);
            assert_eq!(app.status()?, Status::Ready);
            assert_eq!(fs::read_dir(root.path())?.count(), 1);
            eprintln!(
                "{before:?} -> Ready in {:.2}s",
                start.elapsed().as_secs_f64()
            );
        }
        Ok(())
    }

    #[test]
    fn startup_only_updates_existing_mismatched_installations() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        app.reconcile(|| panic!("fresh profiles must remain offline"))?;
        fs::write(&app.exe, "previous")?;
        assert!(app.reconcile(|| Err(io::Error::other("offline"))).is_err());
        assert_eq!(fs::read(&app.exe)?, b"previous");
        Ok(())
    }

    #[test]
    fn cancellation_stops_a_stalled_download_and_reaps_curl() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let archive = root.path().join("partial");
        fs::write(&archive, b"part")?;
        // Hold curl at its config prompt without making a network request.
        let mut child = system("curl")?
            .args(["-q", "--config", "-"])
            .stdin(Stdio::piped())
            .spawn()?;
        let op = Operation::new(Stage::Connecting);
        let observed = std::thread::scope(|scope| {
            let cancel = scope.spawn(|| {
                let start = Instant::now();
                while op.stage() == Stage::Connecting && start.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let stage = op.stage();
                op.cancel();
                stage
            });
            let result = wait_for_download(&mut child, &archive, 10, &op);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            cancel.join().unwrap()
        });
        assert!(matches!(
            observed,
            Stage::Downloading {
                received: 4,
                total: 10,
                ..
            }
        ));
        assert!(child.try_wait()?.is_some());
        assert!(op.advance(Stage::VerifyArchive).is_err());
        assert_eq!(op.stage(), Stage::Cancelling);
        Ok(())
    }

    #[test]
    fn cancellation_only_applies_before_verification() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        fs::write(&app.exe, "previous")?;
        let op = Operation::new(Stage::Connecting);
        op.cancel();
        assert_eq!(
            app.install(None, &op).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(fs::read(&app.exe)?, b"previous");
        assert_eq!(fs::read_dir(root.path())?.count(), 1);

        let op = Operation::new(Stage::Connecting);
        op.advance(Stage::VerifyArchive)?;
        op.cancel();
        assert_eq!(op.stage(), Stage::VerifyArchive);
        Ok(())
    }

    #[test]
    #[ignore = "downloads the official pinned Magika release"]
    fn online_upgrade() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        fs::write(&app.exe, "old")?;
        let op = Operation::new(Stage::Checking);
        app.reconcile(|| app.install(None, &op))?;
        assert_eq!(op.stage(), Stage::Activate);
        assert_eq!(app.status()?, Status::Ready);
        app.reconcile(|| panic!("matching installation must remain offline"))
    }

    #[test]
    fn absent_or_invalid_component_stays_offline_and_uses_builtin_recognition() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        let provider = app.clone();
        let service = crate::recognition::Service::new(move || provider.reader().ok());
        let input = root.path().join("photo.dat");
        image::RgbImage::new(5, 2)
            .save_with_format(&input, image::ImageFormat::Png)
            .unwrap();
        let check = || -> io::Result<()> {
            let report = service.start().identify(&[&input], &false.into())?;
            assert!(report.limited);
            assert_eq!(report.files[0].as_ref().unwrap().extensions, ["png"]);
            Ok(())
        };
        check()?;
        assert!(!app.exe.exists());
        fs::write(&app.exe, "wrong version")?;
        check()?;
        assert_eq!(fs::read(&app.exe)?, b"wrong version");
        Ok(())
    }

    #[test]
    fn invalid_import_never_replaces_an_installed_copy() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        assert_eq!(app.status()?, Status::Absent);
        fs::write(&app.exe, "previous")?;
        assert_eq!(app.status()?, Status::Mismatch);
        let bad = root.path().join("untrusted.zip");
        fs::write(&bad, "bad")?;
        let op = Operation::new(Stage::Importing);
        assert!(app.install(Some(&bad), &op).is_err());
        if URL.is_some() {
            assert_eq!(op.stage(), Stage::VerifyArchive);
        }
        assert_eq!(fs::read(&app.exe)?, b"previous");
        app.uninstall()?;
        assert_eq!(app.status()?, Status::Absent);
        Ok(())
    }

    #[test]
    #[ignore = "set MAGIKA_TEST_ARCHIVE to the pinned official package"]
    fn official_import_and_removal() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        let provider = app.clone();
        let service = crate::recognition::Service::new(move || provider.reader().ok());
        assert!(service.start().cache_key().is_none());
        let archive = std::env::var_os("MAGIKA_TEST_ARCHIVE").ok_or(io::ErrorKind::NotFound)?;
        let op = Operation::new(Stage::Importing);
        app.install(Some(Path::new(&archive)), &op)?;
        assert_eq!(op.stage(), Stage::Activate);
        assert_eq!(app.status()?, Status::Ready);
        app.reconcile(|| panic!("no download expected"))?;
        let album = tempfile::tempdir()?;
        let png = album.path().join("错 名.jpg");
        image::RgbImage::new(4, 2)
            .save_with_format(&png, image::ImageFormat::Png)
            .unwrap();
        let original = fs::read(&png)?;
        for index in 0..140 {
            fs::write(album.path().join(format!("copy{index}.png")), &original)?;
        }
        fs::write(album.path().join("plain"), &original)?;
        let scope = crate::library::repair::Scope::new(album.path(), root.path(), vec![])?;
        let mut pair = crate::library::Library::default()
            .refresh(album.path(), root.path(), &service, &false.into())?
            .items;
        assert!(pair.iter().all(|e| e.dimensions == Some((4, 2))));
        pair.truncate(2);
        pair[1].path = album.path().join("missing");
        let mixed = app.reader()?.identify(&[&pair[0].path, &pair[1].path])?;
        assert!(mixed[0].is_some() && mixed[1].is_none());
        let mut plan = scope.scan(None, true, &service, &false.into())?;
        assert!(!plan.limited);
        assert_eq!(plan.total, 142);
        assert_eq!(plan.rows.len(), 2);
        plan.apply(&scope, false);
        assert_eq!(plan.changed, 1);
        assert_eq!(fs::read(album.path().join("错 名.png"))?, original);
        let plain = album.path().join("plain");
        assert!(plain.exists());
        let started = service.start();
        assert!(started.cache_key().is_some());
        app.uninstall()?;
        let report = started.identify(&[&plain], &false.into())?;
        assert!(report.limited);
        assert_eq!(report.files[0].as_ref().unwrap().extensions, ["png"]);
        assert!(service.start().cache_key().is_none());
        assert_eq!(app.status()?, Status::Absent);
        Ok(())
    }
}
