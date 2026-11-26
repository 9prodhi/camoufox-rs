# Humanized Input (Phase 1 + gated Phase 2) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Parallel lanes are dispatched with superpowers:dispatching-parallel-agents; see "Execution Model".

**Goal:** Make camoufox-rs drive click, hover, type, fill, press and scroll the way a real 500 Hz mouse and a human typist would, on by default in builds with the `humanize` feature, without changing what any command achieves.

**Architecture:** A new library module `camoufox::api::input` owns everything human: a vendored SigmaDrift generator (C++ via `cc`, feature `humanize`), a validated `HumanProfile`, a resampler + deadline scheduler on the browser's move interval, and one planner per concern (mouse, keyboard, wheel, interval). One `Humanizer` per page owns the pointer position. The CLI layer only chooses humanized vs. raw at launch and forwards to the library. Phase 1 targets official Camoufox v159.0-beta.43 (8 ms interval). Phase 2 is gated on a pinned patched build that has a 2 ms interval.

**Tech Stack:** Rust 2021 (core MSRV 1.85, pbt 1.88), `cc` 1 (optional build-dep), C++20 (vendored SigmaDrift `motor_synergy.h`, MIT, commit cfb2bc3), serde/serde_json, clap 4, ephyra (git dep), tiny_http (tests), bash + GitHub Actions.

**Spec:** `/home/om/.gstack/projects/9prodhi-camoufox-rs/feat-pbt-sigmadrift-eng-review-20261126-130632.md`. This is the approved eng review, decisions D2–D20. Its test plan is `/home/om/.gstack/projects/9prodhi-camoufox-rs/om-feat-pbt-sigmadrift-eng-review-test-plan-20261126-132428.md`. The spec wins when it and this plan disagree.

## Global Constraints

- Feature gate: cargo feature `humanize` on crate `camoufox`. A build without it stays pure Rust: no `cc`, no C++ compile, and no behaviour change (D8 = B, Tier 1 of D12).
- Default: in a build with `humanize`, every launched instance is humanized unless `launch --no-humanize` is passed or env `CAMOUFOX_HUMANIZE=0` is set. Precedence: flag > env > default (D9 = B).
- `launch --humanize-profile <path.json>` loads calibrated parameters. Without it, `HumanProfile::default()` applies. On a binary without the feature, `--humanize-profile` fails with kind `invalid_argument` and the message `this camoufox binary was built without the humanize feature`. `--no-humanize` is accepted there as a no-op.
- One copy of SigmaDrift: the vendored header, LICENSE, VENDORED.md, shim and validated wrapper live in core only. pbt depends on `camoufox` with `features = ["humanize"]` (D11 = A).
- One key table: `camoufox::api::input::keys::key_descriptor` serves both `press` and typing (D10 = A). It is always compiled, with or without `humanize`.
- Move interval: official v159 = 8 ms (`kMoveIntervalMs = 8`). The browser reports its interval as `Browser.getInfo` → field `moveIntervalMs` (number, ms); a missing field means 8 ms. The first humanized move on each loaded page checks the interval against coalesced-event timestamps. If they differ by more than 1 ms, the result gets a warning and the measured value is used (D16 = A).
- Wheel: one `Page.dispatchWheelEvent` = one wheel event. 100 px of `deltaY` = 1 notch (v159 `PageHandler.js:1057-1094`). The driver sends `delta_y = 100.0 * notches_sign` per notch.
- Scroll fallback (D17 = A): fall back to programmatic scroll after 3 consecutive notches that each move the target less than 1 px closer, or once the wheel phase has used half the remaining budget. Selectorless `scroll` wheels until `scrollY` stays the same for 3 notches or reaches the bottom, then falls back to `scrollTo` bottom. Every fallback is reported in the result as `"scroll_fallback": true`.
- Typing (D5 = A, OV8): a character is mappable iff `key_descriptor` returns a non-empty `code`. Mappable characters are sent as keydown/keyup, wrapped in Shift keydown/keyup when `shift` is true. Runs of unmappable characters go through `insert_text` and are listed in the result as `"pasted": ["<run>", …]`. `\n` maps to Enter and `\t` to Tab.
- Click (OV4, F-3): just before the press, re-resolve the element rect and hit-test the press point with `document.elementFromPoint`. If it misses the target and every descendant, re-aim once. If it still misses, fail with kind `selector_not_found` and the message `target moved or is covered: <selector>`. Coordinate clicks press the exact requested pixel.
- Interruption (Q4, OV7): a dialog, navigation or protocol error during a multi-step action stops it. Every reply already in flight is awaited, then the result reports progress: `"typed": <n>` or `"path_completed": <fraction>`, plus the last acknowledged pointer position.
- Budget: the deadline starts when the daemon receives the request (D18 = A). If the planned humanized timeline is longer than 0.8 × the remaining budget, it is time-compressed uniformly to fit and the result gets `"humanize_compressed": true`.
- Timing assertions (OV3): event gaps are whole multiples of the interval, ±1 ms. Per-frame batch count ≤ ceil(16.7 / interval) + 1. The first and last frame of a move are exempt.
- Calibration (OV10): planned `mt = observed_duration / 1.15`. A fitted profile is validated by generating samples with it, not by `reference_metrics`.
- Drag: held-button moves are measured and documented only (one move per refresh frame on v159). There is no batching assertion (D15 = A).
- Captured X/Gmail detection scripts under `~/.cache/ephyra-x-capture/` are never read by any task. They are never copied into fixtures, manifests, CI or commits, and never run.
- Implementers never commit. The lane orchestrator commits after review. Implementers never dispatch subagents.
- Gates every task must leave green, run from the lane worktree root:
  `cargo test` · `cargo test --features cli` · `cargo test --features cli,humanize` · `cargo clippy --all-targets --features cli,humanize -- -D warnings` · `cd pbt && cargo test`.
  Browser tiers run through `scripts/gate` from Task 6 on.

## Review Focus

- A page that navigates or reloads during a humanized click/type: the action stops, no event reaches the new document, and the error reports progress. Owned by Task 7 and Task 8 (`stops_on_navigation_*` tests).
- A pointer already over the target (zero distance): no path is generated, there is no NaN, and the press is direct. Owned by Task 7 (`zero_distance_presses_in_place`).
- A zero-size or fully covered element: one re-aim, then `selector_not_found`, never an endless loop. Owned by Task 11 (`covered_target_fails_after_one_reaim`).
- `\n` and `\t` inside `fill` on a textarea: Enter and Tab keys, never a paste. Owned by Task 8 (`newline_and_tab_are_keys`).
- `--timeout 1` with humanized default: the timeline is compressed and the command finishes inside the budget, or fails with kind `timeout`. It never overruns. Owned by Task 3 (`compress_fits_budget`) and Task 11 (`short_timeout_click_completes_or_times_out`).

---

## Execution Model (parallel lanes + SDD)

subagent-driven-development forbids parallel implementers in one worktree. Parallelism therefore comes from **lanes**: one git worktree and branch per lane, each run as its own sequential SDD loop (implementer → task review → fix loop). **Waves** are dispatched with dispatching-parallel-agents: all lanes of a wave go out in one response. A wave ends with a merge into the integration branch, and the next wave starts from the merged head.

- Integration branch: `feat/humanize`, created from `feat/pbt-sigmadrift` (HEAD `5f2f2ec`) in worktree `/home/om/Karma/rust/camoufox-rs-humanize`.
- Lane worktrees: `/home/om/Karma/rust/camoufox-rs-lane-<L>` on branch `humanize/<wave>-<L>`, created from the integration head at wave start.
- Implementers:
  - **Codex** via `codex-delegate` relay, model gpt-6.1-sol, `--sandbox danger-full-access`. The local AppArmor setting blocks bwrap, and full access was authorized for this session.
  - **Pi** via `pi-delegate` relay, model gpt-6.1-sol, default write-capable run.
  - Each lane names its implementer below. Rework goes to the same session (`--session <threadId>` for Codex, `--resume-last` for Pi).
