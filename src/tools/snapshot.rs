// owner: src/tools (compact snapshot text); allowed imports: super::model;
// forbidden imports: crate::adb, super::super::ios; callers/tests: tools/mod.rs, mod tests;
// verification: cargo test tools::snapshot.
//! One line per interactive element: `@e3 [button] "Send" #send-button`.

use super::model::Node;

const MAX_TEXT: usize = 60;

/// Render nodes as compact lines. Ref `@eN` is the 1-based node position.
pub(crate) fn render(nodes: &[Node], screen: [i32; 2]) -> String {
    let mut out = format!(
        "{} interactive elements; screen {}x{}\n",
        nodes.len(),
        screen[0],
        screen[1]
    );
    for (i, node) in nodes.iter().enumerate() {
        out.push_str(&format!("@e{} [{}]", i + 1, node.kind));
        if !node.label.is_empty() {
            out.push_str(&format!(" \"{}\"", clip(&node.label)));
        }
        if !node.id.is_empty() && node.id != node.label {
            out.push_str(&format!(" #{}", clip(&node.id)));
        }
        if !node.value.is_empty() && node.value != node.label {
            out.push_str(&format!(" = \"{}\"", clip(&node.value)));
        }
        for (flag, on) in [
            ("disabled", !node.enabled),
            ("focused", node.focused),
            ("selected", node.selected),
        ] {
            if on {
                out.push_str(&format!(" {flag}"));
            }
        }
        let [x, y, w, h] = node.frame;
        out.push_str(&format!(" @{},{} {}x{}\n", x, y, w, h));
    }
    out
}

fn clip(text: &str) -> String {
    let one_line = text.replace(['\n', '\r'], " ").replace('"', "'");
    if one_line.chars().count() <= MAX_TEXT {
        return one_line;
    }
    let cut: String = one_line.chars().take(MAX_TEXT - 1).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_prints_one_line_per_node_with_refs() {
        let nodes = vec![
            Node {
                kind: "button".into(),
                label: "Settings".into(),
                id: "gearshape".into(),
                frame: [374, 66, 41, 36],
                enabled: true,
                ..Node::default()
            },
            Node {
                kind: "textfield".into(),
                value: "line1\n\"x\"".into(),
                frame: [0, 900, 440, 40],
                enabled: false,
                focused: true,
                ..Node::default()
            },
        ];
        let text = render(&nodes, [440, 956]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "2 interactive elements; screen 440x956");
        assert_eq!(
            lines[1],
            "@e1 [button] \"Settings\" #gearshape @374,66 41x36"
        );
        assert_eq!(
            lines[2],
            "@e2 [textfield] = \"line1 'x'\" disabled focused @0,900 440x40"
        );
        assert!(clip(&"가".repeat(80)).ends_with('…'));
    }
}
