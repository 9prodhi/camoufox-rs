//! Humanized per-key typing and explicit paste fallback.

use super::{
    keys::{char_descriptor, KeyDescriptor},
    pacing::{compress, run_paced, Clock, InputSink, Stop, SystemClock, Timed, TimedEvent},
    profile::HumanProfile,
    rng::SeededRng,
};
use crate::{api::main_frame::KeyEventParams, protocol::errors::ProtocolError};
use std::{fmt, time::Instant};

/// Consecutive physical keys or an explicitly reported insert-text fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    Keys(Vec<KeyDescriptor>),
    Paste(String),
}

/// Group adjacent characters by whether the shared key table maps them.
pub fn split_runs(text: &str) -> Vec<Run> {
    let mut runs = Vec::new();
    for c in text.chars() {
        let descriptor = char_descriptor(c);
        if descriptor.is_mappable() {
            match runs.last_mut() {
                Some(Run::Keys(keys)) => keys.push(descriptor),
                _ => runs.push(Run::Keys(vec![descriptor])),
            }
        } else {
            match runs.last_mut() {
                Some(Run::Paste(text)) => text.push(c),
                _ => runs.push(Run::Paste(c.to_string())),
            }
        }
    }
    runs
}

/// Acknowledged characters (Unicode scalar values), including pasted runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeOutcome {
    pub typed: usize,
    pub pasted: Vec<String>,
    pub compressed: bool,
}