- Task reviewer: a fresh read-only Codex run (`--read-only`) on the SDD review package, or a Claude subagent when Codex is unavailable. The reviewer is never the lane's implementer session.
- Ledger: the SDD workspace from `scripts/sdd-workspace PLAN_FILE`, run in the integration worktree. There is one ledger for the plan, and each line is prefixed `[W<n>/<L>]`. Lanes write their task briefs and reports under `<workspace>/lane-<L>/`.
- Merge protocol at the end of each wave, in the order listed:
  - `git merge --no-ff humanize/<wave>-<L>` into `feat/humanize`.
  - After each merge, run the gates.
  - A conflict is resolved by the orchestrator and recorded as a ruling. If the fix is not mechanical, it goes back to the lane's implementer.
- Never merge into `main` and never push without the user's explicit go-ahead.

| Wave | Lane | Implementer | Tasks | Modules touched |
|---|---|---|---|---|
| 0 | orchestrator | Claude | Task 0 scaffold | Cargo.toml, src/api/mod.rs, src/api/input/ (stubs) |
| 1 | A | Codex | 1 → 2 → 3 | build.rs, vendor/, csrc/, src/api/input/{sigmadrift,profile,pacing}.rs, src/api/main_frame.rs (wheel timeout), pbt/ |
| 1 | B | Pi | 4 | src/api/input/keys.rs, src/cli/instance.rs (key table, press) |
| 1 | C | Codex | 5 | src/cli/deadline.rs, src/cli/daemon.rs, src/cli/ipc.rs, src/cli/instance.rs (with_instance), src/bin/camoufox.rs |
| 1 | D | Pi | 6 | scripts/, browsers.toml, .github/workflows/ |
| 2 | A | Codex | 7 | src/api/input/mouse.rs |
| 2 | B | Pi | 8 | src/api/input/keyboard.rs |
| 2 | C | Codex | 9 | src/api/input/wheel.rs |
| 2 | D | Pi | 10 → 12 | src/api/input/interval.rs, pbt/tests/drag_shape.rs |
| 2 | E | Pi | 13 | pbt/src/calibrate.rs, pbt/src/bin/calibrate.rs |
| 3 | A | Codex | 11 | src/api/input/mod.rs (Humanizer), src/cli/{commands,ipc,instance,daemon}.rs, src/bin/camoufox.rs |
| 4 | A | Codex | 14 | tests/integration.rs, tests/fixtures/ |
| 4 | B | Pi | 15 | pbt/tests/browser_*.rs, pbt/fixtures/ |
| 4 | C | Pi | 16 | README.md, docs/, TODOS.md, .github/workflows/ |
| 5 | — | Codex read-only + Claude | final whole-branch review | — |
| P2 | — | Codex | 17 → 18 → (18b) | Camoufox source tree; src/api/input/pacing.rs; src/protocol/ |

Merge order within waves:
- Wave 1: B, C, A, D. B and C both touch `src/cli/instance.rs`, in disjoint regions: lines 263-351 + 1595-1631 for B, and 2448-2470 for C.
- Wave 2: any order. The files are disjoint.

---

## File Structure

```
Cargo.toml                         + feature humanize, optional build-dep cc
build.rs                           NEW  compiles csrc/sigmadrift_shim.cpp only with feature humanize
vendor/sigmadrift/                 MOVED from pbt/vendor/sigmadrift (header, LICENSE, VENDORED.md)
csrc/sigmadrift_shim.cpp           MOVED from pbt/csrc
src/api/mod.rs                     + pub mod input
src/api/input/mod.rs               NEW  module root; Humanizer (Task 11)
src/api/input/keys.rs              NEW  shared key table (always compiled)
src/api/input/sigmadrift.rs        MOVED from pbt/src/sigmadrift.rs (humanize)
src/api/input/profile.rs           NEW  HumanProfile, LogNormalMs, load/validate (humanize)
src/api/input/pacing.rs            NEW  InputSink, Clock, resample, run_paced, compress (humanize)
src/api/input/mouse.rs             NEW  approach path, click correction, hover/click execution (humanize)
src/api/input/keyboard.rs          NEW  typing plan + execution (humanize)
src/api/input/wheel.rs             NEW  wheel scroll loop + fallback (humanize)
src/api/input/interval.rs          NEW  declared interval + in-page verification (humanize)
src/api/main_frame.rs              + dispatch_wheel_event_with_timeout
src/cli/deadline.rs                NEW  request deadline (thread-local)
src/cli/{daemon,ipc,commands,instance}.rs, src/bin/camoufox.rs   wiring
pbt/Cargo.toml                     camoufox features=["humanize"], ephyra git rev
pbt/src/sigmadrift.rs              becomes `pub use camoufox::api::input::sigmadrift::*;`
pbt/src/calibrate.rs, pbt/src/bin/calibrate.rs   NEW calibration
pbt/fixtures/recorder.html         NEW event recorder page
pbt/tests/browser_*.rs, pbt/tests/drag_shape.rs  NEW browser tier
scripts/gate, browsers.toml, .github/workflows/gate.yml   NEW
```

---

## Wave 0 — Orchestrator

### Task 0: Integration worktree, scaffold, ledger

**Files:**
- Create: `src/api/input/mod.rs`, plus empty stubs `keys.rs`, `sigmadrift.rs`, `profile.rs`, `pacing.rs`, `mouse.rs`, `keyboard.rs`, `wheel.rs`, `interval.rs`
- Modify: `Cargo.toml`, `src/api/mod.rs`

**Interfaces:**
- Produces: `camoufox::api::input` with `pub mod keys;`, and under `#[cfg(feature = "humanize")]`: `pub mod sigmadrift; pub mod profile; pub mod pacing; pub mod mouse; pub mod keyboard; pub mod wheel; pub mod interval;`. Cargo feature `humanize = ["dep:cc"]`, with `[build-dependencies] cc = { version = "1", optional = true }`.

- [ ] **Step 1:** `git worktree add -b feat/humanize /home/om/Karma/rust/camoufox-rs-humanize feat/pbt-sigmadrift`
- [ ] **Step 2:** Write the scaffold above. Each stub file holds only a `//!` doc line naming its owning task.
- [ ] **Step 3:** Run `cargo test` and `cargo test --features cli,humanize`. Expected: PASS. The build has no build.rs yet, and `cc` is unused but compiles.
- [ ] **Step 4:** Run `bash <sdd>/scripts/sdd-workspace <abs plan path>`. Create the ledger `# SDD ledger — plan: docs/superpowers/plans/2026-11-26-humanized-input.md` and run the pre-flight conflict scan.
- [ ] **Step 5:** Commit `chore(input): scaffold camoufox::api::input and humanize feature`.

---

## Wave 1 (parallel: lanes A, B, C, D)

### Task 1 (Lane A, Codex): SigmaDrift into core behind `humanize`; pbt re-pointed

**Files:**
- Move (`git mv`): `pbt/vendor/sigmadrift/` → `vendor/sigmadrift/`; `pbt/csrc/sigmadrift_shim.cpp` → `csrc/sigmadrift_shim.cpp`; the body of `pbt/src/sigmadrift.rs` → `src/api/input/sigmadrift.rs`
- Create: `build.rs`
- Delete: `pbt/build.rs`
- Modify: `pbt/Cargo.toml`, `pbt/src/sigmadrift.rs`
- Test: `tests/sigmadrift_core.rs` (`#![cfg(feature = "humanize")]`), plus all existing `pbt/tests/*`

**Interfaces:**
- Produces: `camoufox::api::input::sigmadrift::{Point, SdConfig, SdError, RefMetrics, generate, windmouse, reference_metrics, COORD_LIMIT, SAMPLE_LIMIT, MIN_TARGET_WIDTH}`. Signatures are exactly as in today's `pbt/src/sigmadrift.rs`, including `SdConfig::validate(&self) -> Result<(), SdError>` and `reference_metrics(..) -> Result<RefMetrics, SdError>`.
- pbt: `camoufox = { path = "..", features = ["humanize"] }` and `ephyra = { git = "https://github.com/datadog-labs/ephyra", rev = "3983b2e339ac5f6b843bef62c7fa6a88eba75370" }`.

