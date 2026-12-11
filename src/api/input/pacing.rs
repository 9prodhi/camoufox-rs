//! Resampling and deadline-based dispatch for humanized input.

use super::sigmadrift::Point;
use crate::api::main_frame::{KeyEventParams, MainFrame, MouseEventParams, WheelEventParams};
use crate::protocol::errors::{ProtocolError, ProtocolErrorKind};
use std::time::{Duration, Instant};

/// Dispatch input and evaluate page expressions within the remaining action budget.
pub trait InputSink {
    fn mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn wheel(&self, p: WheelEventParams, budget: Duration) -> Result<(), ProtocolError>;
    fn insert_text(&self, text: &str, budget: Duration) -> Result<(), ProtocolError>;
    fn evaluate(&self, expr: &str, budget: Duration) -> Result<serde_json::Value, ProtocolError>;
    /// Capture the initial execution context before action setup. Native sinks
    /// return an adapter whose evaluations never retry in a new document.
    fn bind_action(&self) -> Result<Option<Box<dyn InputSink + '_>>, ProtocolError> {
        Ok(None)
    }
    /// Native lifecycle binding in the isolated default world.
    fn document_binding(&self, _budget: Duration) -> Result<Option<String>, ProtocolError> {
        Ok(None)
    }
    /// CSS viewport bounds for pointer planning; pure planner test sinks may
    /// explicitly return None when they have no document.
    fn viewport(&self, budget: Duration) -> Result<Option<super::mouse::Viewport>, ProtocolError> {
        let value = super::humanizer::value(
            self.evaluate("[window.innerWidth, window.innerHeight]", budget)?,
        )?;
        let dimension = |i| {
            value
                .get(i)
                .and_then(serde_json::Value::as_f64)
                .filter(|n| n.is_finite() && *n >= 1.)
                .ok_or_else(|| {
                    ProtocolError::response_msg("humanize", "invalid viewport dimensions")
                })
        };
        Ok(Some(super::mouse::Viewport {
            width: dimension(0)?,
            height: dimension(1)?,
        }))
    }
    /// Native sinks can push document invalidation without fencing move delivery.
    fn watch_document(
        &self,
        _token: serde_json::Value,
        _budget: Duration,
    ) -> Result<Option<super::document::DocumentWatch>, ProtocolError> {
        Ok(None)
    }
    /// Best-effort held-input cleanup may use a separate, bounded grace budget.
    fn cleanup_mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError> {
        self.mouse(p, budget)
    }
    fn cleanup_key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError> {
        self.key(p, budget)
    }
    fn cleanup_evaluate(
        &self,
        expr: &str,
        budget: Duration,
    ) -> Result<serde_json::Value, ProtocolError> {
        self.evaluate(expr, budget)
    }
    /// Frame adapters can translate viewport coordinates for selector geometry.
    fn target_box(
        &self,
        selector: &str,
        budget: Duration,
    ) -> Result<super::mouse::TargetBox, ProtocolError> {
        let query = crate::api::selectors::js_query(selector);
        let expr=format!("(() => {{const el={query};if(!el)return null;const r=el.getBoundingClientRect();return {{x:r.x,y:r.y,w:r.width,h:r.height}};}})()");
        let raw = super::humanizer::value(self.evaluate(&expr, budget)?)?;
        let n = |k| {
            raw.get(k)
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| {
                    ProtocolError::response_msg(
                        "humanize",
                        format!("selector not found: {selector}"),
                    )
                })
        };
        Ok(super::mouse::TargetBox {
            x: n("x")?,
            y: n("y")?,
            w: n("w")?,
            h: n("h")?,
        })
    }
    fn hit_test(
        &self,
        selector: &str,
        x: i32,
        y: i32,
        budget: Duration,
    ) -> Result<bool, ProtocolError> {
        Ok(super::humanizer::value(
            self.evaluate(&super::mouse::hit_test_expr(selector, x, y), budget)?,
        )? == true)
    }
}

