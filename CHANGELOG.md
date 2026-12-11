# Changelog

All notable changes to camoufox-rs are documented here.

## [0.3.0] - 2026-12-10

Humanized input via SigmaDrift (mouse, keyboard, wheel), Chromium `--control-socket` Unix domain socket backend (zero CDP), and multi-architecture GitHub Release binaries.

### Added

- **Humanized input (`--features humanize`)**: SigmaDrift C++20 motor-synergy trajectory generation (`vendor/sigmadrift/`, `csrc/sigmadrift_shim.cpp`), Fitts-law cadence resampler and deadline scheduler, unified key table with grapheme-safe typing, wheel-notch scrolling with bounded fallback, isolated-world / context-bound action execution, `--no-humanize` and `--humanize-profile` CLI launch flags, `Humanizer` library API, and property-based test crate (`pbt/`) with pinned-browser gate (`scripts/gate`, `.github/workflows/gate.yml`).
- **Chromium `--control-socket` backend**: `Backend::{Auto, Camoufox, Chromium}` and `control_socket` in `LaunchConfig`, full-duplex `UnixSocketTransport` (`AF_UNIX` `SOCK_STREAM` with NUL-delimited JSON framing), `process::unix::spawn_browser` with automatic executable detection (`chrome*`/`chromium*` vs Camoufox) and Linux DRM render-node GPU probing, persistent profile recognition for Chromium (`Local State` / `Default/Preferences`), and graceful `Page.addBinding` fallback when unsupported by the browser backend.
- **Release distribution pipeline**: `.github/workflows/release.yml` builds and publishes stripped `camoufox` (`--features cli,humanize`) binaries and `SHA256SUMS.txt` on `v*` tags for `linux-x86_64`, `linux-aarch64`, and `macos-aarch64`.

## [0.2.1] - 2026-11-23

Upload files to file inputs, record and replay network traffic, and keep browsing data across launches with persistent profiles.

### Breaking changes

This crate is pre-1.0. Although this is a patch release, the following public Rust API changes break code that constructs or exhaustively matches these types:

- `cli::error_kind::ErrorKind`, `cli::ipc::DaemonRequest`, `cli::ipc::DaemonResponse`, and `cli::instance::LaunchOptions` are `#[non_exhaustive]`. Enum matches need a wildcard; create responses with their constructors and launch options with `Default` followed by field assignment.
- `DaemonResponse` adds the public `kind: Option<String>` field. `DaemonRequest::Launch` and `LaunchOptions` add `profile_dir: Option<String>`.
- `DaemonRequest` adds `Upload`, `RecordStart`, `RecordStop`, `ReplayStart`, and `ReplayStop` variants.
- `cli::commands::Command` adds `Upload`, `Record`, `Replay`, and `External` variants, and its `Launch` variant adds `profile_dir: Option<PathBuf>`.
- `cli::instance::ManagedMainFrame.main_frame` is now `Arc<MainFrame>`. A new private field also prevents downstream struct-literal construction and requires `..` when destructuring.

### Behaviour changes

