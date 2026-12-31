//! Settings host: every page comes from its owner, with Search and About using the same page API.
mod about;
mod bus;
mod core;
mod discover;
mod grants;
mod icons;
mod instance;
mod search;
mod wasm;
mod worker;

mod ui {
    #![allow(
        clippy::all,
        clippy::unwrap_used,
        clippy::expect_used,
        missing_debug_implementations,
        unsafe_code
    )]
    slint::include_modules!();
}

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use slint::{ComponentHandle as _, Model as _, ModelRc, Timer, TimerMode, VecModel};
use stormsettings_api::{Control, Event, Kind, Section, Value};

use crate::core::{Core, Snapshot};

#[derive(Debug)]
struct Args {
    list: bool,
    pages: Option<PathBuf>,
    page: Option<String>,
    argument: Option<String>,
}

fn args() -> anyhow::Result<Args> {
    let mut list = false;
    let mut pages = None;
    let mut positional = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" => list = true,
            "--pages" => {
                pages = Some(PathBuf::from(
                    args.next().context("--pages needs a directory")?,
                ))
            }
            "--help" | "-h" => {
                println!("Usage: stormsettings [--list] [--pages DIR] [PAGE [ARGUMENT]]");
                std::process::exit(0);
            }
            _ if arg.starts_with('-') => bail!("unknown option {arg}"),
            _ => positional.push(arg),
        }
    }
    if positional.len() > 2 {
        bail!("a page takes at most one argument");
    }
    Ok(Args {
        list,
        pages,
        page: positional.first().cloned(),
        argument: positional.get(1).cloned(),
    })
}

fn rows(
    core: &Core,
    snapshot: &Snapshot,
    drafts: &BTreeMap<String, String>,
    icons: &mut icons::Icons,
) -> Vec<ui::PageRow> {
    let mut rows = Vec::new();
    for section in &snapshot.view.sections {
        if !section.title.is_empty() {
            rows.push(ui::PageRow {
                title: section.title.clone().into(),
                kind: "heading".into(),
                ..Default::default()
            });
        }
        if !section.note.is_empty() {
            rows.push(ui::PageRow {
                title: section.note.clone().into(),
                kind: "note".into(),
                ..Default::default()
            });
        }
        for row in &section.rows {
            let mut r = ui::PageRow {
                id: row.id.clone().into(),
                icon: row.icon.clone().into(),
                icon_image: icons.get(&row.icon),
                title: row.title.clone().into(),
                subtitle: row.subtitle.clone().into(),
                enabled: row.enabled,
                ..Default::default()
            };
            match &row.control {
                Control::None if row.clickable => r.kind = "click".into(),
                Control::None => r.kind = "note".into(),
                Control::Switch { on } => {
                    r.kind = "switch".into();
                    r.checked = *on;
                }
                Control::Choice { options, selected } => {
                    r.kind = "choice".into();
                    r.choices = ModelRc::new(VecModel::from(
                        options.iter().cloned().map(Into::into).collect::<Vec<_>>(),
                    ));
                    r.choice = selected.and_then(|n| i32::try_from(n).ok()).unwrap_or(-1);
                }
                Control::Number {
                    value, min, max, ..
                } => {
                    r.kind = "number".into();
                    r.value = value.to_string().into();
                    r.decrease = value > min;
                    r.increase = value < max;
                }
                Control::Text {
                    value,
                    placeholder,
                    password,
                    focus,
                } => {
                    r.kind = "text".into();
                    r.value = drafts.get(&row.id).unwrap_or(value).clone().into();
                    r.placeholder = placeholder.clone().into();
                    r.secret = *password;
                    r.focus_requested = *focus;
                }
                Control::Buttons(buttons) => {
                    if let Some(button) = buttons.first() {
                        r.kind = "button".into();
                        r.value = button.label.clone().into();
                        r.id = button.id.clone().into();
                    }
                }
                Control::Progress { done } => {
                    r.kind = "progress".into();
                    r.value = done
                        .map(|n| format!("{}%", (n * 100.).round()))
                        .unwrap_or_else(|| "Working…".into())
                        .into();
                }
                Control::Setting { key } => {
                    if let Some((setting, kind, description)) = core.control(key) {
                        r.id = key.clone().into();
                        r.title = description.into();
                        r.enabled &= !setting.locked;
                        match (kind, setting.value) {
                            (Kind::Bool, Value::Bool(on)) => {
                                r.kind = "switch".into();
                                r.checked = on;
                            }
                            (Kind::Int { min, max, .. }, Value::Int(value)) => {
                                r.kind = "number".into();
                                r.value = value.to_string().into();
                                r.decrease = value > min;
                                r.increase = value < max;
                            }
                            (Kind::Choice(options), Value::Str(value)) => {
                                r.kind = "choice".into();
                                r.choice = options
                                    .iter()
                                    .position(|x| x == &value)
                                    .and_then(|n| i32::try_from(n).ok())
                                    .unwrap_or(0);
                                r.choices = ModelRc::new(VecModel::from(
                                    options.into_iter().map(Into::into).collect::<Vec<_>>(),
                                ));
                            }
                            (Kind::Str, Value::Str(value)) => {
                                r.kind = "text".into();
                                r.value = drafts.get(key).unwrap_or(&value).clone().into();
                            }
                            _ => {}
                        }
                    }
                }
                Control::Arrange {
                    width,
                    height,
                    blocks,
                } => {
                    r.kind = "arrange".into();
                    r.area_width = *width;
                    r.area_height = *height;
                    r.blocks = ModelRc::new(VecModel::from(
                        blocks
                            .iter()
                            .map(|b| ui::BlockItem {
                                id: b.id.clone().into(),
                                label: b.label.clone().into(),
                                x: b.x,
                                y: b.y,
                                width: b.width,
                                height: b.height,
                                selected: b.selected,
                            })
                            .collect::<Vec<_>>(),
                    ));
                }
            }
            if let Control::Buttons(buttons) = &row.control {
                rows.extend(buttons.iter().map(|button| ui::PageRow {
                    id: button.id.clone().into(),
                    title: row.title.clone().into(),
                    kind: "button".into(),
                    value: button.label.clone().into(),
                    enabled: row.enabled,
                    checked: button.primary,
                    ..Default::default()
                }));
            } else {
                rows.push(r);
            }
        }
    }
    rows
}

