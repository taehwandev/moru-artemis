use std::{
    fs::File,
    net::{IpAddr, Ipv6Addr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use serde_json::Value;
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout, Instant},
};
use uuid::Uuid;

use super::{device::PhysicalDevice, require_booted, Target};

/// Restart before the runner's own 90-second idle exit can race a request.
const IDLE_REUSE: Duration = Duration::from_secs(85);

#[derive(Clone, Default)]
pub(crate) struct Runner(Arc<Mutex<Option<Session>>>);

struct Session {
    target: Target,
    child: Child,
    stream: BufReader<TcpStream>,
    log: PathBuf,
    last_used: Instant,
}

impl Runner {
    pub(super) async fn execute(
        &self,
        target: &Target,
        request: &Value,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let mut slot = self.0.lock().await;
        let reusable = match slot.as_mut() {
            Some(run) => {
                run.target == *target
                    && run.last_used.elapsed() < IDLE_REUSE
                    && run.child.try_wait().map_err(|e| e.to_string())?.is_none()
            }
            None => false,
        };
        if !reusable {
            if let Some(mut old) = slot.take() {
                old.stop().await;
            }
            *slot = Some(Session::start(target).await?);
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
    async fn start(target: &Target) -> Result<Self, String> {
        let (destination, signing, bind, startup) = match target {
            Target::Simulator(udid) => {
                require_booted(udid).await?;
                let signing = vec!["CODE_SIGNING_ALLOWED=NO".to_string()];
                (
                    format!("platform=iOS Simulator,id={udid}"),
                    signing,
                    "loopback",
                    120,
                )
            }
            Target::Device(udid) => {
                let team = PhysicalDevice::development_team().await?;
                let signing = vec![
                    "-allowProvisioningUpdates".to_string(),
                    format!("DEVELOPMENT_TEAM={team}"),
                ];
                (format!("platform=iOS,id={udid}"), signing, "any", 300)
            }
        };
        let id = Uuid::new_v4();
        let port = match target {
            Target::Simulator(_) => free_loopback_port()?,
            Target::Device(_) => 49_152 + (id.as_u128() % 16_000) as u16,
        };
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
            .args(["-scheme", "ArtemisRunner", "-destination", &destination])
            .args(["-parallel-testing-enabled", "NO", "-derivedDataPath"])
            .arg(&scratch)
            .args(&signing)
            .env("TEST_RUNNER_ARTEMIS_SESSION", id.to_string())
            .env("TEST_RUNNER_ARTEMIS_PORT", port.to_string())
            .env("TEST_RUNNER_ARTEMIS_BIND", bind)
            .stdout(output)
            .stderr(error_output)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Could not start xcodebuild: {e}"))?;

        let ready = timeout(Duration::from_secs(startup), async {
            let mut address = None;
            loop {
                ensure_running(&mut child, &log)?;
                let ip = match (target, address) {
                    (Target::Simulator(_), _) => IpAddr::V6(Ipv6Addr::LOCALHOST),
                    (Target::Device(_), Some(ip)) => ip,
                    // The tunnel may not exist yet while xcodebuild prepares the device.
                    (Target::Device(udid), None) => {
                        match PhysicalDevice::tunnel_address(udid).await {
                            Ok(ip) => ip,
                            Err(_) => {
                                sleep(Duration::from_secs(1)).await;
                                continue;
                            }
                        }
                    }
                };
                let attempt = timeout(Duration::from_secs(2), TcpStream::connect((ip, port)));
                match attempt.await {
                    Ok(Ok(stream)) => return Ok::<_, String>(stream),
                    // Refused means the runner is not listening yet; anything
                    // else may be a re-established tunnel with a new address.
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                        address = Some(ip)
                    }
                    _ => address = None,
                }
                sleep(Duration::from_millis(300)).await;
            }
        })
        .await;
        let mut stream = ready
            .map_err(|_| format!("XCUITest runner startup timed out; see {}", log.display()))??;
        stream.set_nodelay(true).map_err(|e| e.to_string())?;
        stream
            .write_all(format!("{id}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            target: target.clone(),
            child,
            stream: BufReader::new(stream),
            log,
            last_used: Instant::now(),
        })
    }

    async fn exchange(&mut self, request: &Value, timeout_ms: u64) -> Result<Value, String> {
        let budget = Duration::from_millis(timeout_ms) + Duration::from_secs(5);
        let mut line = request.to_string();
        line.push('\n');
        let log = self.log.display().to_string();
        let mut response = String::new();
        let exchange = async {
            self.stream.get_mut().write_all(line.as_bytes()).await?;
            self.stream.read_line(&mut response).await
        };
        let read = timeout(budget, exchange)
            .await
            .map_err(|_| format!("XCUITest request timed out; see {log}"))?
            .map_err(|e| format!("XCUITest runner connection failed ({e}); see {log}"))?;
        if read == 0 {
            return Err(format!("XCUITest runner closed the session; see {log}"));
        }
        self.last_used = Instant::now();
        serde_json::from_str(&response).map_err(|e| e.to_string())
    }

    /// Closing the connection ends the runner's test; xcodebuild then exits.
    async fn stop(&mut self) {
        let _ = self.stream.get_mut().shutdown().await;
        if timeout(Duration::from_secs(5), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }
}

/// A currently free loopback port for a Simulator runner, which shares the
/// host network stack.
fn free_loopback_port() -> Result<u16, String> {
    std::net::TcpListener::bind("[::1]:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|e| format!("No free loopback port: {e}"))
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
