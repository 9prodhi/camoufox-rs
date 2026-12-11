//! Wheel-notch scrolling with a bounded programmatic fallback.

use super::pacing::{Clock, InputSink, SystemClock};
use super::profile::HumanProfile;
use super::rng::SeededRng;
use crate::api::selectors::{js_query, selector_exception, SelectorScope};
use crate::api::WheelEventParams;
use crate::protocol::errors::ProtocolError;
use serde_json::Value;
use std::time::{Duration, Instant};

pub(crate) const NOTCH_PX: f64 = 100.0;
pub(crate) const NO_PROGRESS_NOTCHES: u32 = 3;
pub(crate) const BUDGET_FRACTION: f64 = 0.5;

/// The destination of a humanized scroll.
#[derive(Debug, Clone)]
pub enum ScrollGoal {
    IntoView { selector: String },
    Bottom,
}

/// Acknowledged wheel notches and whether programmatic scrolling was needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollOutcome {
    pub notches: u32,
    pub fallback: bool,
}

/// Scroll at the supplied viewport coordinates within the action deadline.
///
/// Samples gaps using `seed`. Falls back after three unproductive notches or
/// half the initial remaining budget. The caller places the pointer over the
/// intended scroll region before calling this function.
pub fn scroll<S: InputSink>(
    sink: &S,
    at: (i32, i32),
    goal: &ScrollGoal,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<ScrollOutcome, ProtocolError> {
    scroll_with_clock(sink, &SystemClock, at, goal, profile, deadline, seed)
}

pub(crate) fn scroll_with_clock<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    at: (i32, i32),
    goal: &ScrollGoal,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<ScrollOutcome, ProtocolError> {
    let start = clock.now();
    let wheel_deadline = start
        + deadline
            .saturating_duration_since(start)
            .mul_f64(BUDGET_FRACTION);
    let _scope = SelectorScope::enter();
    let (measure_js, fallback_js) = expressions(goal);
    let mut rng = SeededRng::new(seed);
    let mut current = measure(sink, clock, &measure_js, goal, deadline)?;
    let mut stalled = 0;
    let mut notches = 0;

    loop {
        if current.distance == 0.0 {
            return Ok(ScrollOutcome {
                notches,
                fallback: false,
            });
        }
        if current.needs_fallback || stalled >= NO_PROGRESS_NOTCHES || clock.now() >= wheel_deadline
        {
            evaluate(sink, clock, &fallback_js, deadline).map_err(|mut error| {
                let mut data = error
                    .data
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .filter(Value::is_object)
                    .unwrap_or_else(|| serde_json::json!({}));
                if error.kind == crate::protocol::errors::ProtocolErrorKind::DialogOpened {
                    data = serde_json::json!({"dialog": data});
                }
                data["scroll_fallback"] = Value::Bool(true);
                error.data = Some(data.to_string());
                error
            })?;
            return Ok(ScrollOutcome {
                notches,
                fallback: true,
            });
        }

        sink.wheel(
            WheelEventParams {
                x: at.0,
                y: at.1,
                delta_x: 0.0,
                delta_y: NOTCH_PX * current.distance.signum(),
                delta_z: 0.0,
                modifiers: 0,
            },
            remaining(clock, deadline)?,
        )?;
        notches += 1;

        let gap_ms = profile.wheel_gap.sample(&mut || rng.normal());
        let gap = Duration::try_from_secs_f64(gap_ms / 1000.0).map_err(|_| {
            ProtocolError::response_msg("Page.dispatchWheelEvent", "invalid wheel gap")
        })?;
        let now = clock.now();
        // A long sampled gap must leave the fallback's half of the budget intact.
        clock.sleep_until(now + gap.min(wheel_deadline.saturating_duration_since(now)));
        let next = measure(sink, clock, &measure_js, goal, deadline)?;
        let no_progress = match goal {
            ScrollGoal::IntoView { .. } => current.distance.abs() - next.distance.abs() < 1.0,
            ScrollGoal::Bottom => next.scroll_y == current.scroll_y,
        };
        stalled = if no_progress { stalled + 1 } else { 0 };
        current = next;
    }
}

fn remaining<C: Clock>(clock: &C, deadline: Instant) -> Result<Duration, ProtocolError> {
    let budget = deadline.saturating_duration_since(clock.now());
    if budget.is_zero() {
        Err(ProtocolError::timeout_msg(
            "Page.dispatchWheelEvent",
            "scroll deadline exhausted",
        ))
    } else {
        Ok(budget)
    }
}

fn evaluate<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    expression: &str,
    deadline: Instant,
) -> Result<Value, ProtocolError> {
    let raw = sink.evaluate(expression, remaining(clock, deadline)?)?;
    if let Some(exception) = raw.get("exceptionDetails") {
        return Err(selector_exception(exception));
    }
    Ok(raw
        .pointer("/result/value")
        .or_else(|| raw.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}

#[derive(serde::Deserialize)]
struct Measurement {
    #[serde(default, rename = "needsFallback")]
    needs_fallback: bool,
    distance: f64,
    #[serde(rename = "scrollY")]
    scroll_y: f64,
}

fn measure<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    expression: &str,
    goal: &ScrollGoal,
    deadline: Instant,
) -> Result<Measurement, ProtocolError> {
    let value = evaluate(sink, clock, expression, deadline)?;
    if value.is_null() {
        if let ScrollGoal::IntoView { selector } = goal {
            return Err(ProtocolError::response_msg(
                "Runtime.evaluate",
                format!("selector not found: {selector}"),
            ));
        }
    }
    let measurement: Measurement = serde_json::from_value(value).map_err(|error| {
        ProtocolError::response_msg(
            "Runtime.evaluate",
            format!("invalid scroll geometry: {error}"),
        )
    })?;
    if !measurement.distance.is_finite() || !measurement.scroll_y.is_finite() {
        return Err(ProtocolError::response_msg(
            "Runtime.evaluate",
            "non-finite scroll geometry",
        ));
    }
    Ok(measurement)
}

/// Visible wheel region, only when vertical wheel input can help. Horizontal
/// and non-wheel scrollports go directly to the bounded, reported fallback.
pub(crate) fn scroll_region<S: InputSink>(
    sink: &S,
    goal: &ScrollGoal,
    deadline: Instant,
) -> Result<Option<super::mouse::TargetBox>, ProtocolError> {
    let (expression, _) = expressions(goal);
    let geometry = measure(sink, &SystemClock, &expression, goal, deadline)?;
    if geometry.distance == 0.0 || geometry.needs_fallback {
        return Ok(None);
    }
    let query = match goal {
        ScrollGoal::IntoView { selector } => js_query(selector),
        ScrollGoal::Bottom => "null".into(),
    };
    let expression = format!("(() => {{
        const el={query};
        let region=null;
        for(let p=el && (el.parentElement || el.getRootNode().host);p;p=p.parentElement || p.getRootNode().host) {{
            if(p===document.scrollingElement) continue;
            const cs=getComputedStyle(p);
            if(['auto','scroll','overlay'].includes(cs.overflowY) && p.scrollHeight>p.clientHeight) {{ region=p;break; }}
        }}
        let l=0,t=0,r=innerWidth,b=innerHeight;
        for(let p=region;p;p=p.parentElement || p.getRootNode().host) {{
            if(p===document.scrollingElement) continue;
            const cs=getComputedStyle(p),box=p.getBoundingClientRect();
            const sx=box.width/(p.offsetWidth||box.width||1),sy=box.height/(p.offsetHeight||box.height||1);
            if(p===region || cs.overflowX!=='visible') {{l=Math.max(l,box.left+p.clientLeft*sx);r=Math.min(r,box.left+(p.clientLeft+p.clientWidth)*sx);}}
            if(p===region || cs.overflowY!=='visible') {{t=Math.max(t,box.top+p.clientTop*sy);b=Math.min(b,box.top+(p.clientTop+p.clientHeight)*sy);}}
        }}
        if(r<=l || b<=t) return null;
        return {{x:l,y:t,w:r-l,h:b-t}};
    }})()");
    let raw = evaluate(sink, &SystemClock, &expression, deadline)?;
    if raw.is_null() {
        return Ok(None);
    }
    let n = |key| {
        raw[key]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| ProtocolError::response_msg("humanize", "invalid scroll region"))
    };
    Ok(Some(super::mouse::TargetBox {
        x: n("x")?,
        y: n("y")?,
        w: n("w")?,
        h: n("h")?,
    }))
}

