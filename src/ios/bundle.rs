// owner: src/ios (bundle identifier validation); allowed imports: std; forbidden imports: tokio,
// crate::adb; callers/tests: ios/mod.rs, tools/logs/source.rs, mod tests; verification: cargo test ios::bundle.

/// `bundle` when it is a reverse-DNS app bundle identifier.
pub(crate) fn bundle_id(bundle: &str) -> Result<&str, String> {
    if bundle.len() > 255
        || !bundle.contains('.')
        || bundle.split('.').any(|segment| {
            segment.is_empty()
                || !segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err("bundle_id must be an app bundle identifier".into());
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_id_accepts_reverse_dns_only() {
        assert!(bundle_id("app.thdev.moru.mobile").is_ok());
        for bad in ["", "nodot", "a..b", "a.b c", "a.b/c"] {
            assert!(bundle_id(bad).is_err(), "{bad}");
        }
    }
}
