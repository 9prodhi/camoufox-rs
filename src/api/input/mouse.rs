//! Humanized mouse approach and click primitives.

use super::pacing::{
    compress, resample, run_paced, to_moves, Clock, InputSink, Progress, Stop, SystemClock, Timed,
    TimedEvent,
};
use super::profile::HumanProfile;
use super::rng::SeededRng;
use super::sigmadrift::{generate, Point, COORD_LIMIT, MIN_TARGET_WIDTH};
use super::Interruption;
use crate::api::main_frame::MouseEventParams;
use crate::protocol::errors::ProtocolError;
use std::{
    num::NonZeroU64,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Current top-document viewport in CSS pixels.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
}

/// Last acknowledged pointer position, owned by the page's humanizer.
pub struct PointerState {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug)]
pub struct MoveOutcome {
    pub end: (i32, i32),
    pub compressed: bool,
    pub path_completed: f64,
}

#[derive(Debug)]
pub enum MouseError {
    Stopped {
        kind: Interruption,
        reason: String,
        progress: f64,
        last: Option<(i32, i32)>,
        compressed: bool,
    },
    // Constructed by Task 11 after its bounded re-aim sequence.
    Covered(String),
    // Constructed by Task 11 for setup and hit-test protocol failures.
    Protocol(ProtocolError),
    Invalid(String),
}

/// Choose a seeded integer point inside the target's margin where one fits.
/// Axes with no integer in the margin retain continuous sampling.
pub fn aim_point(target: &TargetBox, rng_seed: u64) -> (f64, f64) {
    let margin = 2.0_f64.min(target.w / 4.0).min(target.h / 4.0);
    let mut rng = SeededRng::new(rng_seed);
    let mut axis = |origin: f64, size: f64| {
        let lo = origin + margin;
        let hi = origin + size - margin;
        let first = lo.ceil();
        let last = hi.floor();
        let draw = rng.uniform();
        if first <= last {
            first + (draw * (last - first + 1.0)).floor()
        } else {
            let first = origin.ceil();
            let last = (origin + size).ceil() - 1.0;
            if first <= last {
                (origin + size / 2.0).round().clamp(first, last)
            } else {
                lo + (size - 2.0 * margin) * draw
            }
        }
    };
    (axis(target.x, target.w), axis(target.y, target.h))
}

/// Plan an unheld move ending on the aim pixel, at whole interval slots.
/// Invalid profiles, geometry, intervals and generator failures return `Invalid`.
#[cfg(test)]
pub(crate) fn plan_approach(
    from: &PointerState,
    to: (f64, f64),
    target: &TargetBox,
    profile: &HumanProfile,
    interval_ms: f64,
    seed: u64,
) -> Result<Vec<TimedEvent>, MouseError> {
    plan_approach_in_viewport(from, to, target, profile, interval_ms, seed, None)
}

fn plan_approach_in_viewport(
    from: &PointerState,
    to: (f64, f64),
    target: &TargetBox,
    profile: &HumanProfile,
    interval_ms: f64,
    seed: u64,
    viewport: Option<Viewport>,
) -> Result<Vec<TimedEvent>, MouseError> {
    profile
        .validate()
        .map_err(|error| MouseError::Invalid(error.to_string()))?;
    if !interval_ms.is_finite() || interval_ms <= 0.0 {
        return Err(MouseError::Invalid(
            "mouse interval must be finite and positive".into(),
        ));
    }
    if [from.x, from.y, to.0, to.1]
        .iter()
        .any(|v| !v.is_finite() || v.abs() > COORD_LIMIT)
    {
        return Err(MouseError::Invalid(
            "mouse coordinates must be finite and in [-1e6, 1e6]".into(),
        ));
    }
    if [target.x, target.y, target.w, target.h]
        .iter()
        .any(|v| !v.is_finite())
        || target.w < 0.0
        || target.h < 0.0
    {
        return Err(MouseError::Invalid(
            "target must be finite with nonnegative dimensions".into(),
        ));
    }
    let width = target.w.min(target.h).max(MIN_TARGET_WIDTH);
    // sd_config expects a validated profile and a width in the generator's range.
    if width > COORD_LIMIT {
        return Err(MouseError::Invalid(
            "target width exceeds the SigmaDrift limit".into(),
        ));
    }
    if viewport.is_some_and(|v| {
        !v.width.is_finite() || !v.height.is_finite() || v.width < 1. || v.height < 1.
    }) {
        return Err(MouseError::Invalid("invalid viewport dimensions".into()));
    }
    let clamp = |point| viewport.map_or(point, |v| clamp_to_viewport(point, v));
    let origin = clamp((from.x, from.y));
    let to = clamp(to);
    if origin == to {
        return Ok(Vec::new());
    }
    let sd_seed = NonZeroU64::new(SeededRng::new(seed).next_u64()).unwrap_or(NonZeroU64::MIN);
    let mut path = generate(origin, to, &profile.sd_config(width), sd_seed)
        .map_err(|error| MouseError::Invalid(format!("invalid mouse trajectory: {error:?}")))?;
    if path.len() < 2 || path.windows(2).any(|p| p[1].t <= p[0].t) {
        return Err(MouseError::Invalid(
            "mouse trajectory must have increasing timestamps".into(),
        ));
    }
    // Bound allocations from an arbitrarily small caller-supplied interval.
    const MAX_APPROACH_SAMPLES: usize = 1_000_000;
    let slots = ((path[path.len() - 1].t - path[0].t) / interval_ms).ceil();
    if !slots.is_finite() || slots >= MAX_APPROACH_SAMPLES as f64 {
        return Err(MouseError::Invalid(
            "mouse interval would produce too many samples".into(),
        ));
    }
    Ok(finish_approach(
        &mut path,
        origin,
        to,
        interval_ms,
        viewport,
    ))
}