- [ ] **Step 1: Write the failing test** `tests/sigmadrift_core.rs`:
```rust
#[test] fn core_generate_matches_endpoints() {
    let cfg = camoufox::api::input::sigmadrift::SdConfig::default();
    let p = camoufox::api::input::sigmadrift::generate(0.0, 0.0, 630.0, 0.0, &cfg, 7).unwrap();
    assert!(p.len() > 2);
    let last = p.last().unwrap(); assert!((last.x - 630.0).abs() < 25.0);
}
#[test] fn vendored_header_sha256_pinned() { /* sha256 of vendor/sigmadrift/motor_synergy.h equals the value in vendor/sigmadrift/VENDORED.md */ }
```
(Use `generate`'s real argument order from the moved file. The seed argument stays as it is today.)
- [ ] **Step 2:** Run `cargo test --features humanize --test sigmadrift_core`. Expected: FAIL (module empty).
- [ ] **Step 3:** Do the moves. Write `build.rs`: `#[cfg(feature = "humanize")]` builds `csrc/sigmadrift_shim.cpp` with `cc::Build::new().cpp(true).std("c++20").include("vendor/sigmadrift")`, and emits `rerun-if-changed` for both files. Without the feature, `main` returns immediately. `pbt/src/sigmadrift.rs` becomes `pub use camoufox::api::input::sigmadrift::*;`. Delete `pbt/build.rs` and the `cc` build-dep from pbt. Move `sha2` to `[dev-dependencies]` of core for the pin test.
- [ ] **Step 4:** Run `cargo test` (no feature: no C++ compiler invoked; check with `cargo build -vv 2>&1 | grep -c sigmadrift_shim` = 0), then `cargo test --features humanize --test sigmadrift_core`, then `cd pbt && cargo test`. Expected: all PASS. The pbt ignored tests and their reproducers are unchanged.
- [ ] **Step 5:** Commit `feat(input): vendored SigmaDrift in core behind humanize; pbt uses core copy`.

### Task 2 (Lane A, Codex): `HumanProfile`

**Files:**
- Modify: `src/api/input/profile.rs`
- Test: in-file `#[cfg(test)] mod tests`

**Interfaces:**
- Consumes: `SdConfig` (Task 1).
- Produces:
```rust
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LogNormalMs { pub median: f64, pub sigma: f64 }          // sample = median * exp(sigma * N(0,1))
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HumanProfile {
    pub fitts_a_ms: f64, pub fitts_b_ms: f64, pub target_width_px: f64,
    pub click_hold: LogNormalMs, pub key_hold: LogNormalMs, pub key_gap: LogNormalMs,
    pub shift_lead: LogNormalMs, pub wheel_gap: LogNormalMs, pub settle_before_press: LogNormalMs,
}
pub enum ProfileError { Io(String), Parse(String), Invalid(String) }   // Display: "humanize profile <kind>: <detail>"
impl HumanProfile {
    pub fn load(path: &std::path::Path) -> Result<Self, ProfileError>;
    pub fn validate(&self) -> Result<(), ProfileError>;
    pub fn sd_config(&self, target_width_px: f64) -> SdConfig;          // SdConfig::default() with fitts_a/b + target_width set
}
impl LogNormalMs { pub fn sample(&self, rng: &mut impl FnMut() -> f64 /* N(0,1) */) -> f64; }
```
- Defaults (pinned; ISO 9241-9 TP ≈ 4.2 bits/s → ~1.2 s observed at 630 px / 20 px, so planned mt = observed / 1.15):
  - `fitts_a_ms = 100.0`, `fitts_b_ms = 187.0`, `target_width_px = 20.0`
  - `click_hold = {95, 0.30}`, `key_hold = {90, 0.25}`, `key_gap = {170, 0.45}`, `shift_lead = {40, 0.30}`, `wheel_gap = {45, 0.35}`, `settle_before_press = {60, 0.40}`

- [ ] **Step 1: Write the failing tests:**
  - `default_profile_is_valid`
  - `default_mt_at_630_20_is_about_1_2s`: `(a + b*log2(630/20+1)) * 1.15` is in `[1100, 1300]`
  - `rejects_nan_and_negative`: `fitts_b_ms = -1.0` → `Invalid`; `key_gap.median = f64::NAN` → `Invalid`; `sigma > 2.0` → `Invalid`
  - `unknown_field_is_parse_error`
  - `missing_file_is_io_error`
  - `partial_json_uses_defaults`: `{"fitts_a_ms": 50}` keeps every other default
- [ ] **Step 2:** Run `cargo test --features humanize input::profile`. Expected: FAIL.
- [ ] **Step 3:** Implement. Validation bounds:
  - `fitts_a_ms` and `fitts_b_ms` in `[0, 10000]`
  - `target_width_px` in `[MIN_TARGET_WIDTH, 10000]`
  - every `LogNormalMs` has median in `(0, 5000]` and sigma in `[0, 2]`
  - all values finite
  - `sd_config` also calls `SdConfig::validate`
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): HumanProfile with ISO-calibrated defaults`.

### Task 3 (Lane A, Codex): Pacing: sink, clock, resampler, scheduler, compression

**Files:**
- Modify: `src/api/input/pacing.rs`
- Modify: `src/api/main_frame.rs` (add `dispatch_wheel_event_with_timeout`, next to `:1547`)
- Test: in-file tests

**Interfaces:**
- Produces (module is `pub` so `InputSink` can appear in `Humanizer`'s public signatures; every other item is `pub(crate)`):
```rust
pub trait InputSink {                                   // pub: Humanizer is generic over it
    fn mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn wheel(&self, p: WheelEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn insert_text(&self, text: &str, budget: Duration) -> Result<(), ProtocolError>;
    fn evaluate(&self, expr: &str, budget: Duration) -> Result<serde_json::Value, ProtocolError>;
}
impl InputSink for MainFrame { /* forwards to *_with_timeout / evaluate */ }
pub(crate) trait Clock { fn now(&self) -> Instant; fn sleep_until(&self, t: Instant); }
pub(crate) struct SystemClock;
pub(crate) enum Timed { Mouse(MouseEventParams), Key(KeyEventParams), Wheel(WheelEventParams), Text(String) }
pub(crate) struct TimedEvent { pub at_ms: f64, pub ev: Timed }
pub(crate) fn resample(path: &[Point], interval_ms: f64) -> Vec<Point>;
pub(crate) fn to_moves(points: &[Point], buttons: u32) -> Vec<TimedEvent>;   // drops consecutive same-pixel points, keeps their slots
pub(crate) fn compress(events: &mut [TimedEvent], budget_ms: f64) -> bool;   // true if scaled
pub(crate) struct Progress { pub sent: usize, pub last_point: Option<(i32, i32)> }
pub(crate) enum Stop { Dialog(ProtocolError, Progress), Error(ProtocolError, Progress), Deadline(Progress) }
pub(crate) fn run_paced<S: InputSink, C: Clock>(sink: &S, clock: &C, events: &[TimedEvent], deadline: Instant) -> Result<Progress, Stop>;
```
- Resample rule: sample at `t = k * interval_ms` for `k = 0..=ceil(T/interval)` with linear interpolation. The final sample equals the path's last point exactly.
- `run_paced` sleeps until `start + at_ms` (absolute, no cumulative drift). A `ProtocolErrorKind::DialogOpened` returns `Stop::Dialog`. Before each send it checks that `now + interval < deadline`.
- `compress` scales every `at_ms` by `0.8 * budget_ms / last_at_ms` when `last_at_ms > 0.8 * budget_ms`.

- [ ] **Step 1: Write the failing tests:**
  - `resample_gaps_are_exact_interval`: a SigmaDrift path resampled at 8.0 → every consecutive `t` diff equals 8.0 within 1e-9, first and last points equal the path endpoints
  - `same_pixel_points_dropped_slots_kept`: `[(0.2,0.0,0),(0.4,0.0,8),(1.6,0.0,16)]` → two moves at 0 and 16
  - `run_paced_no_cumulative_drift`: with a `FakeClock` that adds 0.4 ms of jitter per sleep, over 60 events at 8 ms the last send happens at 472 ± 1 ms
  - `dialog_stops_with_progress`: a fake sink fails at event 5 with DialogOpened → `Stop::Dialog` with `sent == 5`
  - `compress_fits_budget`: a 1200 ms timeline in a 1000 ms budget → last `at_ms` ≤ 800, returns true
  - `deadline_never_overrun`: deadline 50 ms with events to 200 ms → `Stop::Deadline` and no send after 50 ms on the fake clock
- [ ] **Step 2:** Run `cargo test --features humanize input::pacing`. Expected: FAIL.
- [ ] **Step 3:** Implement as specified. `dispatch_wheel_event_with_timeout(&self, params: WheelEventParams, timeout: Duration) -> Result<(), ProtocolError>` uses `send_with_timeout`, and `dispatch_wheel_event` delegates to it with 60 s.
- [ ] **Step 4:** Run the same command and `cargo test --features cli`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): resampler and deadline scheduler on the move interval`.

### Task 4 (Lane B, Pi): Shared key table with Shift row

**Files:**
- Modify: `src/api/input/keys.rs`
- Modify: `src/cli/instance.rs` (delete `key_descriptor` and `punctuation_descriptor` at `:263-351`; `press` at `:1595-1631` calls the library; move the tests at `:3436-3500`)
- Test: `src/api/input/keys.rs` in-file tests

**Interfaces:**
- Produces:
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyDescriptor { pub code: String, pub key: String, pub key_code: u32, pub shift: bool }
impl KeyDescriptor { pub fn is_mappable(&self) -> bool /* !code.is_empty() */ }
pub fn key_descriptor(name: &str) -> Result<KeyDescriptor, String>;   // same error text as today
pub fn char_descriptor(c: char) -> KeyDescriptor;                      // typing: '\n' → Enter, '\t' → Tab, else as key_descriptor(&c.to_string()) with empty code on failure
```
- Values:
  - `shift = true` for ASCII uppercase letters, the shifted punctuation forms (`: + < _ > ? ~ { | } "`), and the new shifted digit row: `! → Digit1 49`, `@ → Digit2 50`, `# → Digit3 51`, `$ → Digit4 52`, `% → Digit5 53`, `^ → Digit6 54`, `& → Digit7 55`, `* → Digit8 56`, `( → Digit9 57`, `) → Digit0 48`.
  - Characters outside the table return Ok with an empty `code` (unchanged behaviour).
- Ruling recorded in the plan: `press "!"` now sends `code = Digit1`, `keyCode = 49` (previously an empty code, keyCode 33). This is the OV8 correction. Every other `press` output is byte-identical, and `press` ignores `shift`.

- [ ] **Step 1: Write the failing tests:**
  - the moved `key_descriptor_maps_named_keys`, `key_descriptor_maps_single_characters`, `key_descriptor_rejects_unknown_names`, asserting fields instead of tuples
  - `shift_row_maps_to_digits`: `!` → `("Digit1","!",49,shift=true)`, `)` → `("Digit0",")",48,true)`
  - `uppercase_needs_shift`: `A` → `("KeyA","A",65,true)`, `a` → `shift=false`
  - `emoji_unmappable`: `'🙂'` → `!is_mappable()`
  - `newline_tab_chars`: `char_descriptor('\n').key == "Enter"`
- [ ] **Step 2:** Run `cargo test input::keys`. Expected: FAIL.
- [ ] **Step 3:** Implement and rewire `press`.
- [ ] **Step 4:** Run `cargo test input::keys`, `cargo test --features cli`, and `cargo test --features cli --test cli_regression`. Expected: PASS, with no golden changes.
- [ ] **Step 5:** Commit `refactor(input): one key table for press and typing; add shifted digit row`.

### Task 5 (Lane C, Codex): Deadline starts on request receipt

**Files:**
- Create: `src/cli/deadline.rs` (+ `mod deadline;` in `src/cli/mod.rs`)
- Modify:
  - `src/cli/daemon.rs` (`handle_connection` at `:241-275` stamps receipt, `dispatch` at `:323` enters the deadline)
  - `src/cli/instance.rs` (`with_instance` at `:2448` checks after the lock; manager closures use `deadline::remaining(timeout)`)
  - `src/cli/ipc.rs` (`DaemonRequest::Click` gains `#[serde(default = "default_timeout_secs")] timeout_secs: u64`, listed in `timeout_secs()` at `:410-420`)
  - `src/bin/camoufox.rs` (`:200-210` passes `timeout` into the coordinate Click)
- Test: `src/cli/deadline.rs` tests; `tests/integration.rs::queued_click_after_client_timeout_never_runs`

**Interfaces:**
- Produces:
```rust
pub(crate) struct DeadlineGuard;                    // clears the thread-local on drop
pub(crate) fn enter(deadline: Instant) -> DeadlineGuard;
pub(crate) fn expired() -> bool;                    // false when none set
pub(crate) fn remaining(cap: Duration) -> Duration; // min(cap, deadline - now), saturating; cap when none set
pub(crate) const QUEUED_TIMEOUT: &str = "timed out waiting for the instance";   // classifies as kind `timeout` (error_kind.rs:143-144)
```

- [ ] **Step 1: Write the failing tests:**
  - units `remaining_caps_at_deadline`, `expired_after_deadline`, `no_deadline_is_passthrough`, `guard_clears_on_drop`
  - integration `queued_click_after_client_timeout_never_runs` (ignored, browser):
    - a page counts clicks on `#b`
    - thread 1 runs a JS-blocking `evaluate` that holds the instance for 5 s
    - thread 2 sends `click '#b'` with `timeout_secs = 1`
    - assert thread 2 gets kind `timeout`, and after both finish the count is 0
  - CLI test `coordinate_click_honours_timeout`: `click I P 10 10 --timeout 3` serializes `timeout_secs: 3`
- [ ] **Step 2:** Run `cargo test --features cli deadline` and `cargo test --features cli --test integration queued_click -- --ignored`. Expected: FAIL.
- [ ] **Step 3:** Implement. `with_instance` returns `Err(QUEUED_TIMEOUT.to_string())` when `deadline::expired()` right after acquiring the entry lock, before `adopt_popups_deferred`. Every manager method that today passes a `timeout: Duration` into an `Instance` method passes `deadline::remaining(timeout)` instead.
- [ ] **Step 4:** Run the same commands plus the full `cargo test --features cli`. Expected: PASS.
- [ ] **Step 5:** Commit `fix(daemon): start command deadlines on receipt; never act after the caller timed out`.

### Task 6 (Lane D, Pi): Pinned inputs, gate script, Actions

**Files:**
- Create: `browsers.toml`, `scripts/gate` (bash, executable), `.github/workflows/gate.yml`

**Interfaces:**
- Produces:
  - `scripts/gate <tier>…`, where tier ∈ `unit | tier1 | tier2 | tier3 | pbt | pbt-browser | all`. Exit 0 only if every requested tier passes. A browser tier whose pinned binary is unavailable prints `SKIP <tier>: pinned browser <name> not available (<reason>)` and exits 0, unless `GATE_REQUIRE_BROWSERS=1`, in which case it exits 1.
  - `scripts/gate fetch <name>` downloads to `~/.cache/camoufox-rs-gate/<name>/`, verifies the sha256, and prints the executable path.
  - `browsers.toml` entries `[browsers.<name>]` with `version`, `url`, `sha256` and `arch`. Phase 1 entries: `official-159-x86_64` and `official-159-aarch64`. Phase 2 adds `patched-*` (Task 17).
- Tier commands:
  - unit: `cargo test && cargo test --features cli && cargo test --features cli,humanize && (cd pbt && cargo test)`
  - tier1: `CAMOUFOX_BIN=<official> cargo test --features cli --test integration -- --ignored --test-threads=1`, plus the other browser test files
  - tier2: same with `--features cli,humanize` and `CAMOUFOX_HUMANIZE=0`
  - tier3: same with `--features cli,humanize` and the env unset
  - pbt-browser: `cd pbt && CAMOUFOX_BIN=<official> cargo test --features browser -- --ignored --test-threads=1`
- Asset URLs: use the GitHub release the `camoufox` Python package fetches from. Read it from the installed package's source (`python -c "import camoufox, inspect, os; print(os.path.dirname(camoufox.__file__))"`, then grep for the releases URL). The aarch64 sha256 must equal `sha256sum ~/.cache/camoufox/downloads/v159.0-beta.43/camoufox-159.0-beta.43-lin.arm64.zip`.

- [ ] **Step 1:** Write a gate self-test `scripts/gate-selftest` (bash):
  - a fake manifest entry with a wrong sha256 makes `scripts/gate fetch fake` exit non-zero with `sha256 mismatch`
  - `GATE_REQUIRE_BROWSERS=0 scripts/gate tier1` with an unreachable URL prints `SKIP tier1`
- [ ] **Step 2:** Run `bash scripts/gate-selftest`. Expected: FAIL (no gate).
- [ ] **Step 3:** Implement the gate, the manifest and `gate.yml`:
  - triggers: push + pull_request
  - `ubuntu-24.04` job `unit`: `scripts/gate unit`
  - job `browsers`: `scripts/gate tier1 tier2 pbt` with `GATE_REQUIRE_BROWSERS=1`, apt `libgtk-3-0 libdbus-glib-1-2 xvfb`, run under `xvfb-run`
  - tier3 / pbt-browser jobs are added in Task 16
- [ ] **Step 4:** Run `bash scripts/gate-selftest && scripts/gate unit && scripts/gate tier1`. Expected: PASS locally on aarch64.
- [ ] **Step 5:** Commit `ci: pinned browsers, one gate script, Actions runs it`.

---

## Wave 2 (parallel: lanes A, B, C, D, E). Starts from the merged Wave 1 head.

### Task 7 (Lane A, Codex): Mouse approach, click correction, hover/click execution

**Files:**
- Modify: `src/api/input/mouse.rs`
- Test: in-file tests (fake `InputSink` + `FakeClock`); `tests/humanize_mouse.rs` (`#![cfg(all(feature = "humanize", feature = "cli"))]`, ignored browser tests)

**Interfaces:**
- Consumes: `sigmadrift::generate`, `HumanProfile`, `pacing::{InputSink, Clock, resample, to_moves, compress, run_paced, Progress, Stop}`.
- Produces:
```rust
#[derive(Debug, Clone, Copy, PartialEq)] pub struct TargetBox { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
pub struct PointerState { pub x: f64, pub y: f64 }                  // owned by Humanizer, one per page
pub struct MoveOutcome { pub end: (i32, i32), pub compressed: bool, pub path_completed: f64 }
pub enum MouseError { Stopped { reason: String, progress: f64, last: Option<(i32,i32)> }, Covered(String), Protocol(ProtocolError) }
pub fn aim_point(target: &TargetBox, rng_seed: u64) -> (f64, f64);  // inside target, margin = min(2.0, w/4, h/4)
pub(crate) fn plan_approach(from: &PointerState, to: (f64, f64), target: &TargetBox, profile: &HumanProfile, interval_ms: f64, seed: u64) -> Vec<TimedEvent>;
pub(crate) fn move_to<S: InputSink, C: Clock>(sink: &S, clock: &C, ptr: &mut PointerState, to: (f64,f64), target: &TargetBox, profile: &HumanProfile, interval_ms: f64, deadline: Instant, seed: u64) -> Result<MoveOutcome, MouseError>;
pub(crate) fn press_release<S: InputSink, C: Clock>(sink: &S, clock: &C, at: (i32,i32), profile: &HumanProfile, deadline: Instant, seed: u64) -> Result<(), MouseError>;
pub(crate) const HIT_TEST_JS: &str;  // takes selector + point, returns true iff elementFromPoint(x,y) is the element or a descendant; pierces open shadow roots like selectors.rs
```
- The plan ends exactly at the aim point. A zero-distance move plans no events. Click correction is the caller's sequence (Task 11): `move_to` → `settle_before_press` sleep → hit-test → (re-aim once) → `press_release`.

- [ ] **Step 1: Write the failing tests:**
  - `aim_point_inside_tiny_target`: for 10 000 seeds on a 3×3 box, the point stays inside → this guards F-3
  - `zero_distance_presses_in_place`: plan from (5,5) to (5,5) is empty
  - `approach_ends_on_aim_pixel`
  - `approach_no_jump_over_3x_median`: for 1000 seeds, the max step ≤ 3 × the median nonzero step
  - `stops_on_navigation_reports_progress`: a sink error after 10 moves → `Stopped { progress ≈ 10/n }`
  - `hit_test_true_for_descendant`: browser test on a fixture where a `<span>` inside `<button>` is hit
- [ ] **Step 2:** Run `cargo test --features humanize input::mouse`. Expected: FAIL.
- [ ] **Step 3:** Implement. The path comes from `generate(from, aim, &profile.sd_config(min(target.w, target.h)), seed)`, then goes through `resample` at `interval_ms`, `to_moves(.., buttons = 0)`, `compress` against the remaining budget, and `run_paced`.
- [ ] **Step 4:** Run the same command, plus `cargo test --features cli,humanize --test humanize_mouse -- --ignored`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): humanized approach path with in-target aim`.

### Task 8 (Lane B, Pi): Typing

**Files:**
- Modify: `src/api/input/keyboard.rs`
- Test: in-file tests; `tests/humanize_keyboard.rs` (ignored browser tests)

**Interfaces:**
- Consumes: `keys::{char_descriptor, KeyDescriptor}`, `HumanProfile`, `pacing::*`.
- Produces:
```rust
pub enum Run { Keys(Vec<KeyDescriptor>), Paste(String) }
pub fn split_runs(text: &str) -> Vec<Run>;                 // consecutive mappable chars → Keys, consecutive unmappable → Paste
pub struct TypeOutcome { pub typed: usize, pub pasted: Vec<String>, pub compressed: bool }
pub enum TypeError { Stopped { reason: String, typed: usize }, Protocol(ProtocolError) }
pub(crate) fn plan_typing(runs: &[Run], profile: &HumanProfile, seed: u64) -> Vec<TimedEvent>;
pub(crate) fn type_text<S: InputSink, C: Clock>(sink: &S, clock: &C, text: &str, profile: &HumanProfile, deadline: Instant, seed: u64) -> Result<TypeOutcome, TypeError>;
```
- Event order for a shifted character: Shift keydown (`code "ShiftLeft"`, `key "Shift"`, keyCode 16, location 1); after `shift_lead`, keydown; after `key_hold`, keyup; then Shift keyup. Consecutive shifted characters share one Shift hold. Gaps between characters come from `key_gap`. Keydown/keyup carry `text: None`, as `press` does today.

- [ ] **Step 1: Write the failing tests:**
  - `split_runs_mixed`: `"Hi! café 🙂"` → `Keys` for the chars of `"Hi! caf"`, `Paste("é")`, `Keys` for `" "`, `Paste("🙂")`. `é` is unmappable because `char_descriptor('é').code` is empty.
  - `shift_wraps_H_and_bang`
  - `consecutive_shift_shares_hold`: `"AB"` has one Shift down/up pair
  - `newline_and_tab_are_keys`
  - `stops_on_dialog_reports_typed`: a fake sink DialogOpened at the 4th keydown → `typed == 3`
  - `stops_on_navigation_reports_typed`: a fake sink returns a navigation/context-destroyed `ProtocolError` at the 4th keydown → `Stopped { typed: 3 }` and no further sends
  - browser `typing_sets_shiftkey`: typing `"Hi!"` into an input records `shiftKey=true` on H and `!`, and the final value is `"Hi!"`
- [ ] **Step 2:** Run `cargo test --features humanize input::keyboard`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command, plus `cargo test --features cli,humanize --test humanize_keyboard -- --ignored`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): per-key typing with Shift and reported paste fallback`.

