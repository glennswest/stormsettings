//! Page selection, discovery, settings and worker replies. The window only presents snapshots.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    mpsc::{self, Receiver, Sender},
};
use std::time::{Duration, Instant};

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
    /// The settings keys the view shows, with their values, kinds and descriptions.
    pub settings: BTreeMap<String, (Setting, Kind, String)>,
    /// The page runs no more; it can be started again.
    pub stopped: bool,
}

/// The most answers of one page that wait to be shown (SET-118); the page waits with the next.
const WAITING: usize = 16;

/// The most messages taken in one [`Core::poll`], so that the window goes on between them.
const AT_ONCE: usize = 256;

/// How long the pages have to end when Settings closes. More than [`crate::worker`] gives a program
/// before it kills it, and less than another Settings waits for this one.
const TO_CLOSE: Duration = Duration::from_millis(2500);

/// Counts the answers of one page that wait.
#[derive(Debug, Default)]
struct Gate {
    waiting: Mutex<usize>,
    fewer: Condvar,
}

impl Gate {
    /// Wait for a place. It is free again when the pass is dropped, with its message.
    fn enter(self: &Arc<Self>) -> Pass {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let mut waiting = self
            .fewer
            .wait_while(waiting, |n| *n >= WAITING)
            .unwrap_or_else(PoisonError::into_inner);
        *waiting += 1;
        Pass(self.clone())
    }
}

#[derive(Debug)]
struct Pass(Arc<Gate>);

impl Drop for Pass {
    fn drop(&mut self) {
        let mut waiting = self
            .0
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *waiting = waiting.saturating_sub(1);
        self.0.fewer.notify_one();
    }
}

#[derive(Debug)]
struct Slot {
    generation: u64,
    installed: Option<Installed>,
    source: Source,
    worker: Option<Worker>,
    available: bool,
    /// It has said whether it is available, or stopped.
    answered: bool,
    view: View,
    stopped: Option<String>,
    /// Why a setting of the page was not stored; the page itself goes on.
    refused: Option<String>,
    origin: Origin,
}

impl Slot {
    fn new(source: Source, origin: Origin, installed: Option<Installed>, available: bool) -> Self {
        Self {
            generation: 0,
            installed,
            source,
            worker: None,
            available,
            answered: false,
            view: View::new(),
            stopped: None,
            refused: None,
            origin,
        }
    }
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
    /// Whether a probed page has yet to say if it is available.
    fn undecided(&self) -> bool {
        self.installed
            .as_ref()
            .is_some_and(|p| p.met && p.manifest.probe)
            && !self.answered
            && self.stopped.is_none()
    }
    fn visible(&self) -> bool {
        self.installed.as_ref().is_none_or(|p| p.met) && self.available
    }
}