fn finish_approach(
    path: &mut [Point],
    origin: (f64, f64),
    aim: (f64, f64),
    interval_ms: f64,
    viewport: Option<Viewport>,
) -> Vec<TimedEvent> {
    // Anchor the origin; distribute native endpoint error without a final snap.
    path[0].x = origin.0;
    path[0].y = origin.1;
    if let Some(viewport) = viewport {
        for point in path.iter_mut() {
            (point.x, point.y) = clamp_to_viewport((point.x, point.y), viewport);
        }
    }
    let aim = viewport.map_or(aim, |v| clamp_to_viewport(aim, v));
    correct_endpoint(path, aim);
    // The residual ramp also remains inside the same convex viewport.
    if let Some(viewport) = viewport {
        for point in path.iter_mut() {
            (point.x, point.y) = clamp_to_viewport((point.x, point.y), viewport);
        }
    }
    to_moves(&resample(path, interval_ms), 0)
}

fn clamp_to_viewport(point: (f64, f64), viewport: Viewport) -> (f64, f64) {
    (
        point.0.clamp(0., viewport.width - 1.),
        point.1.clamp(0., viewport.height - 1.),
    )
}

fn correct_endpoint(path: &mut [Point], aim: (f64, f64)) {
    let Some(native_end) = path.last().copied() else {
        return;
    };
    let count = path.len().div_ceil(10).max(3).min(path.len());
    let start = path.len() - count;
    let residual = (aim.0 - native_end.x, aim.1 - native_end.y);
    for (i, point) in path[start..].iter_mut().enumerate() {
        let weight = if count == 1 {
            1.0
        } else {
            i as f64 / (count - 1) as f64
        };
        point.x += residual.0 * weight;
        point.y += residual.1 * weight;
    }
    // Avoid a rounding residue at the exact requested endpoint.
    if let Some(last) = path.last_mut() {
        last.x = aim.0;
        last.y = aim.1;
    }
}

fn stopped(stop: Stop, count: usize) -> (MouseError, Progress) {
    let (kind, progress) = match stop {
        Stop::Dialog(error, progress) | Stop::Error(error, progress) => {
            (Interruption::Protocol(Box::new(error)), progress)
        }
        Stop::Deadline(progress) => (Interruption::Deadline, progress),
    };
    let reason = kind.to_string();
    (
        MouseError::Stopped {
            kind,
            reason,
            progress: if count == 0 {
                0.0
            } else {
                progress.sent as f64 / count as f64
            },
            last: progress.last_point,
            compressed: false,
        },
        progress,
    )
}

/// Execute an approach with the system clock, updating acknowledged pointer state.
// This public planner interface carries the complete action and budget parameters.
#[allow(clippy::too_many_arguments)]
pub fn move_to<S: InputSink>(
    sink: &S,
    ptr: &mut PointerState,
    to: (f64, f64),
    target: &TargetBox,
    profile: &HumanProfile,
    interval_ms: f64,
    deadline: Instant,
    seed: u64,
) -> Result<MoveOutcome, MouseError> {
    move_to_with_clock(
        sink,
        &SystemClock,
        ptr,
        to,
        target,
        profile,
        interval_ms,
        deadline,
        seed,
    )
}