### Task 9 (Lane C, Codex): Wheel scroll with fallback

**Files:**
- Modify: `src/api/input/wheel.rs`
- Test: in-file tests (fake sink returning scripted geometry); `tests/humanize_wheel.rs` (ignored browser tests)

**Interfaces:**
- Consumes: `pacing::{InputSink, Clock}`, `HumanProfile`.
- Produces:
```rust
pub enum ScrollGoal { IntoView { selector: String }, Bottom }
pub struct ScrollOutcome { pub notches: u32, pub fallback: bool }
pub(crate) const NOTCH_PX: f64 = 100.0;
pub(crate) const NO_PROGRESS_NOTCHES: u32 = 3;
pub(crate) const BUDGET_FRACTION: f64 = 0.5;
pub(crate) fn scroll<S: InputSink, C: Clock>(sink: &S, clock: &C, at: (i32,i32), goal: &ScrollGoal, profile: &HumanProfile, deadline: Instant) -> Result<ScrollOutcome, ProtocolError>;
```
- Per notch:
  1. Measure: for `IntoView`, the signed distance from the element's rect to the viewport (0 = in view); for `Bottom`, `scrollY` and `scrollHeight - innerHeight`.
  2. Done if in view, or if at bottom.
  3. Send one wheel event with `delta_y = ±100.0` toward the goal.
  4. Sleep `wheel_gap`.
  5. Re-measure.
