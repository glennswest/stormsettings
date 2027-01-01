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
- Done (2026-12-31): #1, with its second audit and the acceptance tests; #4, the package on stormrt with
  Wasm pages; #5, the layout. Build `sc-build-7f3da945ae` of 4b97afc: 67 tests, and 55 of them again on
  stormrt (all but the window's). Its RPM is on StormStar, `appstream` dev. Not run yet: the package
  in an image of Lite, on StormKernel.
- Done (2026-12-31): #3, a test for each claim of the page guide's paragraph on controls and icons. Build
  `sc-build-48a70badce` of d588219: 71 tests, and 56 of them again on stormrt. Its RPM is on StormStar.
- #2 awaits the owner's choice of which projects own the Sound, Input, Network, Power and
  Notifications pages; this repository owns their page contract and host only.
