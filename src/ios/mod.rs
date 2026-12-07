mod device;
mod runner;
mod target;

use std::{future::Future, time::Duration};

use serde_json::{json, Map, Value};
use tokio::{fs, process::Command, time::timeout};
use uuid::Uuid;

use super::{image_result, json_result, opt_i64, req_str};

use device::PhysicalDevice;
use runner::Runner;
pub(crate) use target::Target;

/// iOS tools for Simulators and physical devices, sharing one warm runner.
#[derive(Clone, Default)]
pub(super) struct Ios(Runner);

const TOOLS: [(&str, &str); 6] = [
    (
        "ios_devices",
        "List available iOS Simulators and paired physical iOS devices with their UDIDs",
    ),
    (
        "ios_launch_app",
        "Launch an installed app on a booted Simulator or connected iOS device",
    ),
    (
        "ios_screenshot",
        "Capture a booted Simulator or connected iOS device as a PNG",
    ),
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

impl Ios {
    pub(super) fn definitions() -> impl Iterator<Item = Value> {
        TOOLS.into_iter().map(|(name, description)| {
            let mut properties = Map::new();
            let mut required = vec![];
            for key in ["udid", "bundle_id", "accessibility_id"] {
                let applies = match key {
                    "udid" => name != "ios_devices",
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
            return Err("iOS tools require macOS and Xcode".into());
        }
        if name == "ios_devices" {
            return Ok(json_result(&json!({
                "simulators": simulators("available").await?,
                "devices": PhysicalDevice::devices().await?,
            })));
        }

        let target = Target::parse(req_str(args, "udid")?)?;
        let bundle = match name {
            "ios_screenshot" => None,
            _ => Some(bundle_id(req_str(args, "bundle_id")?)?),
        };
        match (name, bundle) {
            ("ios_screenshot", _) => {
                let png = match &target {
                    Target::Simulator(udid) => {
                        require_booted(udid).await?;
                        simulator_screenshot(udid).await?
                    }
                    Target::Device(udid) => PhysicalDevice::screenshot(udid).await?,
                };
                Ok(image_result(&png, "image/png"))
            }
            ("ios_launch_app", Some(bundle)) => {
                match &target {
                    Target::Simulator(udid) => {
                        require_booted(udid).await?;
                        simctl(&["launch", udid, bundle]).await?;
                    }
                    Target::Device(udid) => PhysicalDevice::launch(udid, bundle).await?,
                }
                Ok(json_result(
                    &json!({"udid": target.udid(), "bundle_id": bundle}),
                ))
            }
            (_, Some(bundle)) if name.ends_with("_element") => {
                let (request, timeout_ms) = element_request(name, bundle, args)?;
                let result = self.0.execute(&target, &request, timeout_ms).await?;
                Ok(json_result(&result))
            }
            _ => Err(format!("Unknown iOS tool: {name}")),
        }
    }

    pub(super) async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

fn element_request(
    name: &str,
    bundle: &str,
    args: &Map<String, Value>,
) -> Result<(Value, u64), String> {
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
    Ok((
        json!({"operation": name, "bundle": bundle, "identifier": identifier,
        "timeoutMs": timeout_ms}),
        timeout_ms as u64,
    ))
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
    if simulators("booted")
        .await?
        .iter()
        .any(|device| device["udid"] == udid)
    {
        Ok(())
    } else {
        Err("udid must name a booted iOS Simulator".into())
    }
}

async fn simulators(filter: &str) -> Result<Vec<Value>, String> {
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

async fn simulator_screenshot(udid: &str) -> Result<Vec<u8>, String> {
    temp_png(|path| async move {
        simctl(&["io", udid, "screenshot", "--type=png", &path])
            .await
            .map(drop)
    })
    .await
}

/// Run `capture` with a fresh temporary PNG path and return the file's bytes.
async fn temp_png<F, Fut>(capture: F) -> Result<Vec<u8>, String>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let dir = std::env::temp_dir().join(format!("moru-artemis-shot-{}", Uuid::new_v4()));
    let path = dir.join("screen.png");
    let output = path
        .to_str()
        .ok_or("Screenshot path is not UTF-8")?
        .to_owned();
    fs::create_dir(&dir).await.map_err(|e| e.to_string())?;
    let result = match capture(output).await {
        Ok(()) => fs::read(&path).await.map_err(|e| e.to_string()),
        Err(error) => Err(error),
    };
    let _ = fs::remove_file(&path).await;
    let _ = fs::remove_dir(&dir).await;
    result
}

async fn simctl(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut full = vec!["simctl"];
    full.extend_from_slice(args);
    xcrun(&full, 15).await
}

/// Run `xcrun <args>` with a deadline and return stdout on success.
async fn xcrun(args: &[&str], secs: u64) -> Result<Vec<u8>, String> {
    let tool = args.first().copied().unwrap_or("xcrun");
    let output = timeout(
        Duration::from_secs(secs),
        Command::new("xcrun").args(args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| format!("{tool} timed out"))?
    .map_err(|e| format!("Could not run xcrun {tool}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{tool} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_request_bounds_wait() {
        let mut args = Map::new();
        args.insert("accessibility_id".into(), json!("gearshape"));
        args.insert("timeout_ms".into(), json!(10_001));
        assert!(element_request("ios_wait_for_element", "a.b", &args).is_err());
        args.insert("timeout_ms".into(), json!(250));
        let (request, wait) = element_request("ios_wait_for_element", "a.b", &args).unwrap();
        assert_eq!((request["timeoutMs"].as_i64(), wait), (Some(250), 250));
        assert_eq!(
            element_request("ios_tap_element", "a.b", &args).unwrap().1,
            0
        );
    }
}