- Fallback triggers when either condition below holds; the fallback runs `scrollIntoView({block:"center"})` or `scrollTo(0, scrollHeight)`, and `fallback = true`:
  - progress was below 1 px for 3 consecutive notches (`Bottom`: `scrollY` unchanged for 3)
  - the elapsed wheel time is ≥ 0.5 × the remaining budget at start

- [ ] **Step 1: Write the failing tests:**
  - `reaches_target_by_notches`: scripted distances 450 → 350 → 250 → 150 → 50 → 0 produce 5 notches, no fallback
  - `no_progress_falls_back_after_three`
  - `half_budget_falls_back`
  - `bottom_stops_when_scrolly_stalls`
  - `notch_delta_is_100px`
  - browser `wheel_events_precede_scroll`: a fixture records `wheel` (`deltaMode == 1`) before `scroll` events
  - browser `unreachable_container_reports_fallback`
- [ ] **Step 2:** Run `cargo test --features humanize input::wheel`. Expected: FAIL.
- [ ] **Step 3:** Implement. The geometry JS reuses `js_query`-style selector escaping. Pass the selector as a JSON string literal and never splice it into JS.
- [ ] **Step 4:** Run the same command, plus `cargo test --features cli,humanize --test humanize_wheel -- --ignored`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): wheel-notch scrolling with bounded fallback`.

### Task 10 (Lane D, Pi): Declared interval + in-page verification

**Files:**
- Modify: `src/api/input/interval.rs`, `src/api/browser.rs` (store the optional `moveIntervalMs` from the existing `Browser.getInfo` call at `:165`)
- Test: in-file tests; `tests/humanize_interval.rs` (ignored browser)

**Interfaces:**
- Produces:
```rust
impl Browser { pub fn move_interval_ms(&self) -> Option<f64>; }      // None when field absent
pub const OFFICIAL_INTERVAL_MS: f64 = 8.0;
#[derive(Debug, Clone, Copy, PartialEq)] pub enum IntervalSource { Declared, Default, Measured }
#[derive(Debug, Clone, Copy)] pub struct MoveInterval { pub ms: f64, pub source: IntervalSource }
pub fn declared(browser_value: Option<f64>) -> MoveInterval;          // None → {8.0, Default}
pub(crate) const RECORDER_INSTALL_JS: &str;   // isolated world: listens to pointermove, stores getCoalescedEvents() timeStamps on a Symbol-keyed window slot
pub(crate) const RECORDER_READ_JS: &str;      // returns array of coalesced timestamp diffs (ms), then uninstalls
pub fn measured_from_gaps(gaps_ms: &[f64]) -> Option<f64>;            // median of gaps ≥ 0.5 ms; None if < 8 gaps
pub struct IntervalCheck { pub interval: MoveInterval, pub warning: Option<String> }
pub fn reconcile(declared: MoveInterval, measured: Option<f64>) -> IntervalCheck;  // |Δ| > 1.0 → Measured + warning "move interval mismatch: declared <d> ms, measured <m> ms"
```

- [ ] **Step 1: Write the failing tests:**
  - `absent_field_defaults_to_8`
  - `median_of_gaps`: `[8,8,8,16,8,8,8,8]` → 8
  - `too_few_gaps_is_none`
  - `mismatch_warns_and_measured_wins`: declared 2, measured 8 → `{8, Measured}` plus a warning
  - `within_1ms_keeps_declared`
  - browser `isolated_world_sees_coalesced_events`: install, dispatch 40 raw moves through the existing API, read → median ≈ 8 ± 1 on official v159
- [ ] **Step 2:** Run `cargo test --features humanize input::interval`. Expected: FAIL.
- [ ] **Step 3:** Implement. If the browser test shows that the isolated world does not persist between `evaluate` calls, record the failure in the report as BLOCKED with the evidence. Do not switch to the main world without a ruling.
- [ ] **Step 4:** Run the same command, plus `cargo test --features cli,humanize --test humanize_interval -- --ignored`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(input): declared move interval with in-page verification`.

