# Rust Library API Reference: camoufox

Reference for the public modules and types exported by the `camoufox` crate.

---

## Crate Layout & Module Overview

```text
camoufox/
├── api/             # High-level browser automation (Browser, BrowserContext, MainFrame)
├── codec/           # Wire encoding/decoding (NUL-delimited JSON RPC frames)
├── config/          # Launch arguments, profile layout, environment variables
├── obs/             # Observability, protocol tracing, structured logging
├── process/         # Unix process management (spawn, pipe setup, readiness, lifecycle)
├── protocol/        # Juggler protocol types, error kinds, event demuxing, session state
├── transport/       # Reader/writer transport abstractions
└── cli/             # Daemon and client CLI infrastructure (feature = "cli")
```

---

## 1. `camoufox::api`

High-level browser automation layer.

### `Browser`

Represents a running browser connection attached to the root Juggler session.

```rust,no_run
# fn doc_test(conn: camoufox::protocol::client::Connection, root: camoufox::protocol::client::Session) -> Result<(), Box<dyn std::error::Error>> {
use camoufox::api::browser::{Browser, BrowserOptions};
use camoufox::api::context::ContextOptions;

let browser = Browser::connect(conn, root, BrowserOptions::default())?;
let context = browser.new_context(ContextOptions::default())?;
browser.close()?;
# Ok(())
# }
```

Key methods:
- `Browser::connect(connection, root_session, options)`: Connect to an established Juggler connection.
- `browser.new_context(options)`: Create a new isolated profile context.
- `browser.default_context(options)`: Configure and return the `BrowserContext` for the browser's persistent on-disk profile. Requires connecting with `BrowserOptions::attach_to_default_context: true` to receive page and popup events. Its `close()` only drops the handle; call `Browser::close()` to close pages and flush profile storage.
- `browser.version()`: Returns the browser version string if queried.
- `browser.user_agent()`: Returns the browser User-Agent string.
- `browser.close()`: Consumes the handle and gracefully terminates the browser.

### `BrowserContext`

Represents an isolated browsing context or the browser's persistent default
context, with its own cookies and storage. `new_context` creates a private
context; `default_context` uses the on-disk launch profile.

```rust,no_run
# fn doc_test(context: &camoufox::api::context::BrowserContext) -> Result<(), Box<dyn std::error::Error>> {
use camoufox::api::context::CookieOptions;

// Open a new page pinned to its top frame
let page = context.new_main_frame()?;

// Inspect cookies
let cookies = context.get_cookies()?;

// Set cookies
let cookie = CookieOptions {
    name: "session".into(),
    value: "abc".into(),
    url: None,
    domain: Some(".example.com".into()),
    path: Some("/".into()),
    secure: None,
    http_only: None,
    same_site: None,
    expires: None,
};
context.set_cookies(&[cookie])?;

// Clear cookies
context.clear_cookies()?;

// Retrieve newly opened popups adopted by the registry
let popups = context.take_popups();
# Ok(())
# }
```

Key methods:
- `context.context_id()`: Returns the context's unique ID string. For the default context, this is empty (`""`).
- `context.new_main_frame()`: Creates a new tab/page and returns a `MainFrame` handle pinned to the top frame.
- `context.get_cookies()`: Retrieves all cookies stored in the context.
- `context.set_cookies(cookies)`: Sets one or more cookies.
- `context.clear_cookies()`: Clears all cookies from the context.
- `context.take_popups()`: Returns and drains any popup pages adopted by the context registry.
- `context.close()`: Consumes the handle, closes and removes a private context. For the default context, it only drops the handle and returns `Ok(())`; use `Browser::close()` to close pages and flush storage.

### `MainFrame`

Represents an open page handle structurally pinned to the top frame.

```rust,no_run
# fn doc_test(page: &camoufox::api::main_frame::MainFrame) -> Result<(), Box<dyn std::error::Error>> {
use camoufox::api::dialog::DialogPolicy;
use camoufox::api::main_frame::{NavigateOptions, NavigateOutcome};
use std::time::Duration;

let timeout = Duration::from_secs(10);

// Navigate
let outcome: NavigateOutcome = page.navigate("https://example.com", NavigateOptions::default(), timeout)?;
let _status = outcome.status_code;

// JavaScript evaluation
let raw_title: serde_json::Value = page.evaluate("document.title", timeout)?;
let main_world_val: serde_json::Value = page.evaluate_main_world("window.location.href", timeout)?;

// Dialog handling
page.set_dialog_policy(DialogPolicy::Manual);
if let Some(d) = page.pending_dialog() {
    page.handle_dialog(&d.id, true, None);
}

// History & reload
page.reload()?;
page.go_back()?;
page.go_forward()?;

// Frame inspection
let top_id = page.frame_id();
let frames = page.frames();

// Close page
page.close()?;
# Ok(())
# }
```

