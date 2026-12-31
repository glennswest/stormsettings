//! Page selection, discovery, settings and worker replies. The window only presents snapshots.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, PoisonError,
    mpsc::{self, Receiver, Sender},
};

use stormsettings_api::store::{ADMIN_DIR, Admin, Store, USER_FILE};
use stormsettings_api::{
    Capability, Control, Event, FromPage, Key, Kind, Manifest, PageKind, Setting, SettingsIn,
    ToPage, Value, View,
};

use crate::{
    about, bus,
    discover::{Dirs, Found, Installed, Origin},
    grants::{FILE as GRANTS_FILE, Grants},
    search,
    worker::{Listener, Said, Source, Worker},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nav {
    pub id: String,
    pub title: String,
    pub group: String,
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub selected: String,
    pub title: String,
    pub nav: Vec<Nav>,
    pub view: View,
    pub pending: Option<(String, Vec<String>)>,
}

#[derive(Debug)]
struct Slot {
    generation: u64,
    installed: Option<Installed>,
    source: Source,
    worker: Option<Worker>,
    available: bool,
    view: View,
    stopped: Option<String>,
    origin: Origin,
}

impl Slot {
    fn manifest(&self) -> Option<&Manifest> {
        self.installed.as_ref().map(|p| &p.manifest)
    }
    fn title(&self, id: &str) -> String {
        self.manifest().map_or_else(
            || {
                match id {
                    "search" => "Search",
                    _ => "About Settings",
                }
                .into()
            },
            |m| m.title.clone(),
        )
    }
    fn visible(&self) -> bool {
        self.installed.as_ref().is_none_or(|p| p.met) && self.available
    }
}

#[derive(Debug)]
enum Message {
    Reply(String, u64, Said),
    Scan(Vec<Found>),
    Desk(String, String),
    DeskFailed(String, String),
}

#[derive(Debug)]
pub struct Core {
    dirs: Dirs,
    pages: BTreeMap<String, Slot>,
    selected: String,
    index: search::Index,
    about: Arc<Mutex<about::Pages>>,
    store: Store,
    grants: Grants,
    desk: bus::Desk,
    desk_admin: Admin,
    desk_values: BTreeMap<String, Value>,
    followed: BTreeSet<String>,
    pending: Option<(String, Option<String>)>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    scan: Vec<Found>,
    next_generation: u64,
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
}
fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
}
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn dirs(extra: Option<PathBuf>) -> Dirs {
    let mut system = crate::discover::SYSTEM_DIRS
        .iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if let Some(extra) = extra {
        system.push(extra);
    }
    Dirs {
        system,
        user: Some(data_home().join(crate::discover::USER_DIR)),
    }
}

impl Core {
    pub fn new(dirs: Dirs) -> Self {
        let (tx, rx) = mpsc::channel();
        let index = Arc::new(Mutex::new(Vec::new()));
        let about = Arc::new(Mutex::new(about::Pages::default()));
        let mut pages = BTreeMap::new();
        pages.insert(
            search::ID.into(),
            Slot {
                generation: 0,
                installed: None,
                source: Source::BuiltIn(Arc::new({
                    let index = index.clone();
                    move || Box::new(search::Search::new(index.clone()))
                })),
                worker: None,
                available: true,
                view: View::new(),
                stopped: None,
                origin: Origin::BuiltIn,
            },
        );
        pages.insert(
            about::ID.into(),
            Slot {
                generation: 0,
                installed: None,
                source: Source::BuiltIn(Arc::new({
                    let about = about.clone();
                    move || Box::new(about::About(about.clone()))
                })),
                worker: None,
                available: true,
                view: View::new(),
                stopped: None,
                origin: Origin::BuiltIn,
            },
        );
        let store = Store::open(Path::new(ADMIN_DIR), config_home().join(USER_FILE));
        let grants = Grants::open(config_home().join(GRANTS_FILE));
        let mut core = Self {
            dirs,
            pages,
            selected: search::ID.into(),
            index,
            about,
            store,
            grants,
            desk: bus::Desk,
            desk_admin: Admin::load(Path::new("/etc/stormdesk/settings.d")),
            desk_values: BTreeMap::new(),
            followed: BTreeSet::new(),
            pending: None,
            tx,
            rx,
            scan: Vec::new(),
            next_generation: 0,
        };
        core.rescan();
        core.start(search::ID);
        core.open(search::ID, None);
        core
    }

