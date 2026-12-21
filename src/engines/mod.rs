mod gallery_dl;

use crate::core::Engines;
use std::path::PathBuf;

pub fn bundled(data: PathBuf) -> Engines {
    let mut engines = Engines::default();
    engines.register(gallery_dl::Gallery::new(data));
    engines
}