- Errors in `--json` output now include a machine-readable `kind`; successful responses omit it. Daemon error messages remain intact. Client-side argument validation reports `invalid_argument` with exit code 2; local path-resolution failures report `io` with exit code 1.
- Clients backfill missing error kinds from older daemons' messages and preserve daemon-provided kinds, including unknown values. Consumers should treat unknown kinds as `other`.
- Persistent `launch` success data confirms the canonical `profile_dir`; `list` includes it in JSON and plain output. If an older daemon cannot confirm profile support, the client stops the returned instance and reports a `daemon` error with restart instructions. Failed cleanup includes the instance ID for manual cleanup.
- `close-tab`, instance `stop`, popup closure, and daemon shutdown finalize active cassettes. Tab and popup cleanup get a 15-second budget after acquiring that page's network-operation lock and preserve other tabs' connections. Stop and shutdown share a 15-second budget across an instance's pages and may disconnect the browser at expiry. Unfinished recording exchanges report `finalize deadline exceeded`; the remaining index is published if writes succeed.
- `close-tab` and `stop` include finalization failures in success data as `cassette_errors` entries with `page_id`, `mode`, and `error`. Plain output warns on stderr and still exits 0. Popup cleanup and shutdown log failures.
- Repeated `record stop` and `replay stop` return the last result with `repeated: true`, including while a dialog is open. Results for up to 64 closed pages per instance also carry `page_closed: true`; retained failures remain errors. A failed start clears that mode's previous stop result.
- Protocol response waits use the timeout remaining after request setup and sending.
- External subcommands retry Unix `ETXTBSY` spawn failures up to five total attempts, waiting 10, 20, 30, and 40 ms. Other spawn failures return immediately. Missing commands retain clap's native errors, suggestions, and exit code 2.

### Added

- `upload` sets one or more regular files on file inputs, including hidden inputs, nested `--frame` scopes, and open shadow roots through ` >>> `. Relative paths resolve against the client's working directory; paths are validated before page access. Selection replaces existing files and dispatches `input` and `change`; multiple files require `multiple`. Plain output lists basenames; JSON returns `uploaded`, `selector`, and `files`, with optional `dialog` data if an upload handler opens a JavaScript dialog. Directory-picker (`webkitdirectory`) inputs are rejected with `invalid_argument`.
- `record start/stop` passively captures a page's HTTP(S) traffic, including subframes, with optional repeated `--url` regex filters. Format v1 (`camoufox-cassette`) stores `index.json` and deduplicated decoded bodies under `bodies/<sha256>`, publishing the index atomically at stop. Recording requires an absent or empty absolute directory, uses owner-only directories (0700) and files (0600), and refuses insecure existing directories.
- Recording respects Camoufox's body-buffer limits of 10 MB per response and 100 MB total. Failed and still-in-flight requests are excluded; unreadable or evicted bodies appear in `skipped` with method, URL, and reason. Write failures prevent index publication; abruptly killing the daemon leaves the cassette unpublished. Redirects can be recorded with empty bodies.
- `replay start/stop` serves recorded responses offline, matches method and exact URL, and optionally matches request-body SHA-256 with `--match-body`. Multipart boundaries are normalized for matching; absent and empty bodies remain distinct. Repeated requests consume responses in recorded order, then reuse the last response. Misses are aborted and reported by method/URL with counts, at most 1000 distinct entries, and an uncapped `missed_total`.
- Replay validates format v1, metadata, body hashes, and lengths before interception. Index files must be regular, non-symlink files of at most 64 MiB; bodies are streamed for validation and rechecked on demand. Missing or modified bodies abort requests and make stop return an I/O error. Validation, disk I/O, and draining run outside the instance lock so other page commands can continue; failed interception setup rolls back cleanly. Redirect cassettes are refused because redirected requests bypass interception. One recording or replay may run per page; popups and requests handled by service workers are outside its scope. Explicit stop commands allow 300 seconds to drain responses; replay stop drains accepted requests before restoring normal networking and caching.
- Cassettes scrub credential response headers and store no request headers or raw request bodies, only request-body hashes. URLs, query strings, redirect targets, and decoded response bodies remain verbatim and can contain secrets. Replay strips persistent-state and encoding/framing headers, sets the decoded content length and `Cache-Control: no-store`, and disables page caching while active. Cassette HTML and scripts still run with the origin's real storage; use trusted cassettes.
- `launch --profile-dir` keeps cookies, localStorage, IndexedDB, and other profile data across launches through the browser's default context, where pages and downloads are tracked. It accepts an absolute empty directory or a profile containing `prefs.js` or `times.json`, creates missing directories with mode 0700, rejects unrelated non-empty directories before changing permissions, removes group/other permissions while preserving special permission bits, and canonicalizes paths. The daemon reserves each canonical profile through launch and process exit, refusing concurrent launches through path aliases. Failed launches release reservations; stop and shutdown flush storage and keep the directory.
- External subcommands run `camoufox-<name>` executables from absolute `PATH` entries, forwarding arguments, environment, standard streams, and exit status. Built-ins take precedence. `CAMOUFOX_SOCKET` receives the absolute socket path; global `--json` sets `CAMOUFOX_JSON=1`, otherwise that variable is cleared. Global `--socket` also reads `CAMOUFOX_SOCKET`, with an explicit flag taking precedence.
- `cli::error_kind::ErrorKind` classifies errors as `selector_not_found`, `timeout`, `dialog_open`, `frame_detached`, `frame_not_found`, `not_iframe`, `shadow_root`, `navigation`, `instance_not_found`, `page_not_found`, `page_closed`, `invalid_argument`, `io`, `daemon`, or `other`.
- `Browser::default_context` exposes the persistent browser context; connect with `BrowserOptions::attach_to_default_context: true` for page events. Its context ID is empty and `BrowserContext::close` only drops the handle; use `Browser::close` to flush storage and close pages. `MainFrame::set_file_input_files_with_timeout` adds an explicit timeout alongside `set_file_input_files`.
- `InstanceManager::{upload, record_start, record_stop, replay_start, replay_stop}`, `Instance::persistent_profile_dir`, `cli::instance::prepare_profile_dir`, and `cli::commands::{RecordAction, ReplayAction, find_external_subcommand}` expose the new features to Rust callers.
- `camoufox::config::default_executable()`, the shared browser lookup.

