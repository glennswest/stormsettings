//! The page API of the Settings app (`specs/settings.md`): what a project needs to put a page of its
//! own into Settings.
//!
//! A page is a directory with a [`manifest`](Manifest) and a program or Wasm component made from an
//! implementation of [`Page`]. It gives Settings a [`View`] and gets [`Event`]s; Settings draws the
//! view in the desktop's theme and keeps the page's typed settings [`Key`]s.
//!
//! ```no_run
//! use stormsettings_api::{Context, Event, Page, Row, Section, View};
//!
//! #[derive(Default)]
//! struct Hello {
//!     clicks: u32,
//! }
//!
//! impl Page for Hello {
//!     fn render(&mut self, _: &mut Context) -> View {
//!         let title = format!("Clicked {} times", self.clicks);
//!         View::new().section(Section::new("Hello").row(Row::new("again", title).button("Again")))
//!     }
//!     fn handle(&mut self, event: Event, _: &mut Context) {
//!         if event.clicked("again") {
//!             self.clicks += 1;
//!         }
//!     }
//! }
//!
//! fn main() -> std::io::Result<()> {
//!     stormsettings_api::serve(Hello::default())
//! }
//! ```
//!
//! The same page is a Wasm component with [`export_page!`] in a `cdylib` built for `wasm32-wasip2`.
//! `docs/writing-a-page.md` in the repository has the rest.

mod key;
mod manifest;
mod page;
mod serve;
pub mod store;
mod view;
#[macro_use]
mod wasm;

pub use key::{Key, Kind, Value};
pub use manifest::{Capability, Group, Manifest, ManifestError, PageKind, Requires, SettingsIn};
pub use page::{
    Argument, Bus, Call, CallError, Context, Driver, Event, FromPage, Page, Setting, ToPage, Waker,
};
pub use serve::{Input, run, serve};
pub use view::{
    Block, Button, Control, Dialog, Level, MAX_ROWS, Row, Section, Status, View, ViewError,
};

/// What `export_page!` uses in the crate that calls it.
#[doc(hidden)]
#[cfg(target_arch = "wasm32")]
pub use wit_bindgen;

#[doc(hidden)]
pub use serde_json;

/// The version of the manifest, the messages and `wit/page.wit`. A manifest names the one its page
/// was written for.
pub const API_VERSION: &str = "0.2";

/// The most bytes in one message (SET-118).
pub const MAX_MESSAGE: usize = 8 << 20;
