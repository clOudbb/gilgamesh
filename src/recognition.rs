//! Read-only format detection. Backends have no knowledge of libraries or rename policy.
use image::{ImageFormat, ImageReader};
use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub trait Identifier {
    /// Only stable backend versions opt in to reusing display metadata.
    fn cache_key(&self) -> Option<&'static str> {
        None
    }

    /// One result per input, in order. None means unreadable, empty means unknown.
    fn identify(&self, paths: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>>;
}

#[derive(Clone)]
pub struct Service {
    open: Arc<dyn Fn() -> Option<Box<dyn Identifier>> + Send + Sync>,
}

impl Service {
    pub fn new(open: impl Fn() -> Option<Box<dyn Identifier>> + Send + Sync + 'static) -> Self {
        Self {
            open: Arc::new(open),
        }
    }

    /// Resolve the optional backend on the worker for each operation, including after an install.
    pub fn start(&self) -> Scan {
        Scan {
            backend: (self.open)(),
        }
    }
}

pub struct Scan {
    backend: Option<Box<dyn Identifier>>,
}

pub struct Detection {
    pub extensions: Vec<String>,
    pub dimensions: Option<(u32, u32)>,
}

pub struct Report {
    pub files: Vec<Option<Detection>>,
    pub limited: bool,
}

impl Scan {
    pub fn cache_key(&self) -> Option<&'static str> {
        self.backend.as_ref()?.cache_key()
    }

    pub fn identify(mut self, mut paths: &[&Path], stop: &AtomicBool) -> io::Result<Report> {
        let mut files = Vec::with_capacity(paths.len());
        while !paths.is_empty() {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // Bound CLI arguments, including long UTF-16 paths on Windows.
            let mut budget = 24_000usize;
            let count = paths
                .iter()
                .take(128)
                .take_while(|path| {
                    budget = budget.saturating_sub(path.as_os_str().len() + 3);
                    budget > 0
                })
                .count()
                .max(1);
            let (batch, rest) = paths.split_at(count);
            paths = rest;
            let results = self.batch(batch);
            for (path, primary) in batch.iter().zip(results) {
                if stop.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                files.push(detect(path, primary));
            }
        }
        Ok(Report {
            files,
            limited: self.backend.is_none(),
        })
    }

    fn batch(&mut self, paths: &[&Path]) -> Vec<Option<Vec<String>>> {
        if let Some(backend) = &self.backend {
            if let Ok(rows) = backend.identify(paths)
                && rows.len() == paths.len()
            {
                return rows;
            }
            // Discard a partial response rather than pairing it with the wrong file.
            // Retry an unavailable backend only on the next scan.
            self.backend = None;
        }
        vec![Some(Vec::new()); paths.len()]
    }
}

// A format hint cannot establish that pixels can actually be displayed. Read
// the header independently and reuse that information for image-only fallback.
fn detect(path: &Path, primary: Option<Vec<String>>) -> Option<Detection> {
    let (reader, content) = open_image(path).ok()?;
    let dimensions = reader
        .into_dimensions()
        .ok()
        .filter(|&(w, h)| w > 0 && h > 0);
    let extensions = match (primary, content) {
        (Some(extensions), _) if !extensions.is_empty() => extensions,
        (_, Some(format)) if dimensions.is_some() => format
            .extensions_str()
            .iter()
            .map(|s| s.to_string())
            .collect(),
        (None, _) if dimensions.is_none() => return None,
        _ => Vec::new(),
    };
    Some(Detection {
        extensions,
        dimensions,
    })
}

type Reader = ImageReader<BufReader<File>>;

fn open_image(path: &Path) -> io::Result<(Reader, Option<ImageFormat>)> {
    let mut reader = ImageReader::new(BufReader::new(File::open(path)?)).with_guessed_format()?;
    let content = reader.format();
    // Some formats (e.g. TGA) have no reliable signature. Only the decoder
    // may use a filename hint. Never pass that hint to extension repair.
    if content.is_none()
        && let Ok(hint) = ImageFormat::from_path(path)
    {
        reader.set_format(hint);
    }
    Ok((reader, content))
}