### Fixed

- The browser is now found where current Camoufox installs it. Without `--executable` or `CAMOUFOX_BIN`, the CLI daemon, integration tests and `web_browse` example now use the install marked active in `~/.cache/camoufox/config.json`, then the newest `~/.cache/camoufox/browsers/<repo>/<version>/camoufox`, before falling back to the legacy `~/.cache/camoufox/camoufox`. `XDG_CACHE_HOME` is honoured. An empty `CAMOUFOX_BIN` is now treated as unset.

After upgrading, restart running daemons: `camoufox shutdown`, then `camoufox serve`.

## [0.2.0] - 2026-11-21

### Breaking changes

This crate is pre-1.0. Breaking changes in this release:

- `ProtocolErrorKind` is now `#[non_exhaustive]`; downstream matches must include a wildcard arm.
- This branch adds `DialogOpened`, `FrameDetached`, `ScriptException`, `NotIframe`, `FrameNotFound`, and `ShadowRoot` error kinds.
- Selector-capable `InstanceManager` methods now take a `frames: &[String]` parameter (use `&[]` for the main frame).
- Public `Instance::insert_text` and `Instance::press` now take both `frames: &[String]` and `timeout: Duration` parameters.
- `From<ProtocolError> for String` is now implemented; it returns the plain error message, without the diagnostic `Kind (Method)` display prefix.

### Behaviour changes

- Every `BrowserContext` installs persistent root handlers; each page installs six session handlers until detach. Root handlers live as long as the context or any of its `MainFrame`s.
- Targets without a `browserContextId` are ignored.
- After a failed `Browser.newPage`, unclaimed no-opener pages attached during that in-flight window are closed.
- A no-opener page attaching after a failed `Browser.newPage` window has fully closed is still adopted as a popup; this is the residual limit of window-based tracking.
- `MainFrame::frame_id()` now returns a live `String`, following main-frame replacement.
- Crashed pages remain listed and commands report "crashed", rather than "was closed".
- Plain evaluate transport errors are now `evaluate failed: <message>`, without the diagnostic `Timeout (Runtime.evaluate):` kind/method prefix.
- Frame focus memory has been removed entirely: no focus listeners, remembered elements, randomized focus-state globals, or blur hooks are installed. Scoped type/press require a currently focused field; after interacting with the top-level page, agents must click or fill inside the frame again. Blurring a field, including a main-world blur followed by outside focus in the same tick, never resurrects it.
- Plain press errors retain their keydown/keyup operation prefixes; dialogs opening mid-wait retain the actionable dialog command hint. Child-frame context acquisition notices connection closure promptly.