fn paint(
    window: &ui::SettingsWindow,
    core: &Core,
    drafts: &BTreeMap<String, String>,
    previous: &mut Option<Snapshot>,
    row_model: &Rc<VecModel<ui::PageRow>>,
    icons: &mut icons::Icons,
) {
    let snapshot = core.snapshot();
    let status = snapshot.view.status.as_ref().map(|s| s.text.clone());
    if previous.as_ref() == Some(&snapshot) {
        return;
    }
    *previous = Some(snapshot.clone());
    window.set_current_id(snapshot.selected.clone().into());
    window.set_page_title(snapshot.title.clone().into());
    window.set_status(status.unwrap_or_default().into());
    window.set_can_restart(
        snapshot
            .view
            .status
            .as_ref()
            .is_some_and(|s| s.level == stormsettings_api::Level::Error),
    );
    let mut pages = Vec::new();
    let mut group = String::new();
    for nav in &snapshot.nav {
        if !nav.group.is_empty() && nav.group != group {
            group.clone_from(&nav.group);
            pages.push(ui::NavItem {
                id: "".into(),
                title: group.clone().into(),
                group: "".into(),
                icon: "".into(),
                icon_image: Default::default(),
            });
        }
        pages.push(ui::NavItem {
            id: nav.id.clone().into(),
            title: nav.title.clone().into(),
            group: nav.group.clone().into(),
            icon: nav.icon.clone().into(),
            icon_image: icons.get(&nav.icon),
        });
    }
    window.set_pages(ModelRc::new(VecModel::from(pages)));
    let next_rows = rows(core, &snapshot, drafts, icons);
    while row_model.row_count() > next_rows.len() {
        row_model.remove(row_model.row_count() - 1);
    }
    for (index, row) in next_rows.into_iter().enumerate() {
        if index < row_model.row_count() {
            if row_model.row_data(index).as_ref() != Some(&row) {
                row_model.set_row_data(index, row);
            }
        } else {
            row_model.push(row);
        }
    }
    if let Some((title, capabilities)) = &snapshot.pending {
        window.set_dialog_grant(true);
        window.set_dialog_rows(ModelRc::new(VecModel::from(Vec::<ui::PageRow>::new())));
        window.set_dialog_buttons(ModelRc::new(VecModel::from(Vec::<ui::PageRow>::new())));
        window.set_dialog_title(format!("Allow {title}?").into());
        window.set_dialog_text(capabilities.join("\n").into());
        window.set_dialog_open(true);
    } else if let Some(dialog) = &snapshot.view.dialog {
        window.set_dialog_grant(false);
        window.set_dialog_title(dialog.title.clone().into());
        window.set_dialog_text(dialog.text.clone().into());
        let mut dialog_view = snapshot.view.clone();
        dialog_view.sections = vec![Section::new("")];
        dialog_view.sections[0].rows = dialog.rows.clone();
        window.set_dialog_rows(ModelRc::new(VecModel::from(rows(
            core,
            &Snapshot {
                view: dialog_view,
                ..snapshot.clone()
            },
            drafts,
            icons,
        ))));
        window.set_dialog_buttons(ModelRc::new(VecModel::from(
            dialog
                .buttons
                .iter()
                .map(|b| ui::PageRow {
                    id: b.id.clone().into(),
                    kind: "button".into(),
                    value: b.label.clone().into(),
                    enabled: true,
                    checked: b.primary,
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        window.set_dialog_open(true);
    } else {
        window.set_dialog_open(false);
    }
}

fn main() -> anyhow::Result<()> {
    let Args {
        list,
        pages: extra,
        page,
        argument,
    } = args()?;
    let mut core = Core::new(core::dirs(extra));
    if list {
        for (id, state) in core.list() {
            println!("{id}\t{state}");
        }
        return Ok(());
    }
    let stop = core.watch();
    core.open(page.as_deref().unwrap_or(search::ID), argument);
    let quit = stormdesk_platform::install_from_env("org.stormcos.stormsettings")
        .context("Settings needs a Wayland session")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR is not set")?;
    instance::take_over(&runtime.join(instance::SOCKET), move || quit.quit())?;
    let window = ui::SettingsWindow::new()?;
    let row_model = Rc::new(VecModel::from(Vec::<ui::PageRow>::new()));
    window.set_rows(row_model.clone().into());
    let core = Rc::new(RefCell::new(core));
    let drafts = Rc::new(RefCell::new(BTreeMap::<String, String>::new()));
    {
        let core = core.clone();
        let drafts = drafts.clone();
        window.on_open_page(move |id| {
            drafts.borrow_mut().clear();
            core.borrow_mut().open(&id, None);
        });
    }
    macro_rules! event {
        ($name:ident, || $value:expr) => {{ let core = core.clone(); window.$name(move || core.borrow_mut().event($value)); }};
        ($name:ident, |$($arg:ident),+| $value:expr) => {{ let core = core.clone(); window.$name(move |$($arg),+| core.borrow_mut().event($value)); }};
    }
    event!(on_clicked, |id| Event::Clicked { id: id.into() });
    event!(on_switched, |id, on| Event::Switched { id: id.into(), on });
    event!(on_chosen, |id, index| Event::Chosen {
        id: id.into(),
        index: usize::try_from(index).unwrap_or(0)
    });
    {
        let core = core.clone();
        window.on_number_step(move |id, increase| core.borrow_mut().step_number(&id, increase));
    }
    {
        let core = core.clone();
        let drafts = drafts.clone();
        window.on_edited(move |id, text| {
            drafts.borrow_mut().insert(id.to_string(), text.to_string());
            core.borrow_mut().event(Event::Edited {
                id: id.into(),
                text: text.into(),
            });
        });
    }
    {
        let core = core.clone();
        let drafts = drafts.clone();
        window.on_submitted(move |id, text| {
            drafts.borrow_mut().remove(id.as_str());
            core.borrow_mut().event(Event::Submitted {
                id: id.into(),
                text: text.into(),
            });
        });
    }
    event!(on_close_dialog, || Event::DialogClosed);
    event!(on_block_pressed, |id, block| Event::BlockPressed {
        id: id.into(),
        block: block.into()
    });
    event!(on_block_moved, |id, block, x, y| Event::BlockMoved {
        id: id.into(),
        block: block.into(),
        x,
        y
    });
    {
        let core = core.clone();
        window.on_allow_page(move |allowed| core.borrow_mut().grant(allowed));
    }
    {
        let core = core.clone();
        window.on_restart_page(move || core.borrow_mut().restart());
    }
    let weak = window.as_weak();
    let timer = Timer::default();
    let mut previous = None;
    let mut last_tick = Instant::now();
    let mut last_probe = Instant::now();
    let mut tick_page = String::new();
    let mut draft_page = core.borrow().snapshot().selected;
    let mut icons = icons::Icons::new();
    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let mut core = core.borrow_mut();
            core.poll();
            if last_probe.elapsed() >= Duration::from_secs(1) {
                core.probe();
                last_probe = Instant::now();
            }
            let snapshot = core.snapshot();
            if draft_page != snapshot.selected {
                draft_page.clone_from(&snapshot.selected);
                drafts.borrow_mut().clear();
            }
            if tick_page != snapshot.selected {
                tick_page.clone_from(&snapshot.selected);
                last_tick = Instant::now();
            }
            if let Some(ms) = snapshot.view.refresh_ms
                && last_tick.elapsed() >= Duration::from_millis(u64::from(ms.max(100)))
            {
                core.event(Event::Tick);
                last_tick = Instant::now();
            }
            paint(
                &window,
                &core,
                &drafts.borrow(),
                &mut previous,
                &row_model,
                &mut icons,
            );
        }
    });
    window.run()?;
    drop(stop);
    Ok(())
}
