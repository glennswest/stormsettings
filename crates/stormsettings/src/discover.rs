//! Finds pages in the directories they are installed in (SET-106, SET-107).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime};

use stormsettings_api::{Manifest, PageKind};

/// Where the packages of a system put pages.
pub const SYSTEM_DIRS: [&str; 2] = [
    "/usr/share/stormsettings/pages",
    "/usr/local/share/stormsettings/pages",
];

/// The user's own, below `$XDG_DATA_HOME`.
pub const USER_DIR: &str = "stormsettings/pages";

/// How often the directories are read. Polled: not every kernel this runs on reports changes.
const EVERY: Duration = Duration::from_secs(1);

/// A larger manifest is none.
const MAX_MANIFEST: u64 = 1 << 20;

/// Who installed a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    BuiltIn,
    System,
    User,
}

/// A directory with a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub origin: Origin,
    /// The page, or why it is none.
    pub page: Result<Installed, String>,
}

/// A page that can be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub manifest: Manifest,
    /// The program or component.
    pub payload: PathBuf,
    /// Another when the page is another.
    pub stamp: Vec<Option<(u64, SystemTime)>>,
    /// Whether what the page requires is there (SET-109).
    pub met: bool,
}

/// The directories to look in.
#[derive(Debug, Clone, Default)]
pub struct Dirs {
    pub system: Vec<PathBuf>,
    pub user: Option<PathBuf>,
}

impl Dirs {
    /// Look now. The order is that of the directories, then of their names.
    pub fn scan(&self) -> Vec<Found> {
        let system = self.system.iter().map(|d| (d, Origin::System));
        let user = self.user.iter().map(|d| (d, Origin::User));
        let mut found = Vec::new();
        for (dir, origin) in system.chain(user) {
            // No directory is no pages.
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            let mut pages: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.join("manifest.toml").is_file())
                .collect();
            pages.sort();
            found.extend(pages.into_iter().map(|dir| Found {
                page: read(&dir, origin),
                dir,
                origin,
            }));
        }
        found
    }

    /// Look again and again, and give `changed` what is there when it is not what `last` was, until
    /// `stop` is dropped.
    pub fn watch(&self, mut last: Vec<Found>, stop: &Receiver<()>, changed: impl Fn(Vec<Found>)) {
        while stop.recv_timeout(EVERY) == Err(RecvTimeoutError::Timeout) {
            let now = self.scan();
            if now != last {
                last.clone_from(&now);
                changed(now);
            }
        }
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn read(dir: &Path, origin: Origin) -> Result<Installed, String> {
    let file = dir.join("manifest.toml");
    let of_file = stamp(&file);
    if of_file.is_some_and(|(len, _)| len > MAX_MANIFEST) {
        return Err("its manifest is too large".into());
    }
    let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let manifest = Manifest::parse(&text).map_err(|e| e.to_string())?;
    if origin == Origin::User && manifest.kind == PageKind::Native {
        return Err("a native page is installed by the system, not in a user's directory".into());
    }
    let payload = match &manifest.program {
        // `join` takes an absolute program as it is.
        Some(program) => dir.join(program),
        None => dir.join("extension.wasm"),
    };
    if !payload.is_file() {
        return Err(format!("{} is not there", payload.display()));
    }
    Ok(Installed {
        stamp: vec![of_file, stamp(&payload)],
        met: manifest.requires.met(),
        manifest,
        payload,
    })
}
