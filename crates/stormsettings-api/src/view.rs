//! What a page shows (SET-117): sections of rows, each with one control. Settings draws it.

use serde::{Deserialize, Serialize};

/// The most rows in a view, its dialog's included (SET-118).
pub const MAX_ROWS: usize = 2000;

/// A page's content.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct View {
    /// A line above the sections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    pub sections: Vec<Section>,
    /// Shown over the page, which takes no input until it is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<Dialog>,
    /// Send [`Event::Tick`](crate::Event::Tick) this often while the page is shown; at least 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_ms: Option<u32>,
}

/// A line that says how things are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Rows under a title.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Section {
    pub title: String,
    /// A paragraph under the title.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub rows: Vec<Row>,
}

/// A question or form over the page. Its rows' events are like the page's; Esc and a click outside it
/// send [`Event::DialogClosed`](crate::Event::DialogClosed), and the page then leaves it out.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Dialog {
    pub title: String,
    pub text: String,
    pub rows: Vec<Row>,
    /// At the bottom, such as Cancel and Connect.
    pub buttons: Vec<Button>,
}

/// One line of a section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Row {
    /// Names the row in events; one in a view, and the same from view to view.
    pub id: String,
    /// A name in the icon theme `stormdesk` or `hicolor`, or the absolute path of an SVG or PNG file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    /// A click on the row itself is an event.
    pub clickable: bool,
    pub enabled: bool,
    pub control: Control,
}

impl Default for Row {
    fn default() -> Self {
        Self {
            id: String::new(),
            icon: String::new(),
            title: String::new(),
            subtitle: String::new(),
            clickable: false,
            enabled: true,
            control: Control::None,
        }
    }
}

/// What a row is used with.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    #[default]
    None,
    Switch {
        on: bool,
    },
    Choice {
        options: Vec<String>,
        /// The place of the one in use; none is shown as empty.
        selected: Option<usize>,
    },
    Number {
        min: i64,
        max: i64,
        step: i64,
        value: i64,
    },
    Text {
        value: String,
        #[serde(default)]
        placeholder: String,
        /// What is typed is not shown.
        #[serde(default)]
        password: bool,
        /// Takes the keyboard when it appears.
        #[serde(default)]
        focus: bool,
    },
    Buttons(Vec<Button>),
    Progress {
        /// From 0 to 1; `None` while there is no telling.
        done: Option<f32>,
    },
    /// One of the page's settings keys: Settings shows its value and lock, and stores a change.
    Setting {
        key: String,
    },
    /// Blocks on an area, which the user can move, such as monitors.
    Arrange {
        width: f32,
        height: f32,
        blocks: Vec<Block>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Button {
    pub id: String,
    pub label: String,
    /// The one to press.
    pub primary: bool,
}

impl Button {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            primary: false,
        }
    }

    #[must_use]
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Block {
    pub id: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub selected: bool,
}

impl View {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn section(mut self, section: Section) -> Self {
        self.sections.push(section);
        self
    }

    #[must_use]
    pub fn status(mut self, level: Level, text: impl Into<String>) -> Self {
        self.status = Some(Status {
            level,
            text: text.into(),
        });
        self
    }

    #[must_use]
    pub fn dialog(mut self, dialog: Dialog) -> Self {
        self.dialog = Some(dialog);
        self
    }

    #[must_use]
    pub fn refresh_ms(mut self, every: u32) -> Self {
        self.refresh_ms = Some(every);
        self
    }

