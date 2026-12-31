# Write a Settings page

`stormsettings-api` is the versioned contract for pages owned by other projects. Until its 0.1.0 crate release, depend on the repository with `stormsettings-api = { git = "https://github.com/glennswest/stormsettings", branch = "main" }` and pin Cargo's lock file to the revision tested. Implement `Page`. The example in `examples/page` can run as a native program or a `wasm32-wasip2` component. A page directory contains `manifest.toml` and either its native program or `extension.wasm`.

The workspace targets Rust 1.95 or newer. The page API has no dependency on the host's Wasm runtime.

The manifest declares `id`, `title`, `version`, `api-version = "0.2"`, `kind`, `icon`, `group`, optional `order` and `search` terms. A native page uses `kind = "native"` and `program = "path"`; a component uses `kind = "settings-page"`. See `examples/page/manifest.toml` for typed `[[setting]]` entries. The API validates every field and rejects unknown fields. `Page::render` returns sections and rows; the host sends `Event` values for controls and stores `Control::Setting` rows. A page can request a setting change with `Context::set` and open another page with `Context::open`. `Page::stop` runs when a healthy native or Wasm page is removed.

The host draws page controls with the shared Stormdesk theme. Pages supply row data and never create their own windows.
An icon is a desktop icon theme name or an absolute SVG or PNG path. `Control::Text` supports a placeholder, password entry and initial focus. A choice with no selected option is empty. Arrange controls use their `width` and `height` in pixels. Disabled rows cannot be activated. Dialog rows accept the same controls as ordinary page rows.

Use `stormsettings-api::serve(Page)` in the native program's `main`. It exchanges one JSON message per line on standard input and output; send diagnostics only to standard error. Native programs are installed under `/usr/share/stormsettings/pages` or `/usr/local/share/stormsettings/pages`. A component exports the `settings-page` world from `wit/page.wit` using `export_page!` and can also be installed under `$XDG_DATA_HOME/stormsettings/pages`. The host limits each component to 64 MiB and a fuel budget per call.

For a component, declare only needed capabilities: `files:/absolute/directory` for read access, `system-bus:org.example.Service` or `session-bus:org.example.Service`. User installed components ask before receiving them, and the host remembers the grant. `requires.paths` contains absolute paths, with `*` in a path component to match multiple names. A missing path hides the page. Use `probe = true` if the page must decide whether its backend is present; `Page::available` is checked after it starts.

Run `stormsettings --pages ./pages --list` to inspect a test directory. Run `stormsettings --pages ./pages PAGE [ARGUMENT]` to open a page directly. Pages added, replaced or removed while the app runs are rediscovered. Search indexes titles, terms and setting descriptions. About Settings lists rejected pages and their reasons.
