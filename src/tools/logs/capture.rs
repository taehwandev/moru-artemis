// owner: src/tools/logs (one background log process per device); allowed imports: std, tokio,
// super::ring, super::format, super::filter; forbidden imports: crate::adb, crate::mcp;
// callers/tests: logs/mod.rs, mod tests; verification: cargo test tools::logs::capture.
//! Run a log-streaming command in a background task that feeds a bounded
//! ring. Reads lock the ring briefly and never wait on the process.

use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::Command,
    task::JoinHandle,
    time::{sleep, Instant},
};

use super::{filter::Filter, format::Format, line::LogLine, ring::Ring};

/// Lines kept per capture; the oldest are evicted first.
const RING_CAPACITY: usize = 5000;

/// A running (or finished) log stream for one device.
pub(crate) struct Capture {
    pub(crate) app: Option<String>,
    ring: Arc<Mutex<Ring>>,
    /// How the process ended, once it has.
    exit: Arc<Mutex<Option<String>>>,
    task: JoinHandle<()>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The task owns the child; aborting it drops the child, which kills it.
        self.task.abort();
    }
}

impl Capture {
    /// Spawn `cmd` and wait up to `settle` for its first line or exit, so a
    /// failed launch is reported by the start call instead of a later read.
    pub(crate) async fn spawn(
        mut cmd: Command,
        format: Format,
        app: Option<String>,
        settle: Duration,
    ) -> Result<Self, String> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start the log stream: {e}"))?;
        let ring = Arc::new(Mutex::new(Ring::new(format, RING_CAPACITY)));
        let exit = Arc::new(Mutex::new(None));
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let task = {
            let (ring, exit) = (ring.clone(), exit.clone());
            tokio::spawn(async move {
                tokio::join!(pump(stdout, &ring), pump(stderr, &ring));
                let status = match child.wait().await {
                    Ok(status) => format!("log stream ended ({status})"),
                    Err(e) => format!("log stream ended: {e}"),
                };
                *lock(&exit) = Some(status);
            })
        };
        let capture = Self {
            app,
            ring,
            exit,
            task,
        };
        let deadline = Instant::now() + settle;
        while Instant::now() < deadline && capture.lines() == 0 && capture.exit().is_none() {
            sleep(Duration::from_millis(100)).await;
        }
        Ok(capture)
    }

    pub(crate) fn lines(&self) -> u64 {
        lock(&self.ring).end()
    }

    pub(crate) fn exit(&self) -> Option<String> {
        lock(&self.exit).clone()
    }

    pub(crate) fn select(
        &self,
        since: Option<u64>,
        filter: &Filter,
        max: usize,
    ) -> (Vec<LogLine>, u64, bool, u64) {
        lock(&self.ring).select(since, filter, max)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn pump<R: AsyncRead + Unpin>(reader: Option<R>, ring: &Mutex<Ring>) {
    let Some(reader) = reader else { return };
    let mut segments = BufReader::new(reader).split(b'\n');
    while let Ok(Some(bytes)) = segments.next_segment().await {
        lock(ring).push(&String::from_utf8_lossy(&bytes));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[tokio::test]
    async fn captures_stdout_and_stderr_then_reports_exit() {
        let cmd = sh("echo one; echo two >&2; printf 'three'");
        let capture = Capture::spawn(cmd, Format::Ios, None, Duration::from_secs(5))
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while capture.exit().is_none() && Instant::now() < deadline {
            sleep(Duration::from_millis(20)).await;
        }
        assert!(capture.exit().unwrap().contains("ended"));
        let (lines, cursor, ..) = capture.select(Some(0), &Filter::default(), 10);
        let mut texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        texts.sort();
        assert_eq!(texts, ["one", "three", "two"]);
        assert_eq!(cursor, 3);
    }

    #[tokio::test]
    async fn dropping_a_capture_stops_a_running_stream() {
        let cmd = sh("echo ready; sleep 30");
        let started = Instant::now();
        let capture = Capture::spawn(cmd, Format::Android, None, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(capture.lines(), 1);
        assert!(capture.exit().is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(capture);
    }

    #[tokio::test]
    async fn a_missing_program_fails_to_start() {
        let cmd = Command::new("/nonexistent/moru-artemis-log-stream");
        let result = Capture::spawn(cmd, Format::Ios, None, Duration::from_millis(10)).await;
        assert!(result.is_err());
    }
}