    /// All rows, the dialog's last.
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        let dialog = self.dialog.iter().flat_map(|d| &d.rows);
        self.sections.iter().flat_map(|s| &s.rows).chain(dialog)
    }

    /// Whether Settings can show it safely and route every action unambiguously.
    pub fn check(&self) -> Result<(), ViewError> {
        let controls = self.rows().map(|row| match &row.control {
            Control::Buttons(buttons) => buttons.len().max(1),
            _ => 1,
        });
        if controls.sum::<usize>() + self.dialog.as_ref().map_or(0, |d| d.buttons.len()) > MAX_ROWS
        {
            return Err(ViewError::TooManyRows);
        }
        let mut ids = std::collections::HashSet::new();
        let mut control_ids = std::collections::HashSet::new();
        for row in self.rows() {
            let acts = row.clickable
                || !matches!(
                    row.control,
                    Control::None
                        | Control::Progress { .. }
                        | Control::Setting { .. }
                        | Control::Buttons(_)
                );
            if acts && row.id.is_empty() {
                return Err(ViewError::NoId(row.title.clone()));
            }
            if !row.id.is_empty() && !ids.insert(&row.id) {
                return Err(ViewError::SameId(row.id.clone()));
            }
            match &row.control {
                Control::Buttons(buttons) => {
                    for button in buttons {
                        if button.id.is_empty() {
                            return Err(ViewError::NoId(button.label.clone()));
                        }
                        if !control_ids.insert(button.id.as_str()) {
                            return Err(ViewError::SameId(button.id.clone()));
                        }
                    }
                }
                Control::Setting { key } => {
                    if key.is_empty() {
                        return Err(ViewError::NoId(row.title.clone()));
                    }
                    if !control_ids.insert(key.as_str()) {
                        return Err(ViewError::SameId(key.clone()));
                    }
                }
                _ if acts => {
                    if !control_ids.insert(row.id.as_str()) {
                        return Err(ViewError::SameId(row.id.clone()));
                    }
                }
                _ => {}
            }
            match &row.control {
                Control::Number {
                    min,
                    max,
                    step,
                    value,
                } if min >= max || *step < 1 || value < min || value > max => {
                    return Err(ViewError::Number(row.id.clone()));
                }
                Control::Choice { options, selected }
                    if selected.is_some_and(|i| i >= options.len()) =>
                {
                    return Err(ViewError::Choice(row.id.clone()));
                }
                Control::Progress { done: Some(done) }
                    if !done.is_finite() || !(0.0..=1.0).contains(done) =>
                {
                    return Err(ViewError::Progress(row.id.clone()));
                }
                Control::Arrange {
                    width,
                    height,
                    blocks,
                } => {
                    let sizes = blocks.iter().flat_map(|b| [b.x, b.y, b.width, b.height]);
                    let good = |v: f32| v.is_finite() && v.abs() <= 4096.0;
                    if *width <= 0.0
                        || *height <= 0.0
                        || blocks.iter().any(|b| b.width <= 0.0 || b.height <= 0.0)
                        || ![*width, *height].into_iter().chain(sizes).all(good)
                    {
                        return Err(ViewError::Arrange(row.id.clone()));
                    }
                    let mut block_ids = std::collections::HashSet::new();
                    for block in blocks {
                        if block.id.is_empty() || !block_ids.insert(&block.id) {
                            return Err(ViewError::Arrange(row.id.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(dialog) = &self.dialog {
            for button in &dialog.buttons {
                if button.id.is_empty() {
                    return Err(ViewError::NoId(button.label.clone()));
                }
                if !control_ids.insert(button.id.as_str()) {
                    return Err(ViewError::SameId(button.id.clone()));
                }
            }
        }
        Ok(())
    }
}

/// Why a view cannot be shown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ViewError {
    #[error("the view has more than {MAX_ROWS} rendered rows and buttons")]
    TooManyRows,
    #[error("the control \"{0}\" has no id")]
    NoId(String),
    #[error("two controls have the id \"{0}\"")]
    SameId(String),
    #[error("the number \"{0}\" has an invalid range or value")]
    Number(String),
    #[error("the choice \"{0}\" has an invalid selection")]
    Choice(String),
    #[error("the progress \"{0}\" is outside 0 to 1")]
    Progress(String),
    #[error("the blocks of \"{0}\" have invalid geometry or ids")]
    Arrange(String),
}

impl Section {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    #[must_use]
    pub fn row(mut self, row: Row) -> Self {
        self.rows.push(row);
        self
    }
}

impl Row {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    /// A row for the page's settings key; its title is the key's description.
    pub fn setting(key: impl Into<String>) -> Self {
        Self {
            control: Control::Setting { key: key.into() },
            ..Self::default()
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    #[must_use]
    pub fn clickable(mut self) -> Self {
        self.clickable = true;
        self
    }

    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[must_use]
    pub fn control(mut self, control: Control) -> Self {
        self.control = control;
        self
    }

    #[must_use]
    pub fn switch(self, on: bool) -> Self {
        self.control(Control::Switch { on })
    }

    /// One button, whose event has the row's id.
    #[must_use]
    pub fn button(self, label: impl Into<String>) -> Self {
        let id = self.id.clone();
        self.control(Control::Buttons(vec![Button::new(id, label)]))
    }

    #[must_use]
    pub fn buttons(self, buttons: impl IntoIterator<Item = Button>) -> Self {
        self.control(Control::Buttons(buttons.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_goes_through_json() {
        let view = View::new()
            .status(Level::Warning, "slow")
            .refresh_ms(500)
            .section(
                Section::new("One")
                    .row(Row::new("a", "A").switch(true))
                    .row(Row::setting("x.y"))
                    .row(Row::new("b", "B").button("Go")),
            )
            .dialog(Dialog::default());
        let json = serde_json::to_string(&view).unwrap();
        assert_eq!(serde_json::from_str::<View>(&json).unwrap(), view);
        // What is left out has its default.
        let short: View =
            serde_json::from_str(r#"{"sections":[{"rows":[{"title":"T"}]}]}"#).unwrap();
        assert!(short.sections[0].rows[0].enabled);
    }

    #[test]
    fn set_118_a_view_is_checked() {
        let one = |row: Row| View::new().section(Section::new("").row(row)).check();
        assert_eq!(one(Row::new("a", "A").switch(true)), Ok(()));
        assert_eq!(
            one(Row::new("", "A").switch(true)),
            Err(ViewError::NoId("A".into()))
        );
        let number = |min, max| {
            one(Row::new("n", "").control(Control::Number {
                min,
                max,
                step: 1,
                value: 0,
            }))
        };
        assert_eq!(number(0, 1), Ok(()));
        assert!(number(1, 1).is_err());
        let block = Block {
            x: f32::NAN,
            ..Block::default()
        };
        let arrange = Control::Arrange {
            width: 1.0,
            height: 1.0,
            blocks: vec![block],
        };
        assert!(one(Row::new("r", "").control(arrange)).is_err());
        assert!(
            one(Row::new("r", "").control(Control::Arrange {
                width: 0.0,
                height: 1.0,
                blocks: vec![],
            }))
            .is_err()
        );
        let twice = Section::new("")
            .row(Row::new("a", ""))
            .row(Row::new("a", ""));
        assert_eq!(
            View::new().section(twice).check(),
            Err(ViewError::SameId("a".into()))
        );
        let mut many = Section::new("");
        many.rows = vec![Row::default(); MAX_ROWS + 1];
        assert_eq!(
            View::new().section(many).check(),
            Err(ViewError::TooManyRows)
        );
    }

    #[test]
    fn set_117_118_all_controls_are_bounded_and_identified() {
        let one = |control| {
            View::new()
                .section(Section::new("").row(Row::new("control", "Control").control(control)))
                .check()
        };
        assert_eq!(
            one(Control::Choice {
                options: vec!["a".into()],
                selected: Some(1),
            }),
            Err(ViewError::Choice("control".into()))
        );
        assert_eq!(
            one(Control::Progress {
                done: Some(f32::NAN)
            }),
            Err(ViewError::Progress("control".into()))
        );
        assert_eq!(
            one(Control::Number {
                min: 0,
                max: 10,
                step: 1,
                value: 11,
            }),
            Err(ViewError::Number("control".into()))
        );
        assert_eq!(
            one(Control::Arrange {
                width: 100.0,
                height: 100.0,
                blocks: vec![Block {
                    id: String::new(),
                    width: 10.0,
                    height: 10.0,
                    ..Block::default()
                }],
            }),
            Err(ViewError::Arrange("control".into()))
        );
        assert_eq!(
            one(Control::Buttons(vec![Button::new("", "Go")])),
            Err(ViewError::NoId("Go".into()))
        );
        assert_eq!(
            one(Control::Buttons(vec![
                Button::new("go", "Go"),
                Button::new("go", "Again")
            ])),
            Err(ViewError::SameId("go".into()))
        );
        assert_eq!(
            one(Control::Buttons(
                (0..=MAX_ROWS)
                    .map(|n| Button::new(format!("button-{n}"), "Go"))
                    .collect(),
            )),
            Err(ViewError::TooManyRows)
        );
        let dialog = Dialog {
            buttons: vec![Button::new("go", "Go")],
            ..Dialog::default()
        };
        assert_eq!(
            View::new()
                .section(Section::new("").row(Row::new("go", "Go").clickable()))
                .dialog(dialog)
                .check(),
            Err(ViewError::SameId("go".into()))
        );
    }
}
