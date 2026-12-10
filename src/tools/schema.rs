// owner: src/tools (shared tool schemas); allowed imports: serde_json; forbidden imports: crate::adb,
// super::super::ios; callers/tests: tools/mod.rs, mcp.rs tests; verification: cargo test tools::schema.
//! Compact JSON schemas for the cross-platform tools.

use serde_json::{json, Map, Value};

/// Shared tools, always listed.
pub(crate) const CORE: [&str; 11] = [
    "devices",
    "launch_app",
    "screenshot",
    "snapshot",
    "tap",
    "type",
    "scroll",
    "wait",
    "assert",
    "press_key",
    "logs",
];
/// Opt-in tools (`ARTEMIS_TOOLSETS=flow`).
pub(crate) const FLOW: [&str; 2] = ["flow_record", "flow_replay"];

const TARGET: &str =
    "Target: ref (@eN from snapshot), id, text, predicate (iOS), resource_id (Android), \
type+index, or x/y (iOS points, Android pixels).";

fn target_props(props: &mut Map<String, Value>) {
    for key in ["ref", "id", "text", "predicate", "resource_id", "type"] {
        props.insert(key.into(), json!({"type": "string"}));
    }
    for key in ["index", "x", "y"] {
        props.insert(key.into(), json!({"type": "number"}));
    }
}

fn tool(name: &str, description: &str, extra: Value, required: &[&str], target: bool) -> Value {
    let mut props = Map::new();
    if name != "devices" && name != "flow_record" {
        props.insert("device".into(), json!({"type": "string"}));
    }
    if target {
        target_props(&mut props);
    }
    if let Value::Object(extra) = extra {
        props.extend(extra);
    }
    let mut req: Vec<&str> = required.to_vec();
    if props.contains_key("device") && name != "flow_replay" {
        req.insert(0, "device");
    }
    json!({"name": name, "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": req}})
}

/// Definitions for `names`, in that order.
pub(crate) fn definitions(names: &[&str]) -> Vec<Value> {
    let app = json!({"type": "string"});
    let wait = json!({"type": "integer", "minimum": 0, "maximum": 30000});
    names
        .iter()
        .filter_map(|name| {
            Some(match *name {
                "devices" => tool(
                    name,
                    "List devices; use an id as `device`. `platform` picks the backend: \
                    android (default, never touches Xcode/iOS), ios, or all.",
                    json!({"platform": {"enum": ["android", "ios", "all"]}}),
                    &[],
                    false,
                ),
                "launch_app" => tool(
                    name,
                    "Launch an installed app (Android package or iOS bundle id); \
                    later calls default to it.",
                    json!({"app": app}),
                    &["app"],
                    false,
                ),
                "screenshot" => tool(
                    name,
                    "Capture the screen as an image.",
                    json!({}),
                    &[],
                    false,
                ),
                "snapshot" => tool(
                    name,
                    "Interactive elements, one line each with @eN refs. \
                    full=true lists every element.",
                    json!({"app": app, "full": {"type": "boolean"}}),
                    &[],
                    false,
                ),
                "tap" => tool(
                    name,
                    &format!("Tap one element or point. {TARGET}"),
                    json!({"app": app}),
                    &[],
                    true,
                ),
                "type" => tool(
                    name,
                    &format!("Type `value` into the target, else the focused field. {TARGET}"),
                    json!({"app": app, "value": {"type": "string"}, "clear": {"type": "boolean"},
                        "submit": {"type": "boolean"}}),
                    &["value"],
                    true,
                ),
                "scroll" => tool(
                    name,
                    &format!(
                        "Scroll so content from `direction` comes into view, \
                    inside the target or the largest scrollable area; or drag from→to [x,y]. {TARGET}"
                    ),
                    json!({"app": app, "direction": {"enum": ["up", "down", "left", "right"]},
                        "from": {"type": "array"}, "to": {"type": "array"}}),
                    &[],
                    true,
                ),
                "wait" => tool(
                    name,
                    &format!(
                        "Wait until the target is present or absent \
                    (default 5000 ms). {TARGET}"
                    ),
                    json!({"app": app,
                        "state": {"enum": ["present", "absent"]}, "timeout_ms": wait}),
                    &[],
                    true,
                ),
                "assert" => tool(
                    name,
                    &format!(
                        "Check exists, not_exists or text_equals `value`; \
                    a failure returns a screenshot and snapshot. {TARGET}"
                    ),
                    json!({"app": app,
                        "condition": {"enum": ["exists", "not_exists", "text_equals"]},
                        "value": {"type": "string"}, "timeout_ms": wait}),
                    &["condition"],
                    true,
                ),
                "press_key" => tool(
                    name,
                    "Press home, back (Android), enter, or an Android KEYCODE_*.",
                    json!({"key": {"type": "string"}}),
                    &["key"],
                    false,
                ),
                "logs" => tool(
                    name,
                    "Read app log lines. action=start captures `app` (iOS relaunches it with \
                    os_log mirrored to the console; Android follows logcat for its pid); \
                    read (default) returns the newest max_lines (default 200), or lines after \
                    `since` (a returned cursor, or \"last\"), filtered by pattern (substring, \
                    regex=true for a regex) and category (iOS category / Android tag); stop ends it.",
                    json!({"action": {"enum": ["start", "read", "stop"]}, "app": app,
                        "pattern": {"type": "string"}, "regex": {"type": "boolean"},
                        "category": {"type": "string"},
                        "max_lines": {"type": "integer", "minimum": 1, "maximum": 1000},
                        "since": {"type": ["integer", "string"]}}),
                    &[],
                    false,
                ),
                "flow_record" => tool(
                    name,
                    "Start or stop recording successful tool calls as a named flow.",
                    json!({"action": {"enum": ["start", "stop"]}, "name": {"type": "string"}}),
                    &["action"],
                    false,
                ),
                "flow_replay" => tool(
                    name,
                    "Replay a saved flow; stops at the first failing step.",
                    json!({"name": {"type": "string"}}),
                    &["name"],
                    false,
                ),
                _ => return None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_name_has_a_schema() {
        let all: Vec<&str> = CORE.iter().chain(FLOW.iter()).copied().collect();
        let defs = definitions(&all);
        assert_eq!(defs.len(), all.len());
        let tap = &defs[4];
        assert_eq!(tap["inputSchema"]["required"], json!(["device"]));
        assert!(tap["inputSchema"]["properties"]["ref"].is_object());
        assert_eq!(defs[0]["inputSchema"]["required"], json!([]));
        assert_eq!(defs[10]["inputSchema"]["required"], json!(["device"]));
        assert_eq!(defs[12]["inputSchema"]["required"], json!(["name"]));
    }
}
