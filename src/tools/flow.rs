// owner: src/tools (opt-in flow recording); allowed imports: std, serde, serde_json, tokio;
// forbidden imports: crate::adb, super::super::ios; callers/tests: tools/mod.rs, mod tests;
// verification: cargo test tools::flow + replay on a device.
//! Record the tool calls an agent made and save them as a replayable flow.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::fs;

/// Tool calls that change or check app state; reads such as snapshot are not recorded.
pub(crate) const RECORDED: [&str; 7] = [
    "launch_app",
    "tap",
    "type",
    "scroll",
    "wait",
    "assert",
    "press_key",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub tool: String,
    /// Arguments with `device` removed and refs replaced by their locators.
    pub args: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Flow {
    pub name: String,
    /// The device the flow was recorded on; replay may target another.
    pub device: String,
    /// The app the steps targeted, filled into replayed steps that omit `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub steps: Vec<Step>,
}

/// The flow being recorded, if any.
#[derive(Default)]
pub(crate) struct Recorder(Option<Flow>);

impl Recorder {
    pub fn start(&mut self, name: &str) -> Result<(), String> {
        valid_name(name)?;
        self.0 = Some(Flow {
            name: name.into(),
            device: String::new(),
            app: None,
            steps: vec![],
        });
        Ok(())
    }

    pub fn is_recording(&self) -> bool {
        self.0.is_some()
    }

    pub fn push(&mut self, device: &str, app: Option<&str>, tool: &str, args: Map<String, Value>) {
        if let Some(flow) = self.0.as_mut() {
            if flow.device.is_empty() {
                flow.device = device.into();
            }
            if flow.app.is_none() {
                flow.app = app.map(str::to_string);
            }
            flow.steps.push(Step {
                tool: tool.into(),
                args,
            });
        }
    }

    /// Stop recording and save the flow; returns its path and step count.
    pub async fn stop(&mut self) -> Result<(PathBuf, usize), String> {
        let flow = self.0.take().ok_or("No flow is being recorded")?;
        let path = path(&flow.name)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&flow).map_err(|e| e.to_string())?;
        fs::write(&path, text).await.map_err(|e| e.to_string())?;
        Ok((path, flow.steps.len()))
    }
}

pub(crate) async fn load(name: &str) -> Result<Flow, String> {
    let path = path(name)?;
    let text = fs::read_to_string(&path)
        .await
        .map_err(|e| format!("Could not read flow {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Invalid flow {}: {e}", path.display()))
}

fn valid_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    ok.then_some(())
        .ok_or_else(|| "name must be 1-64 letters, digits, - or _".into())
}

fn path(name: &str) -> Result<PathBuf, String> {
    valid_name(name)?;
    let dir = match std::env::var_os("ARTEMIS_FLOW_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".moru-artemis/flows"),
    };
    Ok(dir.join(format!("{name}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_cannot_escape_the_flow_dir() {
        for bad in ["", "../x", "a/b", "a.json", &"x".repeat(65)] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
        assert!(valid_name("login_smoke-2").is_ok());
    }

    #[tokio::test]
    async fn recorder_saves_and_loads_steps() {
        let dir = std::env::temp_dir().join(format!("artemis-flow-{}", std::process::id()));
        std::env::set_var("ARTEMIS_FLOW_DIR", &dir);
        let mut rec = Recorder::default();
        assert!(rec.stop().await.is_err());
        rec.start("smoke").unwrap();
        let args = json!({"text": "Settings"}).as_object().unwrap().clone();
        rec.push("emulator-5554", Some("a.b"), "tap", args.clone());
        let (_, count) = rec.stop().await.unwrap();
        assert_eq!(count, 1);
        let flow = load("smoke").await.unwrap();
        assert_eq!(flow.device, "emulator-5554");
        assert_eq!(flow.app.as_deref(), Some("a.b"));
        assert_eq!(
            flow.steps,
            vec![Step {
                tool: "tap".into(),
                args
            }]
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
