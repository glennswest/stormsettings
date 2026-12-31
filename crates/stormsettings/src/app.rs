//! The window: draws what [`Core`] says, and tells it what the user does.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle as _, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use stormsettings_api::{Button, Control, Event, Kind, Level, Row, Value};
use tracing::warn;

use crate::core::{Core, Snapshot};
use crate::icons::Icons;
use crate::ui;

/// How often the pages' answers are taken.
const TICK: Duration = Duration::from_millis(100);

/// How often the probed pages are asked whether they are available (SET-109).
const PROBE: Duration = Duration::from_secs(1);

/// The most texts of a field that are remembered while it is typed in.
const TYPED: usize = 64;

/// What the user typed into a field. It can be a password: it is never printed.
#[derive(Default)]
struct Draft {
    /// The texts it had, the last one now. The page may still send an earlier one back.
    typed: Vec<String>,
    /// The page's own value when it was last drawn.
    page: Option<String>,
}

type Drafts = BTreeMap<String, Draft>;

/// What is drawn, and when the pages were last asked.
struct Shown {
    snapshot: Option<Snapshot>,
    icons: Icons,
    page: String,
    ticked: Instant,
    probed: Instant,
}

struct State {
    core: RefCell<Core>,
    drafts: RefCell<Drafts>,
    shown: RefCell<Shown>,
    nav: Rc<VecModel<ui::NavItem>>,
    rows: Rc<VecModel<ui::PageRow>>,
    dialog_rows: Rc<VecModel<ui::PageRow>>,
    dialog_buttons: Rc<VecModel<ui::ButtonItem>>,
}

/// The Settings window.
pub struct App {
    window: ui::SettingsWindow,
    state: Rc<State>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").finish_non_exhaustive()
    }
}

impl App {
    /// Make the window on the thread's Slint platform.
    pub fn new(core: Core) -> Result<Self, slint::PlatformError> {
        let window = ui::SettingsWindow::new()?;
        let now = Instant::now();
        let state = Rc::new(State {
            core: RefCell::new(core),
            drafts: RefCell::default(),
            shown: RefCell::new(Shown {
                snapshot: None,
                icons: Icons::new(),
                page: String::new(),
                ticked: now,
                probed: now,
            }),
            nav: Rc::default(),
            rows: Rc::default(),
            dialog_rows: Rc::default(),
            dialog_buttons: Rc::default(),
        });
        window.set_pages(state.nav.clone().into());
        window.set_rows(state.rows.clone().into());
        window.set_dialog_rows(state.dialog_rows.clone().into());
        window.set_dialog_buttons(state.dialog_buttons.clone().into());
        let app = Self { window, state };
        app.connect();
        Ok(app)
    }

    fn connect(&self) {
        let window = &self.window;
        let page = window.global::<ui::Page>();
        // Each hands one thing the user does to the core.
        macro_rules! on {
            ($on:expr, $name:ident, |$core:ident $(, $arg:ident)*| $do:expr) => {{
                let state = self.state.clone();
                $on.$name(move |$($arg),*| {
                    let mut $core = state.core.borrow_mut();
                    $do;
                });
            }};
        }
        on!(window, on_open_page, |core, id| core.open(&id, None));
        on!(window, on_allow_page, |core, allowed| core.grant(allowed));
        on!(window, on_restart_page, |core| core.restart());
        on!(window, on_close_dialog, |core| core
            .event(Event::DialogClosed));
        on!(page, on_clicked, |core, id| core
            .event(Event::Clicked { id: id.into() }));
        on!(page, on_switched, |core, id, on| {
            core.event(Event::Switched { id: id.into(), on });
        });
        on!(page, on_chosen, |core, id, index| {
            if let Ok(index) = usize::try_from(index) {
                core.event(Event::Chosen {
                    id: id.into(),
                    index,
                });
            }
        });
        on!(page, on_number_step, |core, id, more| core
            .step_number(&id, more));
        on!(page, on_block_pressed, |core, id, block| {
            core.event(Event::BlockPressed {
                id: id.into(),
                block: block.into(),
            });
        });
        on!(page, on_block_moved, |core, id, block, x, y| {
            core.event(Event::BlockMoved {
                id: id.into(),
                block: block.into(),
                x,
                y,
            });
        });
        let state = self.state.clone();
        page.on_edited(move |id, text| {
            state.edited(&id, &text);
            state.core.borrow_mut().event(Event::Edited {
                id: id.into(),
                text: text.into(),
            });
        });
        let state = self.state.clone();
        page.on_submitted(move |id, text| {
            state.drafts.borrow_mut().remove(id.as_str());
            state.core.borrow_mut().event(Event::Submitted {
                id: id.into(),
                text: text.into(),
            });
        });
    }

    /// Be dark or light as stormdesk is, now and when it changes.
    pub fn follow_color_scheme(&self) {
        let window = self.window.as_weak();
        let followed = stormdesk_platform::settings::follow_color_scheme(move |dark| {
            if let Some(window) = window.upgrade() {
                window.set_dark(dark);
            }
        });
        if let Err(e) = followed {
            warn!(%e, "the window stays light");
        }
    }

