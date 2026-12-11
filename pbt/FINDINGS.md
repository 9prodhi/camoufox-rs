# SigmaDrift PBT findings

Date: **2026-11-26**. Environment: SigmaDrift **cfb2bc3**, ephyra **3983b2e**, rustc **1.90.0**, g++ **13.3.0**, **aarch64** (`uname -m`).

Exact numbers, committed `.ephyra/regressions/`, and `EPHYRA_REPLAY` lines reproduce only with the same C++ standard library and compiler settings: here **libstdc++ / g++ 13.3, ISO C++20** (`-std=c++20`, `-ffp-contract=off`). SigmaDrift uses `std::uniform_real_distribution`, `std::normal_distribution`, and `std::gamma_distribution`, whose sampled outputs are implementation-defined; floating-point contraction also affects results. Clang defaults to `-ffp-contract=on` and emits FMA on aarch64. On libc++/clang a reproducer may pass without any fix, so a pass on a different toolchain is not evidence of a fix.

Three confirmed defects and one known-gap characterization are recorded below: a reference-metrics/configuration inconsistency, an upstream timing-accuracy claim mismatch, a bridge click that does not verify target containment, and refresh-paced held-button moves (F-4). The three discovering properties and three plain minimal reproducers are ignored so the default suite remains green; they assert the desired behavior, not the current defect. Remembered failures in `.ephyra/regressions/` remain available for replay. Investigation results are carried forward here, not newly re-triaged.

All commands below run from `pbt/`. Ignored tests require `--ignored` explicitly. Header references mean `vendor/sigmadrift/motor_synergy.h`; upstream README references mean the cfb2bc3 README (local source: `/home/om/.cache/ephyra-sigmadrift/SigmaDrift/README.md`).

## F-1 — Reference Fitts prediction ignores custom constants