    pub fn rescan(&mut self) {
        self.reconcile(self.dirs.scan());
    }

    pub fn watch(&self) -> Sender<()> {
        let (stop, rx) = mpsc::channel();
        let dirs = self.dirs.clone();
        let last = self.scan.clone();
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new()
            .name("page discovery".into())
            .spawn(move || {
                dirs.watch(last, &rx, |found| {
                    let _ = tx.send(Message::Scan(found));
                })
            });
        stop
    }

    pub fn probe(&self) {
        for (id, slot) in &self.pages {
            if slot.manifest().is_some_and(|m| m.probe) && slot.worker.is_some() {
                self.send(id, ToPage::Event(Event::Woken));
            }
        }
    }

    fn reconcile(&mut self, found: Vec<Found>) {
        self.scan = found.clone();
        let mut ids = BTreeSet::from([search::ID.to_owned(), about::ID.to_owned()]);
        let mut keys = BTreeSet::new();
        let mut accepted = BTreeMap::new();
        let mut refused = Vec::new();
        for entry in found {
            match entry.page {
                Err(why) => refused.push((entry.dir.display().to_string(), why)),
                Ok(page) => {
                    let id = page.manifest.id.clone();
                    let duplicate = ids.contains(&id);
                    let key_conflict = page.manifest.settings.iter().find(|k| keys.contains(&k.id));
                    if duplicate || key_conflict.is_some() {
                        let why = if duplicate {
                            format!("the page id {id} is already in use")
                        } else {
                            format!(
                                "the key {} is already in use",
                                key_conflict.map_or("", |k| &k.id)
                            )
                        };
                        refused.push((entry.dir.display().to_string(), why));
                        continue;
                    }
                    ids.insert(id.clone());
                    keys.extend(page.manifest.settings.iter().map(|k| k.id.clone()));
                    accepted.insert(id, (page, entry.origin));
                }
            }
        }
        self.pages
            .retain(|id, _| id == search::ID || id == about::ID || accepted.contains_key(id));
        for (id, (page, origin)) in accepted {
            let same = self
                .pages
                .get(&id)
                .and_then(Slot::manifest)
                .is_some_and(|m| m == &page.manifest)
                && self
                    .pages
                    .get(&id)
                    .and_then(|s| s.installed.as_ref())
                    .is_some_and(|p| {
                        p.stamp == page.stamp && p.met == page.met && p.payload == page.payload
                    })
                && self.pages.get(&id).is_some_and(|s| s.origin == origin);
            if same {
                continue;
            }
            let source = match page.manifest.kind {
                PageKind::Native => Source::Program(page.payload.clone()),
                PageKind::SettingsPage => {
                    Source::Wasm(page.payload.clone(), page.manifest.capabilities.clone())
                }
            };
            let probe = page.manifest.probe;
            let met = page.met;
            self.next_generation += 1;
            self.pages.insert(
                id.clone(),
                Slot {
                    generation: self.next_generation,
                    installed: Some(page),
                    source,
                    worker: None,
                    available: !probe,
                    view: View::new(),
                    stopped: None,
                    origin,
                },
            );
            if (probe || self.selected == id) && met {
                self.start(&id);
                if self.selected == id {
                    self.send(&id, ToPage::Event(Event::Opened { argument: None }));
                }
            }
        }
        let desk_keys = self
            .pages
            .values()
            .filter_map(Slot::manifest)
            .filter(|m| m.settings_in == SettingsIn::Stormdesk)
            .flat_map(|m| m.settings.iter().map(|k| k.id.clone()))
            .filter(|k| self.followed.insert(k.clone()))
            .collect::<Vec<_>>();
        if !desk_keys.is_empty() {
            let tx = self.tx.clone();
            self.desk.follow(desk_keys, move |changed| {
                for (key, value) in changed {
                    if tx.send(Message::Desk(key, value)).is_err() {
                        return false;
                    }
                }
                true
            });
        }
        if !self.pages.get(&self.selected).is_some_and(Slot::visible) {
            self.open(search::ID, None);
        }
        let entries = self
            .pages
            .values()
            .filter(|p| p.visible())
            .filter_map(Slot::manifest)
            .map(search::Entry::from)
            .collect();
        *self.index.lock().unwrap_or_else(PoisonError::into_inner) = entries;
        let mut about = self.about.lock().unwrap_or_else(PoisonError::into_inner);
        about.loaded = self
            .pages
            .iter()
            .filter_map(|(id, p)| {
                p.manifest()
                    .map(|m| (format!("{} ({id})", m.title), m.version.clone()))
            })
            .collect();
        about.refused = refused;
        about.broken = self.store.admin().broken().map(ToOwned::to_owned);
        drop(about);
        self.send(about::ID, ToPage::Event(Event::Woken));
        self.send(search::ID, ToPage::Event(Event::Woken));
    }