#[derive(Debug)]
pub enum TypeError {
    Stopped { reason: String, typed: usize },
    // Reserved for the action layer's pre-dispatch protocol failures.
    Protocol(ProtocolError),
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped { reason, typed } => {
                write!(f, "typing stopped after {typed} characters: {reason}")
            }
            Self::Protocol(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for TypeError {}

fn key_event(key: &KeyDescriptor, down: bool, at_ms: f64) -> TimedEvent {
    TimedEvent {
        at_ms,
        ev: Timed::Key(KeyEventParams {
            r#type: if down { "keydown" } else { "keyup" }.into(),
            key_code: key.key_code,
            code: key.code.clone(),
            key: key.key.clone(),
            repeat: false,
            location: if key.code == "ShiftLeft" { 1 } else { 0 },
            text: None,
        }),
    }
}

/// Plan a continuous Shift hold for each adjacent group of shifted characters.
pub(crate) fn plan_typing(runs: &[Run], profile: &HumanProfile, seed: u64) -> Vec<TimedEvent> {
    let mut rng = SeededRng::new(seed);
    let shift = KeyDescriptor {
        code: "ShiftLeft".into(),
        key: "Shift".into(),
        key_code: 16,
        shift: false,
    };
    let mut events = Vec::new();
    let mut at_ms = 0.0;
    for run in runs {
        match run {
            Run::Paste(text) => {
                if !text.is_empty() {
                    events.push(TimedEvent {
                        at_ms,
                        ev: Timed::Text(text.clone()),
                    });
                    at_ms += profile.key_gap.sample(&mut || rng.normal());
                }
            }
            Run::Keys(keys) => {
                let mut shifted = false;
                for (index, key) in keys.iter().enumerate() {
                    if key.shift && !shifted {
                        events.push(key_event(&shift, true, at_ms));
                        at_ms += profile.shift_lead.sample(&mut || rng.normal());
                        shifted = true;
                    }
                    events.push(key_event(key, true, at_ms));
                    at_ms += profile.key_hold.sample(&mut || rng.normal());
                    events.push(key_event(key, false, at_ms));
                    if shifted && !keys.get(index + 1).is_some_and(|next| next.shift) {
                        events.push(key_event(&shift, false, at_ms));
                        shifted = false;
                    }
                    at_ms += profile.key_gap.sample(&mut || rng.normal());
                }
            }
        }
    }
    events
}

/// Type using the system clock and an absolute action deadline.
// Preserve the brief's owned ProtocolError interface.
#[allow(clippy::result_large_err)]
pub fn type_text<S: InputSink>(
    sink: &S,
    text: &str,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<TypeOutcome, TypeError> {
    type_text_with_clock(sink, &SystemClock, text, profile, deadline, seed)
}

/// Dispatch sequentially; never send cleanup keys into a possibly new document.
// Preserve the brief's owned ProtocolError interface.
#[allow(clippy::result_large_err)]
pub(crate) fn type_text_with_clock<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    text: &str,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
) -> Result<TypeOutcome, TypeError> {
    let mut events = plan_typing(&split_runs(text), profile, seed);
    let budget_ms = deadline
        .saturating_duration_since(clock.now())
        .as_secs_f64()
        * 1000.0;
    let compressed = compress(&mut events, budget_ms);
    let result = run_paced(sink, clock, &events, deadline);
    let (sent, reason) = match result {
        Ok(progress) => (progress.sent, None),
        Err(Stop::Dialog(error, progress) | Stop::Error(error, progress)) => {
            (progress.sent, Some(error.to_string()))
        }
        Err(Stop::Deadline(progress)) => (
            progress.sent,
            Some("timeout: typing deadline exhausted".into()),
        ),
    };
    let mut typed = 0;
    let mut pasted = Vec::new();
    for event in &events[..sent] {
        match &event.ev {
            Timed::Key(p) if p.r#type == "keyup" && p.code != "ShiftLeft" => typed += 1,
            Timed::Text(text) => {
                typed += text.chars().count();
                pasted.push(text.clone());
            }
            _ => {}
        }
    }
    match reason {
        Some(reason) => Err(TypeError::Stopped { reason, typed }),
        None => Ok(TypeOutcome {
            typed,
            pasted,
            compressed,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::main_frame::{KeyEventParams, MouseEventParams, WheelEventParams};
    use crate::protocol::errors::{ProtocolError, ProtocolErrorKind};
    use std::{
        cell::{Cell, RefCell},
        time::{Duration, Instant},
    };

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
            self.now.set(self.now.get().max(t));
        }
    }
    struct FakeSink {
        attempts: RefCell<Vec<Timed>>,
        keydowns: Cell<usize>,
        fail: Option<ProtocolErrorKind>,
    }
    impl FakeSink {
        fn new(fail: Option<ProtocolErrorKind>) -> Self {
            Self {
                attempts: RefCell::new(Vec::new()),
                keydowns: Cell::new(0),
                fail,
            }
        }
    }
    impl InputSink for FakeSink {
        fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError> {
            assert!(!budget.is_zero());
            self.attempts.borrow_mut().push(Timed::Key(p.clone()));
            if p.r#type == "keydown" && p.key != "Shift" {
                self.keydowns.set(self.keydowns.get() + 1);
                if self.keydowns.get() == 4 {
                    if let Some(kind) = self.fail {
                        return Err(ProtocolError::new(
                            kind,
                            None,
                            "navigation/context destroyed",
                        ));
                    }
                }
            }
            Ok(())
        }
        fn insert_text(&self, text: &str, _: Duration) -> Result<(), ProtocolError> {
            self.attempts.borrow_mut().push(Timed::Text(text.into()));
            Ok(())
        }
        fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!()
        }
        fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
            unreachable!()
        }
        fn evaluate(&self, _: &str, _: Duration) -> Result<serde_json::Value, ProtocolError> {
            unreachable!()
        }
    }
    fn plan(text: &str) -> Vec<TimedEvent> {
        plan_typing(&split_runs(text), &HumanProfile::default(), 42)
    }
    fn key_events(events: &[TimedEvent]) -> Vec<&KeyEventParams> {
        events
            .iter()
            .map(|e| match &e.ev {
                Timed::Key(p) => p,
                _ => panic!("expected key"),
            })
            .collect()
    }
    #[test]
    fn split_runs_mixed() {
        let runs = split_runs("Hi! café 🙂");
        assert_eq!(runs.len(), 4);
        assert!(
            matches!(&runs[0], Run::Keys(keys) if keys == &"Hi! caf".chars().map(char_descriptor).collect::<Vec<_>>())
        );
        assert!(matches!(&runs[1], Run::Paste(s) if s == "é"));
        assert!(matches!(&runs[2], Run::Keys(keys) if keys == &vec![char_descriptor(' ')]));
        assert!(matches!(&runs[3], Run::Paste(s) if s == "🙂"));
    }
    #[test]
    // Retain the acceptance-test name from the task brief.
    #[allow(non_snake_case)]
    fn shift_wraps_H_and_bang() {
        let events = plan("Hi!");
        let keys = key_events(&events);
        let sequence: Vec<_> = keys
            .iter()
            .map(|p| (p.r#type.as_str(), p.key.as_str()))
            .collect();
        assert_eq!(
            sequence,
            [
                ("keydown", "Shift"),
                ("keydown", "H"),
                ("keyup", "H"),
                ("keyup", "Shift"),
                ("keydown", "i"),
                ("keyup", "i"),
                ("keydown", "Shift"),
                ("keydown", "!"),
                ("keyup", "!"),
                ("keyup", "Shift")
            ]
        );
        assert!(keys.iter().all(|p| p.text.is_none() && !p.repeat));
        for p in keys.iter().filter(|p| p.key == "Shift") {
            assert_eq!((&*p.code, p.key_code, p.location), ("ShiftLeft", 16, 1));
        }
        assert!(events[1].at_ms > events[0].at_ms);
        assert!(events[2].at_ms > events[1].at_ms);
    }
    #[test]
    fn consecutive_shift_shares_hold() {
        let events = plan("AB");
        let keys = key_events(&events);
        assert_eq!(keys.len(), 6);
        assert_eq!(keys.iter().filter(|p| p.key == "Shift").count(), 2);
        assert_eq!(keys.first().unwrap().r#type, "keydown");
        assert_eq!(keys.last().unwrap().r#type, "keyup");
    }
    #[test]
    fn newline_and_tab_are_keys() {
        let events = plan("\n\t");
        let keys = key_events(&events);
        assert_eq!(
            keys.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
            ["Enter", "Enter", "Tab", "Tab"]
        );
    }
    fn assert_stops(kind: ProtocolErrorKind) {
        let clock = FakeClock::new();
        let sink = FakeSink::new(Some(kind));
        let error = type_text_with_clock(
            &sink,
            &clock,
            "abcdef",
            &HumanProfile::default(),
            clock.now() + Duration::from_secs(10),
            42,
        )
        .unwrap_err();
        assert!(
            matches!(error, TypeError::Stopped { typed: 3, .. }),
            "{error:?}"
        );
        assert_eq!(sink.attempts.borrow().len(), 7);
    }
    #[test]
    fn paste_runs_are_acknowledged_in_order_and_count_scalars() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(None);
        let outcome = type_text_with_clock(
            &sink,
            &clock,
            "aé🙂b你好",
            &HumanProfile::default(),
            clock.now() + Duration::from_secs(10),
            0,
        )
        .unwrap();
        assert_eq!(outcome.typed, 6);
        assert_eq!(outcome.pasted, ["é🙂", "你好"]);
        assert!(!outcome.compressed);
        assert_eq!(
            sink.attempts
                .borrow()
                .iter()
                .filter(|ev| matches!(ev, Timed::Text(_)))
                .count(),
            2
        );
    }
    #[test]
    fn compression_and_expired_deadline() {
        let clock = FakeClock::new();
        let sink = FakeSink::new(None);
        let deadline = clock.now() + Duration::from_millis(1);
        let outcome =
            type_text_with_clock(&sink, &clock, "AB", &HumanProfile::default(), deadline, 42)
                .unwrap();
        assert_eq!(outcome.typed, 2);
        assert!(outcome.compressed);
        assert!(clock.now() < deadline);
        let attempts = sink.attempts.borrow().len();
        let error = type_text_with_clock(
            &sink,
            &clock,
            "abc",
            &HumanProfile::default(),
            clock.now(),
            42,
        )
        .unwrap_err();
        assert!(matches!(error, TypeError::Stopped { typed: 0, .. }));
        assert_eq!(sink.attempts.borrow().len(), attempts);
    }
    #[test]
    fn timing_uses_profile_and_seed() {
        let mut profile = HumanProfile::default();
        profile.shift_lead.sigma = 0.0;
        profile.key_hold.sigma = 0.0;
        profile.key_gap.sigma = 0.0;
        let events = plan_typing(&split_runs("ABa"), &profile, 42);
        assert_eq!(
            events.iter().map(|e| e.at_ms).collect::<Vec<_>>(),
            [0.0, 40.0, 130.0, 300.0, 390.0, 390.0, 560.0, 650.0]
        );
        let times = |seed| {
            plan_typing(&split_runs("ABa"), &HumanProfile::default(), seed)
                .iter()
                .map(|e| e.at_ms)
                .collect::<Vec<_>>()
        };
        assert_eq!(times(42), times(42));
        assert_ne!(times(42), times(43));
        assert!(times(0).iter().all(|t| t.is_finite()));
    }
    #[test]
    fn timing_uses_shared_rng_sequence() {
        let profile = HumanProfile::default();
        let mut rng = SeededRng::new(42);
        let lead = profile.shift_lead.sample(&mut || rng.normal());
        let first_hold = profile.key_hold.sample(&mut || rng.normal());
        let gap = profile.key_gap.sample(&mut || rng.normal());
        let second_hold = profile.key_hold.sample(&mut || rng.normal());
        let events = plan_typing(&split_runs("Ha"), &profile, 42);
        assert_eq!(
            events.iter().map(|e| e.at_ms).collect::<Vec<_>>(),
            [
                0.0,
                lead,
                lead + first_hold,
                lead + first_hold,
                lead + first_hold + gap,
                lead + first_hold + gap + second_hold
            ]
        );
    }
    #[test]
    fn empty_text_has_no_events() {
        assert!(split_runs("").is_empty());
        assert!(plan("").is_empty());
        let clock = FakeClock::new();
        let sink = FakeSink::new(None);
        let outcome =
            type_text_with_clock(&sink, &clock, "", &HumanProfile::default(), clock.now(), 42)
                .unwrap();
        assert_eq!(outcome.typed, 0);
        assert!(outcome.pasted.is_empty());
        assert!(!outcome.compressed);
        assert!(sink.attempts.borrow().is_empty());
    }
    #[test]
    fn stops_on_dialog_reports_typed() {
        assert_stops(ProtocolErrorKind::DialogOpened);
    }
    #[test]
    fn stops_on_navigation_reports_typed() {
        assert_stops(ProtocolErrorKind::Closed);
    }
}
