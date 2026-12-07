// owner: per-device screen-off mode state and the pre-tool wake guard;
// allowed imports: crate::adb, power::{device, panel}; forbidden imports:
// crate::mcp, crate::elements; callers/tests: mcp.rs, power::tool, main.rs
// shutdown; verification: cargo test + real-device check.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::device::DeviceProbe;
use super::panel::PanelHelper;
use super::wakefulness::Wakefulness;
use crate::adb::AdbClient;

const STAY_ON_KEY: &str = "stay_on_while_plugged_in";
/// AC | USB | wireless: keep the device awake while plugged in during the mode.
const STAY_ON_ALL: &str = "7";
const READY_CACHE: Duration = Duration::from_millis(1000);

#[derive(Debug, Default)]
struct DeviceState {
    screen_off: bool,
    stay_on_original: Option<String>,
    helper_ready: bool,
    last_ready: Option<Instant>,
}

#[derive(Clone, Default)]
pub struct PowerGuard {
    devices: Arc<Mutex<HashMap<String, DeviceState>>>,
}

impl PowerGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run before every device tool: wake a sleeping device (keeping the panel
    /// off in screen-off mode) and refuse with guidance when it is locked.
    pub async fn ensure_ready(&self, adb: &AdbClient, serial: &str) -> Result<(), String> {
        let serial = AdbClient::validate_serial(serial)?;
        let mut devices = self.devices.lock().await;
        let state = devices.entry(serial.clone()).or_default();
        if state.last_ready.is_some_and(|t| t.elapsed() < READY_CACHE) {
            return Ok(());
        }
        let (_, woke) = DeviceProbe::wake(adb, &serial).await?;
        if woke && state.screen_off {
            PanelHelper::settle_after_wake().await;
            PanelHelper::power_down(adb, &serial, &mut state.helper_ready).await?;
        }
        state.last_ready = Some(Instant::now());
        Ok(())
    }

    pub async fn status(&self, adb: &AdbClient, serial: &str) -> Result<Value, String> {
        let serial = AdbClient::validate_serial(serial)?;
        let devices = self.devices.lock().await;
        let enabled = devices.get(&serial).is_some_and(|s| s.screen_off);
        status_value(adb, &serial, enabled).await
    }

    /// Turn panel-off mode on or off for one device.
    pub async fn set_screen_off(
        &self,
        adb: &AdbClient,
        serial: &str,
        enabled: bool,
    ) -> Result<Value, String> {
        let serial = AdbClient::validate_serial(serial)?;
        let mut devices = self.devices.lock().await;
        let state = devices.entry(serial.clone()).or_default();
        if enabled {
            DeviceProbe::wake(adb, &serial).await?;
            keep_awake_while_plugged(adb, &serial, state).await?;
            state.screen_off = true;
            if let Err(err) = PanelHelper::power_down(adb, &serial, &mut state.helper_ready).await {
                restore_device(adb, &serial, state).await;
                return Err(err);
            }
            state.last_ready = Some(Instant::now());
        } else {
            restore_device(adb, &serial, state).await;
        }
        status_value(adb, &serial, state.screen_off).await
    }

    /// Restore every device left in panel-off mode (server shutdown).
    pub async fn restore_all(&self, adb: &AdbClient) {
        let mut devices = self.devices.lock().await;
        for (serial, state) in devices.iter_mut() {
            restore_device(adb, serial, state).await;
        }
    }
}

async fn status_value(adb: &AdbClient, serial: &str, enabled: bool) -> Result<Value, String> {
    let snap = DeviceProbe::snapshot(adb, serial).await?;
    let panel = DeviceProbe::panel_mode(adb, serial).await;
    Ok(json!({
        "device_serial": serial,
        "screen_off_mode": enabled,
        "panel": panel,
        "wakefulness": snap.wakefulness.as_str(),
        "keyguard_locked": snap.locked(),
    }))
}

/// Set "stay awake while plugged in" only when it is off, remembering the
/// original value so restore_device can put it back.
async fn keep_awake_while_plugged(
    adb: &AdbClient,
    serial: &str,
    state: &mut DeviceState,
) -> Result<(), String> {
    if state.stay_on_original.is_some() {
        return Ok(());
    }
    let current = adb
        .shell(serial, &format!("settings get global {STAY_ON_KEY}"), 10)
        .await?
        .trim()
        .to_string();
    if current == "0" || current == "null" || current.is_empty() {
        let put = format!("settings put global {STAY_ON_KEY} {STAY_ON_ALL}");
        adb.shell(serial, &put, 10).await?;
        state.stay_on_original = Some("0".to_string());
    }
    Ok(())
}

/// Return the panel to the system-requested state and undo stay-awake.
async fn restore_device(adb: &AdbClient, serial: &str, state: &mut DeviceState) {
    if state.screen_off {
        // Only force the panel on when the system wants it on (Awake); a
        // sleeping device already has the panel off and must stay that way.
        if let Ok(snap) = DeviceProbe::snapshot(adb, serial).await {
            if snap.wakefulness == Wakefulness::Awake {
                let _ = PanelHelper::apply(adb, serial, &mut state.helper_ready, false).await;
            }
        }
        state.screen_off = false;
    }
    if let Some(original) = state.stay_on_original.take() {
        let put = format!("settings put global {STAY_ON_KEY} {original}");
        let _ = adb.shell(serial, &put, 10).await;
    }
    state.last_ready = None;
}
