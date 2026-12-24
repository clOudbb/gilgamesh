pub mod repair;
use crate::recognition::Service;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewMode {
    #[default]
    Auto,
    Fit,
    Width,
    Height,
    Actual,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub dimensions: Option<(u32, u32)>,
    pub detected: Option<String>,
}

impl Entry {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn extension(&self) -> String {
        self.path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
    }
}

#[derive(Default)]
pub struct Library {
    pub items: Vec<Entry>,
    pub unreadable: usize,
    cache_key: Option<&'static str>,
}

pub fn validate_folder(root: &Path, private: &Path) -> io::Result<()> {
    if !root.is_absolute()
        || !root.is_dir()
        || root.canonicalize()?.starts_with(private.canonicalize()?)
    {
        return Err(io::Error::other("请选择应用数据目录之外的文件夹"));
    }
    Ok(())
}

#[cfg(test)]
pub fn scan(root: &Path) -> io::Result<Library> {
    let other = tempfile::tempdir()?;
    browse(root, other.path())
}

#[cfg(test)]
fn browse(root: &Path, private: &Path) -> io::Result<Library> {
    Library::default().refresh(root, private, &Service::new(|| None), &false.into())
}

impl Library {
    pub fn refresh(
        &self,
        root: &Path,
        private: &Path,
        service: &Service,
        stop: &AtomicBool,
    ) -> io::Result<Self> {
        let mut library = walk(root, private, |_, _| true, || stop.load(Ordering::Relaxed))?;
        if library.items.is_empty() {
            return Ok(library);
        }
        let scan = service.start();
        // Only reuse display metadata within one library. Repairs always read fresh evidence.
        let mut previous = HashMap::new();
        let key = scan.cache_key();
        if key.is_some() && self.cache_key == key {
            previous.extend(self.items.iter().map(|e| (&e.path, e)));
        }
        let mut pending = Vec::new();
        for entry in &mut library.items {
            if let Some(old) = previous.get(&entry.path)
                && old.detected.is_some()
                && entry.modified.is_some()
                && entry.modified == old.modified
                && entry.size == old.size
            {
                entry.dimensions = old.dimensions;
                entry.detected = old.detected.clone();
            } else {
                pending.push(entry);
            }
        }
        let paths: Vec<_> = pending.iter().map(|e| e.path.as_path()).collect();
        let report = scan.identify(&paths, stop)?;
        if !report.limited {
            library.cache_key = key;
        }
        for (entry, result) in pending.into_iter().zip(report.files) {
            if let Some(detection) = result {
                entry.dimensions = detection.dimensions;
                if !detection.extensions.is_empty() {
                    entry.detected = Some(detection.extensions.join(" / "));
                }
            } else {
                library.unreadable += 1;
            }
        }
        Ok(library)
    }
}

fn walk(
    root: &Path,
    private: &Path,
    include: impl Fn(&Path, &fs::Metadata) -> bool,
    cancelled: impl Fn() -> bool,
) -> io::Result<Library> {
    validate_folder(root, private)?;
    let private = private.canonicalize()?;
    let base = root.canonicalize()?;
    let excluded = private.strip_prefix(&base).ok().map(|rel| root.join(rel));
    let mut library = Library::default();
    let mut pending = vec![fs::read_dir(root)?];
    while let Some(directory) = pending.pop() {
        for result in directory {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let Ok(file) = result else {
                library.unreadable += 1;
                continue;
            };
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || name.ends_with(".part")
                || name.eq_ignore_ascii_case("Thumbs.db")
            {
                continue;
            }
            let Ok(meta) = file.metadata() else {
                library.unreadable += 1;
                continue;
            };
            let path = file.path();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.is_dir() && meta.file_attributes() & 0x400 != 0 {
                    continue;
                }
            }
            if excluded.as_ref() == Some(&path) || !include(&path, &meta) {
                continue;
            }
            if meta.is_dir() {
                match fs::read_dir(path) {
                    Ok(dir) => pending.push(dir),
                    Err(_) => library.unreadable += 1,
                }
            } else if meta.is_file() {
                library.items.push(Entry {
                    path,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    dimensions: None,
                    detected: None,
                });
            }
        }
    }
    library
        .items
        .sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    Ok(library)
}

pub const GAP: f32 = 10.;
pub type Row = Vec<(usize, f32)>;

