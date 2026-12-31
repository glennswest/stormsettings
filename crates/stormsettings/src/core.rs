//! Page selection, discovery, settings and worker replies. The window only presents snapshots.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc::{self, Receiver, Sender}};

use stormsettings_api::{Capability, Control, Event, FromPage, Group, Key, Kind, Manifest, PageKind, Setting, SettingsIn, ToPage, Value, View};
use stormsettings_api::store::{Store, ADMIN_DIR, USER_FILE};

use crate::{about, bus, discover::{Dirs, Found, Installed, Origin}, grants::{Grants, FILE as GRANTS_FILE}, search, worker::{Listener, Said, Source, Worker}};

#[derive(Debug, Clone)]
pub struct Nav { pub id: String, pub title: String, pub group: String, pub icon: String }

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub selected: String,
    pub title: String,
    pub nav: Vec<Nav>,
    pub view: View,
    pub pending: Option<(String, Vec<String>)>,
}

#[derive(Debug)]
struct Slot {
    installed: Option<Installed>,
    source: Source,
    worker: Option<Worker>,
    available: bool,
    view: View,
    stopped: Option<String>,
    origin: Origin,
}

impl Slot {
    fn manifest(&self) -> Option<&Manifest> { self.installed.as_ref().map(|p| &p.manifest) }
    fn title(&self, id: &str) -> String { self.manifest().map_or_else(|| match id { "search" => "Search", _ => "About Settings" }.into(), |m| m.title.clone()) }
    fn visible(&self) -> bool { self.installed.as_ref().is_none_or(|p| p.met) && self.available }
}

