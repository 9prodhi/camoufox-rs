//! Characterize the official v159 drag gap, not a desired humanization contract.
#![cfg(all(feature = "browser", unix))]

use camoufox::api::main_frame::{MainFrame, MouseEventParams};
use camoufox::api::{Browser, BrowserOptions, ContextOptions};
use camoufox::config::LaunchConfig;
use camoufox::protocol::client::Connection;
use camoufox::transport::pipe::PipeTransport;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BUDGET: Duration = Duration::from_secs(10);

struct Cleanup {
    child: Option<Child>,
    profile: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn mouse(frame: &MainFrame, kind: &str, x: i32, y: i32, buttons: u32) {
    frame
        .dispatch_mouse_event_with_timeout(
            MouseEventParams {
                r#type: kind.into(),
                button: 0,
                buttons,
                x,
                y,
                modifiers: 0,
                click_count: None,
            },
            BUDGET,
        )
        .unwrap();
}

fn characterize(frame: &MainFrame, target: &str) {
    let rect = frame
        .evaluate(
            &format!(
                "(() => {{ const r = document.getElementById('{target}').getBoundingClientRect(); return [r.left, r.top, r.height]; }})()"
            ),
            BUDGET,
        )
        .unwrap();
    let rect = rect["result"]["value"].as_array().unwrap();
    // Start on the slider's value=0 thumb, or just inside the canvas.
    let x = rect[0].as_f64().unwrap() as i32 + if target == "slider" { 8 } else { 20 };
    let y = (rect[1].as_f64().unwrap() + rect[2].as_f64().unwrap() / 2.) as i32;
    mouse(frame, "mousemove", x, y, 0);
    frame
        .evaluate("document.dispatchEvent(new Event('drag-reset'))", BUDGET)
        .unwrap();
    mouse(frame, "mousedown", x, y, 1);
    let start = Instant::now();
    std::thread::scope(|scope| {
        let mut replies = Vec::new();
        for step in 1..=60 {
            // Keep submissions 2 ms apart even when native drag replies await a refresh.
            let at = start + Duration::from_millis(step as u64 * 2);
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            replies.push(scope.spawn(move || mouse(frame, "mousemove", x + step * 5, y, 1)));
        }
        for reply in replies {
            reply.join().unwrap();
        }
    });
    mouse(frame, "mouseup", x + 300, y, 0);
    let elapsed = start.elapsed();
    // Allow the final refresh to publish any pending event before reading.
    std::thread::sleep(Duration::from_millis(50));
    let result = frame
        .evaluate("JSON.parse(document.body.dataset.moves)", BUDGET)
        .unwrap();
    let records = result["result"]["value"].as_array().unwrap();
    let mut per_frame = BTreeMap::<u64, usize>::new();
    let mut coalesced = BTreeMap::<u64, usize>::new();
    for record in records {
        *per_frame
            .entry(record["frame"].as_u64().unwrap())
            .or_default() += 1;
        *coalesced
            .entry(record["coalesced"].as_u64().unwrap())
            .or_default() += 1;
        assert!(record["time"].as_f64().unwrap().is_finite());
    }
    // Count occupied animation frames, not idle frames that would hide a burst.
    let mut counts: Vec<_> = per_frame.values().copied().collect();
    counts.sort_unstable();
    assert!(
        counts.len() >= 8,
        "{target}: insufficient active frames: {per_frame:?}"
    );
    let median = if counts.len() % 2 == 0 {
        (counts[counts.len() / 2 - 1] + counts[counts.len() / 2]) as f64 / 2.
    } else {
        counts[counts.len() / 2] as f64
    };
    println!(
        "{target}: raw_moves=60, elapsed_ms={:.2}, dispatched_pointermoves={}, active_frames={}, per_frame={per_frame:?}, median={median}, coalesced_length_distribution={coalesced:?}",
        elapsed.as_secs_f64() * 1000., records.len(), counts.len()
    );
    assert!(median <= 1., "v159 held-button shape changed for {target}: median={median}, per_frame={per_frame:?}, coalesced={coalesced:?}");
    if target == "slider" {
        let value = frame
            .evaluate("Number(document.getElementById('slider').value)", BUDGET)
            .unwrap();
        assert!(
            value["result"]["value"].as_f64().unwrap() > 50.,
            "range slider did not actually drag: {value}"
        );
    }
}

#[test]
#[ignore = "requires official Camoufox v159; characterizes native held-button dispatch"]
fn held_button_moves_one_per_frame_on_v159() {
    let profile = std::env::temp_dir().join(format!(
        "camoufox-drag-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&profile).unwrap();
    let mut cleanup = Cleanup {
        child: None,
        profile,
    };
    let config = LaunchConfig {
        executable: std::env::var_os("CAMOUFOX_BIN")
            .expect("CAMOUFOX_BIN required")
            .into(),
        profile_dir: Some(cleanup.profile.clone()),
        headless: true,
        ..Default::default()
    };
    let launched = camoufox::process::unix::spawn(&config).unwrap();
    cleanup.child = Some(launched.child);
    camoufox::process::readiness::wait_for_ready(cleanup.child.as_mut().unwrap(), config.timeout)
        .unwrap();
    let connection = Connection::new(Box::new(PipeTransport::new(
        launched.command_pipe,
        launched.response_pipe,
    )));
    let session = connection.root_session();
    let browser = Browser::connect(connection, session, BrowserOptions::default()).unwrap();
    println!(
        "browser_version={:?}, declared_move_interval_ms={:?}",
        browser.version(),
        browser.move_interval_ms()
    );
    assert!(
        browser.version().unwrap_or_default().contains("159."),
        "this characterization is pinned to official v159"
    );

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/drag.html", server.server_addr().to_ip().unwrap());
    let fixture = std::thread::spawn(move || {
        let request = server.recv_timeout(BUDGET).unwrap().unwrap();
        request
            .respond(
                tiny_http::Response::from_string(include_str!("../fixtures/drag.html"))
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8")
                            .unwrap(),
                    ),
            )
            .unwrap();
    });
    let context = browser.new_context(ContextOptions::default()).unwrap();
    let frame = context.new_main_frame().unwrap();
    frame.navigate(&url, Default::default(), BUDGET).unwrap();
    fixture.join().unwrap();
    characterize(&frame, "slider");
    characterize(&frame, "canvas");
    browser.close().unwrap();
}