### Added

- **Iframe and Shadow-DOM scoping (`--frame` and ` >>> ` combinator)**:
  - `--frame <iframe-selector>` flag (repeatable for nested iframes) added across 11 commands: `text`, `html`, `links`, `click`, `fill`, `type`, `press`, `hover`, `select`, `wait`, and `evaluate`.
  - Frame resolution via `evaluate` in parent context, `Page.describeNode` to obtain `contentFrameId`, and bounded wait for the child frame's execution context.
  - Click/hover scroll ancestors outermost-first and the target before measuring coordinates, including cross-origin and nested frames. Coordinates account for positive axis-aligned CSS scaling, borders, and padding; rotation/skew is unsupported.
  - One timeout budget covers frame hops, describe/dispose, evaluation and input. `type`/`press` now accept `--timeout`; `fill` resolves its frame only once.
  - `wait` retries missing/recreated frames and late-attached shadow roots, while invalid selectors and non-iframe matches fail immediately. Polls use the full remaining budget; deadline errors use one canonical message and retain the last transient frame failure.
  - Main-frame evaluation follows the stable main-context tracker across frame-ID replacement; only explicit child scopes have detached-frame semantics. Detachment errors are typed rather than recognized by message substrings.
  - Scoped type/press focus ancestor iframe elements outermost-first and then the target window. Any focus error aborts. Input is dispatched only to the current active element; null, body, or documentElement produces `--frame <sel>: nothing is focused inside the frame; click or fill an element inside it first`. No remembered element is refocused. Plain type/press still send input to whatever is focused, but now honour `--timeout` (default 30 s, previously the 60 s protocol default) and report errors without the `Kind (Method):` prefix; client socket budgets respect `--timeout`.
  - Wait validates every CSS segment in one isolated main-frame evaluation before resolving any frame, including selectors behind missing frames. Existing dialogs and closed/crashed/unknown pages fail immediately; context acquisition stops promptly when the connection closes. Successful or terminal poll outcomes take precedence over deadline expiry.
  - Shadow-query error markers carry a per-command random nonce; user exceptions containing the old marker text are not rewritten. CLI errors retain plain-command wording and use one selector prefix for scoped failures.
  - CSS selector tokenization preserves comments and Unicode identifier whitespace. Frame resolution no longer measures unused geometry; click/hover reject hidden or zero-sized iframes.
  - Non-Error JavaScript throws retain their values; protocol failures retain their actual method and detail. Restart running daemons after upgrading (`camoufox shutdown`, then `camoufox serve`) so the daemon understands frame scoping.
  - Clear error reporting for missing iframe elements (`"--frame <sel>: no element matches"`), non-iframe targets (`"--frame <sel>: element is not an iframe"`), and execution context timeout (`"--frame <sel>: frame has no JavaScript context yet"`).
  - Shadow-DOM piercing uses a CSS-aware tokenizer and searches every matching host depth-first. Closed roots and absent roots cannot reliably be distinguished in the isolated world; both report `element at segment N has no open shadow root (absent or closed; cannot pierce)` and are retryable in `wait`.
  - IPC protocol compatibility: added `#[serde(default, skip_serializing_if = "Vec::is_empty")] frames: Vec<String>` to all affected `DaemonRequest` variants.