    /// Show the window until it is closed.
    pub fn run(&self) -> Result<(), slint::PlatformError> {
        let timer = Timer::default();
        let (window, state) = (self.window.as_weak(), self.state.clone());
        timer.start(TimerMode::Repeated, TICK, move || {
            if let Some(window) = window.upgrade() {
                state.tick(&window);
            }
        });
        self.state.tick(&self.window);
        self.window.run()
    }

    /// Stop the pages.
    pub fn close(&self) {
        self.state.core.borrow_mut().close();
    }
}

impl State {
    /// Take what the pages sent, ask them what is due, and draw what changed.
    fn tick(&self, window: &ui::SettingsWindow) {
        let mut core = self.core.borrow_mut();
        let mut shown = self.shown.borrow_mut();
        core.poll();
        if shown.probed.elapsed() >= PROBE {
            core.probe();
            shown.probed = Instant::now();
        }
        let snapshot = core.snapshot();
        if shown.page != snapshot.selected {
            shown.page.clone_from(&snapshot.selected);
            shown.ticked = Instant::now();
            // Nothing of one page is kept for another, a field's text least of all.
            self.drafts.borrow_mut().clear();
            self.rows.clear();
            self.dialog_rows.clear();
            window.global::<ui::Page>().set_arranging(false);
        }
        if let Some(ms) = snapshot.view.refresh_ms
            && shown.ticked.elapsed() >= Duration::from_millis(u64::from(ms.max(100)))
        {
            core.event(Event::Tick);
            shown.ticked = Instant::now();
        }
        if shown.snapshot.as_ref() != Some(&snapshot) {
            self.paint(window, &snapshot, &mut shown.icons);
            shown.snapshot = Some(snapshot);
        }
    }

    /// Remember what was typed, also in the row drawn: the page's next value is then a change of it.
    fn edited(&self, id: &str, text: &SharedString) {
        let mut drafts = self.drafts.borrow_mut();
        let typed = &mut drafts.entry(id.to_owned()).or_default().typed;
        if typed.len() == TYPED {
            typed.remove(0);
        }
        typed.push(text.to_string());
        for model in [&self.rows, &self.dialog_rows] {
            let at = model.iter().position(|r| r.id == id && r.kind == "text");
            if let Some((at, mut row)) = at.and_then(|at| Some((at, model.row_data(at)?))) {
                row.value = text.clone();
                model.set_row_data(at, row);
            }
        }
    }

    fn paint(&self, window: &ui::SettingsWindow, snapshot: &Snapshot, icons: &mut Icons) {
        let view = &snapshot.view;
        window.set_current_id(snapshot.selected.as_str().into());
        window.set_page_title(snapshot.title.as_str().into());
        let status = view.status.as_ref();
        window.set_status(status.map_or("", |s| s.text.as_str()).into());
        window.set_status_level(status.map_or("", |s| level(s.level)).into());
        window.set_can_restart(snapshot.stopped);
        sync(
            &self.nav,
            nav(snapshot, icons),
            |item| format!("{}\n{}", item.id, item.title),
            |_| false,
        );

        let mut drafts = self.drafts.borrow_mut();
        let fields: BTreeSet<&str> = view
            .rows()
            .map(|row| match &row.control {
                Control::Setting { key } => key.as_str(),
                _ => row.id.as_str(),
            })
            .collect();
        drafts.retain(|id, _| fields.contains(id.as_str()));
        let mut draw = Draw {
            snapshot,
            drafts: &mut drafts,
            icons,
        };
        let mut rows = Vec::new();
        for section in &view.sections {
            for (kind, text) in [("heading", &section.title), ("note", &section.note)] {
                if !text.is_empty() {
                    rows.push(ui::PageRow {
                        title: text.into(),
                        kind: kind.into(),
                        ..Default::default()
                    });
                }
            }
            rows.extend(section.rows.iter().map(|row| draw.row(row)));
        }
        sync_rows(&self.rows, rows);

        let asked = snapshot.pending.as_ref();
        let dialog = view.dialog.as_ref().filter(|_| asked.is_none());
        let rows: Vec<ui::PageRow> = dialog.map_or_else(Vec::new, |d| {
            d.rows.iter().map(|row| draw.row(row)).collect()
        });
        sync_rows(&self.dialog_rows, rows);
        sync(
            &self.dialog_buttons,
            dialog.map(|d| buttons(&d.buttons)).unwrap_or_default(),
            |b| b.id.to_string(),
            |_| false,
        );
        if let Some((title, capabilities)) = asked {
            window.set_dialog_title(format!("Allow {title}?").into());
            window.set_dialog_text(capabilities.join("\n").into());
        } else if let Some(dialog) = dialog {
            window.set_dialog_title(dialog.title.as_str().into());
            window.set_dialog_text(dialog.text.as_str().into());
        }
        window.set_dialog_grant(asked.is_some());
        window.set_dialog_open(asked.is_some() || dialog.is_some());
    }
}

fn level(level: Level) -> &'static str {
    match level {
        Level::Info => "info",
        Level::Success => "success",
        Level::Warning => "warning",
        Level::Error => "error",
    }
}

