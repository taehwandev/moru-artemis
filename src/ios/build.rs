// owner: src/ios (runner build cache); allowed imports: std, tokio, super::Target;
// forbidden imports: crate::adb, crate::tools; callers/tests: ios/runner.rs, mod tests;
// verification: cargo test ios::build + cold/warm runner start on Simulator and device.
//! Build the XCUITest runner once per platform/team/Xcode and reuse its `.xctestrun`.
//!
//! The runner sources are compiled into this binary, so no source checkout is
//! needed at run time. Builds land in `~/Library/Caches/moru-artemis/runner/<key>`.

use std::{
    collections::hash_map::DefaultHasher,
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use tokio::{fs, process::Command, sync::Mutex};

const SWIFT: &str = include_str!("../../ios/ArtemisRunner.swift");
const PBXPROJ: &str = include_str!("../../ios/ArtemisRunner.xcodeproj/project.pbxproj");
const SCHEME: &str =
    include_str!("../../ios/ArtemisRunner.xcodeproj/xcshareddata/xcschemes/ArtemisRunner.xcscheme");

/// What a cached build is for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Flavor {
    Simulator,
    /// A device build signed by this Apple development team.
    Device(String),
}

/// Return the `.xctestrun` for `flavor`, building it on first use.
pub(crate) async fn xctestrun(flavor: &Flavor) -> Result<PathBuf, String> {
    let dir = cache_root()?.join(cache_key(flavor, &xcode_version().await));
    // One build per flavor at a time; concurrent sessions wait for it.
    static LOCKS: OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let lock = LOCKS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "runner build lock poisoned")?
        .entry(dir.clone())
        .or_default()
        .clone();
    let _guard = lock.lock().await;
    if let Some(found) = find_xctestrun(&dir).await {
        return Ok(found);
    }
    build(flavor, &dir).await?;
    find_xctestrun(&dir)
        .await
        .ok_or_else(|| format!("Runner build produced no .xctestrun in {}", dir.display()))
}

async fn build(flavor: &Flavor, dir: &Path) -> Result<(), String> {
    let project = dir.join("src/ArtemisRunner.xcodeproj");
    let scheme_dir = project.join("xcshareddata/xcschemes");
    fs::create_dir_all(&scheme_dir)
        .await
        .map_err(|e| e.to_string())?;
    for (path, text) in [
        (dir.join("src/ArtemisRunner.swift"), SWIFT),
        (project.join("project.pbxproj"), PBXPROJ),
        (scheme_dir.join("ArtemisRunner.xcscheme"), SCHEME),
    ] {
        fs::write(path, text).await.map_err(|e| e.to_string())?;
    }
    let log = dir.join("build.log");
    let mut command = Command::new("xcodebuild");
    command
        .args(["build-for-testing", "-project"])
        .arg(&project)
        .args(["-scheme", "ArtemisRunner", "-derivedDataPath"])
        .arg(dir.join("dd"));
    match flavor {
        Flavor::Simulator => command.args([
            "-destination",
            "generic/platform=iOS Simulator",
            "CODE_SIGNING_ALLOWED=NO",
        ]),
        Flavor::Device(team) => command
            .args([
                "-destination",
                "generic/platform=iOS",
                "-allowProvisioningUpdates",
            ])
            .arg(format!("DEVELOPMENT_TEAM={team}")),
    };
    let output = command
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("Could not start xcodebuild: {e}"))?;
    let mut text = output.stdout;
    text.extend_from_slice(&output.stderr);
    let _ = fs::write(&log, &text).await;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("Runner build failed; see {}", log.display()))
    }
}

async fn find_xctestrun(dir: &Path) -> Option<PathBuf> {
    let mut entries = fs::read_dir(dir.join("dd/Build/Products")).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "xctestrun") {
            return Some(path);
        }
    }
    None
}

fn cache_root() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("ARTEMIS_IOS_RUNNER_CACHE") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Caches/moru-artemis/runner"))
}

async fn xcode_version() -> String {
    Command::new("xcodebuild")
        .arg("-version")
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Stable within one build of this binary: sources, Xcode and flavor.
fn cache_key(flavor: &Flavor, xcode: &str) -> String {
    let mut hasher = DefaultHasher::new();
    (SWIFT, PBXPROJ, SCHEME, xcode, flavor).hash(&mut hasher);
    let name = match flavor {
        Flavor::Simulator => "sim".to_string(),
        Flavor::Device(team) => format!("device-{team}"),
    };
    format!("{name}-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_separates_flavors_and_xcode_versions() {
        let sim = cache_key(&Flavor::Simulator, "Xcode 27.2");
        assert!(sim.starts_with("sim-"));
        assert_eq!(sim, cache_key(&Flavor::Simulator, "Xcode 27.2"));
        assert_ne!(sim, cache_key(&Flavor::Simulator, "Xcode 27.3"));
        let device = cache_key(&Flavor::Device("T6W3HA8EUZ".into()), "Xcode 27.2");
        assert!(device.starts_with("device-T6W3HA8EUZ-"));
    }

    #[test]
    fn embedded_sources_are_the_runner() {
        assert!(SWIFT.contains("func testServe"));
        assert!(PBXPROJ.contains("ArtemisRunner.swift"));
        assert!(SCHEME.contains("ArtemisRunner"));
    }
}
