#![cfg(feature = "browser")]
mod browser_support;
use browser_support::{deadline, Fixture};
use camoufox::api::input::mouse::TargetBox;
#[cfg(feature = "phase2")]
use camoufox_pbt::gen::gap_move_eligible;
use camoufox_pbt::gen::{move_task, MoveTask, VIEWPORT};
use ephyra::{BoxGen, Gen, GenExt};
use serde_json::Value;

// Map the LongTiny partition into the viewport and explicitly reattach the
// source shrinker (map alone does not retain shrinking). Minimum target: 3x3.
fn viewport_task() -> BoxGen<MoveTask> {
    move_task()
        .map(|mut t| {
            t.target.w = t.target.w.max(3.0);
            t.target.h = t.target.h.max(3.0);
            t.target.x = t.target.x.clamp(0.0, VIEWPORT.0 - t.target.w);
            t.target.y = t.target.y.clamp(0.0, VIEWPORT.1 - t.target.h);
            t.start.0 = t.start.0.clamp(0.0, VIEWPORT.0 - 1.0);
            t.start.1 = t.start.1.clamp(0.0, VIEWPORT.1 - 1.0);
            t
        })
        .with_shrink(
            |t: &MoveTask, visit: &mut dyn FnMut(MoveTask) -> std::ops::ControlFlow<()>| {
                // Mapped 3x3 edge cases also need a shrink route even when
                // the original generator's partition rules reject a candidate.
                let center = t.target.center();
                let near = (center.0.round().min(1279.0), center.1.round().min(719.0));
                if t.distance() > (near.0 - center.0).hypot(near.1 - center.1) {
                    visit(MoveTask { start: near, ..*t })?;
                }
                if t.distance() >= 2.0 {
                    visit(MoveTask {
                        start: ((t.start.0 + center.0) / 2.0, (t.start.1 + center.1) / 2.0),
                        ..*t
                    })?;
                }
                move_task().shrink(t, &mut |candidate| {
                    let r = candidate.target;
                    if r.w >= 3.0
                        && r.h >= 3.0
                        && r.x >= 0.0
                        && r.y >= 0.0
                        && r.x + r.w <= VIEWPORT.0
                        && r.y + r.h <= VIEWPORT.1
                        && candidate.start.0 >= 0.0
                        && candidate.start.0 < VIEWPORT.0
                        && candidate.start.1 >= 0.0
                        && candidate.start.1 < VIEWPORT.1
                    {
                        visit(candidate)
                    } else {
                        std::ops::ControlFlow::Continue(())
                    }
                })
            },
        )
        .boxed()
}

fn run(t: MoveTask, click: bool, setup: bool) -> (Vec<Value>, f64) {
    let f = Fixture::launch();
    f.eval(&format!("document.querySelector('#input').remove(); Object.assign(document.querySelector('#target').style, {{left:'{}px',top:'{}px',width:'{}px',height:'{}px'}})", t.target.x,t.target.y,t.target.w,t.target.h));
    let mut h = f.humanizer(t.seed.get());
    if setup {
        h.click(
            &f.frame,
            None,
            TargetBox {
                x: t.start.0,
                y: t.start.1,
                w: 3.0,
                h: 3.0,
            },
            deadline(),
        )
        .unwrap();
        // Drain setup, retaining the Humanizer's acknowledged pointer state.
        f.events();
        f.eval("window.dispatchEvent(new Event('reset-recorder'))");
    }
    // Timing properties measure the FIRST move from the facade's origin, at
    // the declared interval, including navigation checks and reconciliation.
    // This avoids comparing a later, calibrated move to the old declaration.
    let target = TargetBox {
        x: t.target.x,
        y: t.target.y,
        w: t.target.w,
        h: t.target.h,
    };
    if click {
        h.click(&f.frame, Some("#target"), target, deadline())
            .unwrap();
    } else {
        h.hover(&f.frame, "#target", target, deadline()).unwrap();
    }
    (f.events(), f.interval())
}