fn nav(snapshot: &Snapshot, icons: &mut Icons) -> Vec<ui::NavItem> {
    let mut items = Vec::new();
    let mut group = "";
    for nav in &snapshot.nav {
        if !nav.group.is_empty() && nav.group != group {
            group = &nav.group;
            items.push(ui::NavItem {
                title: group.into(),
                ..Default::default()
            });
        }
        items.push(ui::NavItem {
            id: nav.id.as_str().into(),
            title: nav.title.as_str().into(),
            group: nav.group.as_str().into(),
            icon: nav.icon.as_str().into(),
            icon_image: icons.get(&nav.icon),
        });
    }
    items
}

fn buttons(all: &[Button]) -> Vec<ui::ButtonItem> {
    let item = |b: &Button| ui::ButtonItem {
        id: b.id.as_str().into(),
        label: b.label.as_str().into(),
        primary: b.primary,
    };
    all.iter().map(item).collect()
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn place(index: Option<usize>) -> i32 {
    index.and_then(|n| i32::try_from(n).ok()).unwrap_or(-1)
}

/// Makes the rows of the window from those of the page.
struct Draw<'a> {
    snapshot: &'a Snapshot,
    drafts: &'a mut Drafts,
    icons: &'a mut Icons,
}

impl Draw<'_> {
    fn row(&mut self, row: &Row) -> ui::PageRow {
        let mut r = ui::PageRow {
            id: row.id.as_str().into(),
            icon: row.icon.as_str().into(),
            icon_image: self.icons.get(&row.icon),
            title: row.title.as_str().into(),
            subtitle: row.subtitle.as_str().into(),
            enabled: row.enabled,
            ..Default::default()
        };
        match &row.control {
            Control::None if row.clickable => r.kind = "click".into(),
            Control::None => r.kind = "text-only".into(),
            Control::Switch { on } => switch(&mut r, *on),
            Control::Choice { options, selected } => choice(&mut r, options, *selected),
            Control::Number {
                value, min, max, ..
            } => number(&mut r, *value, *min, *max),
            Control::Text {
                value,
                placeholder,
                password,
                focus,
            } => {
                r.kind = "text".into();
                r.value = self.text(&row.id, value).into();
                r.placeholder = placeholder.as_str().into();
                r.secret = *password;
                r.focus_requested = *focus;
            }
            Control::Buttons(all) => {
                r.kind = "buttons".into();
                r.buttons = model(buttons(all));
            }
            Control::Progress { done } => {
                r.kind = "progress".into();
                r.value = match done {
                    Some(done) => format!("{}%", (done * 100.0).round()).into(),
                    None => "Working…".into(),
                };
            }
            Control::Setting { key } => self.setting(&mut r, key),
            Control::Arrange {
                width,
                height,
                blocks,
            } => {
                r.kind = "arrange".into();
                r.area_width = *width;
                r.area_height = *height;
                let block = |b: &stormsettings_api::Block| ui::BlockItem {
                    id: b.id.as_str().into(),
                    label: b.label.as_str().into(),
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    height: b.height,
                    selected: b.selected,
                };
                r.blocks = model(blocks.iter().map(block).collect());
            }
        }
        r
    }

    /// A row Settings draws from the key itself (SET-112).
    fn setting(&mut self, r: &mut ui::PageRow, key: &str) {
        r.id = key.into();
        let snapshot = self.snapshot;
        let Some((setting, kind, description)) = snapshot.settings.get(key) else {
            r.kind = "text-only".into();
            r.title = format!("{key} is not a setting of this page").into();
            return;
        };
        r.title = description.as_str().into();
        if setting.locked {
            r.enabled = false;
            r.subtitle = "Locked by the administrator".into();
        }
        match (kind, &setting.value) {
            (Kind::Bool, Value::Bool(on)) => switch(r, *on),
            (Kind::Int { min, max, .. }, Value::Int(value)) => number(r, *value, *min, *max),
            (Kind::Choice(options), Value::Str(value)) => {
                choice(r, options, options.iter().position(|o| o == value));
            }
            (_, value) => {
                r.kind = "text".into();
                r.value = self.text(key, &value.to_string()).into();
            }
        }
    }

    /// What a field shows: what is typed, until the page has another value of its own (SET-119).
    fn text(&mut self, id: &str, value: &str) -> String {
        let Some(draft) = self.drafts.get_mut(id) else {
            return value.to_owned();
        };
        let changed = draft.page.as_deref().is_some_and(|page| page != value);
        if changed && !draft.typed.iter().any(|t| t == value) {
            self.drafts.remove(id);
            return value.to_owned();
        }
        draft.page = Some(value.to_owned());
        draft.typed.last().cloned().unwrap_or_default()
    }
}

fn switch(r: &mut ui::PageRow, on: bool) {
    r.kind = "switch".into();
    r.checked = on;
}

fn choice(r: &mut ui::PageRow, options: &[String], selected: Option<usize>) {
    r.kind = "choice".into();
    r.choices = model(options.iter().map(Into::into).collect());
    r.choice = place(selected);
}

fn number(r: &mut ui::PageRow, value: i64, min: i64, max: i64) {
    r.kind = "number".into();
    r.value = value.to_string().into();
    r.decrease = value > min;
    r.increase = value < max;
}

