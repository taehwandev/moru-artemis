// owner: src/ios (destination addressing); allowed imports: uuid; forbidden imports: tokio, crate::adb;
// callers/tests: ios/mod.rs, ios/runner.rs, mod tests; verification: cargo test ios::target.
use uuid::Uuid;

/// An explicitly addressed iOS destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// A Simulator, by its uppercase CoreSimulator UUID.
    Simulator(String),
    /// A physical iPhone/iPad, by its uppercase hardware UDID.
    Device(String),
}

impl Target {
    /// Parse a full UDID: a 36-character UUID names a Simulator; a hardware
    /// UDID (`XXXXXXXX-XXXXXXXXXXXXXXXX` or 40 hex digits) names a device.
    pub(crate) fn parse(udid: &str) -> Result<Self, String> {
        let hex = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit());
        let upper = udid.to_ascii_uppercase();
        if udid.len() == 36 && Uuid::parse_str(udid).is_ok() {
            return Ok(Self::Simulator(upper));
        }
        let hardware = match udid.split_once('-') {
            Some((a, b)) => a.len() == 8 && b.len() == 16 && hex(a) && hex(b),
            None => udid.len() == 40 && hex(udid),
        };
        if hardware {
            Ok(Self::Device(upper))
        } else {
            Err("udid must be a full Simulator or device UDID from ios_devices".into())
        }
    }

    pub(crate) fn udid(&self) -> &str {
        match self {
            Self::Simulator(udid) | Self::Device(udid) => udid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_distinguishes_simulator_and_device_udids() {
        assert_eq!(
            Target::parse("2580af8a-a230-4f73-acd6-683d5f5b8ddc").unwrap(),
            Target::Simulator("2580AF8A-A230-4F73-ACD6-683D5F5B8DDC".into())
        );
        assert_eq!(
            Target::parse("00008140-001c2c1c0ee1401c").unwrap(),
            Target::Device("00008140-001C2C1C0EE1401C".into())
        );
        assert!(matches!(
            Target::parse(&"a1".repeat(20)).unwrap(),
            Target::Device(_)
        ));
        for bad in [
            "",
            "booted",
            "00008140-001C2C1C0EE1401",
            "0000814G-001C2C1C0EE1401C",
        ] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
    }
}