fn expressions(goal: &ScrollGoal) -> (String, String) {
    match goal {
        ScrollGoal::IntoView { selector } => {
            // js_query encodes every selector with serde_json::to_string, and
            // preserves the library's shadow-root selector semantics.
            let query = js_query(selector);
            let missing =
                serde_json::to_string(&format!("selector not found: {selector}")).unwrap();
            (
                format!(
                    "(() => {{ const el = {query}; if (!el) return null; \
                const r = el.getBoundingClientRect(); \
                let distance = r.height > innerHeight \
                    ? (r.bottom <= 0 ? r.top : (r.top >= innerHeight ? r.bottom - innerHeight : 0)) \
                    : (r.top < 0 ? r.top : (r.bottom > innerHeight ? r.bottom - innerHeight : 0)); \
                let needsFallback = r.right <= 0 || r.left >= innerWidth; \
                for (let p = el.parentElement || el.getRootNode().host; p; p = p.parentElement || p.getRootNode().host) {{ \
                    if (p === document.scrollingElement) continue; \
                    const cs = getComputedStyle(p), b = p.getBoundingClientRect(); \
                    const sx = b.width / (p.offsetWidth || b.width), sy = b.height / (p.offsetHeight || b.height); \
                    const left = b.left + p.clientLeft*sx, top = b.top + p.clientTop*sy; \
                    const right = left + p.clientWidth*sx, bottom = top + p.clientHeight*sy; \
                    if (cs.overflowX !== 'visible' && (r.left < left || r.right > right)) needsFallback = true; \
                    if (cs.overflowY !== 'visible') {{ \
                        const delta = r.top < top ? r.top-top : Math.max(0,r.bottom-bottom); \
                        if (delta !== 0) {{ distance = delta; if (!['auto','scroll','overlay'].includes(cs.overflowY)) needsFallback = true; }} \
                    }} \
                }} \
                if (needsFallback && distance === 0) distance = 1; \
                return {{distance, needsFallback, scrollY: window.scrollY}}; }})()"
                ),
                format!(
                    "(() => {{ const el = {query}; if (!el) throw new Error({missing}); \
                el.scrollIntoView({{block: \"center\", inline: \"center\", behavior: \"instant\"}}); }})()"
                ),
            )
        }
        ScrollGoal::Bottom => (
            "(() => { const y = window.scrollY; \
                const bottom = Math.max(0, document.documentElement.scrollHeight - innerHeight); \
                return {distance: Math.max(0, bottom - y), scrollY: y}; })()"
                .into(),
            "window.scrollTo(0, document.documentElement.scrollHeight)".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::input::profile::LogNormalMs;
    use crate::api::{KeyEventParams, MouseEventParams, WheelEventParams};
    use crate::protocol::errors::ProtocolErrorKind;
    use serde_json::{json, Value};
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::time::Duration;

    struct FakeClock {
        now: Cell<Instant>,
        sleeps: RefCell<Vec<Instant>>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                now: Cell::new(Instant::now()),
                sleeps: RefCell::new(Vec::new()),
            }
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }

        fn sleep_until(&self, t: Instant) {
            self.sleeps.borrow_mut().push(t);
            self.now.set(self.now.get().max(t));
        }
    }

    struct FakeSink<'a> {
        clock: &'a FakeClock,
        geometry: RefCell<VecDeque<Value>>,
        wheels: RefCell<Vec<(Instant, Duration, WheelEventParams)>>,
        evaluations: RefCell<Vec<(Instant, Duration, String)>>,
        wheel_error: Option<ProtocolErrorKind>,
        fallback_reply: Value,
        latency: Duration,
    }

    impl<'a> FakeSink<'a> {
        fn new(clock: &'a FakeClock, geometry: impl IntoIterator<Item = Value>) -> Self {
            Self {
                clock,
                geometry: RefCell::new(geometry.into_iter().collect()),
                wheels: RefCell::new(Vec::new()),
                evaluations: RefCell::new(Vec::new()),
                wheel_error: None,
                fallback_reply: json!({"result": {"type": "undefined"}}),
                latency: Duration::ZERO,
            }
        }

        fn acknowledge(&self, budget: Duration) -> Result<(), ProtocolError> {
            assert!(!budget.is_zero());
            self.clock
                .now
                .set(self.clock.now() + self.latency.min(budget));
            if self.latency >= budget {
                return Err(ProtocolError::timeout_msg("fake", "budget exhausted"));
            }
            Ok(())
        }

        fn fallbacks(&self) -> Vec<String> {
            self.evaluations
                .borrow()
                .iter()
                .filter(|(_, _, expr)| {
                    expr.contains("scrollIntoView(") || expr.contains("window.scrollTo(")
                })
                .map(|(_, _, expr)| expr.clone())
                .collect()
        }
    }

    impl InputSink for FakeSink<'_> {
        fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!("wheel scrolling does not dispatch mouse events")
        }

        fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!("wheel scrolling does not dispatch keys")
        }

        fn wheel(&self, p: WheelEventParams, budget: Duration) -> Result<(), ProtocolError> {
            self.wheels.borrow_mut().push((self.clock.now(), budget, p));
            if let Some(kind) = self.wheel_error {
                return Err(ProtocolError::new(kind, None, "wheel interrupted"));
            }
            self.acknowledge(budget)
        }

        fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
            unreachable!("wheel scrolling does not insert text")
        }

        fn evaluate(&self, expr: &str, budget: Duration) -> Result<Value, ProtocolError> {
            self.evaluations
                .borrow_mut()
                .push((self.clock.now(), budget, expr.into()));
            self.acknowledge(budget)?;
            if expr.contains("scrollIntoView(") || expr.contains("window.scrollTo(") {
                Ok(self.fallback_reply.clone())
            } else {
                Ok(self
                    .geometry
                    .borrow_mut()
                    .pop_front()
                    .expect("unexpected measurement"))
            }
        }
    }

    fn distance(distance: f64) -> Value {
        json!({"result": {"value": {"distance": distance, "scrollY": 0.0}}})
    }

    fn bottom(scroll_y: f64, max_scroll_y: f64) -> Value {
        json!({"result": {"value": {
            "distance": (max_scroll_y - scroll_y).max(0.0), "scrollY": scroll_y
        }}})
    }

    fn target() -> ScrollGoal {
        ScrollGoal::IntoView {
            selector: "#target".into(),
        }
    }

    fn profile(gap_ms: f64) -> HumanProfile {
        HumanProfile {
            wheel_gap: LogNormalMs {
                median: gap_ms,
                sigma: 0.0,
            },
            ..HumanProfile::default()
        }
    }

    fn run(sink: &FakeSink<'_>, clock: &FakeClock, goal: &ScrollGoal) -> ScrollOutcome {
        scroll_with_clock(
            sink,
            clock,
            (31, 47),
            goal,
            &profile(10.0),
            clock.now() + Duration::from_secs(1),
            42,
        )
        .unwrap()
    }

    #[test]
    fn reaches_target_by_notches() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(
            &clock,
            [450.0, 350.0, 250.0, 150.0, 50.0, 0.0].map(distance),
        );
        assert_eq!(
            run(&sink, &clock, &target()),
            ScrollOutcome {
                notches: 5,
                fallback: false
            }
        );
        assert_eq!(sink.wheels.borrow().len(), 5);
        assert!(sink.fallbacks().is_empty());
        assert_eq!(clock.now() - start, Duration::from_millis(50));
        assert!(sink.geometry.borrow().is_empty());
    }

    #[test]
    fn no_progress_falls_back_after_three() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock, [450.0, 449.5, 449.25, 449.0].map(distance));
        assert_eq!(
            run(&sink, &clock, &target()),
            ScrollOutcome {
                notches: 3,
                fallback: true
            }
        );
        assert_eq!(sink.wheels.borrow().len(), 3);
        assert_eq!(sink.fallbacks().len(), 1);
        assert!(sink.fallbacks()[0].contains(
            "scrollIntoView({block: \"center\", inline: \"center\", behavior: \"instant\"})"
        ));
    }

    #[test]
    fn half_budget_falls_back() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(&clock, [450.0, 350.0, 250.0].map(distance));
        let outcome = scroll_with_clock(
            &sink,
            &clock,
            (31, 47),
            &target(),
            &profile(50.0),
            start + Duration::from_millis(200),
            42,
        )
        .unwrap();
        assert_eq!(
            outcome,
            ScrollOutcome {
                notches: 2,
                fallback: true
            }
        );
        assert_eq!(clock.now() - start, Duration::from_millis(100));
        assert_eq!(sink.fallbacks().len(), 1);
    }

    #[test]
    fn long_gap_reserves_half_the_budget_for_fallback() {
        let clock = FakeClock::new();
        let start = clock.now();
        let sink = FakeSink::new(&clock, [450.0, 350.0].map(distance));
        let outcome = scroll_with_clock(
            &sink,
            &clock,
            (31, 47),
            &target(),
            &profile(500.0),
            start + Duration::from_millis(200),
            42,
        )
        .unwrap();
        assert_eq!(
            outcome,
            ScrollOutcome {
                notches: 1,
                fallback: true
            }
        );
        assert_eq!(clock.now() - start, Duration::from_millis(100));
    }

    #[test]
    fn bottom_stops_when_scrolly_stalls() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(
            &clock,
            [0.0, 100.0, 100.0, 100.0, 100.0].map(|y| bottom(y, 1000.0)),
        );
        assert_eq!(
            run(&sink, &clock, &ScrollGoal::Bottom),
            ScrollOutcome {
                notches: 4,
                fallback: true
            }
        );
        assert_eq!(sink.wheels.borrow().len(), 4);
        assert_eq!(
            sink.fallbacks(),
            ["window.scrollTo(0, document.documentElement.scrollHeight)"]
        );
    }

    #[test]
    fn notch_delta_is_100px() {
        for (initial, delta) in [(50.0, 100.0), (-50.0, -100.0)] {
            let clock = FakeClock::new();
            let sink = FakeSink::new(&clock, [initial, 0.0].map(distance));
            assert_eq!(run(&sink, &clock, &target()).notches, 1);
            let wheels = sink.wheels.borrow();
            assert_eq!(wheels.len(), 1);
            let p = &wheels[0].2;
            assert_eq!((p.x, p.y), (31, 47));
            assert_eq!(
                (p.delta_x, p.delta_y, p.delta_z, p.modifiers),
                (0.0, delta, 0.0, 0)
            );
        }
    }

    #[test]
    fn progress_resets_the_stall_counter() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(
            &clock,
            [450.0, 450.0, 450.0, 350.0, 350.0, 350.0, 350.0].map(distance),
        );
        assert_eq!(
            run(&sink, &clock, &target()),
            ScrollOutcome {
                notches: 6,
                fallback: true
            }
        );
    }

    #[test]
    fn bottom_uses_scrolly_even_if_document_height_changes() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(
            &clock,
            [
                bottom(0.0, 1000.0),
                bottom(0.0, 900.0),
                bottom(0.0, 800.0),
                bottom(0.0, 700.0),
            ],
        );
        assert_eq!(
            run(&sink, &clock, &ScrollGoal::Bottom),
            ScrollOutcome {
                notches: 3,
                fallback: true
            }
        );
    }

    #[test]
    fn bottom_accepts_subpixel_progress_and_stops_at_bottom() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock, [0.0, 0.25, 0.5, 0.75, 1.0].map(|y| bottom(y, 1.0)));
        assert_eq!(
            run(&sink, &clock, &ScrollGoal::Bottom),
            ScrollOutcome {
                notches: 4,
                fallback: false
            }
        );
        assert!(sink.fallbacks().is_empty());
    }

    #[test]
    fn completed_goals_send_no_notches() {
        for goal in [target(), ScrollGoal::Bottom] {
            let clock = FakeClock::new();
            let sink = FakeSink::new(&clock, [distance(0.0)]);
            assert_eq!(
                run(&sink, &clock, &goal),
                ScrollOutcome {
                    notches: 0,
                    fallback: false
                }
            );
            assert!(sink.wheels.borrow().is_empty());
            assert!(clock.sleeps.borrow().is_empty());
            assert!(sink.fallbacks().is_empty());
        }
    }

    #[test]
    fn every_operation_gets_only_the_remaining_budget() {
        let clock = FakeClock::new();
        let deadline = clock.now() + Duration::from_secs(1);
        let mut sink = FakeSink::new(&clock, [450.0; 4].map(distance));
        sink.latency = Duration::from_millis(2);
        assert!(run(&sink, &clock, &target()).fallback);
        for (at, budget, _) in sink.evaluations.borrow().iter() {
            assert_eq!(*budget, deadline - *at);
        }
        for (at, budget, _) in sink.wheels.borrow().iter() {
            assert_eq!(*budget, deadline - *at);
        }
    }

    #[test]
    fn expired_deadline_sends_nothing() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(&clock, []);
        let error = scroll_with_clock(
            &sink,
            &clock,
            (31, 47),
            &target(),
            &profile(10.0),
            clock.now(),
            42,
        )
        .unwrap_err();
        assert_eq!(error.kind, ProtocolErrorKind::Timeout);
        assert!(sink.evaluations.borrow().is_empty());
        assert!(sink.wheels.borrow().is_empty());
    }

    #[test]
    fn interrupted_wheel_stops_without_fallback() {
        for kind in [
            ProtocolErrorKind::DialogOpened,
            ProtocolErrorKind::Closed,
            ProtocolErrorKind::Response,
        ] {
            let clock = FakeClock::new();
            let mut sink = FakeSink::new(&clock, [distance(450.0)]);
            sink.wheel_error = Some(kind);
            let error = scroll_with_clock(
                &sink,
                &clock,
                (31, 47),
                &target(),
                &profile(10.0),
                clock.now() + Duration::from_secs(1),
                42,
            )
            .unwrap_err();
            assert_eq!(error.kind, kind);
            assert_eq!(sink.wheels.borrow().len(), 1);
            assert!(sink.fallbacks().is_empty());
            assert!(clock.sleeps.borrow().is_empty());
        }
    }

    #[test]
    fn evaluation_exceptions_and_missing_targets_are_errors() {
        for (reply, kind) in [
            (
                json!({"exceptionDetails": {"text": "target disappeared"}}),
                ProtocolErrorKind::ScriptException,
            ),
            (
                json!({"result": {"value": null}}),
                ProtocolErrorKind::Response,
            ),
            (
                json!({"result": {"value": {"distance": "bad", "scrollY": 0}}}),
                ProtocolErrorKind::Response,
            ),
        ] {
            let clock = FakeClock::new();
            let sink = FakeSink::new(&clock, [reply]);
            let error = scroll_with_clock(
                &sink,
                &clock,
                (31, 47),
                &target(),
                &profile(10.0),
                clock.now() + Duration::from_secs(1),
                42,
            )
            .unwrap_err();
            assert_eq!(error.kind, kind);
            assert!(sink.wheels.borrow().is_empty());
            assert!(sink.fallbacks().is_empty());
        }
    }

    #[test]
    fn fallback_exception_is_not_reported_as_success() {
        let clock = FakeClock::new();
        let mut sink = FakeSink::new(&clock, [450.0; 4].map(distance));
        sink.fallback_reply = json!({"exceptionDetails": {"text": "fallback failed"}});
        let error = scroll_with_clock(
            &sink,
            &clock,
            (31, 47),
            &target(),
            &profile(10.0),
            clock.now() + Duration::from_secs(1),
            42,
        )
        .unwrap_err();
        assert_eq!(error.kind, ProtocolErrorKind::ScriptException);
        assert_eq!(sink.fallbacks().len(), 1);
    }

    #[test]
    fn wheel_gaps_are_seeded_samples() {
        let gaps = |seed| {
            let clock = FakeClock::new();
            let start = clock.now();
            let sink = FakeSink::new(
                &clock,
                [450.0, 350.0, 250.0, 150.0, 50.0, 0.0].map(distance),
            );
            assert!(
                !scroll_with_clock(
                    &sink,
                    &clock,
                    (31, 47),
                    &target(),
                    &HumanProfile::default(),
                    start + Duration::from_secs(10),
                    seed
                )
                .unwrap()
                .fallback
            );
            let sleeps = sink.clock.sleeps.borrow();
            let mut previous = start;
            sleeps
                .iter()
                .map(|&t| {
                    let gap = t - previous;
                    previous = t;
                    gap
                })
                .collect::<Vec<_>>()
        };
        let a = gaps(42);
        assert_eq!(a.len(), 5);
        assert_eq!(a, gaps(42));
        assert_ne!(a, gaps(7));
        assert!(a.windows(2).any(|pair| pair[0] != pair[1]));
    }
}