fn moves(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|e| e["type"] == "pointermove")
        .collect()
}

#[ephyra::test(gen = viewport_task(), tests = 25)]
#[ignore]
fn prop_no_jump(t: MoveTask) {
    let (events, _) = run(t, false, true);
    let mut points = vec![t.start];
    for e in moves(&events) {
        let coalesced = e["coalesced"].as_array().unwrap();
        if coalesced.is_empty() {
            points.push((e["x"].as_f64().unwrap(), e["y"].as_f64().unwrap()));
        } else {
            points.extend(
                coalesced
                    .iter()
                    .map(|p| (p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap())),
            );
        }
    }
    let steps: Vec<_> = points
        .windows(2)
        .map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1))
        .collect();
    let distance = t.distance();
    assert!(
        steps.len() >= 3,
        "prop_no_jump requires at least 3 recorded pointer steps, got {} for distance {distance} px",
        steps.len()
    );
    if distance >= 100.0 {
        assert!(
            steps.len() >= 10,
            "prop_no_jump requires at least 10 recorded pointer steps for distance >= 100 px, got {} for distance {distance} px",
            steps.len()
        );
    }
    for (i, &s) in steps.iter().enumerate() {
        let before = i.checked_sub(1).map_or(0.0, |j| steps[j]);
        let after = steps.get(i + 1).copied().unwrap_or(0.0);
        assert!(
            s <= 3.0 * before.max(after).max(2.0),
            "R13 step {i}: {steps:?}"
        );
    }
}

#[ephyra::test(gen = viewport_task(), tests = 25)]
#[ignore]
fn prop_batching_bound(t: MoveTask) {
    let (events, interval) = run(t, false, false);
    let frames = moves(&events);
    assert!(
        frames.len() >= 3,
        "prop_batching_bound requires at least 3 recorded pointermove frames, got {}",
        frames.len()
    );
    let bound = (16.7 / interval).ceil() as u64 + 1;
    for frame in frames.iter().skip(1).take(frames.len().saturating_sub(2)) {
        assert!(
            frame["coalescedCount"].as_u64().unwrap() <= bound,
            "{frame}, bound {bound}"
        );
    }
}

#[derive(Debug)]
struct GapGrid {
    on_grid: usize,
    total: usize,
    #[cfg(feature = "phase2")]
    interval: f64,
    #[cfg(feature = "phase2")]
    excluded: Vec<f64>,
    #[cfg(feature = "phase2")]
    stamps: Vec<f64>,
}

impl GapGrid {
    fn fraction(&self) -> f64 {
        self.on_grid as f64 / self.total as f64
    }
}

// Shared first-move setup and R37 eligibility for both Phase 1 bars.
fn measure_gap_grid(t: MoveTask) -> GapGrid {
    let (events, interval) = run(t, false, false);
    let frames = moves(&events);
    let stamps: Vec<_> = frames
        .iter()
        .skip(1)
        .take(frames.len().saturating_sub(2))
        .flat_map(|e| e["coalesced"].as_array().unwrap())
        .map(|p| p["timeStamp"].as_f64().unwrap())
        .collect();
    let (eligible, _excluded): (Vec<_>, Vec<_>) = stamps
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .partition(|gap| *gap <= 2.0 * interval);
    let total = eligible.len();
    let on_grid = eligible
        .iter()
        .filter(|gap| {
            let multiple = (**gap / interval).round();
            multiple >= 1.0 && (**gap - multiple * interval).abs() <= 1.0
        })
        .count();
    GapGrid {
        on_grid,
        total,
        #[cfg(feature = "phase2")]
        interval,
        #[cfg(feature = "phase2")]
        excluded: _excluded,
        #[cfg(feature = "phase2")]
        stamps,
    }
}

