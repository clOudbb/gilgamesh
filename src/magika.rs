use crate::library::{Entry, repair::Identifier};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

    pub fn reader(&self) -> io::Result<impl Identifier + use<>> {
        if self.status()? != Status::Ready {
            return Err(io::Error::other("请在设置中安装或修复识别组件"));
        }
        Ok(Reader(self.exe.clone()))
    }

    pub fn uninstall(&self) -> io::Result<()> {
        fs::remove_file(&self.exe)
    }

    pub fn install(&self, local: Option<&Path>) -> io::Result<()> {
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
        } else if !system("curl")?
            .args([
                "-q",
                "--fail",
                "--silent",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-time",
                "180",
                "--max-filesize",
                &MAX_PACKAGE.to_string(),
                "--output",
            ])
            .arg(&archive)
            .arg(url)
            .status()?
            .success()
        {
            return Err(io::Error::other("下载失败，请重试或导入官方安装包"));
        }
        if !matches_digest(&archive, option_env!("MAGIKA_SHA256").unwrap_or_default())? {
            return Err(io::Error::other("安装包校验失败，请核对版本和平台"));
        }
        // Extract only the pinned member to a new file, never paths supplied by the archive.
        let candidate = Self::new(stage.path());
        if !system("tar")?
            .arg("-xOf")
            .arg(&archive)
            .arg(option_env!("MAGIKA_MEMBER").unwrap_or_default())
            .stdout(File::create(&candidate.exe)?)
            .status()?
            .success()
            || candidate.status()? != Status::Ready
        {
            return Err(io::Error::other("组件解包或校验失败"));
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
        // Both paths are on the same volume. Keep a working installation until the last step.
        fs::rename(candidate.exe, &self.exe)
    }
}

struct Reader(PathBuf);

impl Identifier for Reader {
    fn identify(&self, files: &[Entry]) -> io::Result<Vec<Option<Vec<String>>>> {
        let output = command(&self.0)
            .args(["--jsonl", "--no-dereference", "--"])
            .args(files.iter().map(|f| &f.path))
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
            if row["path"].as_str() != Some(file.path.to_string_lossy().as_ref()) {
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
    #[ignore = "downloads the official pinned Magika release"]
    fn online_upgrade() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let app = Magika::new(root.path());
        fs::write(&app.exe, "old")?;
        app.reconcile(|| app.install(None))?;
        assert_eq!(app.status()?, Status::Ready);
        app.reconcile(|| panic!("matching installation must remain offline"))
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
        assert!(app.install(Some(&bad)).is_err());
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
        let archive = std::env::var_os("MAGIKA_TEST_ARCHIVE").ok_or(io::ErrorKind::NotFound)?;
        app.install(Some(Path::new(&archive)))?;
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
        let mut pair = crate::library::scan(album.path())?.items;
        pair.truncate(2);
        pair[1].path = album.path().join("missing");
        let mixed = app.reader()?.identify(&pair)?;
        assert!(mixed[0].is_some() && mixed[1].is_none());
        let mut plan = scope.scan(None, true, &app.reader()?, &false.into())?;
        assert_eq!(plan.total, 142);
        assert_eq!(plan.rows.len(), 2);
        plan.apply(&scope, false);
        assert_eq!(plan.changed, 1);
        assert_eq!(fs::read(album.path().join("错 名.png"))?, original);
        assert!(album.path().join("plain").exists());
        app.uninstall()?;
        assert_eq!(app.status()?, Status::Absent);
        Ok(())
    }
}