#[derive(Debug)]
enum Message {
    Reply(String, u64, Said, Pass),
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
    /// The page to open once it says it is available (SET-110), and its argument.
    wanted: Option<(String, Option<String>)>,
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

/// Where the settings are kept.
#[derive(Debug, Clone)]
pub struct Places {
    /// The administrator's files (SET-113).
    pub admin: PathBuf,
    /// The administrator's files of stormdesk (SET-115).
    pub desk_admin: PathBuf,
    /// The user's configuration directory.
    pub config: PathBuf,
    pub desk: bus::Desk,
}

impl Places {
    pub fn system() -> Self {
        Self {
            admin: ADMIN_DIR.into(),
            desk_admin: "/etc/stormdesk/settings.d".into(),
            config: config_home(),
            desk: bus::Desk::default(),
        }
    }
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
    pub fn new(dirs: Dirs, places: Places) -> Self {
        let (tx, rx) = mpsc::channel();
        let index = Arc::new(Mutex::new(Vec::new()));
        let about = Arc::new(Mutex::new(about::Pages::default()));
        let built_in = |make: crate::worker::Make| {
            Slot::new(Source::BuiltIn(make), Origin::BuiltIn, None, true)
        };
        let pages = BTreeMap::from([
            (
                search::ID.to_owned(),
                built_in({
                    let index = index.clone();
                    Arc::new(move || Box::new(search::Search::new(index.clone())))
                }),
            ),
            (
                about::ID.to_owned(),
                built_in({
                    let about = about.clone();
                    Arc::new(move || Box::new(about::About(about.clone())))
                }),
            ),
        ]);
        let store = Store::open(&places.admin, places.config.join(USER_FILE));
        let grants = Grants::open(places.config.join(GRANTS_FILE));
        let mut core = Self {
            dirs,
            pages,
            selected: search::ID.into(),
            index,
            about,
            store,
            grants,
            desk: places.desk,
            desk_admin: Admin::load(&places.desk_admin),
            desk_values: BTreeMap::new(),
            followed: BTreeSet::new(),
            pending: None,
            wanted: None,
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
        if self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| !self.pages.contains_key(id))
        {
            self.pending = None;
        }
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
            let mut slot = Slot::new(source, origin, Some(page), !probe);
            slot.generation = self.next_generation;
            self.pages.insert(id.clone(), slot);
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
        if let Some((id, _)) = &self.wanted
            && !self.pages.contains_key(id)
        {
            let id = id.clone();
            self.decided(&id);
        }
        self.ask_next();
        let shown = self.pages.get(&self.selected);
        if shown.is_some_and(|p| !p.visible() && p.undecided()) {
            // It was replaced, and is shown again once the new one has answered.
            let id = self.selected.clone();
            self.open(&id, None);
        } else if !shown.is_some_and(Slot::visible) {
            self.open(search::ID, None);
        }
        self.reindex();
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
    }

    /// Have Search find the pages there are now, and show them.
    fn reindex(&self) {
        let entries = self
            .pages
            .values()
            .filter(|p| p.visible())
            .filter_map(Slot::manifest)
            .map(search::Entry::from)
            .collect();
        *self.index.lock().unwrap_or_else(PoisonError::into_inner) = entries;
        self.send(search::ID, ToPage::Event(Event::Woken));
    }

