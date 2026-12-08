// owner: src/ios (warm XCUITest sessions); allowed imports: std, tokio, serde_json, uuid, super;
// forbidden imports: crate::adb, crate::tools; callers/tests: ios/mod.rs, live runs;
// verification: cargo test + Simulator and device runs.
use std::{
    collections::HashMap,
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

use super::{
    build::{xctestrun, Flavor},
    device::PhysicalDevice,
    require_booted, Target,
};

/// Seconds a runner waits for the next request before ending its session.
fn idle_secs() -> u64 {
    std::env::var("ARTEMIS_IOS_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| (30..=86_400).contains(v))
        .unwrap_or(600)
}

/// A device's session slot, locked for one request at a time.
type Slot = Arc<Mutex<Option<Session>>>;

/// One warm runner per device; devices run concurrently.
#[derive(Clone, Default)]
pub(crate) struct Runner(Arc<Mutex<HashMap<String, Slot>>>);

struct Session {
    child: Child,
    stream: BufReader<TcpStream>,
    log: PathBuf,
    last_used: Instant,
}

impl Runner {
    /// Send one request, starting or replacing the device's session as needed.
    pub(super) async fn execute(
        &self,
        target: &Target,
        request: &Value,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let started = Instant::now();
        let slot = self
            .0
            .lock()
            .await
            .entry(target.udid().to_string())
            .or_default()
            .clone();
        let mut slot = slot.lock().await;
        // Restart a few seconds before the runner's own idle exit can race a request.
        let reuse = Duration::from_secs(idle_secs() - 5);
        let reusable = match slot.as_mut() {
            Some(run) => {
                run.last_used.elapsed() < reuse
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
        let ready = started.elapsed();
        let result = run.exchange(request, timeout_ms).await;
        if request["trace"] == true {
            trace(request, ready, started.elapsed(), &result);
        }
        match result {
            Ok(mut value) => match value["error"].as_str() {
                Some(error) => Err(error.into()),
                None => {
                    if let Some(map) = value.as_object_mut() {
                        map.remove("trace");
                    }
                    Ok(value)
                }
            },
            Err(error) => {
                if let Some(mut failed) = slot.take() {
                    failed.stop().await;
                }
                Err(error)
            }
        }
    }

    /// Whether `target` has a live session that `execute` would reuse.
    pub(super) async fn is_warm(&self, target: &Target) -> bool {
        let Some(slot) = self.0.lock().await.get(target.udid()).cloned() else {
            return false;
        };
        let mut slot = slot.lock().await;
        let reuse = Duration::from_secs(idle_secs() - 5);
        slot.as_mut().is_some_and(|run| {
            run.last_used.elapsed() < reuse && matches!(run.child.try_wait(), Ok(None))
        })
    }

    pub(crate) async fn shutdown(&self) {
        let slots: Vec<_> = self.0.lock().await.drain().map(|(_, s)| s).collect();
        for slot in slots {
            if let Some(mut run) = slot.lock().await.take() {
                run.stop().await;
            }
        }
    }
}

impl Session {
    async fn start(target: &Target) -> Result<Self, String> {
        let (flavor, destination, bind, startup) = match target {
            Target::Simulator(udid) => {
                require_booted(udid).await?;
                (
                    Flavor::Simulator,
                    format!("platform=iOS Simulator,id={udid}"),
                    "loopback",
                    300,
                )
            }
            Target::Device(udid) => {
                let team = PhysicalDevice::development_team().await?;
                (
                    Flavor::Device(team),
                    format!("platform=iOS,id={udid}"),
                    "any",
                    600,
                )
            }
        };
        // The first use builds the runner; later sessions only install and run it.
        let xctestrun = xctestrun(&flavor).await?;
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
        let mut child = Command::new("xcodebuild")
            .args(["test-without-building", "-xctestrun"])
            .arg(&xctestrun)
            .args(["-destination", &destination, "-resultBundlePath"])
            .arg(scratch.join("result.xcresult"))
            .env("TEST_RUNNER_ARTEMIS_SESSION", id.to_string())
            .env("TEST_RUNNER_ARTEMIS_PORT", port.to_string())
            .env("TEST_RUNNER_ARTEMIS_BIND", bind)
            .env("TEST_RUNNER_ARTEMIS_IDLE_SECS", idle_secs().to_string())
            .env(
                "TEST_RUNNER_ARTEMIS_QUIESCENCE",
                std::env::var("ARTEMIS_IOS_QUIESCENCE").unwrap_or_default(),
            )
            .stdout(output)
            .stderr(error_output)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Could not start xcodebuild: {e}"))?;

        let stream = timeout(
            Duration::from_secs(startup),
            connect(target, port, &mut child, &log),
        )
        .await
        .map_err(|_| format!("XCUITest runner startup timed out; see {}", log.display()))??;
        let mut stream = BufReader::new(stream);
        stream
            .get_mut()
            .write_all(format!("{id}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            child,
            stream,
            log,
            last_used: Instant::now(),
        })
    }

    async fn exchange(&mut self, request: &Value, timeout_ms: u64) -> Result<Value, String> {
        let budget = Duration::from_millis(timeout_ms) + Duration::from_secs(15);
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

/// One stderr line per traced request: session wait, host round trip and the runner's phase marks.
fn trace(request: &Value, ready: Duration, total: Duration, result: &Result<Value, String>) {
    let marks = result
        .as_ref()
        .map(|value| value["trace"].to_string())
        .unwrap_or_else(|error| format!("error: {error}"));
    eprintln!(
        "ios-trace op={} session_ms={:.1} host_ms={:.1} runner={marks}",
        request["op"].as_str().unwrap_or(""),
        ready.as_secs_f64() * 1e3,
        total.as_secs_f64() * 1e3,
    );
}

/// Connect once the runner listens: loopback for a Simulator, else the tunnel address.
async fn connect(
    target: &Target,
    port: u16,
    child: &mut Child,
    log: &std::path::Path,
) -> Result<TcpStream, String> {
    let mut address = None;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!(
                "XCUITest runner exited ({status}); see {}",
                log.display()
            ));
        }
        let ip = match (target, address) {
            (Target::Simulator(_), _) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            (Target::Device(_), Some(ip)) => ip,
            // The tunnel may not exist yet while xcodebuild prepares the device.
            (Target::Device(udid), None) => match PhysicalDevice::tunnel_address(udid).await {
                Ok(ip) => ip,
                Err(_) => {
                    sleep(Duration::from_secs(1)).await;
                    continue;
                }
            },
        };
        match timeout(Duration::from_secs(2), TcpStream::connect((ip, port))).await {
            Ok(Ok(stream)) => {
                stream.set_nodelay(true).map_err(|e| e.to_string())?;
                return Ok(stream);
            }
            // Refused means the runner is not listening yet; anything else may be
            // a re-established tunnel with a new address.
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => address = Some(ip),
            _ => address = None,
        }
        sleep(Duration::from_millis(300)).await;
    }
}

/// A currently free loopback port for a Simulator runner, which shares the host network stack.
fn free_loopback_port() -> Result<u16, String> {
    std::net::TcpListener::bind("[::1]:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|e| format!("No free loopback port: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_device_without_a_session_is_not_warm() {
        let runner = Runner::default();
        let target = Target::Simulator("EB2DB54E-1334-4BFE-9FF7-BC4F96BE99A8".into());
        assert!(!runner.is_warm(&target).await);
        // A slot left empty after a failed start is not warm either.
        runner
            .0
            .lock()
            .await
            .insert(target.udid().to_string(), Slot::default());
        assert!(!runner.is_warm(&target).await);
    }
}