fn sync_rows(model: &VecModel<ui::PageRow>, mut next: Vec<ui::PageRow>) {
    let key = |row: &ui::PageRow| {
        let name = if row.id.is_empty() {
            &row.title
        } else {
            &row.id
        };
        format!("{}\n{name}", row.kind)
    };
    let drawn: BTreeMap<String, ui::PageRow> = model.iter().map(|r| (key(&r), r)).collect();
    for row in &mut next {
        if let Some(old) = drawn.get(&key(row)) {
            keep_models(old, row);
        }
    }
    sync(model, next, key, |row| row.kind == "text");
}

/// Go on with the lists of `old`, so that an open choice stays open and a held block stays held.
fn keep_models(old: &ui::PageRow, new: &mut ui::PageRow) {
    if old.choices.iter().eq(new.choices.iter()) {
        new.choices = old.choices.clone();
    }
    if old.buttons.iter().eq(new.buttons.iter()) {
        new.buttons = old.buttons.clone();
    }
    if let Some(blocks) = old
        .blocks
        .as_any()
        .downcast_ref::<VecModel<ui::BlockItem>>()
    {
        let next = new.blocks.iter().collect();
        sync(blocks, next, |b| b.id.to_string(), |_| false);
        new.blocks = old.blocks.clone();
    }
}

