# SigmaDrift Integration + Initial Property Tests Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Vendor the SigmaDrift mouse-trajectory generator into a new `camoufox-rs/pbt` crate, bridge its paths into camoufox-rs `MouseEventParams`, and write the first ephyra properties that check SigmaDrift's own contracts, its published accuracy claims, and the click-dispatch contract.

**Architecture:** `pbt/` is a standalone Rust crate (its own `[workspace]`) that compiles SigmaDrift's MIT header verbatim through a small `extern "C"` C++20 shim (`cc` crate) and wraps it in a validated safe API. An independent Rust kinematics oracle, ephyra generators for move tasks, and a path→mouse-event bridge feed Tier-1 (pure, no browser) properties. Browser-level properties come in a later plan, after `/plan-eng-review`.

**Tech Stack:** Rust 1.90 (crate MSRV 1.88), ephyra 0.0.1 (path dep), `cc` 1.x, C++20 (g++ ≥ 10; local 13.3), `sha2` (dev).

**Spec:** Scope is user-directed (2026-11-26): "SigmaDrift integration first, then initial property tests, then plan-eng-review." Background and rationale: Claude Doc "Camoufox × Ephyra — Behavioral Detection Landscape & Adversarial PBT Plan" (https://claude.ai/artifact/F2PYQS2MwsVRbzva7V9iU5) and `/home/om/Karma/rust/ephyra/case-studies/camoufox/PLAN.md`.

## Global Constraints

- Work on branch `feat/pbt-sigmadrift` in `/home/om/Karma/rust/camoufox-rs`; never touch the existing uncommitted `TODOS.md` change.
- Do not modify camoufox-rs `Cargo.toml`, `Cargo.lock` or `src/`; all new code lives under `pbt/`.
- `pbt/Cargo.toml` declares an empty `[workspace]` and has its own `Cargo.lock`; package name `camoufox-pbt`, `publish = false`, `edition = "2021"`, `rust-version = "1.88"`.
- Dependencies: `camoufox = { path = ".." }`, `ephyra = { path = "../../ephyra/crates/ephyra" }` (ephyra at `3983b2e`); build-dep `cc = "1"`; dev-dep `sha2 = "0.10"`.
- `[profile.release]` and `[profile.test]` set `debug-assertions = true` and `overflow-checks = true`.
- SigmaDrift is vendored verbatim from `https://github.com/ck0i/SigmaDrift` at `cfb2bc3b18ca221cbc9012ea678e50edbaf5d81a`: `motor_synergy.h` sha256 `0e74eb418c41b3d358559455a1c5ffae2b39daa0876fda0fc4ae4b3b3893e29f`, `LICENSE` (MIT) sha256 `98d078dd4549a7873ccc9eca4055513e44132aef9a54405b3109d24bae5663ce`. Vendored files are never edited; fixes go in the shim or the Rust wrapper.
- All randomness comes from ephyra's `Source`. A SigmaDrift seed is always non-zero (`seed == 0` makes SigmaDrift use `std::random_device`).
- Valid geometry domain (CSS px): every coordinate in `[-1e6, 1e6]`, target width in `[0.5, 1e6]`. Anything else returns `Err` and never reaches C++ (a zero width makes SigmaDrift loop forever: `id = ∞ → total_t = ∞`).
- Replay determinism holds only for the same C++ standard library (SigmaDrift samples with `std::*_distribution`).
- No network and no browser in any test of this plan. The captured X/Gmail scripts are never read or copied by this crate.
- Failures that come from SigmaDrift itself are recorded, not fixed, and no property is weakened to pass.
- Commits made by the orchestrator end with the session's `Co-Authored-By` / `Claude-Session` trailer.

## Review Focus

1. Target width `0`, negative, `NaN`, or `< 0.5` → `Err(SdError::InvalidInput)`, no hang. Test: Task 1 `invalid_inputs_are_rejected_before_ffi`.
2. Negative fractional coordinates must floor, not truncate (`-0.5 → -1`; Rust `as i32` truncates toward zero). Test: Task 4 `to_pixel_floors_negative_fractions`.
3. Start within one pixel of the target (SigmaDrift's `distance < 1` branch returns two points, `t = 0` and `t = 50`) → still a well-formed mousemove → mousedown → mouseup click. Test: Task 4 `sub_pixel_path_still_clicks`.
4. Longest valid move with the smallest valid target (≈2.8e6 px, width 0.5) → finite path, bounded point count. Test: Task 3 `long_tiny` partition + Task 5 `sd_point_count_bounded`.
5. `hold_ms = 0` → mousedown and mouseup share `at_ms` but keep their order; event times never decrease. Test: Task 4 `zero_hold_keeps_order`.

---

### Task 1: Crate scaffold, vendored SigmaDrift, C++ shim, safe wrapper

**Files:**
- Create: `pbt/Cargo.toml`, `pbt/build.rs`, `pbt/src/lib.rs`, `pbt/src/sigmadrift.rs`
- Create: `pbt/vendor/sigmadrift/motor_synergy.h`, `pbt/vendor/sigmadrift/LICENSE` (copied from `/home/om/.cache/ephyra-sigmadrift/SigmaDrift/`), `pbt/vendor/sigmadrift/VENDORED.md` (URL, commit, both sha256 values)
- Create: `pbt/csrc/sigmadrift_shim.cpp`
- Test: `pbt/tests/sigmadrift_ffi.rs`

**Interfaces:**
- Produces (C ABI, `csrc/sigmadrift_shim.cpp`, every function `noexcept` with `try { … } catch (...)`): `struct sd_point { double x, y, t; }`; `struct sd_config` with the 24 fields of `motor_synergy::config` in header order; `struct sd_metrics` mirroring `motor_synergy::metrics`; `void sd_default_config(sd_config*)`; `size_t sd_generate(double x0, double y0, double x1, double y1, const sd_config*, uint64_t seed, sd_point** out)` and `size_t sd_windmouse(double x0, double y0, double x1, double y1, uint64_t seed, sd_point** out)` (heap buffer freed by `void sd_free(sd_point*)`; on exception return 0 and set `*out = nullptr`); `int sd_compute_metrics(const sd_point*, size_t n, double tx, double ty, double width, double dist, sd_metrics* out)` (0 ok, -1 on exception). The shim includes `<cstdint>` before `motor_synergy.h` (the header uses `uint64_t` without it) and `static_assert`s that `sd_point` and `motor_synergy::trajectory_point` have the same size.
- Produces (Rust, `pbt::sigmadrift`):

```rust
pub const COORD_LIMIT: f64 = 1e6;
pub const MIN_TARGET_WIDTH: f64 = 0.5;
#[derive(Clone, Copy, Debug, PartialEq)] pub struct Point { pub x: f64, pub y: f64, pub t: f64 }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct SdConfig { /* the 24 header fields, same names */ }
impl Default for SdConfig            // via sd_default_config
impl SdConfig { pub fn validate(&self) -> Result<(), SdError> }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct RefMetrics {
    pub movement_time: f64, pub path_length: f64, pub straight_distance: f64,
    pub path_efficiency: f64, pub peak_speed: f64, pub time_to_peak: f64,
    pub num_submovements: i32, pub endpoint_error: f64, pub fitts_predicted_mt: f64 }
#[derive(Clone, Debug, PartialEq)] pub enum SdError { InvalidInput(&'static str), Ffi }
pub fn generate(start: (f64, f64), end: (f64, f64), cfg: &SdConfig, seed: NonZeroU64) -> Result<Vec<Point>, SdError>;
pub fn windmouse(start: (f64, f64), end: (f64, f64), seed: NonZeroU64) -> Result<Vec<Point>, SdError>; // header defaults: gravity 9, wind 3, max_step 15, target_area 8
pub fn reference_metrics(path: &[Point], target: (f64, f64), target_width: f64, straight_dist: f64) -> RefMetrics;
```

`validate` requires: every field finite; `target_width ∈ [0.5, 1e6]`; `gamma_shape > 0`; `sample_dt_mean > 0`; every `*_min ≤ *_max` pair; `overshoot_prob` and `second_correction_prob` in `[0, 1]`; `primary_sigma_min > 0`; `correction_sigma_min > 0`.

- [ ] **Step 1: Create the branch and the vendored files**

Run: `git -C /home/om/Karma/rust/camoufox-rs switch -c feat/pbt-sigmadrift`, then copy the header and LICENSE and write `VENDORED.md`.

- [ ] **Step 2: Write the failing tests** in `pbt/tests/sigmadrift_ffi.rs`

```rust
#[test] fn vendored_files_are_unmodified() {
    assert_eq!(sha256_hex("vendor/sigmadrift/motor_synergy.h"), "0e74eb418c41b3d358559455a1c5ffae2b39daa0876fda0fc4ae4b3b3893e29f");
    assert_eq!(sha256_hex("vendor/sigmadrift/LICENSE"), "98d078dd4549a7873ccc9eca4055513e44132aef9a54405b3109d24bae5663ce");
}
#[test] fn default_config_matches_header() {
    let c = SdConfig::default();
    assert_eq!((c.fitts_a, c.fitts_b, c.target_width), (50.0, 150.0, 20.0));
    assert_eq!((c.overshoot_prob, c.sample_dt_mean, c.gamma_shape), (0.15, 7.8, 3.5));
    // and the remaining 18 fields against motor_synergy.h lines 18-48
}
#[test] fn same_nonzero_seed_is_deterministic()   // two generate calls, seed 7 → identical Vec<Point>
#[test] fn different_seeds_differ()               // seeds 7 and 8, (0,0)→(500,300) → paths differ
#[test] fn sub_pixel_distance_returns_two_points() {
    let p = generate((10.0, 10.0), (10.5, 10.0), &SdConfig::default(), nz(1)).unwrap();
    assert_eq!(p, vec![Point { x: 10.0, y: 10.0, t: 0.0 }, Point { x: 10.5, y: 10.0, t: 50.0 }]);
}
#[test] fn invalid_inputs_are_rejected_before_ffi() {
    // each returns Err(SdError::InvalidInput(_)):
    // cfg.target_width ∈ {0.0, -1.0, 0.49, f64::NAN}; end.0 ∈ {1e6 + 1.0, f64::NAN, f64::INFINITY};
    // cfg.gamma_shape = 0.0; cfg.primary_sigma_min = 0.3 (> max 0.28)
}
#[test] fn windmouse_reaches_target()   // (0,0)→(400,300), seed 3: last point within 1.0 px of (400,300)
```

- [ ] **Step 3: Run to verify they fail**

Run: `cd /home/om/Karma/rust/camoufox-rs/pbt && cargo test --test sigmadrift_ffi`
Expected: compile error (crate and module not yet written).

- [ ] **Step 4: Implement** `build.rs` (`cc::Build::new().cpp(true).std("c++20").include("vendor/sigmadrift").file("csrc/sigmadrift_shim.cpp").warnings(true).compile("sigmadrift_shim")`, plus `cargo:rerun-if-changed` for the shim and the header), the shim, and `pbt::sigmadrift`. The wrapper validates first, calls the shim, copies the buffer into a `Vec`, then frees it. A null buffer or a length of 0 maps to `SdError::Ffi`.

- [ ] **Step 5: Run to verify they pass**

Run: `cargo test --test sigmadrift_ffi`
Expected: 7 passed.

- [ ] **Step 6: Commit** — `feat(pbt): vendor SigmaDrift cfb2bc3 behind a validated C++20 shim`

### Task 2: Independent kinematics oracle

**Files:**
- Create: `pbt/src/kinematics.rs`
- Test: `pbt/tests/kinematics.rs`

**Interfaces:**
- Consumes: `pbt::sigmadrift::Point`.
- Produces:

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq)] pub struct Kinematics {
    pub movement_time: f64, pub path_length: f64, pub straight_distance: f64,
    pub path_efficiency: f64, pub peak_speed: f64, pub time_to_peak: f64,
    pub num_submovements: u32, pub endpoint_error: f64 }