    fn start(&mut self, id: &str) {
        let Some(slot) = self.pages.get(id) else {
            return;
        };
        if slot.worker.is_some() || !slot.installed.as_ref().is_none_or(|p| p.met) {
            return;
        }
        if slot.origin == Origin::User
            && let Some(m) = slot.manifest()
            && !self.grants.allow(id, &m.capabilities)
        {
            self.pending = Some((id.into(), None));
            return;
        }
        let source = slot.source.clone();
        let settings = slot
            .manifest()
            .map(|m| {
                m.settings
                    .iter()
                    .map(|k| self.setting(m.settings_in, k))
                    .collect()
            })
            .unwrap_or_default();
        self.next_generation += 1;
        let generation = self.next_generation;
        let tx = self.tx.clone();
        let name = id.to_owned();
        let listener: Listener = Arc::new(move |said| {
            tx.send(Message::Reply(name.clone(), generation, said))
                .is_ok()
        });
        let worker = Worker::start(id, &source, listener);
        worker.send(ToPage::Start { settings });
        if let Some(slot) = self.pages.get_mut(id) {
            slot.generation = generation;
            slot.worker = Some(worker);
            slot.stopped = None;
        }
    }

    fn setting(&self, where_in: SettingsIn, key: &Key) -> Setting {
        if where_in == SettingsIn::Stormdesk {
            Setting {
                key: key.id.clone(),
                value: self
                    .desk_values
                    .get(&key.id)
                    .cloned()
                    .unwrap_or_else(|| key.default.clone()),
                locked: self.desk_admin.locks(&key.id),
            }
        } else {
            Setting {
                key: key.id.clone(),
                value: self.store.get(key),
                locked: self.store.locked(&key.id),
            }
        }
    }

    pub fn control(&self, key_id: &str) -> Option<(Setting, Kind, String)> {
        let manifest = self.pages.get(&self.selected)?.manifest()?;
        let key = manifest.settings.iter().find(|k| k.id == key_id)?;
        Some((
            self.setting(manifest.settings_in, key),
            key.kind.clone(),
            key.description.clone(),
        ))
    }

    fn send(&self, id: &str, message: ToPage) {
        if let Some(worker) = self.pages.get(id).and_then(|p| p.worker.as_ref()) {
            worker.send(message);
        }
    }

    pub fn grant(&mut self, allow: bool) {
        let Some((id, argument)) = self.pending.take() else {
            return;
        };
        if !allow {
            if let Some(slot) = self.pages.get_mut(&id) {
                slot.stopped = Some("Permission was not granted".into());
            }
        } else if let Some(slot) = self.pages.get(&id)
            && let Some(m) = slot.manifest()
        {
            if let Err(why) = self.grants.grant(&id, &m.capabilities) {
                if let Some(p) = self.pages.get_mut(&id) {
                    p.stopped = Some(why.to_string());
                }
            } else {
                self.start(&id);
                if self.selected == id {
                    self.send(&id, ToPage::Event(Event::Opened { argument }));
                }
            }
        }
    }