Key methods:
- `page.navigate(url, options, timeout)`: Navigates to a URL. Returns `Result<camoufox::api::main_frame::NavigateOutcome, ProtocolError>` containing `nav_id: Option<String>` and `status_code: Option<u16>`.
- `page.evaluate(expr, timeout)`: Evaluates JavaScript in the isolated world. Returns raw `Result<serde_json::Value, ProtocolError>` matching the Juggler `Runtime.evaluate` response (value is under `val["result"]["value"]`). Page exceptions return `Ok` containing an `exceptionDetails` object.
- `page.evaluate_main_world(expr, timeout)`: Evaluates JavaScript in the main page world. Unwraps and returns the evaluated value directly as `Result<serde_json::Value, ProtocolError>`.
- `page.evaluate_in_frame(frame_id, expr, timeout)`: Evaluates JavaScript scoped to a child frame. Returns raw `Result<serde_json::Value, ProtocolError>` matching `evaluate`.
- `page.resolve_child_frame(parent_id, selector, timeout)`: Resolves a child frame ID from a CSS selector.
- `page.set_file_input_files(frame_id, object_id, files)`: Sets files on a file input element with a default 60-second timeout. Dispatches `input` and `change` events.
- `page.set_file_input_files_with_timeout(frame_id, object_id, files, timeout)`: Sets files on a file input element within an explicit command timeout. Dispatches `input` and `change` events.
- `page.insert_text(text)`: Inserts text into the currently focused element.
- `page.dispatch_key_event(params)`: Dispatches a raw keyboard event.
- `page.dispatch_mouse_event(params)`: Dispatches a raw mouse event.
- `page.dispatch_wheel_event(params)`: Dispatches a raw wheel scroll event.
- `page.screenshot(options)`: Captures a PNG or JPEG screenshot.
- `page.pending_dialog()`: Returns the currently pending dialog, if any.
- `page.handle_dialog(dialog_id, accept, prompt_text)`: Responds to a dialog.
- `page.set_dialog_policy(policy)`: Sets dialog handling policy (`Manual`, `Accept`, `Dismiss`).
- `page.frames()`: Returns tracked frame IDs and their parent frame IDs.
- `page.is_closed()`: Returns true if the page session was closed or detached.
- `page.close()`: Closes the page target.

File-input methods take `frame_id: &str`, `object_id: &str`, and `files: &[&str]`;
the timeout variant also takes `std::time::Duration`. The object ID must refer to
the file input in the target frame, obtained through `Runtime.evaluate` with
`returnByValue: false`. Release it with `page.dispose_object(context_id, object_id)`
after use. These methods send the protocol request directly; the CLI's `upload`
adds selector/frame/shadow resolution and validates file paths and input attributes.

---

### Humanized input (feature = `"humanize"`)