pub fn kinematics(path: &[Point], target: (f64, f64), straight_dist: f64) -> Kinematics;
pub fn fitts_predicted_mt(a: f64, b: f64, distance: f64, width: f64) -> f64; // a + b·log2(distance/width + 1)
pub fn median(values: &mut [f64]) -> f64;                                    // panics on empty input
```

The definitions match SigmaDrift's documented metrics (`motor_synergy.h` lines 237-281), written in Rust without calling the shim. Speed is segment length / Δt (0 when Δt ≤ 0). A sub-movement is a local speed maximum above 15 % of peak, counted over indices `2..len-1`, minimum 1. `time_to_peak` is the absolute `t` of the peak segment. A path shorter than 2 points returns `Kinematics::default()`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn straight_constant_speed() {
    // 11 points, x = 0,10,…,100, y = 0, t = 0,10,…,100; target (100,0), straight 100
    let k = kinematics(&line(), (100.0, 0.0), 100.0);
    assert_eq!((k.path_efficiency, k.num_submovements, k.endpoint_error), (1.0, 1, 0.0));
    assert_eq!((k.peak_speed, k.movement_time), (1.0, 100.0));
}
#[test] fn two_bump_speed_profile_counts_two_submovements() // speeds 0,2,6,2,1,5,1,0 → 2
#[test] fn fitts_prediction_for_published_condition() {
    assert!((fitts_predicted_mt(50.0, 150.0, 630.0, 20.0) - 803.3552).abs() < 1e-3);
}
#[test] fn short_paths_are_default()   // [] and one point → Kinematics::default()
#[test] fn median_odd_and_even()       // [3,1,2] → 2.0; [4,1,3,2] → 2.5
```

