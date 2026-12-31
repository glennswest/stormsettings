//! An example settings page with one of every control. `main.rs` makes it a program; built for
//! `wasm32-wasip2` this library is a Wasm component.

use stormsettings_api::{
    Block, Button, Context, Control, Dialog, Event, Level, Page, Row, Section, View,
};

/// The page's state.
#[derive(Debug)]
pub struct Example {
    on: bool,
    colour: Option<usize>,
    number: i64,
    text: String,
    asking: bool,
    selected: String,
    second: (f32, f32),
    ticks: u32,
    fast: bool,
    said: String,
    /// Rows above the controls, for tests of a view that grows.
    more: usize,
    /// Not available until the page is asked again (SET-109).
    away: bool,
    /// Fail in `stop`, which shows that it was called (SET-104).
    fail_at_stop: bool,
    /// Rows that cannot be used, an icon, and a dialog without buttons (SET-117, SET-124).
    disabled: bool,
    icon: String,
    bare: bool,
}

const COLOURS: [&str; 3] = ["Red", "Green", "Blue"];

impl Default for Example {
    fn default() -> Self {
        Self {
            on: false,
            colour: Some(0),
            number: 3,
            text: String::new(),
            asking: false,
            selected: "one".into(),
            second: (110.0, 20.0),
            ticks: 0,
            fast: false,
            said: "Ready".into(),
            more: 0,
            away: false,
            fail_at_stop: false,
            disabled: false,
            icon: "system-search".into(),
            bare: false,
        }
    }
}

impl Example {
    fn choice(&self) -> Control {
        Control::Choice {
            options: COLOURS.map(String::from).to_vec(),
            selected: self.colour,
        }
    }

    fn stepper(&self) -> Control {
        Control::Number {
            min: 0,
            max: 10,
            step: 1,
            value: self.number,
        }
    }

    fn blocks(&self) -> Vec<Block> {
        let block = |id: &str, (x, y): (f32, f32)| Block {
            id: id.into(),
            label: id.into(),
            x,
            y,
            width: 80.0,
            height: 50.0,
            selected: self.selected == id,
        };
        vec![block("one", (20.0, 20.0)), block("two", self.second)]
    }

    /// A file named by the deep link's argument: a component reads only what it was granted.
    fn read(&mut self, path: &str) {
        let read = std::fs::read_to_string(path);
        let written = std::fs::write(format!("{path}.new"), "x");
        self.said = match read {
            Ok(text) => format!("Read {}; write {}", text.trim(), written.is_ok()),
            Err(_) => format!("Refused; write {}", written.is_ok()),
        };
    }