impl InputSink for MainFrame {
    fn bind_action(&self) -> Result<Option<Box<dyn InputSink + '_>>, ProtocolError> {
        Ok(Some(Box::new(PinnedFrameSink::new(self, None)?)))
    }
    fn document_binding(&self, budget: Duration) -> Result<Option<String>, ProtocolError> {
        self.humanize_binding_name(budget).map(Some)
    }
    fn watch_document(
        &self,
        token: serde_json::Value,
        budget: Duration,
    ) -> Result<Option<super::document::DocumentWatch>, ProtocolError> {
        self.humanize_document_watch(None, token, budget).map(Some)
    }
    fn mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError> {
        self.dispatch_mouse_event_with_timeout(p, budget)
    }

    fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError> {
        self.dispatch_key_event_with_timeout(p, budget)
    }

    fn wheel(&self, p: WheelEventParams, budget: Duration) -> Result<(), ProtocolError> {
        self.dispatch_wheel_event_with_timeout(p, budget)
    }

    fn insert_text(&self, text: &str, budget: Duration) -> Result<(), ProtocolError> {
        self.insert_text_with_timeout(text, budget)
    }

    fn evaluate(&self, expr: &str, budget: Duration) -> Result<serde_json::Value, ProtocolError> {
        MainFrame::evaluate(self, expr, budget)
    }
}

/// Document-bound native evaluator. Dispatch checks are local, so mouse move
/// coalescing is preserved; evaluations always address the captured context.
pub(crate) struct PinnedFrameSink<'a> {
    frame: &'a MainFrame,
    frame_id: String,
    context: String,
}
impl<'a> PinnedFrameSink<'a> {
    pub(crate) fn new(frame: &'a MainFrame, frame_id: Option<&str>) -> Result<Self, ProtocolError> {
        let frame_id = frame_id
            .map(str::to_owned)
            .unwrap_or_else(|| frame.frame_id());
        let context = frame.humanize_context(&frame_id)?;
        Ok(Self {
            frame,
            frame_id,
            context,
        })
    }
    fn check(&self) -> Result<(), ProtocolError> {
        self.frame
            .check_humanize_context(&self.frame_id, &self.context)
    }
}
impl InputSink for PinnedFrameSink<'_> {
    fn document_binding(&self, b: Duration) -> Result<Option<String>, ProtocolError> {
        self.check()?;
        self.frame.humanize_binding_name(b).map(Some)
    }
    fn watch_document(
        &self,
        t: serde_json::Value,
        b: Duration,
    ) -> Result<Option<super::document::DocumentWatch>, ProtocolError> {
        self.check()?;
        self.frame
            .humanize_document_watch(Some(&self.frame_id), t, b)
            .map(Some)
    }
    fn mouse(&self, p: MouseEventParams, b: Duration) -> Result<(), ProtocolError> {
        self.check()?;
        self.frame.mouse(p, b)
    }
    fn key(&self, p: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        self.check()?;
        self.frame.key(p, b)
    }
    fn wheel(&self, p: WheelEventParams, b: Duration) -> Result<(), ProtocolError> {
        self.check()?;
        self.frame.wheel(p, b)
    }
    fn insert_text(&self, t: &str, b: Duration) -> Result<(), ProtocolError> {
        self.check()?;
        InputSink::insert_text(self.frame, t, b)
    }
    fn evaluate(&self, e: &str, b: Duration) -> Result<serde_json::Value, ProtocolError> {
        self.frame
            .humanize_evaluate(&self.frame_id, &self.context, e, b)
    }
}

