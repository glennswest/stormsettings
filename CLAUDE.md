# Agent contract for stormsettings

The Settings app for StormCOS Lite and stormdesk: the host and its page API. It has no pages of its
own but Search and About Settings; every other page lives in the project that owns its function.

## Source of truth

1. `specs/settings.md` defines behaviour. A behaviour that is not in it is added there first, with
   its issue number, and gets a test.
2. `docs/writing-a-page.md` is for the projects that write pages. It changes with the API.

## Rules

- `crates/stormsettings-api` is what other projects depend on: no UI toolkit, no D-Bus, no Wasm
  runtime in it. It also builds for `wasm32-wasip2`. A breaking change of the manifest, the messages
  or `wit/page.wit` bumps `API_VERSION`.
- `crates/stormsettings` is the app: `core` decides, `app` draws. Everything but `app` is tested
  without a window.
- UI is drawn from stormdesk's theme tokens and widgets; no literal colours.
- Clean room, as in stormdesk: no code, icons or names from other desktops.
- No `unwrap()`/`expect()` outside tests; `unsafe` is denied.
- What a page sends is untrusted: it is bounded, and a page that fails never takes Settings with it.
- Text a user types into a page can be a password: never log events or views.
- Build: `sc-build` runs `deploy/check.sh`, once per batch. The release build adds
  `deploy/build-rpm.sh`; after it passes, `deploy/publish-rpm.sh` uploads the RPM to StormStar
  (`appstream`). Its token is a private file: never print, copy or commit it.

## Work plan

Version 0.1.0 (pre-release).

- Code complete (2026-12-30): #1, the page API, host, discovery, page execution, settings,
  search, deep links and window. The source audit also fixed permission gated deep links, failed
  writes, icon rendering, field and dialog controls, Wasm cleanup, unavailable page refreshes,
  arrange sizing, disabled pointer controls, native program launch cleanup and Wasm target
  portability. Page API 0.2 includes the Wasm stop export.
  The full source audit also covered view bounds and action IDs, duplicate-page fallback and
  page-initiated navigation drafts. Batch build and test follow the pushed code.
- In progress (2026-12-31): #1, second audit. Host fixes: page messages are bounded and never starve
  the window, text fields keep their text when rows move and follow the page otherwise, dialogs keep
  their fields and close with Esc, a failed write is shown without stopping the page, the dark scheme,
  `--list` waits for probed pages, pages are stopped when Settings closes. Then the acceptance tests
  the spec names and the crates lack (SET-101, 103, 104, 105, 107, 111, 115 to 119, 121), the window
  moved from `main` to `app` so they can drive it. Then one `sc-build`.
- #4: code complete, unbuilt: the package on stormrt, with Wasm pages. #5: fixed with #1, unbuilt.
- #2 awaits the owner's choice of which projects own the Sound, Input, Network, Power and
  Notifications pages; this repository owns their page contract and host only.