// U1/R38: clustered browser jitter needs a loose per-move gross-regression
// guard, paired with a tighter pooled bar. R37 gap eligibility is unchanged.
// R45 filters generated moves (and shrink candidates), never skips in-body.
#[cfg(feature = "phase2")]
#[ephyra::test(gen = viewport_task().filter("distance >= 200 px", gap_move_eligible), tests = 25)]
#[ignore]
fn prop_gap_multiples(t: MoveTask) {
    let grid = measure_gap_grid(t);
    assert!(
        grid.total >= 20,
        "R37 vacuous timing case (unexpected after R45 >= 200 px generator filter): only {} interior gaps <= 2 * interval, required >= 20; interval {}, excluded post-pause gaps {:?}, stamps {:?}",
        grid.total, grid.interval, grid.excluded, grid.stamps
    );
    let fraction = grid.fraction();
    assert!(
        fraction >= 0.80,
        "R38 on-grid fraction {fraction:.4} ({}/{}), required >= 0.80; interval {}, excluded post-pause gaps {:?}, stamps {:?}",
        grid.on_grid, grid.total, grid.interval, grid.excluded, grid.stamps
    );
}

#[test]
#[ignore]
#[cfg(feature = "browser")]
fn gap_grid_aggregate() {
    let generator = viewport_task();
    let mut on_grid = 0;
    let mut total = 0;
    let mut fractions = Vec::new();
    for i in 0..25 {
        // Fixed independent source seeds and sizes: reproducible inputs, not
        // selected in response to measured browser timing.
        let mut source = ephyra::Source::new(0x5238_0000 + i as u64, i * 100 / 24);
        let task = source.draw(&generator);
        let grid = measure_gap_grid(task);
        on_grid += grid.on_grid;
        total += grid.total;
        fractions.push(format!(
            "move {i}: {:.4} ({}/{})",
            grid.fraction(),
            grid.on_grid,
            grid.total
        ));
    }
    let fraction = on_grid as f64 / total as f64;
    assert!(
        fraction >= 0.95,
        "R38 pooled on-grid fraction {fraction:.4} ({on_grid}/{total}), required >= 0.95; per-move fractions: {fractions:?}"
    );
}

/// Phase 2 target (R35 / F-8): every interior gap lies on the interval grid.
/// Official v159 still has browser-side jitter; not a Phase 1 acceptance bar.
/// Enable the `phase2` feature explicitly to compile this property (R37).
#[cfg(feature = "phase2")]
#[ephyra::test(gen = viewport_task(), tests = 25)]
#[ignore = "Phase 2 target: strict interval clock; official v159 has residual gap jitter (F-8)"]
fn prop_gap_multiples_strict(t: MoveTask) {
    let (events, interval) = run(t, false, false);
    let frames = moves(&events);
    let stamps: Vec<_> = frames
        .iter()
        .skip(1)
        .take(frames.len().saturating_sub(2))
        .flat_map(|e| e["coalesced"].as_array().unwrap())
        .map(|p| p["timeStamp"].as_f64().unwrap())
        .collect();
    for pair in stamps.windows(2) {
        let gap = pair[1] - pair[0];
        let multiple = (gap / interval).round();
        assert!(
            multiple >= 1.0 && (gap - multiple * interval).abs() <= 1.0,
            "gap {gap}, interval {interval}, stamps {stamps:?}"
        );
    }
}

#[ephyra::test(gen = viewport_task(), tests = 25)]
#[ignore]
fn prop_press_in_target(t: MoveTask) {
    let (events, _) = run(t, true, true);
    let presses: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "pointerdown")
        .collect();
    assert_eq!(presses.len(), 1);
    let down = presses[0];
    assert!(
        t.target.contains_pixel(
            down["x"].as_i64().unwrap() as i32,
            down["y"].as_i64().unwrap() as i32
        ),
        "{down}, {:?}",
        t.target
    );
    assert_eq!(
        events.iter().filter(|e| e["type"] == "pointerup").count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e["type"] == "click").count(), 1);
}
