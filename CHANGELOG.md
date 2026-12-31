# Changelog

## [Unreleased]

### 2026-12-30
- **feat (#1):** add the versioned page API, native and Wasm page runners, manifest discovery, live page updates, typed settings and admin locks, search, deep links, and the Settings host window.
- **docs (#1):** describe page packaging, CLI usage, the spec and its acceptance cases.
- **fix (#1):** preserve deep link arguments through user page grants, keep damaged settings files unchanged on failed writes, and render page icons, field hints and dialog controls.
- **fix (#1):** run Wasm page cleanup when removed, refresh a page's view after it becomes available again, honor arrange dimensions and disabled pointer controls, show unselected choices empty, and let the page API compile for `wasm32-wasip2`. The component contract is now page API 0.2.
- **fix (#1):** reject invalid control values and ambiguous action IDs, switch a duplicate page to the fallback payload when its path changes, and clear text drafts when a page opens another page.
- **fix (#1):** end a launched native page if its input or output thread cannot start.

### 2026-12-26
- **chore:** repository created (owner, 2026-12-26: "yes, create them and move the issues").
