//! About Settings (SET-121). The window adds the widget Slint's licence asks for.

use std::sync::{Arc, Mutex, PoisonError};

use stormsettings_api::{API_VERSION, Context, Page, Row, Section, View};

/// The page's id.
pub const ID: &str = "about";

/// What the core knows of the pages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pages {
    /// Title and version of those loaded.
    pub loaded: Vec<(String, String)>,
    /// The directory of those that are not, and why.
    pub refused: Vec<(String, String)>,
    /// An administrator file that could not be used (SET-114).
    pub broken: Option<String>,
}

/// The About page.
#[derive(Debug)]
pub struct About(pub Arc<Mutex<Pages>>);

/// Name, version and licence of every resolved crate (`deploy/licences.py`).
fn licences() -> Vec<(String, String)> {
    include_str!("../third-party.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((
                format!("{} {}", fields.next()?, fields.next()?),
                fields.next()?.to_owned(),
            ))
        })
        .collect()
}

impl Page for About {
    fn render(&mut self, _: &mut Context) -> View {
        let pages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let row = |title: &str, subtitle: &str| Row::new("", title).subtitle(subtitle);
        let mut view = View::new().section(
            Section::new("Settings")
                .row(row("Version", env!("CARGO_PKG_VERSION")))
                .row(row("Page API", API_VERSION))
                .row(row("UI toolkit", "Slint — https://slint.dev"))
                .row(row("Licence", "MIT")),
        );
        let mut loaded = Section::new("Pages");
        if pages.loaded.is_empty() {
            loaded = loaded.note("No pages are installed.");
        }
        for (title, version) in &pages.loaded {
            loaded = loaded.row(row(title, &format!("Version {version}")));
        }
        view = view.section(loaded);
        if let Some(why) = &pages.broken {
            view = view.section(
                Section::new("Administrator's settings")
                    .note(format!("Every setting is locked: {why}")),
            );
        }
        if !pages.refused.is_empty() {
            let section = Section::new("Pages that did not load");
            view = view.section(
                pages
                    .refused
                    .iter()
                    .fold(section, |s, (dir, why)| s.row(row(dir, why))),
            );
        }
        view.section(licences().into_iter().fold(
            Section::new("Software in Settings"),
            |section, (name, licence)| section.row(row(&name, &licence)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stormsettings_api::{Driver, FromPage, ToPage};

    #[test]
    fn set_121_a_about_names_pages_versions_and_licences() {
        let pages = Pages {
            loaded: vec![("Wi-Fi (wifi)".into(), "1.2".into())],
            refused: vec![("/pages/bad".into(), "unknown field `colour`".into())],
            broken: Some("/etc/x.toml: broken".into()),
        };
        let mut driver = Driver::new(About(Arc::new(Mutex::new(pages))), None);
        let answers = driver.message(ToPage::Start { settings: vec![] });
        let Some(FromPage::View(view)) = answers.last() else {
            panic!("no view: {answers:?}");
        };
        view.check().unwrap();
        let has = |title: &str, subtitle: &str| {
            view.rows()
                .any(|r| r.title == title && r.subtitle.contains(subtitle))
        };
        assert!(has("Version", env!("CARGO_PKG_VERSION")));
        assert!(has("Page API", API_VERSION));
        assert!(has("UI toolkit", "Slint"));
        assert!(has("Wi-Fi (wifi)", "1.2"));
        assert!(has("/pages/bad", "colour"));
        assert!(view.sections.iter().any(|s| s.note.contains("/etc/x.toml")));
        assert!(licences().len() > 100);
        for name in ["slint ", "wasmtime ", "zbus "] {
            let found = licences()
                .iter()
                .any(|(n, licence)| n.starts_with(name) && !licence.is_empty());
            assert!(found, "{name}");
        }
    }
}
