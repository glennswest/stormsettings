//! The page trait, and the messages between a page and Settings (SET-101).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Value, View};

/// A settings page.
///
/// Settings calls it from one thread, one call at a time. After each call it asks whether the page is
/// available and, if so, for its view, and shows what changed.
pub trait Page {
    /// Before anything else; the settings' values are there. Work that waits goes to a thread or
    /// task, which keeps [`Context::waker`] and calls it when there is something new.
    fn start(&mut self, _cx: &mut Context) {}

    /// Whether there is something to set: a page that is not available is hidden (SET-109).
    fn available(&mut self, _cx: &mut Context) -> bool {
        true
    }

    /// What the page shows now.
    fn render(&mut self, cx: &mut Context) -> View;

    /// Something happened.
    fn handle(&mut self, _event: Event, _cx: &mut Context) {}

    /// Settings closes, or the page is removed; what must not stay is undone here.
    fn stop(&mut self) {}
}

/// What happens to a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    /// The page is shown, by a click or by `stormsettings PAGE ARGUMENT` (SET-110).
    Opened {
        argument: Option<String>,
    },
    /// Another page is shown.
    Left,
    /// A clickable row, or a button.
    Clicked {
        id: String,
    },
    Switched {
        id: String,
        on: bool,
    },
    /// A choice, by its place in the options.
    Chosen {
        id: String,
        index: usize,
    },
    Number {
        id: String,
        value: i64,
    },
    /// The text of a field changed.
    Edited {
        id: String,
        text: String,
    },
    /// Enter was pressed in a field.
    Submitted {
        id: String,
        text: String,
    },
    /// A block was pressed.
    BlockPressed {
        id: String,
        block: String,
    },
    /// A block was moved and let go with its top left there.
    BlockMoved {
        id: String,
        block: String,
        x: f32,
        y: f32,
    },
    /// The user wants the dialog gone.
    DialogClosed,
    /// One of the page's settings has this value now.
    Setting(Setting),
    /// As often as the view's `refresh_ms` says.
    Tick,
    /// [`Context::waker`] was called.
    Woken,
}

impl Event {
    /// Whether it is a click on `id`.
    pub fn clicked(&self, id: &str) -> bool {
        matches!(self, Self::Clicked { id: i } if i == id)
    }
}

/// The value of a settings key, and whether the administrator locked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub locked: bool,
}

/// From Settings to a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToPage {
    /// The first message.
    Start {
        settings: Vec<Setting>,
    },
    Event(Event),
}

/// From a page to Settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FromPage {
    Available(bool),
    View(View),
    /// Store a setting; [`Event::Setting`] follows where it is stored.
    Set {
        key: String,
        value: Value,
    },
    /// Show another page.
    Open {
        page: String,
        argument: Option<String>,
    },
}

/// Makes Settings call the page again, from any thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What a page can ask of Settings.
pub struct Context {
    settings: BTreeMap<String, Setting>,
    out: Vec<FromPage>,
    waker: Option<Waker>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context").finish_non_exhaustive()
    }
}

impl Context {
    /// The value of one of the page's settings.
    pub fn setting(&self, key: &str) -> Option<&Value> {
        self.settings.get(key).map(|s| &s.value)
    }

    /// Whether the administrator locked it.
    pub fn locked(&self, key: &str) -> bool {
        self.settings.get(key).is_some_and(|s| s.locked)
    }

    /// Have a setting stored. It has the value once [`Event::Setting`] says so; where it is refused,
    /// Settings says why.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.out.push(FromPage::Set {
            key: key.into(),
            value: value.into(),
        });
    }

    /// Show another page.
    pub fn open(&mut self, page: impl Into<String>, argument: Option<String>) {
        self.out.push(FromPage::Open {
            page: page.into(),
            argument,
        });
    }

    /// For the page's threads. A Wasm page has none: it uses the view's `refresh_ms`.
    pub fn waker(&self) -> Option<Waker> {
        self.waker.clone()
    }
}

/// The message bus a [`Call`] goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bus {
    System,
    Session,
}

/// A D-Bus call of a Wasm page (SET-105), made with the function `export_page!` defines. Native pages
/// use a D-Bus library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub bus: Bus,
    pub service: String,
    pub path: String,
    pub interface: String,
    pub method: String,
    #[serde(default)]
    pub arguments: Vec<Argument>,
}

/// An argument, by its D-Bus type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Argument {
    Bool(bool),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Strings(Vec<String>),
}

/// Why a [`Call`] has no reply.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("the page may not use this service")]
    Denied,
    #[error("{0}")]
    Failed(String),
}

/// Runs a page: messages in, messages out. Programs, Wasm components and built-in pages all use it.
pub struct Driver<P> {
    page: P,
    cx: Context,
    available: Option<bool>,
    shown: Option<View>,
}

impl<P> std::fmt::Debug for Driver<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