- **Owner:** SigmaDrift upstream; the Rust wrapper forwards faithfully.
- **Property:** `reference_fitts_prediction_matches_config`.
- **Minimal input:** default `SdConfig` except `fitts_a = 0.0` (`fitts_b = 150.0`, width 20); start `(0, 0)`, end `(300, 400)`, straight distance 500, seed 1.
- **Expected:** configured `a + b * log2(d/w + 1)` = **705.0659577211637 ms**, with absolute comparison tolerance `1e-9`.
- **Actual:** reference `fitts_predicted_mt` = **755.0659577211637 ms**, the default-profile value. Generated movement time is 787.55 ms (investigation's rounded measurement), showing that generation does respond to the configuration. With default constants, both predictions are 755.0659577211637 ms. The shrunk property case (`a=4`, `b=95`, start `(46.75,162.0)`, target `{x:1066.5,y:114.5,w:25.75,h:94.25}`) instead gives configured **513.3078002390326** versus reference **854.1702109037358**.

**Source evidence:** header:126 generates timing from `cfg.fitts_a + cfg.fitts_b * id`, but header:278 assigns `m.fitts_predicted_mt = 50.0 + 150.0 * id;`. The `compute_metrics` signature (header:237-241) accepts no configuration/constants. Upstream README:48-56, “Custom configuration”, passes `cfg.target_width` to metrics after generating with `cfg`.

```sh
EPHYRA_REPLAY=9990685843982932123:0 cargo test --offline --test tier1_sigmadrift reference_fitts_prediction_matches_config -- --ignored --test-threads=1
cargo test --offline --test findings f1_reference_fitts_prediction_honors_config -- --ignored --exact
```

**Impact:** custom operator-profile tuning is compared with the wrong baseline, causing false deviations or apparent compliance. For example, the investigation measured 503.77 ms generated duration against a 755.07 ms default baseline at `a=4, b=95`. No error signals the mismatch.

**Verdict:** real upstream consistency defect/design omission, not a test bug. **Caveat:** the README never explicitly promises that `compute_metrics` honors custom Fitts constants. This is not an unambiguous documented-contract violation; the API cannot currently pass those constants. Upstream could accept configuration/constants in metrics or explicitly document the fixed baseline.

## F-2 — Emitted movement-time median exceeds the published human band

- **Owner:** SigmaDrift upstream — documentation/accuracy claim, not an integration timing change.
- **Property:** `sd_matches_published_ranges`.
- **Minimal input:** start `(0,0)`, end `(630,0)` (direction 0 degrees), width 20, default configuration. Batch state 1; use the first **101 nonzero SplitMix64 outputs**, advancing state by `0x9E3779B97F4A7C15`, then the xor-shift/multiply steps with `0xBF58476D1CE4E5B9` and `0x94D049BB133111EB` as implemented in `tests/findings.rs` and the property.
- **Expected:** median emitted movement time in **[750, 850] ms**; the README's SigmaDrift example is **827 ms**.
- **Actual:** the minimal reproducer's median is **921.0607121174471 ms** (investigation table rounded to 921.06). The investigation's other 101-seed medians are path efficiency **0.9856** and sub-movements **3**, both in their stated ranges. In its 40,000-run study, movement-time median was **928.85 ms**, mean **931.65 ms**, and only **13.03%** were in [750,850]; 827 ms was at about the **7.3rd percentile**. Those larger-study numbers are prior investigation results, not a new gate or a new distribution run.

**Source evidence:** upstream README:22 says `Same distance (~630px), same target width (20px):`; README:26 gives `| Movement Time | 827 ms | 499 ms | ~750-850 ms |`. Header:179 sets `double total_t = mt * 1.15;`, and header:245 measures `m.movement_time = path.back().t - path.front().t;`. Header:183-186 samples to the extended window and can retain the first point beyond it. The Fitts planned duration is about 803.4 ms; multiplying by 1.15 gives about 923.9 ms before the final sampling step, consistent with the observed offset.

```sh
EPHYRA_REPLAY=10035602142633335216:0 cargo test --offline --test tier1_sigmadrift sd_matches_published_ranges -- --ignored --test-threads=1
cargo test --offline --test findings f2_median_movement_time_matches_published_range -- --ignored --exact
```

**Impact:** a consumer sees roughly 929 ms rather than the advertised 827 ms for this geometry, about 100 ms (+12%) slower. This is a pacing/accuracy mismatch, not a crash. The extra sampling window is consistent with accommodating corrective sub-movements.

**Verdict:** the README's published movement time is not representative of the generator's distribution at that condition (median ~929 ms; only ~13% of runs in the cited human band). The 827 ms example sits at the 7.3rd percentile and is plausible as a single showcase run.

**Caveat:** the README does not define “Movement Time”, nor specify a seed, sample count, or statistic. If it means planned `mt`, the median is about 803 ms and the band holds. If it means emitted sample span, as the library's own metrics and the consumer do, it does not. Upstream can clarify/correct the claim or change the sampling window; this task does neither.

## F-3 — Bridge clicks an unchecked endpoint outside the target

- **Owner:** the `pbt::dispatch` bridge (`click_events`), not the camoufox-rs library or SigmaDrift; camoufox-rs has no trajectory click today. Target containment is a requirement for any future integration.
- **Property:** `click_lands_inside_target`.
- **Minimal input:** `MoveTask { start: (1148.25, 541.0), target: TargetRect { x: 124.5, y: 537.25, w: 5.25, h: 7.25 }, seed: 870420123069658170 }`. Aim at center **(127.125, 540.875)** using target width **5.25** and otherwise default configuration.
- **Expected:** final mousedown pixel inside the half-open target, x in **[124.5,129.75)** and y in **[537.25,544.5)** (and mouseup at the same valid pixel).
- **Actual:** mousedown and mouseup pixel **(135,540)**, outside the x bound by **5.25 px** relative to the excluded right edge.

**Source evidence:** `pbt/src/dispatch.rs:46-55` uses `path.last()` then `x: to_pixel(last.x)` / `y: to_pixel(last.y)` for both button events, without a target check. `pbt/src/dispatch.rs:18` uses `v.floor() as i32`. Header:147 corrects the remaining stroke by a random factor of 0.88-1.02; header:156-159 makes a second correction probabilistic, and header:222-231 adds drift/tremor/signal-dependent noise with no final target containment guarantee. The generator has a width, not the full target rectangle.

```sh
EPHYRA_REPLAY=14689999948249451277:16 cargo test --offline --test tier1_sigmadrift click_lands_inside_target -- --ignored --test-threads=1
cargo test --offline --test findings f3_final_mousedown_lands_inside_target -- --ignored --exact
```

**Impact:** the prior investigation's 20,000 tasks per class missed **1511/20000 (7.55%)** tiny (4-12 px) targets, **1/20000 (0.01%)** normal targets, and **0/20000** large targets; pooled width 4-6 px missed **997/8525 (11.70%)**. There were no misses at widths 20 px or above in that sample, not a universal guarantee. Small controls may receive no click or a neighboring element may receive it, with no failure signal. The exact split between residual stroke error and noise for this seed was not measured.

**Final-review probe:** over **20,000 Tiny tasks**, the pixel miss rate was **7.76%**, versus a geometric miss rate (unfloored endpoint outside the rectangle) of **7.22%**. In **267** cases the endpoint was geometrically inside but `floor()` against a fractional edge clicked outside; in **159** cases the reverse occurred. Integer quantization in the bridge is itself responsible for part of the misses. These are the final-review probe's numbers, separate from the prior investigation above.

**Verdict:** real defect in `pbt::dispatch::click_events`: the bridge does not enforce “the intended target receives the action.” **Caveat:** SigmaDrift deliberately models human endpoint error; that is not an upstream bug, nor is this measurement proof of human-error calibration. Automation needs a target-aware final correction/check before pressing, ideally corrective movement rather than a discontinuous snap. No such fix is in scope here.

## F-4 — Held-button moves are refresh-paced, not 8 ms batches (known gap)

- **Owner:** Camoufox v159 native held-button dispatch; measurement only, not a SigmaDrift defect or a new drag implementation.
- **Characterization:** `held_button_moves_one_per_frame_on_v159` in `tests/drag_shape.rs`, with `fixtures/drag.html` served by tiny_http on `127.0.0.1:0`. Official **Firefox/159.0-beta.43**, headless, **aarch64**; `Browser.getInfo.moveIntervalMs` is absent.
- **Input:** separate range-slider and canvas drags, each mousedown, **60 raw moves submitted at 2 ms scheduling intervals**, then mouseup after awaiting every move reply. Each move advances 5 px horizontally (300 px total). Submissions do not wait for the previous reply; native dispatch still takes about a second to drain. The slider assertion also confirms its value actually changed.
- **Recorder:** fixture capture-phase `pointermove` listener records only `buttons & 1`, with `event.timeStamp`, current requestAnimationFrame callback counter, and `getCoalescedEvents().length`. Counts are grouped by that counter, using **occupied frames only** (idle frames cannot lower the median). At least eight occupied frames are required to avoid a vacuous pass.

Observed run (raw move calls only; elapsed time includes draining replies and mouseup):

| Target | Dispatched held pointermoves | Occupied animation frames | Events/frame min / median / max | Coalesced-length distribution (length → event count) | Elapsed |
| --- | ---: | ---: | --- | --- | ---: |
| Range slider | 60 | 60 | 1 / **1** / 1 | **1 → 60** | 1108.64 ms |
| Canvas | 60 | 60 | 1 / **1** / 1 | **1 → 60** | 999.35 ms |

```sh
CAMOUFOX_BIN=/home/om/.cache/camoufox/browsers/official/159.0-beta.43-manual/camoufox cargo test --features browser --test drag_shape -- --ignored --nocapture --test-threads=1
```

**Verdict / known gap:** both drags deliver one held-button pointermove per occupied refresh frame, each containing one coalesced sample, despite 2 ms raw submissions. This is not the unheld 8 ms move-batching shape. Per ruling R18 the regression assertion is **median dispatched pointermoves per occupied animation frame <= 1**, not a bound on coalesced sample count and not a claim that every frame must match. The observed coalesced distribution is reported separately. No batching assertion or drag workaround is introduced.

**Follow-up:** [Task 17 in the humanized-input plan](../docs/superpowers/plans/2026-11-26-humanized-input.md) owns follow-up on the held-button gap; this task only measures and documents it. Timing and frame indices can vary by host/load. The test fails loudly if the median exceeds one, the recording has fewer than eight occupied frames, the slider fails to drag, or the browser is not v159. It does not establish human-likeness or guarantee that all possible changes in dispatch shape are detected.

## F-5 — Emoji insertion exposes a paste chord (resolved by R31)

- **Status:** resolved by orchestrator ruling **R31**; this is expected Camoufox paste shape, not a library defect.
- **Property:** `prop_typing_shape` in `tests/browser_keyboard.rs`.
- **Witness:** `"🦊"`, shrunk from `"2h Vg🦊IJe\"8Fb\\Cf"` (1 of 6 shrink candidates accepted).
- **Original expectation:** no non-Shift keydown/keyup events for this wholly unmappable string.
- **Observed:** ControlLeft keydown, KeyV keydown, `beforeinput(inputType=insertFromPaste,data=🦊)`, KeyV keyup, ControlLeft keyup. Final textarea value is correct. The original count was 2 versus 0 for each key direction.
- **Resolution:** Camoufox implements insertText as a human paste chord. The property now asserts exactly this five-event sequence around every paste and excludes only those four validated key events from mappable-character counts. Other key events remain counted, and descriptor, Shift, pasted-run, beforeinput-data, and final-value assertions remain unchanged.

```sh
CAMOUFOX_BIN=/home/om/.cache/camoufox/browsers/official/159.0-beta.43-manual/camoufox EPHYRA_REPLAY=16798344672609909821:0 cargo test --features browser --test browser_keyboard -- --ignored --test-threads=1
```

## F-6 — Guarded first-move gaps violate interval multiples (RESOLVED, R32)

- **Status:** RESOLVED by **R32**, per orchestrator measurements in the library-fix lane; that fix is not yet merged into this worktree.
- **Owner:** library humanizer/mouse planner.
- **Property:** `prop_gap_multiples` in `tests/browser_mouse.rs` now uses R35's Phase 1 statistical bar; the original strict assertion remains as `prop_gap_multiples_strict`, the ignored Phase 2 target.
- **Original witness:** `MoveTask { start: (423.75, 373.5), target: TargetRect { x: 538.0, y: 139.75, w: 4.5, h: 4.25 }, seed: 3265774102319374258 }`.
- **Shrunk witness:** same target/seed, start `(540.0,142.0)` (1 of 1 candidates accepted in the final Task 15 run). Timing measures the FIRST Humanizer move from its origin to the generated target, including per-event navigation checks. Shrinking the generated start does not minimize that effective movement distance; this witness is not claimed minimal.
- **Original strict expectation:** consecutive interior coalesced timestamps differ by a whole multiple of the declared/default **8 ms** interval, ±1 ms, with first/last frames exempt.
- **Original observation:** interior timestamps **616,630**, gap **14 ms** (2 ms from the nearest multiple). Another run observed **30 ms**, also outside tolerance. Many gaps were approximately 16–17 ms.
- **Resolution / measurements supplied by orchestrator:** guarded off-grid gaps were **143/675 before**, **34/675 after** R32, compared with **27–44/675 unguarded**. Guarded cadence now equals unguarded cadence. The residual browser-side jitter is tracked separately as F-8; R32 does not claim a perfectly strict interval clock.

```sh
CAMOUFOX_BIN=/home/om/.cache/camoufox/browsers/official/159.0-beta.43-manual/camoufox EPHYRA_REPLAY=8322004371889212611:0 cargo test --features phase2 --test browser_mouse prop_gap_multiples_strict -- --ignored --exact --test-threads=1
```

**Integration follow-up:** R32 resolves the guarded-path cause in the other lane. The orchestrator will rerun browser_mouse after merging both lanes. Under R35 the Phase 1 bar is **>=90%** of interior gaps within ±1 ms of a whole interval multiple per generated move; first and last frames stay exempt. The strict Phase 2 property remains available for F-8.

## F-7 — Browser pointer path violates neighboring-step bound (RESOLVED, R33)

- **Status:** RESOLVED by **R33**, per orchestrator diagnosis/fix in the library-fix lane; that fix is not yet merged into this worktree.
- **Owner:** library humanizer/mouse planner.
- **Property:** `prop_no_jump` in `tests/browser_mouse.rs`; its R13 assertion is unchanged.
- **Witness:** `MoveTask { start: (0.0, 719.0), target: TargetRect { x: 1277.0, y: 717.0, w: 3.0, h: 3.0 }, seed: 792617135540706828 }`.
- **Expected:** every nonzero step `s_i <= 3 * max(s_(i-1), s_(i+1), 2.0 px)`; missing neighbors count as zero.
- **Observed:** step 8 was **1016 px** with neighbors **16 px** and **23 px**, giving an allowed bound of **69 px**. Other runs reproduced a **1029 px** step with roughly 14/20 px neighbors. The recorder includes all coalesced coordinates, using the pointermove coordinate only for an empty coalesced list.
- **Shrinking limitation:** hooks include mapped-edge candidates, but ephyra reported 0 of 0 candidates accepted for this replay. This reproducible witness is not claimed minimal. The original failure persisted after recorder-readiness and scrollbar fixture corrections.
- **Resolution supplied by orchestrator:** off-viewport intermediate samples were dropped natively, producing the observed jump between delivered samples. Under R33, paths are now clamped to the viewport. The R13 no-jump assertion is unchanged.

```sh
CAMOUFOX_BIN=/home/om/.cache/camoufox/browsers/official/159.0-beta.43-manual/camoufox EPHYRA_REPLAY=2509513408811716215:5 cargo test --features browser --test browser_mouse prop_no_jump -- --ignored --test-threads=1
```

**Integration follow-up:** the orchestrator will rerun browser_mouse after merging the R33 library fix and this lane's property changes. No green browser_mouse result is claimed on the unfixed lane base.

## F-8 — Residual browser-side interval jitter on official v159 (OPEN)

- **Status:** OPEN; **Phase 2 / Task 17 candidate**, tracked under **R35/R37**.
- **Owner:** browser-side move-gate / coalesced-timestamp follow-up.
- **Property:** `prop_gap_multiples_strict` in `tests/browser_mouse.rs`, separately named, ignored, and compiled only with the opt-in `phase2` cargo feature (`phase2 = ["browser"]`) under R37. The normal browser gate does not compile or run it.
- **Observation supplied by orchestrator:** even the **UNGUARDED** path on official v159 has **4–7%** of coalesced-timestamp gaps more than **±1 ms** off whole multiples of **8 ms**. Unguarded off-grid counts were **27–44/675**; after R32 the guarded count was **34/675**, versus **143/675** before the fix.
- **Cause / scope:** the browser-side ms-granular move gate leaves residual gap jitter independent of the library's navigation guard. F-6's guarded-path cause is resolved; this remaining browser behavior is a distinct open finding.
- **Trial-merge observation supplied by orchestrator (R37):** the original R35 bar narrowly failed at **59/66 = 0.8939** on-grid. Off-grid gaps (**18, 26, 36, 54 ms**) followed pauses in slow start/end segments: on official v159, a move sent after a pause is delivered on the approximately **16.7 ms refresh tick**, not the **8 ms** clock. This post-pause behavior is part of F-8, not a regression of the library navigation guard.
- **Attribution investigation supplied by orchestrator (20 runs, 2,604 sends):** **96–97%** of eligible gaps were on-grid in aggregate; **87.7%** of off-grid gaps were introduced browser-side after an on-grid driver write. The driver contributes a small share through the blocking ACK. Late gaps cluster, so a per-move 90% bar fails some runs from sampling variance (one 77-gap move had 8 late gaps).
- **Phase 1 acceptance (U1/R38, superseding R35's 90% bar):** compute the per-move on-grid fraction only over interior coalesced-timestamp gaps **<= 2 × interval**; require **>=80%** of those gaps within ±1 ms of a positive whole interval multiple. This catches gross regressions (the pre-R32 defect measured **79%**). First and last frames remain exempt. Retain R37's **>=20 eligible gaps per generated case**; fewer fail explicitly as vacuous. Failure messages include the eligible count, interval, excluded post-pause gaps, and per-case fraction/counts. Companion `gap_grid_aggregate` draws **25 moves** from the same generator with fixed seeds, reuses the property's setup/measurement helper, and requires **>=95% pooled on-grid** over all eligible gaps; failures print per-move fractions and the pooled fraction. Both tests run in the normal `pbt-browser` tier.

**User decision U2 (superseding U1's per-move Phase 1 gate):** `prop_gap_multiples` keeps its **80% per-move floor** and is a known-failing Phase 2 item, excluded from `scripts/gate pbt-browser` via feature `phase2`. The observed fraction was **0.6481** on a slow sparse move: when same-pixel slots are skipped, the next send is not gated by the browser and lands off the **8 ms** grid (gaps **12/13/20 ms**). The pooled `gap_grid_aggregate` (**>=95%**) remains the Phase 1 timing gate and passes. Run the property explicitly with `cargo test --features phase2 --test browser_mouse prop_gap_multiples -- --ignored`.

- **Phase 2 candidates:** pipelined sends (**D20, Phase 2**) would remove the driver share; stamping coalesced samples on an exact interval clock would address the browser-side jitter, then permit validation of the strict per-gap property. These are follow-ups, not changes to library/browser code in Task 15.

```sh
CAMOUFOX_BIN=/home/om/.cache/camoufox/browsers/official/159.0-beta.43-manual/camoufox cargo test --features phase2 --test browser_mouse prop_gap_multiples_strict -- --ignored --exact --test-threads=1
```

The strict property is not the Phase 1 acceptance bar and can still fail after R32/R33. Under R37, `scripts/gate pbt-browser` uses only the `browser` feature and therefore cannot select the `phase2`-gated strict property, even with `--ignored`. Explicit `--features phase2` enables it for Phase 2 investigation.

## Triaged as test bugs

`sd_sample_intervals_within_clamp` once observed **25.000000000000114 ms** from subtraction of accumulated floating-point timestamps. This was a test precision bug, not a fourth finding. The already-landed `1e-9 ms` tolerance addresses it; the property remains enabled. Its tested input set and assertions are unchanged; ruling R12 moved the distance >= 1 precondition from an in-body `assume!` into the generator filter so shrink candidates respect it.

## Limitations

The Rust kinematics oracle reimplements SigmaDrift's own metric definitions, so `rust_kinematics_agree_with_reference` validates FFI marshalling and layout, not the metric semantics; a definitional issue shared by both would be invisible, and F-2's medians rely on those definitions.