### Task 12 (Lane D, Pi, after Task 10): Drag shape measurement (known gap)

**Files:**
- Create: `pbt/tests/drag_shape.rs` (feature `browser`, ignored), `pbt/fixtures/drag.html`
- Modify: `pbt/FINDINGS.md` (add F-4), `pbt/Cargo.toml` (`[features] browser = []`, dev-dep `tiny_http = "0.12"`)

**Interfaces:**
- Produces: F-4 in FINDINGS.md. It records the held-button pointermove count per animation frame on official v159, for two cases: a range-slider drag and a canvas drag. It states the known gap and links Task 17's follow-up.

- [ ] **Step 1:** Write the test `held_button_moves_one_per_frame_on_v159`. It sends mousedown, 60 raw moves at 2 ms spacing and mouseup over a canvas, then asserts the recorded pointermoves per frame have median ≤ 1 + 1 coalesced. The test documents the current behaviour and fails loudly if v159 changes it.
- [ ] **Step 2:** Run `cd pbt && cargo test --features browser --test drag_shape -- --ignored`. Expected: PASS on v159. This is a measurement, so there is no red phase. Record the observed numbers in the report.
- [ ] **Step 3:** Write F-4 with the measured numbers.
- [ ] **Step 4:** Run `cd pbt && cargo test`. Expected: PASS.
- [ ] **Step 5:** Commit `test(pbt): measure and document held-button move shape (F-4)`.

### Task 13 (Lane E, Pi): Calibration recorder + fit

**Files:**
- Create: `pbt/src/calibrate.rs` (+ `pub mod calibrate;`), `pbt/src/bin/calibrate.rs`, `pbt/fixtures/calibrate.html`
- Test: in-file tests

