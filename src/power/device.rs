// owner: DeviceProbe, the adb queries for power/panel state and the wake step;
// allowed imports: crate::adb, power::{state, wakefulness}; forbidden imports:
// crate::mcp, crate::elements; callers/tests: power::panel, power::guard,
// tests below; verification: cargo test + real-device check.

use std::time::{Duration, Instant};

use tokio::time::sleep;

use super::state::PowerSnapshot;
use super::wakefulness::Wakefulness;
use crate::adb::AdbClient;

const STATE_CMD: &str = "dumpsys power | grep 'mWakefulness='; \
                         dumpsys window policy | grep -A3 'KeyguardServiceDelegate'";
const PANEL_CMD: &str = "dumpsys SurfaceFlinger | grep 'powerMode='";
const WAKE_TIMEOUT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);

pub struct DeviceProbe;

impl DeviceProbe {
    pub async fn snapshot(adb: &AdbClient, serial: &str) -> Result<PowerSnapshot, String> {
        let out = adb.shell(serial, STATE_CMD, 10).await?;
        Ok(PowerSnapshot::parse(&out))
    }

    pub async fn panel_mode(adb: &AdbClient, serial: &str) -> String {
        match adb.shell(serial, PANEL_CMD, 10).await {
            Ok(out) => Self::parse_panel_mode(&out),
            Err(_) => "unknown".to_string(),
        }
    }

    /// Summarize SurfaceFlinger `powerMode=` lines: "on" when any physical
    /// panel is on, "off" when all are off, otherwise the first reported mode
    /// (for example "doze" for always-on display), "unknown" when absent.
    pub fn parse_panel_mode(text: &str) -> String {
        let modes: Vec<String> = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("powerMode="))
            .map(|m| m.trim().to_ascii_lowercase())
            .collect();
        if modes.is_empty() {
            "unknown".to_string()
        } else if modes.iter().any(|m| m == "on") {
            "on".to_string()
        } else if modes.iter().all(|m| m == "off") {
            "off".to_string()
        } else {
            modes[0].clone()
        }
    }

    /// Wake the device if it is asleep, dozing or dreaming, then refuse when
    /// the lock screen is up. Returns the final snapshot and whether we woke it.
    pub async fn wake(adb: &AdbClient, serial: &str) -> Result<(PowerSnapshot, bool), String> {
        let mut snap = Self::snapshot(adb, serial).await?;
        let mut woke = false;
        if snap.wakefulness != Wakefulness::Awake {
            adb.press_key(serial, "KEYCODE_WAKEUP").await?;
            woke = true;
            let deadline = Instant::now() + WAKE_TIMEOUT;
            loop {
                sleep(POLL).await;
                snap = Self::snapshot(adb, serial).await?;
                if snap.wakefulness == Wakefulness::Awake || Instant::now() >= deadline {
                    break;
                }
            }
            if snap.wakefulness != Wakefulness::Awake {
                return Err(format!(
                    "Device did not wake up within {}s (wakefulness={})",
                    WAKE_TIMEOUT.as_secs(),
                    snap.wakefulness.as_str()
                ));
            }
        }
        if snap.locked() {
            return Err(PowerSnapshot::LOCKED_MESSAGE.to_string());
        }
        Ok((snap, woke))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_surfaceflinger_power_mode() {
        assert_eq!(DeviceProbe::parse_panel_mode("    powerMode=Off\n"), "off");
        assert_eq!(
            DeviceProbe::parse_panel_mode("    powerMode=On\n    powerMode=Off\n"),
            "on"
        );
        assert_eq!(
            DeviceProbe::parse_panel_mode("    powerMode=Doze\n"),
            "doze"
        );
        assert_eq!(DeviceProbe::parse_panel_mode("nothing here"), "unknown");
    }
}