- [ ] **Step 2: Run to verify they fail** — `cargo test --test kinematics` → FAIL (unresolved `pbt::kinematics`).
- [ ] **Step 3: Implement** `pbt/src/kinematics.rs`.
- [ ] **Step 4: Run to verify they pass** — `cargo test --test kinematics` → 5 passed.
- [ ] **Step 5: Commit** — `feat(pbt): independent kinematics oracle`

### Task 3: Ephyra generators for move tasks and configs

**Files:**
- Create: `pbt/src/gen.rs`
- Test: `pbt/tests/generator_contracts.rs`

**Interfaces:**
- Consumes: `SdConfig`, `MIN_TARGET_WIDTH`, `COORD_LIMIT`.
- Produces:

```rust
pub const VIEWPORT: (f64, f64) = (1280.0, 720.0);
#[derive(Clone, Copy, Debug, PartialEq)] pub struct TargetRect { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
impl TargetRect { pub fn center(&self) -> (f64, f64); pub fn contains_pixel(&self, x: i32, y: i32) -> bool } // x ∈ [self.x, self.x + w), same for y
#[derive(Clone, Copy, Debug, PartialEq)] pub struct MoveTask { pub start: (f64, f64), pub target: TargetRect, pub seed: NonZeroU64 }
impl MoveTask { pub fn target_width(&self) -> f64 /* min(w, h) */; pub fn distance(&self) -> f64 /* start → center */ }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Partition { SubPixel, Tiny, Normal, Large, LongTiny }
pub fn partition(t: &MoveTask) -> Partition;
pub fn move_task() -> ephyra::BoxGen<MoveTask>;      // marked #[ephyra::generator(move_task_valid)]
pub fn move_task_valid(t: &MoveTask) -> bool;          // marked #[ephyra::generator]
pub fn move_task_size(t: &MoveTask) -> u64;
pub fn fitts_config() -> ephyra::BoxGen<SdConfig>;    // defaults except fitts_a = int(0..=200), fitts_b = int(50..=300)
pub fn fitts_config_valid(c: &SdConfig) -> bool;      // c.validate().is_ok() and both constants integral in range
```