`camoufox::api::input::{Humanizer, ActionReport, HumanizeError, Interruption}`
is the stateful facade over mouse, keyboard, wheel, interval, pacing and RNG
planners. `Humanizer::new(profile, interval, seed)` takes a validated
`profile::HumanProfile`, an `interval::MoveInterval` and a `u64` seed. Keep one
per page. `hover`, `click`, `fill`, `type_text`, `press` and `scroll` are generic
over `pacing::InputSink` (implemented by `MainFrame`) and accept absolute
`std::time::Instant` deadlines. Raw `MainFrame` methods remain unchanged.
See the [usage example](howto-library-usage.md#humanized-input).

The optional feature requires a C++20 compiler and C++ standard library for the
vendored SigmaDrift shim; builds without it stay pure Rust with no `cc` dependency
or C++ compilation. In a CLI build with `humanize`, launched instances are
humanized by default. Precedence: launch flag > `CAMOUFOX_HUMANIZE=0` > default.
`launch --no-humanize` disables it; `launch --humanize-profile <path.json>` loads
calibration, otherwise `HumanProfile::default()` applies. The environment variable
is read by the daemon process at launch, not forwarded by the client. In a build
without the feature, `--no-humanize` is a no-op; `--humanize-profile` fails with
kind `invalid_argument` and message
`this camoufox binary was built without the humanize feature`.

`ActionReport` serializes into CLI action data with these optional fields:

| JSON field | Meaning |
| --- | --- |
| `warnings` | Non-empty list of timing/cadence warnings. |
| `pasted` | Non-empty list of unmappable character runs sent via `insert_text`. Mappable characters use keydown/keyup; newline is Enter. `fill` inserts literal tabs via the reported paste path; `type` keeps Tab key events. |
| `scroll_fallback` | Only `true`: programmatic scrolling was required. |
| `humanize_compressed` | Only `true`: the planned timeline exceeded 0.8 × remaining budget and was uniformly compressed to fit. Rust field: `compressed`. |

Empty lists and false flags are omitted, not emitted as `[]` or `false`.
The deadline begins when the daemon receives the request. Wheel scrolling falls
back immediately for horizontal-only or non-wheel clipping geometry; otherwise it falls
back after three consecutive notches each making less than 1 px of progress, or
when the wheel phase consumes half the remaining budget. Selectorless scrolling
wheels until `scrollY` is unchanged for three notches or reaches the bottom,
then falls back to `scrollTo` bottom. One notch is a 100 px wheel delta.

Official v159 reports an 8 ms interval (also the default when
`Browser.getInfo.moveIntervalMs` is absent). Launch output and the first
humanized action per page warn:
`running at 125 Hz (official Camoufox move interval 8 ms)`.
On the first humanized move per loaded page, coalesced-event timestamps verify
the interval; a discrepancy greater than 1 ms produces a warning and the measured
interval is used. This feature does not make the official browser run at 500 Hz.

A dialog, navigation or protocol error stops multi-step input; in-flight replies
are awaited. CLI interruptions report `typed` or `path_completed` (fraction) and,
for pointer progress, `last_point` (last acknowledged coordinates). Every fallback, cadence warning, pasted run, and compression decision accumulated before failure is retained in structured Rust error progress and daemon error data. A dialog during an unfinished fill reports `filled: false`, omits the requested `value`, and retains the dialog and progress; report-aware Rust entry points retain that information, while the legacy Rust fill wrapper returns an error. Document replacement reports `navigation`; removal of a scoped frame reports `frame_detached` with its frame selector. Inspect
`HumanizeError` before retrying. No input continues into the new document.
An action begun after a trusted `beforeunload` but before the new document commits
can still act on the old document until commit, then stops with kind `navigation`
(R26).

Selector clicks re-resolve and hit-test just before pressing, re-aim once if
needed, then fail with kind `selector_not_found` and message
`target moved or is covered: <selector>` if still blocked. Coordinate clicks
press the exact requested pixel.

Long `type` and `fill` requests send each mapped character as acknowledged keydown/keyup events (plus Shift events when needed). On official v159 each dispatch costs about 7.5 ms, so a simple character costs at least about 15 ms before human timing and document checks. At the default 30-second timeout, long text can stop with partial input. Planned timing above 80% of the remaining budget is uniformly compressed and reports `humanize_compressed: true`; compression cannot remove protocol round-trip cost. Increase the command's `--timeout` (for example, `--timeout 120`) to allow natural timing, or launch with `--no-humanize` for bulk text entry. Long mapped text never automatically switches to paste.

**Known limitations:** a long humanized CLI action holds the instance and delays
other commands on that instance, even on other pages (A4). Other instances are
unaffected. Held-button moves on official v159 are delivered one per refresh
frame, without hover-style batching (F-4); drag is measured/documented only, with
no batching assertion. The browser patch follow-up is in [TODOS.md](../TODOS.md).

---

## 2. `camoufox::config`

Process and launch configuration.

### `LaunchConfig`

Configuration struct passed to `process::unix::spawn`:

```rust,no_run
use camoufox::config::LaunchConfig;
use std::path::PathBuf;

let config = LaunchConfig {
    executable: PathBuf::from("/path/to/camoufox"),
    profile_dir: Some(PathBuf::from("/tmp/profile")),
    headless: true,
    args: vec![],
    env: std::collections::HashMap::new(),
    persistent: false,
    timeout: std::time::Duration::from_secs(180),
    close_timeout: std::time::Duration::from_secs(30),
    ..Default::default()
};
```

*Note:* `profile_dir` must be `Some(...)`. `LaunchConfig::validate()` returns `Err(ConfigError::MissingProfile)` when it is `None`; `process::unix::spawn` runs that validation and surfaces it as a `ProcessError` wrapping an `io::Error` with the message "profile_dir must be set before launch".

### `default_executable()`

```rust,no_run
let exe: std::path::PathBuf = camoufox::config::default_executable();
```

Where the CLI and the integration tests find the browser when no path is given:

1. `$CAMOUFOX_BIN`, if set and non-empty.
2. The install marked active in `<cache>/config.json` (`active_version`).
3. The newest `<cache>/browsers/<repo>/<version>/camoufox`.
4. `<cache>/camoufox` (legacy layout), returned even if missing.

`<cache>` is `$XDG_CACHE_HOME/camoufox` when that is an absolute path, else `$HOME/.cache/camoufox`. This matches where the Python `camoufox fetch` installs on Linux; on macOS, set `CAMOUFOX_BIN`.

---

## 3. `camoufox::process` (Unix Only)

Unix process spawning, readiness detection, and lifecycle management.

- `process::unix::spawn(config)`: Launches the browser process with anonymous pipes on fd 3 and fd 4. Returns a `LaunchedProcess` containing `child`, `command_pipe`, and `response_pipe`.
- `process::readiness::wait_for_ready(child, timeout)`: Watches stdout and stderr concurrently for the Juggler readiness banner.

---

## 4. `camoufox::protocol`

Low-level Juggler protocol types, error handling, and session state.

### `ProtocolErrorKind`

Non-exhaustive enum classifying protocol error variants:
- `Response`: Server returned a protocol error object.
- `FrameDetached`: Scoped frame was detached or navigated away.
- `ScriptException`: JavaScript evaluation threw an exception.
- `NotIframe`: Matched element is not an iframe.
- `FrameNotFound`: Selector did not match any iframe.
- `ShadowRoot`: Element has no open shadow root.
- `Closed`: Target or connection was closed.
- `Crashed`: Renderer process crashed.
- `DialogOpened`: Interrupted by an unhandled JavaScript dialog.
- `Transport`: Pipe or socket I/O error.
- `Timeout`: Request deadline expired.
- `NavigationBecameDownload`: Navigation diverted into a file download.

### `DownloadInfo`

Structured metadata attached to `ProtocolError` when kind is `NavigationBecameDownload`:
- `url`: String
- `frame_id`: Option of String
- `download_id`: Option of String

---

## 5. `camoufox::obs`

Observability and structured protocol logging.

- `ProtocolLogger`: Unit struct (`pub struct ProtocolLogger;`) and logging helpers for tracing incoming and outgoing protocol traffic at `TRACE` level.

---

## 6. `camoufox::cli` (feature = `"cli"`)

- `InstanceManager::upload(instance_id, page_id, selector, paths, frames, timeout)`:
  Requires absolute regular-file paths, validated before page access. Returns
  basenames and an `InteractionOutcome` that may contain a dialog.
- `InstanceManager::{record_start, record_stop, replay_start, replay_stop}`:
  Manage per-page HTTP cassettes, including subframes. Start methods take a
  cassette directory; recording also takes URL regex filters, replay a
  `match_body` boolean. Stop methods return JSON counts and retained repeat results.
- `LaunchOptions::profile_dir`: Optional persistent profile path. Use
  `LaunchOptions::default()` followed by field assignment to configure it.
- `prepare_profile_dir(path)`: Validates an absolute empty directory or profile
  containing `prefs.js` or `times.json`, creates missing directories with mode
  0700, removes group/other permissions, and returns the canonical path.
- `Instance::persistent_profile_dir()`: Returns the canonical persistent path,
  or `None` for temporary profiles.
- `commands::{RecordAction, ReplayAction}`: CLI start/stop actions.
- `commands::find_external_subcommand(name)`: Finds an executable
  `camoufox-<name>` in absolute `PATH` entries; built-in dispatch takes precedence.
- `ipc::DaemonResponse`: `ok`, optional `data`, optional `error`, and optional
  error `kind`. Use `ok`, `ok_empty`, and `err` constructors. Success omits `kind`;
  `client::send_request` backfills missing error kinds from older daemon messages
  and preserves daemon-provided values, including unknown values.
- `error_kind::ErrorKind`: Stable snake_case categories for selection, timeouts,
  dialogs, frames, navigation, instance/page lookup, arguments, I/O, daemon, and
  other errors. Treat unknown wire values as `other`. CLI execution failures exit
  1; client argument validation exits 2 with `invalid_argument`, while local
  path-resolution failures exit 1 with `io`. Clap parsing errors exit 2 with text
  diagnostics. External subcommands forward their own exit status.

`ErrorKind`, `DaemonRequest`, `DaemonResponse`, and `LaunchOptions` are
`#[non_exhaustive]`; enum matches require a wildcard. `ManagedMainFrame.main_frame`
is `Arc<MainFrame>`; private fields prevent struct-literal construction and require
`..` when destructuring. See the [CLI reference](reference-cli.md) for cassette
format, scope, lifecycle, and external-subcommand environment conventions.