impl<P: Page> Driver<P> {
    pub fn new(page: P, waker: Option<Waker>) -> Self {
        Self {
            page,
            cx: Context {
                settings: BTreeMap::new(),
                out: Vec::new(),
                waker,
            },
            available: None,
            shown: None,
        }
    }

    /// Give the page a message, and get what it answers.
    pub fn message(&mut self, message: ToPage) -> Vec<FromPage> {
        match message {
            ToPage::Start { settings } => {
                self.cx.settings = settings.into_iter().map(|s| (s.key.clone(), s)).collect();
                self.page.start(&mut self.cx);
            }
            ToPage::Event(event) => {
                if let Event::Setting(s) = &event {
                    self.cx.settings.insert(s.key.clone(), s.clone());
                }
                self.page.handle(event, &mut self.cx);
            }
        }
        let available = self.page.available(&mut self.cx);
        if self.available != Some(available) {
            self.available = Some(available);
            self.cx.out.push(FromPage::Available(available));
        }
        if available {
            let view = self.page.render(&mut self.cx);
            if self.shown.as_ref() != Some(&view) {
                self.shown = Some(view.clone());
                self.cx.out.push(FromPage::View(view));
            }
        } else {
            self.shown = None;
        }
        std::mem::take(&mut self.cx.out)
    }

    pub fn stop(&mut self) {
        self.page.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Row, Section};

    struct Lamp {
        there: bool,
    }

    impl Page for Lamp {
        fn available(&mut self, _: &mut Context) -> bool {
            self.there
        }
        fn render(&mut self, cx: &mut Context) -> View {
            let on = cx.setting("lamp.on") == Some(&true.into());
            View::new().section(Section::new("Lamp").row(Row::new("on", "On").switch(on)))
        }
        fn handle(&mut self, event: Event, cx: &mut Context) {
            match event {
                Event::Switched { on, .. } => cx.set("lamp.on", on),
                Event::Woken => self.there = true,
                Event::DialogClosed => cx.open("other", None),
                _ => {}
            }
        }
    }

    fn setting(on: bool) -> Setting {
        Setting {
            key: "lamp.on".into(),
            value: on.into(),
            locked: false,
        }
    }

    #[test]
    fn a_page_answers_with_what_changed() {
        let mut d = Driver::new(Lamp { there: false }, None);
        let start = ToPage::Start {
            settings: vec![setting(false)],
        };
        assert_eq!(d.message(start), [FromPage::Available(false)]);
        let out = d.message(ToPage::Event(Event::Woken));
        assert!(matches!(
            &out[..],
            [FromPage::Available(true), FromPage::View(_)]
        ));
        // Nothing changed: nothing is sent.
        assert_eq!(d.message(ToPage::Event(Event::Tick)), []);
        let switched = Event::Switched {
            id: "on".into(),
            on: true,
        };
        let set = FromPage::Set {
            key: "lamp.on".into(),
            value: true.into(),
        };
        assert_eq!(d.message(ToPage::Event(switched)), [set]);
        let out = d.message(ToPage::Event(Event::Setting(setting(true))));
        assert!(matches!(&out[..], [FromPage::View(_)]));
        let open = FromPage::Open {
            page: "other".into(),
            argument: None,
        };
        assert_eq!(d.message(ToPage::Event(Event::DialogClosed)), [open]);
    }

    #[test]
    fn messages_go_through_json() {
        let m = ToPage::Event(Event::Opened {
            argument: Some("x".into()),
        });
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, r#"{"event":{"opened":{"argument":"x"}}}"#);
        assert_eq!(serde_json::from_str::<ToPage>(&json).unwrap(), m);
        assert_eq!(
            serde_json::to_string(&ToPage::Event(Event::Tick)).unwrap(),
            r#"{"event":"tick"}"#
        );
    }

    #[test]
    fn returning_page_sends_its_view_again() {
        struct Blink(bool);
        impl Page for Blink {
            fn available(&mut self, _: &mut Context) -> bool {
                self.0
            }
            fn render(&mut self, _: &mut Context) -> View {
                View::new()
            }
            fn handle(&mut self, event: Event, _: &mut Context) {
                if let Event::Switched { on, .. } = event {
                    self.0 = on;
                }
            }
        }
        let mut driver = Driver::new(Blink(true), None);
        assert!(matches!(
            driver
                .message(ToPage::Start { settings: vec![] })
                .as_slice(),
            [FromPage::Available(true), FromPage::View(_)]
        ));
        assert_eq!(
            driver.message(ToPage::Event(Event::Switched {
                id: "x".into(),
                on: false
            })),
            [FromPage::Available(false)]
        );
        assert!(matches!(
            driver
                .message(ToPage::Event(Event::Switched {
                    id: "x".into(),
                    on: true
                }))
                .as_slice(),
            [FromPage::Available(true), FromPage::View(_)]
        ));
    }
}