pub fn image_reader(path: &Path) -> io::Result<Reader> {
    open_image(path).map(|(reader, _)| reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::atomic::AtomicUsize};

    struct Mixed;
    impl Identifier for Mixed {
        fn identify(&self, _: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>> {
            Ok(vec![Some(vec!["webp".into()]), None, Some(vec![])])
        }
    }

    #[test]
    fn backend_takes_priority_but_unknown_or_failed_rows_use_image_content() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.jpg");
        image::RgbImage::new(3, 2)
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let service = Service::new(|| Some(Box::new(Mixed)));
        let report = service
            .start()
            .identify(&[&path, &path, &path], &false.into())?;
        let files: Vec<_> = report.files.into_iter().map(Option::unwrap).collect();
        assert_eq!(files[0].extensions, ["webp"]);
        assert_eq!(files[0].dimensions, Some((3, 2)));
        assert_eq!(files[1].extensions, ["png"]);
        assert_eq!(files[2].extensions, ["png"]);

        // A truncated or misaligned reply must not leak a prediction to a different path.
        let short = service.start().identify(&[&path], &false.into())?;
        assert!(short.limited);
        assert_eq!(short.files[0].as_ref().unwrap().extensions, ["png"]);
        Ok(())
    }

    struct Disappears(Arc<AtomicUsize>);
    impl Identifier for Disappears {
        fn identify(&self, paths: &[&Path]) -> io::Result<Vec<Option<Vec<String>>>> {
            if self.0.fetch_add(1, Ordering::Relaxed) == 0 {
                Ok(vec![Some(vec!["txt".into()]); paths.len()])
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
    }

    #[test]
    fn lost_backend_does_not_abort_the_scan_or_retry_every_batch() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("note");
        fs::write(&path, "text")?;
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let service = Service::new(move || Some(Box::new(Disappears(count.clone()))));
        let paths = vec![path.as_path(); 300];
        let report = service.start().identify(&paths, &false.into())?;
        assert!(report.limited);
        assert_eq!(report.files.len(), paths.len());
        assert_eq!(report.files[0].as_ref().unwrap().extensions, ["txt"]);
        assert!(
            report
                .files
                .last()
                .unwrap()
                .as_ref()
                .unwrap()
                .extensions
                .is_empty()
        );
        assert!(
            matches!(service.start().identify(&paths, &true.into()), Err(e) if e.kind() == io::ErrorKind::Interrupted)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[test]
    fn extension_only_decoder_hint_preserves_previews_without_suggesting_repairs() -> io::Result<()>
    {
        let root = tempfile::tempdir()?;
        let path = root.path().join("photo.tga");
        image::RgbImage::new(4, 3).save(&path).unwrap();
        let report = Service::new(|| None)
            .start()
            .identify(&[&path], &false.into())?;
        let file = report.files[0].as_ref().unwrap();
        assert_eq!(file.dimensions, Some((4, 3)));
        assert!(file.extensions.is_empty());
        assert!(image_reader(&path)?.decode().is_ok());
        Ok(())
    }

    #[test]
    fn fallback_does_not_infer_from_the_name_or_a_truncated_signature() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let named = root.path().join("empty.jpeg");
        let broken = root.path().join("broken.dat");
        let missing = root.path().join("missing.png");
        fs::write(&named, "plain text")?;
        fs::write(&broken, b"\x89PNG\r\n\x1a\n")?;
        let report = Service::new(|| None)
            .start()
            .identify(&[&named, &broken, &missing], &false.into())?;
        assert!(report.limited);
        for row in &report.files[..2] {
            let file = row.as_ref().unwrap();
            assert!(file.extensions.is_empty());
            assert!(file.dimensions.is_none());
        }
        assert!(report.files[2].is_none());
        Ok(())
    }
}