- **Popups and site-opened tabs adoption (`tabs` and `BrowserContext::take_popups`)**:
  - Automatically track pages and popups opened by the site (`<a target="_blank">` or `window.open()`) via `PageRegistry`.
  - Popups are classified immediately when `openerId` is present, or held during in-flight `new_main_frame` calls to avoid races with user-created tabs.
  - The CLI automatically adopts newly opened popups on command entry (`with_instance`), assigning them `p<N>` page IDs and inheriting the instance's dialog policy.
  - `tabs` command output includes `"opener": <page_id or null>` to reflect opener relationships.
  - Closed or self-closing tabs (`window.close()` / `Browser.detachedFromTarget`) are removed from `tabs`, and targeted commands on closed pages return a clear error indicating the page was closed.
  - Per-session event handlers are registered dynamically upon target attachment and torn down cleanly on target detachment, preventing handler leaks.
  - `Session::is_closed()` and `MainFrame::is_closed()` allow callers to inspect whether a page or session is closed or detached.
  - `MainFrame` retains a strong `Arc<PageRegistry>` reference so execution context tracking continues to function if the parent `BrowserContext` is dropped.
  - `MainFrame::frames()` and `MainFrame::has_frame()` allow querying tracked frames.
  - `PageRegistry` isolates detachment tombstones per browser context, re-checks abandoned targets under lock to eliminate attach races, keeps a stable execution context tracker across main frame re-attachments, and suppresses late execution contexts for detached frames.

- **Download log and file saving (`downloads` command and `--downloads-dir`)**:
  - `launch --downloads-dir <path>` configures a validated absolute directory where downloads
    are saved (defaults to `cancel` behavior when omitted, preventing uninspected files on disk).
  - Saved files are written to `<downloads_dir>/<uuid>`, verified on disk against Camoufox 158;
    paths are never derived from untrusted `suggestedFileName`.
  - `downloads <instance_id> [--wait <secs>]` views or waits for download lifecycle events via
    a context-scoped `DownloadLog`. Condvar waiting runs outside the per-instance mutex so it
    never blocks concurrent commands on that instance.
  - `click` and `click_selector` responses include recent download events (`"downloads": [...]`),
    enabling agents to detect downloads immediately. `downloads <inst> --wait <secs>` waits for the
    next sequence advance; callers should poll until state reaches `completed`, `failed`, or `canceled`.

- **`launch --bypass-csp`**: Disables Content-Security-Policy for the browser context via
  `Browser.setBypassCSP`. Used when `--main-world` evaluation is needed on strict-CSP sites
  that prohibit inline scripts.
- JavaScript dialog tracking, manual `dialog` handling, and the launch
  `--dialogs manual|accept|dismiss` policy.

