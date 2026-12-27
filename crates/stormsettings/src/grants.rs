//! What the user allowed their own pages (SET-106).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use stormsettings_api::{Capability, store::write_atomic};
use tracing::warn;

/// The file, below the configuration directory.
pub const FILE: &str = "stormsettings/grants.toml";

/// The capabilities allowed, by page.
#[derive(Debug, Clone)]
pub struct Grants {
    file: PathBuf,
    pages: BTreeMap<String, BTreeSet<String>>,
}

impl Grants {
    /// Read `file`. One that cannot be read allows nothing.
    pub fn open(file: PathBuf) -> Self {
        let pages = match std::fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                warn!(file = %file.display(), "not used: {e}");
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Self { file, pages }
    }

    /// Whether the page was allowed all of `wanted`.
    pub fn allow(&self, page: &str, wanted: &BTreeSet<Capability>) -> bool {
        let allowed = self.pages.get(page);
        wanted
            .iter()
            .all(|c| allowed.is_some_and(|a| a.contains(&c.to_string())))
    }

    /// Allow the page these, and nothing else.
    pub fn grant(&mut self, page: &str, all: &BTreeSet<Capability>) -> std::io::Result<()> {
        let mut pages = self.pages.clone();
        pages.insert(page.to_owned(), all.iter().map(ToString::to_string).collect());
        let text = toml::to_string(&pages).map_err(std::io::Error::other)?;
        write_atomic(&self.file, &text)?;
        self.pages = pages;
        Ok(())
    }
}