    pub fn open(&mut self, id: &str, argument: Option<String>) {
        let target = if self.pages.get(id).is_some_and(Slot::visible) {
            id.to_owned()
        } else {
            search::ID.to_owned()
        };
        let arg = if target == search::ID && id != search::ID {
            Some(format!("{}{id}", search::NO_PAGE))
        } else {
            argument
        };
        if self.selected != target {
            self.send(&self.selected, ToPage::Event(Event::Left));
        }
        self.selected = target.clone();
        self.start(&target);
        if let Some((pending, waiting)) = &mut self.pending
            && pending == &target
        {
            *waiting = arg;
        } else {
            self.send(&target, ToPage::Event(Event::Opened { argument: arg }));
        }
    }

    pub fn event(&mut self, event: Event) {
        let id = self.selected.clone();
        if let Some(key) = self
            .pages
            .get(&id)
            .and_then(|p| p.manifest().map(|m| (p, m)))
            .and_then(|(p, m)| match &event {
                Event::Switched { id, .. }
                | Event::Chosen { id, .. }
                | Event::Number { id, .. }
                | Event::Edited { id, .. }
                | Event::Submitted { id, .. } => {
                    let mut shown = p
                        .view
                        .sections
                        .iter()
                        .flat_map(|s| &s.rows)
                        .chain(p.view.dialog.iter().flat_map(|d| &d.rows));
                    shown.find(
                        |row| matches!(&row.control, Control::Setting { key } if key == id),
                    )?;
                    m.settings
                        .iter()
                        .find(|k| &k.id == id)
                        .map(|k| (m.settings_in, k.clone()))
                }
                _ => None,
            })
        {
            let value = match &event {
                Event::Switched { on, .. } => Some(Value::Bool(*on)),
                Event::Chosen { index, .. } => {
                    if let Kind::Choice(all) = &key.1.kind {
                        all.get(*index).cloned().map(Value::Str)
                    } else {
                        None
                    }
                }
                Event::Number { value, .. } => Some(Value::Int(*value)),
                Event::Submitted { text, .. } => key.1.parse(text),
                _ => None,
            };
            if let Some(value) = value {
                self.set(&id, &key.1.id, value);
            }
            return;
        }
        self.send(&id, ToPage::Event(event));
    }

    pub fn step_number(&mut self, id: &str, increase: bool) {
        let Some(slot) = self.pages.get(&self.selected) else {
            return;
        };
        let shown = slot
            .view
            .sections
            .iter()
            .flat_map(|s| &s.rows)
            .chain(slot.view.dialog.iter().flat_map(|d| &d.rows));
        let Some(row) = shown.into_iter().find(|row| {
            row.id == id || matches!(&row.control, Control::Setting { key } if key == id)
        }) else {
            return;
        };
        if !row.enabled {
            return;
        }
        let bounds = match &row.control {
            Control::Number {
                value,
                min,
                max,
                step,
            } => Some((*value, *min, *max, *step)),
            Control::Setting { key } => self.control(key).and_then(|(setting, kind, _)| {
                if let (Value::Int(value), Kind::Int { min, max, step }) = (setting.value, kind) {
                    if setting.locked {
                        None
                    } else {
                        Some((value, min, max, step))
                    }
                } else {
                    None
                }
            }),
            _ => None,
        };
        let Some((value, min, max, step)) = bounds else {
            return;
        };
        let next = if increase {
            value.saturating_add(step.max(1)).min(max)
        } else {
            value.saturating_sub(step.max(1)).max(min)
        };
        if next != value {
            self.event(Event::Number {
                id: id.into(),
                value: next,
            });
        }
    }

    fn set(&mut self, id: &str, key_id: &str, value: Value) {
        let key = self.pages.get(id).and_then(Slot::manifest).and_then(|m| {
            m.settings
                .iter()
                .find(|k| k.id == key_id)
                .map(|k| (m.settings_in, k.clone()))
        });
        let Some((where_in, key)) = key else {
            return;
        };
        if !key.accepts(&value) {
            return;
        }
        match where_in {
            SettingsIn::Stormsettings => match self.store.set(&key, &value) {
                Ok(()) => self.send(
                    id,
                    ToPage::Event(Event::Setting(self.setting(where_in, &key))),
                ),
                Err(why) => {
                    if let Some(slot) = self.pages.get_mut(id) {
                        slot.stopped = Some(why.to_string());
                    }
                }
            },
            SettingsIn::Stormdesk => {
                if self.desk_admin.locks(&key.id) {
                    if let Some(slot) = self.pages.get_mut(id) {
                        slot.stopped = Some(format!("{} is locked by the administrator", key.id));
                    }
                    return;
                }
                let tx = self.tx.clone();
                let page = id.to_owned();
                self.desk
                    .store(key.id.clone(), value.to_string(), move |why| {
                        let _ = tx.send(Message::DeskFailed(page, why));
                    });
            }
        }
    }

