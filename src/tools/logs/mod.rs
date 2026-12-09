// owner: src/tools/logs (the `logs` tool: start/read/stop per device); allowed imports: std, tokio,
// serde_json, crate::adb, super::Platform, submodules; forbidden imports: crate::perf, crate::comparison;
// callers/tests: tools/mod.rs, mod tests; verification: cargo test tools::logs + live device check.
//! `logs`: capture a running app's log lines from a device and read them back
//! with filters and a cursor. Captures run in background tasks; a read only
//! copies matching lines out of a bounded ring.

mod capture;
mod filter;
mod format;
mod line;
mod ring;
mod source;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{json, Map, Value};

use super::Platform;
use crate::adb::AdbClient;
use capture::Capture;
use filter::Filter;
use ring::MAX_LINES_LIMIT;
use source::Source;

/// Lines one read returns unless `max_lines` says otherwise.
const DEFAULT_MAX_LINES: usize = 200;

struct Entry {
    capture: Capture,
    /// The cursor after the latest read, for `since: "last"`.
    last: u64,
}

/// Per-device log captures.
#[derive(Clone, Default)]
pub(crate) struct Logs(Arc<Mutex<HashMap<String, Entry>>>);

impl Logs {
    pub(crate) async fn call(
        &self,
        adb: &AdbClient,
        platform: &Platform,
        device: &str,
        app: Option<String>,
        args: &Map<String, Value>,
    ) -> Result<Value, String> {
        match args.get("action").and_then(Value::as_str).unwrap_or("read") {
            "start" => {
                self.start(adb, platform, device, app).await?;
                self.read(device, &Map::new(), Since::At(0))
            }
            "read" => self.read(device, args, since_arg(args)?),
            "stop" => {
                let entry = self.entries().remove(device).ok_or_else(no_capture)?;
                Ok(crate::mcp::json_result(&json!({
                    "device": device, "stopped": true,
                    "lines_captured": entry.capture.lines()})))
            }
            _ => Err("action must be start, read or stop".into()),
        }
    }

