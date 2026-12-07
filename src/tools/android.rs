// owner: src/tools (Android backend for the shared tools); allowed imports: crate::adb, crate::elements,
// super::model; forbidden imports: super::super::ios; callers/tests: tools/mod.rs, mod tests;
// verification: cargo test tools::android + emulator run.
//! Android implementation of snapshot, query, tap, type, scroll and keys over adb.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

use super::model::{Locator, Node};
use crate::adb::AdbClient;
use crate::elements::{infer_screen_size, parse_hierarchy_xml, UiElement};

/// Android operations for one adb client.
pub(crate) struct Android<'a>(pub &'a AdbClient);

impl Android<'_> {
    /// Interactive nodes on screen and the screen size in pixels.
    pub async fn snapshot(&self, serial: &str) -> Result<(Vec<Node>, [i32; 2]), String> {
        let (all, screen) = self.visible(serial).await?;
        let merged = labels(&all);
        let nodes = (0..all.len())
            .filter(|i| interactive(&all[*i]))
            .map(|i| node(&all, &merged, i))
            .collect();
        Ok((nodes, screen))
    }

    /// Full hierarchy JSON, the pre-existing `hierarchy` format.
    pub async fn full(&self, serial: &str, package: Option<&str>) -> Result<String, String> {
        let (all, _) = self.visible(serial).await?;
        Ok(crate::elements::hierarchy_json(
            &all, package, None, false, false,
        ))
    }

    /// Wait up to `timeout_ms` for the locator to reach `present` or `absent`.
    pub async fn query(
        &self,
        serial: &str,
        locator: &Locator,
        absent: bool,
        timeout_ms: u64,
    ) -> Result<Option<Value>, String> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut first = true;
        loop {
            let (all, _) = if first {
                first = false;
                self.visible_cached(serial).await?
            } else {
                self.visible(serial).await?
            };
            let found = resolve(&all, locator)?.map(describe);
            if found.is_none() == absent || Instant::now() >= deadline {
                return Ok(found);
            }
            sleep(Duration::from_millis(200)).await;
        }
    }

    /// Center of the unique element the locator names; reuses the cached dump
    /// when valid, falling back to a fresh dump if the element is not present.
    pub async fn locate(&self, serial: &str, locator: &Locator) -> Result<(i32, i32), String> {
        let (all, _) = self.visible_cached(serial).await?;
        if let Some(el) = resolve(&all, locator)? {
            return el.center();
        }
        let (fresh, _) = self.visible(serial).await?;
        resolve(&fresh, locator)?
            .ok_or_else(|| format!("No element matches {}", locator.describe()))?
            .center()
    }

    pub async fn tap(&self, serial: &str, x: i32, y: i32) -> Result<(), String> {
        self.0.tap(serial, x, y).await
    }

    pub async fn type_text(
        &self,
        serial: &str,
        at: Option<(i32, i32)>,
        text: &str,
        clear: bool,
        submit: bool,
    ) -> Result<(), String> {
        if let Some((x, y)) = at {
            self.0.tap(serial, x, y).await?;
            sleep(Duration::from_millis(150)).await;
        }
        self.0.input_text(serial, text, clear).await?;
        if submit {
            self.0.press_key(serial, "KEYCODE_ENTER").await?;
        }
        Ok(())
    }

    /// Scroll `direction` (where content comes from) inside `within`, or the screen.
    pub async fn scroll(
        &self,
        serial: &str,
        direction: &str,
        within: Option<&Locator>,
    ) -> Result<(), String> {
        let (all, [w, h]) = self.visible_cached(serial).await?;
        let [left, top, width, height] = match within {
            Some(locator) => {
                let el = match resolve(&all, locator)? {
                    Some(el) => frame(el),
                    None => {
                        let (fresh, _) = self.visible(serial).await?;
                        frame(
                            resolve(&fresh, locator)?
                                .ok_or_else(|| format!("No element matches {}", locator.describe()))?,
                        )
                    }
                };
                el
            }
            // The largest scrollable area, so the drag does not start on a card or button.
            None => all
                .iter()
                .filter(|el| el.flag("scrollable") == Some(true))
                .map(frame)
                .max_by_key(|[_, _, fw, fh]| i64::from(*fw) * i64::from(*fh))
                .unwrap_or([0, 0, w, h]),
        };
        let at = |fx: f64, fy: f64| {
            (
                left + (width as f64 * fx) as i32,
                top + (height as f64 * fy) as i32,
            )
        };
        let (from, to) = match direction {
            "down" => (at(0.5, 0.7), at(0.5, 0.3)),
            "up" => (at(0.5, 0.3), at(0.5, 0.7)),
            "right" => (at(0.8, 0.5), at(0.2, 0.5)),
            "left" => (at(0.2, 0.5), at(0.8, 0.5)),
            _ => return Err("direction must be up, down, left or right".into()),
        };
        self.swipe(serial, from, to).await
    }

    pub async fn swipe(
        &self,
        serial: &str,
        from: (i32, i32),
        to: (i32, i32),
    ) -> Result<(), String> {
        self.0.swipe(serial, from.0, from.1, to.0, to.1, 300).await
    }

    pub async fn press(&self, serial: &str, key: &str) -> Result<(), String> {
        let code = match key {
            "home" => "KEYCODE_HOME",
            "back" => "KEYCODE_BACK",
            "enter" => "KEYCODE_ENTER",
            other => other,
        };
        self.0.press_key(serial, code).await
    }

    async fn visible(&self, serial: &str) -> Result<(Vec<UiElement>, [i32; 2]), String> {
        let xml = self.0.dump_hierarchy(serial).await?;
        Ok(parse_visible(&xml))
    }

    async fn visible_cached(&self, serial: &str) -> Result<(Vec<UiElement>, [i32; 2]), String> {
        let xml = self.0.dump_hierarchy_cached(serial).await?;
        Ok(parse_visible(&xml))
    }
}

