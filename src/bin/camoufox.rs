//! Camoufox CLI binary entrypoint.

use clap::{CommandFactory, Parser};

use camoufox::cli::client::send_request;
use camoufox::cli::commands::{Cli, Command, RecordAction, ReplayAction};
use camoufox::cli::error_kind::{ErrorKind, PROFILE_DIR_UNSUPPORTED};
use camoufox::cli::ipc::DaemonRequest;
use camoufox::cli::output::print_response;
use camoufox::cli::socket::socket_path;

fn main() {
    let cli = Cli::parse();
    let sock = socket_path(cli.socket.as_deref());

    match cli.command {
        Command::Serve => {
            env_logger::init();
            if let Err(e) = camoufox::cli::daemon::run(&sock, true) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }

        Command::Record { action } => {
            let request = match action {
                RecordAction::Start {
                    instance_id,
                    page_id,
                    dir,
                    urls,
                } => DaemonRequest::RecordStart {
                    instance_id,
                    page_id,
                    dir,
                    urls,
                },
                RecordAction::Stop {
                    instance_id,
                    page_id,
                } => DaemonRequest::RecordStop {
                    instance_id,
                    page_id,
                },
            };
            run_client(&sock, &request, cli.json);
        }
        Command::Replay { action } => {
            let request = match action {
                ReplayAction::Start {
                    instance_id,
                    page_id,
                    dir,
                    match_body,
                } => DaemonRequest::ReplayStart {
                    instance_id,
                    page_id,
                    dir,
                    match_body,
                },
                ReplayAction::Stop {
                    instance_id,
                    page_id,
                } => DaemonRequest::ReplayStop {
                    instance_id,
                    page_id,
                },
            };
            run_client(&sock, &request, cli.json);
        }

        Command::Launch {
            no_humanize,
            humanize_profile,
            headed,
            executable,
            downloads_dir,
            bypass_csp,
            dialogs,
            profile_dir,
        } => {
            let humanize_profile = humanize_profile.map(|p| {
                absolute_output_path(&p.to_string_lossy())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|e| {
                        print_client_result(
                            Err(format!("io error: resolve humanize profile path: {e}")),
                            cli.json,
                        );
                        std::process::exit(1);
                    })
            });
            let persistent = profile_dir.is_some();
            let request = DaemonRequest::Launch {
                no_humanize,
                humanize_profile,
                headless: Some(!headed),
                executable,
                downloads_dir,
                bypass_csp,
                dialogs: dialogs.into(),
                profile_dir: profile_dir.map(|p| p.to_string_lossy().into_owned()),
            };
            let result = send_request(&sock, &request).and_then(|response| {
                if persistent && response.ok
                    && response.data.as_ref().and_then(|data| data.get("profile_dir")).is_none()
                {
                    let Some(instance_id) = response.data.as_ref()
                        .and_then(|data| data.get("instance_id"))
                        .and_then(serde_json::Value::as_str)
                    else {
                        return Err(format!("{PROFILE_DIR_UNSUPPORTED}; missing instance_id in launch response; could not stop browser"));
                    };
                    let stop = DaemonRequest::Stop { instance_id: instance_id.to_owned() };
                    let cleanup = send_request(&sock, &stop).and_then(|response| {
                        if response.ok {
                            Ok(())
                        } else {
                            Err(response.error.unwrap_or_else(|| "daemon rejected stop".into()))
                        }
                    });
                    return Err(match cleanup {
                        Ok(()) => PROFILE_DIR_UNSUPPORTED.to_owned(),
                        Err(error) => format!("{PROFILE_DIR_UNSUPPORTED}; failed to stop instance {instance_id}: {error}"),
                    });
                }
                Ok(response)
            });
            print_client_result(result, cli.json);
        }

        Command::Dialog {
            instance_id,
            page_id,
            action,
            text,
        } => {
            let action = match action {
                camoufox::cli::commands::DialogAction::Accept => "accept",
                camoufox::cli::commands::DialogAction::Dismiss => "dismiss",
            };
            run_client(
                &sock,
                &DaemonRequest::Dialog {
                    instance_id,
                    page_id,
                    action: action.into(),
                    text,
                },
                cli.json,
            );
        }

        Command::List => {
            run_client(&sock, &DaemonRequest::List, cli.json);
        }

        Command::Stop { instance_id } => {
            run_client(&sock, &DaemonRequest::Stop { instance_id }, cli.json);
        }

        Command::NewPage { instance_id } => {
            run_client(&sock, &DaemonRequest::NewPage { instance_id }, cli.json);
        }

        Command::Navigate {
            instance_id,
            page_id,
            url,
            timeout,
            wait_until,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Navigate {
                    instance_id,
                    page_id,
                    url,
                    timeout_secs: timeout,
                    wait_until,
                },
                cli.json,
            );
        }

        Command::Evaluate {
            instance_id,
            page_id,
            expression,
            main_world,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Evaluate {
                    instance_id,
                    page_id,
                    expression,
                    main_world,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        // `click <inst> <page> <x> <y>` (two numbers) keeps the original
        // coordinate behavior; `click <inst> <page> <selector>` is the new
        // selector form.
        Command::Click {
            instance_id,
            page_id,
            target,
            y,
            timeout,
            frames,
        } => {
            let request = match y {
                Some(y) => match target.parse::<i32>() {
                    Ok(x) => DaemonRequest::Click {
                        instance_id,
                        page_id,
                        x,
                        y,
                        timeout_secs: timeout,
                    },
                    Err(_) => fail(
                        cli.json,
                        &format!(
                            "X coordinate must be an integer when a Y coordinate is given \
                             (got {target:?}); for a selector click, omit the Y argument"
                        ),
                    ),
                },
                None => DaemonRequest::ClickSelector {
                    instance_id,
                    page_id,
                    selector: target,
                    timeout_secs: timeout,
                    frames,
                },
            };
            run_client(&sock, &request, cli.json);
        }

        Command::Screenshot {
            instance_id,
            page_id,
            output,
            format,
            quality,
            selector,
            clip,
            timeout,
        } => {
            let output = output.map(|p| {
                absolute_output_path(&p).unwrap_or_else(|e| {
                    fail_with_kind(
                        cli.json,
                        &format!("io error: resolve screenshot path: {e}"),
                        ErrorKind::Io,
                        1,
                    )
                })
            });
            let clip = match clip.as_deref().map(parse_clip) {
                Some(Ok(rect)) => Some(rect),
                Some(Err(e)) => fail(cli.json, &e),
                None => None,
            };
            run_client(
                &sock,
                &DaemonRequest::Screenshot {
                    instance_id,
                    page_id,
                    format: Some(format),
                    quality,
                    path: output,
                    selector,
                    clip,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Shutdown => {
            run_client(&sock, &DaemonRequest::Shutdown, cli.json);
        }

        Command::Ping => {
            run_client(&sock, &DaemonRequest::Ping, cli.json);
        }

        Command::Cookies { instance_id } => {
            run_client(&sock, &DaemonRequest::Cookies { instance_id }, cli.json);
        }

        // -------------------------------------------------------------------
        // Reading
        // -------------------------------------------------------------------
        Command::Text {
            instance_id,
            page_id,
            selector,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Text {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Html {
            instance_id,
            page_id,
            selector,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Html {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Links {
            instance_id,
            page_id,
            selector,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Links {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Data {
            instance_id,
            page_id,
            og,
            jsonld,
            meta,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Data {
                    instance_id,
                    page_id,
                    og,
                    jsonld,
                    meta,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        // -------------------------------------------------------------------
        // Navigation / waiting
        // -------------------------------------------------------------------
        Command::Url {
            instance_id,
            page_id,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Url {
                    instance_id,
                    page_id,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Back {
            instance_id,
            page_id,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Back {
                    instance_id,
                    page_id,
                },
                cli.json,
            );
        }

        Command::Forward {
            instance_id,
            page_id,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Forward {
                    instance_id,
                    page_id,
                },
                cli.json,
            );
        }

        Command::Reload {
            instance_id,
            page_id,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Reload {
                    instance_id,
                    page_id,
                },
                cli.json,
            );
        }

        Command::Wait {
            instance_id,
            page_id,
            selector,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Wait {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        // -------------------------------------------------------------------
        // Cookies / headers
        // -------------------------------------------------------------------
        Command::Cookie {
            instance_id,
            page_id,
            pair,
            url,
            domain,
            path,
            secure,
            http_only,
            timeout,
        } => {
            let (name, value) = match split_once_trimmed(&pair, '=') {
                Some(parts) => parts,
                None => fail(
                    cli.json,
                    &format!("cookie must be `name=value` (got {pair:?})"),
                ),
            };
            run_client(
                &sock,
                &DaemonRequest::SetCookie {
                    instance_id,
                    page_id,
                    name,
                    value,
                    url,
                    domain,
                    path,
                    secure,
                    http_only,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Header {
            instance_id,
            page_id,
            pair,
        } => {
            let (name, value) = match split_once_trimmed(&pair, ':') {
                Some(parts) => parts,
                None => fail(
                    cli.json,
                    &format!("header must be `Name: value` (got {pair:?})"),
                ),
            };
            run_client(
                &sock,
                &DaemonRequest::SetHeader {
                    instance_id,
                    page_id,
                    name,
                    value,
                },
                cli.json,
            );
        }

        // -------------------------------------------------------------------
        // Interaction
        // -------------------------------------------------------------------
        Command::Fill {
            instance_id,
            page_id,
            selector,
            value,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Fill {
                    instance_id,
                    page_id,
                    selector,
                    value,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Upload {
            instance_id,
            page_id,
            selector,
            paths,
            frames,
            timeout,
        } => {
            let paths = paths
                .iter()
                .map(|path| {
                    absolute_output_path(path).unwrap_or_else(|e| {
                        fail_with_kind(
                            cli.json,
                            &format!("io error: resolve upload path: {e}"),
                            ErrorKind::Io,
                            1,
                        )
                    })
                })
                .collect();
            run_client(
                &sock,
                &DaemonRequest::Upload {
                    instance_id,
                    page_id,
                    selector,
                    paths,
                    frames,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Type {
            instance_id,
            page_id,
            text,
            frames,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Type {
                    instance_id,
                    page_id,
                    text,
                    frames,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Press {
            instance_id,
            page_id,
            key,
            frames,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Press {
                    instance_id,
                    page_id,
                    key,
                    frames,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::Hover {
            instance_id,
            page_id,
            selector,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Hover {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Select {
            instance_id,
            page_id,
            selector,
            value,
            timeout,
            frames,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Select {
                    instance_id,
                    page_id,
                    selector,
                    value,
                    timeout_secs: timeout,
                    frames,
                },
                cli.json,
            );
        }

        Command::Scroll {
            instance_id,
            page_id,
            selector,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Scroll {
                    instance_id,
                    page_id,
                    selector,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        // -------------------------------------------------------------------
        // Tabs
        // -------------------------------------------------------------------
        Command::Tabs {
            instance_id,
            timeout,
        } => {
            run_client(
                &sock,
                &DaemonRequest::Tabs {
                    instance_id,
                    timeout_secs: timeout,
                },
                cli.json,
            );
        }

        Command::CloseTab {
            instance_id,
            page_id,
        } => {
            run_client(
                &sock,
                &DaemonRequest::CloseTab {
                    instance_id,
                    page_id,
                },
                cli.json,
            );
        }

        Command::Downloads { instance_id, wait } => {
            run_client(
                &sock,
                &DaemonRequest::Downloads {
                    instance_id,
                    wait_secs: wait,
                },
                cli.json,
            );
        }

        Command::External(args) => {
            dispatch_external(&sock, &args, cli.json);
        }
    }
}

/// Dispatches an external subcommand or exits with clap's unrecognized subcommand error.
fn dispatch_external(sock: &std::path::Path, args: &[String], json_mode: bool) -> ! {
    if let Some(binary) = args
        .first()
        .and_then(|name| camoufox::cli::commands::find_external_subcommand(name))
    {
        let path = std::path::absolute(sock).unwrap_or_else(|e| {
            eprintln!("error: io error: failed to resolve daemon socket: {e}");
            std::process::exit(1);
        });
        let mut command = std::process::Command::new(&binary);
        command
            .args(&args[1..])
            .env("CAMOUFOX_SOCKET", path.as_os_str());
        if json_mode {
            command.env("CAMOUFOX_JSON", "1");
        } else {
            command.env_remove("CAMOUFOX_JSON");
        }
        let mut attempt = 1;
        let child = loop {
            match command.spawn() {
                Ok(child) => break Ok(child),
                Err(error) => match external_spawn_retry_delay(&error, attempt) {
                    Some(delay) => {
                        std::thread::sleep(delay);
                        attempt += 1;
                    }
                    None => break Err(error),
                },
            }
        };
        let status = child
            .and_then(|mut child| child.wait())
            .unwrap_or_else(|e| {
                eprintln!("error: failed to execute external subcommand: {e}");
                std::process::exit(1);
            });

        #[cfg(unix)]
        let exit_code = {
            use std::os::unix::process::ExitStatusExt;
            status
                .code()
                .or_else(|| status.signal().map(|s| 128 + s))
                .unwrap_or(1)
        };
        #[cfg(not(unix))]
        let exit_code = status.code().unwrap_or(1);

        std::process::exit(exit_code);
    }

    // Reparse the original argv so clap supplies its native error and suggestions.
    Cli::command()
        // The derive-configured value parser would re-enable external subcommands.
        .external_subcommand_value_parser(None)
        .allow_external_subcommands(false)
        .try_get_matches()
        .expect_err("unresolved external subcommands must be rejected by clap")
        .exit();
}

/// Delay before retrying a transient external-command spawn failure.
fn external_spawn_retry_delay(error: &std::io::Error, attempt: u32) -> Option<std::time::Duration> {
    #[cfg(unix)]
    if (1..5).contains(&attempt) && error.raw_os_error() == Some(libc::ETXTBSY) {
        return Some(std::time::Duration::from_millis(u64::from(attempt) * 10));
    }
    #[cfg(not(unix))]
    let _ = (error, attempt);
    None
}

/// Split `s` on the first `sep`, trimming whitespace around both halves.
///
/// Returns `None` when `sep` is absent or the key half is empty.
fn split_once_trimmed(s: &str, sep: char) -> Option<(String, String)> {
    let (name, value) = s.split_once(sep)?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name.to_string(), value.trim().to_string()))
}

/// Resolve file paths against the client's cwd, not the daemon's.
fn absolute_output_path(path: &str) -> std::io::Result<String> {
    let path = std::path::Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(absolute.to_string_lossy().into_owned())
}

/// Parse a `x,y,width,height` clip string into four floats.
fn parse_clip(s: &str) -> Result<[f64; 4], String> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(format!(
            "--clip needs 4 comma-separated numbers `x,y,width,height` (got {s:?})"
        ));
    }
    let mut out = [0.0f64; 4];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p
            .parse::<f64>()
            .map_err(|_| format!("--clip component {p:?} is not a number"))?;
    }
    if out[2] <= 0.0 || out[3] <= 0.0 {
        return Err("--clip width and height must be positive".to_string());
    }
    Ok(out)
}

/// Report a client-side argument error and exit, honouring `--json`.
fn fail(json_mode: bool, message: &str) -> ! {
    fail_with_kind(json_mode, message, ErrorKind::InvalidArgument, 2)
}

fn fail_with_kind(json_mode: bool, message: &str, kind: ErrorKind, exit_code: i32) -> ! {
    if json_mode {
        let mut resp = camoufox::cli::ipc::DaemonResponse::err(message);
        resp.kind = Some(kind.as_str().into());
        println!(
            "{}",
            serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".into())
        );
    } else {
        eprintln!("error: {message}");
    }
    std::process::exit(exit_code);
}

fn run_client(sock: &std::path::Path, request: &DaemonRequest, json_mode: bool) {
    print_client_result(send_request(sock, request), json_mode);
}

fn print_client_result(
    result: Result<camoufox::cli::ipc::DaemonResponse, String>,
    json_mode: bool,
) {
    match result {
        Ok(response) => {
            let ok = response.ok;
            print_response(&response, json_mode);
            if !ok {
                std::process::exit(1);
            }
        }
        Err(e) => {
            if json_mode {
                let resp = camoufox::cli::ipc::DaemonResponse::err(&e);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".into())
                );
            } else {
                eprintln!("error: {e}");
            }
            std::process::exit(1);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_paths_resolve_against_client_cwd() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            absolute_output_path("shots/page.png").unwrap(),
            cwd.join("shots/page.png").to_string_lossy()
        );
        let absolute = cwd.join("absolute.png");
        assert_eq!(
            absolute_output_path(absolute.to_str().unwrap()).unwrap(),
            absolute.to_string_lossy()
        );
    }

    #[test]
    fn upload_requires_paths_and_accepts_nested_frames_and_timeout() {
        assert!(Cli::try_parse_from(["camoufox", "upload", "i", "p1", "input"]).is_err());
        let cli = Cli::try_parse_from([
            "camoufox",
            "upload",
            "i",
            "p1",
            "host >>> input",
            "fixture.txt",
            "second.pdf",
            "--frame",
            "#outer",
            "--frame",
            "#inner",
            "--timeout",
            "17",
        ])
        .unwrap();
        match cli.command {
            Command::Upload {
                paths,
                frames,
                timeout,
                ..
            } => {
                assert_eq!(paths, ["fixture.txt", "second.pdf"]);
                assert_eq!(frames, ["#outer", "#inner"]);
                assert_eq!(timeout, 17);
            }
            _ => panic!("expected upload command"),
        }
        let cli =
            Cli::try_parse_from(["camoufox", "upload", "i", "p1", "input", "fixture.txt"]).unwrap();
        assert!(matches!(cli.command, Command::Upload { timeout: 30, .. }));
    }

    #[cfg(unix)]
    #[test]
    fn external_spawn_retries_text_file_busy_with_bounded_backoff() {
        let error = std::io::Error::from_raw_os_error(libc::ETXTBSY);
        for (attempt, milliseconds) in [(1, 10), (2, 20), (3, 30), (4, 40)] {
            assert_eq!(
                external_spawn_retry_delay(&error, attempt),
                Some(std::time::Duration::from_millis(milliseconds))
            );
        }
        for attempt in [0, 5, 6, u32::MAX] {
            assert_eq!(external_spawn_retry_delay(&error, attempt), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn external_spawn_does_not_retry_other_errors() {
        for code in [libc::EACCES, libc::ENOENT, libc::ENOEXEC, libc::EINTR] {
            let error = std::io::Error::from_raw_os_error(code);
            assert_eq!(external_spawn_retry_delay(&error, 1), None);
        }
        let error = std::io::Error::other("Text file busy");
        assert_eq!(external_spawn_retry_delay(&error, 1), None);
    }

    #[test]
    fn serve_rejects_removed_foreground_flag() {
        assert!(Cli::try_parse_from(["camoufox", "serve"]).is_ok());
        assert!(Cli::try_parse_from(["camoufox", "serve", "--foreground"]).is_err());
    }

    /// `name=value` / `Name: value` pairs split on the FIRST separator, so a
    /// value may itself contain one (e.g. a URL in a header value).
    #[test]
    fn split_once_trimmed_splits_on_first_separator() {
        assert_eq!(
            split_once_trimmed("session=abc123", '='),
            Some(("session".into(), "abc123".into()))
        );
        assert_eq!(
            split_once_trimmed("Referer: https://a.example/x?y=1", ':'),
            Some(("Referer".into(), "https://a.example/x?y=1".into()))
        );
        // Surrounding whitespace is trimmed from both halves.
        assert_eq!(
            split_once_trimmed(" X-Test :  hello ", ':'),
            Some(("X-Test".into(), "hello".into()))
        );
        // An empty value is legal (clears a header / sets an empty cookie).
        assert_eq!(
            split_once_trimmed("empty=", '='),
            Some(("empty".into(), String::new()))
        );
    }

    /// A pair with no separator, or with an empty name, is rejected so the
    /// user gets an argument error instead of a confusing daemon-side failure.
    #[test]
    fn split_once_trimmed_rejects_malformed_pairs() {
        assert_eq!(split_once_trimmed("nopair", '='), None);
        assert_eq!(split_once_trimmed("=value", '='), None);
        assert_eq!(split_once_trimmed("  : value", ':'), None);
    }

    /// `--clip` accepts four numbers, with or without spaces.
    #[test]
    fn parse_clip_accepts_four_numbers() {
        assert_eq!(parse_clip("0,0,300,120").unwrap(), [0.0, 0.0, 300.0, 120.0]);
        assert_eq!(
            parse_clip(" 1.5 , 2 , 30.25 , 40 ").unwrap(),
            [1.5, 2.0, 30.25, 40.0]
        );
    }

    /// Malformed clips are rejected client-side with an actionable message.
    #[test]
    fn parse_clip_rejects_malformed_input() {
        assert!(parse_clip("bogus").unwrap_err().contains("4 comma"));
        assert!(parse_clip("1,2,3").unwrap_err().contains("4 comma"));
        assert!(parse_clip("1,2,x,4").unwrap_err().contains("not a number"));
        assert!(parse_clip("0,0,0,100").unwrap_err().contains("positive"));
        assert!(parse_clip("0,0,100,-1").unwrap_err().contains("positive"));
    }

    #[test]
    fn cli_parses_repeatable_frame_flag_for_all_commands() {
        let test_cases = [
            (
                vec![
                    "camoufox", "text", "inst1", "p1", "--frame", "#f1", "--frame", "#f2",
                ],
                "text",
            ),
            (
                vec![
                    "camoufox", "html", "inst1", "p1", "--frame", "#f1", "--frame", "#f2",
                ],
                "html",
            ),
            (
                vec![
                    "camoufox", "links", "inst1", "p1", "--frame", "#f1", "--frame", "#f2",
                ],
                "links",
            ),
            (
                vec![
                    "camoufox", "click", "inst1", "p1", "button", "--frame", "#f1", "--frame",
                    "#f2",
                ],
                "click",
            ),
            (
                vec![
                    "camoufox", "fill", "inst1", "p1", "input", "val", "--frame", "#f1", "--frame",
                    "#f2",
                ],
                "fill",
            ),
            (
                vec![
                    "camoufox", "type", "inst1", "p1", "hello", "--frame", "#f1", "--frame", "#f2",
                ],
                "type",
            ),
            (
                vec![
                    "camoufox", "press", "inst1", "p1", "Enter", "--frame", "#f1", "--frame", "#f2",
                ],
                "press",
            ),
            (
                vec![
                    "camoufox", "hover", "inst1", "p1", "a", "--frame", "#f1", "--frame", "#f2",
                ],
                "hover",
            ),
            (
                vec![
                    "camoufox", "select", "inst1", "p1", "select", "opt", "--frame", "#f1",
                    "--frame", "#f2",
                ],
                "select",
            ),
            (
                vec![
                    "camoufox",
                    "wait",
                    "inst1",
                    "p1",
                    "--selector",
                    "div",
                    "--frame",
                    "#f1",
                    "--frame",
                    "#f2",
                ],
                "wait",
            ),
            (
                vec![
                    "camoufox", "evaluate", "inst1", "p1", "1+1", "--frame", "#f1", "--frame",
                    "#f2",
                ],
                "evaluate",
            ),
        ];

        for (args, name) in test_cases {
            let cli =
                Cli::try_parse_from(args).unwrap_or_else(|e| panic!("failed to parse {name}: {e}"));
            let frames = match cli.command {
                Command::Text { frames, .. }
                | Command::Html { frames, .. }
                | Command::Links { frames, .. }
                | Command::Click { frames, .. }
                | Command::Fill { frames, .. }
                | Command::Type { frames, .. }
                | Command::Press { frames, .. }
                | Command::Hover { frames, .. }
                | Command::Select { frames, .. }
                | Command::Wait { frames, .. }
                | Command::Evaluate { frames, .. } => frames,
                _ => panic!("unexpected command variant for {name}"),
            };
            assert_eq!(frames, vec!["#f1", "#f2"], "frames for {name}");
        }
    }
}
