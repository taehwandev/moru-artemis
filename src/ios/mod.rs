mod build;
mod device;
mod runner;
mod target;

use std::{future::Future, time::Duration};

use serde_json::{json, Value};
use tokio::{fs, process::Command, time::timeout};
use uuid::Uuid;

use device::PhysicalDevice;
use runner::Runner;
pub(crate) use target::Target;

/// iOS backend for Simulators and physical devices, sharing warm runners.
#[derive(Clone, Default)]
pub(crate) struct Ios(Runner);

impl Ios {
    /// Available Simulators and paired physical devices.
    pub(crate) async fn devices(&self) -> Result<Vec<Value>, String> {
        let mut out: Vec<Value> = simulators("available")
            .await?
            .into_iter()
            .map(|sim| {
                json!({"id": sim["udid"], "platform": "ios", "kind": "simulator",
                    "name": sim["name"], "state": sim["state"]})
            })
            .collect();
        for device in PhysicalDevice::devices().await? {
            out.push(
                json!({"id": device["udid"], "platform": "ios", "kind": "device",
                "name": device["name"], "model": device["model"], "os": device["os_version"],
                "state": device["pairing_state"]}),
            );
        }
        Ok(out)
    }

    pub(crate) async fn launch(&self, target: &Target, bundle: &str) -> Result<(), String> {
        let bundle = bundle_id(bundle)?;
        // A warm runner activates (or launches) the app in one request (~10-40 ms)
        // instead of a simctl/devicectl process (~0.2 s). A cold one is not started for this.
        if self.0.is_warm(target).await {
            return self.run(target, bundle, json!({"op": "activate"}), 0).await.map(drop);
        }
        match target {
            Target::Simulator(udid) => {
                require_booted(udid).await?;
                simctl(&["launch", udid, bundle]).await.map(drop)
            }
            Target::Device(udid) => PhysicalDevice::launch(udid, bundle).await,
        }
    }

    pub(crate) async fn screenshot(&self, target: &Target) -> Result<Vec<u8>, String> {
        match target {
            Target::Simulator(udid) => {
                require_booted(udid).await?;
                simulator_screenshot(udid).await
            }
            Target::Device(udid) => PhysicalDevice::screenshot(udid).await,
        }
    }

    /// One runner operation against `bundle`; `wait_ms` extends the request budget.
    pub(crate) async fn run(
        &self,
        target: &Target,
        bundle: &str,
        mut request: Value,
        wait_ms: u64,
    ) -> Result<Value, String> {
        request["bundle"] = json!(bundle_id(bundle)?);
        request["timeoutMs"] = json!(wait_ms);
        // ARTEMIS_IOS_TRACE=1 logs per-phase runner timings to stderr.
        if std::env::var_os("ARTEMIS_IOS_TRACE").is_some() {
            request["trace"] = json!(true);
        }
        self.0.execute(target, &request, wait_ms).await
    }

    pub(crate) async fn shutdown(&self) {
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
    fn bundle_id_accepts_reverse_dns_only() {
        assert!(bundle_id("app.thdev.moru.mobile").is_ok());
        for bad in ["", "nodot", "a..b", "a.b c", "a.b/c"] {
            assert!(bundle_id(bad).is_err(), "{bad}");
        }
    }
}
