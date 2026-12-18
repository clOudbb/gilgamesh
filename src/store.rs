use crate::core::{Account, Check, Queue, Remote, Secrets, Source};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Data {
    pub updates: crate::update::Preferences,
    pub folder: Option<PathBuf>,
    pub locals: Vec<PathBuf>,
    pub remotes: Vec<Remote>,
    pub selected: Option<u64>,
    pub settings: BTreeMap<String, BTreeMap<String, u32>>,
    pub queue: Queue,
    pub accounts: Vec<Account>,
    pub dark: Option<bool>,
}

impl Data {
    pub fn remote(&self) -> Option<&Remote> {
        self.selected
            .and_then(|id| self.remotes.iter().find(|r| r.id == id))
    }
    pub fn current_folder(&self) -> Option<&Path> {
        self.remote()
            .map(|r| r.plan.folder.as_path())
            .or(self.folder.as_deref())
    }
    pub fn parent(&self) -> Option<&Path> {
        self.remote()
            .and_then(|r| r.plan.folder.parent())
            .or(self.folder.as_deref())
    }
    pub fn select_local(&mut self, path: PathBuf) {
        if !self.locals.contains(&path) {
            self.locals.push(path.clone())
        }
        self.folder = Some(path);
        self.selected = None;
    }
    pub fn numbers(&self, engine: &str) -> BTreeMap<String, u32> {
        self.settings.get(engine).cloned().unwrap_or_default()
    }
}

pub struct Store {
    _lock: File,
    pub root: PathBuf,
    pub data: Data,
}

