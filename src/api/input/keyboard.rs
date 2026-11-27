//! Humanized per-key typing and explicit paste fallback.

use super::Interruption;
use super::{
    keys::{char_descriptor, KeyDescriptor},
    pacing::{compress, run_paced, Clock, InputSink, Stop, SystemClock, Timed, TimedEvent},
    profile::HumanProfile,
    rng::SeededRng,
};
use crate::{
    api::main_frame::KeyEventParams,
    protocol::errors::{ProtocolError, ProtocolErrorKind},
};
use std::{
    fmt,
    time::{Duration, Instant},
};

/// Consecutive physical keys or an explicitly reported insert-text fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    Keys(Vec<KeyDescriptor>),
    Paste(String),
}

/// Group mapped keys and paste runs without separating attached scalars.
///
/// Combining marks, variation selectors, skin tones, and ZWJ-linked scalars
/// keep their base in the same paste run. This implements the input cluster
/// ranges below, not full Unicode grapheme segmentation.
pub fn split_runs(text: &str) -> Vec<Run> {
    split_runs_mode(text, false)
}
fn split_runs_mode(text: &str, literal_tabs: bool) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut end = start + c.len_utf8();
        let mut attached = false;
        let mut join_next = c == '\u{200D}';
        while let Some(&(index, next)) = chars.peek() {
            if !join_next && next != '\u{200D}' && !attaches_to_base(next) {
                break;
            }
            chars.next();
            end = index + next.len_utf8();
            attached = true;
            join_next = next == '\u{200D}';
        }
        let descriptor = char_descriptor(c);
        if !attached && descriptor.is_mappable() && !(literal_tabs && c == '\t') {
            match runs.last_mut() {
                Some(Run::Keys(keys)) => keys.push(descriptor),
                _ => runs.push(Run::Keys(vec![descriptor])),
            }
        } else {
            let cluster = &text[start..end];
            match runs.last_mut() {
                Some(Run::Paste(text)) => text.push_str(cluster),
                _ => runs.push(Run::Paste(cluster.to_owned())),
            }
        }
    }
    runs
}

fn attaches_to_base(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' |
        '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' |
        '\u{FE20}'..='\u{FE2F}' | '\u{FE00}'..='\u{FE0F}' |
        '\u{E0100}'..='\u{E01EF}' | '\u{1F3FB}'..='\u{1F3FF}'
    )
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
    Stopped {
        kind: Interruption,
        reason: String,
        typed: usize,
        pasted: Vec<String>,
        compressed: bool,
    },
    // Reserved for the action layer's pre-dispatch protocol failures.
    Protocol(ProtocolError),
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped { reason, typed, .. } => {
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
///
/// An interruption with acknowledged Shift still held triggers one best-effort
/// Shift keyup, except for navigation/context-loss errors (which must not send
/// into a new document). Its budget is the larger of the remaining time and
/// 250 ms, so this cleanup may exceed the action deadline by at most 250 ms.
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

#[allow(clippy::result_large_err)]
pub(crate) fn type_text_mode<S: InputSink>(
    sink: &S,
    text: &str,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
    literal_tabs: bool,
) -> Result<TypeOutcome, TypeError> {
    type_runs_with_clock(
        sink,
        &SystemClock,
        text,
        profile,
        deadline,
        seed,
        literal_tabs,
    )
}

/// Dispatch sequentially, with one best-effort held-Shift release on safe stops.
/// Navigation/context-loss errors skip cleanup to avoid a new document. Cleanup
/// may exceed the deadline by at most 250 ms; its result never replaces the stop.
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
    type_runs_with_clock(sink, clock, text, profile, deadline, seed, false)
}
#[allow(clippy::result_large_err, clippy::too_many_arguments)]
fn type_runs_with_clock<S: InputSink, C: Clock>(
    sink: &S,
    clock: &C,
    text: &str,
    profile: &HumanProfile,
    deadline: Instant,
    seed: u64,
    literal_tabs: bool,
) -> Result<TypeOutcome, TypeError> {
    let mut events = plan_typing(&split_runs_mode(text, literal_tabs), profile, seed);
    let budget_ms = deadline
        .saturating_duration_since(clock.now())
        .as_secs_f64()
        * 1000.0;
    let compressed = compress(&mut events, budget_ms);
    let result = run_paced(sink, clock, &events, deadline);
    let (sent, interruption) = match result {
        Ok(progress) => (progress.sent, None),
        Err(Stop::Dialog(error, progress) | Stop::Error(error, progress)) => {
            (progress.sent, Some(Interruption::Protocol(Box::new(error))))
        }
        Err(Stop::Deadline(progress)) => (progress.sent, Some(Interruption::Deadline)),
    };
    let safe_cleanup = interruption
        .as_ref()
        .is_some_and(Interruption::safe_cleanup);
    if safe_cleanup {
        let last_shift = events[..sent]
            .iter()
            .rev()
            .find_map(|event| match &event.ev {
                Timed::Key(p) if p.code == "ShiftLeft" => Some(p),
                _ => None,
            });
        if let Some(held) = last_shift.filter(|p| p.r#type == "keydown") {
            let mut release = held.clone();
            release.r#type = "keyup".into();
            let budget = deadline
                .saturating_duration_since(clock.now())
                .max(Duration::from_millis(250));
            let _ = sink.cleanup_key(release, budget);
        }
    }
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
    match interruption {
        Some(kind) => Err(TypeError::Stopped {
            reason: kind.to_string(),
            kind,
            typed,
            pasted,
            compressed,
        }),
        None => Ok(TypeOutcome {
            typed,
            pasted,
            compressed,
        }),
    }
}

