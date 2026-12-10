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

use std::{collections::HashMap, future::Future, sync::Arc, time::Instant};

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
            "devices" => return self.devices(adb, args).await,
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

    /// `devices`: iOS (`simctl`/`devicectl`) is probed only when `platform`
    /// asks for it, so an Android-only run never wakes Xcode or CoreDevice.
    async fn devices(&self, adb: &AdbClient, args: &Map<String, Value>) -> Result<Value, String> {
        let scope = Scope::from_args(args)?;
        let ios_available = cfg!(target_os = "macos");
        let (out, notes) =
            list_devices(scope, ios_available, adb.devices(), || self.ios.devices()).await;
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

/// Which backends `devices` probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Android,
    Ios,
    All,
}

impl Scope {
    /// `platform`: `android` (default), `ios`, or `all`/`both`.
    fn from_args(args: &Map<String, Value>) -> Result<Self, String> {
        match args.get("platform").and_then(Value::as_str) {
            None | Some("android") => Ok(Self::Android),
            Some("ios") => Ok(Self::Ios),
            Some("all" | "both") => Ok(Self::All),
            Some(other) => Err(format!(
                "Unknown platform `{other}`; use android, ios or all"
            )),
        }
    }

    fn android(self) -> bool {
        matches!(self, Self::Android | Self::All)
    }

    fn ios(self) -> bool {
        matches!(self, Self::Ios | Self::All)
    }
}

/// Lists devices for `scope`. `ios` is only called (and its future only
/// built) when the scope includes iOS and the host can run it.
async fn list_devices<A, I, F>(
    scope: Scope,
    ios_available: bool,
    android: A,
    ios: I,
) -> (Vec<Value>, Vec<String>)
where
    A: Future<Output = Result<Vec<String>, String>>,
    I: FnOnce() -> F,
    F: Future<Output = Result<Vec<Value>, String>>,
{
    let mut out = vec![];
    let mut notes = vec![];
    if scope.android() {
        match android.await {
            Ok(serials) => out.extend(
                serials
                    .into_iter()
                    .map(|s| json!({"id": s, "platform": "android"})),
            ),
            Err(e) => notes.push(format!("android: {e}")),
        }
    }
    if scope.ios() {
        if ios_available {
            match ios().await {
                Ok(list) => out.extend(list),
                Err(e) => notes.push(format!("ios: {e}")),
            }
        } else {
            notes.push("ios: needs macOS".into());
        }
    } else {
        notes.push("ios: not probed; pass platform=ios or all".into());
    }
    (out, notes)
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

    fn spy_ios(
        calls: &Arc<std::sync::atomic::AtomicUsize>,
    ) -> impl FnOnce() -> std::future::Ready<Result<Vec<Value>, String>> {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Ok(vec![json!({"id": "SIM", "platform": "ios"})]))
        }
    }

    fn fake_android() -> std::future::Ready<Result<Vec<String>, String>> {
        std::future::ready(Ok(vec!["emulator-5554".into()]))
    }

    fn scope(args: Value) -> Result<Scope, String> {
        Scope::from_args(args.as_object().unwrap())
    }

    #[test]
    fn devices_scope_defaults_to_android() {
        assert_eq!(scope(json!({})).unwrap(), Scope::Android);
        assert_eq!(
            scope(json!({"platform": "android"})).unwrap(),
            Scope::Android
        );
        assert_eq!(scope(json!({"platform": "ios"})).unwrap(), Scope::Ios);
        assert_eq!(scope(json!({"platform": "all"})).unwrap(), Scope::All);
        assert_eq!(scope(json!({"platform": "both"})).unwrap(), Scope::All);
        assert!(scope(json!({"platform": "web"})).is_err());
    }

    #[tokio::test]
    async fn android_only_devices_never_call_ios() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (out, notes) =
            list_devices(Scope::Android, true, fake_android(), spy_ios(&calls)).await;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            out,
            vec![json!({"id": "emulator-5554", "platform": "android"})]
        );
        assert!(notes.iter().any(|n| n.contains("not probed")));
    }

    #[tokio::test]
    async fn ios_and_all_scopes_call_ios() {
        for (scope, len) in [(Scope::Ios, 1), (Scope::All, 2)] {
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (out, _) = list_devices(scope, true, fake_android(), spy_ios(&calls)).await;
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "{scope:?}"
            );
            assert_eq!(out.len(), len, "{scope:?}");
        }
    }

    #[tokio::test]
    async fn ios_scope_off_macos_reports_instead_of_calling() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (_, notes) = list_devices(Scope::Ios, false, fake_android(), spy_ios(&calls)).await;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(notes, vec!["ios: needs macOS".to_string()]);
    }
}
