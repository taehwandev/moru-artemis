// owner: src/ios (physical iPhone/iPad adapter); allowed imports: std, tokio, serde_json, uuid, super;
// forbidden imports: crate::adb, crate::elements; callers/tests: ios/mod.rs, ios/runner.rs, mod tests;
// verification: cargo test ios + live run against a paired device.
//! Physical iOS devices through Xcode's `devicectl` and signing defaults.

use std::net::IpAddr;

use serde_json::{json, Value};

use super::{temp_png, xcrun};

/// Seconds allowed for a `devicectl` call; a cold tunnel connect takes several.
const DEVICECTL_SECS: u64 = 45;

/// Physical iPhone/iPad operations through `devicectl` and Xcode signing defaults.
pub(super) struct PhysicalDevice;

impl PhysicalDevice {
    /// Paired physical iOS devices from `devicectl list devices`.
    pub(super) async fn devices() -> Result<Vec<Value>, String> {
        let output = devicectl(&["list", "devices", "-j", "-", "-q"]).await?;
        let value: Value = serde_json::from_slice(&output).map_err(|e| e.to_string())?;
        let list = value["result"]["devices"]
            .as_array()
            .ok_or("Missing devicectl device list")?;
        Ok(list.iter().filter_map(summary).collect())
    }

    pub(super) async fn launch(udid: &str, bundle: &str) -> Result<(), String> {
        devicectl(&[
            "device", "process", "launch", "--device", udid, bundle, "-q",
        ])
        .await
        .map(drop)
    }

    pub(super) async fn screenshot(udid: &str) -> Result<Vec<u8>, String> {
        temp_png(|path| async move {
            devicectl(&[
                "device",
                "capture",
                "screenshot",
                "--device",
                udid,
                "--destination",
                &path,
                "-q",
            ])
            .await
            .map(drop)
        })
        .await
    }

    pub(super) async fn tunnel_address(udid: &str) -> Result<IpAddr, String> {
        let output = devicectl(&[
            "device", "info", "details", "--device", udid, "-j", "-", "-q",
        ])
        .await?;
        let value: Value = serde_json::from_slice(&output).map_err(|e| e.to_string())?;
        value["result"]["connectionProperties"]["tunnelIPAddress"]
            .as_str()
            .and_then(|address| address.parse().ok())
            .ok_or_else(|| "The device has no CoreDevice tunnel; connect and unlock it".into())
    }

    pub(super) async fn development_team() -> Result<String, String> {
        if let Ok(team) = std::env::var("ARTEMIS_IOS_DEVELOPMENT_TEAM") {
            return valid_team(&team).then_some(team).ok_or_else(|| {
                "ARTEMIS_IOS_DEVELOPMENT_TEAM must be a 10-character team ID".into()
            });
        }
        let output = tokio::process::Command::new("defaults")
            .args([
                "read",
                "com.apple.dt.Xcode",
                "IDEProvisioningTeamByIdentifier",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("Could not read Xcode accounts: {e}"))?;
        single_team(&String::from_utf8_lossy(&output.stdout))
    }
}

/// One `devicectl` record as a tool result, or `None` unless it is a physical iOS device.
fn summary(device: &Value) -> Option<Value> {
    let hardware = &device["hardwareProperties"];
    let properties = &device["deviceProperties"];
    let connection = &device["connectionProperties"];
    if hardware["reality"] != "physical" || hardware["platform"] != "iOS" {
        return None;
    }
    Some(json!({
        "udid": hardware["udid"].as_str()?,
        "name": properties["name"],
        "model": hardware["marketingName"],
        "os_version": properties["osVersionNumber"],
        "developer_mode": properties["developerModeStatus"],
        "pairing_state": connection["pairingState"],
        "transport": connection["transportType"],
    }))
}

/// The device's CoreDevice tunnel address, connecting the tunnel if needed.
///
/// Resolving `<udid>.coredevice.local` waits seconds on the missing IPv4
/// record, and the address changes whenever the tunnel is re-established.
/// The Apple development team that signs the runner for a device.
///
/// `ARTEMIS_IOS_DEVELOPMENT_TEAM` wins; otherwise the single team signed in to
/// Xcode is used. Several teams need the explicit choice.
fn single_team(defaults: &str) -> Result<String, String> {
    let mut teams: Vec<&str> = defaults
        .lines()
        .filter_map(|line| line.trim().strip_prefix("teamID = "))
        .map(|rest| rest.trim_end_matches(';').trim_matches('"'))
        .filter(|team| valid_team(team))
        .collect();
    teams.sort_unstable();
    teams.dedup();
    match teams.as_slice() {
        [team] => Ok((*team).to_string()),
        [] => Err(
            "No development team in Xcode; add an account in Xcode Settings > Accounts \
                   or set ARTEMIS_IOS_DEVELOPMENT_TEAM"
                .into(),
        ),
        _ => Err(format!(
            "Xcode has several development teams ({}); set ARTEMIS_IOS_DEVELOPMENT_TEAM",
            teams.join(", ")
        )),
    }
}

fn valid_team(team: &str) -> bool {
    team.len() == 10
        && team
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

async fn devicectl(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut full = vec!["devicectl"];
    full.extend_from_slice(args);
    xcrun(&full, DEVICECTL_SECS).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_team_requires_exactly_one_xcode_team() {
        let one = "{\n    \"a@b\" = (\n        {\n            teamID = T6W3HA8EUZ;\n            teamName = \"X\";\n        }\n    );\n}";
        assert_eq!(single_team(one).unwrap(), "T6W3HA8EUZ");
        assert!(single_team("").unwrap_err().contains("No development team"));
        let two = "teamID = AAAAAAAAAA;\nteamID = BBBBBBBBBB;\nteamID = AAAAAAAAAA;";
        assert!(single_team(two).unwrap_err().contains("several"));
    }

    #[test]
    fn summary_keeps_only_physical_ios_devices() {
        let physical = json!({
            "hardwareProperties": {"reality": "physical", "platform": "iOS",
                "udid": "00008110-000A1B2C3D4E5F60", "marketingName": "iPhone 16 Pro Max"},
            "deviceProperties": {"name": "Phone", "osVersionNumber": "27.3"},
            "connectionProperties": {"pairingState": "paired", "transportType": "wired"}
        });
        assert_eq!(
            summary(&physical).unwrap()["udid"],
            "00008110-000A1B2C3D4E5F60"
        );
        let mut simulated = physical.clone();
        simulated["hardwareProperties"]["reality"] = json!("simulated");
        assert!(summary(&simulated).is_none());
    }
}
