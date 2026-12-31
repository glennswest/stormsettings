//! Wasm pages (SET-104, SET-105): a component with its share of memory and time, and nothing of the
//! system but what it was granted.

use std::collections::BTreeSet;
use std::path::Path;

use stormsettings_api::{Bus, Call, CallError, Capability};
use tracing::warn;
use wasmtime::component::{Component as Compiled, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Trap};
use wasmtime_wasi::{DirPerms, FilePerms, WasiCtx, WasiCtxView, WasiView};

use crate::bus;

mod bindings {
    #![allow(missing_debug_implementations, clippy::all, unsafe_code)]
    wasmtime::component::bindgen!({
        path: "../stormsettings-api/wit",
        world: "settings-page",
    });
}
use bindings::SettingsPage;
use bindings::stormsettings::page::host;

/// The one function wasmtime has in C (its `helpers.c`): whether LLVM's libunwind is the unwinder. It
/// is not, with glibc or with stormrt. As it is defined here, no C is linked, which stormrt refuses
/// (#4). The name has wasmtime's version: with another one the C is back, and the package's link fails.
mod no_c {
    #![allow(unsafe_code)]

    #[unsafe(export_name = "wasmtime_using_libunwind_47_0_4")]
    extern "C" fn using_libunwind() -> bool {
        false
    }
}

/// All the memory of a page.
const MEMORY: usize = 64 << 20;

/// The entries of all its tables.
const TABLES: usize = 100_000;

/// The fuel of one call: some instruction each, so well under a second.
const FUEL: u64 = 1_000_000_000;

/// The stack of a page's code. Its thread has more.
const STACK: usize = 512 << 10;

/// What a page may reach.
pub type Access = BTreeSet<Capability>;

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: Limits,
    access: Access,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// Counts what all memories and tables of a page have together.
#[derive(Default)]
struct Limits {
    memory: usize,
    tables: usize,
}

fn grow(all: &mut usize, by: usize, most: usize, what: &'static str) -> wasmtime::Result<bool> {
    let now = all.saturating_add(by);
    if now > most {
        return Err(wasmtime::Error::msg(what));
    }
    *all = now;
    Ok(true)
}

const TOO_MUCH_MEMORY: &str = "it used more than 64 MiB of memory";
const TOO_MANY_ENTRIES: &str = "its tables have too many entries";

impl ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let by = desired.saturating_sub(current);
        grow(&mut self.memory, by, MEMORY, TOO_MUCH_MEMORY)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let by = desired.saturating_sub(current);
        grow(&mut self.tables, by, TABLES, TOO_MANY_ENTRIES)
    }
}

impl host::Host for State {
    fn dbus_call(&mut self, request: String) -> Result<String, host::CallError> {
        let failed = |why: String| host::CallError::Failed(why);
        let call: Call = serde_json::from_str(&request).map_err(|e| failed(e.to_string()))?;
        let needs = match call.bus {
            Bus::System => Capability::SystemBus(call.service.clone()),
            Bus::Session => Capability::SessionBus(call.service.clone()),
        };
        if !self.access.contains(&needs) {
            return Err(host::CallError::Denied);
        }
        bus::call(&call).map_err(|e| match e {
            CallError::Denied => host::CallError::Denied,
            CallError::Failed(why) => failed(why),
        })
    }
}

/// A page's component, made and ready.
pub struct Component {
    store: Store<State>,
    page: SettingsPage,
}

impl std::fmt::Debug for Component {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Component").finish_non_exhaustive()
    }
}

/// Why a call ended, for the user.
fn why(e: &wasmtime::Error) -> String {
    if e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel) {
        return "it took too long to answer".into();
    }
    let limits = [TOO_MUCH_MEMORY, TOO_MANY_ENTRIES];
    let limit = e
        .chain()
        .map(ToString::to_string)
        .find(|e| limits.contains(&e.as_str()));
    limit.unwrap_or_else(|| format!("it failed: {}", e.root_cause()))
}

impl Component {
    pub fn load(path: &Path, access: Access) -> Result<Self, String> {
        Self::make(path, access).map_err(|e| {
            warn!(page = %path.display(), "a page cannot be loaded: {e:#}");
            why(&e)
        })
    }

    fn make(path: &Path, access: Access) -> wasmtime::Result<Self> {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .consume_fuel(true)
            .max_wasm_stack(STACK);
        let engine = Engine::new(&config)?;
        let component = Compiled::from_binary(&engine, &std::fs::read(path)?)?;
        let mut linker = Linker::<State>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        SettingsPage::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)?;
        // No arguments, environment, input or network; what it prints as an error goes to the log.
        let mut wasi = WasiCtx::builder();
        wasi.inherit_stderr();
        for capability in &access {
            if let Capability::Files(dir) = capability
                && let Err(e) =
                    wasi.preopened_dir(dir, dir.to_string_lossy(), DirPerms::READ, FilePerms::READ)
            {
                // Not there on this machine: the page finds nothing, as anyone would.
                warn!(dir = %dir.display(), "a page's directory: {e}");
            }
        }
        let state = State {
            wasi: wasi.build(),
            table: ResourceTable::new(),
            limits: Limits::default(),
            access,
        };
        let mut store = Store::new(&engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(FUEL)?;
        let page = SettingsPage::instantiate(&mut store, &component, &linker)?;
        Ok(Self { store, page })
    }

    /// Give it a message, and get its answers.
    pub fn message(&mut self, message: &str) -> Result<Vec<String>, String> {
        let answers = self
            .store
            .set_fuel(FUEL)
            .and_then(|()| self.page.call_message(&mut self.store, message));
        answers.map_err(|e| {
            warn!("a page failed: {e:#}");
            why(&e)
        })
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.store
            .set_fuel(FUEL)
            .and_then(|()| self.page.call_stop(&mut self.store))
            .map_err(|e| why(&e))
    }
}
