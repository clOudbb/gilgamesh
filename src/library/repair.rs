use super::{Entry, Library, walk};
use crate::{core::FORMATS, recognition::Service};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub fn category(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    FORMATS
        .iter()
        .find(|(_, group)| group.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        .map_or("未知", |(name, _)| name)
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn proposal(path: &Path, extensions: &[String]) -> Option<(&'static str, bool)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let matches = |candidate: &str| extensions.iter().any(|e| e.eq_ignore_ascii_case(candidate));
    // Preserve known aliases and container specializations even when the
    // recognizer reports only the outer format.
    let alias = match ext.to_ascii_lowercase().as_str() {
        "m4v" | "m4a" | "m4b" | "m4p" | "m4r" => matches("mp4"),
        "jfif" | "jpe" => matches("jpg"),
        "cbz" | "epub" | "jar" | "apk" | "docx" | "xlsx" | "pptx" => matches("zip"),
        "cbr" => matches("rar"),
        "cb7" => matches("7z"),
        "qt" => matches("mov"),
        "svgz" => matches("gz"),
        _ => false,
    };
    if matches(ext) || alias {
        return None;
    }
    let mut candidates = FORMATS
        .iter()
        .flat_map(|(_, group)| group.iter().copied())
        .filter(|&e| matches(e) && !(e == "jpeg" && matches("jpg")));
    let target = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let same = FORMATS.iter().any(|(_, group)| {
        group.contains(&target) && group.iter().any(|e| e.eq_ignore_ascii_case(ext))
    });
    Some((target, same))
}

#[derive(Clone, PartialEq)]
pub struct Scope {
    pub root: PathBuf,
    resolved: PathBuf,
    private: PathBuf,
    excluded: Vec<PathBuf>,
}

impl Scope {
    pub fn new(root: &Path, private: &Path, excluded: Vec<PathBuf>) -> io::Result<Self> {
        super::validate_folder(root, private)?;
        if linked(&root.symlink_metadata()?) {
            return Err(io::Error::other("不能校准链接目录"));
        }
        Ok(Self {
            root: root.into(),
            resolved: root.canonicalize()?,
            private: private.canonicalize()?,
            excluded,
        })
    }

    fn allowed(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        let absolute = self.resolved.join(relative);
        !absolute.starts_with(&self.private)
            && !self.excluded.iter().any(|p| absolute.starts_with(p))
    }

    fn verify(&self, entry: &Entry) -> io::Result<()> {
        let path = &entry.path;
        if !self.allowed(path)
            || linked(&path.symlink_metadata()?)
            || path.canonicalize()?
                != self.resolved.join(
                    path.strip_prefix(&self.root)
                        .map_err(|_| io::ErrorKind::InvalidInput)?,
                )
        {
            return Err(io::Error::other("文件位置已变更或属于其他库"));
        }
        entry.verify(&self.root, &self.private)
    }

    pub fn scan(
        &self,
        single: Option<Entry>,
        recursive: bool,
        service: &Service,
        stop: &AtomicBool,
    ) -> io::Result<Plan> {
        let cancelled = || stop.load(Ordering::Relaxed);
        let library = if let Some(file) = single {
            self.verify(&file)?;
            Library {
                items: vec![file],
                ..Library::default()
            }
        } else {
            walk(
                &self.root,
                &self.private,
                |path, meta| (!meta.is_dir() || recursive) && !linked(meta) && self.allowed(path),
                cancelled,
            )?
        };
        let paths: Vec<_> = library
            .items
            .iter()
            .map(|file| file.path.as_path())
            .collect();
        let report = service.start().identify(&paths, stop)?;
        let mut plan = Plan {
            total: library.items.len(),
            failed: library.unreadable,
            limited: report.limited,
            ..Plan::default()
        };
        for (file, result) in library.items.into_iter().zip(report.files) {
            let Some(detection) = result else {
                plan.failed += 1;
                continue;
            };
            if let Some((ext, selected)) = proposal(&file.path, &detection.extensions) {
                plan.rows.push(Change {
                    target: file.path.with_extension(ext),
                    file,
                    selected,
                    result: None,
                    conflict: false,
                });
            }
        }
        Ok(plan)
    }
}

pub struct Change {
    pub file: Entry,
    pub target: PathBuf,
    pub selected: bool,
    pub result: Option<String>,
    conflict: bool,
}

#[derive(Default)]
pub struct Plan {
    pub rows: Vec<Change>,
    pub total: usize,
    pub limited: bool,
    pub failed: usize,
    pub changed: usize,
}

impl Plan {
    // Reserve the first claimant on case-insensitive volumes and keep the
    // decision even if a previous rename subsequently frees a destination.
    pub fn conflicts(&mut self) -> usize {
        let mut planned = HashSet::new();
        let mut conflicts = 0;
        for row in self.rows.iter_mut().filter(|r| r.selected) {
            row.conflict =
                !planned.insert(name_key(&row.target)) || row.target.symlink_metadata().is_ok();
            conflicts += usize::from(row.conflict);
        }
        conflicts
    }

    pub fn apply(&mut self, scope: &Scope, number: bool) {
        let mut reserved: HashSet<_> = self
            .rows
            .iter()
            .filter(|r| r.selected)
            .map(|r| name_key(&r.target))
            .collect();
        for row in &mut self.rows {
            if !row.selected || (row.conflict && !number) {
                row.result = Some(
                    if row.selected {
                        "重名跳过"
                    } else {
                        "未选择"
                    }
                    .into(),
                );
                continue;
            }
            let result = scope
                .verify(&row.file)
                .and_then(|_| row.rename(scope, number, &mut reserved));
            row.result = Some(match result {
                Ok(()) => {
                    self.changed += 1;
                    "已校准".into()
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => "重名跳过".into(),
                Err(e) => {
                    self.failed += 1;
                    format!("失败 · {e}")
                }
            });
        }
    }
}

fn name_key(path: &Path) -> PathBuf {
    path.with_file_name(
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase(),
    )
}

impl Change {
    fn rename(
        &mut self,
        scope: &Scope,
        number: bool,
        reserved: &mut HashSet<PathBuf>,
    ) -> io::Result<()> {
        let stem = self
            .file
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let ext = self
            .target
            .extension()
            .and_then(|s| s.to_str())
            .ok_or(io::ErrorKind::InvalidInput)?;
        for n in usize::from(self.conflict).. {
            let target = if n == 0 {
                self.target.clone()
            } else {
                let path = self.target.with_file_name(format!("{stem} ({n}).{ext}"));
                if reserved.contains(&name_key(&path)) {
                    continue;
                }
                path
            };
            let name = target
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or(io::ErrorKind::InvalidInput)?;
            match self.file.rename(&scope.root, &scope.private, name) {
                Ok(path) => {
                    reserved.insert(name_key(&path));
                    self.target = path;
                    return Ok(());
                }
                Err(e) if number && e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> Service {
        Service::new(|| Some(Box::new(Png)))
    }

    struct Png;
    impl crate::recognition::Identifier for Png {
        fn identify(&self, files: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>> {
            Ok(files.iter().map(|_| Some(vec!["png".into()])).collect())
        }
    }

    #[test]
    fn missing_backend_still_previews_image_repairs_without_changing_other_files() -> io::Result<()>
    {
        let root = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let scope = Scope::new(root.path(), private.path(), vec![])?;
        let wrong = root.path().join("photo.jpg");
        let archive = root.path().join("unrecognized.dat");
        image::RgbImage::new(4, 3)
            .save_with_format(&wrong, image::ImageFormat::Png)
            .unwrap();
        fs::write(&archive, b"PK\x03\x04")?;
        let bytes = fs::read(&wrong)?;
        let mut plan = scope.scan(None, true, &Service::new(|| None), &false.into())?;
        assert!(plan.limited);
        assert_eq!((plan.total, plan.rows.len(), plan.failed), (2, 1, 0));
        assert_eq!(plan.rows[0].target, wrong.with_extension("png"));
        assert!(wrong.exists());
        plan.apply(&scope, false);
        assert_eq!(fs::read(wrong.with_extension("png"))?, bytes);
        assert!(archive.exists());
        Ok(())
    }

    #[test]
    fn proposals_leave_aliases_and_ambiguous_containers_alone() {
        for (name, exts, expected) in [
            ("X.JPEG", vec!["jpg", "jpeg"], None),
            ("X.html", vec!["html", "htm"], None),
            ("X.m4v", vec!["mp4"], None),
            ("X.m4a", vec!["mp4"], None),
            ("X.JFIF", vec!["jpg", "jpeg"], None),
            ("X.cbz", vec!["zip"], None),
            ("X.dat", vec!["heic", "heif"], None),
            ("X.dat", vec!["exe"], None),
            ("X", vec!["png"], Some(("png", false))),
            ("X.unknown", vec!["png"], Some(("png", false))),
            ("X.JPG", vec!["zip"], Some(("zip", false))),
            ("X.JPG", vec!["png"], Some(("png", true))),
            ("X.png", vec!["jpg", "jpeg"], Some(("jpg", true))),
        ] {
            let exts = exts.into_iter().map(String::from).collect::<Vec<_>>();
            assert_eq!(proposal(Path::new(name), &exts), expected);
        }
    }

    #[test]
    fn one_file_only_changes_after_confirmation_and_stale_preview_is_rejected() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::create_dir(dir.path().join("private"))?;
        let scope = Scope::new(dir.path(), &dir.path().join("private"), vec![])?;
        let path = dir.path().join("sample.jpg");
        fs::write(&path, "original")?;
        let file = super::super::scan(dir.path())?.items.remove(0);
        let make_plan = || {
            scope.scan(
                Some(file.clone()),
                false,
                &service(),
                &AtomicBool::new(false),
            )
        };
        let mut first = make_plan()?;
        let mut second = make_plan()?;
        assert!(path.exists());
        assert!(first.rows[0].selected);
        first.apply(&scope, false);
        assert_eq!(fs::read(dir.path().join("sample.png"))?, b"original");
        assert!(!path.exists());
        fs::write(&path, "different")?;
        second.apply(&scope, true);
        assert_eq!(second.failed, 1);
        assert!(path.exists());
        Ok(())
    }

    #[test]
    fn batch_excludes_nested_libraries_and_prompts_before_numbering_conflicts() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for folder in ["private", "child", "sub"] {
            fs::create_dir(root.join(folder))?;
            fs::write(root.join(folder).join("file.jpg"), "inside")?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("child"), root.join("link"))?;
        for name in [
            "a.b.jpg",
            "a.b.webp",
            "a.b.png",
            "a.b (1).png",
            "test.part",
            ".hidden",
        ] {
            fs::write(root.join(name), name)?;
        }
        let scope = Scope::new(
            root,
            &root.join("private"),
            vec![root.join("child").canonicalize()?],
        )?;
        let scan = |recursive| scope.scan(None, recursive, &service(), &AtomicBool::new(false));
        let mut plan = scan(false)?;
        assert_eq!(plan.total, 4);
        assert_eq!(plan.conflicts(), 2);
        plan.apply(&scope, false);
        assert_eq!(plan.changed, 0);
        let mut plan = scan(true)?;
        assert_eq!(plan.rows.len(), 3);
        plan.apply(&scope, true);
        assert_eq!(plan.changed, 3);
        assert!(root.join("sub/file.png").exists());
        assert!(root.join("a.b (2).png").exists());
        assert!(root.join("a.b (3).png").exists());
        assert_eq!(fs::read(root.join("a.b.png"))?, b"a.b.png");
        assert!(root.join("child/file.jpg").exists());
        Ok(())
    }

    #[test]
    fn skipping_remembers_collisions_even_if_an_earlier_move_frees_the_name() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let scope = Scope::new(dir.path(), private.path(), vec![])?;
        for name in ["a.jpg", "a.webp"] {
            fs::write(dir.path().join(name), name)?;
        }
        let mut plan = scope.scan(None, true, &service(), &false.into())?;
        plan.rows.sort_by_key(|r| r.file.name());
        plan.rows[1].target = dir.path().join("a.jpg");
        assert_eq!(plan.conflicts(), 1);
        plan.apply(&scope, false);
        assert_eq!(plan.changed, 1);
        assert!(dir.path().join("a.webp").exists());
        Ok(())
    }

    #[test]
    fn simultaneous_targets_consider_case_insensitive_volumes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let scope = Scope::new(dir.path(), private.path(), vec![])?;
        for name in ["A.jpg", "a.webp"] {
            fs::write(dir.path().join(name), name)?;
        }
        let mut plan = scope.scan(None, true, &service(), &false.into())?;
        assert_eq!(plan.conflicts(), 1);
        plan.apply(&scope, true);
        assert!(
            plan.rows
                .iter()
                .any(|r| r.target.ends_with("A (1).png") || r.target.ends_with("a (1).png"))
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_library_root_cannot_redirect_repairs() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link)?;
        assert!(Scope::new(&link, private.path(), vec![]).is_err());
        Ok(())
    }
}
