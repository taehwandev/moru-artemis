// owner: src/tools/logs (bounded line storage and cursor reads); allowed imports: std, super::format,
// super::filter; forbidden imports: tokio, crate::adb, crate::mcp; callers/tests: logs/capture.rs,
// logs/filter.rs, mod tests; verification: cargo test tools::logs::ring.
//! A bounded ring of captured lines with monotonically increasing sequence
//! numbers, so a cursor (`since`) survives eviction and reports dropped lines.

use std::collections::VecDeque;

use super::{filter::Filter, format::Format, line::LogLine};

/// Upper bound for one read's `max_lines`.
pub(crate) const MAX_LINES_LIMIT: usize = 1000;
/// A longer line is cut to this many bytes (on a char boundary).
const MAX_LINE_BYTES: usize = 2000;

#[derive(Debug)]
pub(crate) struct Ring {
    lines: VecDeque<LogLine>,
    capacity: usize,
    next_seq: u64,
    format: Format,
}

impl Ring {
    pub(crate) fn new(format: Format, capacity: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            capacity: capacity.max(1),
            next_seq: 0,
            format,
        }
    }

    /// Store one raw line; blank lines are skipped, the oldest line evicted.
    pub(crate) fn push(&mut self, raw: &str) {
        let text = clip(raw.trim_end_matches(['\r', '\n']));
        if text.trim().is_empty() {
            return;
        }
        if self.lines.len() == self.capacity {
            self.lines.pop_front();
        }
        let category = self.format.category(&text);
        self.lines.push_back(LogLine {
            seq: self.next_seq,
            text,
            category,
        });
        self.next_seq += 1;
    }

    /// The cursor after the newest line (also the count of lines ever stored).
    pub(crate) fn end(&self) -> u64 {
        self.next_seq
    }

    /// `(lines, cursor after them, more matches exist, lines after `since`
    /// already evicted)`. With `since`, the oldest `max` matches at or after it,
    /// so paging loses nothing; without, the newest `max` matches (a tail).
    pub(crate) fn select(
        &self,
        since: Option<u64>,
        filter: &Filter,
        max: usize,
    ) -> (Vec<LogLine>, u64, bool, u64) {
        let max = max.clamp(1, MAX_LINES_LIMIT);
        let oldest = self.lines.front().map_or(self.next_seq, |l| l.seq);
        let start = since.unwrap_or(0).min(self.next_seq);
        let dropped = since.map_or(0, |_| oldest.saturating_sub(start));
        let mut matches = self
            .lines
            .iter()
            .filter(|l| l.seq >= start && filter.accepts(l));
        if since.is_some() {
            let lines: Vec<LogLine> = matches.by_ref().take(max).cloned().collect();
            let more = matches.next().is_some();
            let cursor = match (more, lines.last()) {
                (true, Some(last)) => last.seq + 1,
                _ => self.next_seq,
            };
            return (lines, cursor, more, dropped);
        }
        let all: Vec<&LogLine> = matches.collect();
        let skip = all.len().saturating_sub(max);
        let lines = all[skip..].iter().map(|l| (*l).clone()).collect();
        (lines, self.next_seq, skip > 0, 0)
    }
}

fn clip(text: &str) -> String {
    if text.len() <= MAX_LINE_BYTES {
        return text.to_string();
    }
    let mut end = MAX_LINE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_of(capacity: usize, lines: &[&str]) -> Ring {
        let mut ring = Ring::new(Format::Ios, capacity);
        for line in lines {
            ring.push(line);
        }
        ring
    }

    fn texts(lines: &[LogLine]) -> Vec<&str> {
        lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn evicts_oldest_and_reports_dropped_lines() {
        let ring = ring_of(3, &["a", "b", "", "c", "d", "e\n"]);
        assert_eq!(ring.end(), 5);
        let (lines, cursor, more, dropped) = ring.select(Some(0), &Filter::default(), 10);
        assert_eq!(texts(&lines), ["c", "d", "e"]);
        assert_eq!((cursor, more, dropped), (5, false, 2));
    }

    #[test]
    fn cursor_pages_forward_without_loss() {
        let ring = ring_of(100, &["1", "2", "3", "4", "5"]);
        let (first, cursor, more, _) = ring.select(Some(0), &Filter::default(), 2);
        assert_eq!(texts(&first), ["1", "2"]);
        assert_eq!((cursor, more), (2, true));
        let (second, cursor, more, _) = ring.select(Some(cursor), &Filter::default(), 10);
        assert_eq!(texts(&second), ["3", "4", "5"]);
        assert_eq!((cursor, more), (5, false));
        let (none, cursor, _, dropped) = ring.select(Some(cursor), &Filter::default(), 10);
        assert!(none.is_empty());
        assert_eq!((cursor, dropped), (5, 0));
        // A cursor from the future is clamped instead of hiding new lines.
        let (none, cursor, _, _) = ring.select(Some(99), &Filter::default(), 10);
        assert!(none.is_empty() && cursor == 5);
    }

    #[test]
    fn tail_returns_newest_matches() {
        let ring = ring_of(100, &["1", "2", "3", "4", "5"]);
        let (lines, cursor, more, _) = ring.select(None, &Filter::default(), 2);
        assert_eq!(texts(&lines), ["4", "5"]);
        assert_eq!((cursor, more), (5, true));
    }

    #[test]
    fn filtered_page_skips_non_matching_lines() {
        let ring = ring_of(
            100,
            &[
                "2026-12-09 22:34:01.000000+0900 Moru[1:2] [route] a",
                "2026-12-09 22:34:02.000000+0900 Moru[1:2] [net] b",
                "2026-12-09 22:34:03.000000+0900 Moru[1:2] [route] c",
            ],
        );
        let filter = Filter::new(None, false, Some("route")).unwrap();
        let (lines, cursor, more, _) = ring.select(Some(0), &filter, 1);
        assert_eq!(lines[0].seq, 0);
        assert_eq!((cursor, more), (1, true));
        let (lines, cursor, more, _) = ring.select(Some(cursor), &filter, 1);
        assert_eq!(lines[0].seq, 2);
        assert_eq!((cursor, more), (3, false));
    }

    #[test]
    fn long_lines_are_clipped_on_a_char_boundary() {
        let long = "가".repeat(1000);
        let ring = ring_of(10, &[&long]);
        let (lines, ..) = ring.select(None, &Filter::default(), 1);
        assert!(lines[0].text.len() <= MAX_LINE_BYTES + '…'.len_utf8());
        assert!(lines[0].text.ends_with('…'));
    }
}
