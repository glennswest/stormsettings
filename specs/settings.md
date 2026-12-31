# Settings and its page API — Spec

Prefix: SET. Issue: #1. Numbers continue those of stormdesk's `specs/settings.md`; where the two
differ, this one holds for the Settings app. API version: 0.2.

## Words

- A **page** is one entry of the sidebar. A **page plugin** is a directory with a `manifest.toml`.
- A **native** page is a program from the project that owns the function. It is written against the
  `stormsettings-api` crate, implements its `Page` trait and runs as a process of its own.
- A **settings-page** is a Wasm component made from the same trait, run inside Settings with limits.
- A **built-in** page is compiled into Settings through the same trait: Search and About Settings.

## Requirements

| ID | Level | Requirement |
|---|---|---|
| SET-101 | MUST | Every page is a plugin, Search and About Settings included. All implement the one `Page` trait and exchange the same messages; Settings treats none specially but for where it runs. |
| SET-102 | MUST | A manifest declares id, title, version, `api-version`, kind, icon, sidebar group and order, search terms, typed settings keys, capabilities and requirements. One that does not parse, or has an unknown field, is not loaded; About Settings names it and says why. |
| SET-103 | MUST | Native pages are programs. The program speaks the messages as JSON lines on standard input and output. When it ends or sends something else, its page says so and offers to start it again; Settings goes on. |
| SET-104 | MUST | A Wasm page is a component of the world `settings-page` in `wit/page.wit`. Its memory is at most 64 MiB in all and each call has a fuel budget; a page that exceeds either is stopped, says so, and can be started again. When the host removes a healthy component, it calls the world's `stop` export and the page's `Page::stop`. When Settings closes, every page is stopped so, and has 2.5 s in all. |
| SET-105 | MUST | A Wasm page reaches only what its manifest declares and was granted: `files:<directory>` (read only), `system-bus:<name>`, `session-bus:<name>`. Anything else is refused without ending the page. |
| SET-106 | MUST | Pages are found in `/usr/share/stormsettings/pages` and `/usr/local/share/stormsettings/pages` (both kinds), and in `$XDG_DATA_HOME/stormsettings/pages` (Wasm only). A user's own page with capabilities runs only after the user allowed them on the page; the answer is kept, and asked for again when the page wants more. The user is asked about one page at a time, the one shown first. |
| SET-107 | MUST | A page installed, changed or removed while Settings runs appears, restarts or goes within 3 s, without a restart. When the page shown is removed, the first page is shown. |
| SET-108 | MUST | Two pages with one id, or one settings key, do not both load: built-in before system before user, then the first directory. The other is named in About Settings. |
| SET-109 | MUST | A page whose backend is missing is hidden from the sidebar and from search: one of its `requires.paths` matches nothing, or the page says it is not available. It appears when that changes. A page with `probe = true` is started at once and stays hidden until it says it is available. |
| SET-110 | MUST | `stormsettings PAGE [ARGUMENT]` opens the page, and hands it the argument. For a page that is hidden or not there, Search opens with the name and says so. A probed page that has not answered yet is opened when it says it is available, unless the user opened another meanwhile. A page can open another only while it is shown. |
| SET-111 | MUST | One Settings window per session: a second start closes the first, and opens its own page with the activation token it was given, so the window comes to the front. |
| SET-112 | MUST | Settings keys are typed (`bool`, `int` with range and step, `choice`, `string`) with default and description. Settings draws and stores a key shown on a page itself. |
| SET-113 | MUST | Values are the default, then the administrator's from `/etc/stormsettings/settings.d/*.toml`, then the user's from `$XDG_CONFIG_HOME/stormsettings/settings.toml`. The file is replaced atomically; a failed write changes nothing, and the page says why and goes on. Values of pages that are not installed are kept. |
| SET-114 | MUST | A key in an administrator file's `locked` array cannot be changed by the user or a page, and is shown as locked. If an administrator file cannot be read or parsed, every key is locked, and Settings names the file. |
| SET-115 | MUST | A manifest with `settings-in = "stormdesk"` has its keys kept by stormdesk-settingsd (`org.stormdesk.Settings1`), with the locks of `/etc/stormdesk/settings.d`. |
| SET-116 | MUST | Search finds pages by title, search terms, and their keys' descriptions, every word of the query matching, best first; choosing a result opens the page. |
| SET-117 | MUST | A page's view is sections of rows. A row has an icon, title, subtitle and one control: switch, choice, number, text (also password), buttons, progress, a settings key, or blocks to arrange. A view may have a status line and one dialog. Disabled rows accept no pointer events; an unselected choice is empty, and an arrange area uses the page's dimensions. Esc and a press outside a dialog close it; a press beside its controls does not. A password is not told to screen readers. The room a short page leaves is under its rows. |
| SET-118 | MUST | Settings never waits for a page: at most 16 answers of one page wait to be shown, and the page waits with the next. A view has at most 2000 rendered rows and buttons, and a message at most 8 MiB; more is an error of that page. Action ids, including buttons and arrange blocks, are present and unambiguous; numbers, choices, progress and arrange geometry have valid values. |
| SET-119 | MUST | A view that changes keeps the text and cursor of a field being typed in, and a block being moved, also when rows come or go above it. A value of the page's own that was not typed replaces the text. Nothing typed on one page or dialog is kept for another. |
| SET-120 | MUST | Sidebar groups are, in order: `desktop`, `devices`, `network`, `system`, `apps`. Search is above them, About Settings last. Within a group, pages are by `order`, then title. |
| SET-121 | MUST | About Settings shows the version, the API version, the pages installed, those that did not load and why, Slint's attribution with its `AboutSlint` widget, and the licences of the software in Settings. |
| SET-122 | MUST | `stormsettings --list` prints the pages with their state, without a window; it waits at most 5 s for probed pages to answer. `--pages DIR` adds a directory of pages, for those who write one. |
| SET-123 | MUST | The window follows stormdesk's light or dark scheme while it is open. |
| SET-124 | MUST | An icon of a page or row is a name in the icon theme `stormdesk` or, failing that, `hicolor`, or the absolute path of a file that ends in `.svg` or `.png`. One that is missing, cannot be read or is larger than 4 MiB leaves its place empty (#3). |

## Acceptance

Each is a test of the same number in the crates.

- **SET-101-a** — Given the example page, when it runs as a program and as a Wasm component, then the
  same events give the same views.
- **SET-102-a** — Given a manifest with an unknown field, a bad id, a wrong API version or a default out
  of range, then it is refused with the reason, and About Settings shows it.
- **SET-103-a** — Given a running native page, when its program is made to end, then the page says it
  stopped, and Start again brings it back.
- **SET-104-a** — Given a Wasm page that loops for ever, or takes memory without end, then it is
  stopped with the reason, and Settings answers.
- **SET-104-b** — Given a healthy Wasm page being removed, then its `Page::stop` runs before its component is dropped.
- **SET-105-a** — Given a Wasm page with no capabilities, when it reads a file or calls a bus, then it is
  refused and goes on; with `files:` granted it reads below that directory and cannot write.
- **SET-106-a** — Given a user's page with a capability, then it does not run until allowed; after a
  restart it runs without asking. A native page in the user's directory is not loaded.
- **SET-107-a** — Given a running Settings, when a page's directory appears, changes and goes, then the
  page appears, restarts and goes.
- **SET-108-a** — Given a user's page with a system page's id or key, then the system's is loaded.
- **SET-109-a** — Given `requires.paths` that matches nothing, then the page is in neither sidebar nor
  search; when the path appears, it is in both. The same for a probed page that says so.
- **SET-110-a** — Given a deep link with an argument, then that page is shown and gets the argument; for
  an unknown or hidden one, Search says so.
- **SET-110-b** — Given a deep link to a probed page that has not answered, then the page is shown with its
  argument once it says it is available. Given a page that is not shown, when it opens another, then
  the page shown stays.
- **SET-111-a** — Given a running instance, when another starts, then the first ends and the second runs.
- **SET-112-a, SET-113-a** — Given a key of each kind on a page, when it is changed in the window, then the
  file has the value, and the page is told.
- **SET-113-b** — Given a settings file that cannot be written, when a key is changed, then the page says
  why, runs on, and the next change that is stored takes the message away.
- **SET-114-a** — Given a locked key, then its control is disabled and a page's change is refused; given a
  broken administrator file, all are.
- **SET-115-a** — Given a service at `org.stormdesk.Settings1`, then a key's value comes from it, a change
  goes to it, and a refusal is shown.
- **SET-116-a** — Given pages with terms and keys, then a query finds them in order, and a click opens one.
- **SET-117-a** — Given a view with every control, when each is used with the pointer, then the page gets
  its event.
- **SET-117-b** — Given a dialog, then Esc and a press outside close it, a press beside its controls does
  not, and its password is neither told nor kept.
- **SET-117-c** — Given a text without a value, a choice without a selection and an area of 320 × 120, then
  the placeholder shows until something is typed, the choice is empty until one is chosen, and the area
  has that size in pixels (#3).
- **SET-117-d** — Given disabled rows with every control, when each is pressed, then the page gets no
  event (#3).
- **SET-117-e** — Given a dialog with a switch, a choice and a number and no button, then they work as on
  a page, and it has a Close button, which sends `DialogClosed` (#3).
- **SET-118-a** — Given a page that sends more than 8 MiB or more than 2000 rows, then that page
  stops with a reason while Settings remains responsive.
- **SET-118-b** — Given a page that sends duplicate or empty action ids, an out-of-range number or
  choice, non-finite progress, or invalid arrange blocks, then its view is refused with a reason.
- **SET-118-c** — Given a page that sends without end, then Settings answers, and closes in time.
- **SET-119-a** — Given a field being typed in, when the page sends the view again, then the text stays.
- **SET-119-b** — Given a field being typed in or a block being moved, when rows are put above it or the
  page sends another view, then the text, the cursor and the hold stay.
- **SET-120-a** — Given pages in several groups and orders, then the sidebar shows Search first,
  those groups in the stated order with their pages sorted, and About Settings last.
- **SET-121-a** — Given valid and refused pages, then About Settings names them, the app and API
  versions, Slint, and the linked software's licences.
- **SET-122-a** — Given `--list` and `--pages DIR`, then pages in DIR appear with a state without
  opening a window.
- **SET-123-a** — Given the window, when the scheme changes, then it is drawn in the other colours.
- **SET-124-a** — Given icons in both themes and as files, then a name finds stormdesk's first, an SVG and
  a PNG file are in the window's picture, and any other leaves the place empty (#3).