**Interfaces:**
- Consumes: `HumanProfile`, `sigmadrift::generate`, `kinematics::kinematics`.
- Produces:
```rust
pub struct Trial { pub distance_px: f64, pub width_px: f64, pub duration_ms: f64, pub samples: Vec<Point> }
pub struct Fit { pub fitts_a_ms: f64, pub fitts_b_ms: f64, pub report_rate_hz: f64, pub r2: f64 }
pub fn fit(trials: &[Trial]) -> Result<Fit, String>;     // OLS of (duration/1.15) on log2(D/W+1); report rate = 1000 / median sample gap
pub fn to_profile(fit: &Fit, base: &HumanProfile) -> HumanProfile;
pub fn validate_by_generation(p: &HumanProfile, trials: &[Trial], seed: u64) -> Result<f64, String>; // generated MT median vs observed median, relative error
```
- Binary: `calibrate record --out trials.json` opens `calibrate.html` in a headed Camoufox for a human to click 40 ISO-style targets; the page stores trials in `#rec`. `calibrate fit trials.json --out profile.json` prints the fit and the validation error.

- [ ] **Step 1: Write the failing tests:**
  - `fit_recovers_known_constants`: synthetic trials from a=120, b=160 with N(0, 20 ms) noise and the ×1.15 applied → fitted a within ±15 and b within ±10
  - `report_rate_from_2ms_samples_is_500`
  - `profile_round_trip_validates`
  - `validation_error_small_for_true_profile` < 0.08
- [ ] **Step 2:** Run `cd pbt && cargo test calibrate`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(pbt): calibration recorder and Fitts fit with 1.15 correction`.

---

## Wave 3 (single lane, sequential). Starts from the merged Wave 2 head.

### Task 11 (Lane A, Codex): Humanizer facade + CLI wiring

**Files:**
- Modify:
  - `src/api/input/mod.rs`
  - `src/cli/commands.rs` (`Launch` at `:65-85`)
  - `src/cli/ipc.rs` (`Launch` at `:52-62`)
  - `src/bin/camoufox.rs` (`:72-90`)
  - `src/cli/instance.rs` (`LaunchOptions` `:391-405`; `Instance` `:546`; `hover :1357`, `fill :1468`, `insert_text :1445`, `scroll :1696`, `click_with_timeout :1793`; manager wrappers `:2884-3000`)
  - `src/cli/daemon.rs` (result fields)
- Test: `tests/humanize_cli.rs` (ignored browser); `tests/cli_regression.rs` goldens

**Interfaces:**
- Consumes: everything from Tasks 2, 3, 7, 8, 9 and 10.
- Produces:
```rust
// src/api/input/mod.rs
pub struct Humanizer { profile: HumanProfile, pointer: PointerState, interval: MoveInterval, verified: bool, seed: u64 }
pub struct ActionReport { pub warnings: Vec<String>, pub pasted: Vec<String>, pub scroll_fallback: bool, pub compressed: bool }
impl Humanizer {
    pub fn new(profile: HumanProfile, interval: MoveInterval, seed: u64) -> Self;
    pub fn hover<S: InputSink>(&mut self, sink: &S, selector: &str, target: TargetBox, deadline: Instant) -> Result<ActionReport, HumanizeError>;
    pub fn click<S: InputSink>(&mut self, sink: &S, selector: Option<&str>, target: TargetBox, deadline: Instant) -> Result<ActionReport, HumanizeError>;
    pub fn type_text<S: InputSink>(&mut self, sink: &S, text: &str, deadline: Instant) -> Result<ActionReport, HumanizeError>;
    pub fn scroll<S: InputSink>(&mut self, sink: &S, goal: &ScrollGoal, deadline: Instant) -> Result<ActionReport, HumanizeError>;
}
pub enum HumanizeError { Dialog(ProtocolError), Stopped { reason: String, progress: serde_json::Value }, Covered(String), Timeout, Protocol(ProtocolError) }
// src/cli/instance.rs
#[derive(Debug, Clone, Default)] pub enum HumanizeChoice { #[default] Default, Off, Profile(PathBuf) }
pub struct LaunchOptions { …, pub humanize: HumanizeChoice }    // resolves: Off → raw; Profile → load (error kind invalid_argument); Default → On iff cfg(feature="humanize") && env CAMOUFOX_HUMANIZE != "0"
```
- CLI and IPC:
  - `launch --no-humanize` maps to `Off` and `--humanize-profile <PATH>` maps to `Profile`; the two conflict, enforced by clap.
  - The IPC `Launch` gains `#[serde(default)] no_humanize: bool` and `#[serde(default, skip_serializing_if = "Option::is_none")] humanize_profile: Option<PathBuf>`.
  - Launch output gains `"humanize": "on"|"off"` and `"move_interval_ms": <f64>`, plus `"warnings"` when the interval is 8 ms: `running at 125 Hz (official Camoufox move interval 8 ms)`.
- Interaction results add `warnings`, `pasted`, `scroll_fallback` and `humanize_compressed` only when non-empty or true. `with_dialog` is kept.
- `press` stays a single key press with `key_hold` timing when humanized. Coordinate `click x y` moves along a path to the exact pixel and presses with no re-aim. Bring-into-view before click/hover uses `Humanizer::scroll(IntoView)` instead of programmatic scroll when humanized. Raw mode paths are byte-for-byte today's code.
- Click sequence: `scroll(IntoView)` → `move_to(aim_point)` → `settle_before_press` → `HIT_TEST_JS` → on a miss, re-resolve the rect and run `move_to` once more → on a second miss, `Covered("target moved or is covered: <sel>")` → `press_release`.
- The first humanized action per page runs `RECORDER_INSTALL_JS` before its move and `RECORDER_READ_JS` after it, then `reconcile` (Task 10). The result is cached in `verified`.

- [ ] **Step 1: Write the failing tests:**
  - goldens `launch_help_lists_humanize_flags`
  - `humanize_profile_without_feature_is_invalid_argument` (`#[cfg(not(feature = "humanize"))]`)
  - `env_zero_disables_default`
  - browser:
    - `default_on_click_has_approach_path` (the recorder sees ≥ 10 pointermoves before mousedown)
    - `no_humanize_click_is_raw` (exactly 1 move)
    - `short_timeout_click_completes_or_times_out` (`--timeout 1` → ok with `humanize_compressed` or kind `timeout`, in < 1.5 s wall)
    - `covered_target_fails_after_one_reaim` (an overlay appears on mouseenter → `selector_not_found`)
    - `fill_reports_pasted_emoji`
    - `scroll_reports_fallback_on_overflow_hidden`
    - `first_action_reports_125hz_warning`
- [ ] **Step 2:** Run `cargo test --features cli,humanize --test humanize_cli -- --ignored` and `cargo test --features cli --test cli_regression`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same commands, then `scripts/gate unit tier1 tier2`. Expected: PASS. Tier 2 must match today's behaviour exactly.
- [ ] **Step 5:** Commit `feat(cli): humanized input on by default in humanize builds`.

---

## Wave 4 (parallel: lanes A, B, C). Starts from the merged Wave 3 head.

### Task 14 (Lane A, Codex): Regression contract Tier 3

**Files:**
- Modify: `tests/integration.rs` (only assertions that pin raw event shape), `tests/fixtures/*` if a fixture assumed instant input

**Interfaces:**
- Consumes: the default-on behaviour from Task 11.

