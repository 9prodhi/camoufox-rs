#![cfg(feature = "browser")]
mod browser_support;
use browser_support::{deadline, Fixture};
use camoufox::api::input::keys::key_descriptor;
use ephyra::{gens, BoxGen, GenExt};

fn text() -> BoxGen<String> {
    // All printable ASCII, plus two supplementary-plane emoji. Reattach a
    // Unicode-scalar deletion shrinker explicitly after mapping.
    gens::vec(gens::int(32u32..=128))
        .len(1..=16)
        .map(|chars| {
            chars
                .into_iter()
                .map(|c| match c {
                    127 => '😀',
                    128 => '🦊',
                    _ => char::from_u32(c).unwrap(),
                })
                .collect()
        })
        .with_shrink(
            |text: &String, visit: &mut dyn FnMut(String) -> std::ops::ControlFlow<()>| {
                let chars: Vec<_> = text.chars().collect();
                // A single-character failing witness is preferable to a long run.
                if chars.len() > 1 {
                    for c in &chars {
                        visit(c.to_string())?;
                    }
                    for i in 0..chars.len() {
                        visit(
                            chars
                                .iter()
                                .enumerate()
                                .filter(|(j, _)| *j != i)
                                .map(|(_, c)| *c)
                                .collect(),
                        )?;
                    }
                }
                std::ops::ControlFlow::Continue(())
            },
        )
        .boxed()
}

#[ephyra::test(gen = text(), tests = 25)]
#[ignore]
fn prop_typing_shape(text: String) {
    let f = Fixture::launch();
    let (_, report) = f
        .humanizer(42)
        .fill(&f.frame, "#input", &text, deadline(), false)
        .unwrap();
    let events = f.events();
    assert_eq!(f.eval("document.querySelector('#input').value"), text);
    let keys: Vec<_> = text
        .chars()
        .map(|c| key_descriptor(&c.to_string()).unwrap())
        .filter(|d| d.is_mappable())
        .collect();
    // R31: insert_text is delivered as a human paste chord. Exclude only
    // the four key events immediately bracketing each paste, after checking
    // their exact shape; unrelated Control/V events must still fail counts.
    let mut paste_chord = vec![false; events.len()];
    for (i, event) in events.iter().enumerate() {
        if event["type"] != "beforeinput" || event["inputType"] != "insertFromPaste" {
            continue;
        }
        assert!(
            i >= 2 && i + 2 < events.len(),
            "incomplete paste chord: {events:?}"
        );
        for (index, kind, code, key) in [
            (i - 2, "keydown", "ControlLeft", "Control"),
            (i - 1, "keydown", "KeyV", "v"),
            (i + 1, "keyup", "KeyV", "v"),
            (i + 2, "keyup", "ControlLeft", "Control"),
        ] {
            let chord_event = &events[index];
            assert_eq!(chord_event["type"], kind, "{events:?}");
            assert_eq!(chord_event["code"], code, "{events:?}");
            assert_eq!(chord_event["key"], key, "{events:?}");
            assert_eq!(chord_event["shiftKey"], false, "{events:?}");
            assert!(!paste_chord[index], "overlapping paste chords: {events:?}");
            paste_chord[index] = true;
        }
    }
    for kind in ["keydown", "keyup"] {
        let observed: Vec<_> = events
            .iter()
            .enumerate()
            .filter(|(i, e)| e["type"] == kind && e["key"] != "Shift" && !paste_chord[*i])
            .map(|(_, e)| e)
            .collect();
        assert_eq!(observed.len(), keys.len(), "{events:?}");
        for (event, descriptor) in observed.iter().zip(&keys) {
            assert_eq!(event["key"], descriptor.key);
            assert_eq!(event["code"], descriptor.code);
            assert_eq!(event["shiftKey"], descriptor.shift, "{event}");
        }
        let shift_count = events
            .iter()
            .filter(|e| e["type"] == kind && e["key"] == "Shift")
            .count();
        // Adjacent shifted characters share one continuous Shift hold.
        let mut previous_shift = false;
        let mut groups = 0;
        for c in text.chars() {
            let d = key_descriptor(&c.to_string()).unwrap();
            let shifted = d.is_mappable() && d.shift;
            if shifted && !previous_shift {
                groups += 1;
            }
            previous_shift = shifted;
        }
        assert_eq!(shift_count, groups);
    }
    let mut runs = Vec::new();
    let mut run = String::new();
    for c in text.chars() {
        if key_descriptor(&c.to_string()).unwrap().is_mappable() {
            if !run.is_empty() {
                runs.push(std::mem::take(&mut run));
            }
        } else {
            run.push(c);
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    assert_eq!(report.pasted, runs);
    let pasted: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "beforeinput" && e["inputType"] == "insertFromPaste")
        .collect();
    assert_eq!(pasted.len(), runs.len(), "{events:?}");
    for (event, run) in pasted.iter().zip(runs) {
        assert_eq!(event["data"], run);
    }
}
