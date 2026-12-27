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
- Build: `sc-build` runs `deploy/check.sh`, once per batch.

## Work plan

Version 0.1.0 (pre-release).

- In progress (2026-12-26): #1, the whole of it: spec, page API crate, discovery, native and Wasm
  pages, settings store with locks, search, deep links, the window. Code first, then one build and
  one test round.
