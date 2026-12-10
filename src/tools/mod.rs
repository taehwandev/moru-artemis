// owner: src/tools (cross-platform tool surface); allowed imports: crate::adb, super::ios, serde_json, tokio;
// forbidden imports: crate::perf, crate::comparison; callers/tests: mcp.rs, mod tests;
// verification: cargo test tools + the same scenario on Android, iOS Simulator and device.
//! One tool set for Android and iOS. The `device` id picks the backend: an iOS
//! Simulator UUID or hardware UDID goes to iOS, anything else to adb.

mod actions;
mod android;
mod flow;
mod logs;
mod model;
mod schema;
mod snapshot;

use std::{collections::HashMap, sync::Arc, time::Instant};

use serde_json::{json, Map, Value};
use tokio::sync::Mutex;

use super::ios::{Ios, Target};
use crate::adb::AdbClient;
use model::{Aim, Locator};

/// Where a call goes.
pub(crate) enum Platform {
    Android(String),
    Ios(Target),
}

impl Platform {
    fn parse(device: &str) -> Self {
        match Target::parse(device) {
            Ok(target) => Self::Ios(target),
            Err(_) => Self::Android(device.to_string()),
        }
    }
}

#[derive(Default)]
struct State {
    /// Locators from each device's latest snapshot, by ref position.
    refs: HashMap<String, Vec<Locator>>,
    /// The app each device last launched; the default `app`.
    apps: HashMap<String, String>,
    recorder: flow::Recorder,
}

/// The shared tools plus per-device state.
#[derive(Clone, Default)]
pub(crate) struct Tools {
    ios: Ios,
    logs: logs::Logs,
    state: Arc<Mutex<State>>,
}

/// Opt-in tool groups from `ARTEMIS_TOOLSETS` (comma-separated, e.g. `flow`).
fn flows_enabled() -> bool {
    std::env::var("ARTEMIS_TOOLSETS")
        .map(|v| v.split(',').any(|s| s.trim() == "flow"))
        .unwrap_or(false)
}

impl Tools {
    pub(crate) fn definitions() -> Vec<Value> {
        let mut names: Vec<&str> = schema::CORE.to_vec();
        if flows_enabled() {
            names.extend(schema::FLOW);
        }
        schema::definitions(&names)
    }

    pub(crate) fn handles(name: &str) -> bool {
        schema::CORE.contains(&name) || (flows_enabled() && schema::FLOW.contains(&name))
    }

    /// The Android serial a call targets, for the power guard.
    pub(crate) fn android_serial(args: &Map<String, Value>) -> Option<&str> {
        let device = device_arg(args).ok()?;
        matches!(Platform::parse(device), Platform::Android(_)).then_some(device)
    }

    pub(crate) async fn shutdown(&self) {
        self.logs.stop_all();
        self.ios.shutdown().await;
    }

    pub(crate) async fn call(
        &self,
        adb: &AdbClient,
        name: &str,
        args: &Map<String, Value>,
    ) -> Result<Value, String> {
        match name {
            "devices" => return self.devices(adb).await,
            "flow_record" => return self.flow_record(args).await,
            "flow_replay" => return self.flow_replay(adb, args).await,
            "logs" => return self.logs(adb, args).await,
            _ => {}
        }
        let device = device_arg(args)?.to_string();
        let platform = Platform::parse(&device);
        let aim = self.resolve_aim(&device, args).await?;
        let app = self.app_arg(&device, args).await;
        let ctx = actions::Ctx {
            adb,
            ios: &self.ios,
            platform: &platform,
            device: &device,
            app: app.clone(),
        };
        let result = actions::run(&ctx, name, args, aim.as_ref()).await?;
        let mut state = self.state.lock().await;
        if let Some(nodes) = result.refs {
            state.refs.insert(device.clone(), nodes);
        }
        if name == "launch_app" {
            if let Some(app) = app_from(args) {
                state.apps.insert(device.clone(), app.to_string());
            }
        }
        if state.recorder.is_recording() && flow::RECORDED.contains(&name) && result.passed {
            state.recorder.push(
                &device,
                app.as_deref(),
                name,
                recorded_args(args, aim.as_ref()),
            );
        }
        Ok(result.value)
    }

    async fn devices(&self, adb: &AdbClient) -> Result<Value, String> {
        let mut out = vec![];
        let mut notes = vec![];
        match adb.devices().await {
            Ok(serials) => out.extend(
                serials
                    .into_iter()
                    .map(|s| json!({"id": s, "platform": "android"})),
            ),
            Err(e) => notes.push(format!("android: {e}")),
        }
        if cfg!(target_os = "macos") {
            match self.ios.devices().await {
                Ok(list) => out.extend(list),
                Err(e) => notes.push(format!("ios: {e}")),
            }
        }
        Ok(super::json_result(&json!({"devices": out, "notes": notes})))
    }

    /// `logs`: a started capture also makes its app the device default.
    async fn logs(&self, adb: &AdbClient, args: &Map<String, Value>) -> Result<Value, String> {
        let device = device_arg(args)?.to_string();
        let platform = Platform::parse(&device);
        let app = self.app_arg(&device, args).await;
        let result = self
            .logs
            .call(adb, &platform, &device, app.clone(), args)
            .await?;
        if args.get("action").and_then(Value::as_str) == Some("start") {
            if let Some(app) = app {
                self.state.lock().await.apps.insert(device, app);
            }
        }
        Ok(result)
    }

