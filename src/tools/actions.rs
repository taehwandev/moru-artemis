// owner: src/tools (per-tool behavior on both platforms); allowed imports: crate::adb, super::*,
// super::super::ios, serde_json; forbidden imports: crate::perf, crate::comparison;
// callers/tests: tools/mod.rs, mod tests; verification: cargo test tools + cross-platform scenario.
//! Each shared tool, implemented for Android (adb) and iOS (simctl/devicectl + runner).

use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::time::{sleep, Instant};

use super::{
    android::Android,
    model::{Aim, Locator, Node},
    snapshot, Platform,
};
use crate::adb::AdbClient;
use crate::mcp::ios::Ios;

pub(super) struct Ctx<'a> {
    pub adb: &'a AdbClient,
    pub ios: &'a Ios,
    pub platform: &'a Platform,
    pub device: &'a str,
    pub app: Option<String>,
}

pub(super) struct Outcome {
    pub value: Value,
    /// New refs for the device after a snapshot.
    pub refs: Option<Vec<Locator>>,
    /// False for a failed assert, so it is not recorded.
    pub passed: bool,
}

impl Outcome {
    fn ok(value: Value) -> Self {
        Self {
            value: crate::mcp::json_result(&value),
            refs: None,
            passed: true,
        }
    }
}

