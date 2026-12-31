# stormsettings

The Settings app for StormCOS Lite and stormdesk. It hosts pages from the projects that own each function. Search and About Settings are its only built-in pages.

Pages implement the versioned [`stormsettings-api`](crates/stormsettings-api) crate as a native Rust program or a Wasm `settings-page` component. The host discovers installed pages live, hides pages without their backend, searches page titles and keys, and opens deep links with `stormsettings PAGE [ARGUMENT]`.

See [the spec](specs/settings.md) for behavior and [the page guide](docs/writing-a-page.md) for packaging. `stormsettings --list` shows installed pages and rejected manifests; `--pages DIR` adds a development directory. The app needs a stormdesk Wayland session. Run `deploy/check.sh` for formatting, Clippy, and the test suite. `deploy/build-rpm.sh OUTDIR` makes the package for StormCOS Lite, a static program without C on stormrt; `deploy/publish-rpm.sh FILE.rpm` uploads the package of a passed build to StormStar's channel `appstream`. MIT licence.
