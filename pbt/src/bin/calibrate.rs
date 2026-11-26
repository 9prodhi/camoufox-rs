//! Interactive calibration: record human trials, then fit a reusable profile.
use camoufox::{
    api::{input::profile::HumanProfile, Browser, BrowserOptions, ContextOptions},
    config::LaunchConfig,
    process,
    protocol::client::Connection,
    transport::pipe::PipeTransport,
};
use camoufox_pbt::calibrate::{fit, to_profile, validate_by_generation, Trial};
use std::{
    error::Error,
    path::PathBuf,
    process::Child,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

// Clean up on every error path as well as successful completion.
struct Recorder {
    child: Option<Child>,
    profile: PathBuf,
}
impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn record(out: &str) -> Result<()> {
    let profile = std::env::temp_dir().join(format!(
        "camoufox-calibrate-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    std::fs::create_dir(&profile)?;
    let mut guard = Recorder {
        child: None,
        profile: profile.clone(),
    };
    let config = LaunchConfig {
        executable: std::env::var_os("CAMOUFOX_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| "camoufox".into()),
        profile_dir: Some(profile),
        headless: false,
        ..Default::default()
    };
    let launched = process::unix::spawn(&config)?;
    guard.child = Some(launched.child);
    process::readiness::wait_for_ready(guard.child.as_mut().unwrap(), config.timeout)?;
    let connection = Connection::new(Box::new(PipeTransport::new(
        launched.command_pipe,
        launched.response_pipe,
    )));
    let session = connection.root_session();
    let browser = Browser::connect(connection, session, BrowserOptions::default())?;
    let context = browser.new_context(ContextOptions::default())?;
    let frame = context.new_main_frame()?;
    let html = include_str!("../../fixtures/calibrate.html");
    let encoded: String = html.bytes().map(|b| format!("%{b:02X}")).collect();
    frame.navigate(
        &format!("data:text/html;charset=utf-8,{encoded}"),
        Default::default(),
        Duration::from_secs(30),
    )?;
    eprintln!(
        "Click Start, then acquire all 40 targets. Keep the browser open until trials are saved."
    );
    loop {
        let result = frame.evaluate(
            "document.querySelector('#rec')?.textContent || ''",
            Duration::from_secs(5),
        )?;
        let value = result
            .pointer("/result/value")
            .or_else(|| result.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !value.is_empty() {
            let trials: Vec<Trial> = serde_json::from_str(value)?;
            if trials.len() != 40 {
                return Err("recorder did not return 40 trials".into());
            }
            std::fs::write(out, serde_json::to_string_pretty(&trials)?)?;
            eprintln!("Saved 40 trials to {out}");
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = browser.close();
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["record", "--out", out] => record(out),
        ["fit", input, "--out", out] => {
            let trials: Vec<Trial> = serde_json::from_str(&std::fs::read_to_string(input)?)?;
            let fit = fit(&trials)?;
            let profile = to_profile(&fit, &HumanProfile::default());
            profile.validate()?;
            let error = validate_by_generation(&profile, &trials, 42)?;
            println!("{}", serde_json::to_string_pretty(&fit)?);
            println!("generation validation relative error: {error:.6}");
            std::fs::write(out, serde_json::to_string_pretty(&profile)?)?;
            Ok(())
        }
        _ => Err("usage: calibrate record --out trials.json | calibrate fit trials.json --out profile.json".into()),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("calibrate: {error}");
        std::process::exit(1);
    }
}