    /// Start the probed pages that waited while the user was asked about another.
    fn ask_next(&mut self) {
        let waiting = self
            .pages
            .iter()
            .filter(|(_, p)| p.worker.is_none() && p.stopped.is_none())
            .filter(|(_, p)| p.manifest().is_some_and(|m| m.probe))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in waiting {
            if self.pending.is_some() {
                return;
            }
            self.start(&id);
        }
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
            // One is asked about at a time, the page shown first.
            if self.pending.is_none() || self.selected == id {
                self.pending = Some((id.into(), None));
            }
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
        let gate = Arc::new(Gate::default());
        let listener: Listener = Arc::new(move |said| {
            let pass = gate.enter();
            tx.send(Message::Reply(name.clone(), generation, said, pass))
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
            self.decided(&id);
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
        self.ask_next();
    }

    pub fn open(&mut self, id: &str, argument: Option<String>) {
        self.wanted = None;
        if self
            .pages
            .get(id)
            .is_some_and(|p| !p.visible() && p.undecided())
        {
            // Search is shown until the page has answered.
            self.open(search::ID, None);
            self.wanted = Some((id.to_owned(), argument));
            return;
        }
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
        if let Some(slot) = self.pages.get_mut(&target) {
            slot.refused = None;
        }
        self.start(&target);
        if let Some((pending, waiting)) = &mut self.pending
            && pending == &target
        {
            *waiting = arg;
        } else {
            self.send(&target, ToPage::Event(Event::Opened { argument: arg }));
        }
    }

    /// Open the page that was asked for before it had answered, now that it has.
    fn decided(&mut self, id: &str) {
        if self.wanted.as_ref().is_some_and(|(wanted, _)| wanted == id)
            && let Some((page, argument)) = self.wanted.take()
        {
            self.open(&page, argument);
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
            SettingsIn::Stormsettings => {
                let refused = self.store.set(&key, &value).err().map(|e| e.to_string());
                if refused.is_none() {
                    let setting = self.setting(where_in, &key);
                    self.send(id, ToPage::Event(Event::Setting(setting)));
                }
                if let Some(slot) = self.pages.get_mut(id) {
                    slot.refused = refused;
                }
            }
            SettingsIn::Stormdesk => {
                if self.desk_admin.locks(&key.id) {
                    if let Some(slot) = self.pages.get_mut(id) {
                        slot.refused = Some(format!("{} is locked by the administrator", key.id));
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
        for _ in 0..AT_ONCE {
            let Ok(message) = self.rx.try_recv() else {
                break;
            };
            match message {
                Message::Scan(found) => self.reconcile(found),
                Message::Reply(id, generation, said, _pass) => {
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
                                slot.answered = true;
                                slot.stopped = Some(why);
                            }
                            self.decided(&id);
                        }
                        Said::Page(answer) => match answer {
                            FromPage::Available(available) => {
                                if let Some(slot) = self.pages.get_mut(&id) {
                                    slot.available = available;
                                    slot.answered = true;
                                }
                                self.reindex();
                                self.decided(&id);
                            }
                            FromPage::View(view) => {
                                if let Some(slot) = self.pages.get_mut(&id) {
                                    slot.view = view;
                                }
                            }
                            FromPage::Set { key, value } => self.set(&id, &key, value),
                            // Only the page the user is on takes them to another.
                            FromPage::Open { page, argument } => {
                                if self.selected == id {
                                    self.open(&page, argument);
                                }
                            }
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
                        if let Some(slot) = self.pages.get_mut(&id) {
                            slot.refused = None;
                        }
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
                        slot.refused = Some(why);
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
        if let Some(reason) = slot.and_then(|p| p.stopped.as_ref().or(p.refused.as_ref())) {
            view.status = Some(stormsettings_api::Status {
                level: stormsettings_api::Level::Error,
                text: reason.clone(),
            });
        }
        let settings = view
            .rows()
            .filter_map(|row| match &row.control {
                Control::Setting { key } => Some((key.clone(), self.control(key)?)),
                _ => None,
            })
            .collect();
        Snapshot {
            settings,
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
            stopped: slot.is_some_and(|p| p.stopped.is_some()),
        }
    }

    /// Wait until every probed page has said whether it is available, for `--list`.
    pub fn settle(&mut self, most: Duration) {
        let until = Instant::now() + most;
        loop {
            self.poll();
            let asked = |p: &Slot| p.worker.is_some() && p.undecided();
            if !self.pages.values().any(asked) || Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Stop every page and wait for them, as Settings closes.
    pub fn close(&mut self) {
        // Nobody listens any more: a page that waits to be heard goes on, and ends.
        (self.tx, self.rx) = mpsc::channel();
        let ends = self
            .pages
            .values_mut()
            .filter_map(|p| p.worker.take())
            .filter_map(Worker::end)
            .collect::<Vec<_>>();
        let until = Instant::now() + TO_CLOSE;
        for end in ends {
            let _ = end.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }

    pub fn restart(&mut self) {
        let id = self.selected.clone();
        if let Some(slot) = self.pages.get_mut(&id) {
            slot.worker = None;
            slot.stopped = None;
            slot.refused = None;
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
    use crate::example::{self, Fixture, wait};
    use std::path::Path;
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

    fn places(root: &Path) -> Places {
        Places {
            admin: root.join("etc"),
            desk_admin: root.join("etc-desk"),
            config: root.join("config"),
            desk: bus::Desk::peer(format!("unix:path={}", root.join("bus").display())),
        }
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
        let mut core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
        assert!(core.pages.contains_key("wifi"));
        assert!(!core.pages.contains_key("other"));
        assert_eq!(core.about.lock().unwrap().refused.len(), 2);
        core.tx
            .send(Message::Reply(
                "wifi".into(),
                0,
                Said::Page(FromPage::Available(false)),
                Arc::new(Gate::default()).enter(),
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
        let core = Core::new(
            Dirs {
                system: vec![],
                user: Some(root.clone()),
            },
            places(&root),
        );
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
        let mut core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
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
        let mut core = Core::new(
            Dirs {
                system: vec![],
                user: Some(root.clone()),
            },
            places(&root),
        );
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
        let core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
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
        let mut core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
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
        let mut core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
        core.desk_admin = Admin::load(&admin);
        core.open("desk", None);
        assert!(core.control("panel.enabled").is_some_and(|c| c.0.locked));
        core.set("desk", "panel.enabled", Value::Bool(false));
        assert!(core.snapshot().view.status.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Take what the pages say until `step` gives something.
    fn until<T>(core: &mut Core, what: &str, mut step: impl FnMut(&Core) -> Option<T>) -> T {
        wait(what, || {
            core.poll();
            step(core)
        })
    }

    fn until_says(core: &mut Core, text: &str) {
        until(core, text, |core| {
            let status = core.snapshot().view.status;
            status.is_some_and(|s| s.text.contains(text)).then_some(())
        });
    }

    fn listed(core: &Core, id: &str) -> bool {
        core.snapshot().nav.iter().any(|n| n.id == id)
    }

    fn found(core: &Core, id: &str) -> bool {
        core.index.lock().unwrap().iter().any(|e| e.id == id)
    }

    fn argument(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn set_102_a_about_names_what_did_not_load() {
        let root = fixture();
        page(&root, "good", "good", "", "good.enabled");
        page(&root, "field", "field", "colour = 1", "field.enabled");
        page(&root, "name", "Bad Id", "", "name.enabled");
        page(&root, "old", "old", "", "old.enabled");
        page(&root, "value", "value", "", "value.enabled");
        for (folder, from, to) in [
            ("old", "api-version = \"0.2\"", "api-version = \"9.9\""),
            ("value", "default = true", "default = 3"),
        ] {
            let file = root.join(folder).join("manifest.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::write(file, text.replace(from, to)).unwrap();
        }
        let mut core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
        core.open(about::ID, None);
        let view = until(&mut core, "About Settings", |core| {
            let view = core.snapshot().view;
            (!view.sections.is_empty()).then_some(view)
        });
        let why = |folder: &str| {
            let dir = root.join(folder).display().to_string();
            let row = view.rows().find(|r| r.title == dir).unwrap();
            row.subtitle.clone()
        };
        assert!(why("field").contains("colour"));
        assert!(why("name").contains("Bad Id"));
        assert!(why("old").contains("9.9"));
        assert!(why("value").contains("value.enabled"));
        assert!(view.rows().any(|r| r.title == "good (good)"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_103_a_a_stopped_page_starts_again() {
        let fixture = Fixture::new();
        fixture.install_program("");
        let mut core = fixture.core();
        core.open("example", argument("do=end"));
        until_says(&mut core, "its program ended");
        assert!(core.snapshot().stopped);
        // Settings goes on.
        core.open(search::ID, None);
        assert!(!core.snapshot().stopped);
        core.open("example", argument("do=end"));
        until_says(&mut core, "its program ended");
        core.restart();
        core.open("example", argument("back"));
        until_says(&mut core, "Opened with back");
        assert!(!core.snapshot().stopped);
        core.close();
    }

    #[test]
    fn set_104_a_settings_answers_while_a_component_loops() {
        let fixture = Fixture::new();
        fixture.install_component("system", "");
        let mut core = fixture.core();
        core.open("example", None);
        until_says(&mut core, "Ready");
        core.open("example", argument("do=loop"));
        core.open(about::ID, None);
        until(&mut core, "About Settings", |core| {
            (!core.snapshot().view.sections.is_empty()).then_some(())
        });
        until(&mut core, "the end of the loop", |core| {
            core.pages["example"].stopped.clone()
        });
        core.open("example", argument("back"));
        until_says(&mut core, "Opened with back");
        core.close();
    }

    #[test]
    fn set_106_a_a_users_component_runs_once_allowed() {
        let fixture = Fixture::new();
        let files = fixture.path("user");
        let capability = format!("capabilities = [\"files:{}\"]", files.display());
        fixture.install_component("user", &capability);
        let mut core = fixture.core();
        core.open("example", argument("hello"));
        let (title, asked) = core.snapshot().pending.unwrap();
        assert_eq!(title, "Example");
        assert_eq!(asked, [format!("Read the files in {}", files.display())]);
        assert!(core.pages["example"].worker.is_none());
        core.grant(false);
        assert!(core.snapshot().pending.is_none() && core.snapshot().stopped);
        assert!(core.pages["example"].worker.is_none());
        core.open("example", argument("hello"));
        core.grant(true);
        until_says(&mut core, "Opened with hello");
        core.close();

        let mut again = fixture.core();
        again.open("example", argument("again"));
        assert!(again.snapshot().pending.is_none());
        until_says(&mut again, "Opened with again");
        again.close();
    }

    #[test]
    fn set_106_every_probed_page_is_asked_about() {
        let fixture = Fixture::new();
        for id in ["one", "two"] {
            let manifest = format!(
                "id = \"{id}\"\ntitle = \"{id}\"\nversion = \"1\"\napi-version = \"0.2\"\nkind = \"settings-page\"\ngroup = \"apps\"\nprobe = true\ncapabilities = [\"session-bus:org.example.Radio\"]\n"
            );
            fixture.install(&format!("user/{id}"), &manifest, Some(example::component()));
        }
        let mut core = fixture.core();
        let asked = |core: &Core| core.snapshot().pending.map(|(title, _)| title);
        assert_eq!(asked(&core).as_deref(), Some("one"));
        core.grant(false);
        assert_eq!(asked(&core).as_deref(), Some("two"));
        core.grant(true);
        assert_eq!(asked(&core), None);
        until(&mut core, "the page allowed", |core| {
            listed(core, "two").then_some(())
        });
        assert!(!listed(&core, "one"));
        core.close();
    }

    #[test]
    fn set_107_a_pages_come_change_and_go_while_settings_runs() {
        const SOON: Duration = Duration::from_secs(3);
        let fixture = Fixture::new();
        example::program();
        let mut core = fixture.core();
        let stop = core.watch();

        let start = Instant::now();
        fixture.install_program("");
        until(&mut core, "the new page", |core| {
            listed(core, "example").then_some(())
        });
        assert!(start.elapsed() < SOON);
        core.open("example", argument("the first"));
        until_says(&mut core, "Opened with the first");

        let start = Instant::now();
        fixture.install_program("order = 7");
        until_says(&mut core, "Ready");
        assert!(start.elapsed() < SOON);
        assert_eq!(core.selected, "example");

        let start = Instant::now();
        std::fs::remove_dir_all(fixture.path("system/example")).unwrap();
        until(&mut core, "the page to go", |core| {
            (!listed(core, "example")).then_some(())
        });
        assert!(start.elapsed() < SOON);
        assert_eq!(core.selected, search::ID);
        drop(stop);
        core.close();
    }

    #[test]
    fn set_109_a_a_probed_page_hides_and_returns() {
        let fixture = Fixture::new();
        fixture.install_program("probe = true");
        let mut core = fixture.core();
        assert!(!listed(&core, "example"));
        until(&mut core, "the probed page", |core| {
            (listed(core, "example") && found(core, "example")).then_some(())
        });
        core.open("example", argument("do=away"));
        until(&mut core, "the page to hide", |core| {
            (!listed(core, "example") && !found(core, "example")).then_some(())
        });
        assert_eq!(core.selected, search::ID);
        core.probe();
        until(&mut core, "the page to return", |core| {
            (listed(core, "example") && found(core, "example")).then_some(())
        });
        core.close();
    }

    #[test]
    fn set_110_a_a_deep_link_waits_for_a_probed_page() {
        let fixture = Fixture::new();
        fixture.install_program("probe = true");
        page(
            &fixture.path("system"),
            "gone",
            "gone",
            "probe = true",
            "gone.on",
        );
        let mut core = fixture.core();
        core.open("example", argument("hello"));
        assert_eq!(core.selected, search::ID);
        until_says(&mut core, "Opened with hello");
        assert_eq!(core.selected, "example");

        // It is replaced while it is shown.
        fixture.install_program("probe = true\norder = 7");
        core.rescan();
        assert_eq!(core.selected, search::ID);
        until_says(&mut core, "Ready");
        assert_eq!(core.selected, "example");

        for id in ["gone", "nowhere"] {
            core.open(id, argument("hello"));
            until_says(&mut core, &format!("There is no page \"{id}\""));
            assert_eq!(core.selected, search::ID);
        }

        // What the user opens meanwhile stays.
        let mut core = fixture.core();
        core.open("example", None);
        core.open(about::ID, None);
        until(&mut core, "the probed page", |core| {
            listed(core, "example").then_some(())
        });
        assert_eq!(core.selected, about::ID);
        core.close();
    }

    #[test]
    fn set_110_only_the_page_shown_opens_another() {
        let fixture = Fixture::new();
        fixture.install_program("");
        let mut core = fixture.core();
        core.open("example", None);
        until_says(&mut core, "Ready");
        core.open(about::ID, None);
        core.send(
            "example",
            ToPage::Event(Event::Clicked { id: "link".into() }),
        );
        core.send(
            "example",
            ToPage::Event(Event::Opened {
                argument: argument("done"),
            }),
        );
        until(&mut core, "the page's answers", |core| {
            let status = core.pages["example"].view.status.as_ref()?;
            (status.text == "Opened with done").then_some(())
        });
        assert_eq!(core.selected, about::ID);
        core.close();
    }

    #[test]
    fn set_113_a_a_failed_write_is_said_and_the_page_goes_on() {
        let fixture = Fixture::new();
        fixture.install_program("");
        let mut core = fixture.core();
        core.open("example", None);
        until_says(&mut core, "Ready");
        let config = fixture.path("config/stormsettings");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("settings.toml"), "not toml").unwrap();
        core.event(Event::Switched {
            id: "example.greet".into(),
            on: false,
        });
        let snapshot = core.snapshot();
        assert!(snapshot.view.status.unwrap().text.contains("settings.toml"));
        assert!(!snapshot.stopped);
        assert_eq!(
            snapshot.settings["example.greet"].0.value,
            Value::from(true)
        );
        std::fs::remove_file(config.join("settings.toml")).unwrap();
        core.event(Event::Switched {
            id: "example.greet".into(),
            on: false,
        });
        until_says(&mut core, "example.greet is false");
        assert!(fixture.values().contains("example.greet = false"));
        core.close();
    }

    /// The values of a stormdesk-settingsd that will not store a volume.
    #[derive(Clone, Default)]
    struct Settingsd {
        values: Arc<Mutex<BTreeMap<String, String>>>,
        clients: Arc<Mutex<Vec<zbus::Connection>>>,
    }

    const DESK: &str = "org.stormdesk.Settings1";

    #[zbus::interface(name = "org.stormdesk.Settings1")]
    impl Settingsd {
        fn get(&self, id: String) -> zbus::fdo::Result<String> {
            let values = self.values.lock().unwrap();
            let value = values.get(&id).cloned();
            value.ok_or_else(|| zbus::fdo::Error::Failed("no such key".into()))
        }

        async fn set(&self, id: String, value: String) -> zbus::fdo::Result<()> {
            if id == "example.volume" {
                return Err(zbus::fdo::Error::Failed("not today".into()));
            }
            self.values
                .lock()
                .unwrap()
                .insert(id.clone(), value.clone());
            let clients = self.clients.lock().unwrap().clone();
            for client in clients {
                // One that has gone is not told.
                let _ = client
                    .emit_signal(
                        None::<&str>,
                        stormdesk_proto::settings::OBJECT_PATH,
                        DESK,
                        "Changed",
                        &(&id, &value),
                    )
                    .await;
            }
            Ok(())
        }
    }

    impl Settingsd {
        fn listen(&self, socket: &Path) {
            let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let desk = self.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async move {
                    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                    while let Ok((stream, _)) = listener.accept().await {
                        let client = zbus::connection::Builder::unix_stream(stream)
                            .server(zbus::Guid::generate())
                            .unwrap()
                            .p2p()
                            .serve_at(stormdesk_proto::settings::OBJECT_PATH, desk.clone())
                            .unwrap()
                            .build()
                            .await;
                        if let Ok(client) = client {
                            desk.clients.lock().unwrap().push(client);
                        }
                    }
                });
            });
        }
    }

    #[test]
    fn set_115_a_stormdesk_keeps_the_keys() {
        let fixture = Fixture::new();
        fixture.install_program("settings-in = \"stormdesk\"");
        let desk = Settingsd::default();
        for (key, value) in [
            ("greet", "false"),
            ("volume", "4"),
            ("manner", "formal"),
            ("name", ""),
        ] {
            let key = format!("example.{key}");
            desk.values.lock().unwrap().insert(key, value.into());
        }
        desk.listen(&fixture.path("bus"));
        let mut core = fixture.core();
        core.open("example", None);
        let value = |core: &Core, key: &str| core.control(key).unwrap().0.value;
        until(&mut core, "the values of the service", |core| {
            let there = value(core, "example.greet") == Value::from(false)
                && value(core, "example.volume") == Value::from(4i64)
                && value(core, "example.manner") == Value::from("formal")
                && !core.snapshot().settings.is_empty();
            there.then_some(())
        });
        core.event(Event::Switched {
            id: "example.greet".into(),
            on: true,
        });
        until(&mut core, "the change", |core| {
            (value(core, "example.greet") == Value::from(true)).then_some(())
        });
        assert_eq!(desk.values.lock().unwrap()["example.greet"], "true");
        core.event(Event::Number {
            id: "example.volume".into(),
            value: 9,
        });
        until_says(&mut core, "not today");
        assert_eq!(value(&core, "example.volume"), Value::from(4i64));
        assert!(!core.snapshot().stopped);
        assert_eq!(fixture.values(), "", "nothing is kept here");
        core.close();
    }

    #[test]
    fn set_118_a_settings_answers_while_a_page_floods_it() {
        let fixture = Fixture::new();
        fixture.install_program("");
        let mut core = fixture.core();
        core.open("example", None);
        until_says(&mut core, "Ready");
        core.open("example", argument("do=flood"));
        for _ in 0..50 {
            let start = Instant::now();
            core.poll();
            assert!(start.elapsed() < Duration::from_secs(1));
            std::thread::sleep(Duration::from_millis(10));
        }
        core.open(about::ID, None);
        until(&mut core, "About Settings", |core| {
            (!core.snapshot().view.sections.is_empty()).then_some(())
        });
        let start = Instant::now();
        core.close();
        assert!(start.elapsed() < TO_CLOSE + Duration::from_millis(500));
    }

    #[test]
    fn set_118_a_page_waits_when_its_answers_do() {
        let gate = Arc::new(Gate::default());
        let mut passes = (0..WAITING).map(|_| gate.enter()).collect::<Vec<_>>();
        let (tx, entered) = mpsc::channel();
        let other = gate.clone();
        let page = std::thread::spawn(move || {
            let _pass = other.enter();
            tx.send(()).unwrap();
        });
        let soon = Duration::from_millis(100);
        assert!(entered.recv_timeout(soon).is_err());
        passes.pop();
        entered.recv_timeout(example::PATIENCE).unwrap();
        page.join().unwrap();
    }

    #[test]
    fn set_120_a_groups_in_order_and_pages_sorted() {
        let root = fixture();
        for (id, group, order) in [
            ("editor", "apps", 1),
            ("clock", "system", 1),
            ("wifi", "network", 20),
            ("wired", "network", 10),
            ("proxy", "network", 10),
            ("mouse", "devices", 1),
            ("panel", "desktop", 900),
        ] {
            page(
                &root,
                id,
                id,
                &format!("order = {order}"),
                &format!("{id}.on"),
            );
            let file = root.join(id).join("manifest.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            let group = format!("group = \"{group}\"");
            std::fs::write(file, text.replace("group = \"network\"", &group)).unwrap();
        }
        let core = Core::new(
            Dirs {
                system: vec![root.clone()],
                user: None,
            },
            places(&root),
        );
        let nav = core.snapshot().nav;
        let ids = nav.iter().map(|n| n.id.as_str()).collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                "search", "panel", "mouse", "proxy", "wired", "wifi", "clock", "editor", "about"
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
