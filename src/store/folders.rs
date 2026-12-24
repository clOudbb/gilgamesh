use super::{Data, Store};
use crate::{
    core::{Check, Plan, Remote, Secrets, Source, State},
    library,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub enum LibraryKey {
    Local(PathBuf),
    Remote(u64),
}

#[derive(Debug, PartialEq)]
pub struct FolderStamp {
    pub linked: Option<LibraryKey>,
    path: PathBuf,
    resolved: PathBuf,
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

pub enum Enqueue {
    Queued(Option<&'static str>),
    Conflict(FolderConflict),
}

pub struct FolderConflict {
    pub path: PathBuf,
    pub replace: Check<FolderStamp>,
}

impl Data {
    pub fn library_path(&self, key: &LibraryKey) -> Check<&Path> {
        match key {
            LibraryKey::Local(path) => self
                .locals
                .iter()
                .find(|p| *p == path)
                .map(PathBuf::as_path),
            LibraryKey::Remote(id) => self
                .remotes
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.plan.folder.as_path()),
        }
        .ok_or("该库已被移除")
    }

    pub(super) fn uses_link(&self, key: &str) -> bool {
        self.remotes
            .iter()
            .flat_map(|r| &r.sources)
            .any(|s| s.url_key.as_deref() == Some(key))
            || self
                .queue
                .tasks
                .iter()
                .any(|t| t.url_key.as_deref() == Some(key))
    }

    fn detach(&mut self, key: &LibraryKey) -> Vec<String> {
        let mut keys = Vec::new();
        match key {
            LibraryKey::Local(path) => {
                self.locals.retain(|p| p != path);
                if self.folder.as_ref() == Some(path) {
                    self.folder = self.locals.first().cloned();
                }
            }
            LibraryKey::Remote(id) => {
                self.remotes.retain(|r| {
                    if r.id != *id {
                        return true;
                    }
                    keys.extend(r.sources.iter().filter_map(|s| s.url_key.clone()));
                    false
                });
                if self.selected == Some(*id) {
                    self.selected = self.remotes.last().map(|r| r.id);
                }
            }
        }
        if self.selected.is_none() && self.folder.is_none() {
            self.selected = self.remotes.last().map(|r| r.id);
        }
        keys
    }
}

fn download_name(name: &str, first: &Url) -> Check<String> {
    let mut name = name.trim().to_owned();
    if name.is_empty() {
        name = first
            .host_str()
            .unwrap_or("Download")
            .trim_start_matches("www.")
            .replace([':', '[', ']'], "_");
        if let Some(part) = first
            .path_segments()
            .and_then(|mut p| p.rfind(|s| !s.is_empty()))
        {
            name.push_str(" · ");
            name.extend(
                part.chars()
                    .take(32)
                    .map(|c| if invalid_char(c) { '_' } else { c }),
            );
        }
        name.truncate(name.trim_end_matches(['.', ' ']).len());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().any(invalid_char)
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
        })
    {
        return Err("请使用有效的文件夹名称，不含路径或特殊字符");
    }
    Ok(name)
}

fn invalid_char(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

impl Store {
    pub fn repair_scope(&self, key: &LibraryKey) -> Check<library::repair::Scope> {
        let root = self.data.library_path(key)?;
        let base = root.canonicalize().map_err(|_| "无法访问库目录")?;
        let excluded: Vec<_> = self
            .data
            .locals
            .iter()
            .chain(self.data.remotes.iter().map(|r| &r.plan.folder))
            .map(|path| resolved(path))
            .filter(|path| path != &base && path.starts_with(&base))
            .collect();
        if self.data.queue.tasks.iter().any(|task| {
            if task.state != State::Queued && !task.state.live() {
                return false;
            }
            let folder = resolved(&task.plan.folder);
            base.starts_with(&folder)
                || (folder.starts_with(&base)
                    && !excluded.iter().any(|child| folder.starts_with(child)))
        }) {
            return Err("此库有排队或运行中的下载，请先停止任务再校准");
        }
        library::repair::Scope::new(root, &self.root, excluded)
            .map_err(|_| "无法校准此库，请检查目录权限和位置")
    }

    // Capture the folder shown in the dialog. Check identity and ownership again on confirmation.
    pub fn folder_stamp(&self, path: &Path, except: Option<&LibraryKey>) -> Check<FolderStamp> {
        let meta = fs::symlink_metadata(path).map_err(|_| "无法访问文件夹，请检查路径和权限")?;
        if !meta.is_dir() || meta.is_symlink() {
            return Err("目标是文件或符号链接，不能删除或覆盖");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("不能删除或覆盖目录联接");
            }
        }
        let target = path
            .canonicalize()
            .map_err(|_| "无法确认文件夹的实际位置")?;
        let private = self
            .root
            .canonicalize()
            .map_err(|_| "无法确认应用数据目录")?;
        if !path.is_absolute()
            || target.parent().is_none()
            || target.starts_with(&private)
            || private.starts_with(&target)
            || directories::BaseDirs::new()
                .is_some_and(|dirs| resolved(dirs.home_dir()).starts_with(&target))
        {
            return Err("不能删除或覆盖根目录、个人主目录或应用数据目录");
        }
        let contains = |p: &Path| p.starts_with(path) || resolved(p).starts_with(&target);
        // A confirmed replacement may reuse one library's exact folder, never
        // a parent of other libraries. Deletion only exempts the library being removed.
        let mut linked = None;
        let libraries = self
            .data
            .locals
            .iter()
            .map(|p| (p, LibraryKey::Local(p.clone())))
            .chain(
                self.data
                    .remotes
                    .iter()
                    .map(|r| (&r.plan.folder, LibraryKey::Remote(r.id))),
            );
        for (folder, key) in libraries {
            if Some(&key) == except || !contains(folder) {
                continue;
            }
            if except.is_some() || linked.is_some() || resolved(folder) != target {
                return Err("此目录还关联其他库，请先移除相应关联或改名");
            }
            linked = Some(key);
        }
        if self.data.queue.tasks.iter().any(|t| {
            (t.state == State::Queued || t.state.live())
                && (contains(&t.plan.folder) || target.starts_with(resolved(&t.plan.folder)))
        }) {
            return Err("此目录有排队或运行中的任务，请先停止任务");
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(FolderStamp {
            linked,
            path: path.to_owned(),
            resolved: target,
            created: meta.created().ok(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
        })
    }

    fn trash_confirmed(
        &self,
        path: &Path,
        key: Option<&LibraryKey>,
        stamp: &FolderStamp,
    ) -> Check<()> {
        if &self.folder_stamp(path, key)? != stamp {
            return Err("文件夹已变化，请重新确认");
        }
        library::trash_path(path).map_err(|_| "无法移至废纸篓或回收站，操作已取消")
    }

    pub fn remove_library(
        &mut self,
        key: &LibraryKey,
        delete: Option<&FolderStamp>,
        vault: &dyn Secrets,
    ) -> Check<()> {
        let path = self.data.library_path(key)?;
        let mut next = self.data.clone();
        let keys = next.detach(key);
        let state = self.snapshot(&next).map_err(|_| "无法保存，已保留资源库")?;
        if let Some(stamp) = delete {
            self.trash_confirmed(path, Some(key), stamp)?;
        }
        state.persist(self.root.join("state.json")).map_err(|_| {
            if delete.is_some() {
                "文件夹已移至废纸篓或回收站，未能保存关联变更"
            } else {
                "无法保存，已保留资源库"
            }
        })?;
        self.data = next;
        self.cleanup_links(keys, vault)
    }

    fn cleanup_links(&self, keys: Vec<String>, vault: &dyn Secrets) -> Check<()> {
        let mut result = Ok(());
        for k in keys {
            if !self.data.uses_link(&k) && vault.forget(&k).is_err() {
                result = Err("未能清理系统凭据中已不再使用的私密链接");
            }
        }
        result
    }

    pub fn enqueue(
        &mut self,
        mut plan: Plan,
        urls: Vec<Url>,
        vault: &dyn Secrets,
        replace: Option<&FolderStamp>,
        tags: Vec<String>,
    ) -> Check<Enqueue> {
        plan.name = download_name(&plan.name, urls.first().ok_or("请填写链接")?)?;
        let path = plan.folder.join(&plan.name);
        if replace.is_none() {
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    return Ok(Enqueue::Conflict(FolderConflict {
                        replace: self.folder_stamp(&path, None),
                        path,
                    }));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if self.data.remotes.iter().any(|r| r.plan.folder == path) {
                        return Ok(Enqueue::Conflict(FolderConflict {
                            path,
                            replace: Err("此名称已关联远端库，但目录不可用。请改名或先解除关联。"),
                        }));
                    }
                }
                Err(_) => return Err("无法检查目标目录，请确认保存位置和权限"),
            }
        }
        plan.folder = path.clone();
        plan.options.numbers = self.data.numbers(&plan.engine);
        let mut next = self.data.clone();
        let keys = match replace.and_then(|stamp| stamp.linked.as_ref()) {
            Some(key @ LibraryKey::Remote(_)) => next.detach(key),
            _ => Vec::new(),
        };
        next.queue.submit(plan.clone(), urls, vault)?;
        next.remember_tags(tags);
        let tasks = &next.queue.tasks[self.data.queue.tasks.len()..];
        let id = tasks[0].batch;
        let sources = tasks
            .iter()
            .map(|t| Source {
                url: t.url.clone(),
                url_key: t.url_key.clone(),
            })
            .collect();
        plan.options.numbers.clear();
        plan.options.fresh = false;
        next.selected = Some(id);
        next.remotes.push(Remote { id, plan, sources });
        // Prepare credentials and JSON before touching a confirmed folder. Never merge into
        // a directory that appeared between checking the name and creating the destination.
        let commit = || -> Check<()> {
            let state = self
                .snapshot(&next)
                .map_err(|_| "无法保存队列，请检查空间和权限")?;
            if let Some(stamp) = replace {
                self.trash_confirmed(&path, None, stamp)?;
            }
            fs::create_dir(&path).map_err(|e| {
                if replace.is_some() {
                    "原目录已移至废纸篓或回收站，无法创建新目录"
                } else if e.kind() == io::ErrorKind::AlreadyExists {
                    "出现同名文件夹，未覆盖，请重新加入队列"
                } else {
                    "无法创建资源库子目录，请检查名称和写入权限"
                }
            })?;
            if state.persist(self.root.join("state.json")).is_err() {
                let _ = fs::remove_dir(&path);
                return Err(if replace.is_some() {
                    "原目录已移至废纸篓或回收站，未能保存队列"
                } else {
                    "无法保存队列，任务未提交，请检查空间和写入权限"
                });
            }
            Ok(())
        };
        if let Err(e) = commit() {
            for k in tasks.iter().filter_map(|t| t.url_key.as_deref()) {
                let _ = vault.forget(k);
            }
            return Err(e);
        }
        self.data = next;
        Ok(Enqueue::Queued(self.cleanup_links(keys, vault).err()))
    }
}