fn parse_visible(xml: &str) -> (Vec<UiElement>, [i32; 2]) {
    let raw = parse_hierarchy_xml(xml);
    let (w, h) = infer_screen_size(&raw);
    let all = raw
        .into_iter()
        .filter(|el| {
            el.parsed_bounds.is_some_and(|b| {
                b.width() > 0
                    && b.height() > 0
                    && b.right > 0
                    && b.bottom > 0
                    && b.left < w
                    && b.top < h
            })
        })
        .collect();
    (all, [w, h])
}

fn interactive(el: &UiElement) -> bool {
    ["clickable", "checkable", "scrollable", "long-clickable"]
        .iter()
        .any(|k| el.flag(k) == Some(true))
        || kind(el) == "textfield"
}

/// Normalized kind shared with iOS names.
fn kind(el: &UiElement) -> &'static str {
    let class = el.get_str("class").unwrap_or("");
    let short = class.rsplit('.').next().unwrap_or(class);
    match short {
        "EditText" | "AutoCompleteTextView" => "textfield",
        "Switch" | "SwitchCompat" | "ToggleButton" => "switch",
        "CheckBox" => "checkbox",
        "RadioButton" => "radio",
        "Button" | "ImageButton" => "button",
        _ if el.flag("scrollable") == Some(true) => "scrollview",
        _ if el.flag("clickable") == Some(true) => "button",
        "TextView" => "text",
        "ImageView" => "image",
        _ => "other",
    }
}

/// Own text, else content-desc.
fn label(el: &UiElement) -> &str {
    match el.get_str("text") {
        Some(t) if !t.is_empty() => t,
        _ => el.get_str("content-desc").unwrap_or(""),
    }
}

fn frame(el: &UiElement) -> [i32; 4] {
    el.parsed_bounds
        .map(|b| [b.left, b.top, b.width(), b.height()])
        .unwrap_or_default()
}

fn inside(inner: &UiElement, outer: &UiElement) -> bool {
    match (inner.parsed_bounds, outer.parsed_bounds) {
        (Some(i), Some(o)) => {
            i.left >= o.left && i.top >= o.top && i.right <= o.right && i.bottom <= o.bottom
        }
        _ => false,
    }
}

/// Labels as a user reads them. An unlabeled control (common in Compose) takes
/// the text drawn inside it, so `text: "Next"` finds the button, not its child.
fn labels(all: &[UiElement]) -> Vec<String> {
    all.iter()
        .map(|el| {
            let own = label(el);
            if !own.is_empty() || !interactive(el) || matches!(kind(el), "textfield" | "scrollview")
            {
                return own.to_string();
            }
            all.iter()
                .filter(|o| !interactive(o) && !label(o).is_empty() && inside(o, el))
                .take(3)
                .map(label)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn matches(el: &UiElement, merged: &str, locator: &Locator) -> bool {
    let rid = el.get_str("resource-id").unwrap_or("");
    let text_hit = |t: &str| {
        merged == t || el.get_str("text") == Some(t) || el.get_str("content-desc") == Some(t)
    };
    locator.id.as_deref().is_none_or(|id| {
        rid == id
            || rid
                .rsplit_once(":id/")
                .is_some_and(|(_, short)| short == id)
    }) && locator.resource_id.as_deref().is_none_or(|r| rid == r)
        && locator.text.as_deref().is_none_or(text_hit)
        && locator.kind.as_deref().is_none_or(|k| kind(el) == k)
}

/// Matches in document order, without static text drawn inside a matching control.
fn hits<'a>(all: &'a [UiElement], merged: &[String], locator: &Locator) -> Vec<&'a UiElement> {
    let raw: Vec<&UiElement> = all
        .iter()
        .zip(merged)
        .filter(|(el, m)| matches(el, m, locator))
        .map(|(el, _)| el)
        .collect();
    raw.iter()
        .filter(|el| {
            interactive(el)
                || !raw
                    .iter()
                    .any(|o| !std::ptr::eq(*o, **el) && interactive(o) && inside(el, o))
        })
        .copied()
        .collect()
}

/// The unique match, the `index`-th match, or an ambiguity error.
fn resolve<'a>(all: &'a [UiElement], locator: &Locator) -> Result<Option<&'a UiElement>, String> {
    if locator.predicate.is_some() {
        return Err("predicate targets are iOS-only; use id, resource_id or text".into());
    }
    let hits = hits(all, &labels(all), locator);
    match (locator.index, hits.len()) {
        (Some(i), _) => Ok(hits.get(i).copied()),
        (None, 0 | 1) => Ok(hits.first().copied()),
        (None, n) => Err(format!(
            "Target matches {n} elements; add index or use a ref"
        )),
    }
}