/// Context destruction/navigation normally arrive as generic Response errors.
pub(crate) fn navigation_like(error: &ProtocolError) -> bool {
    if matches!(
        error.kind,
        ProtocolErrorKind::FrameDetached
            | ProtocolErrorKind::NavigationInterrupted
            | ProtocolErrorKind::Closed
            | ProtocolErrorKind::Crashed
            | ProtocolErrorKind::NavigationBecameDownload
    ) {
        return true;
    }
    if error.kind != ProtocolErrorKind::Response {
        return false;
    }
    let message = error.message.to_ascii_lowercase();
    crate::api::main_frame::is_context_error(&error.message)
        || message.contains("context destroyed")
        || message.contains("navigation")
        || (message.contains("frame") && message.contains("detached"))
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
    struct FakeSink<'a> {
        attempts: RefCell<Vec<Timed>>,
        budgets: RefCell<Vec<Duration>>,
        keydowns: Cell<usize>,
        fail: Option<ProtocolErrorKind>,
        fail_keydown: usize,
        fail_message: &'static str,
        expire_after_shift: Option<(&'a FakeClock, Instant)>,
        fail_cleanup: bool,
    }
    impl FakeSink<'_> {
        fn new(fail: Option<ProtocolErrorKind>) -> Self {
            Self {
                attempts: RefCell::new(Vec::new()),
                budgets: RefCell::new(Vec::new()),
                keydowns: Cell::new(0),
                fail,
                fail_keydown: 4,
                fail_message: "navigation/context destroyed",
                expire_after_shift: None,
                fail_cleanup: false,
            }
        }
    }
    impl InputSink for FakeSink<'_> {
        fn key(&self, p: KeyEventParams, budget: Duration) -> Result<(), ProtocolError> {
            assert!(!budget.is_zero());
            self.attempts.borrow_mut().push(Timed::Key(p.clone()));
            self.budgets.borrow_mut().push(budget);
            if p.code == "ShiftLeft" && p.r#type == "keydown" {
                if let Some((clock, deadline)) = self.expire_after_shift {
                    clock.now.set(deadline);
                }
            }
            if p.code == "ShiftLeft" && p.r#type == "keyup" && self.fail_cleanup {
                return Err(ProtocolError::new(
                    ProtocolErrorKind::Response,
                    None,
                    "cleanup failed",
                ));
            }
            if p.r#type == "keydown" && p.key != "Shift" {
                self.keydowns.set(self.keydowns.get() + 1);
                if self.keydowns.get() == self.fail_keydown {
                    if let Some(kind) = self.fail {
                        return Err(ProtocolError::new(kind, None, self.fail_message));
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
    fn combining_cluster_is_pasted_before_keys() {
        assert_eq!(
            split_runs("e\u{0301}x"),
            vec![
                Run::Paste("e\u{0301}".into()),
                Run::Keys(vec![char_descriptor('x')])
            ]
        );
    }
    #[test]
    fn keycap_cluster_is_one_paste() {
        assert_eq!(
            split_runs("1\u{FE0F}\u{20E3}"),
            vec![Run::Paste("1\u{FE0F}\u{20E3}".into())]
        );
    }
    #[test]
    fn skin_tone_cluster_is_one_paste() {
        assert_eq!(split_runs("👍🏽"), vec![Run::Paste("👍🏽".into())]);
    }
    #[test]
    fn family_cluster_keeps_neighboring_keys() {
        assert_eq!(
            split_runs("a👨‍👩‍👧b"),
            vec![
                Run::Keys(vec![char_descriptor('a')]),
                Run::Paste("👨‍👩‍👧".into()),
                Run::Keys(vec![char_descriptor('b')])
            ]
        );
    }
    #[test]
    fn all_attachment_ranges_and_zwj_move_mapped_base_to_paste() {
        for mark in [
            '\u{0300}',
            '\u{036F}',
            '\u{1AB0}',
            '\u{1AFF}',
            '\u{1DC0}',
            '\u{1DFF}',
            '\u{20D0}',
            '\u{20FF}',
            '\u{FE20}',
            '\u{FE2F}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{E0100}',
            '\u{E01EF}',
            '\u{1F3FB}',
            '\u{1F3FF}',
        ] {
            let cluster = format!("a{mark}");
            assert_eq!(split_runs(&cluster), vec![Run::Paste(cluster)]);
        }
        assert_eq!(
            split_runs("a\u{200D}bx"),
            vec![
                Run::Paste("a\u{200D}b".into()),
                Run::Keys(vec![char_descriptor('x')])
            ]
        );
    }
    fn assert_shift_cleanup(
        kind: Option<ProtocolErrorKind>,
        message: &'static str,
        deadline_stop: bool,
        cleanup: bool,
    ) {
        let clock = FakeClock::new();
        let deadline = clock.now() + Duration::from_secs(10);
        let sink = FakeSink {
            fail_keydown: 1,
            fail_message: message,
            expire_after_shift: deadline_stop.then_some((&clock, deadline)),
            fail_cleanup: true,
            ..FakeSink::new(kind)
        };
        let error =
            type_text_with_clock(&sink, &clock, "Ab", &HumanProfile::default(), deadline, 42)
                .unwrap_err();
        assert!(
            matches!(error, TypeError::Stopped { typed: 0, .. }),
            "{error:?}"
        );
        let before_cleanup = if deadline_stop { 1 } else { 2 };
        let attempts = sink.attempts.borrow();
        assert_eq!(attempts.len(), before_cleanup + usize::from(cleanup));
        if cleanup {
            let Timed::Key(p) = attempts.last().unwrap() else {
                panic!("expected key")
            };
            assert_eq!(
                (
                    p.r#type.as_str(),
                    p.code.as_str(),
                    p.key.as_str(),
                    p.key_code,
                    p.location,
                    p.text.as_ref(),
                    p.repeat
                ),
                ("keyup", "ShiftLeft", "Shift", 16, 1, None, false)
            );
            assert_eq!(
                *sink.budgets.borrow().last().unwrap(),
                deadline
                    .saturating_duration_since(clock.now())
                    .max(Duration::from_millis(250))
            );
        }
    }
    #[test]
    fn dialog_releases_acknowledged_shift_once() {
        assert_shift_cleanup(
            Some(ProtocolErrorKind::DialogOpened),
            "dialog opened",
            false,
            true,
        );
    }
    #[test]
    fn deadline_releases_acknowledged_shift_once() {
        assert_shift_cleanup(None, "unused", true, true);
    }
    #[test]
    fn non_navigation_error_releases_acknowledged_shift_once() {
        assert_shift_cleanup(
            Some(ProtocolErrorKind::Response),
            "input rejected",
            false,
            true,
        );
    }
    #[test]
    fn navigation_error_does_not_release_shift_into_new_document() {
        for kind in [
            ProtocolErrorKind::FrameDetached,
            ProtocolErrorKind::Closed,
            ProtocolErrorKind::Crashed,
            ProtocolErrorKind::NavigationBecameDownload,
        ] {
            assert_shift_cleanup(Some(kind), "document unavailable", false, false);
        }
        for message in [
            "execution context was destroyed",
            "context destroyed",
            "navigation interrupted input",
            "frame was detached",
        ] {
            assert_shift_cleanup(Some(ProtocolErrorKind::Response), message, false, false);
        }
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
