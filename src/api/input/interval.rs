//! Browser move cadence declaration and isolated-world verification.

/// Official Camoufox v159 pointer cadence, in milliseconds.
pub const OFFICIAL_INTERVAL_MS: f64 = 8.0;

/// Origin of a move cadence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IntervalSource {
    Declared,
    Default,
    Measured,
}

/// Move cadence and its origin.
#[derive(Debug, Clone, Copy)]
pub struct MoveInterval {
    pub ms: f64,
    pub source: IntervalSource,
}

/// Use the browser declaration, or the official cadence when absent.
pub fn declared(browser_value: Option<f64>) -> MoveInterval {
    match browser_value.filter(|ms| ms.is_finite() && *ms > 0.0) {
        Some(ms) => MoveInterval {
            ms,
            source: IntervalSource::Declared,
        },
        None => MoveInterval {
            ms: OFFICIAL_INTERVAL_MS,
            source: IntervalSource::Default,
        },
    }
}

/// Install an isolated-world pointer recorder that stores coalesced event timestamps.
pub const RECORDER_INSTALL_JS: &str = r#"(() => {
    const key = Symbol.for('camoufox.humanize.moveRecorder');
    const previous = window[key];
    if (previous) window.removeEventListener('pointermove', previous.listener, true);
    const state = { stamps: [], listener: null };
    state.listener = event => {
        for (const sample of event.getCoalescedEvents()) state.stamps.push(sample.timeStamp);
    };
    window[key] = state;
    window.addEventListener('pointermove', state.listener, true);
    return true;
})()"#;

/// Read coalesced timestamp gaps from the isolated-world recorder, then uninstall it.
pub const RECORDER_READ_JS: &str = r#"(() => {
    const key = Symbol.for('camoufox.humanize.moveRecorder');
    const state = window[key];
    if (!state) throw new Error('move recorder missing from isolated world');
    window.removeEventListener('pointermove', state.listener, true);
    delete window[key];
    return state.stamps.slice(1).map((stamp, i) => stamp - state.stamps[i]);
})()"#;

/// Median of finite gaps of at least 0.5 ms, with eight observations required.
pub fn measured_from_gaps(gaps_ms: &[f64]) -> Option<f64> {
    let mut gaps: Vec<_> = gaps_ms
        .iter()
        .copied()
        .filter(|gap| gap.is_finite() && *gap >= 0.5)
        .collect();
    if gaps.len() < 8 {
        return None;
    }
    gaps.sort_by(f64::total_cmp);
    let middle = gaps.len() / 2;
    Some(if gaps.len() % 2 == 0 {
        gaps[middle - 1] / 2.0 + gaps[middle] / 2.0
    } else {
        gaps[middle]
    })
}

/// Verified cadence and any discrepancy warning.
pub struct IntervalCheck {
    pub interval: MoveInterval,
    pub warning: Option<String>,
}

/// Prefer measurements only when they differ by more than one millisecond.
pub fn reconcile(declared: MoveInterval, measured: Option<f64>) -> IntervalCheck {
    if let Some(ms) = measured {
        if (declared.ms - ms).abs() > 1.0 {
            return IntervalCheck {
                interval: MoveInterval {
                    ms,
                    source: IntervalSource::Measured,
                },
                warning: Some(format!(
                    "move interval mismatch: declared {} ms, measured {} ms",
                    declared.ms, ms
                )),
            };
        }
    }
    IntervalCheck {
        interval: declared,
        warning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_declarations_are_absent() {
        for ms in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -2.0] {
            let interval = declared(Some(ms));
            assert_eq!(interval.ms, 8.0);
            assert_eq!(interval.source, IntervalSource::Default);
        }
    }

    #[test]
    fn absent_field_defaults_to_8() {
        let interval = declared(None);
        assert_eq!(interval.ms, 8.0);
        assert_eq!(interval.source, IntervalSource::Default);
    }

    #[test]
    fn median_of_gaps() {
        assert_eq!(
            measured_from_gaps(&[8., 8., 8., 16., 8., 8., 8., 8.]),
            Some(8.)
        );
    }

    #[test]
    fn median_filters_small_and_nonfinite_gaps() {
        let mut gaps = vec![0.0, 0.49, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
        gaps.extend([0.5, 1., 2., 3., 5., 6., 7., 8.]);
        assert_eq!(measured_from_gaps(&gaps), Some(4.));
        gaps.push(9.);
        assert_eq!(measured_from_gaps(&gaps), Some(5.));
    }

    #[test]
    fn too_few_gaps_is_none() {
        assert_eq!(measured_from_gaps(&[8.; 7]), None);
        assert_eq!(measured_from_gaps(&[0.1; 20]), None);
    }

    #[test]
    fn mismatch_warns_and_measured_wins() {
        let lower = reconcile(declared(Some(8.)), Some(6.9));
        assert_eq!(lower.interval.ms, 6.9);
        assert_eq!(lower.interval.source, IntervalSource::Measured);
        assert!(lower.warning.is_some());
        let check = reconcile(declared(Some(2.)), Some(8.));
        assert_eq!(check.interval.ms, 8.);
        assert_eq!(check.interval.source, IntervalSource::Measured);
        assert_eq!(
            check.warning.as_deref(),
            Some("move interval mismatch: declared 2 ms, measured 8 ms")
        );
    }

    #[test]
    fn within_1ms_keeps_declared() {
        for measured in [None, Some(7.), Some(8.), Some(9.)] {
            let check = reconcile(declared(Some(8.)), measured);
            assert_eq!(check.interval.ms, 8.);
            assert_eq!(check.interval.source, IntervalSource::Declared);
            assert!(check.warning.is_none());
        }
    }
}
