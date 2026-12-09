// owner: src/tools/logs (platform log stream commands); allowed imports: std, tokio, crate::adb,
// crate::mcp::ios, super::format; forbidden imports: crate::perf, crate::comparison;
// callers/tests: logs/mod.rs, mod tests; verification: cargo test tools::logs::source + live device check.
//! Build the per-platform command whose output a capture stores.
//!
//! - iOS device: `devicectl device process launch --terminate-existing --console`
//!   with `OS_ACTIVITY_DT_MODE=YES`, so `os_log`/`Logger` lines reach the console.
//!   This relaunches the app.
//! - iOS Simulator: `simctl launch --console --terminate-running-process` with
//!   the same variable passed through `SIMCTL_CHILD_`.
//! - Android: `logcat -v threadtime` limited to the app's pid (launching the
//!   app first when it is not running), or the whole log without an app.

use std::time::Duration;

use tokio::{process::Command, time::sleep};

use super::format::Format;
use crate::adb::AdbClient;
use crate::mcp::ios::{bundle_id, Target};

const DT_MODE: &str = r#"{"OS_ACTIVITY_DT_MODE":"YES"}"#;
/// Recent app lines logcat replays before following.
const ANDROID_BACKLOG: &str = "500";

/// A stream command and the format of its lines.
pub(crate) struct Source {
    pub(crate) command: Command,
    pub(crate) format: Format,
}

impl Source {
    pub(crate) fn ios(target: &Target, bundle: &str) -> Result<Self, String> {
        let bundle = bundle_id(bundle)?;
        let mut command = Command::new("xcrun");
        match target {
            Target::Device(udid) => {
                command.args(["devicectl", "device", "process", "launch", "--device", udid]);
                command.args([
                    "--terminate-existing",
                    "--console",
                    "--environment-variables",
                ]);
                command.args([DT_MODE, bundle]);
            }
            Target::Simulator(udid) => {
                command.args([
                    "simctl",
                    "launch",
                    "--console",
                    "--terminate-running-process",
                ]);
                command.args([udid.as_str(), bundle]);
                command.env("SIMCTL_CHILD_OS_ACTIVITY_DT_MODE", "YES");
            }
        }
        Ok(Self {
            command,
            format: Format::Ios,
        })
    }

    pub(crate) async fn android(
        adb: &AdbClient,
        serial: &str,
        app: Option<&str>,
    ) -> Result<Self, String> {
        let mut args = vec!["logcat", "-v", "threadtime"];
        let pid_arg;
        match app {
            Some(app) => {
                pid_arg = format!("--pid={}", app_pid(adb, serial, app).await?);
                args.extend(["-T", ANDROID_BACKLOG, &pid_arg]);
            }
            None => args.extend(["-T", "1"]),
        }
        Ok(Self {
            command: adb.stream_command(serial, &args)?,
            format: Format::Android,
        })
    }
}

/// The running app's pid, launching it first when it is not running.
async fn app_pid(adb: &AdbClient, serial: &str, app: &str) -> Result<u32, String> {
    if !valid_package(app) {
        return Err("app must be a valid Android package name".into());
    }
    let pidof = format!("pidof {app} || true");
    if let Some(pid) = first_pid(&adb.shell(serial, &pidof, 10).await?) {
        return Ok(pid);
    }
    adb.launch_app(serial, app).await?;
    for _ in 0..20 {
        sleep(Duration::from_millis(250)).await;
        if let Some(pid) = first_pid(&adb.shell(serial, &pidof, 10).await?) {
            return Ok(pid);
        }
    }
    Err(format!("{app} did not start; no pid to read logs from"))
}

fn valid_package(app: &str) -> bool {
    !app.is_empty()
        && app.contains('.')
        && app
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_')
}

/// The first pid in `pidof` output (it lists one per process, newest first).
fn first_pid(out: &str) -> Option<u32> {
    out.split_whitespace().find_map(|p| p.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(source: &Source) -> Vec<String> {
        let std = source.command.as_std();
        std::iter::once(std.get_program())
            .chain(std.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn ios_device_relaunches_with_console_and_dt_mode() {
        let target = Target::parse("00008140-001C2C1C0EE1401C").unwrap();
        let source = Source::ios(&target, "app.thdev.moru.mobile").unwrap();
        assert_eq!(
            args(&source).join(" "),
            "xcrun devicectl device process launch --device 00008140-001C2C1C0EE1401C \
--terminate-existing --console --environment-variables {\"OS_ACTIVITY_DT_MODE\":\"YES\"} \
app.thdev.moru.mobile"
        );
        assert_eq!(source.format, Format::Ios);
        assert!(Source::ios(&target, "bad id").is_err());
    }

    #[test]
    fn ios_simulator_passes_dt_mode_through_simctl_child() {
        let target = Target::parse("2580AF8A-A230-4F73-ACD6-683D5F5B8DDC").unwrap();
        let source = Source::ios(&target, "a.b").unwrap();
        assert!(args(&source)
            .join(" ")
            .starts_with("xcrun simctl launch --console --terminate-running-process 2580AF8A"));
        let envs: Vec<_> = source.command.as_std().get_envs().collect();
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].0, "SIMCTL_CHILD_OS_ACTIVITY_DT_MODE");
    }

    #[tokio::test]
    async fn android_without_app_follows_new_lines_only() {
        let adb = AdbClient::new();
        let source = Source::android(&adb, "emulator-5554", None).await.unwrap();
        let joined = args(&source).join(" ");
        assert!(
            joined.ends_with("-s emulator-5554 logcat -v threadtime -T 1"),
            "{joined}"
        );
        assert_eq!(source.format, Format::Android);
    }

    #[test]
    fn pidof_output_and_package_names() {
        assert_eq!(first_pid("12345 678\n"), Some(12345));
        assert_eq!(first_pid(""), None);
        assert!(valid_package("app.thdev.moru"));
        for bad in ["", "nodot", "a.b;rm", "a.b c"] {
            assert!(!valid_package(bad), "{bad}");
        }
    }
}