    pub fn poll(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Scan(found) => self.reconcile(found),
                Message::Reply(id, generation, said) => {
                    if !self
                        .pages
                        .get(&id)
                        .is_some_and(|slot| slot.generation == generation)
                    {
                        continue;
                    }
                    match said {
                        Said::Stopped(why) => {
                            if let Some(slot) = self.pages.get_mut(&id) {
                                slot.worker = None;
                                slot.stopped = Some(why);
                            }
                        }
                        Said::Page(answer) => match answer {
                            FromPage::Available(available) => {
                                if let Some(slot) = self.pages.get_mut(&id) {
                                    slot.available = available;
                                }
                                let entries = self
                                    .pages
                                    .values()
                                    .filter(|p| p.visible())
                                    .filter_map(Slot::manifest)
                                    .map(search::Entry::from)
                                    .collect();
                                *self.index.lock().unwrap_or_else(PoisonError::into_inner) =
                                    entries;
                                self.send(search::ID, ToPage::Event(Event::Woken));
                            }
                            FromPage::View(view) => {
                                if let Some(slot) = self.pages.get_mut(&id) {
                                    slot.view = view;
                                }
                            }
                            FromPage::Set { key, value } => self.set(&id, &key, value),
                            FromPage::Open { page, argument } => self.open(&page, argument),
                        },
                    }
                }
                Message::Desk(key, text) => {
                    if let Some((id, key)) = self.pages.iter().find_map(|(id, slot)| {
                        slot.manifest()
                            .filter(|m| m.settings_in == SettingsIn::Stormdesk)
                            .and_then(|m| {
                                m.settings
                                    .iter()
                                    .find(|k| k.id == key)
                                    .map(|k| (id.clone(), k.clone()))
                            })
                    }) && let Some(value) = key.parse(&text)
                    {
                        self.desk_values.insert(key.id.clone(), value);
                        self.send(
                            &id,
                            ToPage::Event(Event::Setting(
                                self.setting(SettingsIn::Stormdesk, &key),
                            )),
                        );
                    }
                }
                Message::DeskFailed(id, why) => {
                    if let Some(slot) = self.pages.get_mut(&id) {
                        slot.stopped = Some(why);
                    }
                }
            }
        }
        if !self.pages.get(&self.selected).is_some_and(Slot::visible) {
            self.open(search::ID, None);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut nav = vec![Nav {
            id: search::ID.into(),
            title: "Search".into(),
            group: String::new(),
            icon: String::new(),
        }];
        let mut entries = self
            .pages
            .iter()
            .filter_map(|(id, s)| s.manifest().filter(|_| s.visible()).map(|m| (id, m)))
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            (a.1.group, a.1.order, &a.1.title).cmp(&(b.1.group, b.1.order, &b.1.title))
        });
        nav.extend(entries.into_iter().map(|(id, m)| Nav {
            id: id.clone(),
            title: m.title.clone(),
            group: m.group.title().into(),
            icon: m.icon.clone(),
        }));
        nav.push(Nav {
            id: about::ID.into(),
            title: "About Settings".into(),
            group: String::new(),
            icon: String::new(),
        });
        let slot = self.pages.get(&self.selected);
        let mut view = slot.map(|p| p.view.clone()).unwrap_or_default();
        if let Some(reason) = slot.and_then(|p| p.stopped.as_ref()) {
            view.status = Some(stormsettings_api::Status {
                level: stormsettings_api::Level::Error,
                text: reason.clone(),
            });
        }
        Snapshot {
            selected: self.selected.clone(),
            title: slot.map_or_else(|| "Search".into(), |s| s.title(&self.selected)),
            nav,
            view,
            pending: self.pending.as_ref().and_then(|(id, _)| {
                self.pages.get(id).and_then(Slot::manifest).map(|m| {
                    (
                        m.title.clone(),
                        m.capabilities.iter().map(Capability::describe).collect(),
                    )
                })
            }),
        }
    }

    pub fn restart(&mut self) {
        let id = self.selected.clone();
        if let Some(slot) = self.pages.get_mut(&id) {
            slot.worker = None;
            slot.stopped = None;
        }
        self.start(&id);
        self.send(&id, ToPage::Event(Event::Opened { argument: None }));
    }
    pub fn list(&self) -> Vec<(String, String)> {
        let mut list = self
            .pages
            .iter()
            .map(|(id, p)| {
                (
                    id.clone(),
                    if let Some(why) = &p.stopped {
                        format!("stopped: {why}")
                    } else if !p.visible() {
                        "hidden".into()
                    } else {
                        "available".into()
                    },
                )
            })
            .collect::<Vec<_>>();
        list.extend(
            self.about
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .refused
                .iter()
                .map(|(dir, why)| (dir.clone(), format!("refused: {why}"))),
        );
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "stormsettings-core-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn page(root: &Path, folder: &str, id: &str, requires: &str, key: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(
            "id = \"{id}\"\ntitle = \"{id}\"\nversion = \"1\"\napi-version = \"0.2\"\nkind = \"native\"\nprogram = \"/bin/true\"\ngroup = \"network\"\n{requires}\n[[setting]]\nid = \"{key}\"\ntype = \"bool\"\ndefault = true\ndescription = \"{id} enabled\"\n"
        );
        std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    }

    #[test]
    fn set_107_108_109_110_live_conflicts_backend_and_deep_link() {
        let root = fixture();
        page(&root, "a", "wifi", "", "wifi.enabled");
        page(&root, "b", "wifi", "", "other.enabled");
        page(&root, "c", "other", "", "wifi.enabled");
        let absent = root.join("backend");
        page(
            &root,
            "d",
            "radio",
            &format!("[requires]\npaths = [\"{}\"]", absent.display()),
            "radio.enabled",
        );
        let mut core = Core::new(Dirs {
            system: vec![root.clone()],
            user: None,
        });
        assert!(core.pages.contains_key("wifi"));
        assert!(!core.pages.contains_key("other"));
        assert_eq!(core.about.lock().unwrap().refused.len(), 2);
        core.tx
            .send(Message::Reply(
                "wifi".into(),
                0,
                Said::Page(FromPage::Available(false)),
            ))
            .unwrap();
        core.poll();
        assert!(core.pages.get("wifi").is_some_and(Slot::visible));
        core.open("radio", None);
        assert_eq!(core.selected, search::ID);
        assert!(core.pages.get("radio").is_some_and(|p| !p.visible()));
        std::fs::write(&absent, "ready").unwrap();
        core.rescan();
        assert!(core.pages.get("radio").is_some_and(Slot::visible));
        core.open("radio", Some("station".into()));
        assert_eq!(core.selected, "radio");
        std::fs::remove_dir_all(root.join("d")).unwrap();
        core.rescan();
        assert_eq!(core.selected, search::ID);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_106_user_native_is_refused() {
        let root = fixture();
        page(&root, "native", "native", "", "native.enabled");
        let core = Core::new(Dirs {
            system: vec![],
            user: Some(root.clone()),
        });
        assert!(!core.pages.contains_key("native"));
        assert_eq!(core.about.lock().unwrap().refused.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_107_duplicate_fallback_uses_new_payload() {
        let root = fixture();
        page(&root, "a", "wifi", "", "wifi.enabled");
        page(&root, "b", "wifi", "", "wifi.enabled");
        for folder in ["a", "b"] {
            let dir = root.join(folder);
            let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
            let manifest = manifest.replace("/bin/true", "run");
            std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
            std::fs::write(dir.join("run"), b"program").unwrap();
        }
        let mut core = Core::new(Dirs {
            system: vec![root.clone()],
            user: None,
        });
        assert_eq!(
            core.pages["wifi"].installed.as_ref().unwrap().payload,
            root.join("a/run")
        );
        let fallback_stamp = core
            .dirs
            .scan()
            .into_iter()
            .find(|found| found.dir == root.join("b"))
            .unwrap()
            .page
            .unwrap()
            .stamp;
        core.pages
            .get_mut("wifi")
            .unwrap()
            .installed
            .as_mut()
            .unwrap()
            .stamp = fallback_stamp;
        std::fs::remove_dir_all(root.join("a")).unwrap();
        core.rescan();
        assert_eq!(
            core.pages["wifi"].installed.as_ref().unwrap().payload,
            root.join("b/run")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_106_110_granted_page_keeps_deep_link_argument() {
        let root = fixture();
        let dir = root.join("radio");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            "id = \"radio\"\ntitle = \"Radio\"\nversion = \"1\"\napi-version = \"0.2\"\nkind = \"settings-page\"\ngroup = \"network\"\ncapabilities = [\"session-bus:org.example.Radio\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("extension.wasm"), b"component").unwrap();
        let mut core = Core::new(Dirs {
            system: vec![],
            user: Some(root.clone()),
        });
        core.open("radio", Some("station-7".into()));
        assert_eq!(
            core.pending,
            Some(("radio".into(), Some("station-7".into())))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_120_122_sidebar_and_list_include_discovered_pages() {
        let root = fixture();
        page(&root, "z", "zulu", "", "zulu.enabled");
        page(&root, "a", "alpha", "", "alpha.enabled");
        let core = Core::new(Dirs {
            system: vec![root.clone()],
            user: None,
        });
        let ids = core
            .snapshot()
            .nav
            .into_iter()
            .map(|n| n.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, ["search", "alpha", "zulu", "about"]);
        assert!(
            core.list()
                .iter()
                .any(|(id, state)| id == "alpha" && state == "available")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_112_113_114_window_events_store_keys_and_honor_locks() {
        let root = fixture();
        page(&root, "wifi", "wifi", "", "wifi.enabled");
        let mut core = Core::new(Dirs {
            system: vec![root.clone()],
            user: None,
        });
        let admin = root.join("admin");
        let file = root.join("user/settings.toml");
        core.store = Store::open(&admin, file.clone());
        core.open("wifi", None);
        if let Some(slot) = core.pages.get_mut("wifi") {
            slot.view = View::new().section(
                stormsettings_api::Section::new("")
                    .row(stormsettings_api::Row::setting("wifi.enabled")),
            );
        }
        assert_eq!(
            core.control("wifi.enabled").map(|c| c.0.value),
            Some(Value::Bool(true))
        );
        core.event(Event::Switched {
            id: "wifi.enabled".into(),
            on: false,
        });
        assert_eq!(
            core.control("wifi.enabled").map(|c| c.0.value),
            Some(Value::Bool(false))
        );
        assert!(std::fs::read_to_string(&file).unwrap().contains("false"));
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("locks.toml"), "locked = [\"wifi.enabled\"]\n").unwrap();
        core.store = Store::open(&admin, file);
        assert!(core.control("wifi.enabled").is_some_and(|c| c.0.locked));
        core.event(Event::Switched {
            id: "wifi.enabled".into(),
            on: true,
        });
        assert_eq!(
            core.control("wifi.enabled").map(|c| c.0.value),
            Some(Value::Bool(true))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_115_stormdesk_locked_key_is_disabled() {
        let root = fixture();
        page(
            &root,
            "desk",
            "desk",
            "settings-in = \"stormdesk\"",
            "panel.enabled",
        );
        let admin = root.join("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("locks.toml"), "locked = [\"panel.enabled\"]\n").unwrap();
        let mut core = Core::new(Dirs {
            system: vec![root.clone()],
            user: None,
        });
        core.desk_admin = Admin::load(&admin);
        core.open("desk", None);
        assert!(core.control("panel.enabled").is_some_and(|c| c.0.locked));
        core.set("desk", "panel.enabled", Value::Bool(false));
        assert!(core.snapshot().view.status.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }
}