/// Make `model` hold `next` with as few changes as it takes: an element of the window lives as long as
/// its item, and with it the keyboard and the cursor. Items are the same by `key`; those `hold` is
/// true for are not moved while others can be.
fn sync<T: Clone + PartialEq + 'static>(
    model: &VecModel<T>,
    next: Vec<T>,
    key: impl Fn(&T) -> String,
    hold: impl Fn(&T) -> bool,
) {
    // Two items can have one key, such as two headings: they are told apart by their order.
    let numbered = |keys: Vec<String>| {
        let mut seen = BTreeMap::<String, usize>::new();
        keys.into_iter()
            .map(|k| {
                let n = seen.entry(k.clone()).or_default();
                *n += 1;
                (k, *n)
            })
            .collect::<Vec<_>>()
    };
    let wanted = numbered(next.iter().map(&key).collect());
    let mut keys = numbered(model.iter().map(|item| key(&item)).collect());
    let all: HashSet<_> = wanted.iter().cloned().collect();
    for at in (0..keys.len()).rev() {
        if !all.contains(&keys[at]) {
            keys.remove(at);
            model.remove(at);
        }
    }
    let mut there: HashSet<_> = keys.iter().cloned().collect();
    for (at, (item, name)) in next.into_iter().zip(wanted).enumerate() {
        loop {
            if keys.get(at) == Some(&name) {
                if model.row_data(at).as_ref() != Some(&item) {
                    model.set_row_data(at, item);
                }
                break;
            }
            let held = model.row_data(at).is_some_and(|other| hold(&other));
            if there.contains(&name) && !held {
                // What is here comes later: it is made again there.
                there.remove(&keys.remove(at));
                model.remove(at);
                continue;
            }
            if there.contains(&name)
                && let Some(from) = keys.iter().position(|k| *k == name)
            {
                keys.remove(from);
                model.remove(from);
            }
            keys.insert(at, name);
            model.insert(at, item);
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{self, Fixture};
    use crate::{about, search};
    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, mock_elapsed_time};
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Key, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{LogicalPosition, LogicalSize, PhysicalSize, Rgb8Pixel};
    use stormsettings_api::View;

    /// A window without a screen, with the example page in it.
    struct Screen {
        app: App,
        fixture: Fixture,
    }

    impl Screen {
        fn new(height: f32) -> Self {
            i_slint_backend_testing::init_no_event_loop();
            let fixture = Fixture::new();
            fixture.install_program("");
            let app = App::new(fixture.core()).unwrap();
            app.window.show().unwrap();
            app.window
                .window()
                .set_size(LogicalSize::new(840.0, height));
            let screen = Self { app, fixture };
            screen.open("example", None);
            screen.until_says("Ready");
            screen
        }

        fn open(&self, page: &str, argument: Option<&str>) {
            let argument = argument.map(ToOwned::to_owned);
            self.app.state.core.borrow_mut().open(page, argument);
        }

        fn step(&self) {
            self.app.state.tick(&self.app.window);
            mock_elapsed_time(Duration::from_millis(20));
        }

        fn until<T>(&self, what: &str, mut found: impl FnMut(&Self) -> Option<T>) -> T {
            example::wait(what, || {
                self.step();
                found(self)
            })
        }

        fn snapshot(&self) -> Snapshot {
            self.app.state.core.borrow().snapshot()
        }

        fn view(&self) -> View {
            self.snapshot().view
        }

        fn until_says(&self, text: &str) {
            self.until(text, |s| (s.app.window.get_status() == text).then_some(()));
        }

        fn until_control(&self, id: &str, is: impl Fn(&Control) -> bool) {
            self.until(id, |s| {
                let view = s.view();
                let row = view.rows().find(|r| r.id == id)?;
                is(&row.control).then_some(())
            });
        }

        /// The elements of this role and label, from the top; those of any label for an empty one.
        fn all(&self, role: AccessibleRole, label: &str) -> Vec<ElementHandle> {
            let mut query = ElementQuery::from_root(&self.app.window)
                .match_descendants()
                .match_accessible_role(role);
            if !label.is_empty() {
                query = query.match_accessible_label(label);
            }
            let mut all = query.find_all();
            let place = |e: &ElementHandle| {
                let (at, size) = (e.absolute_position(), e.size());
                [at.y, at.x, size.width, size.height]
            };
            all.sort_by(|a, b| {
                let (a, b) = (place(a), place(b));
                a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
            });
            // The query finds an element once for each it is in.
            all.dedup_by(|a, b| place(a) == place(b));
            all
        }

        fn one(&self, role: AccessibleRole, label: &str) -> ElementHandle {
            let all = self.all(role, label);
            all.into_iter()
                .next()
                .unwrap_or_else(|| panic!("no {role:?} \"{label}\""))
        }

        fn click(&self, role: AccessibleRole, label: &str) {
            self.one(role, label)
                .mock_single_click(PointerEventButton::Left);
        }

        fn send(&self, event: WindowEvent) {
            self.app.window.window().dispatch_event(event);
        }

        fn click_at(&self, x: f32, y: f32) {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            self.send(WindowEvent::PointerMoved { position });
            self.send(WindowEvent::PointerPressed { position, button });
            mock_elapsed_time(Duration::from_millis(50));
            self.send(WindowEvent::PointerReleased { position, button });
        }

        fn key(&self, text: impl Into<SharedString>) {
            let text = text.into();
            self.send(WindowEvent::KeyPressed { text: text.clone() });
            self.send(WindowEvent::KeyReleased { text });
        }

        fn write(&self, text: &str) {
            for c in text.chars() {
                self.key(c);
            }
        }

        /// The control of the row with this title.
        fn beside(&self, title: &str, role: AccessibleRole, label: &str) -> ElementHandle {
            let row = middle(&self.one(AccessibleRole::Text, title));
            self.all(role, label)
                .into_iter()
                .find(|e| (middle(e) - row).abs() <= 2.0)
                .unwrap_or_else(|| panic!("no {role:?} \"{label}\" beside \"{title}\""))
        }

        /// Open the list of the choice in the row with this title, and press an option of it.
        fn choose(&self, title: &str, option: u16) {
            let choice = self.beside(title, AccessibleRole::Combobox, "");
            let (at, size) = (choice.absolute_position(), choice.size());
            choice.mock_single_click(PointerEventButton::Left);
            mock_elapsed_time(Duration::from_millis(20));
            // The list is under it, an option in 32 pixels.
            let y = at.y + size.height + 32.0 * f32::from(option) + 16.0;
            self.click_at(at.x + size.width / 2.0, y);
        }

        fn typed(&self, label: &str) -> String {
            let field = self.one(AccessibleRole::TextInput, label);
            field.accessible_value().unwrap_or_default().into()
        }
    }

    impl Drop for Screen {
        fn drop(&mut self) {
            if std::thread::panicking() {
                // What there was to see, for who reads the failure.
                eprintln!("status: {}", self.app.window.get_status());
                eprintln!("values: {}", self.fixture.values());
                for role in [AccessibleRole::Text, AccessibleRole::Button] {
                    for e in self.all(role, "") {
                        let (at, size) = (e.absolute_position(), e.size());
                        eprintln!("{role:?} {:?} {at:?} {size:?}", e.accessible_label());
                    }
                }
            }
            self.app.close();
        }
    }

    fn middle(element: &ElementHandle) -> f32 {
        element.absolute_position().y + element.size().height / 2.0
    }

    #[test]
    fn set_117_a_every_control_is_used_with_the_pointer() {
        let s = Screen::new(2400.0);
        s.click(AccessibleRole::Switch, "Lamp");
        s.until_control("lamp", |c| *c == Control::Switch { on: true });
        s.until("the switch", |s| {
            let lamp = s.one(AccessibleRole::Switch, "Lamp");
            (lamp.accessible_checked() == Some(true)).then_some(())
        });

        s.choose("Colour", 2);
        s.until_control(
            "colour",
            |c| matches!(c, Control::Choice { selected, .. } if *selected == Some(2)),
        );
        s.until("the choice", |s| {
            let choice = s.one(AccessibleRole::Combobox, "");
            (choice.accessible_value().as_deref() == Some("Blue")).then_some(())
        });

        let number =
            |n: i64| move |c: &Control| matches!(c, Control::Number { value, .. } if *value == n);
        s.click(AccessibleRole::Button, "+");
        s.until_control("number", number(4));
        s.click(AccessibleRole::Button, "−");
        s.until_control("number", number(3));

        s.click(AccessibleRole::TextInput, "Text");
        s.write("hi");
        s.until_control(
            "text",
            |c| matches!(c, Control::Text { value, .. } if value == "hi"),
        );
        s.key(Key::Return);
        s.until_says("Got hi");
        s.until("the field to be empty", |s| {
            s.typed("Text").is_empty().then_some(())
        });

        s.click(AccessibleRole::Button, "Tick");
        s.until_says("Ticked again");

        s.click(AccessibleRole::Button, "Search");
        s.until("Search", |s| {
            (s.snapshot().selected == search::ID).then_some(())
        });
        s.click(AccessibleRole::Tab, "Example");
        s.until("the page", |s| {
            (s.snapshot().selected == "example").then_some(())
        });
    }

    #[test]
    fn set_117_a_a_block_is_moved_while_the_page_draws_it_anew() {
        let s = Screen::new(2400.0);
        let block = s.one(AccessibleRole::Button, "two");
        let (at, size) = (block.absolute_position(), block.size());
        let mut position = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
        let button = PointerEventButton::Left;
        s.send(WindowEvent::PointerMoved { position });
        s.send(WindowEvent::PointerPressed { position, button });
        // The page selects the block that is pressed, and so sends another view.
        s.until_control(
            "blocks",
            |c| matches!(c, Control::Arrange { blocks, .. } if blocks[1].selected),
        );
        s.step();
        for _ in 0..3 {
            position.x += 10.0;
            position.y += 5.0;
            s.send(WindowEvent::PointerMoved { position });
            s.step();
        }
        s.send(WindowEvent::PointerReleased { position, button });
        s.until_control("blocks", |c| {
            matches!(c, Control::Arrange { blocks, .. }
                if (blocks[1].x - 140.0).abs() < 1.0 && (blocks[1].y - 35.0).abs() < 1.0)
        });
        s.until("the block", |s| {
            let x = s.one(AccessibleRole::Button, "two").absolute_position().x;
            ((x - at.x - 30.0).abs() < 1.0).then_some(())
        });
    }

    #[test]
    fn set_117_a_a_dialog_is_answered_and_closed() {
        let s = Screen::new(1600.0);
        let ask = || {
            s.click(AccessibleRole::Button, "Ask");
            s.until("the dialog", |s| {
                s.app.window.get_dialog_open().then_some(())
            });
            s.step();
        };
        ask();
        // Its field has the keyboard, and does not tell what is in it.
        s.write("pw");
        assert_eq!(s.app.state.drafts.borrow()["secret"].typed, ["p", "pw"]);
        assert_eq!(s.typed("Password"), "");
        // A press beside its controls does not close it.
        let title = s.one(AccessibleRole::Text, "Really?");
        title.mock_single_click(PointerEventButton::Left);
        s.click(AccessibleRole::Button, "Yes");
        s.until_says("Answered yes");
        assert!(s.app.state.drafts.borrow().is_empty());

        ask();
        assert_eq!(s.app.state.dialog_rows.row_data(0).unwrap().value, "");
        s.key(Key::Escape);
        s.until_says("Not answered");
        s.until("the dialog to close", |s| {
            (!s.app.window.get_dialog_open()).then_some(())
        });
        ask();
        s.click_at(5.0, 5.0);
        s.until("the dialog to close", |s| {
            (!s.app.window.get_dialog_open()).then_some(())
        });
    }

    #[test]
    fn set_117_c_what_a_control_shows() {
        let s = Screen::new(2400.0);
        let hints = || s.all(AccessibleRole::Text, "Type here").len();
        assert_eq!(hints(), 1);
        s.click(AccessibleRole::TextInput, "Text");
        s.write("x");
        s.step();
        assert_eq!(hints(), 0);

        // Nothing is chosen, and then something is.
        s.open("example", Some("do=none"));
        let colour = || s.beside("Colour", AccessibleRole::Combobox, "");
        let shows = |text: &str| {
            s.until(text, |_| {
                let value = colour().accessible_value().unwrap_or_default();
                (value == text).then_some(())
            });
        };
        shows("");
        s.choose("Colour", 0);
        shows("Red");

        let area = ElementHandle::find_by_element_type_name(&s.app.window, "Arrange").next();
        let size = area.unwrap().size();
        assert_eq!((size.width, size.height), (320.0, 120.0));
    }

    #[test]
    fn set_117_d_disabled_rows_cannot_be_used() {
        let s = Screen::new(2400.0);
        s.open("example", Some("do=disable"));
        s.until("the rows to be disabled", |s| {
            let lamp = s.one(AccessibleRole::Switch, "Lamp");
            (lamp.accessible_enabled() == Some(false)).then_some(())
        });
        let before = s.view().sections;
        s.click(AccessibleRole::Switch, "Lamp");
        s.choose("Colour", 2);
        s.beside("Number", AccessibleRole::Button, "+")
            .mock_single_click(PointerEventButton::Left);
        s.click(AccessibleRole::TextInput, "Text");
        s.write("x");
        for button in ["Ask", "Tick", "Search", "two"] {
            s.click(AccessibleRole::Button, button);
        }
        // The page has answered all that came before this.
        s.open("example", Some("after"));
        s.until_says("Opened with after");
        assert_eq!(s.snapshot().selected, "example");
        assert_eq!(s.view().sections, before);
        assert!(s.view().dialog.is_none());
        assert_eq!(s.typed("Text"), "");
    }

    #[test]
    fn set_117_e_a_dialog_has_the_controls_of_a_page_and_can_be_closed() {
        // So high that no row of the page is beside one of the dialog.
        let s = Screen::new(3200.0);
        s.open("example", Some("do=bare"));
        s.until("the dialog", |s| {
            s.app.window.get_dialog_open().then_some(())
        });
        s.step();
        s.click(AccessibleRole::Switch, "Dialog lamp");
        s.until_control("d-lamp", |c| *c == Control::Switch { on: true });
        s.choose("Dialog colour", 1);
        s.until_control(
            "d-colour",
            |c| matches!(c, Control::Choice { selected, .. } if *selected == Some(1)),
        );
        s.beside("Dialog number", AccessibleRole::Button, "+")
            .mock_single_click(PointerEventButton::Left);
        s.until_control(
            "d-number",
            |c| matches!(c, Control::Number { value, .. } if *value == 4),
        );
        // It has no button of its own.
        s.click(AccessibleRole::Button, "Close");
        s.until_says("Not answered");
        s.until("the dialog to close", |s| {
            (!s.app.window.get_dialog_open()).then_some(())
        });
    }

    #[test]
    fn set_112_a_113_a_114_a_keys_are_stored_and_the_page_is_told() {
        let s = Screen::new(2400.0);
        s.click(AccessibleRole::Switch, "Greet by name");
        s.until_says("example.greet is false");
        s.until("the switch", |s| {
            let greet = s.one(AccessibleRole::Switch, "Greet by name");
            (greet.accessible_checked() == Some(false)).then_some(())
        });
        s.beside("How loud to greet", AccessibleRole::Button, "+")
            .mock_single_click(PointerEventButton::Left);
        s.until_says("example.volume is 6");
        s.choose("Manner of greeting", 1);
        s.until_says("example.manner is formal");
        s.click(AccessibleRole::TextInput, "Name to greet");
        s.write("Ada");
        s.key(Key::Return);
        s.until_says("example.name is Ada");
        let values = s.fixture.values();
        for line in [
            "example.greet = false",
            "example.volume = 6",
            "example.manner = \"formal\"",
            "example.name = \"Ada\"",
        ] {
            assert!(values.contains(line), "{line} in:\n{values}");
        }

        // Settings started with the key locked.
        let admin = s.fixture.path("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(
            admin.join("a.toml"),
            "locked = [\"example.greet\", \"example.name\"]",
        )
        .unwrap();
        s.app.close();
        *s.app.state.core.borrow_mut() = s.fixture.core();
        s.open("example", None);
        s.until("the lock", |s| {
            let greet = s.all(AccessibleRole::Switch, "Greet by name");
            (greet.first()?.accessible_enabled() == Some(false)).then_some(())
        });
        s.click(AccessibleRole::Switch, "Greet by name");
        // Nor can the page change one.
        s.open("example", Some("set=Eve"));
        s.until_says("the administrator has locked it");
        assert_eq!(s.fixture.values(), values);
    }

    #[test]
    fn set_116_a_a_result_opens_its_page() {
        let s = Screen::new(1600.0);
        s.open(search::ID, None);
        s.until("the field", |s| {
            let fields = s.all(AccessibleRole::TextInput, "Search settings");
            (!fields.is_empty()).then_some(())
        });
        s.step();
        // The field has the keyboard.
        s.write("demonstration");
        s.until("the result", |s| {
            let results = s.all(AccessibleRole::Button, "Example");
            (!results.is_empty()).then_some(())
        });
        s.click(AccessibleRole::Button, "Example");
        s.until("the page", |s| {
            (s.snapshot().selected == "example").then_some(())
        });
    }

    #[test]
    fn set_119_a_a_field_keeps_its_text_and_cursor() {
        let s = Screen::new(2400.0);
        s.click(AccessibleRole::TextInput, "Text");
        s.write("ab");
        s.key(Key::LeftArrow);
        // The page puts a row above the field, and sends its view again and again.
        s.open("example", Some("do=more"));
        s.until("the row above", |s| {
            let first = s.view().sections[0].rows[0].id.clone();
            (first == "more-0").then_some(())
        });
        s.click(AccessibleRole::Button, "Tick");
        s.until_says("Ticked again");
        s.click(AccessibleRole::TextInput, "Text");
        s.key(Key::End);
        s.key(Key::LeftArrow);
        s.write("X");
        s.until("the text", |s| (s.typed("Text") == "aXb").then_some(()));
        s.open("example", Some("do=more"));
        s.until("the second row", |s| {
            (s.view().sections[0].rows[1].id == "more-1").then_some(())
        });
        s.step();
        s.write("Y");
        assert_eq!(s.typed("Text"), "aXYb");
    }

    /// stormsettings#5: the room that is left is under the rows, and controls are beside their titles.
    #[test]
    fn set_117_rows_begin_under_the_title_and_controls_are_centred() {
        let s = Screen::new(2400.0);
        let window = &s.app.window;
        assert!(window.get_nav_start() < 60.0, "{}", window.get_nav_start());
        let gap = window.get_rows_start() - window.get_title_end();
        assert!((0.0..80.0).contains(&gap), "{gap}");
        for (role, label, title) in [
            (AccessibleRole::Combobox, "", "Colour"),
            (AccessibleRole::Button, "+", "Number"),
            (AccessibleRole::TextInput, "Text", "Text"),
            (AccessibleRole::Switch, "Greet by name", "Greet by name"),
        ] {
            let text = s.one(AccessibleRole::Text, title);
            let off = middle(&s.one(role, label)) - middle(&text);
            assert!(off.abs() <= 2.0, "{title}: {off}");
        }
    }

    #[test]
    fn set_119_items_that_stay_are_not_made_again() {
        let model = VecModel::from(vec!["a", "b", "text", "c"]);
        let made = |model: &VecModel<&'static str>| model.iter().collect::<Vec<_>>();
        for next in [
            vec!["new", "a", "text", "c"],
            vec!["text"],
            vec!["c", "a", "text", "a", "b"],
            vec!["b", "text", "a", "c", "a"],
            vec![],
            vec!["x", "x", "y"],
            vec!["y", "x", "x"],
        ] {
            sync(&model, next.clone(), |s| (*s).to_owned(), |s| *s == "text");
            assert_eq!(made(&model), next);
        }
    }

    #[test]
    fn set_119_a_draft_gives_way_to_the_pages_own_value() {
        let snapshot = Snapshot {
            selected: String::new(),
            title: String::new(),
            nav: vec![],
            view: View::new(),
            pending: None,
            settings: BTreeMap::new(),
            stopped: false,
        };
        let typed = ["a", "ab", "abc"].map(String::from).to_vec();
        let mut drafts = Drafts::from([("f".to_owned(), Draft { typed, page: None })]);
        let mut icons = Icons::new();
        let mut draw = Draw {
            snapshot: &snapshot,
            drafts: &mut drafts,
            icons: &mut icons,
        };
        // The page is behind with what was typed.
        for behind in ["", "a", "ab"] {
            assert_eq!(draw.text("f", behind), "abc");
        }
        // It then empties the field.
        assert_eq!(draw.text("f", ""), "");
        assert!(drafts.is_empty());
    }

    /// Draws into memory, as the app does into its surface.
    struct Pictures(Rc<MinimalSoftwareWindow>, Instant);

    impl slint::platform::Platform for Pictures {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
        fn duration_since_start(&self) -> Duration {
            self.1.elapsed()
        }
    }

    /// The window in pictures, light and dark; kept where `STORMSETTINGS_SHOTS` names a directory.
    #[test]
    fn set_123_a_the_window_is_drawn_light_and_dark() {
        const SIZE: (u32, u32) = (1280, 800);
        let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Pictures(surface.clone(), Instant::now()))).unwrap();
        let fixture = Fixture::new();
        fixture.install_program("");
        let app = App::new(fixture.core()).unwrap();
        app.window.show().unwrap();
        surface.set_size(PhysicalSize::new(SIZE.0, SIZE.1));
        let shots = std::env::var_os("STORMSETTINGS_SHOTS").map(std::path::PathBuf::from);
        let draw = |name: &str| {
            let mut pixels = vec![Rgb8Pixel::default(); (SIZE.0 * SIZE.1) as usize];
            slint::platform::update_timers_and_animations();
            surface.request_redraw();
            surface.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, SIZE.0 as usize);
            });
            if let Some(dir) = &shots {
                std::fs::create_dir_all(dir).unwrap();
                let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
                let mut png = png::Encoder::new(file, SIZE.0, SIZE.1);
                png.set_color(png::ColorType::Rgb);
                png.set_depth(png::BitDepth::Eight);
                let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                png.write_header()
                    .unwrap()
                    .write_image_data(&bytes)
                    .unwrap();
            }
            let colours: HashSet<_> = pixels.iter().map(|p| (p.r, p.g, p.b)).collect();
            assert!(colours.len() > 8, "{name} has {} colours", colours.len());
            // The corner has nothing but the window's ground.
            let corner = pixels.last().unwrap();
            ((corner.r, corner.g, corner.b), colours)
        };
        let show = |page: &str, argument: Option<&str>| {
            let argument = argument.map(ToOwned::to_owned);
            app.state.core.borrow_mut().open(page, argument);
            example::wait(page, || {
                app.state.tick(&app.window);
                slint::platform::update_timers_and_animations();
                (app.window.get_current_id() == page && app.state.rows.row_count() > 0)
                    .then_some(())
            });
        };
        show(search::ID, Some("example"));
        draw("search-light");
        show(about::ID, None);
        draw("about-light");
        show("example", None);
        let (light, _) = draw("example-light");
        app.window.set_dark(true);
        let (dark, _) = draw("example-dark");
        assert_ne!(light, dark);
        // An icon of each format is in the picture, in a colour nothing else has.
        example::svg(&fixture.path("icon.svg"), 24, "#ff00ff");
        example::png(&fixture.path("icon.png"), 24, [0, 255, 255]);
        for (format, colour) in [("svg", (255, 0, 255)), ("png", (0, 255, 255))] {
            let path = fixture.path(&format!("icon.{format}"));
            let path = path.to_str().unwrap();
            let argument = Some(format!("icon={path}"));
            app.state.core.borrow_mut().open("example", argument);
            example::wait(path, || {
                app.state.tick(&app.window);
                app.state.rows.iter().any(|r| r.icon == path).then_some(())
            });
            let (_, colours) = draw(&format!("icon-{format}"));
            assert!(colours.contains(&colour), "no {format} icon");
        }
        app.state
            .core
            .borrow_mut()
            .event(Event::Clicked { id: "ask".into() });
        example::wait("the dialog", || {
            app.state.tick(&app.window);
            app.window.get_dialog_open().then_some(())
        });
        draw("dialog-dark");
        app.close();
    }
}
