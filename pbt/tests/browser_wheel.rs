#![cfg(feature = "browser")]
mod browser_support;
use browser_support::{deadline, Fixture};
use camoufox::api::input::wheel::ScrollGoal;
use ephyra::gens;

#[ephyra::test(gen = gens::int(800u32..=10000), tests = 25)]
#[ignore]
fn prop_wheel_before_scroll(offset: u32) {
    let f = Fixture::launch();
    f.eval(&format!("document.querySelector('#input').remove(); Object.assign(document.querySelector('#target').style, {{left:'100px',top:'{offset}px',width:'30px',height:'30px'}})"));
    let report = f
        .humanizer(u64::from(offset))
        .scroll(
            &f.frame,
            &ScrollGoal::IntoView {
                selector: "#target".into(),
            },
            deadline(),
        )
        .unwrap();
    let events = f.events();
    let in_view = || {
        f.eval("(() => { const r = document.querySelector('#target').getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()")
    };
    if report.scroll_fallback {
        assert_eq!(
            in_view(),
            true,
            "scroll_fallback did not leave target in view: {events:?}"
        );
    } else {
        let wheel = events.iter().position(|e| e["type"] == "wheel");
        let scroll = events.iter().position(|e| e["type"] == "scroll");
        assert!(
            wheel.is_some() && scroll.is_some() && wheel < scroll,
            "{events:?}"
        );
        // The recorder retains deltaMode/deltaY for diagnosis. Gecko may expose
        // line-mode DOM deltas; the 100px notch contract is a protocol input value.
        assert_eq!(in_view(), true);
    }
}
