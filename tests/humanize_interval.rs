#![cfg(feature = "humanize")]

use camoufox::api::input::interval::{measured_from_gaps, RECORDER_INSTALL_JS, RECORDER_READ_JS};

use camoufox::api::main_frame::MouseEventParams;
use camoufox::api::{Browser, BrowserOptions, ContextOptions};
use camoufox::config::LaunchConfig;
use camoufox::protocol::client::Connection;
use camoufox::transport::pipe::PipeTransport;
use std::time::Duration;

#[test]
#[ignore]
fn isolated_world_sees_coalesced_events() {
    let profile = tempfile::tempdir().unwrap();
    let config = LaunchConfig {
        executable: std::env::var_os("CAMOUFOX_BIN")
            .expect("CAMOUFOX_BIN required")
            .into(),
        profile_dir: Some(profile.path().to_owned()),
        headless: true,
        ..Default::default()
    };
    let mut launched = camoufox::process::unix::spawn(&config).unwrap();
    camoufox::process::readiness::wait_for_ready(&mut launched.child, config.timeout).unwrap();
    let connection = Connection::new(Box::new(PipeTransport::new(
        launched.command_pipe,
        launched.response_pipe,
    )));
    let session = connection.root_session();
    let browser = Browser::connect(connection, session, BrowserOptions::default()).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
    let fixture = std::thread::spawn(move || {
        let request = server
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        request.respond(tiny_http::Response::from_string(
            "<!doctype html><html><head><link rel='icon' href='data:,'></head><body style='min-height:600px'>move recorder</body></html>"
        ).with_header(tiny_http::Header::from_bytes("Content-Type", "text/html").unwrap())).unwrap();
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let context = browser.new_context(ContextOptions::default()).unwrap();
        let frame = context.new_main_frame().unwrap();
        let budget = Duration::from_secs(10);
        frame.navigate(&url, Default::default(), budget).unwrap();
        frame.evaluate(RECORDER_INSTALL_JS, budget).unwrap();
        let persistent = frame
            .evaluate(
                "!!window[Symbol.for('camoufox.humanize.moveRecorder')]",
                budget,
            )
            .unwrap();
        assert_eq!(
            persistent.pointer("/result/value"),
            Some(&serde_json::json!(true)),
            "isolated recorder did not persist across evaluate calls"
        );
        for i in 0..40 {
            frame
                .dispatch_mouse_event(MouseEventParams {
                    r#type: "mousemove".into(),
                    button: 0,
                    buttons: 0,
                    x: 20 + i * 5,
                    y: 100,
                    modifiers: 0,
                    click_count: None,
                })
                .unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
        let value = frame.evaluate(RECORDER_READ_JS, budget).unwrap();
        assert_eq!(
            frame
                .evaluate(
                    "typeof window[Symbol.for('camoufox.humanize.moveRecorder')]",
                    budget
                )
                .unwrap()["result"]["value"],
            "undefined",
            "reading must uninstall the recorder"
        );
        let gaps: Vec<f64> = serde_json::from_value(value["result"]["value"].clone()).unwrap();
        let median = measured_from_gaps(&gaps)
            .unwrap_or_else(|| panic!("at least eight coalesced gaps: {gaps:?}"));
        assert!((median - 8.).abs() <= 1., "median {median}, gaps {gaps:?}");
    }));
    fixture.join().unwrap();
    let _ = browser.close();
    let _ = launched.child.kill();
    let _ = launched.child.wait();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