pub(crate) trait Clock {
    fn now(&self) -> Instant;
    fn sleep_until(&self, t: Instant);
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, t: Instant) {
        std::thread::sleep(t.saturating_duration_since(self.now()));
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Timed {
    Pause,
    Mouse(MouseEventParams),
    Key(KeyEventParams),
    #[allow(dead_code)] // Wheel timing is handled by the feedback-driven scroll planner.
    Wheel(WheelEventParams),
    Text(String),
}

#[derive(Debug, Clone)]
pub(crate) struct TimedEvent {
    pub at_ms: f64,
    pub ev: Timed,
}

/// Interpolate on a clock starting at zero, holding the endpoint at the last slot.
/// The path has ordered timestamps and the interval is positive and finite.
pub(crate) fn resample(path: &[Point], interval_ms: f64) -> Vec<Point> {
    let Some(first) = path.first() else {
        return Vec::new();
    };
    let last = path.last().unwrap();
    let duration = last.t - first.t;
    let steps = (duration / interval_ms).ceil() as usize;
    let mut samples = Vec::with_capacity(steps + 1);
    let mut segment = 0;
    for k in 0..=steps {
        let t = k as f64 * interval_ms;
        let (x, y) = if k == 0 {
            (first.x, first.y)
        } else if t >= duration {
            (last.x, last.y)
        } else {
            let path_t = first.t + t;
            while segment + 1 < path.len() && path[segment + 1].t <= path_t {
                segment += 1;
            }
            let left = path[segment];
            let right = path[segment + 1];
            let fraction = (path_t - left.t) / (right.t - left.t);
            (
                left.x + fraction * (right.x - left.x),
                left.y + fraction * (right.y - left.y),
            )
        };
        samples.push(Point { x, y, t });
    }
    samples
}

/// Drop consecutive equal pixels without shifting any surviving time slots.
pub(crate) fn to_moves(points: &[Point], buttons: u32) -> Vec<TimedEvent> {
    let mut moves = Vec::with_capacity(points.len());
    let mut previous = None;
    for point in points {
        let pixel = (point.x.floor() as i32, point.y.floor() as i32);
        if previous == Some(pixel) {
            continue;
        }
        previous = Some(pixel);
        moves.push(TimedEvent {
            at_ms: point.t,
            ev: Timed::Mouse(MouseEventParams {
                r#type: "mousemove".into(),
                button: 0,
                buttons,
                x: pixel.0,
                y: pixel.1,
                modifiers: 0,
                click_count: None,
            }),
        });
    }
    moves
}

/// Scale a timeline uniformly when it exceeds eighty percent of its budget.
pub(crate) fn compress(events: &mut [TimedEvent], budget_ms: f64) -> bool {
    let Some(last) = events.last() else {
        return false;
    };
    let target_ms = 0.8 * budget_ms;
    if last.at_ms <= target_ms {
        return false;
    }
    let scale = target_ms / last.at_ms;
    for event in events {
        event.at_ms *= scale;
    }
    true
}

#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub sent: usize,
    pub last_point: Option<(i32, i32)>,
}

#[derive(Debug)]
pub(crate) enum Stop {
    Dialog(ProtocolError, Progress),
    Error(ProtocolError, Progress),
    Deadline(Progress),
}