Partitions and `gens::frequency` weights (coordinates on a quarter-pixel grid, `g.int(..) as f64 / 4.0`): `SubPixel` 1 (w, h ∈ [13, 120]; start = target center ± up to 0.4 px per axis); `Tiny` 3 (w, h ∈ [4, 12]); `Normal` 5 (w, h ∈ [13, 120]); `Large` 1 (w, h ∈ [121, 400]). For all four, the start and the whole target lie inside `VIEWPORT`. `LongTiny` 1: start and target anywhere in `±COORD_LIMIT`, w = h = 0.5. The seed is `g.int(1u64..=u64::MAX)`. `move_task_valid` holds for every partition: finite fields, coordinates within `COORD_LIMIT`, `target_width() ≥ MIN_TARGET_WIDTH`, and the viewport containment rule except for `LongTiny`.

The shrinker (`.with_shrink`) never changes the seed. It tries, in this order: (1) snap each start coordinate to the integer nearest the target center (distance never grows); (2) move the start halfway toward the center when `distance ≥ 2`; (3) resize the target to 20 × 20 around the same center when the result is still valid. `move_task_size = ceil(distance)·4096 + (ceil|w-20| + ceil|h-20|)·4 + count of non-integer start coordinates`, so every candidate is strictly smaller.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn move_task_generator_stays_in_support() { check_generator(&Config::default().tests(5_000), move_task(), move_task_valid).assert_passed(); }
#[test] fn move_task_shrinker_is_strict() { check_shrinker(&Config::default().tests(2_000), move_task(), move_task_valid, move_task_size).assert_passed(); }
#[test] fn every_partition_is_generated() // 5_000 draws; each Partition ≥ 5 % (ephyra::cover per variant inside a check)
#[test] fn fitts_config_generator_stays_in_support() { check_generator(&Config::default(), fitts_config(), fitts_config_valid).assert_passed(); }
```

- [ ] **Step 2: Run to verify they fail** — `cargo test --test generator_contracts` → FAIL (unresolved `pbt::gen`).
- [ ] **Step 3: Implement** `pbt/src/gen.rs`.
- [ ] **Step 4: Run to verify they pass** — `cargo test --test generator_contracts` → 4 passed. Then run `ephyra check` from `pbt/` (if missing: `cargo install --path /home/om/Karma/rust/ephyra/crates/ephyra-cli`) → no unresolved predicates or missing generators.
- [ ] **Step 5: Commit** — `feat(pbt): move-task and fitts-config generators with strict shrinkers`

### Task 4: Path → camoufox-rs mouse-event bridge

**Files:**
- Create: `pbt/src/dispatch.rs`
- Test: `pbt/tests/dispatch.rs`

**Interfaces:**
- Consumes: `Point`, `camoufox::api::MouseEventParams`, `move_task()`.
- Produces:

```rust
#[derive(Clone, Debug)] pub struct TimedMouseEvent { pub at_ms: f64, pub params: MouseEventParams }
pub fn to_pixel(v: f64) -> i32;   // v.floor(), saturating at i32::MIN/MAX; panics on NaN ("integer, floored" per MouseEventParams docs)
pub fn click_events(path: &[Point], hold_ms: f64) -> Vec<TimedMouseEvent>; // panics unless hold_ms is finite and ≥ 0
```

`click_events` emits one `"mousemove"` per path point (`at_ms = t`, `button 0`, `buttons 0`, `modifiers 0`, `click_count None`), then a `"mousedown"` at the last point (`at_ms = last.t`, `button 0`, `buttons 1`, `click_count Some(1)`), then a `"mouseup"` at the last point (`at_ms = last.t + hold_ms`, `button 0`, `buttons 0`, `click_count Some(1)`). An empty path gives an empty `Vec`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn to_pixel_floors_negative_fractions() {
    assert_eq!((to_pixel(-0.5), to_pixel(2.999), to_pixel(-3.0)), (-1, 2, -3));
    assert_eq!((to_pixel(1e12), to_pixel(-1e12)), (i32::MAX, i32::MIN));
}
#[test] fn three_point_path_shape()       // types: [move, move, move, down, up]; coordinates floored; buttons [0,0,0,1,0]
#[test] fn sub_pixel_path_still_clicks()  // generate((10,10),(10.5,10),…) → [move@0, move@50, down@50, up@50+hold]
#[test] fn zero_hold_keeps_order()        // hold 0 → down.at_ms == up.at_ms, down precedes up
#[test] fn empty_path_has_no_events()

#[ephyra::test(gen = pbt::gen::move_task(), tests = 2_000)]
fn click_events_well_formed(t: MoveTask) {
    let path = generate(t.start, t.target.center(), &cfg_for(&t), t.seed).unwrap();
    let ev = click_events(&path, 80.0);
    assert_eq!(ev.len(), path.len() + 2);
    assert!(ev.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
    // exactly one mousedown, then one mouseup, both last, at the same pixel as the final mousemove
}
```