impl Store {
    pub fn open(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let mut data: Data = match fs::read(root.join("state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e),
        };
        data.queue.recover();
        if data.remote().is_none() {
            data.selected = None;
            if let Some(path) = data.folder.clone() {
                data.select_local(path)
            }
        }
        Ok(Self {
            root,
            data,
            _lock: lock,
        })
    }

    pub fn enqueue(
        &mut self,
        mut plan: crate::core::Plan,
        urls: Vec<url::Url>,
        vault: &dyn Secrets,
    ) -> Check<()> {
        let first = urls.first().ok_or("请填写链接")?;
        if plan.name.is_empty() {
            plan.name = first
                .host_str()
                .unwrap_or("Download")
                .trim_start_matches("www.")
                .into();
            if let Some(part) = first
                .path_segments()
                .and_then(|mut p| p.rfind(|s| !s.is_empty()))
            {
                plan.name.push_str(" · ");
                plan.name.extend(part.chars().take(32));
            }
        }
        let prefix = plan
            .name
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .take(40)
            .collect::<String>();
        // Allocate a unique, initially empty directory, never merge with existing files.
        let dir = tempfile::Builder::new()
            .prefix(&format!("{prefix}-"))
            .tempdir_in(&plan.folder)
            .map_err(|_| "无法创建资源库子目录，请检查保存位置和写入权限")?;
        plan.folder = dir.path().to_owned();
        plan.options.numbers = self.data.numbers(&plan.engine);
        let before = self.data.queue.clone();
        self.data.queue.submit(plan.clone(), urls, vault)?;
        let tasks = &self.data.queue.tasks[before.tasks.len()..];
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
        let previous = self.data.selected.replace(id);
        self.data.remotes.push(Remote { id, plan, sources });
        if self.save().is_err() {
            for t in &self.data.queue.tasks[before.tasks.len()..] {
                if let Some(key) = &t.url_key {
                    let _ = vault.forget(key);
                }
            }
            self.data.selected = previous;
            self.data.remotes.pop();
            self.data.queue = before;
            return Err("无法保存队列，任务未提交，请检查空间和写入权限");
        }
        let _ = dir.keep();
        Ok(())
    }

    pub fn sync(&mut self) -> Check<()> {
        let remote = self.data.remote().ok_or("本地库只能刷新文件夹")?.clone();
        if !remote.plan.folder.is_dir() || remote.plan.folder.is_symlink() {
            return Err("远端库的本地目录不可用，请先恢复目录");
        }
        if let Some(account) = &remote.plan.account
            && !self.data.accounts.iter().any(|a| a.key == account.key)
        {
            return Err("资源库关联的授权已移除，请重新添加下载");
        }
        let before = self.data.queue.clone();
        self.data
            .queue
            .sync(&remote, self.data.numbers(&remote.plan.engine))?;
        if self.save().is_err() {
            self.data.queue = before;
            return Err("无法保存队列，未开始同步");
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u64, vault: &dyn Secrets) -> Check<()> {
        let before = self.data.queue.clone();
        if self.data.queue.remove(id) {
            if self.save().is_err() {
                self.data.queue = before;
                return Err("无法保存，任务记录已保留");
            }
            if let Some(key) = before
                .tasks
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.url_key.as_deref())
                && !self
                    .data
                    .remotes
                    .iter()
                    .flat_map(|r| &r.sources)
                    .any(|s| s.url_key.as_deref() == Some(key))
                && !self
                    .data
                    .queue
                    .tasks
                    .iter()
                    .any(|t| t.url_key.as_deref() == Some(key))
            {
                vault.forget(key)?
            }
        }
        Ok(())
    }
    pub fn save(&self) -> io::Result<()> {
        let file = NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(&file, &self.data)?;
        file.as_file().sync_all()?;
        file.persist(self.root.join("state.json"))?;
        Ok(())
    }
}
pub struct Vault;
impl Vault {
    fn entry(id: &str) -> Check<keyring::Entry> {
        keyring::Entry::new("app.gilgamesh.desktop", id).map_err(|_| "系统凭据存储不可用")
    }
}
impl Secrets for Vault {
    fn load(&self, id: &str) -> Check<String> {
        Self::entry(id)?
            .get_password()
            .map_err(|_| "无法读取授权或私密链接，请更新账号或重新提交链接")
    }
    fn save(&self, id: &str, value: &str) -> Check<()> {
        Self::entry(id)?
            .set_password(value)
            .map_err(|_| "系统凭据存储写入失败，请检查授权长度和访问权限")
    }
    fn forget(&self, id: &str) -> Check<()> {
        match Self::entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            _ => Err("无法移除系统凭据，请检查访问权限"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Options, Plan, parse_url};
    use std::cell::RefCell;
    struct Memory(RefCell<std::collections::HashMap<String, String>>);
    impl Secrets for Memory {
        fn load(&self, id: &str) -> Check<String> {
            self.0.borrow().get(id).cloned().ok_or("missing")
        }
        fn save(&self, id: &str, value: &str) -> Check<()> {
            self.0.borrow_mut().insert(id.into(), value.into());
            Ok(())
        }
        fn forget(&self, id: &str) -> Check<()> {
            self.0.borrow_mut().remove(id);
            Ok(())
        }
    }
    #[test]
    fn secret_url_snapshot_and_write_failure_are_isolated() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path().into()).unwrap();
        let p = Plan {
            engine: "fixture".into(),
            revision: 1,
            name: "".into(),
            folder: dir.path().into(),
            options: Options::default(),
            account: None,
        };
        let links = vec![parse_url("https://example.test/p?key=very-secret").unwrap()];
        db.enqueue(p.clone(), links.clone(), &vault).unwrap();
        let state = dir.path().join("state.json");
        assert!(!fs::read_to_string(&state).unwrap().contains("very-secret"));
        fs::rename(&state, dir.path().join("before")).unwrap();
        fs::create_dir(&state).unwrap();
        assert!(db.enqueue(p, links, &vault).is_err());
        assert!(db.remove(1, &vault).is_err());
        assert_eq!(db.data.queue.tasks.len(), 1);
        assert_eq!(vault.0.borrow().len(), 1);
    }
    #[test]
    fn remote_survives_history_cleanup_and_sync_reuses_conditions_with_current_limits() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("db");
        fs::create_dir(&state).unwrap();
        let local = dir.path().join("local");
        fs::create_dir(&local).unwrap();
        fs::write(
            state.join("state.json"),
            serde_json::json!({"folder":local}).to_string(),
        )
        .unwrap();
        let mut db = Store::open(state.clone()).unwrap();
        assert_eq!(db.data.locals, vec![local.clone()]);
        assert!(db.sync().is_err());
        assert!(db.data.queue.tasks.is_empty());
        let mut plan = Plan {
            folder: local.clone(),
            engine: "fixture".into(),
            revision: 1,
            name: "Album".into(),
            account: None,
            options: Options {
                fresh: true,
                author: Some([("types".to_owned(), "png".to_owned())].into()),
                ..Default::default()
            },
        };
        let links = vec![
            parse_url("https://example.org/test?key=private").unwrap(),
            parse_url("https://example.org/two").unwrap(),
        ];
        db.data
            .settings
            .insert("fixture".into(), [("limit".to_owned(), 5)].into());
        db.enqueue(plan.clone(), links.clone(), &vault).unwrap();
        let path = db.data.current_folder().unwrap().to_path_buf();
        assert_eq!(path.parent(), Some(local.as_path()));
        assert!(db.sync().is_err());
        let key = db.data.queue.tasks[0].url_key.clone().unwrap();
        assert_eq!(db.data.queue.tasks[0].plan.options.numbers["limit"], 5);
        db.remove(1, &vault).unwrap();
        db.remove(2, &vault).unwrap();
        drop(db);