pub(super) async fn run(
    ctx: &Ctx<'_>,
    name: &str,
    args: &Map<String, Value>,
    aim: Option<&Aim>,
) -> Result<Outcome, String> {
    match name {
        "launch_app" => launch(ctx, args).await,
        "screenshot" => {
            let (bytes, mime) = screenshot(ctx).await?;
            Ok(Outcome {
                value: crate::mcp::image_result(&bytes, mime),
                refs: None,
                passed: true,
            })
        }
        "snapshot" => {
            let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
            let (text, nodes) = snapshot_text(ctx, full).await?;
            Ok(Outcome {
                value: crate::mcp::text_result(&text),
                refs: nodes.map(|n| n.into_iter().map(|n| n.locator).collect()),
                passed: true,
            })
        }
        "tap" => tap(ctx, aim.ok_or("tap needs a target")?)
            .await
            .map(Outcome::ok),
        "type" => type_text(ctx, args, aim).await.map(Outcome::ok),
        "scroll" => scroll(ctx, args, aim).await.map(Outcome::ok),
        "wait" => {
            let absent = match args.get("state").and_then(Value::as_str) {
                None | Some("present") => false,
                Some("absent") => true,
                _ => return Err("state must be present or absent".into()),
            };
            let found = query(ctx, locator(aim)?, absent, wait_ms(args, 5000)?, true).await?;
            let ok = found.is_none() == absent;
            let mut out = json!({"matched": ok});
            if let Some(element) = found {
                out["element"] = element;
            }
            Ok(Outcome::ok(out))
        }
        "assert" => assert(ctx, args, aim).await,
        "press_key" => {
            let key = args
                .get("key")
                .or_else(|| args.get("keycode"))
                .and_then(Value::as_str)
                .ok_or("key is required")?;
            match ctx.platform {
                Platform::Android(serial) => Android(ctx.adb).press(serial, key).await?,
                Platform::Ios(target) => {
                    let app = ctx.app.as_deref().unwrap_or("com.apple.springboard");
                    ctx.ios
                        .run(target, app, json!({"op": "press", "key": key}), 0)
                        .await?;
                }
            }
            Ok(Outcome::ok(json!({"pressed": key})))
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

fn wait_ms(args: &Map<String, Value>, default: u64) -> Result<u64, String> {
    match args.get("timeout_ms") {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|ms| *ms <= 30_000)
            .ok_or("timeout_ms must be 0..30000".into()),
    }
}

fn locator(aim: Option<&Aim>) -> Result<&Locator, String> {
    match aim {
        Some(Aim::Locate(locator)) => Ok(locator),
        Some(_) => Err("Use a ref or locator, not coordinates, for this tool".into()),
        None => Err("A target is required: ref, id, text, predicate, resource_id or type".into()),
    }
}

fn app(ctx: &Ctx<'_>) -> Result<String, String> {
    ctx.app
        .clone()
        .ok_or_else(|| "app is required on iOS until launch_app has been called".into())
}

async fn launch(ctx: &Ctx<'_>, args: &Map<String, Value>) -> Result<Outcome, String> {
    let app = args
        .get("app")
        .or_else(|| args.get("package_name"))
        .and_then(Value::as_str)
        .ok_or("app is required")?;
    match ctx.platform {
        Platform::Android(serial) => ctx.adb.launch_app(serial, app).await?,
        Platform::Ios(target) => ctx.ios.launch(target, app).await?,
    }
    Ok(Outcome::ok(json!({"launched": app, "device": ctx.device})))
}

async fn screenshot(ctx: &Ctx<'_>) -> Result<(Vec<u8>, &'static str), String> {
    match ctx.platform {
        Platform::Android(serial) => Ok((ctx.adb.screenshot_jpeg(serial).await?, "image/jpeg")),
        Platform::Ios(target) => Ok((ctx.ios.screenshot(target).await?, "image/png")),
    }
}

/// Compact text and its nodes; Android `full` returns hierarchy JSON without refs.
async fn snapshot_text(ctx: &Ctx<'_>, full: bool) -> Result<(String, Option<Vec<Node>>), String> {
    match ctx.platform {
        Platform::Android(serial) if full => Ok((
            Android(ctx.adb).full(serial, ctx.app.as_deref()).await?,
            None,
        )),
        Platform::Android(serial) => {
            let (nodes, screen) = Android(ctx.adb).snapshot(serial).await?;
            Ok((snapshot::render(&nodes, screen), Some(nodes)))
        }
        Platform::Ios(target) => {
            let reply = ctx
                .ios
                .run(
                    target,
                    &app(ctx)?,
                    json!({"op": "snapshot", "full": full}),
                    0,
                )
                .await?;
            let nodes = ios_nodes(&reply);
            let screen = &reply["screen"];
            let size = [
                screen[2].as_i64().unwrap_or(0) as i32,
                screen[3].as_i64().unwrap_or(0) as i32,
            ];
            Ok((snapshot::render(&nodes, size), Some(nodes)))
        }
    }
}

/// Convert the runner's snapshot reply.
fn ios_nodes(reply: &Value) -> Vec<Node> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    reply["elements"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|e| {
            let frame: Vec<i32> = e["frame"]
                .as_array()
                .map(|f| f.iter().map(|n| n.as_i64().unwrap_or(0) as i32).collect())
                .unwrap_or_default();
            Node {
                kind: text(&e["type"]),
                label: text(&e["label"]),
                id: text(&e["id"]),
                value: text(&e["value"]),
                frame: [0, 1, 2, 3].map(|i| frame.get(i).copied().unwrap_or(0)),
                enabled: e["enabled"] != false,
                focused: e["focused"] == true,
                selected: e["selected"] == true,
                locator: serde_json::from_value(e["locator"].clone()).unwrap_or_default(),
            }
        })
        .collect()
}

/// Runner fields for a target: `locator` or `x`/`y`.
fn ios_target(request: &mut Value, aim: &Aim) {
    match aim {
        Aim::Locate(locator) => request["locator"] = json!(locator),
        Aim::Point(x, y) => {
            request["x"] = json!(x);
            request["y"] = json!(y);
        }
        Aim::Ref(_) => {}
    }
}

async fn android_point(ctx: &Ctx<'_>, serial: &str, aim: &Aim) -> Result<(i32, i32), String> {
    match aim {
        Aim::Point(x, y) => Ok((*x as i32, *y as i32)),
        Aim::Locate(locator) => Android(ctx.adb).locate(serial, locator).await,
        Aim::Ref(_) => Err("Unresolved ref".into()),
    }
}

async fn tap(ctx: &Ctx<'_>, aim: &Aim) -> Result<Value, String> {
    match ctx.platform {
        Platform::Android(serial) => {
            let (x, y) = android_point(ctx, serial, aim).await?;
            Android(ctx.adb).tap(serial, x, y).await?;
            Ok(json!({"tapped": [x, y]}))
        }
        Platform::Ios(target) => {
            let mut request = json!({"op": "tap"});
            ios_target(&mut request, aim);
            ctx.ios.run(target, &app(ctx)?, request, 3000).await
        }
    }
}

async fn type_text(
    ctx: &Ctx<'_>,
    args: &Map<String, Value>,
    aim: Option<&Aim>,
) -> Result<Value, String> {
    let text = args
        .get("value")
        .and_then(Value::as_str)
        .ok_or("value is required")?;
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    match ctx.platform {
        Platform::Android(serial) => {
            let at = match aim {
                Some(aim) => Some(android_point(ctx, serial, aim).await?),
                None => None,
            };
            Android(ctx.adb)
                .type_text(serial, at, text, flag("clear"), flag("submit"))
                .await?;
            Ok(json!({"typed": text}))
        }
        Platform::Ios(target) => {
            let mut request = json!({"op": "type", "text": text, "clear": flag("clear"),
                "submit": flag("submit")});
            if let Some(aim) = aim {
                ios_target(&mut request, aim);
            }
            ctx.ios.run(target, &app(ctx)?, request, 3000).await
        }
    }
}

async fn scroll(
    ctx: &Ctx<'_>,
    args: &Map<String, Value>,
    aim: Option<&Aim>,
) -> Result<Value, String> {
    let point = |k: &str| -> Option<(f64, f64)> {
        let a = args.get(k)?.as_array()?;
        Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
    };
    let direction = args.get("direction").and_then(Value::as_str);
    match (ctx.platform, point("from"), point("to")) {
        (Platform::Android(serial), Some(f), Some(t)) => {
            Android(ctx.adb)
                .swipe(serial, (f.0 as i32, f.1 as i32), (t.0 as i32, t.1 as i32))
                .await?;
        }
        (Platform::Android(serial), _, _) => {
            let within = aim.map(|a| locator(Some(a))).transpose()?;
            Android(ctx.adb)
                .scroll(
                    serial,
                    direction.ok_or("direction or from/to is required")?,
                    within,
                )
                .await?;
        }
        (Platform::Ios(target), from, to) => {
            let mut request = json!({"op": "scroll", "direction": direction});
            if let (Some(f), Some(t)) = (from, to) {
                request["from"] = json!([f.0, f.1]);
                request["to"] = json!([t.0, t.1]);
            } else if let Some(aim) = aim {
                request["locator"] = json!(locator(Some(aim))?);
            }
            ctx.ios.run(target, &app(ctx)?, request, 3000).await?;
        }
    }
    Ok(json!({"scrolled": direction.unwrap_or("drag")}))
}

/// `hittable` asks the iOS runner to include hittability (one more query per match).
async fn query(
    ctx: &Ctx<'_>,
    locator: &Locator,
    absent: bool,
    wait: u64,
    hittable: bool,
) -> Result<Option<Value>, String> {
    match ctx.platform {
        Platform::Android(serial) => Android(ctx.adb).query(serial, locator, absent, wait).await,
        Platform::Ios(target) => {
            let state = if absent { "absent" } else { "present" };
            let request =
                json!({"op": "query", "locator": locator, "state": state, "hittable": hittable});
            let reply = ctx.ios.run(target, &app(ctx)?, request, wait).await?;
            Ok((reply["found"] == true).then(|| reply["element"].clone()))
        }
    }
}

/// Pass/fail check. A failure is an error result with a screenshot and compact snapshot.
async fn assert(
    ctx: &Ctx<'_>,
    args: &Map<String, Value>,
    aim: Option<&Aim>,
) -> Result<Outcome, String> {
    let condition = args.get("condition").and_then(Value::as_str).unwrap_or("");
    let target = locator(aim)?;
    let wait = wait_ms(args, 3000)?;
    let (pass, detail) = match condition {
        "exists" => {
            let found = query(ctx, target, false, wait, false).await?;
            (found.is_some(), found.unwrap_or(Value::Null))
        }
        "not_exists" => {
            let found = query(ctx, target, true, wait, false).await?;
            (found.is_none(), found.unwrap_or(Value::Null))
        }
        "text_equals" => {
            let want = args
                .get("value")
                .and_then(Value::as_str)
                .ok_or("value is required")?;
            let deadline = Instant::now() + Duration::from_millis(wait);
            let mut found = Value::Null;
            let mut actual = None;
            loop {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                if let Some(el) = query(ctx, target, false, remaining, false).await? {
                    actual = shown_text(&el);
                    found = el;
                    if actual.as_deref() == Some(want) {
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(Duration::from_millis(120)).await;
            }
            (
                actual.as_deref() == Some(want),
                json!({"element": found, "actual": actual}),
            )
        }
        _ => return Err("condition must be exists, not_exists or text_equals".into()),
    };
    let summary = json!({"pass": pass, "condition": condition, "target": target, "detail": detail});
    if pass {
        return Ok(Outcome::ok(summary));
    }
    let mut content = vec![json!({"type": "text", "text": summary.to_string()})];
    if let Ok((text, _)) = snapshot_text(ctx, false).await {
        content.push(json!({"type": "text", "text": text}));
    }
    if let Ok((bytes, mime)) = screenshot(ctx).await {
        content.push(crate::mcp::image_result(&bytes, mime)["content"][0].clone());
    }
    let value = json!({"content": content, "structuredContent": summary, "isError": true});
    Ok(Outcome {
        value,
        refs: None,
        passed: false,
    })
}

/// The text a user sees: a field's value, else its label.
fn shown_text(element: &Value) -> Option<String> {
    ["value", "label"]
        .iter()
        .filter_map(|k| element[*k].as_str())
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_nodes_reads_runner_elements() {
        let reply = json!({"elements": [{"type": "button", "label": "Settings", "id": "gearshape",
            "frame": [374, 66, 41, 36], "enabled": true, "locator": {"id": "gearshape"}}]});
        let nodes = ios_nodes(&reply);
        assert_eq!(nodes[0].frame, [374, 66, 41, 36]);
        assert_eq!(nodes[0].locator.id.as_deref(), Some("gearshape"));
        assert!(ios_nodes(&json!({})).is_empty());
    }

    #[test]
    fn shown_text_prefers_value_over_label() {
        assert_eq!(
            shown_text(&json!({"value": "typed", "label": "Message"})).as_deref(),
            Some("typed")
        );
        assert_eq!(
            shown_text(&json!({"value": "", "label": "Send"})).as_deref(),
            Some("Send")
        );
        assert_eq!(shown_text(&Value::Null), None);
        assert_eq!(
            shown_text(&json!({"value": "안녕하세요 모루", "label": ""})).as_deref(),
            Some("안녕하세요 모루")
        );
    }
}