(`cfg_for(t)` is `SdConfig { target_width: t.target_width(), ..Default::default() }`; put it in `pbt::gen` and use it again in Task 5.)

- [ ] **Step 2: Run to verify they fail** — `cargo test --test dispatch` → FAIL (unresolved `pbt::dispatch`).
- [ ] **Step 3: Implement** `pbt/src/dispatch.rs` and `pbt::gen::cfg_for(&MoveTask) -> SdConfig`.
- [ ] **Step 4: Run to verify they pass** — `cargo test --test dispatch` → 6 passed.
- [ ] **Step 5: Commit** — `feat(pbt): bridge SigmaDrift paths to camoufox-rs MouseEventParams`

### Task 5: Tier-1 SigmaDrift properties

**Files:**
- Test: `pbt/tests/tier1_sigmadrift.rs`

**Interfaces:**
- Consumes: everything above. No new library code.

Each property names the source of its expected behaviour in a doc comment. Each check has its own `assert!` line so shrinking stays on one bug. Classify every case with `ephyra::classify(partition(&t) == …, …)`.

| Property | Generator, tests | Assertion | Source of the expectation |
|---|---|---|---|
| `sd_path_well_formed` | `move_task()`, 10_000 | `len ≥ 2`; `path[0].t == 0.0`; `t` strictly increasing; every `x`, `y` finite | header lines 119-120, 182-187; universal |
| `sd_sample_intervals_within_clamp` | `move_task()` with `distance ≥ 1` (`assume!`), 10_000 | every `Δt ∈ [2.0, 25.0]` | header line 184 `clamp(…, 2.0, 25.0)` |
| `sd_point_count_bounded` | `move_task()`, 10_000 | `len ≤ 10_000` and `last.t ≤ 30_000.0` | no-hang rule for the valid domain |
| `rust_kinematics_agree_with_reference` | `move_task()`, 5_000 | every shared field of `kinematics(…)` equals `reference_metrics(…)` within `1e-9 · max(1, |v|)`; `num_submovements` exactly | differential oracle (Task 2 definitions) |
| `reference_fitts_prediction_matches_config` | `(move_task(), fitts_config())`, 2_000 | `reference_metrics(…).fitts_predicted_mt == fitts_predicted_mt(cfg.fitts_a, cfg.fitts_b, d, w)` within `1e-9` | README usage passes the config to `generate` and expects `compute_metrics` to describe the same model; header line 278 hard-codes `50 + 150·id` |
| `sd_matches_published_ranges` | direction `int(0..=359)` degrees, start on the quarter-pixel grid in `[0, 2000]²`, batch seed `int(1..=u64::MAX)`; 200 tests | over 101 seeds (splitmix64 from the batch seed, skipping 0) for distance 630, width 20: median `movement_time ∈ [750, 850]`; median `path_efficiency ∈ [0.95, 0.99]`; median `num_submovements ∈ [1, 3]` | SigmaDrift README "Results vs WindMouse", "Real Human" column |
| `click_lands_inside_target` | `move_task()`, 10_000; `ephyra::target(endpoint_error / target_width)` | the final `mousedown` pixel satisfies `t.target.contains_pixel(x, y)` | camoufox-rs parity contract: the intended target receives the action (case-studies/camoufox/PLAN.md) |

