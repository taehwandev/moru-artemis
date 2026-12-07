// owner: on-device panel power helper (push + app_process run); allowed
// imports: crate::adb, power::device; forbidden imports: crate::mcp,
// crate::elements; callers/tests: power::guard, tests below; verification:
// cargo test + real-device check.

use std::time::Duration;

use tokio::time::sleep;

use super::device::DeviceProbe;
use crate::adb::AdbClient;

const HELPER_JAR: &[u8] = include_bytes!("../../assets/moru-panel-helper.jar");
const HELPER_CLASS: &str = "moru.artemis.PanelPower";
/// Time for the system display state to settle after a wake before we power
/// the panel back down; otherwise the system wake overrides our mode.
const WAKE_SETTLE: Duration = Duration::from_millis(400);

fn helper_remote_path() -> String {
    // FNV-1a so a rebuilt helper lands at a new path and is pushed again.
    let mut hash: u32 = 0x811c_9dc5;
    for b in HELPER_JAR {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("/data/local/tmp/moru-artemis-panel-{hash:08x}.jar")
}

fn parse_helper_output(out: &str) -> Result<(), String> {
    let line = out
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.starts_with("ok ") {
        Ok(())
    } else {
        Err(format!(
            "panel power helper failed: {}",
            if line.is_empty() { "no output" } else { line }
        ))
    }
}

/// Push the helper once per device and server run; `ready` caches the check.
async fn ensure_helper(adb: &AdbClient, serial: &str, ready: &mut bool) -> Result<String, String> {
    let remote = helper_remote_path();
    if *ready {
        return Ok(remote);
    }
    let present = adb
        .shell(serial, &format!("ls {remote} 2>/dev/null"), 10)
        .await
        .map(|o| o.trim() == remote)
        .unwrap_or(false);
    if !present {
        // Drop helpers from older builds before pushing this one.
        let _ = adb
            .shell(serial, "rm -f /data/local/tmp/moru-artemis-panel-*.jar", 10)
            .await;
        let local =
            std::env::temp_dir().join(format!("moru-artemis-panel-{}.jar", std::process::id()));
        std::fs::write(&local, HELPER_JAR)
            .map_err(|e| format!("failed to stage panel helper: {e}"))?;
        let pushed = adb.push(serial, &local, &remote).await;
        let _ = std::fs::remove_file(&local);
        pushed?;
    }
    *ready = true;
    Ok(remote)
}

pub struct PanelHelper;

impl PanelHelper {
    /// Pause after a wake before powering the panel down again.
    pub async fn settle_after_wake() {
        sleep(WAKE_SETTLE).await;
    }

    pub async fn apply(
        adb: &AdbClient,
        serial: &str,
        ready: &mut bool,
        off: bool,
    ) -> Result<(), String> {
        let remote = ensure_helper(adb, serial, ready).await?;
        let arg = if off { "off" } else { "on" };
        let cmd = format!("CLASSPATH={remote} app_process / {HELPER_CLASS} {arg}");
        let out = adb.shell(serial, &cmd, 15).await?;
        parse_helper_output(&out)
    }

    /// Power the panel down and confirm SurfaceFlinger no longer reports it on;
    /// one retry covers a system display-state change landing just after our call.
    pub async fn power_down(adb: &AdbClient, serial: &str, ready: &mut bool) -> Result<(), String> {
        for attempt in 0..2 {
            if attempt > 0 {
                sleep(WAKE_SETTLE).await;
            }
            Self::apply(adb, serial, ready, true).await?;
            if DeviceProbe::panel_mode(adb, serial).await != "on" {
                return Ok(());
            }
        }
        Err("Panel stayed on after the power-off request".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_output_and_path() {
        assert!(parse_helper_output("ok off displays=1\n").is_ok());
        let err = parse_helper_output("error java.lang.NoSuchMethodException: x\n").unwrap_err();
        assert!(err.contains("NoSuchMethodException"));
        assert!(parse_helper_output("").is_err());
        let path = helper_remote_path();
        assert!(path.starts_with("/data/local/tmp/moru-artemis-panel-") && path.ends_with(".jar"));
        assert_eq!(&HELPER_JAR[..2], b"PK");
    }
}
