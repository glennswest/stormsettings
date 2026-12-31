//! Search (SET-116): what is found, and the page that shows it.

use std::sync::{Arc, Mutex, PoisonError};

use stormsettings_api::{Context, Control, Event, Level, Manifest, Page, Row, Section, View};

/// The page's id.
pub const ID: &str = "search";

/// What a page is found by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub terms: Vec<String>,
    /// The descriptions of its settings.
    pub settings: Vec<String>,
}

impl From<&Manifest> for Entry {
    fn from(m: &Manifest) -> Self {
        Self {
            id: m.id.clone(),
            title: m.title.clone(),
            icon: m.icon.clone(),
            terms: m.search.clone(),
            settings: m.settings.iter().map(|k| k.description.clone()).collect(),
        }
    }
}

/// A page found, and what on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit<'a> {
    pub entry: &'a Entry,
    pub found: &'a str,
}

/// The pages every word of `query` matches, best first: by title, then term, then setting.
pub fn find<'a>(entries: &'a [Entry], query: &str) -> Vec<Hit<'a>> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let all_in = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w))
    };
    let mut hits: Vec<(u8, Hit<'a>)> = Vec::new();
    for entry in entries {
        let mut hit = |rank, found| hits.push((rank, Hit { entry, found }));
        if entry.title.to_lowercase().starts_with(&query) || entry.id == query {
            hit(0, "");
        } else if all_in(&entry.title) {
            hit(1, "");
        } else if let Some(term) = entry.terms.iter().find(|t| all_in(t)) {
            hit(2, term);
        } else if let Some(setting) = entry.settings.iter().find(|s| all_in(s)) {
            hit(3, setting);
        } else {
            // The words can be spread over what the page has.
            let everything = [&entry.title]
                .into_iter()
                .chain(&entry.terms)
                .chain(&entry.settings);
            let everything: Vec<&str> = everything.map(String::as_str).collect();
            if all_in(&everything.join(" ")) {
                hit(4, "");
            }
        }
    }
    hits.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.entry.title.cmp(&y.entry.title)));
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// What can be found, kept by the core.
pub type Index = Arc<Mutex<Vec<Entry>>>;

/// The argument that opens Search for a page that cannot be shown (SET-110).
pub const NO_PAGE: &str = "no-page:";

/// The Search page.
#[derive(Debug)]
pub struct Search {
    index: Index,
    query: String,
    /// The page a deep link asked for in vain.
    missing: Option<String>,
}

impl Search {
    pub fn new(index: Index) -> Self {
        Self {
            index,
            query: String::new(),
            missing: None,
        }
    }
}

impl Page for Search {
    fn render(&mut self, _: &mut Context) -> View {
        let field = Row::new("query", "").control(Control::Text {
            value: self.query.clone(),
            placeholder: "Search settings".into(),
            password: false,
            focus: true,
        });
        let mut view = View::new().section(Section::new("Search").row(field));
        if let Some(page) = &self.missing {
            let text = format!("There is no page \"{page}\" on this computer.");
            view = view.status(Level::Warning, text);
        }
        if self.query.trim().is_empty() {
            return view;
        }
        let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        let hits = find(&index, &self.query);
        let mut found = Section::new("Found");
        if hits.is_empty() {
            found = found.note("Nothing has these words.");
        }
        for hit in hits {
            found = found.row(
                Row::new(format!("page:{}", hit.entry.id), hit.entry.title.clone())
                    .subtitle(hit.found)
                    .icon(hit.entry.icon.clone())
                    .clickable(),
            );
        }
        view.section(found)
    }

    fn handle(&mut self, event: Event, cx: &mut Context) {
        match event {
            Event::Opened { argument: Some(a) } => {
                let missing = a.strip_prefix(NO_PAGE);
                self.missing = missing.map(ToOwned::to_owned);
                self.query = missing.unwrap_or(&a).to_owned();
            }
            Event::Edited { text, .. } => {
                self.query = text;
                self.missing = None;
            }
            // Enter opens the first.
            Event::Submitted { text, .. } => {
                let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(hit) = find(&index, &text).first() {
                    cx.open(hit.entry.id.clone(), None);
                }
            }
            Event::Clicked { id } => {
                if let Some(page) = id.strip_prefix("page:") {
                    cx.open(page, None);
                }
            }
            Event::Left => self.missing = None,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, title: &str, terms: &[&str], settings: &[&str]) -> Entry {
        let own = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect();
        Entry {
            id: id.into(),
            title: title.into(),
            icon: String::new(),
            terms: own(terms),
            settings: own(settings),
        }
    }

    #[test]
    fn set_116_a_best_first_and_every_word() {
        let all = [
            entry(
                "sound",
                "Sound",
                &["volume"],
                &["Play sounds over the network"],
            ),
            entry(
                "wifi",
                "Wi-Fi",
                &["wireless network"],
                &["Join known networks"],
            ),
            entry("net", "Network", &[], &["Host name"]),
            entry("vpn", "Private network", &[], &[]),
        ];
        let ids =
            |q: &str| -> Vec<&str> { find(&all, q).iter().map(|h| h.entry.id.as_str()).collect() };
        assert_eq!(ids("network"), ["net", "vpn", "wifi", "sound"]);
        assert_eq!(ids("JOIN known"), ["wifi"]);
        assert_eq!(ids("wifi"), ["wifi"]);
        assert_eq!(ids("volume network"), ["sound"]);
        assert!(ids("network printer").is_empty() && ids("  ").is_empty());
        assert_eq!(find(&all, "known")[0].found, "Join known networks");
    }
}