Hypotheses to confirm or refute, not to assert in advance: `reference_fitts_prediction_matches_config` should fail for any non-default Fitts constants. `sd_matches_published_ranges` may fail on movement time, because the path lasts about `1.15 × mt ≈ 924 ms` at the published condition (`mt = 50 + 150·log2(32.5) ≈ 803`, header line 179) against the README's 827 ms. `click_lands_inside_target` may fail for `Tiny` targets because of the 0.92–0.97 undershoot and the 1.02–1.08 overshoot.

- [ ] **Step 1: Write the seven properties.**
- [ ] **Step 2: Run them** — `cargo test --test tier1_sigmadrift -- --test-threads=1`. Expected: the first four pass. Each of the last three either passes or prints a shrunk counterexample with an `EPHYRA_REPLAY=` line. Record every failure; change nothing to make it pass.
- [ ] **Step 3: Commit** — `test(pbt): tier-1 SigmaDrift properties`

### Task 6: Triage and record findings

**Files:**
- Create: `pbt/FINDINGS.md`, `pbt/tests/findings.rs`
- Create: `pbt/.ephyra/regressions/*.jsonl` (written by ephyra)
- Modify: `pbt/tests/tier1_sigmadrift.rs` (only `#[ignore = …]` attributes)

**Interfaces:**
- Consumes: the Task 5 failures.