        let mut db = Store::open(state.clone()).unwrap();
        assert!(db.data.queue.tasks.is_empty());
        assert_eq!(db.data.current_folder(), Some(path.as_path()));
        db.data
            .settings
            .insert("fixture".into(), [("limit".to_owned(), 3)].into());
        db.sync().unwrap();
        assert_eq!(db.data.queue.tasks.len(), 2);
        let sync = &db.data.queue.tasks[0];
        assert_eq!(sync.plan.folder, path);
        assert_eq!(sync.url_key.as_ref(), Some(&key));
        assert_eq!(vault.load(&key).unwrap(), links[0].as_str());
        assert_eq!(sync.plan.options.author, plan.options.author);
        assert_eq!(sync.plan.options.numbers["limit"], 3);
        assert!(!sync.plan.options.fresh);
        assert!(
            !fs::read_to_string(state.join("state.json"))
                .unwrap()
                .contains("private")
        );
        plan.options.author = None;
        db.enqueue(plan, links, &vault).unwrap();
        assert_ne!(db.data.current_folder(), Some(path.as_path()));
        db.data.select_local(local.clone());
        assert_eq!(db.data.locals, vec![local]);
        assert!(db.sync().is_err());
    }

    #[test]
    fn upgrading_preserves_queue_and_library_when_update_settings_are_missing() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let mut db = Store::open(root.clone()).unwrap();
        db.enqueue(
            Plan {
                engine: "fixture".into(),
                revision: 1,
                name: "queued".into(),
                folder: dir.path().into(),
                options: Options::default(),
                account: None,
            },
            vec![parse_url("https://example.org/item").unwrap()],
            &vault,
        )
        .unwrap();
        let mut legacy = serde_json::to_value(&db.data).unwrap();
        legacy.as_object_mut().unwrap().remove("updates");
        drop(db);
        fs::write(
            root.join("state.json"),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();
        let mut db = Store::open(root.clone()).unwrap();
        assert!(db.data.updates.automatic);
        db.data.updates.automatic = false;
        db.save().unwrap();
        drop(db);
        let mut db = Store::open(root).unwrap();
        assert!(!db.data.updates.automatic);
        assert_eq!(db.data.remote().unwrap().sources.len(), 1);
        assert_eq!(db.data.queue.begin().unwrap().id, 1);
    }

    #[test]
    fn restore_the_selected_directory_without_losing_a_corrupt_snapshot() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("图集");
        let path = d.path().join("state.json");
        {
            let mut db = Store::open(d.path().into()).unwrap();
            assert!(Store::open(d.path().into()).is_err());
            db.data.folder = Some(folder.clone());
            db.save().unwrap();
        }
        assert_eq!(
            Store::open(d.path().into()).unwrap().data.folder,
            Some(folder)
        );
        fs::write(&path, b"{").unwrap();
        assert!(Store::open(d.path().into()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{");
    }
}