- [ ] **Step 1:** Run `scripts/gate tier3` and save the failing test list to the report. Expected: some FAIL. Each failure is classified as either *event-shape assertion* (allowed to adapt) or *outcome regression* (must be fixed in library code through a delta back to the owning task's area, recorded as a ruling).
- [ ] **Step 2:** Adapt only the event-shape assertions. Each adapted assertion gets a `// humanized: <why>` comment. Outcome assertions (element clicked, final value, text, target in view, key, scoping, error kinds) are never weakened.
- [ ] **Step 3:** Run `scripts/gate tier1 tier2 tier3`. Expected: PASS, 96/96 integration tests in tier3.
- [ ] **Step 4:** Commit `test: integration suite passes in humanized default (Tier 3)`.

### Task 15 (Lane B, Pi): pbt browser-tier properties

**Files:**
- Create: `pbt/fixtures/recorder.html`, `pbt/tests/browser_support.rs` (tiny_http fixture server + Camoufox launch via `CAMOUFOX_BIN`), `pbt/tests/browser_mouse.rs`, `pbt/tests/browser_keyboard.rs`, `pbt/tests/browser_wheel.rs`
- Modify: `pbt/tests/findings.rs` (F-3 reproducer becomes a passing guard through `aim_point`)

**Interfaces:**
- Consumes: `camoufox::api::input::*` (feature `humanize`) and the generators in `pbt/src/gen.rs`.
- Recorder contract: `recorder.html` records pointermove (with `getCoalescedEvents().length` and `timeStamp`), pointerdown/up, click, keydown/keyup (`key`, `code`, `shiftKey`), beforeinput (`inputType`), wheel (`deltaMode`, `deltaY`) and scroll. Every 50 ms it writes `JSON.stringify(events)` into `<pre id="rec">`. Tests wait 200 ms after an action, then read `#rec` text.
- Properties, `#[ephyra::test(gen = …, tests = 25)]`, all `#[ignore]`, feature `browser`:
  - `prop_no_jump`: no pointermove step > 3 × the path's median step (gen `move_task()` within the viewport)
  - `prop_batching_bound`: coalesced per pointermove ≤ ceil(16.7 / interval) + 1, excluding the first and last frame
  - `prop_gap_multiples`: gaps between consecutive coalesced timestamps are whole multiples of the interval ±1 ms
  - `prop_press_in_target`: the mousedown point lies inside the generated target rect, including 3×3 targets
  - `prop_typing_shape`: for generated ASCII + emoji strings, one keydown/keyup per mappable char, `shiftKey` equals `KeyDescriptor.shift`, `insertFromPaste` only for unmappable runs, and the final value equals the input
  - `prop_wheel_before_scroll`: for generated off-screen offsets, the first `wheel` comes before the first `scroll`, unless the result reported a fallback

- [ ] **Step 1:** Write the properties. Run `cd pbt && cargo test --features browser -- --ignored --test-threads=1`. Expected: PASS on Wave 3 code. Any failure is a finding: shrink it, record it in the report, and do not weaken the property.
- [ ] **Step 2:** Flip the F-3 reproducer to assert in-target presses, and run `cd pbt && cargo test findings`. Expected: PASS.
- [ ] **Step 3:** Run `scripts/gate pbt pbt-browser`. Expected: PASS.
- [ ] **Step 4:** Commit `test(pbt): browser-tier event-shape properties`.

### Task 16 (Lane C, Pi): Docs, follow-up TODO, CI jobs

**Files:**
- Modify: `README.md`, `docs/reference-library-api.md`, `docs/howto-library-usage.md`, `.github/workflows/gate.yml`, `TODOS.md` (worktree copy only; never the main checkout's uncommitted file)

**Interfaces:** none produced.

- [ ] **Step 1:** Document the following. Doctests must compile (`cargo test --doc --features cli,humanize`):
  - the `humanize` feature and its C++20 toolchain requirement
  - default-on, `--no-humanize`, `CAMOUFOX_HUMANIZE=0` and `--humanize-profile`
  - the new result fields
  - the 125 Hz warning
  - the drag known gap (F-4)
  - that a long humanized action holds the instance (A4)
- [ ] **Step 2:** Add these Actions jobs:
  - `tier3` (`scripts/gate tier3`) and `pbt-browser` (`scripts/gate pbt-browser`), both with `GATE_REQUIRE_BROWSERS=1`
  - keep the existing jobs unchanged, so the default job stays fast (P3)
- [ ] **Step 3:** Add a TODOS.md entry: "Camoufox patch: batch held-button moves after the first delivered move when no drag session starts". It records What, Why, Pros, Cons, Context (F-4, `PageHandler.js:846-849`) and Depends on Task 17.
- [ ] **Step 4:** Run `cargo test --doc --features cli,humanize` and `actionlint .github/workflows/gate.yml` if installed, else `python -c "import yaml,sys; yaml.safe_load(open('.github/workflows/gate.yml'))"`. Expected: PASS.
- [ ] **Step 5:** Commit `docs: humanized input, flags, known gaps; CI tier3 and pbt-browser jobs`.

---

## Wave 5. Final whole-branch review (orchestrator)

- [ ] Follow SDD `references/final-review.md`:
  - a whole-branch review of `feat/pbt-sigmadrift..feat/humanize` by read-only Codex on gpt-6.1-sol and by a Claude subagent, both on the most capable tier
  - one fix wave
  - `scripts/gate all` green
- [ ] Do not merge to main and do not push without the user's explicit go-ahead. Offer the finishing-a-development-branch options.

---

## Phase 2 (gated: start only after Phase 1 is merged and a Camoufox source tree with a working build is available)

### Task 17 (Codex): Camoufox 2 ms interval patch, declared through Juggler

**Files (Camoufox source tree):**
- The Juggler `PageHandler.js` (locate with `git grep -n "const kMoveIntervalMs = 8"`) and the Juggler `BrowserHandler.js` `Browser.getInfo`
- camoufox-rs: `browsers.toml` (`patched-159-*` entries)

**Interfaces:**
- Produces:
  - `kMoveIntervalMs` read once from pref `camoufox.input.move_interval_ms` (integer ms, default 8, clamped to [1, 8])
  - `Browser.getInfo` returns `moveIntervalMs: <number>`
  - camoufox-rs `LaunchOptions.move_interval_ms: Option<u32>` writes the pref into the profile's `user.js`, with CLI flag `launch --move-interval-ms <1..8>`

- [ ] **Step 1:** Write the failing camoufox-rs browser test `patched_build_declares_2ms`: with `--move-interval-ms 2`, `Browser::move_interval_ms() == Some(2.0)`. Skip unless `CAMOUFOX_BIN` points at a patched build.
- [ ] **Step 2:** Patch, build, package. Publish the artifact as a release asset on the 9prodhi Camoufox fork; that push is outward-facing, so ask the user first. Pin it in `browsers.toml`.
- [ ] **Step 3:** Run `scripts/gate tier1 tier2 tier3 pbt-browser` against the patched build with `CAMOUFOX_BROWSER=patched-159-<arch>`. Expected: PASS. The official build still declares nothing, which means 8 ms.
- [ ] **Step 4:** Commit `feat(launch): request the move interval from a patched Camoufox`.

### Task 18 (Codex): 2 ms pacing measurement, blocking sends

**Files:**
- Test: `tests/humanize_interval.rs::two_ms_blocking_sends_keep_cadence`

- [ ] **Step 1:** Write the test. 250 humanized samples at 2 ms on the patched build; the coalesced timestamp gaps are whole multiples of 2 ms ±1 ms in ≥ 99% of gaps, and the total duration is 500 ms ± 10 ms.
- [ ] **Step 2:** Run the test. On PASS, Phase 2 is done and Task 18b is not built (D20). On FAIL, record the measured gap distribution in the ledger and proceed to Task 18b.

### Task 18b (Codex, conditional on Task 18 FAIL): Pipelined sends

**Files:**
- Modify: `src/protocol/client.rs` (next to `send_with_timeout` `:528`), `src/protocol/pending.rs`, `src/api/input/pacing.rs`

**Interfaces:**
- Produces:
```rust
pub struct ReplyHandle { /* id + receiver */ }
impl Session { pub fn send_pipelined(&self, method: &str, params: serde_json::Value) -> Result<ReplyHandle, ProtocolError>; }
impl ReplyHandle { pub fn wait(self, timeout: Duration) -> Result<serde_json::Value, ProtocolError>; }
pub(crate) const MAX_IN_FLIGHT: usize = 8;
```
- `run_paced` uses `send_pipelined` for mouse moves. It keeps ≤ 8 handles and waits on the oldest when full. On any error it stops sending and waits on or times out every outstanding handle, then returns `Stop` with the last acknowledged point (OV7). Existing blocking calls are unchanged.

- [ ] **Step 1:** Write the failing tests:
  - `in_flight_never_exceeds_8`: a fake transport counts outstanding requests
  - `error_drains_outstanding_before_return`
  - Task 18's test
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run them, then `scripts/gate all`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(protocol): pipelined input sends for 2 ms pacing`.
