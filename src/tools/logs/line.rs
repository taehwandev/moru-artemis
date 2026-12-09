// owner: src/tools/logs (one captured line); allowed imports: std; forbidden imports: tokio,
// crate::adb, crate::mcp; callers/tests: logs/ring.rs, logs/filter.rs, logs/mod.rs;
// verification: cargo test tools::logs.

/// One captured line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogLine {
    /// Position in the capture; cursors count in these.
    pub(crate) seq: u64,
    pub(crate) text: String,
    /// iOS category or Android tag, when the line has one.
    pub(crate) category: Option<String>,
}
