//! Client compatibility with older daemon response shapes, without a browser.
#![cfg(feature = "cli")]

use camoufox::cli::error_kind::PROFILE_DIR_UNSUPPORTED;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn old_daemon(response: &str, args: &[&str], socket_from_env: bool) -> (Output, serde_json::Value) {
    let (output, mut requests) = old_daemon_exchanges(&[response], args, socket_from_env);
    (output, requests.remove(0))
}

fn old_daemon_exchanges(
    responses: &[&str],
    args: &[&str],
    socket_from_env: bool,
) -> (Output, Vec<serde_json::Value>) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let responses: Vec<_> = responses
        .iter()
        .map(|response| format!("{response}\n"))
        .collect();
    let worker = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for response in responses {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "client did not connect");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            requests.push(serde_json::from_str(&line).unwrap());
        }
        requests
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_camoufox"));
    command.env_remove("CAMOUFOX_SOCKET");
    if socket_from_env {
        command.env("CAMOUFOX_SOCKET", &socket);
    } else {
        command.arg("--socket").arg(&socket);
    }
    let output = command.args(args).output().unwrap();
    (output, worker.join().unwrap())
}

const OLD_LAUNCH: &str =
    r#"{"ok":true,"data":{"instance_id":"00000001","version":"test","pid":123}}"#;

#[test]
fn persistent_launch_rejects_old_daemon_in_both_output_modes() {
    for json in [false, true] {
        let mut args = vec!["launch", "--profile-dir", "/absolute/profile"];
        if json {
            args.insert(0, "--json");
        }
        let (output, requests) =
            old_daemon_exchanges(&[OLD_LAUNCH, r#"{"ok":true}"#], &args, false);
        assert_eq!(
            requests[0]["params"]["profile_dir"],
            "/absolute/profile",
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            requests[1],
            serde_json::json!({"method":"Stop","params":{"instance_id":"00000001"}}),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(1),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if json {
            let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                response,
                serde_json::json!({"ok": false, "error": PROFILE_DIR_UNSUPPORTED, "kind": "daemon"}),
                "stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            assert!(
                output.stdout.is_empty(),
                "stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stderr),
                format!("error: {PROFILE_DIR_UNSUPPORTED}\n"),
                "stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn temporary_launch_accepts_old_daemon() {
    let (output, _) = old_daemon(OLD_LAUNCH, &["--json", "launch"], false);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["data"]["instance_id"],
        "00000001",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn persistent_launch_accepts_confirmed_profile_and_preserves_daemon_errors() {
    for (response, code) in [
        (
            r#"{"ok":true,"data":{"instance_id":"00000001","profile_dir":"/canonical/profile"}}"#,
            0,
        ),
        (
            r#"{"ok":false,"error":"invalid argument: profile directory already in use"}"#,
            1,
        ),
    ] {
        let (output, _) = old_daemon(
            response,
            &["--json", "launch", "--profile-dir", "/absolute/profile"],
            false,
        );
        assert_eq!(
            output.status.code(),
            Some(code),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let expected: serde_json::Value = serde_json::from_str(response).unwrap();
        assert_eq!(
            actual["ok"],
            expected["ok"],
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            actual["data"],
            expected["data"],
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            actual["error"],
            expected["error"],
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn errors_from_old_daemon_get_kinds_without_changing_messages() {
    for (message, kind) in [
        ("page p1 was closed", "page_closed"),
        ("selector not found: #missing", "selector_not_found"),
    ] {
        let response = serde_json::json!({"ok":false,"error":message}).to_string();
        let (output, _) = old_daemon(&response, &["--json", "ping"], false);
        assert_eq!(
            output.status.code(),
            Some(1),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            actual,
            serde_json::json!({"ok":false,"error":message,"kind":kind}),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn daemon_provided_unknown_kind_is_preserved() {
    let response = r#"{"ok":false,"error":"page p1 was closed","kind":"future_kind"}"#;
    let (output, _) = old_daemon(response, &["--json", "ping"], false);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        serde_json::from_str::<serde_json::Value>(response).unwrap(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn client_honours_socket_environment_default() {
    let (output, request) = old_daemon(r#"{"ok":true}"#, &["--json", "ping"], true);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{:?}; stderr: {}",
        output,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        request["method"],
        "Ping",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn persistent_launch_reports_instance_when_cleanup_fails() {
    // Exercise a daemon rejection and a malformed response (client transport/protocol error).
    for stop_response in [r#"{"ok":false,"error":"cleanup refused"}"#, "invalid JSON"] {
        let (output, requests) = old_daemon_exchanges(
            &[OLD_LAUNCH, stop_response],
            &["--json", "launch", "--profile-dir", "/absolute/profile"],
            false,
        );
        assert_eq!(
            requests[1]["method"],
            "Stop",
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            requests[1]["params"]["instance_id"],
            "00000001",
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(1),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let message = response["error"].as_str().unwrap();
        assert!(
            message.starts_with(PROFILE_DIR_UNSUPPORTED),
            "{message}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            message.contains("failed to stop instance 00000001: "),
            "{message}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            response["kind"],
            "daemon",
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn persistent_launch_without_instance_id_reports_cleanup_impossible() {
    let (output, _) = old_daemon(
        r#"{"ok":true,"data":{}}"#,
        &["--json", "launch", "--profile-dir", "/absolute/profile"],
        false,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        response,
        serde_json::json!({
            "ok": false,
            "error": format!("{PROFILE_DIR_UNSUPPORTED}; missing instance_id in launch response; could not stop browser"),
            "kind": "daemon"
        }),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn humanize_profile_is_resolved_against_client_cwd() {
    let (output, request) = old_daemon(
        OLD_LAUNCH,
        &["launch", "--humanize-profile", "./profile.json"],
        false,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = std::path::PathBuf::from(request["params"]["humanize_profile"].as_str().unwrap());
    assert!(path.is_absolute(), "{path:?}");
    assert_eq!(
        path,
        std::env::current_dir().unwrap().join("./profile.json")
    );
}