    /// Stop every capture (server shutdown).
    pub(crate) fn stop_all(&self) {
        self.entries().clear();
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn start(
        &self,
        adb: &AdbClient,
        platform: &Platform,
        device: &str,
        app: Option<String>,
    ) -> Result<(), String> {
        // Replacing a capture drops (and kills) the old stream first.
        self.entries().remove(device);
        let (source, settle) = match platform {
            Platform::Ios(target) => {
                let app = app.as_deref().ok_or("app (bundle id) is required on iOS")?;
                (Source::ios(target, app)?, Duration::from_secs(8))
            }
            Platform::Android(serial) => (
                Source::android(adb, serial, app.as_deref()).await?,
                Duration::from_secs(3),
            ),
        };
        let capture = Capture::spawn(source.command, source.format, app, settle).await?;
        if let Some(exit) = capture.exit() {
            let (lines, ..) = capture.select(None, &Filter::default(), 20);
            let output: Vec<String> = lines.into_iter().map(|l| l.text).collect();
            return Err(format!("{exit}: {}", output.join("\n")));
        }
        self.entries()
            .insert(device.to_string(), Entry { capture, last: 0 });
        Ok(())
    }

    fn read(&self, device: &str, args: &Map<String, Value>, since: Since) -> Result<Value, String> {
        let filter = Filter::new(
            str_arg(args, "pattern")?,
            args.get("regex").and_then(Value::as_bool).unwrap_or(false),
            str_arg(args, "category")?,
        )?;
        let max = max_lines(args)?;
        let mut entries = self.entries();
        let entry = entries.get_mut(device).ok_or_else(no_capture)?;
        let since = match since {
            Since::Last => Some(entry.last),
            Since::Tail => None,
            Since::At(seq) => Some(seq),
        };
        let (lines, cursor, more, dropped) = entry.capture.select(since, &filter, max);
        entry.last = cursor;
        let exit = entry.capture.exit();
        let mut out = json!({
            "device": device, "app": entry.capture.app, "running": exit.is_none(),
            "cursor": cursor, "more": more, "dropped": dropped,
            "lines": lines.into_iter().map(|l| l.text).collect::<Vec<_>>(),
        });
        if let Some(exit) = exit {
            out["exit"] = json!(exit);
        }
        Ok(crate::mcp::json_result(&out))
    }
}

/// Where a read starts.
#[derive(Debug, PartialEq)]
enum Since {
    /// The newest lines.
    Tail,
    /// After the previous read.
    Last,
    At(u64),
}

fn since_arg(args: &Map<String, Value>) -> Result<Since, String> {
    match args.get("since") {
        None | Some(Value::Null) => Ok(Since::Tail),
        Some(Value::String(s)) if s == "last" => Ok(Since::Last),
        Some(value) => value
            .as_u64()
            .map(Since::At)
            .ok_or_else(|| "since must be a cursor (non-negative integer) or \"last\"".into()),
    }
}

fn max_lines(args: &Map<String, Value>) -> Result<usize, String> {
    match args.get("max_lines") {
        None | Some(Value::Null) => Ok(DEFAULT_MAX_LINES),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=MAX_LINES_LIMIT as u64).contains(n))
            .map(|n| n as usize)
            .ok_or_else(|| format!("max_lines must be 1..{MAX_LINES_LIMIT}")),
    }
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn no_capture() -> String {
    "No log capture on this device; call logs with action \"start\" first".into()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn body(result: &Value) -> Value {
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn logs_with(script: &str) -> Logs {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", script]);
        let capture = Capture::spawn(cmd, format::Format::Ios, Some("a.b".into()), Duration::ZERO)
            .await
            .unwrap();
        while capture.lines() < 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let logs = Logs::default();
        logs.entries()
            .insert("dev".into(), Entry { capture, last: 0 });
        logs
    }

    #[tokio::test]
    async fn read_filters_and_continues_from_the_last_cursor() {
        let logs = logs_with(
            "echo '2026-12-09 22:34:01.000000+0900 Moru[1:2] [route] event=a'; \
             echo 'plain banner'; \
             echo '2026-12-09 22:34:02.000000+0900 Moru[1:2] [route] event=b'; sleep 30",
        )
        .await;
        let first = body(
            &logs
                .read(
                    "dev",
                    &args(json!({"category": "route", "max_lines": 1})),
                    Since::At(0),
                )
                .unwrap(),
        );
        assert_eq!(first["lines"].as_array().unwrap().len(), 1);
        assert_eq!(
            (first["cursor"].as_u64(), first["more"].as_bool()),
            (Some(1), Some(true))
        );
        assert_eq!(first["running"], true);
        let next = body(
            &logs
                .read("dev", &args(json!({"category": "route"})), Since::Last)
                .unwrap(),
        );
        assert!(next["lines"][0].as_str().unwrap().ends_with("event=b"));
        assert_eq!(next["cursor"], 3);
        let tail = body(
            &logs
                .read("dev", &args(json!({"pattern": "banner"})), Since::Tail)
                .unwrap(),
        );
        assert_eq!(tail["lines"], json!(["plain banner"]));
        assert_eq!(tail["app"], "a.b");
        logs.stop_all();
        assert!(logs.read("dev", &Map::new(), Since::Tail).is_err());
    }

    #[test]
    fn since_and_max_lines_arguments() {
        assert_eq!(since_arg(&args(json!({}))).unwrap(), Since::Tail);
        assert_eq!(
            since_arg(&args(json!({"since": "last"}))).unwrap(),
            Since::Last
        );
        assert_eq!(since_arg(&args(json!({"since": 7}))).unwrap(), Since::At(7));
        assert!(since_arg(&args(json!({"since": -1}))).is_err());
        assert!(since_arg(&args(json!({"since": "first"}))).is_err());
        assert_eq!(max_lines(&args(json!({}))).unwrap(), DEFAULT_MAX_LINES);
        assert_eq!(max_lines(&args(json!({"max_lines": 5}))).unwrap(), 5);
        assert!(max_lines(&args(json!({"max_lines": 0}))).is_err());
        assert!(max_lines(&args(json!({"max_lines": 5000}))).is_err());
        assert!(str_arg(&args(json!({"pattern": 3})), "pattern").is_err());
    }

    #[tokio::test]
    async fn ios_start_requires_an_app_and_unknown_actions_fail() {
        let logs = Logs::default();
        let adb = AdbClient::new();
        let ios = Platform::parse("00008140-001C2C1C0EE1401C");
        let start = args(json!({"action": "start"}));
        assert!(logs.call(&adb, &ios, "x", None, &start).await.is_err());
        let bad = args(json!({"action": "tail"}));
        assert!(logs.call(&adb, &ios, "x", None, &bad).await.is_err());
        assert!(logs.call(&adb, &ios, "x", None, &Map::new()).await.is_err());
    }
}