/// Await each acknowledgment, reporting only successful sends and pointer positions.
// The shared Stop interface carries the original error and progress by value.
#[allow(clippy::result_large_err)]
pub(crate) fn run_paced<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    events: &[TimedEvent],
    deadline: Instant,
) -> Result<Progress, Stop> {
    let start = clock.now();
    let mut progress = Progress::default();
    for event in events {
        let scheduled = start + Duration::from_secs_f64(event.at_ms / 1000.0);
        // R1: reject a slot beyond the deadline before sleeping toward it.
        if scheduled > deadline || clock.now() >= deadline {
            return Err(Stop::Deadline(progress));
        }
        clock.sleep_until(scheduled);
        let now = clock.now();
        if now >= deadline {
            return Err(Stop::Deadline(progress));
        }
        let budget = deadline.duration_since(now);
        let result = match &event.ev {
            Timed::Pause => Ok(()),
            Timed::Mouse(p) => sink.mouse(p.clone(), budget),
            Timed::Key(p) => sink.key(p.clone(), budget),
            Timed::Wheel(p) => sink.wheel(p.clone(), budget),
            Timed::Text(text) => sink.insert_text(text, budget),
        };
        if let Err(error) = result {
            return Err(if error.kind == ProtocolErrorKind::DialogOpened {
                Stop::Dialog(error, progress)
            } else {
                Stop::Error(error, progress)
            });
        }
        progress.sent += 1;
        if let Timed::Mouse(p) = &event.ev {
            progress.last_point = Some((p.x, p.y));
        }
    }
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::input::sigmadrift::{generate, SdConfig};
    use crate::protocol::errors::ProtocolErrorKind;
    use std::{cell::Cell, cell::RefCell, num::NonZeroU64};

    struct FakeClock {
        now: Cell<Instant>,
        jitter: Duration,
        sleeps: RefCell<Vec<Instant>>,
    }

    impl FakeClock {
        fn new(jitter: Duration) -> Self {
            Self {
                now: Cell::new(Instant::now()),
                jitter,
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
            self.now.set(self.now.get().max(t) + self.jitter);
        }
    }

    struct FakeSink<'a> {
        clock: &'a FakeClock,
        attempts: RefCell<Vec<(Instant, Duration, Timed)>>,
        fail_at: Option<(usize, ProtocolErrorKind)>,
        latency: Duration,
    }

    impl<'a> FakeSink<'a> {
        fn new(clock: &'a FakeClock) -> Self {
            Self {
                clock,
                attempts: RefCell::new(Vec::new()),
                fail_at: None,
                latency: Duration::ZERO,
            }
        }

        fn dispatch(&self, ev: Timed, budget: Duration) -> Result<(), ProtocolError> {
            let mut attempts = self.attempts.borrow_mut();
            let index = attempts.len();
            attempts.push((self.clock.now(), budget, ev));
            if let Some((fail_at, kind)) = self.fail_at {
                if index == fail_at {
                    return Err(ProtocolError::new(kind, None, "input interrupted"));
                }
            }
            self.clock
                .now
                .set(self.clock.now() + self.latency.min(budget));
            if self.latency >= budget {
                return Err(ProtocolError::new(
                    ProtocolErrorKind::Timeout,
                    None,
                    "budget exhausted",
                ));
            }
            Ok(())
        }
    }

    impl InputSink for FakeSink<'_> {
        fn mouse(&self, p: MouseEventParams, budget: Duration) -> Result<(), ProtocolError> {
            self.dispatch(Timed::Mouse(p), budget)
        }

        fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError> {
            self.dispatch(Timed::Key(p), budget)
        }

        fn wheel(&self, p: WheelEventParams, budget: Duration) -> Result<(), ProtocolError> {
            self.dispatch(Timed::Wheel(p), budget)
        }

        fn insert_text(&self, text: &str, budget: Duration) -> Result<(), ProtocolError> {
            self.dispatch(Timed::Text(text.into()), budget)
        }

        fn evaluate(
            &self,
            _expr: &str,
            _budget: Duration,
        ) -> Result<serde_json::Value, ProtocolError> {
            unreachable!("the scheduler does not evaluate expressions")
        }
    }

    fn mouse(x: i32, y: i32) -> Timed {
        Timed::Mouse(MouseEventParams {
            r#type: "mousemove".into(),
            button: 0,
            buttons: 0,
            x,
            y,
            modifiers: 0,
            click_count: None,
        })
    }

    fn timeline(count: usize) -> Vec<TimedEvent> {
        (0..count)
            .map(|i| TimedEvent {
                at_ms: i as f64 * 8.0,
                ev: mouse(i as i32, 0),
            })
            .collect()
    }

    #[test]
    fn resample_gaps_are_exact_interval() {
        let path = generate(
            (10.0, 20.0),
            (500.0, 300.0),
            &SdConfig::default(),
            NonZeroU64::new(42).unwrap(),
        )
        .unwrap();
        let samples = resample(&path, 8.0);
        assert!(samples.len() >= 2);
        for pair in samples.windows(2) {
            assert!((pair[1].t - pair[0].t - 8.0).abs() < 1e-9);
        }
        let first = samples.first().unwrap();
        let last = samples.last().unwrap();
        assert_eq!((first.x, first.y), (path[0].x, path[0].y));
        let endpoint = path.last().unwrap();
        assert_eq!((last.x, last.y), (endpoint.x, endpoint.y));
        assert_eq!(first.t, 0.0);
        assert_eq!(last.t, (endpoint.t / 8.0).ceil() * 8.0);
    }

    #[test]
    fn resample_interpolates_and_holds_endpoint() {
        let path = [
            Point {
                x: 0.0,
                y: 4.0,
                t: 0.0,
            },
            Point {
                x: 4.0,
                y: 8.0,
                t: 4.0,
            },
            Point {
                x: 16.0,
                y: 14.0,
                t: 10.0,
            },
        ];
        assert_eq!(
            resample(&path, 8.0),
            vec![
                Point {
                    x: 0.0,
                    y: 4.0,
                    t: 0.0
                },
                Point {
                    x: 12.0,
                    y: 12.0,
                    t: 8.0
                },
                Point {
                    x: 16.0,
                    y: 14.0,
                    t: 16.0
                },
            ]
        );
    }

    #[test]
    fn resample_shifts_nonzero_start_time() {
        let path = [
            Point {
                x: 0.0,
                y: 0.0,
                t: 100.0,
            },
            Point {
                x: 10.0,
                y: 20.0,
                t: 110.0,
            },
        ];
        assert_eq!(
            resample(&path, 8.0),
            vec![
                Point {
                    x: 0.0,
                    y: 0.0,
                    t: 0.0
                },
                Point {
                    x: 8.0,
                    y: 16.0,
                    t: 8.0
                },
                Point {
                    x: 10.0,
                    y: 20.0,
                    t: 16.0
                },
            ]
        );
    }

    #[test]
    fn resample_handles_empty_singleton_and_exact_multiple() {
        assert!(resample(&[], 8.0).is_empty());
        assert_eq!(
            resample(
                &[Point {
                    x: 3.0,
                    y: 4.0,
                    t: 12.0
                }],
                8.0
            ),
            vec![Point {
                x: 3.0,
                y: 4.0,
                t: 0.0
            }]
        );
        let path = [
            Point {
                x: 0.0,
                y: 0.0,
                t: 0.0,
            },
            Point {
                x: 16.0,
                y: 32.0,
                t: 16.0,
            },
        ];
        let samples = resample(&path, 8.0);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples.last(), path.last());
    }

    #[test]
    fn same_pixel_points_dropped_slots_kept() {
        let points = [
            Point {
                x: 0.2,
                y: 0.0,
                t: 0.0,
            },
            Point {
                x: 0.4,
                y: 0.0,
                t: 8.0,
            },
            Point {
                x: 1.6,
                y: 0.0,
                t: 16.0,
            },
        ];
        let moves = to_moves(&points, 0);
        assert_eq!(
            moves.iter().map(|ev| ev.at_ms).collect::<Vec<_>>(),
            [0.0, 16.0]
        );
        let positions: Vec<_> = moves
            .iter()
            .map(|ev| match &ev.ev {
                Timed::Mouse(p) => (p.x, p.y),
                _ => panic!("expected mouse move"),
            })
            .collect();
        assert_eq!(positions, [(0, 0), (1, 0)]);
    }

    #[test]
    fn to_moves_floors_negative_pixels_and_preserves_buttons() {
        let points = [
            Point {
                x: -0.2,
                y: -1.2,
                t: 0.0,
            },
            Point {
                x: 0.2,
                y: -1.2,
                t: 8.0,
            },
            Point {
                x: -0.2,
                y: -1.2,
                t: 16.0,
            },
        ];
        let moves = to_moves(&points, 3);
        assert_eq!(
            moves.len(),
            3,
            "only consecutive duplicate pixels are dropped"
        );
        for (event, expected) in moves.iter().zip([(-1, -2), (0, -2), (-1, -2)]) {
            let Timed::Mouse(p) = &event.ev else {
                panic!("expected mouse move")
            };
            assert_eq!((p.x, p.y), expected);
            assert_eq!(p.r#type, "mousemove");
            assert_eq!(p.buttons, 3);
            assert_eq!(p.button, 0);
            assert_eq!(p.modifiers, 0);
            assert_eq!(p.click_count, None);
        }
        assert!(to_moves(&[], 0).is_empty());
    }

    #[test]
    fn run_paced_no_cumulative_drift() {
        let clock = FakeClock::new(Duration::from_micros(400));
        let start = clock.now();
        let sink = FakeSink::new(&clock);
        let progress =
            run_paced(&sink, &clock, &timeline(60), start + Duration::from_secs(1)).unwrap();
        assert_eq!(progress.sent, 60);
        assert_eq!(progress.last_point, Some((59, 0)));
        let attempts = sink.attempts.borrow();
        let elapsed_ms = attempts
            .last()
            .unwrap()
            .0
            .duration_since(start)
            .as_secs_f64()
            * 1000.0;
        assert!(
            (elapsed_ms - 472.0).abs() <= 1.0,
            "last send was at {elapsed_ms} ms"
        );
    }

    #[test]
    fn dialog_stops_with_progress() {
        let clock = FakeClock::new(Duration::ZERO);
        let sink = FakeSink {
            fail_at: Some((5, ProtocolErrorKind::DialogOpened)),
            ..FakeSink::new(&clock)
        };
        let stop = run_paced(
            &sink,
            &clock,
            &timeline(10),
            clock.now() + Duration::from_secs(1),
        )
        .unwrap_err();
        let Stop::Dialog(error, progress) = stop else {
            panic!("expected dialog: {stop:?}")
        };
        assert_eq!(error.kind, ProtocolErrorKind::DialogOpened);
        assert_eq!(error.message, "input interrupted");
        assert_eq!(progress.sent, 5);
        assert_eq!(progress.last_point, Some((4, 0)));
        assert_eq!(sink.attempts.borrow().len(), 6);
    }

    #[test]
    fn error_stops_without_acknowledging_failed_position() {
        let clock = FakeClock::new(Duration::ZERO);
        let sink = FakeSink {
            fail_at: Some((1, ProtocolErrorKind::Closed)),
            ..FakeSink::new(&clock)
        };
        let stop = run_paced(
            &sink,
            &clock,
            &timeline(10),
            clock.now() + Duration::from_secs(1),
        )
        .unwrap_err();
        let Stop::Error(error, progress) = stop else {
            panic!("expected protocol error: {stop:?}")
        };
        assert_eq!(error.kind, ProtocolErrorKind::Closed);
        assert_eq!(error.message, "input interrupted");
        assert_eq!(progress.sent, 1);
        assert_eq!(progress.last_point, Some((0, 0)));
        assert_eq!(sink.attempts.borrow().len(), 2);
    }

    #[test]
    fn compress_fits_budget() {
        let mut events = [
            TimedEvent {
                at_ms: 0.0,
                ev: mouse(0, 0),
            },
            TimedEvent {
                at_ms: 300.0,
                ev: mouse(1, 0),
            },
            TimedEvent {
                at_ms: 1200.0,
                ev: mouse(2, 0),
            },
        ];
        assert!(compress(&mut events, 1000.0));
        assert_eq!(events[0].at_ms, 0.0);
        assert_eq!(events[1].at_ms, 200.0);
        assert!(events[2].at_ms <= 800.0);
        assert!((events[2].at_ms - 800.0).abs() < 1e-9);
    }

    #[test]
    fn compress_leaves_fitting_and_empty_timelines_unchanged() {
        let mut events = [
            TimedEvent {
                at_ms: 0.0,
                ev: mouse(0, 0),
            },
            TimedEvent {
                at_ms: 800.0,
                ev: mouse(1, 0),
            },
        ];
        assert!(!compress(&mut events, 1000.0));
        assert_eq!(events[1].at_ms, 800.0);
        assert!(!compress(&mut [], 1000.0));
        assert!(!compress(&mut events[..1], 0.0));
        assert!(compress(&mut events, 0.0));
        assert!(events.iter().all(|event| event.at_ms == 0.0));
    }

    #[test]
    fn deadline_never_overrun() {
        let clock = FakeClock::new(Duration::from_micros(400));
        let start = clock.now();
        let deadline = start + Duration::from_millis(50);
        let sink = FakeSink::new(&clock);
        let stop = run_paced(&sink, &clock, &timeline(26), deadline).unwrap_err();
        let Stop::Deadline(progress) = stop else {
            panic!("expected deadline: {stop:?}")
        };
        assert_eq!(progress.sent, 7);
        assert_eq!(progress.last_point, Some((6, 0)));
        assert!(sink
            .attempts
            .borrow()
            .iter()
            .all(|(sent, _, _)| *sent <= deadline));
        assert!(
            clock.now() <= deadline,
            "must reject an out-of-budget event before sleeping"
        );
        assert!(clock
            .sleeps
            .borrow()
            .iter()
            .all(|scheduled| *scheduled <= deadline));
    }

    #[test]
    fn sleep_jitter_cannot_send_after_deadline() {
        let clock = FakeClock::new(Duration::from_micros(400));
        let deadline = clock.now() + Duration::from_micros(8200);
        let sink = FakeSink::new(&clock);
        let stop = run_paced(&sink, &clock, &timeline(2), deadline).unwrap_err();
        let Stop::Deadline(progress) = stop else {
            panic!("expected deadline: {stop:?}")
        };
        assert_eq!(progress.sent, 1);
        assert_eq!(progress.last_point, Some((0, 0)));
        assert_eq!(sink.attempts.borrow().len(), 1);
    }

    #[test]
    fn all_event_types_receive_remaining_budget_after_sleep() {
        let clock = FakeClock::new(Duration::from_micros(400));
        let start = clock.now();
        let sink = FakeSink {
            latency: Duration::from_millis(2),
            ..FakeSink::new(&clock)
        };
        let events = [
            TimedEvent {
                at_ms: 0.0,
                ev: mouse(12, 34),
            },
            TimedEvent {
                at_ms: 8.0,
                ev: Timed::Key(KeyEventParams {
                    r#type: "keydown".into(),
                    key_code: 65,
                    code: "KeyA".into(),
                    key: "a".into(),
                    repeat: false,
                    location: 0,
                    text: Some("a".into()),
                }),
            },
            TimedEvent {
                at_ms: 16.0,
                ev: Timed::Wheel(WheelEventParams {
                    x: 50,
                    y: 60,
                    delta_x: 0.0,
                    delta_y: 100.0,
                    delta_z: 0.0,
                    modifiers: 0,
                }),
            },
            TimedEvent {
                at_ms: 24.0,
                ev: Timed::Text("你好".into()),
            },
        ];
        let progress =
            run_paced(&sink, &clock, &events, start + Duration::from_millis(100)).unwrap();
        assert_eq!(progress.sent, 4);
        assert_eq!(progress.last_point, Some((12, 34)));
        let attempts = sink.attempts.borrow();
        let budgets: Vec<_> = attempts.iter().map(|(_, budget, _)| *budget).collect();
        assert_eq!(
            budgets,
            [
                Duration::from_micros(99600),
                Duration::from_micros(91600),
                Duration::from_micros(83600),
                Duration::from_micros(75600)
            ]
        );
        assert!(matches!(&attempts[0].2, Timed::Mouse(p) if p.x == 12 && p.y == 34));
        assert!(
            matches!(&attempts[1].2, Timed::Key(p) if p.key == "a" && p.text.as_deref() == Some("a"))
        );
        assert!(
            matches!(&attempts[2].2, Timed::Wheel(p) if p.delta_y == 100.0 && p.x == 50 && p.y == 60)
        );
        assert!(matches!(&attempts[3].2, Timed::Text(text) if text == "你好"));
    }

    #[test]
    fn exhausted_budget_stops_before_another_dispatch() {
        let clock = FakeClock::new(Duration::ZERO);
        let deadline = clock.now() + Duration::from_millis(10);
        let sink = FakeSink {
            latency: Duration::from_millis(20),
            ..FakeSink::new(&clock)
        };
        let stop = run_paced(&sink, &clock, &timeline(3), deadline).unwrap_err();
        let Stop::Error(error, progress) = stop else {
            panic!("expected timeout error: {stop:?}")
        };
        assert_eq!(error.kind, ProtocolErrorKind::Timeout);
        assert_eq!(progress.sent, 0);
        assert_eq!(progress.last_point, None);
        assert_eq!(sink.attempts.borrow().len(), 1);
        assert_eq!(clock.now(), deadline);
    }

    #[test]
    fn expired_deadline_and_empty_timeline_do_not_dispatch() {
        let clock = FakeClock::new(Duration::ZERO);
        let sink = FakeSink::new(&clock);
        let stop = run_paced(
            &sink,
            &clock,
            &timeline(1),
            clock.now() - Duration::from_millis(1),
        )
        .unwrap_err();
        let Stop::Deadline(progress) = stop else {
            panic!("expected deadline: {stop:?}")
        };
        assert_eq!(progress.sent, 0);
        assert_eq!(progress.last_point, None);
        assert!(sink.attempts.borrow().is_empty());
        assert!(clock.sleeps.borrow().is_empty());
        let progress = run_paced(&sink, &clock, &[], clock.now()).unwrap();
        assert_eq!(progress.sent, 0);
        assert_eq!(progress.last_point, None);
    }
}