/// The node for `all[i]`, with the narrowest locator that finds it again.
fn node(all: &[UiElement], merged: &[String], i: usize) -> Node {
    let el = &all[i];
    let rid = el.get_str("resource-id").unwrap_or("").to_string();
    let unique_rid = !rid.is_empty()
        && all
            .iter()
            .filter(|o| o.get_str("resource-id") == Some(&rid))
            .count()
            == 1;
    let label = merged[i].clone();
    let locator = if unique_rid {
        Locator {
            resource_id: Some(rid.clone()),
            ..Locator::default()
        }
    } else {
        let mut base = Locator {
            text: (!label.is_empty()).then(|| label.clone()),
            kind: label.is_empty().then(|| kind(el).to_string()),
            ..Locator::default()
        };
        let peers = hits(all, merged, &base);
        if peers.len() > 1 {
            base.index = peers.iter().position(|o| std::ptr::eq(*o, el));
        }
        base
    };
    let field = kind(el) == "textfield";
    Node {
        kind: kind(el).into(),
        id: rid
            .rsplit_once(":id/")
            .map(|(_, s)| s.to_string())
            .unwrap_or(rid),
        value: if field {
            el.get_str("text").unwrap_or("").into()
        } else {
            String::new()
        },
        label: if field {
            el.get_str("content-desc").unwrap_or("").into()
        } else {
            label
        },
        frame: frame(el),
        enabled: el.flag("enabled") != Some(false),
        focused: el.flag("focused") == Some(true),
        selected: el.flag("selected") == Some(true) || el.flag("checked") == Some(true),
        locator,
    }
}

fn describe(el: &UiElement) -> Value {
    json!({
        "type": kind(el),
        "label": label(el),
        "value": el.get_str("text").unwrap_or(""),
        "frame": frame(el),
        "enabled": el.flag("enabled") != Some(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<hierarchy><node class="android.widget.FrameLayout" bounds="[0,0][1080,2400]" enabled="true">
<node class="android.widget.Button" text="Send" resource-id="app:id/send" clickable="true" enabled="true" bounds="[10,10][110,60]"/>
<node class="android.view.View" content-desc="Settings" clickable="true" enabled="true" bounds="[900,10][1000,60]"/>
<node class="android.view.View" content-desc="Settings" clickable="true" enabled="true" bounds="[900,100][1000,160]"/>
<node class="android.widget.EditText" text="hi" clickable="true" enabled="true" focused="true" bounds="[0,2000][1080,2100]"/>
<node class="android.widget.TextView" text="Title" enabled="true" bounds="[0,200][500,260]"/>
<node class="android.view.View" clickable="true" enabled="true" bounds="[63,2006][1017,2148]"/>
<node class="android.widget.TextView" text="Next" enabled="true" bounds="[400,2050][680,2100]"/>
</node></hierarchy>"#;

    fn parsed() -> Vec<UiElement> {
        parse_hierarchy_xml(XML)
    }

    #[test]
    fn nodes_get_the_narrowest_stable_locator() {
        let all = parsed();
        let merged = labels(&all);
        let nodes: Vec<Node> = (0..all.len())
            .filter(|i| interactive(&all[*i]))
            .map(|i| node(&all, &merged, i))
            .collect();
        assert_eq!(nodes.len(), 5);
        assert_eq!(
            (nodes[4].label.as_str(), nodes[4].kind.as_str()),
            ("Next", "button")
        );
        let next = Locator {
            text: Some("Next".into()),
            ..Locator::default()
        };
        assert_eq!(
            resolve(&all, &next).unwrap().map(frame),
            Some([63, 2006, 954, 142])
        );
        assert_eq!(nodes[0].locator.resource_id.as_deref(), Some("app:id/send"));
        assert_eq!(nodes[0].id, "send");
        assert_eq!(
            (nodes[2].locator.text.as_deref(), nodes[2].locator.index),
            (Some("Settings"), Some(1))
        );
        assert_eq!(
            (nodes[3].kind.as_str(), nodes[3].value.as_str()),
            ("textfield", "hi")
        );
        for n in &nodes {
            assert_eq!(resolve(&all, &n.locator).unwrap().map(frame), Some(n.frame));
        }
    }

    #[test]
    fn resolve_reports_ambiguity_and_short_ids() {
        let all = parsed();
        let settings = Locator {
            text: Some("Settings".into()),
            ..Locator::default()
        };
        assert!(resolve(&all, &settings).unwrap_err().contains("2 elements"));
        let short = Locator {
            id: Some("send".into()),
            ..Locator::default()
        };
        assert!(resolve(&all, &short).unwrap().is_some());
        let pred = Locator {
            predicate: Some("label == 'x'".into()),
            ..Locator::default()
        };
        assert!(resolve(&all, &pred).is_err());
    }
}
