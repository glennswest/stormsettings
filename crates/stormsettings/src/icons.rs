//! Resolve page icons through the installed desktop icon themes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use slint::Image;

#[derive(Debug)]
pub struct Icons {
    dirs: Vec<PathBuf>,
    known: HashMap<String, Image>,
}

impl Icons {
    pub fn new() -> Self {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            });
        let mut bases = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            bases.push(PathBuf::from(home).join(".icons"));
        }
        if let Some(home) = data_home {
            bases.push(home.join("icons"));
        }
        bases.extend(
            std::env::var_os("XDG_DATA_DIRS")
                .unwrap_or_else(|| "/usr/local/share:/usr/share".into())
                .to_string_lossy()
                .split(':')
                .filter(|dir| !dir.is_empty())
                .map(|dir| Path::new(dir).join("icons")),
        );
        let mut dirs = Vec::new();
        for theme in ["stormdesk", "hicolor"] {
            for base in &bases {
                let root = base.join(theme);
                if let Ok(index) = std::fs::read_to_string(root.join("index.theme")) {
                    for relative in theme_directories(&index) {
                        dirs.push(root.join(relative));
                    }
                }
            }
        }
        dirs.extend(bases);
        dirs.push(PathBuf::from("/usr/share/pixmaps"));
        Self {
            dirs,
            known: HashMap::new(),
        }
    }

    pub fn get(&mut self, name: &str) -> Image {
        if name.is_empty() {
            return Image::default();
        }
        if let Some(image) = self.known.get(name) {
            return image.clone();
        }
        let image = self
            .find(name)
            .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.len() <= 4 << 20))
            .and_then(|path| Image::load_from_path(&path).ok())
            .unwrap_or_default();
        self.known.insert(name.into(), image.clone());
        image
    }

    fn find(&self, icon: &str) -> Option<PathBuf> {
        let path = Path::new(icon);
        if path.is_absolute() {
            return (["svg", "png"].contains(&path.extension()?.to_str()?) && path.is_file())
                .then(|| path.to_owned());
        }
        let name = icon
            .strip_suffix(".svg")
            .or_else(|| icon.strip_suffix(".png"))
            .unwrap_or(icon);
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return None;
        }
        self.dirs
            .iter()
            .flat_map(|dir| ["svg", "png"].map(move |ext| dir.join(format!("{name}.{ext}"))))
            .find(|path| path.is_file())
    }
}

fn theme_directories(index: &str) -> impl Iterator<Item = &str> {
    index
        .lines()
        .find_map(|line| line.trim().strip_prefix("Directories="))
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|dir| !dir.is_empty() && !dir.starts_with('/') && !dir.contains(".."))
}
