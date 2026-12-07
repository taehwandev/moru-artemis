// owner: PowerSnapshot (wakefulness + keyguard) parsed from dumpsys output;
// allowed imports: power::wakefulness; forbidden imports: crate::mcp,
// crate::elements; callers/tests: power::device, power::guard, tests below;
// verification: cargo test + real-device check.

use super::wakefulness::Wakefulness;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerSnapshot {
    pub wakefulness: Wakefulness,
    pub keyguard_showing: bool,
    pub keyguard_occluded: bool,
}

impl PowerSnapshot {
    pub const LOCKED_MESSAGE: &'static str =
        "Device is locked: the lock screen (keyguard) is showing. \
         Unlock the device by hand, then retry. moru-artemis never enters a PIN, password or \
         pattern and does not bypass the lock screen.";

    /// The lock screen is up and not covered by an app that may show over it.
    pub fn locked(&self) -> bool {
        self.keyguard_showing && !self.keyguard_occluded
    }

    /// Parse `dumpsys power` (mWakefulness) and the `KeyguardServiceDelegate`
    /// block of `dumpsys window policy`.
    pub fn parse(text: &str) -> Self {
        let mut snap = PowerSnapshot {
            wakefulness: Wakefulness::Unknown,
            keyguard_showing: false,
            keyguard_occluded: false,
        };
        let mut in_keyguard = false;
        for line in text.lines() {
            let line = line.trim();
            if let Some(value) = line.strip_prefix("mWakefulness=") {
                if snap.wakefulness == Wakefulness::Unknown {
                    snap.wakefulness = Wakefulness::parse(value);
                }
            } else if line.starts_with("KeyguardServiceDelegate") {
                in_keyguard = true;
            } else if in_keyguard {
                if let Some(v) = line.strip_prefix("showing=") {
                    snap.keyguard_showing = v.trim() == "true";
                } else if let Some(v) = line.strip_prefix("occluded=") {
                    snap.keyguard_occluded = v.trim() == "true";
                }
            }
        }
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAKE_UNLOCKED: &str = "  mWakefulness=Awake\nmWakefulness=1\n    KeyguardServiceDelegate\n      showing=false\n      inputRestricted=false\n      occluded=false\n";

    #[test]
    fn parses_awake_unlocked() {
        let snap = PowerSnapshot::parse(AWAKE_UNLOCKED);
        assert_eq!(snap.wakefulness, Wakefulness::Awake);
        assert!(!snap.locked());
    }

    #[test]
    fn parses_dozing_and_missing() {
        let dozing = PowerSnapshot::parse("  mWakefulness=Dozing\nmWakefulness=3\n");
        assert_eq!(dozing.wakefulness, Wakefulness::Dozing);
        assert_eq!(PowerSnapshot::parse("").wakefulness, Wakefulness::Unknown);
    }

    #[test]
    fn keyguard_locked_unless_occluded() {
        let locked = "mWakefulness=Awake\n    KeyguardServiceDelegate\n      showing=true\n      inputRestricted=true\n      occluded=false\n";
        assert!(PowerSnapshot::parse(locked).locked());
        let occluded = "mWakefulness=Awake\n    KeyguardServiceDelegate\n      showing=true\n      inputRestricted=true\n      occluded=true\n";
        assert!(!PowerSnapshot::parse(occluded).locked());
    }

    #[test]
    fn ignores_showing_outside_keyguard_block() {
        let text = "mWakefulness=Awake\n  showing=true\n    KeyguardServiceDelegate\n      showing=false\n";
        assert!(!PowerSnapshot::parse(text).locked());
    }
}