#[derive(Debug)]
enum Message { Reply(String, Said), Scan(Vec<Found>), Desk(String, String), DeskFailed(String) }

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
    desk_values: BTreeMap<String, Value>,
    pending: Option<String>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    scan: Vec<Found>,
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
}
fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"))
}
fn home() -> PathBuf { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")) }

pub fn dirs(extra: Option<PathBuf>) -> Dirs {
    let mut system = crate::discover::SYSTEM_DIRS.iter().map(PathBuf::from).collect::<Vec<_>>();
    if let Some(extra) = extra { system.push(extra); }
    Dirs { system, user: Some(data_home().join(crate::discover::USER_DIR)) }
}

impl Core {
    pub fn new(dirs: Dirs) -> Self {
        let (tx, rx) = mpsc::channel();
        let index = Arc::new(Mutex::new(Vec::new()));
        let about = Arc::new(Mutex::new(about::Pages::default()));
        let mut pages = BTreeMap::new();
        pages.insert(search::ID.into(), Slot { installed: None, source: Source::BuiltIn(Arc::new({ let index = index.clone(); move || Box::new(search::Search::new(index.clone())) })), worker: None, available: true, view: View::new(), stopped: None, origin: Origin::BuiltIn });
        pages.insert(about::ID.into(), Slot { installed: None, source: Source::BuiltIn(Arc::new({ let about = about.clone(); move || Box::new(about::About(about.clone())) })), worker: None, available: true, view: View::new(), stopped: None, origin: Origin::BuiltIn });
        let store = Store::open(Path::new(ADMIN_DIR), config_home().join(USER_FILE));
        let grants = Grants::open(config_home().join(GRANTS_FILE));
        let mut core = Self { dirs, pages, selected: search::ID.into(), index, about, store, grants, desk: bus::Desk::default(), desk_values: BTreeMap::new(), pending: None, tx, rx, scan: Vec::new() };
        core.rescan();
        core.start(search::ID);
        core.open(search::ID, None);
        core
    }

    pub fn rescan(&mut self) { self.reconcile(self.dirs.scan()); }

    pub fn watch(&self) -> Sender<()> {
        let (stop, rx) = mpsc::channel();
        let dirs = self.dirs.clone();
        let last = self.scan.clone();
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new().name("page discovery".into()).spawn(move || dirs.watch(last, &rx, |found| { let _ = tx.send(Message::Scan(found)); }));
        stop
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
                        let why = if duplicate { format!("the page id {id} is already in use") } else { format!("the key {} is already in use", key_conflict.map_or("", |k| &k.id)) };
                        refused.push((entry.dir.display().to_string(), why));
                        continue;
                    }
                    ids.insert(id.clone());
                    keys.extend(page.manifest.settings.iter().map(|k| k.id.clone()));
                    accepted.insert(id, (page, entry.origin));
                }
            }
        }
        self.pages.retain(|id, _| id == search::ID || id == about::ID || accepted.contains_key(id));
        for (id, (page, origin)) in accepted {
            let same = self.pages.get(&id).and_then(Slot::manifest).is_some_and(|m| m == &page.manifest) && self.pages.get(&id).and_then(|s| s.installed.as_ref()).is_some_and(|p| p.stamp == page.stamp && p.met == page.met);
            if same { continue; }
            let source = match page.manifest.kind {
                PageKind::Native => Source::Program(page.payload.clone()),
                PageKind::SettingsPage => Source::Wasm(page.payload.clone(), page.manifest.capabilities.clone()),
            };
            let probe = page.manifest.probe;
            let met = page.met;
            self.pages.insert(id.clone(), Slot { installed: Some(page), source, worker: None, available: !probe, view: View::new(), stopped: None, origin });
            if probe && met { self.start(&id); }
        }
        if !self.pages.get(&self.selected).is_some_and(Slot::visible) { self.open(search::ID, None); }
        let entries = self.pages.values().filter(|p| p.visible()).filter_map(Slot::manifest).map(search::Entry::from).collect();
        *self.index.lock().unwrap_or_else(PoisonError::into_inner) = entries;
        let mut about = self.about.lock().unwrap_or_else(PoisonError::into_inner);
        about.loaded = self.pages.iter().filter_map(|(id, p)| p.manifest().map(|m| (format!("{} ({id})", m.title), m.version.clone()))).collect();
        about.refused = refused;
        about.broken = self.store.admin().broken().map(ToOwned::to_owned);
        drop(about);
        self.send(about::ID, ToPage::Event(Event::Woken));
        self.send(search::ID, ToPage::Event(Event::Woken));
    }

    fn start(&mut self, id: &str) {
        let Some(slot) = self.pages.get(id) else { return; };
        if slot.worker.is_some() || !slot.installed.as_ref().is_none_or(|p| p.met) { return; }
        if slot.origin == Origin::User && let Some(m) = slot.manifest() {
            if !self.grants.allow(id, &m.capabilities) { self.pending = Some(id.into()); return; }
        }
        let source = slot.source.clone();
        let settings = slot.manifest().map(|m| m.settings.iter().map(|k| self.setting(m.settings_in, k)).collect()).unwrap_or_default();
        let tx = self.tx.clone();
        let name = id.to_owned();
        let listener: Listener = Arc::new(move |said| tx.send(Message::Reply(name.clone(), said)).is_ok());
        let worker = Worker::start(id, &source, listener);
        worker.send(ToPage::Start { settings });
        if let Some(slot) = self.pages.get_mut(id) { slot.worker = Some(worker); slot.stopped = None; }
    }

    fn setting(&self, where_in: SettingsIn, key: &Key) -> Setting {
        if where_in == SettingsIn::Stormdesk {
            Setting { key: key.id.clone(), value: self.desk_values.get(&key.id).cloned().unwrap_or_else(|| key.default.clone()), locked: false }
        } else {
            Setting { key: key.id.clone(), value: self.store.get(key), locked: self.store.locked(&key.id) }
        }
    }

    fn send(&self, id: &str, message: ToPage) {
        if let Some(worker) = self.pages.get(id).and_then(|p| p.worker.as_ref()) { worker.send(message); }
    }

    pub fn grant(&mut self, allow: bool) {
        let Some(id) = self.pending.take() else { return; };
        if allow && let Some(slot) = self.pages.get(&id) && let Some(m) = slot.manifest() {
            if let Err(why) = self.grants.grant(&id, &m.capabilities) { if let Some(p) = self.pages.get_mut(&id) { p.stopped = Some(why.to_string()); } }
            else { self.start(&id); }
        }
    }

    pub fn open(&mut self, id: &str, argument: Option<String>) {
        let target = if self.pages.get(id).is_some_and(Slot::visible) { id.to_owned() } else { search::ID.to_owned() };
        let arg = if target == search::ID && id != search::ID { Some(format!("{}{id}", search::NO_PAGE)) } else { argument };
        if self.selected != target { self.send(&self.selected, ToPage::Event(Event::Left)); }
        self.selected = target.clone();
        self.start(&target);
        self.send(&target, ToPage::Event(Event::Opened { argument: arg }));
    }

    pub fn event(&mut self, event: Event) {
        let id = self.selected.clone();
        if let Some(key) = self.pages.get(&id).and_then(|p| p.manifest()).and_then(|m| match &event { Event::Switched { id, .. } | Event::Chosen { id, .. } | Event::Number { id, .. } | Event::Edited { id, .. } | Event::Submitted { id, .. } => m.settings.iter().find(|k| &k.id == id).map(|k| (m.settings_in, k.clone())), _ => None }) {
            let value = match &event {
                Event::Switched { on, .. } => Some(Value::Bool(*on)),
                Event::Chosen { index, .. } => if let Kind::Choice(all) = &key.1.kind { all.get(*index).cloned().map(Value::Str) } else { None },
                Event::Number { value, .. } => Some(Value::Int(*value)),
                Event::Edited { text, .. } | Event::Submitted { text, .. } => key.1.parse(text),
                _ => None,
            };
            if let Some(value) = value { self.set(&id, &key.1.id, value); }
            return;
        }
        self.send(&id, ToPage::Event(event));
    }

    fn set(&mut self, id: &str, key_id: &str, value: Value) {
        let key = self.pages.get(id).and_then(Slot::manifest).and_then(|m| m.settings.iter().find(|k| k.id == key_id).map(|k| (m.settings_in, k.clone())));
        let Some((where_in, key)) = key else { return; };
        if !key.accepts(&value) { return; }
        match where_in {
            SettingsIn::Stormsettings => match self.store.set(&key, &value) {
                Ok(()) => self.send(id, ToPage::Event(Event::Setting(self.setting(where_in, &key)))),
                Err(why) => if let Some(slot) = self.pages.get_mut(id) { slot.stopped = Some(why.to_string()); },
            },
            SettingsIn::Stormdesk => {
                let tx = self.tx.clone();
                self.desk.store(key.id.clone(), value.to_string(), move |why| { let _ = tx.send(Message::DeskFailed(why)); });
            }
        }
    }

    pub fn poll(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Scan(found) => self.reconcile(found),
                Message::Reply(id, Said::Stopped(why)) => if let Some(slot) = self.pages.get_mut(&id) { slot.worker = None; slot.stopped = Some(why); },
                Message::Reply(id, Said::Page(answer)) => match answer {
                    FromPage::Available(available) => { if let Some(slot) = self.pages.get_mut(&id) { slot.available = available; } },
                    FromPage::View(view) => { if let Some(slot) = self.pages.get_mut(&id) { slot.view = view; } },
                    FromPage::Set { key, value } => self.set(&id, &key, value),
                    FromPage::Open { page, argument } => self.open(&page, argument),
                },
                Message::Desk(key, text) => {
                    if let Some((id, key)) = self.pages.iter().find_map(|(id, slot)| slot.manifest().filter(|m| m.settings_in == SettingsIn::Stormdesk).and_then(|m| m.settings.iter().find(|k| k.id == key).map(|k| (id.clone(), k.clone())))) {
                        if let Some(value) = key.parse(&text) { self.desk_values.insert(key.id.clone(), value); self.send(&id, ToPage::Event(Event::Setting(self.setting(SettingsIn::Stormdesk, &key)))); }
                    }
                },
                Message::DeskFailed(why) => if let Some(slot) = self.pages.get_mut(&self.selected) { slot.stopped = Some(why); },
            }
        }
        if !self.pages.get(&self.selected).is_some_and(Slot::visible) { self.open(search::ID, None); }
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut nav = vec![Nav { id: search::ID.into(), title: "Search".into(), group: String::new(), icon: String::new() }];
        let mut entries = self.pages.iter().filter_map(|(id, s)| s.manifest().filter(|_| s.visible()).map(|m| (id, m)) ).collect::<Vec<_>>();
        entries.sort_by(|a,b| (a.1.group, a.1.order, &a.1.title).cmp(&(b.1.group, b.1.order, &b.1.title)));
        nav.extend(entries.into_iter().map(|(id,m)| Nav { id: id.clone(), title: m.title.clone(), group: m.group.title().into(), icon: m.icon.clone() }));
        nav.push(Nav { id: about::ID.into(), title: "About Settings".into(), group: String::new(), icon: String::new() });
        let slot = self.pages.get(&self.selected);
        let mut view = slot.map(|p| p.view.clone()).unwrap_or_default();
        if let Some(reason) = slot.and_then(|p| p.stopped.as_ref()) {
            view.status = Some(stormsettings_api::Status { level: stormsettings_api::Level::Error, text: reason.clone() });
        }
        Snapshot { selected: self.selected.clone(), title: slot.map_or_else(|| "Search".into(), |s| s.title(&self.selected)), nav, view, pending: self.pending.as_ref().and_then(|id| self.pages.get(id).and_then(Slot::manifest).map(|m| (m.title.clone(), m.capabilities.iter().map(Capability::describe).collect()))) }
    }

    pub fn restart(&mut self) { let id = self.selected.clone(); if let Some(slot) = self.pages.get_mut(&id) { slot.worker = None; slot.stopped = None; } self.start(&id); self.send(&id, ToPage::Event(Event::Opened { argument: None })); }
    pub fn list(&self) -> Vec<(String, String)> { self.pages.iter().map(|(id,p)| (id.clone(), if let Some(why) = &p.stopped { format!("stopped: {why}") } else if !p.visible() { "hidden".into() } else { "available".into() })).collect() }
}