- [ ] **Step 1: Collect distinct failures** — `EPHYRA_FAILURES=10 EPHYRA_REPORT_JSON=target/ephyra-reports.jsonl cargo test --test tier1_sigmadrift -- --test-threads=1 --include-ignored`
- [ ] **Step 2: Replay each** with its printed `EPHYRA_REPLAY=` value and classify it with STARTUP.md §5: real bug / test bug / intended / environment. A test bug is fixed in the test and rerun; it is not recorded as a finding.
- [ ] **Step 3: Write each confirmed finding** to `FINDINGS.md` as `F-n`: property, minimal input, expected vs actual, the quoted source sentence or line, commands, and whether it belongs to SigmaDrift or to camoufox-rs integration.
- [ ] **Step 4: Add a plain reproducer per finding** to `tests/findings.rs`. It asserts the correct behaviour on the shrunk input and carries `#[ignore = "F-n: <one line>"]`. Then mark the property that found it `#[ignore = "exposes F-n, see FINDINGS.md"]`, with no other change.
- [ ] **Step 5: Verify** — `cargo test` → all non-ignored tests pass; `cargo test -- --ignored` → exactly the recorded findings fail.
- [ ] **Step 6: Commit** — `test(pbt): record SigmaDrift and integration findings`

## Next plan (after `/plan-eng-review`)

Not part of this plan: browser-level fidelity, where a SigmaDrift path is dispatched through `MainFrame::dispatch_mouse_event_with_timeout` into a local fixture that records `pointermove`, `isTrusted`, `timeStamp` and coalesced counts; Tier B spread-not-mean properties against the Balabit human dataset and `sigmadrift-detector`; and a click-correction stage if `click_lands_inside_target` fails.
