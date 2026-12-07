// owner: src/tools (platform-neutral element model); allowed imports: serde, serde_json;
// forbidden imports: crate::adb, super::ios; callers/tests: tools/*, ios backend, mod tests;
// verification: cargo test tools::model.
//! The element model shared by the Android and iOS backends.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A semantic way to find one element again; refs resolve to this.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Locator {
    /// iOS accessibility identifier, or an Android resource-id (full or after `:id/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// iOS label or value; Android text or content-desc.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// iOS only: a restricted NSPredicate format.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicate: Option<String>,
    /// Android only: the exact resource-id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    /// Normalized element kind such as `button` or `textfield`.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Zero-based position among elements matching the other fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

impl Locator {
    pub fn is_empty(&self) -> bool {
        self.id.is_none()
            && self.text.is_none()
            && self.predicate.is_none()
            && self.resource_id.is_none()
            && self.kind.is_none()
    }

    /// Short human form used in snapshots and errors.
    pub fn describe(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// One element in a compact snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Node {
    pub kind: String,
    pub label: String,
    pub id: String,
    pub value: String,
    /// `[x, y, width, height]`: points on iOS, pixels on Android.
    pub frame: [i32; 4],
    pub enabled: bool,
    pub focused: bool,
    pub selected: bool,
    pub locator: Locator,
}

/// What an action addresses.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Aim {
    Ref(usize),
    Locate(Locator),
    Point(f64, f64),
}

const TARGET_KEYS: [&str; 6] = ["id", "text", "predicate", "resource_id", "type", "index"];

impl Aim {
    /// Read `ref`, locator fields or `x`/`y` from tool arguments; `None` when absent.
    pub fn from_args(args: &Map<String, Value>) -> Result<Option<Self>, String> {
        if let Some(raw) = args.get("ref") {
            let raw = raw.as_str().ok_or("ref must be a string like @e3")?;
            let n: usize = raw
                .trim_start_matches('@')
                .strip_prefix('e')
                .and_then(|n| n.parse().ok())
                .filter(|n| *n > 0)
                .ok_or("ref must look like @e3 from the latest snapshot")?;
            return Ok(Some(Self::Ref(n - 1)));
        }
        if args.contains_key("x") || args.contains_key("y") {
            let coord = |k: &str| {
                args.get(k)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or(format!("{k} must be a non-negative number"))
            };
            return Ok(Some(Self::Point(coord("x")?, coord("y")?)));
        }
        if !TARGET_KEYS.iter().any(|k| args.contains_key(*k)) {
            return Ok(None);
        }
        let text = |k: &str| -> Result<Option<String>, String> {
            match args.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) if !s.is_empty() && s.len() <= 1024 => Ok(Some(s.clone())),
                _ => Err(format!("{k} must be a 1-1024 byte string")),
            }
        };
        let index = match args.get("index") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .filter(|n| *n < 10_000)
                    .ok_or("index must be a small non-negative integer")? as usize,
            ),
        };
        let locator = Locator {
            id: text("id")?,
            text: text("text")?,
            predicate: text("predicate")?,
            resource_id: text("resource_id")?,
            kind: text("type")?,
            index,
        };
        if locator.is_empty() {
            return Err("Give ref, id, text, predicate, resource_id, type or x/y".into());
        }
        Ok(Some(Self::Locate(locator)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn aim_reads_ref_point_and_locator() {
        assert_eq!(
            Aim::from_args(&args(json!({"ref": "@e3"}))).unwrap(),
            Some(Aim::Ref(2))
        );
        assert_eq!(
            Aim::from_args(&args(json!({"x": 10, "y": 20.5}))).unwrap(),
            Some(Aim::Point(10.0, 20.5))
        );
        let Some(Aim::Locate(l)) =
            Aim::from_args(&args(json!({"text": "Send", "index": 1}))).unwrap()
        else {
            panic!("expected locator")
        };
        assert_eq!((l.text.as_deref(), l.index), (Some("Send"), Some(1)));
        assert_eq!(Aim::from_args(&args(json!({"device": "x"}))).unwrap(), None);
    }

    #[test]
    fn aim_rejects_bad_targets() {
        for bad in [
            json!({"ref": "e0"}),
            json!({"ref": "@x1"}),
            json!({"x": -1, "y": 2}),
            json!({"index": 2}),
            json!({"text": ""}),
        ] {
            assert!(Aim::from_args(&args(bad.clone())).is_err(), "{bad}");
        }
    }
}