    async fn resolve_aim(
        &self,
        device: &str,
        args: &Map<String, Value>,
    ) -> Result<Option<Aim>, String> {
        Ok(match Aim::from_args(args)? {
            Some(Aim::Ref(i)) => {
                let state = self.state.lock().await;
                let locator = state
                    .refs
                    .get(device)
                    .and_then(|refs| refs.get(i))
                    .ok_or("Unknown ref; take a snapshot of this device first")?;
                Some(Aim::Locate(locator.clone()))
            }
            other => other,
        })
    }

    async fn app_arg(&self, device: &str, args: &Map<String, Value>) -> Option<String> {
        match app_from(args) {
            Some(app) => Some(app.to_string()),
            None => self.state.lock().await.apps.get(device).cloned(),
        }
    }

    async fn flow_record(&self, args: &Map<String, Value>) -> Result<Value, String> {
        let mut state = self.state.lock().await;
        match args.get("action").and_then(Value::as_str) {
            Some("start") => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("name is required")?;
                state.recorder.start(name)?;
                Ok(super::json_result(&json!({"recording": name})))
            }
            Some("stop") => {
                let (path, steps) = state.recorder.stop().await?;
                Ok(super::json_result(&json!({"saved": path, "steps": steps})))
            }
            _ => Err("action must be start or stop".into()),
        }
    }

    /// Run a saved flow's steps in order; stop at the first failure.
    async fn flow_replay(
        &self,
        adb: &AdbClient,
        args: &Map<String, Value>,
    ) -> Result<Value, String> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .ok_or("name is required")?;
        let flow = flow::load(name).await?;
        let device = device_arg(args)
            .map(str::to_string)
            .unwrap_or(flow.device.clone());
        let mut report = vec![];
        let mut passed = true;
        for step in &flow.steps {
            let mut step_args = step.args.clone();
            step_args.insert("device".into(), json!(device));
            if let Some(app) = &flow.app {
                step_args.entry("app").or_insert_with(|| json!(app));
            }
            let started = Instant::now();
            let outcome = Box::pin(self.call(adb, &step.tool, &step_args)).await;
            let ms = started.elapsed().as_millis() as u64;
            let failed = match &outcome {
                Ok(value) => value["isError"] == true,
                Err(_) => true,
            };
            let mut entry = json!({"tool": step.tool, "ok": !failed, "ms": ms});
            if let Err(error) = &outcome {
                entry["error"] = json!(error);
            }
            report.push(entry);
            if failed {
                passed = false;
                break;
            }
        }
        let summary = json!({"flow": name, "device": device, "passed": passed,
            "steps_run": report.len(), "steps_total": flow.steps.len(), "steps": report});
        let mut result = super::json_result(&summary);
        result["isError"] = json!(!passed);
        Ok(result)
    }
}

/// `device`, or the legacy `device_serial`.
fn device_arg(args: &Map<String, Value>) -> Result<&str, String> {
    args.get("device")
        .or_else(|| args.get("device_serial"))
        .and_then(Value::as_str)
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| "device is required; call devices for ids".into())
}

/// `app`, or the legacy `package_name`.
fn app_from(args: &Map<String, Value>) -> Option<&str> {
    args.get("app")
        .or_else(|| args.get("package_name"))
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
}

/// What a flow stores: no device, and a ref replaced by the locator it named.
fn recorded_args(args: &Map<String, Value>, aim: Option<&Aim>) -> Map<String, Value> {
    let mut out: Map<String, Value> = args
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "device" | "device_serial" | "ref"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if args.contains_key("ref") {
        if let Some(Aim::Locate(locator)) = aim {
            if let Ok(Value::Object(fields)) = serde_json::to_value(locator) {
                out.extend(fields);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_follows_the_device_id_shape() {
        assert!(matches!(
            Platform::parse("emulator-5554"),
            Platform::Android(_)
        ));
        assert!(matches!(Platform::parse("R5CT12345"), Platform::Android(_)));
        assert!(matches!(
            Platform::parse("00008110-000A1B2C3D4E5F60"),
            Platform::Ios(_)
        ));
        assert!(matches!(
            Platform::parse("EB2DB54E-1334-4BFE-9FF7-BC4F96BE99A8"),
            Platform::Ios(_)
        ));
    }

    #[test]
    fn recorded_args_replace_refs_and_drop_devices() {
        let args = json!({"device": "x", "ref": "@e2", "text": "ignored-later"});
        let aim = Aim::Locate(Locator {
            id: Some("send".into()),
            ..Locator::default()
        });
        let out = recorded_args(args.as_object().unwrap(), Some(&aim));
        assert_eq!(out.get("id"), Some(&json!("send")));
        assert!(!out.contains_key("device") && !out.contains_key("ref"));
    }

    #[test]
    fn legacy_argument_names_are_accepted() {
        let args = json!({"device_serial": "emulator-5554", "package_name": "a.b"});
        let args = args.as_object().unwrap();
        assert_eq!(device_arg(args).unwrap(), "emulator-5554");
        assert_eq!(app_from(args), Some("a.b"));
    }
}
