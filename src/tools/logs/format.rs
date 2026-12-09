// owner: src/tools/logs (log line formats); allowed imports: std, regex; forbidden imports: tokio,
// crate::adb, crate::mcp; callers/tests: logs/ring.rs, logs/mod.rs, mod tests;
// verification: cargo test tools::logs::format.
//! Read the category/tag out of iOS console and Android logcat lines.

use std::sync::OnceLock;

use regex::Regex;

/// Which device log format a capture produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// `os_log`/`Logger` lines mirrored by `OS_ACTIVITY_DT_MODE=YES`.
    Ios,
    /// `logcat -v threadtime`.
    Android,
}

fn ios_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // `2026-12-09 22:34:01.843045+0900 Moru[10597:933932] [route] event=...`
    RE.get_or_init(|| {
        Regex::new(r"^\d{4}-\d\d-\d\d \S+ .+?\[\d+:[0-9a-fA-Fx]+\] (?:\[([^\]]+)\] )?")
            .expect("valid iOS log regex")
    })
}

fn android_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // `12-09 22:34:01.843  1234  5678 I Tag: message` (optionally with a year).
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:\d{4}-)?\d\d-\d\d \d\d:\d\d:\d\d\.\d+\s+\d+\s+\d+\s+[VDIWEFA]\s+(.*?)\s*: ",
        )
        .expect("valid logcat regex")
    })
}

impl Format {
    /// The iOS category or Android tag; `None` for banners and other output.
    pub(crate) fn category(self, line: &str) -> Option<String> {
        let re = match self {
            Self::Ios => ios_re(),
            Self::Android => android_re(),
        };
        let raw = re.captures(line)?.get(1)?.as_str();
        Some(match self {
            // `[subsystem:category]` keeps only the category.
            Self::Ios => raw.rsplit_once(':').map_or(raw, |(_, c)| c).to_string(),
            Self::Android => raw.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Format::{Android, Ios};

    #[test]
    fn reads_ios_console_categories() {
        let line = "2026-12-09 22:34:01.843045+0900 Moru[10597:933932] [route] \
event=route_selected stage=offline";
        assert_eq!(Ios.category(line).as_deref(), Some("route"));
        let sub =
            "2026-12-09 22:34:01.843045+0900 Moru Mobile[7:0x1a2b] [app.thdev.moru:net] GET /";
        assert_eq!(Ios.category(sub).as_deref(), Some("net"));
        let plain = "2026-12-09 22:34:01.843045+0900 Moru[10597:933932] no category";
        assert_eq!(Ios.category(plain), None);
        assert_eq!(Ios.category("Launched application with bundle id"), None);
    }

    #[test]
    fn reads_android_threadtime_tags() {
        let line = "12-09 22:34:01.843  1234  5678 I MoruRoute: event=route_selected";
        assert_eq!(Android.category(line).as_deref(), Some("MoruRoute"));
        let spaced = "12-09 22:34:01.843 31000 31012 W Some Tag  : warn: twice";
        assert_eq!(Android.category(spaced).as_deref(), Some("Some Tag"));
        let year = "2026-12-09 22:34:01.843  42  43 E ActivityManager: ANR";
        assert_eq!(Android.category(year).as_deref(), Some("ActivityManager"));
        assert_eq!(Android.category("--------- beginning of main"), None);
    }
}