// Use fixed row heights for virtualization. Oversize panoramas get a row of their own.
pub fn layout(files: &[Entry], indices: &[usize], width: f32, height: f32) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut current = Vec::new();
    let mut used = 0.;
    for &i in indices {
        let ratio = files[i].dimensions.map_or(1., |(w, h)| w as f32 / h as f32);
        let w = (ratio * height).clamp(58., width.max(58.));
        if !current.is_empty() && used + w > width {
            rows.push(std::mem::take(&mut current));
            used = 0.;
        }
        current.push((i, w));
        used += w + GAP;
    }
    if !current.is_empty() {
        rows.push(current)
    }
    rows
}
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    All,
    Images,
    Files,
}
#[derive(Clone, Copy)]
pub enum Order {
    Recent,
    Name,
    Size,
}
impl Library {
    pub fn find(&self, query: &str, kind: Kind, order: Order) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let mut result: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                (kind == Kind::All || (kind == Kind::Images) == item.dimensions.is_some())
                    && (query.is_empty() || item.name().to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        match order {
            Order::Name => result.sort_by_cached_key(|&i| self.items[i].name().to_lowercase()),
            Order::Size => result.sort_by_key(|&i| std::cmp::Reverse(self.items[i].size)),
            Order::Recent => {}
        }
        result
    }
}

pub fn adjacent(indices: &[usize], current: Option<usize>, delta: isize) -> Option<usize> {
    let pos = current
        .and_then(|i| indices.iter().position(|&v| v == i))
        .map_or(0, |p| p.saturating_add_signed(delta));
    indices.get(pos).or_else(|| indices.last()).copied()
}

impl Entry {
    fn verify(&self, root: &Path, private: &Path) -> io::Result<()> {
        let metadata = self.path.symlink_metadata()?;
        if !metadata.is_file()
            || metadata.len() != self.size
            || metadata.modified().ok() != self.modified
            || !self.path.canonicalize()?.starts_with(root.canonicalize()?)
            || self
                .path
                .canonicalize()?
                .starts_with(private.canonicalize()?)
        {
            return Err(io::Error::other("文件已变更，请刷新目录"));
        }
        Ok(())
    }
    pub fn rename(&self, root: &Path, private: &Path, name: &str) -> io::Result<PathBuf> {
        self.verify(root, private)?;
        if name.is_empty()
            || name.starts_with('.')
            || name.ends_with([' ', '.'])
            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            || name.contains(char::is_control)
        {
            return Err(io::Error::other("请使用有效文件名，不含路径或特殊字符"));
        }
        let dest = self.path.with_file_name(name);
        if self.path == dest {
            return Ok(dest);
        }
        // std::fs::rename can replace a concurrent writer. Link first, fail closed on unsupported volumes.
        fs::hard_link(&self.path, &dest)?;
        fs::remove_file(&self.path)
            .map_err(|_| io::Error::other("已创建新名称，但旧名称仍在，请刷新目录"))?;
        Ok(dest)
    }
    pub fn trash(&self, root: &Path, private: &Path) -> io::Result<()> {
        self.verify(root, private)?;
        trash_path(&self.path)
    }
}

