mod runner;

use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::{fs, process::Command, time::timeout};
use uuid::Uuid;

use super::{image_result, json_result, opt_i64, req_str};

use runner::Runner;

#[derive(Clone, Default)]
pub(super) struct Simulator(Runner);

const TOOLS: [(&str, &str); 6] = [
    (
        "ios_devices",
        "List available iOS Simulators and their UDIDs",
    ),
    (
        "ios_launch_app",
        "Launch an installed app on a booted iOS Simulator",
    ),
    ("ios_screenshot", "Capture a booted iOS Simulator as a PNG"),
    (
        "ios_find_element",
        "Find an element by exact accessibility identifier",
    ),
    (
        "ios_tap_element",
        "Tap a unique, hittable accessibility identifier",
    ),
    (
        "ios_wait_for_element",
        "Wait for an exact accessibility identifier to appear",
    ),
];

impl Simulator {
    pub(super) fn definitions() -> impl Iterator<Item = Value> {
        TOOLS.into_iter().map(|(name, description)| {
            let mut properties = Map::new();
            let mut required = vec![];
            for key in ["simulator_udid", "bundle_id", "accessibility_id"] {
                let applies = match key {
                    "simulator_udid" => name != "ios_devices",
                    "bundle_id" => name != "ios_devices" && name != "ios_screenshot",
                    _ => name.ends_with("_element"),
                };
                if applies {
                    properties.insert(key.into(), json!({"type": "string", "minLength": 1}));
                    required.push(key);
                }
            }
            if name == "ios_wait_for_element" {
                properties.insert(
                    "timeout_ms".into(),
                    json!({
                        "type": "integer", "minimum": 0, "maximum": 10000, "default": 3000
                    }),
                );
            }
            json!({"name": name, "description": description, "inputSchema": {
                "type": "object", "properties": properties, "required": required
            }})
        })
    }

    pub(super) fn handles(name: &str) -> bool {
        TOOLS.iter().any(|(tool, _)| *tool == name)
    }

    pub(super) async fn call(
        &self,
        name: &str,
        args: &Map<String, Value>,
    ) -> Result<Value, String> {
        if !cfg!(target_os = "macos") {
            return Err("iOS Simulator tools require macOS and Xcode".into());
        }
        if name == "ios_devices" {
            return Ok(json_result(
                &json!({"devices": devices("available").await?}),
            ));
        }

        let udid = req_str(args, "simulator_udid")?;
        if udid.len() != 36 || Uuid::parse_str(udid).is_err() {
            return Err("simulator_udid must be an explicit Simulator UUID".into());
        }
        let udid = udid.to_ascii_uppercase();
        let bundle = match name {
            "ios_screenshot" => None,
            _ => Some(bundle_id(req_str(args, "bundle_id")?)?),
        };
        let request = if name.ends_with("_element") {
            let identifier = req_str(args, "accessibility_id")?;
            if identifier.trim().is_empty() || identifier.len() > 1024 {
                return Err("accessibility_id must contain 1–1024 bytes".into());
            }
            let timeout_ms = if name == "ios_wait_for_element" {
                opt_i64(args, "timeout_ms")?.unwrap_or(3000)
            } else {
                0
            };
            if !(0..=10_000).contains(&timeout_ms) {
                return Err("timeout_ms must be between 0 and 10000".into());
            }
            Some((
                json!({"operation": name, "bundle": bundle, "identifier": identifier,
                "timeoutMs": timeout_ms}),
                timeout_ms as u64,
            ))
        } else {
            None
        };

        match (name, bundle, request) {
            ("ios_screenshot", _, _) => {
                require_booted(&udid).await?;
                let png = screenshot(&udid).await?;
                Ok(image_result(&png, "image/png"))
            }
            ("ios_launch_app", Some(bundle), _) => {
                require_booted(&udid).await?;
                simctl(&["launch", &udid, bundle]).await?;
                Ok(json_result(
                    &json!({"simulator_udid": udid, "bundle_id": bundle}),
                ))
            }
            (_, _, Some((request, timeout_ms))) => {
                let result = self.0.execute(&udid, &request, timeout_ms).await?;
                Ok(json_result(&result))
            }
            _ => Err(format!("Unknown iOS tool: {name}")),
        }
    }

    pub(super) async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

fn bundle_id(bundle: &str) -> Result<&str, String> {
    if bundle.len() > 255
        || !bundle.contains('.')
        || bundle.split('.').any(|segment| {
            segment.is_empty()
                || !segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err("bundle_id must be an app bundle identifier".into());
    }
    Ok(bundle)
}

async fn require_booted(udid: &str) -> Result<(), String> {
    if devices("booted")
        .await?
        .iter()
        .any(|device| device["udid"] == udid)
    {
        Ok(())
    } else {
        Err("simulator_udid must name a booted iOS Simulator".into())
    }
}

async fn devices(filter: &str) -> Result<Vec<Value>, String> {
    let output = simctl(&["list", "-j", "devices", filter]).await?;
    let value: Value = serde_json::from_slice(&output).map_err(|e| e.to_string())?;
    let runtimes = value["devices"]
        .as_object()
        .ok_or("Missing simctl device list")?;
    Ok(runtimes
        .iter()
        .filter(|(runtime, _)| runtime.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-"))
        .filter_map(|(_, devices)| devices.as_array())
        .flatten()
        .filter(|device| device["isAvailable"] == true)
        .cloned()
        .collect())
}

async fn screenshot(udid: &str) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join(format!("moru-artemis-shot-{}", Uuid::new_v4()));
    let path = dir.join("screen.png");
    let output = path.to_str().ok_or("Screenshot path is not UTF-8")?;
    fs::create_dir(&dir).await.map_err(|e| e.to_string())?;
    let result = match simctl(&["io", udid, "screenshot", "--type=png", output]).await {
        Ok(_) => fs::read(&path).await.map_err(|e| e.to_string()),
        Err(error) => Err(error),
    };
    let _ = fs::remove_file(&path).await;
    let _ = fs::remove_dir(&dir).await;
    result
}

async fn simctl(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = timeout(
        Duration::from_secs(15),
        Command::new("xcrun")
            .arg("simctl")
            .args(args)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "simctl timed out".to_string())?
    .map_err(|e| format!("Could not run xcrun simctl: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "simctl failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}
