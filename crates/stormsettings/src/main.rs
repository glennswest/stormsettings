//! Settings host: every page comes from its owner, with Search and About using the same page API.
mod about;
mod app;
mod bus;
mod core;
mod discover;
#[cfg(test)]
mod example;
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

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, bail};

use crate::app::App;
use crate::core::{Core, Places};

/// How long `--list` waits for the pages that say themselves whether they are available.
const TO_ANSWER: Duration = Duration::from_secs(5);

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

fn main() -> anyhow::Result<()> {
    let Args {
        list,
        pages: extra,
        page,
        argument,
    } = args()?;
    let mut core = Core::new(core::dirs(extra), Places::system());
    if list {
        core.settle(TO_ANSWER);
        for (id, state) in core.list() {
            println!("{id}\t{state}");
        }
        core.close();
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
    let app = App::new(core)?;
    app.follow_color_scheme();
    app.run()?;
    drop(stop);
    app.close();
    Ok(())
}
