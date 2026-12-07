use std::{fs::File, path::PathBuf, sync::Arc, time::Duration};

use serde_json::Value;
use tokio::{
    fs,
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout, Instant},
};
use uuid::Uuid;

use super::{require_booted, simctl};

const RUNNER_BUNDLE: &str = "dev.moru.artemis.runner.xctrunner";
const POLL: Duration = Duration::from_millis(30);

#[derive(Clone, Default)]
pub(crate) struct Runner(Arc<Mutex<Option<Session>>>);

struct Session {
    udid: String,
    child: Child,
    mailbox: PathBuf,
    log: PathBuf,
}

impl Runner {
    pub(super) async fn execute(
        &self,
        udid: &str,
        request: &Value,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let mut slot = self.0.lock().await;
        let reusable = match slot.as_mut() {
            Some(run) => {
                run.udid == udid
                    && run.child.try_wait().map_err(|e| e.to_string())?.is_none()
                    && run.mailbox.is_dir()
            }
            None => false,
        };
        if !reusable {
            if let Some(mut old) = slot.take() {
                old.stop().await;
            }
            *slot = Some(Session::start(udid).await?);
        }
        let Some(run) = slot.as_mut() else {
            return Err("XCUITest runner unavailable".into());
        };
        match run.exchange(request, timeout_ms).await {
            Ok(value) => match value["error"].as_str() {
                Some(error) => Err(error.into()),
                None => Ok(value),
            },
            Err(error) => {
                if let Some(mut failed) = slot.take() {
                    failed.stop().await;
                }
                Err(error)
            }
        }
    }

    pub(crate) async fn shutdown(&self) {
        if let Some(mut run) = self.0.lock().await.take() {
            run.stop().await;
        }
    }
}

impl Session {
    async fn start(udid: &str) -> Result<Self, String> {
        require_booted(udid).await?;
        let id = Uuid::new_v4().to_string();
        let scratch = std::env::temp_dir().join(format!("moru-artemis-ios-{id}"));
        fs::create_dir(&scratch).await.map_err(|e| e.to_string())?;
        let log = scratch.join("xcodebuild.log");
        let output = File::create(&log).map_err(|e| e.to_string())?;
        let error_output = output.try_clone().map_err(|e| e.to_string())?;
        let project = std::env::var_os("ARTEMIS_IOS_RUNNER_PROJECT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ios/ArtemisRunner.xcodeproj")
            });
        let mut child = Command::new("xcodebuild")
            .args(["test", "-project"])
            .arg(project)
            .args(["-scheme", "ArtemisRunner", "-destination"])
            .arg(format!("platform=iOS Simulator,id={udid}"))
            .args(["-parallel-testing-enabled", "NO", "-derivedDataPath"])
            .arg(&scratch)
            .arg("CODE_SIGNING_ALLOWED=NO")
            .env("TEST_RUNNER_ARTEMIS_SESSION", &id)
            .stdout(output)
            .stderr(error_output)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Could not start xcodebuild: {e}"))?;

        let ready = timeout(Duration::from_secs(120), async {
            loop {
                ensure_running(&mut child, &log)?;
                if let Ok(bytes) = simctl(&["get_app_container", udid, RUNNER_BUNDLE, "data"]).await
                {
                    let path = PathBuf::from(String::from_utf8_lossy(&bytes).trim())
                        .join("Documents")
                        .join(&id);
                    if path.is_absolute() && path.join("ready").is_file() {
                        return Ok::<_, String>(path);
                    }
                }
                sleep(Duration::from_millis(300)).await;
            }
        })
        .await;
        let mailbox = ready
            .map_err(|_| format!("XCUITest runner startup timed out; see {}", log.display()))??;
        Ok(Self {
            udid: udid.into(),
            child,
            mailbox,
            log,
        })
    }

    async fn exchange(&mut self, request: &Value, timeout_ms: u64) -> Result<Value, String> {
        let stage = self.mailbox.join("request.tmp");
        let input = self.mailbox.join("request.json");
        let output = self.mailbox.join("response.json");
        let budget = Duration::from_millis(timeout_ms) + Duration::from_secs(5);
        let deadline = Instant::now() + budget;
        fs::write(&stage, request.to_string())
            .await
            .map_err(|e| e.to_string())?;
        fs::rename(stage, input).await.map_err(|e| e.to_string())?;

        loop {
            match fs::read(&output).await {
                Ok(bytes) => {
                    fs::remove_file(&output).await.map_err(|e| e.to_string())?;
                    return serde_json::from_slice(&bytes).map_err(|e| e.to_string());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            ensure_running(&mut self.child, &self.log)?;
            if Instant::now() >= deadline {
                return Err(format!(
                    "XCUITest request timed out; see {}",
                    self.log.display()
                ));
            }
            sleep(POLL).await;
        }
    }

    async fn stop(&mut self) {
        let _ = fs::write(self.mailbox.join("stop"), []).await;
        if timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }
}

fn ensure_running(child: &mut Child, log: &std::path::Path) -> Result<(), String> {
    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
        return Err(format!(
            "XCUITest runner exited ({status}); see {}",
            log.display()
        ));
    }
    Ok(())
}