/// Execute an approach with an injected clock for deterministic pacing tests.
// The shared action interface adds a clock for deterministic unit tests.
#[allow(clippy::too_many_arguments)]
pub(crate) fn move_to_with_clock<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    ptr: &mut PointerState,
    to: (f64, f64),
    target: &TargetBox,
    profile: &HumanProfile,
    interval_ms: f64,
    deadline: Instant,
    seed: u64,
) -> Result<MoveOutcome, MouseError> {
    if clock.now() >= deadline {
        return Err(stopped(Stop::Deadline(Progress::default()), 0).0);
    }
    let viewport = sink
        .viewport(deadline.saturating_duration_since(clock.now()))
        .map_err(MouseError::Protocol)?;
    let mut events =
        plan_approach_in_viewport(ptr, to, target, profile, interval_ms, seed, viewport)?;
    let budget_ms = deadline
        .saturating_duration_since(clock.now())
        .as_secs_f64()
        * 1000.0;
    let compressed = compress(&mut events, budget_ms);
    match run_paced(sink, clock, &events, deadline) {
        Ok(progress) => {
            if let Some((x, y)) = progress.last_point {
                ptr.x = f64::from(x);
                ptr.y = f64::from(y);
            }
            Ok(MoveOutcome {
                end: (ptr.x.floor() as i32, ptr.y.floor() as i32),
                compressed,
                path_completed: 1.0,
            })
        }
        Err(stop) => {
            let (mut error, progress) = stopped(stop, events.len());
            if let MouseError::Stopped {
                compressed: flag, ..
            } = &mut error
            {
                *flag = compressed;
            }
            if let Some((x, y)) = progress.last_point {
                ptr.x = f64::from(x);
                ptr.y = f64::from(y);
            }
            Err(error)
        }
    }
}