    /// Ask a D-Bus service; in a component only.
    #[cfg(target_arch = "wasm32")]
    fn call(&mut self, service: &str) {
        use stormsettings_api::{Bus, Call};
        let call = Call {
            bus: Bus::Session,
            service: service.into(),
            path: "/org/freedesktop/DBus".into(),
            interface: "org.freedesktop.DBus".into(),
            method: "GetId".into(),
            arguments: vec![],
        };
        self.said = match crate::stormsettings_component::dbus_call(&call) {
            Ok(_) => "Called".into(),
            Err(e) => e.to_string(),
        };
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn call(&mut self, _: &str) {
        self.said = "A native page has a D-Bus library".into();
    }

    /// What tests of the host ask for (SET-103, SET-104, SET-109, SET-118).
    fn misbehave(&mut self, how: &str) {
        match how {
            "loop" => loop {
                std::hint::black_box(());
            },
            "memory" => {
                let mut all: Vec<Vec<u8>> = Vec::new();
                loop {
                    all.push(std::hint::black_box(vec![1; 1 << 20]));
                }
            }
            "end" => std::process::exit(3),
            "stop" => self.fail_at_stop = true,
            "away" => self.away = true,
            "more" => self.more += 1,
            "none" => self.colour = None,
            "disable" => self.disabled = true,
            "bare" => (self.asking, self.bare) = (true, true),
            "rows" => self.more = stormsettings_api::MAX_ROWS,
            "huge" => self.said = "x".repeat(stormsettings_api::MAX_MESSAGE),
            "flood" => {
                use std::io::Write as _;
                let mut out = std::io::stdout().lock();
                while writeln!(out, r#"{{"available":true}}"#).is_ok() {}
            }
            _ => {}
        }
    }
}

impl Page for Example {
    fn available(&mut self, _: &mut Context) -> bool {
        !self.away
    }

    fn stop(&mut self) {
        if self.fail_at_stop {
            std::process::exit(3);
        }
    }

    fn render(&mut self, _: &mut Context) -> View {
        let settings = ["greet", "volume", "manner", "name"]
            .iter()
            .fold(Section::new("Settings"), |s, k| {
                s.row(Row::setting(format!("example.{k}")))
            });
        let text = Control::Text {
            value: self.text.clone(),
            placeholder: "Type here".into(),
            password: false,
            focus: false,
        };
        let progress = Control::Progress {
            done: Some(self.number as f32 / 10.0),
        };
        let arrange = Control::Arrange {
            width: 320.0,
            height: 120.0,
            blocks: self.blocks(),
        };
        let more = (0..self.more).fold(
            Section::new("Controls").note("One of every control a page can have."),
            |section, n| section.row(Row::new(format!("more-{n}"), format!("Row {n}"))),
        );
        let mut controls = more
            .row(
                Row::new("lamp", "Lamp")
                    .subtitle("A switch")
                    .switch(self.on),
            )
            .row(Row::new("colour", "Colour").control(self.choice()))
            .row(Row::new("number", "Number").control(self.stepper()))
            .row(Row::new("text", "Text").control(text))
            .row(Row::new("done", "Progress").control(progress))
            .row(
                Row::new("link", "Search")
                    .subtitle("A row to click")
                    .icon(self.icon.clone())
                    .clickable(),
            )
            .row(Row::new("actions", "Buttons").buttons([
                Button::new("ask", "Ask").primary(),
                Button::new("fast", "Tick"),
            ]))
            .row(Row::new("blocks", "Blocks").control(arrange));
        for row in &mut controls.rows {
            row.enabled = !self.disabled;
        }
        let mut view = View::new()
            .status(Level::Info, self.said.clone())
            .section(controls)
            .section(settings);
        if self.asking && self.bare {
            view = view.dialog(Dialog {
                title: "Nothing to answer".into(),
                text: "A dialog has the controls a page has.".into(),
                rows: vec![
                    Row::new("d-lamp", "Dialog lamp").switch(self.on),
                    Row::new("d-colour", "Dialog colour").control(self.choice()),
                    Row::new("d-number", "Dialog number").control(self.stepper()),
                ],
                buttons: vec![],
            });
        } else if self.asking {
            view = view.dialog(Dialog {
                title: "Really?".into(),
                text: "A page can ask.".into(),
                rows: vec![Row::new("secret", "Password").control(Control::Text {
                    value: String::new(),
                    placeholder: String::new(),
                    password: true,
                    focus: true,
                })],
                buttons: vec![Button::new("no", "No"), Button::new("yes", "Yes").primary()],
            });
        }
        if self.fast {
            view = view.refresh_ms(100);
        }
        view
    }

    fn handle(&mut self, event: Event, cx: &mut Context) {
        match event {
            Event::Opened { argument: Some(a) } => match a.split_once('=') {
                Some(("read", path)) => self.read(path),
                Some(("call", service)) => self.call(service),
                Some(("icon", icon)) => self.icon = icon.into(),
                Some(("do", how)) => self.misbehave(how),
                Some(("set", name)) => cx.set("example.name", name),
                _ => self.said = format!("Opened with {a}"),
            },
            Event::Clicked { id } => match id.as_str() {
                "link" => cx.open("search", Some("example".into())),
                "ask" => self.asking = true,
                "fast" => self.fast = true,
                "yes" | "no" => {
                    self.asking = false;
                    self.said = format!("Answered {id}");
                }
                _ => {}
            },
            Event::DialogClosed => {
                (self.asking, self.bare) = (false, false);
                self.said = "Not answered".into();
            }
            Event::Switched { on, .. } => self.on = on,
            Event::Chosen { index, .. } => self.colour = Some(index),
            Event::Number { value, .. } => self.number = value,
            Event::Edited { id, text } if id == "text" => self.text = text,
            Event::Submitted { id, text } if id == "text" => {
                self.said = format!("Got {text}");
                self.text.clear();
            }
            Event::BlockPressed { block, .. } => self.selected = block,
            Event::BlockMoved { block, x, y, .. } => {
                if block == "two" {
                    self.second = (x, y);
                }
            }
            Event::Setting(s) => self.said = format!("{} is {}", s.key, s.value),
            Event::Woken => self.away = false,
            Event::Tick => {
                self.ticks += 1;
                self.said = format!("Ticked {}", if self.ticks > 1 { "again" } else { "once" });
            }
            _ => {}
        }
    }
}

stormsettings_api::export_page!(Example::default());
