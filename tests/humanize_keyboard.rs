#![cfg(feature = "humanize")]
//! Browser coverage of humanized typing through the public API.

use camoufox::api::input::{keyboard, profile};

use camoufox::{
    api::{Browser, BrowserOptions, ContextOptions},
    config::LaunchConfig,
    process,
    protocol::client::Connection,
    transport::pipe::PipeTransport,
};
use std::time::{Duration, Instant};

#[test]
#[ignore]
fn typing_sets_shiftkey() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
    let fixture = std::thread::spawn(move || {
        let request = server
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .unwrap();
        request.respond(tiny_http::Response::from_string(r#"<link rel="icon" href="data:,"><input id="i"><script>window.seen=[];i.addEventListener('keydown',e=>seen.push({key:e.key,shift:e.shiftKey}));</script>"#).with_header(tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())).unwrap();
    });
    let profile_dir = tempfile::tempdir().unwrap();
    let config = LaunchConfig {
        executable: camoufox::config::default_executable(),
        profile_dir: Some(profile_dir.path().to_owned()),
        headless: true,
        ..Default::default()
    };
    let mut launched = process::unix::spawn(&config).unwrap();
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    process::readiness::wait_for_ready(&mut launched.child, config.timeout).unwrap();
    let _child = ChildGuard(launched.child);
    let conn = Connection::new(Box::new(PipeTransport::new(
        launched.command_pipe,
        launched.response_pipe,
    )));
    let session = conn.root_session();
    let browser = Browser::connect(conn, session, BrowserOptions::default()).unwrap();
    let context = browser.new_context(ContextOptions::default()).unwrap();
    let frame = context.new_main_frame().unwrap();
    frame
        .navigate(&url, Default::default(), Duration::from_secs(30))
        .unwrap();
    fixture.join().unwrap();
    frame
        .evaluate(
            "document.getElementById('i').focus()",
            Duration::from_secs(5),
        )
        .unwrap();
    let outcome = keyboard::type_text(
        &frame,
        "Hi!",
        &profile::HumanProfile::default(),
        Instant::now() + Duration::from_secs(10),
        42,
    )
    .unwrap();
    assert_eq!(outcome.typed, 3);
    let result = frame
        .evaluate_main_world(
            "JSON.stringify({value:document.getElementById('i').value,seen:window.seen})",
            Duration::from_secs(5),
        )
        .unwrap();
    let value = result.as_str().unwrap();
    let value: serde_json::Value = serde_json::from_str(value).unwrap();
    assert_eq!(value["value"], "Hi!");
    for key in ["H", "!"] {
        assert!(value["seen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == key && e["shift"] == true));
    }
    browser.close().unwrap();
}
