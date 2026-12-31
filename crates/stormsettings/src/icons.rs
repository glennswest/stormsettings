//! Resolve page icons through the installed desktop icon themes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use slint::Image;

/// The largest icon file that is read, in bytes.
const MOST: u64 = 4 << 20;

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
        Self::within(bases)
    }

    /// Of the themes below `bases`, the earlier ones first.
    fn within(bases: Vec<PathBuf>) -> Self {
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
            .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.len() <= MOST))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{Fixture, png, svg};

    /// The size tells which file was read.
    fn size(icons: &mut Icons, name: &str) -> (u32, u32) {
        let size = icons.get(name).size();
        (size.width, size.height)
    }

    #[test]
    fn set_124_a_an_icon_is_a_name_of_a_theme_or_a_path() {
        let fixture = Fixture::new();
        let (first, second) = (fixture.path("first"), fixture.path("second"));
        for (theme, directories) in [
            (first.join("hicolor"), "8x8/apps,16x16/apps"),
            (second.join("stormdesk"), "scalable/apps"),
        ] {
            for directory in directories.split(',') {
                std::fs::create_dir_all(theme.join(directory)).unwrap();
            }
            let index = format!("[Icon Theme]\nName=x\nDirectories={directories}\n");
            std::fs::write(theme.join("index.theme"), index).unwrap();
        }
        svg(&second.join("stormdesk/scalable/apps/both.svg"), 11, "red");
        png(&first.join("hicolor/16x16/apps/both.png"), 12, [0; 3]);
        png(&first.join("hicolor/16x16/apps/other.png"), 13, [0; 3]);
        let mut icons = Icons::within(vec![first, second]);
        // stormdesk's theme is asked first, whatever directory it is in.
        assert_eq!(size(&mut icons, "both"), (11, 11));
        assert_eq!(size(&mut icons, "other"), (13, 13));
        assert_eq!(size(&mut icons, "other.png"), (13, 13));

        let path = |name: &str| fixture.path(name).to_str().unwrap().to_owned();
        svg(&fixture.path("a.svg"), 14, "red");
        png(&fixture.path("a.png"), 15, [0; 3]);
        assert_eq!(size(&mut icons, &path("a.svg")), (14, 14));
        assert_eq!(size(&mut icons, &path("a.png")), (15, 15));

        // Nothing is drawn for any other.
        std::fs::copy(fixture.path("a.png"), fixture.path("a.jpg")).unwrap();
        std::fs::write(fixture.path("no.png"), "no picture").unwrap();
        png(&fixture.path("big.png"), 16, [0; 3]);
        let big = std::fs::File::options()
            .write(true)
            .open(fixture.path("big.png"));
        big.unwrap().set_len(MOST + 1).unwrap();
        for name in [
            "missing",
            "../16x16/apps/other",
            "..",
            "",
            &path("a.jpg"),
            &path("no.png"),
            &path("big.png"),
            &path("missing.svg"),
        ] {
            assert_eq!(size(&mut icons, name), (0, 0), "{name}");
        }
    }
}
