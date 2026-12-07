// owner: Wakefulness enum parsed from `dumpsys power`; allowed imports: std;
// forbidden imports: crate::mcp, crate::elements; callers/tests: power::state,
// power::device, power::guard, tests below; verification: cargo test.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wakefulness {
    Awake,
    Asleep,
    Dozing,
    Dreaming,
    Unknown,
}

impl Wakefulness {
    /// Parse an `mWakefulness=` value, either the name or the numeric form.
    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "Awake" | "1" => Wakefulness::Awake,
            "Asleep" | "0" => Wakefulness::Asleep,
            "Dreaming" | "2" => Wakefulness::Dreaming,
            "Dozing" | "3" => Wakefulness::Dozing,
            _ => Wakefulness::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Wakefulness::Awake => "Awake",
            Wakefulness::Asleep => "Asleep",
            Wakefulness::Dozing => "Dozing",
            Wakefulness::Dreaming => "Dreaming",
            Wakefulness::Unknown => "Unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_names_and_numbers() {
        assert_eq!(Wakefulness::parse("Awake"), Wakefulness::Awake);
        assert_eq!(Wakefulness::parse("3"), Wakefulness::Dozing);
        assert_eq!(Wakefulness::parse("Asleep"), Wakefulness::Asleep);
        assert_eq!(Wakefulness::parse("Dreaming"), Wakefulness::Dreaming);
        assert_eq!(Wakefulness::parse("weird"), Wakefulness::Unknown);
        assert_eq!(Wakefulness::Dozing.as_str(), "Dozing");
    }
}