- **Browsing command surface (20 new CLI subcommands)**: the CLI grew from 12 primitives to a
  full browsing/scraping surface. Every new command is a thin CLI/IPC wrapper over the existing
  `api` layer — no new protocol plumbing.

  - *Reading*: `text` (page `innerText`, `--selector` to scope), `html` (`outerHTML` of a
    selector, or the whole document), `links` (every `<a href>` as `text → href`, hrefs
    resolved to absolute URLs), `data` (structured metadata split into `--og` /`--jsonld` /
    `--meta` groups; no flag returns all three), `url` (current URL + title).
  - *Navigation / waiting*: `wait --selector <css> [--timeout N]` (polls until the element
    exists, reports the elapsed time), `reload`, `back`, `forward`.
  - *Cookies / headers*: `cookie <name>=<value>` (sets one cookie via `Browser.setCookies`;
    binds to the page's current URL unless `--url` / `--domain` is given), `header
    'Name: value'` (adds an extra request header via `Network.setExtraHTTPHeaders`; headers
    accumulate per page across calls).
  - *Interaction*: `click <css>` (resolve → scroll into view → trusted click at the centre),
    `fill <css> <value>`, `type <text>`, `press <key>`, `hover <css>`, `select <css> <value>`
    (matches by option value, label, or visible text), `scroll [css]`.
  - *Tabs*: `tabs` (page id + URL + title per open page), `close-tab`.

  Selectors and values are passed to the page as JSON-encoded string literals, so quotes and
  backslashes cannot break out of the generated expression. Covered by the
  `reading_commands_extract_text_html_links_and_metadata` and
  `interaction_commands_fill_press_and_click_by_selector` integration tests.

- **`click` accepts a CSS selector**: `click <instance_id> <page_id> <selector>` is the new
  selector form. The original `click <instance_id> <page_id> <x> <y>` coordinate form is
  unchanged — two trailing numeric arguments still mean coordinates.

- **`screenshot --selector <css>` and `--clip x,y,width,height`**: crop a screenshot to one
  element (scrolled into view first) or to an explicit region. `--json` echoes the resolved
  `clip` rectangle.

- **`click <instance_id> <page_id> <x> <y>` command**: dispatches a trusted left-click
  (`mousemove` → `mousedown` → `mouseup`) at viewport coordinates via the Juggler
  `Page.dispatchMouseEvent` call. Because the events originate from the browser rather than
  from JavaScript, the page sees `event.isTrusted === true`, so the click drives cross-origin
  and closed-shadow widgets (e.g. Cloudflare Turnstile) that synthetic JS
  `click()` / `dispatchEvent` cannot reach. `--json` returns
  `{ "ok": true, "data": { "clicked": true, "x": <x>, "y": <y> } }`. Covered by the
  `click_command_dispatches_trusted_event_at_coordinates` integration test, which asserts the
  dispatched event arrives with `isTrusted === true` at the requested coordinates.

- **G1 — `cookies <instance_id>` command**: exports the full in-session cookie jar via the
  Juggler `Browser.getCookies` call. Includes `HttpOnly` cookies (which are inaccessible from
  JavaScript). `--json` returns full cookie objects (name, value, domain, path, httpOnly,
  secure, sameSite, expires, session, size). The exported jar can be passed directly to
  host-side HTTP clients (e.g. `curl --cookie`) to fetch session-gated content without
  requiring in-session XHR round-trips.

- **G3 — `navigate --wait-until load|domcontentloaded`**: the `navigate` command now accepts
  a `--wait-until` flag that blocks until the specified browser lifecycle event fires, bounded
  by `--timeout` seconds. Accepted values: `load` (fires after all resources on the page have
  loaded) and `domcontentloaded` (fires once the HTML is parsed, before sub-resources). Any
  other value is rejected with an error at dispatch time.

- **G4 — `navigate` reports `status_code`**: `--json` output now includes `status_code`, the
  final main-document HTTP status code after following all redirects. `status_code` is `null`
  when the status is uncapturable (e.g. `about:` pages, navigation that errors before a
  network response is received). Navigate never fails on 4xx/5xx responses — the result is
  always `"ok": true` and the caller inspects `status_code` to decide how to proceed.

- **`evaluate --main-world` / `MainFrame::evaluate_main_world`.** On Camoufox 158, `evaluate`
  runs in an isolated world: the DOM is shared, but globals set by page scripts are invisible.
  The new API runs a synchronous expression in the page's main world through an injected
  `<script>` bridge (expression passed only as a JSON string literal) and returns the plain
  value. The page can observe it, and a strict CSP blocks it.
- Protocol tracing: `RUST_LOG=camoufox::protocol=trace` logs every SEND/RECV message with
  bounded previews (no cost when disabled).
- `ProtocolError::{new, closed_with, response_msg, timeout_msg}` constructors;
  `Connection::off_event_global`; `NulJsonCodec::with_max_frame`; `process::ChildGuard`.

### Fixed

- `stop` typically takes about 1 s instead of 10 s; `shutdown` waits for cleanup.

- **Page survives downloads without losing execution context (#5)**: Navigating to a URL that
  produces a download (e.g. `Content-Disposition: attachment` returning `NavigationBecameDownload`)
  or a same-document navigation no longer clears the page's execution context.
  `ExecContextTracker` restores the pre-navigation context when navigation aborts or produces no new document.
- **Main-world evaluation bridge v2 and CSP handling (#6)**: The bridge snippet no longer declares
  lexical bindings in the page scope, preventing shadowing of page globals like `window.val`.
  For nonce-protected pages, the bridge automatically borrows an in-DOM script's `nonce` attribute
  (verified feasible on Camoufox 158). When blocked by strict CSP, evaluation returns a clear error
  recommending `camoufox launch --bypass-csp`.
- **Undefined behaviour in the connection.** `SplitTransport` handed `&mut PipeTransport`
  to the reader and writer threads at the same time (both wrote `closed`, and `close()` could
  free the writer mid-send). Replaced with an owned reader/writer split.
- **One bad handler or frame could kill the connection.** Event handlers ran under the
  connection mutex, so a panic poisoned it and a re-entrant handler deadlocked the reader.
  Handlers now run outside the lock inside `catch_unwind`. A single undecodable frame (e.g. a
  lone UTF-16 surrogate from `console.log`) used to close the whole connection; it is now
  skipped.
- **Handler leaks.** Each `new_main_frame` permanently registered four event handlers that
  ran on every later event, and one buffered without bound after an attach timeout. All are
  now RAII-scoped; `MainFrame` removes its listeners on drop.
- **60s hangs on closed or crashed tabs.** `Browser.detachedFromTarget` and `Page.crashed`
  now fail in-flight calls immediately. When the browser exits, event waiters are released.
- **Downloads landed in `~/Downloads`.** Download cancellation was only applied to the
  default context. Every new context now cancels downloads unless configured otherwise.
- **`evaluate` ignored its timeout** for the RPC itself (it used the 60s default) and reported
  timeouts as `Closed`. The CLI `evaluate` reported page exceptions as success and printed a
  raw `{"result":{}}` for `undefined`.
- **Orphaned browsers and leaked fds.** A failed launch left the browser running with its
  profile deleted underneath it. Failed spawns leaked two fds each. Killing the daemon left
  browsers behind. Now: kill-on-drop guard, `OwnedFd` pipes, `PR_SET_PDEATHSIG` (Linux), and
  SIGTERM/SIGINT run a clean shutdown. `stop` honours `close_timeout` and never reports
  success without reaping.
- **Launch stalled for the full timeout** if the browser printed a non-UTF-8 byte before its
  readiness banner. Output is now decoded lossily and drained for the browser's lifetime.
- **macOS build.** `pipe2` does not exist on Apple targets; the crate failed to compile there.
- **Daemon serialized everything.** One `launch` blocked every other client for up to 180s.
  The daemon now uses per-instance locks and starts browsers without holding any lock. The
  client's read timeout follows the request's own timeout (it was a fixed 120s).
- **`cargo test` did not compile without `--features cli`.**
- `cookies` printed its count on stdout (now stderr). `screenshot -o <relative>` wrote
  relative to the daemon's cwd. `LaunchConfig::validate` was never called, so a missing
  profile panicked. `--juggler-*` args with `--` prefixes slipped past validation.
  `obs::protocol_log` panicked on multi-byte UTF-8 at the truncation point.
- **Downloads were reported as successful navigations on Camoufox 158.** The browser acks
  `Page.navigate` before `Browser.downloadCreated` arrives, so `navigate` returned `Ok(200)`.
  It now watches for the download event itself, including during `--wait-until`, and returns
  `NavigationBecameDownload`.
- **`navigate` intermittently reported a redirect's 3xx instead of the final status.** A local
  302 -> 200 chain takes ~500ms on Camoufox 158, which straddled the fixed 500ms status cap
  (the redirect integration test failed ~50% of runs). `navigate` now waits up to 2s while a
  redirect hop is in flight, tolerates out-of-order events, and reports `None` rather than a
  stale 3xx if the chain never completes.
- `Browser::new_context` silently used the default context if the browser returned no
  `browserContextId`. The codec buffered without limit; frames are now capped at 256 MiB.

- **`press Enter` never submitted forms.** Juggler's `Page.dispatchKeyEvent` routes a keydown
  through `commitCompositionWith(text, …)` whenever `text` is present *and differs from*
  `key` — an IME composition commit, which the page observes as `event.key === "Process"`.
  Sending `Enter` with `text: "\r"` therefore delivered a composition, not a keypress. The CLI
  now omits `text` entirely and lets Gecko derive the character, which is correct for both
  named keys and printable characters.
- **`launch` advertised `Camoufox/<version>` in the User-Agent on Camoufox 150+.** Launched
  without a fingerprint config, 152.0.4-beta.30 sends `Camoufox/152.0.4-beta.30` as the
  product token both in the HTTP `User-Agent` header and in `navigator.userAgent`, where
  135.0.1-beta.24 sent `Firefox/135.0`. On Linux, `launch` now reads the major version from the
  `application.ini` next to the browser executable and pins `navigator.userAgent` to
  `Mozilla/5.0 (X11; Linux x86_64; rv:<major>.0) Gecko/20100101 Firefox/<major>.0` via
  `CAMOU_CONFIG`, which also fixes the header. Nothing is set when a `CAMOU_CONFIG*` variable is
  already exported or the version can't be read.

### Security

- **Any request containing the text `Shutdown` stopped the daemon.** Shutdown was detected
  with a substring match on the raw request, so `type I P Shutdown` killed every browser.
  It is now matched on the parsed request.
- **Socket directory hijack.** When `XDG_RUNTIME_DIR` is unset, another local user could
  pre-create `/tmp/camoufox-<uid>`, swap in their own socket, and read `fill` values, cookies,
  and headers. The runtime directory must now be a real, owner-only directory owned by the
  current user. Linux also checks the peer uid on every connection.
- **The stale-socket cleanup deleted any file** at `--socket` and chmodded its parent. It now
  only replaces sockets. A `<socket>.lock` flock prevents two daemons racing for one path.
- **Screenshots were world-readable** at a shared `/tmp/screenshot-p1.png`. They now default
  to the private runtime directory, are named per instance and page, and use mode `0600`.
- IPC requests are capped at 16 MiB with a 30s read timeout.

### Changed

- **BREAKING:** `protocol::events::EventHandler` is `Arc<dyn Fn(&EventMessage) + Send + Sync>`
  (was `Box<dyn Fn + Send>`), and `Connection::on_event_global` returns a `HandlerId`.
- **BREAKING:** removed the unused `compat` module, `CodecError::Incomplete`, and
  `TransportError::ProcessExited`.
- **BREAKING (CLI):** removed the no-op `serve --foreground` flag. The plugin skill reads the
  CLI path from `CAMOUFOX_CLI`; `CAMOUFOX_BIN` still means the browser executable.
- `rust-version` is now 1.85. The previous 1.70 was not buildable: clap 4.5 needs 1.74 and
  tempfile's getrandom needs 1.85.
- **`screenshot` with no crop options now captures the current viewport.** It previously
  always clipped to `(0, 0, innerWidth, innerHeight)`; because Juggler's clip is in *document*
  coordinates, a scrolled page was captured from the top of the document rather than from
  what was on screen. The default clip origin is now `(window.scrollX, window.scrollY)`.

### Motivation

These three gaps (G1, G3, G4) were identified while driving a session-gated portal that
serves documents only behind cookies set by authenticated page navigations. Extracting those
cookies and replaying them host-side (G1) eliminates the need for in-browser XHR workarounds
and unblocks robust, resumable fetching. Deterministic load-event waiting (G3) and
redirect-aware status inspection (G4) provide the scaffolding needed to drive a multi-step
login → search → download flow reliably.
