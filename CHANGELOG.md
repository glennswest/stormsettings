# Changelog

## [Unreleased]

### 2026-12-31
- **test, docs (#3):** test what the page guide says of icons, placeholders, empty choices, arrange areas, disabled rows and dialogs, and say exactly which icons are found (SET-124).
- **build (#4):** link Settings with stormrt, without C: the one C function of `wasmtime` is defined in Rust, so Lite keeps Wasm pages. `deploy/build-rpm.sh` makes the package, after the tests ran on stormrt, and `deploy/publish-rpm.sh` uploads it to StormStar's channel `appstream`.
- **fix (#1):** open a deep link to a probed page once the page has answered, instead of always showing Search; only the page shown can open another.
- **fix (#1):** keep the text and cursor of a field, an open choice and a block being moved when the page sends another view or rows come and go; show the page's own later value; keep nothing typed for another page or dialog.
- **fix (#1):** redraw a setting when its value changes although the page's view does not, and put a choice the page refuses back.
- **fix (#1):** bound the answers of a page that wait, so that one that floods Settings neither stalls the window nor fills the memory.
- **fix (#1):** say why a setting was not stored without marking the page as stopped; offer Start again only for a page that stopped.
- **fix (#1):** close a dialog with Esc and not with a press beside its controls; do not tell passwords to screen readers.
- **fix (#1):** follow the dark scheme, show Slint's `AboutSlint` widget in About Settings, let the window be resized, stop pages when Settings closes, ask about every probed page that needs permission, and have `--list` wait for probed pages.
- **fix (#5):** rows and the sidebar begin at the top, and controls and icons are centred in their rows.
- **refactor (#1):** move the window from `main` to `app`; page and dialog share one row component.
- **test (#1):** cover the spec's acceptance cases with the example page as a program and as a component, a stand-in for stormdesk-settingsd, and the window driven by pointer and keyboard. Pictures of the window are kept where `STORMSETTINGS_SHOTS` names a directory.

### 2026-12-30
- **feat (#1):** add the versioned page API, native and Wasm page runners, manifest discovery, live page updates, typed settings and admin locks, search, deep links, and the Settings host window.
- **docs (#1):** describe page packaging, CLI usage, the spec and its acceptance cases.
- **fix (#1):** preserve deep link arguments through user page grants, keep damaged settings files unchanged on failed writes, and render page icons, field hints and dialog controls.
- **fix (#1):** run Wasm page cleanup when removed, refresh a page's view after it becomes available again, honor arrange dimensions and disabled pointer controls, show unselected choices empty, and let the page API compile for `wasm32-wasip2`. The component contract is now page API 0.2.
- **fix (#1):** reject invalid control values and ambiguous action IDs, switch a duplicate page to the fallback payload when its path changes, and clear text drafts when a page opens another page.
- **fix (#1):** end a launched native page if its input or output thread cannot start.

### 2026-12-26
- **chore:** repository created (owner, 2026-12-26: "yes, create them and move the issues").
