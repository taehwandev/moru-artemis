// owner: src/tools/logs (line filters); allowed imports: std, regex, super::ring;
// forbidden imports: tokio, crate::adb, crate::mcp; callers/tests: logs/ring.rs, logs/mod.rs, mod tests;
// verification: cargo test tools::logs::filter.
//! Which captured lines a read returns.

use regex::Regex;

use super::line::LogLine;

/// Line filters; every set field must match.
#[derive(Debug, Default)]
pub(crate) struct Filter {
    /// Substring, or a regex when built with `regex`.
    pattern: Option<Regex>,
    /// Case-insensitive exact iOS category or Android tag.
    category: Option<String>,
}

impl Filter {
    pub(crate) fn new(
        pattern: Option<&str>,
        regex: bool,
        category: Option<&str>,
    ) -> Result<Self, String> {
        let pattern = match pattern {
            None => None,
            Some("") => return Err("pattern must not be empty".into()),
            Some(p) if regex => {
                Some(Regex::new(p).map_err(|e| format!("invalid regex pattern: {e}"))?)
            }
            Some(p) => Some(Regex::new(&regex::escape(p)).expect("escaped literal")),
        };
        let category = category
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        Ok(Self { pattern, category })
    }

    pub(crate) fn accepts(&self, line: &LogLine) -> bool {
        let category_ok = self.category.as_deref().is_none_or(|want| {
            line.category
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(want))
        });
        category_ok
            && self
                .pattern
                .as_ref()
                .is_none_or(|re| re.is_match(&line.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, category: Option<&str>) -> LogLine {
        LogLine {
            seq: 0,
            text: text.into(),
            category: category.map(str::to_string),
        }
    }

    #[test]
    fn substring_is_literal_and_regex_is_opt_in() {
        let literal = Filter::new(Some("a.b("), false, None).unwrap();
        assert!(literal.accepts(&line("x a.b( y", None)));
        assert!(!literal.accepts(&line("x aXb( y", None)));
        let re = Filter::new(Some(r"GET /\w$"), true, None).unwrap();
        assert!(re.accepts(&line("GET /a", None)));
        assert!(!re.accepts(&line("GET /ab", None)));
        assert!(Filter::new(Some("("), true, None).is_err());
        assert!(Filter::new(Some(""), false, None).is_err());
    }

    #[test]
    fn category_is_exact_and_case_insensitive() {
        let f = Filter::new(Some("route_selected"), false, Some("Route")).unwrap();
        assert!(f.accepts(&line("event=route_selected", Some("route"))));
        assert!(!f.accepts(&line("event=route_selected", Some("router"))));
        assert!(!f.accepts(&line("event=route_selected", None)));
        assert!(!f.accepts(&line("event=other", Some("route"))));
        assert!(Filter::new(None, false, Some(" "))
            .unwrap()
            .accepts(&line("x", None)));
    }
}