pub(crate) fn trash_path(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let result = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    };
    #[cfg(not(target_os = "macos"))]
    let result = trash::delete(path);
    result.map_err(|_| io::Error::other("无法移至废纸篓或回收站，请检查权限和磁盘支持"))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_pictures_and_new_files_belong_to_the_same_folder_view() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let albums = root.join("作品");
        fs::create_dir(&albums).unwrap();
        let png = image::RgbImage::new(8, 5);
        for i in 0..100 {
            png.save(albums.join(format!("{i}.png"))).unwrap();
        }
        let files = scan(root).unwrap();
        assert_eq!(files.items.len(), 100);
        for i in 0..20 {
            png.save(root.join(format!("{i}.jpg"))).unwrap();
        }
        fs::write(root.join("unfinished.png.part"), []).unwrap();
        let files = scan(root).unwrap();
        assert_eq!(files.find("", Kind::Images, Order::Recent).len(), 120);
        assert_eq!(files.items.len(), 120);
    }

    #[test]
    fn refresh_reuses_unchanged_files_and_rechecks_backend_availability() -> io::Result<()> {
        use std::sync::{Arc, atomic::AtomicUsize};
        struct Text(Arc<AtomicUsize>, &'static str);
        impl crate::recognition::Identifier for Text {
            fn cache_key(&self) -> Option<&'static str> {
                Some(self.1)
            }
            fn identify(&self, paths: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>> {
                self.0.fetch_add(paths.len(), Ordering::Relaxed);
                Ok(vec![Some(vec!["txt".into()]); paths.len()])
            }
        }
        let root = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let file = root.path().join("note.dat");
        fs::write(&file, "one")?;
        let installed = Arc::new(AtomicUsize::new(0));
        let count = Arc::new(AtomicUsize::new(0));
        let ready = installed.clone();
        let calls = count.clone();
        let service = Service::new(move || match ready.load(Ordering::Relaxed) {
            0 => None,
            1 => Some(Box::new(Text(calls.clone(), "v1"))),
            _ => Some(Box::new(Text(calls.clone(), "v2"))),
        });
        let refresh =
            |lib: &Library| lib.refresh(root.path(), private.path(), &service, &false.into());
        let first = refresh(&Library::default())?;
        assert!(first.items[0].detected.is_none());
        installed.store(1, Ordering::Relaxed);
        let next = refresh(&first)?;
        assert_eq!(next.items[0].detected.as_deref(), Some("txt"));
        let unchanged = refresh(&next)?;
        assert_eq!(count.load(Ordering::Relaxed), 1);
        fs::write(root.path().join("another.dat"), "two")?;
        let added = refresh(&unchanged)?;
        assert_eq!(count.load(Ordering::Relaxed), 2);
        fs::rename(file, root.path().join("note.txt"))?;
        let renamed = refresh(&added)?;
        assert_eq!(count.load(Ordering::Relaxed), 3);
        installed.store(2, Ordering::Relaxed);
        let updated = refresh(&renamed)?;
        assert_eq!(count.load(Ordering::Relaxed), 5);
        installed.store(0, Ordering::Relaxed);
        let removed = refresh(&updated)?;
        assert!(removed.items.iter().all(|e| e.detected.is_none()));
        Ok(())
    }

    #[test]
    fn packed_rows_fit_the_viewport_and_preserve_order() {
        let items = [2., 1., 0.6, 3.5, 0.35, 1.].map(|ratio| Entry {
            path: "x.jpg".into(),
            size: 0,
            modified: None,
            dimensions: Some(((ratio * 100.) as u32, 100)),
            detected: None,
        });
        let rows = layout(&items, &[0, 1, 2, 3, 4, 5], 460., 148.);
        let mut order = Vec::new();
        for row in rows {
            let mut width = 0.;
            for (index, w) in row {
                order.push(index);
                width += w + GAP;
            }
            assert!(width - GAP <= 461.);
        }
        assert_eq!(order, (0..6).collect::<Vec<_>>());
    }
}
#[cfg(test)]
mod operations {
    use super::*;
    #[test]
    #[ignore = "moves one disposable fixture into the native trash"]
    fn native_trash_disposable_fixture() {
        let root = tempfile::tempdir().unwrap();
        let private = tempfile::tempdir().unwrap();
        let fixture = root.path().join("Gilgamesh-临时回收测试.txt");
        fs::write(&fixture, b"disposable").unwrap();
        let entry = browse(root.path(), private.path()).unwrap().items.remove(0);
        entry.trash(root.path(), private.path()).unwrap();
        assert!(!fixture.exists());
    }
    #[test]
    fn exclude_app_data_even_when_browsing_its_parent() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("data");
        fs::create_dir(&private).unwrap();
        fs::write(private.join("archive.sqlite3"), b"private").unwrap();
        let file = scan(root.path()).unwrap().items.remove(0);
        assert!(browse(root.path(), &private).unwrap().items.is_empty());
        assert!(browse(&private, &private).is_err());
        assert!(file.rename(root.path(), &private, "changed").is_err());
    }
    #[test]
    fn filter_and_select_within_visible_results() {
        let root = tempfile::tempdir().unwrap();
        for name in ["B.Png", "A.txt", "Ab.png"] {
            fs::write(root.path().join(name), b"a").unwrap();
        }
        let mut list = scan(root.path()).unwrap();
        for e in &mut list.items {
            if e.extension() == "png" {
                e.dimensions = Some((16, 16))
            }
        }
        let indices = list.find("B", Kind::Images, Order::Name);
        assert_eq!(
            indices
                .iter()
                .map(|&i| list.items[i].name())
                .collect::<Vec<_>>(),
            ["Ab.png", "B.Png"]
        );
        assert_eq!(adjacent(&indices, Some(indices[0]), 1), Some(indices[1]));
        assert_eq!(adjacent(&[], None, -1), None);
        assert_eq!(list.find("", Kind::Files, Order::Size).len(), 1);
    }
    #[test]
    fn rename_only_changes_the_selected_file_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let private = tempfile::tempdir().unwrap();
        let first = root.path().join("A.png");
        fs::write(&first, "first").unwrap();
        let second = root.path().join("B.png");
        fs::write(&second, "backup").unwrap();
        let file = scan(root.path())
            .unwrap()
            .items
            .into_iter()
            .find(|e| e.path == first)
            .unwrap();
        for name in [
            "", ".", "..", "../c", "a/b", r"a\b", "x:y", "B.png", "  ", ".hidden",
        ] {
            assert!(
                file.rename(root.path(), private.path(), name).is_err(),
                "{name}"
            );
        }
        assert_eq!(fs::read_to_string(second).unwrap(), "backup");
        let renamed = file
            .rename(root.path(), private.path(), "有 空格.png")
            .unwrap();
        assert_eq!(fs::read_to_string(renamed).unwrap(), "first");
        assert!(!first.exists());
        fs::write(&first, "replacement").unwrap();
        assert!(file.rename(root.path(), private.path(), "new").is_err());
    }
}
