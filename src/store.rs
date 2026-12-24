mod folders;
pub use folders::{Enqueue, FolderConflict, FolderStamp, LibraryKey};

use crate::core::{Account, Check, Queue, Remote, Secrets};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Serialize, Deserialize, Default)]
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
    pub recent_tags: Vec<String>,
    pub repair_root_only: bool,
    pub preview_mode: crate::library::PreviewMode,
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
    fn remember_tags(&mut self, tags: Vec<String>) {
        for tag in tags {
            self.recent_tags.retain(|item| item != &tag);
            self.recent_tags.insert(0, tag);
            self.recent_tags.truncate(10);
        }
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
                && !self.data.uses_link(key)
            {
                vault.forget(key)?
            }
        }
        Ok(())
    }
    fn snapshot(&self, data: &Data) -> io::Result<NamedTempFile> {
        let path = self.root.join("state.json");
        if path.try_exists()? && !path.is_file() {
            return Err(io::Error::other("Invalid state file"));
        }
        let file = NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(&file, data)?;
        file.as_file().sync_all()?;
        Ok(file)
    }

    pub fn save(&self) -> io::Result<()> {
        self.snapshot(&self.data)?
            .persist(self.root.join("state.json"))?;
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
    fn download(parent: &Path, name: &str) -> Plan {
        Plan {
            engine: "fixture".into(),
            revision: 1,
            name: name.into(),
            folder: parent.into(),
            options: Options::default(),
            account: None,
        }
    }

    #[test]
    fn repair_scope_respects_active_tasks_and_persists_the_scan_preference() {
        use crate::core::State;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state");
        let mut db = Store::open(root.clone()).unwrap();
        assert!(!db.data.repair_root_only);
        db.data.repair_root_only = true;
        db.data.select_local(dir.path().into());
        db.enqueue(
            download(dir.path(), "Album"),
            vec![parse_url("https://example.test/a").unwrap()],
            &Memory(RefCell::default()),
            None,
            vec![],
        )
        .unwrap();
        let key = LibraryKey::Remote(db.data.selected.unwrap());
        for state in [State::Queued, State::Running, State::Stopping] {
            db.data.queue.tasks[0].state = state;
            assert!(db.repair_scope(&key).is_err());
            assert!(
                db.repair_scope(&LibraryKey::Local(dir.path().into()))
                    .is_ok()
            );
        }
        db.data.queue.tasks[0].state = State::Ended;
        assert!(db.repair_scope(&key).is_ok());
        db.save().unwrap();
        drop(db);
        assert!(Store::open(root).unwrap().data.repair_root_only);
    }

    #[test]
    fn recent_tags_are_unique_ordered_and_saved_only_with_accepted_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state");
        let mut db = Store::open(root.clone()).unwrap();
        let vault = Memory(RefCell::default());
        let mut submit = |name, tags| {
            db.enqueue(
                download(dir.path(), name),
                vec![parse_url("https://example.test/artist").unwrap()],
                &vault,
                None,
                tags,
            )
        };
        assert!(matches!(
            submit("first", (1..=11).map(|i| i.to_string()).collect()),
            Ok(Enqueue::Queued(None))
        ));
        assert!(matches!(
            submit("second", vec!["2".into(), "海".into(), "2".into()]),
            Ok(Enqueue::Queued(None))
        ));
        assert!(matches!(
            submit("second", vec!["cancelled".into()]),
            Ok(Enqueue::Conflict(_))
        ));
        let expected = ["2", "海", "11", "10", "9", "8", "7", "6", "5", "4"];
        assert_eq!(db.data.recent_tags, expected);
        drop(db);
        assert_eq!(Store::open(root).unwrap().data.recent_tags, expected);
    }

    #[test]
    fn removing_local_and_remote_links_preserves_files_and_queue_across_restart() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state");
        let mut db = Store::open(root.clone()).unwrap();
        let local = dir.path().join("Pictures");
        fs::create_dir(&local).unwrap();
        fs::write(local.join("original"), "local").unwrap();
        db.data.select_local(local.clone());
        let url = parse_url("https://example.test/photo?key=private").unwrap();
        assert!(matches!(
            db.enqueue(
                download(&local, "Album"),
                vec![url.clone()],
                &vault,
                None,
                vec![]
            ),
            Ok(Enqueue::Queued(None))
        ));
        let remote = local.join("Album");
        fs::write(remote.join("original"), "remote").unwrap();
        let key = LibraryKey::Remote(db.data.selected.unwrap());
        let secret = db.data.queue.tasks[0].url_key.clone().unwrap();
        assert!(db.folder_stamp(&remote, Some(&key)).is_err());
        db.remove_library(&key, None, &vault).unwrap();
        assert_eq!(db.data.current_folder(), Some(local.as_path()));
        drop(db);

        let mut db = Store::open(root.clone()).unwrap();
        assert!(db.data.remotes.is_empty());
        assert_eq!(vault.load(&secret).unwrap(), url.as_str());
        assert_eq!(db.data.queue.tasks.len(), 1);
        db.remove(1, &vault).unwrap();
        assert!(vault.load(&secret).is_err());
        db.remove_library(&LibraryKey::Local(local.clone()), None, &vault)
            .unwrap();
        drop(db);

        let db = Store::open(root).unwrap();
        assert!(db.data.current_folder().is_none());
        assert!(db.data.locals.is_empty());
        assert_eq!(fs::read(local.join("original")).unwrap(), b"local");
        assert_eq!(fs::read(remote.join("original")).unwrap(), b"remote");
    }

    #[test]
    fn explicit_and_generated_names_require_confirmation_before_any_changes() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path().join("state")).unwrap();
        let urls = vec![parse_url("https://www.example.test/photo?key=private").unwrap()];
        for (input, name) in [(" Album ", "Album"), ("", "example.test · photo")] {
            let plan = download(dir.path(), input);
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("old"), b"original").unwrap();
            let Enqueue::Conflict(conflict) = db
                .enqueue(plan.clone(), urls.clone(), &vault, None, vec![])
                .unwrap()
            else {
                panic!("queued without confirmation")
            };
            assert_eq!(conflict.path, path);
            let stamp = conflict.replace.unwrap();
            assert!(!db.root.join("state.json").exists());
            assert!(vault.0.borrow().is_empty());
            assert_eq!(fs::read(path.join("old")).unwrap(), b"original");
            fs::rename(&path, dir.path().join(format!("{name}-saved"))).unwrap();
            fs::create_dir(&path).unwrap();
            fs::write(path.join("new"), b"new").unwrap();
            assert!(
                db.enqueue(plan, urls.clone(), &vault, Some(&stamp), vec![])
                    .is_err()
            );
            assert_eq!(fs::read(path.join("new")).unwrap(), b"new");
            assert!(db.data.queue.tasks.is_empty());
            assert!(db.data.remotes.is_empty());
            assert!(vault.0.borrow().is_empty());
        }
        assert!(matches!(
            db.enqueue(download(dir.path(), "Renamed"), urls, &vault, None, vec![]),
            Ok(Enqueue::Queued(None))
        ));
        assert!(dir.path().join("Renamed").is_dir());
    }

    #[test]
    fn protected_targets_and_failed_saves_keep_the_original_folder() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path().join("state")).unwrap();
        let urls = vec![parse_url("https://example.test/photo").unwrap()];
        for name in ["..", "../outside", "a/b", "a\\b", "CON.txt"] {
            assert!(
                db.enqueue(
                    download(dir.path(), name),
                    urls.clone(),
                    &vault,
                    None,
                    vec![]
                )
                .is_err()
            );
        }
        let local = dir.path().join("local");
        let inner = local.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let file = local.join("photo");
        fs::write(&file, "original").unwrap();
        assert!(db.folder_stamp(&file, None).is_err());
        assert!(db.folder_stamp(&db.root, None).is_err());
        assert!(db.folder_stamp(dir.path(), None).is_err());
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(&local, &alias).unwrap();
            assert!(db.folder_stamp(&alias, None).is_err());
        }
        db.data.select_local(local.clone());
        let key = LibraryKey::Local(local.clone());
        let stamp = db.folder_stamp(&local, Some(&key)).unwrap();
        db.data.select_local(inner.clone());
        assert!(db.remove_library(&key, Some(&stamp), &vault).is_err());
        assert!(db.folder_stamp(&local, None).is_err());
        db.remove_library(&LibraryKey::Local(inner), None, &vault)
            .unwrap();
        fs::rename(db.root.join("state.json"), db.root.join("saved")).unwrap();
        fs::create_dir(db.root.join("state.json")).unwrap();
        assert!(db.remove_library(&key, Some(&stamp), &vault).is_err());
        assert_eq!(db.data.current_folder(), Some(local.as_path()));
        assert_eq!(fs::read(file).unwrap(), b"original");
    }

    #[test]
    #[ignore = "moves only newly created disposable test folders to the system trash"]
    fn confirmed_replacement_and_checked_deletion_move_whole_folders_to_trash() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path().join("state")).unwrap();
        let urls = vec![parse_url("https://example.test/photo?key=private").unwrap()];
        let plan = download(dir.path(), "Gilgamesh-test-remote");
        let target = plan.folder.join(&plan.name);
        assert!(matches!(
            db.enqueue(plan.clone(), urls.clone(), &vault, None, vec![]),
            Ok(Enqueue::Queued(None))
        ));
        fs::write(target.join("old"), b"old").unwrap();
        db.remove(1, &vault).unwrap();
        let Enqueue::Conflict(conflict) = db
            .enqueue(plan.clone(), urls.clone(), &vault, None, vec![])
            .unwrap()
        else {
            panic!("missing overwrite confirmation")
        };
        let stamp = conflict.replace.unwrap();
        assert_eq!(stamp.linked, Some(LibraryKey::Remote(1)));
        assert!(matches!(
            db.enqueue(plan, urls, &vault, Some(&stamp), vec![]),
            Ok(Enqueue::Queued(None))
        ));
        assert!(target.is_dir());
        assert!(!target.join("old").exists());
        assert_eq!(db.data.remotes.len(), 1);
        assert_eq!(vault.0.borrow().len(), 1);
        let id = db.data.selected.unwrap();
        db.remove(id, &vault).unwrap();
        let local = dir.path().join("Gilgamesh-test-local");
        fs::create_dir(&local).unwrap();
        db.data.select_local(local.clone());
        for key in [LibraryKey::Local(local), LibraryKey::Remote(id)] {
            let path = db.data.library_path(&key).unwrap().to_owned();
            fs::create_dir(path.join("nested")).unwrap();
            fs::write(path.join("nested/extra"), "unindexed").unwrap();
            let stamp = db.folder_stamp(&path, Some(&key)).unwrap();
            db.remove_library(&key, Some(&stamp), &vault).unwrap();
            assert!(!path.exists());
        }
        assert!(db.data.current_folder().is_none());
        assert!(vault.0.borrow().is_empty());
    }

    #[test]
    fn secret_url_snapshot_and_write_failure_are_isolated() {
        let vault = Memory(RefCell::default());
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path().into()).unwrap();
        let mut p = Plan {
            engine: "fixture".into(),
            revision: 1,
            name: "".into(),
            folder: dir.path().into(),
            options: Options::default(),
            account: None,
        };
        let links = vec![parse_url("https://example.test/p?key=very-secret").unwrap()];
        assert!(matches!(
            db.enqueue(p.clone(), links.clone(), &vault, None, vec![])
                .unwrap(),
            Enqueue::Queued(None)
        ));
        let state = dir.path().join("state.json");
        assert!(!fs::read_to_string(&state).unwrap().contains("very-secret"));
        fs::rename(&state, dir.path().join("before")).unwrap();
        fs::create_dir(&state).unwrap();
        p.name = "Other".into();
        assert!(
            db.enqueue(p, links, &vault, None, vec!["unsaved".into()])
                .is_err()
        );
        assert!(db.data.recent_tags.is_empty());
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
        assert!(matches!(
            db.enqueue(plan.clone(), links.clone(), &vault, None, vec![])
                .unwrap(),
            Enqueue::Queued(None)
        ));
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
        plan.name = "Other".into();
        assert!(matches!(
            db.enqueue(plan, links, &vault, None, vec![]).unwrap(),
            Enqueue::Queued(None)
        ));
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
        assert!(matches!(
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
                None,
                vec![],
            )
            .unwrap(),
            Enqueue::Queued(None)
        ));
        let mut legacy = serde_json::to_value(&db.data).unwrap();
        legacy.as_object_mut().unwrap().remove("updates");
        legacy.as_object_mut().unwrap().remove("recent_tags");
        legacy.as_object_mut().unwrap().remove("preview_mode");
        drop(db);
        fs::write(
            root.join("state.json"),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();
        let mut db = Store::open(root.clone()).unwrap();
        assert!(db.data.updates.automatic);
        assert!(db.data.recent_tags.is_empty());
        assert_eq!(db.data.preview_mode, crate::library::PreviewMode::Auto);
        db.data.preview_mode = crate::library::PreviewMode::Width;
        db.data.updates.automatic = false;
        db.save().unwrap();
        drop(db);
        let mut db = Store::open(root).unwrap();
        assert!(!db.data.updates.automatic);
        assert_eq!(db.data.preview_mode, crate::library::PreviewMode::Width);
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