/// Press and release the left button at the exact requested pixel.
/// Settling, hit testing and a possible re-aim are the caller's responsibility.
pub fn press_release<S: InputSink>(
    sink: &S,
    at: (i32, i32),
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<(), MouseError> {
    press_release_with_clock(sink, &SystemClock, at, profile, deadline, seed)
}

/// Press and release with an injected clock for deterministic pacing tests.
pub(crate) fn press_release_with_clock<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    at: (i32, i32),
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<(), MouseError> {
    profile
        .validate()
        .map_err(|error| MouseError::Invalid(error.to_string()))?;
    let mut rng = SeededRng::new(seed);
    let hold = profile.click_hold.sample(&mut || rng.normal());
    let mut events: Vec<_> = [("mousedown", 1, 0.0), ("mouseup", 0, hold)]
        .into_iter()
        .map(|(kind, buttons, at_ms)| TimedEvent {
            at_ms,
            ev: Timed::Mouse(MouseEventParams {
                r#type: kind.into(),
                button: 0,
                buttons,
                x: at.0,
                y: at.1,
                modifiers: 0,
                click_count: Some(1),
            }),
        })
        .collect();
    let compressed = compress(
        &mut events,
        deadline
            .saturating_duration_since(clock.now())
            .as_secs_f64()
            * 1000.0,
    );
    match run_paced(sink, clock, &events, deadline) {
        Ok(_) => Ok(()),
        Err(stop) => {
            let (mut error, progress) = stopped(stop, events.len());
            if let MouseError::Stopped {
                compressed: flag, ..
            } = &mut error
            {
                *flag = compressed;
            }
            // An acknowledged down may leave the button held. As with Shift,
            // safe cleanup can overrun the action deadline by at most 250 ms.
            if progress.sent == 1
                && matches!(&error, MouseError::Stopped { kind, .. } if kind.safe_cleanup())
            {
                if let Timed::Mouse(up) = &events[1].ev {
                    let budget = deadline
                        .saturating_duration_since(clock.now())
                        .max(Duration::from_millis(250));
                    let _ = sink.cleanup_mouse(up.clone(), budget);
                }
            }
            Err(error)
        }
    }
}

/// Invoke the hit test in the isolated world with a JSON-encoded selector.
pub fn hit_test_expr(selector: &str, x: i32, y: i32) -> String {
    format!(
        "({HIT_TEST_JS})({}, {x}, {y})",
        serde_json::to_string(selector).expect("string JSON")
    )
}

/// JavaScript function `(selector, x, y) => boolean`; serialize selector as JSON.
// Task 11 uses this expression immediately before pressing.
pub const HIT_TEST_JS: &str = r#"(selector, x, y) => {
    const parts = [];
    let quote = null, square = 0, paren = 0, start = 0;
    const ws = c => c !== undefined && /[ \t\n\r\f]/.test(c);
    function trim(s) {
        let a = 0, b = s.length;
        while (ws(s[a])) ++a;
        while (b > a && ws(s[b-1])) {
            let escapes = 0;
            for (let i = b-2; i >= a && s[i] === '\\'; --i) ++escapes;
            if (escapes % 2) break;
            --b;
        }
        return s.slice(a,b);
    }
    for (let i = 0; i < selector.length; ++i) {
        const c = selector[i];
        if (quote === null && selector.slice(i,i+2) === '/*') {
            const end = selector.indexOf('*/', i+2);
            i = end < 0 ? selector.length : end+1;
            continue;
        }
        if (c === '\\') { ++i; continue; }
        if (quote !== null) { if (c === quote) quote = null; continue; }
        if (c === '"' || c === "'") quote = c;
        else if (c === '[') ++square;
        else if (c === ']') square = Math.max(0, square-1);
        else if (c === '(') ++paren;
        else if (c === ')') paren = Math.max(0, paren-1);
        else if (!square && !paren && selector.slice(i,i+3) === '>>>') {
            parts.push(trim(selector.slice(start,i)));
            i += 2; start = i+1;
        }
    }
    parts.push(parts.length ? trim(selector.slice(start)) : selector);
    if (parts.some(p => !p)) return false;
    function find(root, i) {
        if (i === parts.length-1) return root.querySelector(parts[i]);
        for (const host of root.querySelectorAll(parts[i])) {
            if (host.shadowRoot) {
                const el = find(host.shadowRoot, i+1);
                if (el) return el;
            }
        }
        return null;
    }
    const target = find(document, 0);
    if (!target) return false;
    let hit = document.elementFromPoint(x,y);
    while (hit && hit.shadowRoot) {
        const inner = hit.shadowRoot.elementFromPoint(x,y);
        if (!inner || inner === hit) break;
        hit = inner;
    }
    for (let node = hit; node; node = node.parentNode || node.host) {
        if (node === target) return true;
    }
    return false;
}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::input::pacing::{Clock, InputSink, Timed, TimedEvent};
    use crate::api::input::profile::{HumanProfile, LogNormalMs};
    use crate::api::main_frame::{KeyEventParams, MouseEventParams, WheelEventParams};
    use crate::protocol::errors::{ProtocolError, ProtocolErrorKind};
    use std::{cell::Cell, cell::RefCell, time::Duration, time::Instant};

    struct FakeClock {
        now: Cell<Instant>,
    }
    impl FakeClock {
        fn new() -> Self {
            Self {
                now: Cell::new(Instant::now()),
            }
        }
    }
    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }
        fn sleep_until(&self, t: Instant) {
            self.now.set(self.now().max(t));
        }
    }
    struct FakeSink<'a> {
        clock: &'a FakeClock,
        attempts: RefCell<Vec<(Instant, Duration, MouseEventParams)>>,
        fail_at: Option<(usize, ProtocolErrorKind)>,
    }
    impl<'a> FakeSink<'a> {
        fn new(clock: &'a FakeClock) -> Self {
            Self {
                clock,
                attempts: RefCell::new(Vec::new()),
                fail_at: None,
            }
        }
    }
    impl InputSink for FakeSink<'_> {
        fn viewport(&self, _: Duration) -> Result<Option<Viewport>, ProtocolError> {
            Ok(None)
        }
        fn mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError> {
            let mut attempts = self.attempts.borrow_mut();
            let index = attempts.len();
            attempts.push((self.clock.now(), budget, p));
            if let Some((fail_at, kind)) = self.fail_at {
                if index == fail_at {
                    return Err(ProtocolError::new(
                        kind,
                        None,
                        "navigation interrupted input",
                    ));
                }
            }
            Ok(())
        }
        fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!()
        }
        fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!()
        }
        fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
            unreachable!()
        }
        fn evaluate(&self, _: &str, _: Duration) -> Result<serde_json::Value, ProtocolError> {
            unreachable!()
        }
    }
    fn target() -> TargetBox {
        TargetBox {
            x: 600.0,
            y: 300.0,
            w: 20.0,
            h: 20.0,
        }
    }
    fn pixels(events: &[TimedEvent]) -> Vec<(i32, i32)> {
        events
            .iter()
            .map(|event| {
                let Timed::Mouse(p) = &event.ev else {
                    panic!("expected mouse move")
                };
                assert_eq!(p.r#type, "mousemove");
                assert_eq!(p.buttons, 0);
                (p.x, p.y)
            })
            .collect()
    }
    #[test]
    fn acknowledged_down_is_released_after_timeout() {
        let clock = FakeClock::new();
        let mut sink = FakeSink::new(&clock);
        sink.fail_at = Some((1, ProtocolErrorKind::Timeout));
        let error = press_release_with_clock(
            &sink,
            &clock,
            (10, 20),
            &HumanProfile::default(),
            clock.now() + Duration::from_secs(1),
            42,
        )
        .unwrap_err();
        assert!(matches!(error, MouseError::Stopped { .. }));
        let attempts = sink.attempts.borrow();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[2].2.r#type, "mouseup");
    }

    #[test]
    fn narrow_fractional_box_uses_its_only_integer() {
        let b = TargetBox {
            x: 10.1,
            y: 10.1,
            w: 1.0,
            h: 1.0,
        };
        for seed in 0..100 {
            assert_eq!(aim_point(&b, seed), (11.0, 11.0));
        }
    }

    #[test]
    fn viewport_clips_path_dipping_below_bottom_before_resampling() {
        let mut path = [
            Point {
                x: 10.,
                y: 710.,
                t: 0.,
            },
            Point {
                x: 20.,
                y: 740.,
                t: 8.,
            },
            Point {
                x: 30.,
                y: 750.,
                t: 16.,
            },
            Point {
                x: 40.,
                y: 715.,
                t: 24.,
            },
        ];
        let events = finish_approach(
            &mut path,
            (10., 710.),
            (40., 715.),
            4.,
            Some(Viewport {
                width: 1280.,
                height: 720.,
            }),
        );
        let points: Vec<_> = events
            .iter()
            .map(|event| {
                let Timed::Mouse(p) = &event.ev else {
                    panic!("mouse event")
                };
                (p.x, p.y)
            })
            .collect();
        assert!(
            points
                .iter()
                .all(|&(x, y)| (0..1280).contains(&x) && (0..720).contains(&y)),
            "{points:?}"
        );
        assert_eq!(points[2], (20, 719));
        assert_eq!(points.last(), Some(&(40, 715)));
    }
    #[test]
    fn endpoint_residual_ramps_over_tail() {
        let mut path: Vec<_> = (0..30)
            .map(|i| Point {
                x: i as f64,
                y: 0.0,
                t: i as f64 * 8.0,
            })
            .collect();
        correct_endpoint(&mut path, (59.0, 60.0));
        assert_eq!((path[26].x, path[26].y), (26.0, 0.0));
        assert_eq!((path[27].x, path[27].y), (27.0, 0.0));
        assert_eq!((path[28].x, path[28].y), (43.0, 30.0));
        assert_eq!((path[29].x, path[29].y), (59.0, 60.0));
        for (i, point) in path.iter().enumerate() {
            assert_eq!(point.t, i as f64 * 8.0);
        }
    }

    #[test]
    fn endpoint_tail_rounds_up_to_ten_percent() {
        let mut path: Vec<_> = (0..31)
            .map(|i| Point {
                x: i as f64,
                y: 0.0,
                t: i as f64 * 8.0,
            })
            .collect();
        correct_endpoint(&mut path, (60.0, 60.0));
        for (i, x, y) in [
            (26, 26.0, 0.0),
            (27, 27.0, 0.0),
            (28, 38.0, 20.0),
            (29, 49.0, 40.0),
            (30, 60.0, 60.0),
        ] {
            assert!(
                (path[i].x - x).abs() < 1e-12 && (path[i].y - y).abs() < 1e-12,
                "point {i}: {:?}",
                path[i]
            );
        }
        for (i, point) in path.iter().enumerate() {
            assert_eq!(point.t, i as f64 * 8.0);
        }
    }

    #[test]
    fn zero_seed_is_valid_and_repeatable() {
        let a = plan_approach(
            &PointerState { x: 5.0, y: 5.0 },
            (610.75, 310.25),
            &target(),
            &HumanProfile::default(),
            8.0,
            0,
        )
        .unwrap();
        let b = plan_approach(
            &PointerState { x: 5.0, y: 5.0 },
            (610.75, 310.25),
            &target(),
            &HumanProfile::default(),
            8.0,
            0,
        )
        .unwrap();
        assert!(!a.is_empty());
        assert_eq!(pixels(&a), pixels(&b));
        assert_eq!(
            a.iter().map(|e| e.at_ms).collect::<Vec<_>>(),
            b.iter().map(|e| e.at_ms).collect::<Vec<_>>()
        );
    }

    #[test]
    fn invalid_inputs_return_invalid() {
        let from = PointerState { x: 5.0, y: 5.0 };
        let to = (610.75, 310.25);
        let profile = HumanProfile::default();
        for interval in [0.0, -8.0, f64::NAN, f64::INFINITY, f64::MIN_POSITIVE] {
            assert!(
                matches!(
                    plan_approach(&from, to, &target(), &profile, interval, 0),
                    Err(MouseError::Invalid(_))
                ),
                "interval {interval}"
            );
        }
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1_000_001.0] {
            for (from, to) in [
                (PointerState { x: bad, y: 5.0 }, to),
                (PointerState { x: 5.0, y: bad }, to),
                (PointerState { x: 5.0, y: 5.0 }, (bad, 310.25)),
                (PointerState { x: 5.0, y: 5.0 }, (610.75, bad)),
            ] {
                assert!(matches!(
                    plan_approach(&from, to, &target(), &profile, 8.0, 0),
                    Err(MouseError::Invalid(_))
                ));
            }
        }
        for bad in [
            TargetBox {
                x: f64::NAN,
                ..target()
            },
            TargetBox {
                y: f64::INFINITY,
                ..target()
            },
            TargetBox {
                w: f64::INFINITY,
                ..target()
            },
            TargetBox {
                h: f64::NAN,
                ..target()
            },
            TargetBox {
                w: -1.0,
                ..target()
            },
            TargetBox {
                h: -1.0,
                ..target()
            },
            TargetBox {
                w: 1_000_001.0,
                h: 1_000_001.0,
                ..target()
            },
        ] {
            assert!(
                matches!(
                    plan_approach(&from, to, &bad, &profile, 8.0, 0),
                    Err(MouseError::Invalid(_))
                ),
                "target {bad:?}"
            );
        }
        let invalid_profile = HumanProfile {
            fitts_b_ms: -1.0,
            ..profile
        };
        assert!(matches!(
            plan_approach(&from, to, &target(), &invalid_profile, 8.0, 0),
            Err(MouseError::Invalid(_))
        ));
        assert!(
            matches!(
                plan_approach(&from, (5.0, 5.0), &target(), &invalid_profile, 8.0, 0),
                Err(MouseError::Invalid(_))
            ),
            "zero distance must still validate caller input"
        );
    }

    #[test]
    fn invalid_actions_send_nothing() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock);
        let mut ptr = PointerState { x: 5.0, y: 5.0 };
        let deadline = clock.now() + Duration::from_secs(1);
        let invalid = HumanProfile {
            click_hold: LogNormalMs {
                median: f64::NAN,
                sigma: 0.3,
            },
            ..HumanProfile::default()
        };
        assert!(matches!(
            move_to_with_clock(
                &sink,
                &clock,
                &mut ptr,
                (10.0, 10.0),
                &target(),
                &invalid,
                8.0,
                deadline,
                0
            ),
            Err(MouseError::Invalid(_))
        ));
        assert!(matches!(
            press_release_with_clock(&sink, &clock, (5, 5), &invalid, deadline, 0),
            Err(MouseError::Invalid(_))
        ));
        assert!(sink.attempts.borrow().is_empty());
        assert_eq!((ptr.x, ptr.y), (5.0, 5.0));
    }

    #[test]
    fn derived_seed_preserves_native_approach_before_tail() {
        let profile = HumanProfile::default();
        let native = generate(
            (5.0, 5.0),
            (610.75, 310.25),
            &profile.sd_config(20.0),
            NonZeroU64::new(0xe220_a839_7b1d_cdaf).unwrap(),
        )
        .unwrap();
        let expected = to_moves(&resample(&native, 8.0), 0);
        let actual = plan_approach(
            &PointerState { x: 5.0, y: 5.0 },
            (610.75, 310.25),
            &target(),
            &profile,
            8.0,
            0,
        )
        .unwrap();
        let before_tail = native.last().unwrap().t * 0.8;
        let interior = |events: &[TimedEvent]| {
            events
                .iter()
                .filter_map(|e| {
                    let Timed::Mouse(p) = &e.ev else {
                        panic!("expected mouse")
                    };
                    (e.at_ms >= 16.0 && e.at_ms < before_tail).then_some((e.at_ms, p.x, p.y))
                })
                .collect::<Vec<_>>()
        };
        assert!(!interior(&expected).is_empty());
        assert_eq!(interior(&actual), interior(&expected));
    }

    #[test]
    fn click_hold_uses_shared_seeded_normal() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(&clock);
        let profile = HumanProfile::default();
        let mut rng = crate::api::input::rng::SeededRng::new(0);
        let hold_ms = profile.click_hold.sample(&mut || rng.normal());
        press_release_with_clock(
            &sink,
            &clock,
            (5, 5),
            &profile,
            start + Duration::from_secs(5),
            0,
        )
        .unwrap();
        assert_eq!(
            sink.attempts.borrow()[1].0.duration_since(start),
            Duration::from_secs_f64(hold_ms / 1000.0)
        );
    }

    #[test]
    fn aim_point_inside_tiny_target() {
        let target = TargetBox {
            x: 10.0,
            y: 20.0,
            w: 3.0,
            h: 3.0,
        };
        let mut xs = std::collections::BTreeSet::new();
        let mut ys = std::collections::BTreeSet::new();
        for seed in 0..10_000 {
            let (x, y) = aim_point(&target, seed);
            assert!((10.0..13.0).contains(&x), "seed {seed}: {x}");
            assert!((20.0..23.0).contains(&y), "seed {seed}: {y}");
            assert!((10.75..=12.25).contains(&x.floor()), "seed {seed}: {x}");
            assert!((20.75..=22.25).contains(&y.floor()), "seed {seed}: {y}");
            assert_eq!((x, y), (x.floor(), y.floor()), "integer point, seed {seed}");
            xs.insert(x as i32);
            ys.insert(y as i32);
        }
        assert!(
            xs.len() > 1 && ys.len() > 1,
            "both axes must choose more than one point"
        );
        assert_eq!(aim_point(&target, 42), aim_point(&target, 42));
    }
    #[test]
    fn aim_pixel_inside_fractional_tiny_target() {
        for (x, y) in [(10.1, 20.1), (10.9, 20.9)] {
            let target = TargetBox {
                x,
                y,
                w: 3.0,
                h: 3.0,
            };
            // Both axes have an integer point inside the 0.75 px margin.
            let (lo_x, hi_x) = (x + 0.75, x + 2.25);
            let (lo_y, hi_y) = (y + 0.75, y + 2.25);
            for seed in 0..10_000 {
                let (ax, ay) = aim_point(&target, seed);
                let (px, py) = (ax.floor(), ay.floor());
                assert!(
                    lo_x <= px && px <= hi_x,
                    "seed {seed}, target {target:?}: aim x {ax}, press x {px}"
                );
                assert!(
                    lo_y <= py && py <= hi_y,
                    "seed {seed}, target {target:?}: aim y {ay}, press y {py}"
                );
                assert!(x <= px && px < x + target.w);
                assert!(y <= py && py < y + target.h);
                assert_eq!((ax, ay), (px, py), "integer point, seed {seed}");
            }
        }
    }

    #[test]
    fn aim_point_preserves_continuous_axis_without_integer() {
        let target = TargetBox {
            x: 10.1,
            y: 20.1,
            w: 3.0,
            h: 0.2,
        };
        for seed in 0..100 {
            let (x, y) = aim_point(&target, seed);
            assert_eq!(x, x.floor(), "x has integer points in its margin");
            assert!((11.0..=13.0).contains(&x));
            assert!((20.15..20.25).contains(&y), "seed {seed}: {y}");
        }
    }

    #[test]
    fn zero_distance_presses_in_place() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock);
        let mut ptr = PointerState { x: 5.0, y: 5.0 };
        let profile = HumanProfile::default();
        let deadline = clock.now() + Duration::from_secs(5);
        assert!(
            plan_approach(&ptr, (5.0, 5.0), &target(), &profile, 8.0, 42)
                .unwrap()
                .is_empty()
        );
        let outcome = move_to_with_clock(
            &sink,
            &clock,
            &mut ptr,
            (5.0, 5.0),
            &target(),
            &profile,
            8.0,
            deadline,
            42,
        )
        .unwrap();
        assert_eq!(outcome.end, (5, 5));
        assert_eq!(outcome.path_completed, 1.0);
        assert!(!outcome.compressed);
        assert!(sink.attempts.borrow().is_empty());
        press_release_with_clock(&sink, &clock, (5, 5), &profile, deadline, 42).unwrap();
        let attempts = sink.attempts.borrow();
        assert_eq!(attempts.len(), 2);
        for (_, _, event) in attempts.iter() {
            assert_eq!((event.x, event.y), (5, 5));
        }
    }
    #[test]
    fn approach_ends_on_aim_pixel() {
        for seed in 1..=1000 {
            let events = plan_approach(
                &PointerState { x: 5.0, y: 5.0 },
                (610.75, 310.25),
                &target(),
                &HumanProfile::default(),
                8.0,
                seed,
            )
            .unwrap();
            let points = pixels(&events);
            assert_eq!(points.first(), Some(&(5, 5)), "seed {seed}");
            assert_eq!(points.last(), Some(&(610, 310)), "seed {seed}");
            for pair in events.windows(2) {
                let ticks = (pair[1].at_ms - pair[0].at_ms) / 8.0;
                assert!(ticks >= 1.0 && (ticks - ticks.round()).abs() < 1e-9);
            }
        }
    }
    fn locally_continuous(points: &[(i32, i32)]) -> bool {
        let steps: Vec<_> = points
            .windows(2)
            .map(|p| {
                (f64::from(p[1].0) - f64::from(p[0].0)).hypot(f64::from(p[1].1) - f64::from(p[0].1))
            })
            .collect();
        steps.iter().enumerate().all(|(i, step)| {
            let before = i.checked_sub(1).map_or(0.0, |j| steps[j]);
            let after = steps.get(i + 1).copied().unwrap_or(0.0);
            *step <= 3.0 * before.max(after).max(2.0)
        })
    }

    #[test]
    fn synthetic_teleport_fails_local_continuity() {
        let continuous = [(0, 0), (2, 0), (4, 0), (6, 0), (8, 0)];
        assert!(locally_continuous(&continuous));
        assert!(locally_continuous(&[(0, 0), (6, 0)]));
        assert!(!locally_continuous(&[(0, 0), (7, 0)]));
        assert!(!locally_continuous(&[(0, 0), (375, 0)]));
        let teleport = [(0, 0), (2, 0), (377, 0), (379, 0), (381, 0)];
        assert!(
            !locally_continuous(&teleport),
            "an injected 375 px step must be rejected"
        );
    }

    #[test]
    fn approach_no_isolated_jump() {
        for seed in 1..=1000 {
            let events = plan_approach(
                &PointerState { x: 5.0, y: 5.0 },
                (610.75, 310.25),
                &target(),
                &HumanProfile::default(),
                8.0,
                seed,
            )
            .unwrap();
            assert!(locally_continuous(&pixels(&events)), "seed {seed}");
        }
    }
    #[test]
    fn tiny_width_is_clamped_before_sd_config() {
        let target = TargetBox {
            x: 5.0,
            y: 5.0,
            w: 0.1,
            h: 0.2,
        };
        let events = plan_approach(
            &PointerState { x: 0.0, y: 0.0 },
            (5.05, 5.1),
            &target,
            &HumanProfile::default(),
            8.0,
            42,
        )
        .unwrap();
        assert_eq!(pixels(&events).last(), Some(&(5, 5)));
    }
    #[test]
    fn stops_on_navigation_reports_progress() {
        let clock = FakeClock::new();
        let sink = FakeSink {
            fail_at: Some((10, ProtocolErrorKind::FrameDetached)),
            ..FakeSink::new(&clock)
        };
        let mut ptr = PointerState { x: 5.0, y: 5.0 };
        let profile = HumanProfile::default();
        let events = plan_approach(&ptr, (610.75, 310.25), &target(), &profile, 8.0, 42).unwrap();
        let expected_last = pixels(&events)[9];
        let error = move_to_with_clock(
            &sink,
            &clock,
            &mut ptr,
            (610.75, 310.25),
            &target(),
            &profile,
            8.0,
            clock.now() + Duration::from_secs(10),
            42,
        )
        .unwrap_err();
        let MouseError::Stopped {
            reason,
            progress,
            last,
            ..
        } = error
        else {
            panic!("expected stopped: {error:?}")
        };
        assert!(reason.contains("navigation interrupted input"));
        assert!((progress - 10.0 / events.len() as f64).abs() < 1e-12);
        assert_eq!(last, Some(expected_last));
        assert_eq!(
            (ptr.x, ptr.y),
            (f64::from(expected_last.0), f64::from(expected_last.1))
        );
        assert_eq!(sink.attempts.borrow().len(), 11);
    }
    #[test]
    fn move_compresses_to_remaining_budget() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(&clock);
        let mut ptr = PointerState { x: 5.0, y: 5.0 };
        let outcome = move_to_with_clock(
            &sink,
            &clock,
            &mut ptr,
            (610.75, 310.25),
            &target(),
            &HumanProfile::default(),
            8.0,
            start + Duration::from_millis(10),
            42,
        )
        .unwrap();
        assert!(outcome.compressed);
        assert_eq!(outcome.end, (610, 310));
        assert_eq!(outcome.path_completed, 1.0);
        assert_eq!((ptr.x, ptr.y), (610.0, 310.0));
        assert!(clock.now() <= start + Duration::from_millis(8));
        for (at, budget, _) in sink.attempts.borrow().iter() {
            assert_eq!(
                *budget,
                (start + Duration::from_millis(10)).duration_since(*at)
            );
        }
    }
    #[test]
    fn expired_move_sends_nothing_and_keeps_pointer() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock);
        let mut ptr = PointerState { x: 5.0, y: 5.0 };
        let error = move_to_with_clock(
            &sink,
            &clock,
            &mut ptr,
            (610.75, 310.25),
            &target(),
            &HumanProfile::default(),
            8.0,
            clock.now(),
            42,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            MouseError::Stopped {
                progress: 0.0,
                last: None,
                ..
            }
        ));
        assert_eq!((ptr.x, ptr.y), (5.0, 5.0));
        assert!(sink.attempts.borrow().is_empty());
    }
    #[test]
    fn press_release_obeys_click_hold_and_exact_pixel() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(&clock);
        let profile = HumanProfile {
            click_hold: LogNormalMs {
                median: 95.0,
                sigma: 0.0,
            },
            ..HumanProfile::default()
        };
        press_release_with_clock(
            &sink,
            &clock,
            (-3, 7),
            &profile,
            start + Duration::from_secs(1),
            42,
        )
        .unwrap();
        let attempts = sink.attempts.borrow();
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0].0, start);
        assert_eq!(attempts[1].0, start + Duration::from_millis(95));
        for (i, (_, _, p)) in attempts.iter().enumerate() {
            assert_eq!(p.r#type, if i == 0 { "mousedown" } else { "mouseup" });
            assert_eq!(p.buttons, if i == 0 { 1 } else { 0 });
            assert_eq!(p.button, 0);
            assert_eq!(p.click_count, Some(1));
            assert_eq!((p.x, p.y), (-3, 7));
        }
    }
    #[test]
    fn press_stops_on_dialog_without_release() {
        let clock = FakeClock::new();
        let sink = FakeSink {
            fail_at: Some((0, ProtocolErrorKind::DialogOpened)),
            ..FakeSink::new(&clock)
        };
        let error = press_release_with_clock(
            &sink,
            &clock,
            (5, 5),
            &HumanProfile::default(),
            clock.now() + Duration::from_secs(1),
            42,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            MouseError::Stopped {
                progress: 0.0,
                last: None,
                ..
            }
        ));
        assert_eq!(sink.attempts.borrow().len(), 1);
    }
}
