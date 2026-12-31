//! Tests that run the real `huginn` binary as a subprocess.
//!
//! Every other test in this workspace exercises `run()` (or the web server) by
//! spawning it into the test's own Tokio runtime — a runtime that outlives the
//! thing under test. Production has no such runtime: when `main()` returns, the
//! runtime is dropped and every spawned task is cancelled. That gap is exactly
//! where the "daemon exits at startup, having probed nothing" bug lived, and it
//! is why no in-process test could see it.
//!
//! These tests close the gap by observing the shipped artefact: does the process
//! stay up, does it serve, does it actually probe.

use std::io::Write as _;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::{Child, Command};

/// Two distinct free ports, for the UI and the health listener.
///
/// Both listeners are held until both ports are known. Two separate
/// bind-to-port-0 calls release the first socket before asking for the second,
/// and the kernel may hand the same port out again: the config then names one
/// port twice, the second listener fails with "Address already in use", and
/// the binary exits at startup. That is how `binary_stays_alive_after_startup`
/// failed on `dev` on 2026-12-14. Another process can still take a port between
/// this function returning and the binary binding it — on 2026-12-28 something
/// did, and the debug UI failed with "Address already in use" on `dev`. No
/// free-port helper can close that window, so [`start_huginn`] retries instead.
fn free_ports() -> (u16, u16) {
    let a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    (
        a.local_addr().unwrap().port(),
        b.local_addr().unwrap().port(),
    )
}

/// Write a config that probes a closed local port every second, so a probe
/// result appears quickly without touching the network. InfluxDB points at a
/// dead port on purpose — write failures must not take the process down.
/// `health.port` is written explicitly, and every caller passes a free one.
/// The default is a *fixed* port because the liveness listener is on by default
/// and must be findable without configuration — which is right for a container
/// with its own network namespace, and wrong for several huginns sharing a host.
/// These tests are the second case: they run in parallel, so without this they
/// race for one socket and whichever loses exits at startup.
fn write_config(dir: &std::path::Path, ui_port: u16, health_port: u16) -> std::path::PathBuf {
    let token = dir.join("token.txt");
    std::fs::write(&token, "test-token").unwrap();

    let cfg_path = dir.join("config.yaml");
    let mut f = std::fs::File::create(&cfg_path).unwrap();
    write!(
        f,
        r#"
influx:
  url: "http://127.0.0.1:1"
  org: "testorg"
  bucket: "testbucket"
  token_file: "{token}"
  batch_size: 1
  batch_timeout_ms: 100
ui:
  enabled: true
  port: {ui_port}
health:
  enabled: true
  port: {health_port}
log:
  format: json
  level: info
probes:
  - name: "closed-port"
    type: tcp
    target: "127.0.0.1:1"
    interval_secs: 1
    timeout_secs: 1
"#,
        token = token.display().to_string().replace('\\', "/"),
        ui_port = ui_port,
        health_port = health_port,
    )
    .unwrap();
    cfg_path
}

fn spawn_huginn(cfg: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_huginn"))
        .arg("--config")
        .arg(cfg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("failed to spawn the huginn binary")
}

/// A huginn started by [`start_huginn`], with both of its listeners bound.
struct Running {
    child: Child,
    ui_port: u16,
    cfg: std::path::PathBuf,
}

/// How often [`start_huginn`] tries fresh ports before it gives up.
const START_ATTEMPTS: usize = 3;

/// Whether a dead binary's output says a port was taken, on Linux, macOS or
/// Windows. Only this failure is retried; any other exit is the test's finding.
fn lost_a_port(output: &str) -> bool {
    output.contains("Address already in use") || output.contains("os error 10048")
}

/// Start huginn on fresh ports and wait until it serves.
///
/// Ready means the debug UI answers `/health`. The health listener is bound
/// before the UI, and a failed bind of either ends the process, so a UI that
/// answers means both ports are this process's. If the binary exits because a
/// port was taken between [`free_ports`] and its own bind, that is the window
/// `free_ports` documents, not a defect: try again on new ports. Any other
/// exit, or no answer within the limit, fails the test with the binary's
/// output.
async fn start_huginn(dir: &std::path::Path) -> Running {
    let mut attempt = 0;
    'attempts: loop {
        attempt += 1;
        let (ui_port, health_port) = free_ports();
        let cfg = write_config(dir, ui_port, health_port);
        let mut child = spawn_huginn(&cfg);
        let url = format!("http://127.0.0.1:{ui_port}/health");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);

        loop {
            if let Some(status) = child.try_wait().expect("try_wait failed") {
                let out = child.wait_with_output().await.unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                if attempt < START_ATTEMPTS && (lost_a_port(&stdout) || lost_a_port(&stderr)) {
                    continue 'attempts;
                }
                panic!(
                    "binary exited on its own with {status} — it must run until signalled.\n\
                     stdout:\n{stdout}\nstderr:\n{stderr}"
                );
            }
            // Bounded, because what holds the port may not be this huginn: a
            // listener that accepts and never answers would stall the loop here,
            // and the exit check above would never run again.
            let answered = tokio::time::timeout(Duration::from_secs(1), reqwest::get(&url)).await;
            if matches!(answered, Ok(Ok(r)) if r.status().is_success()) {
                return Running {
                    child,
                    ui_port,
                    cfg,
                };
            }
            if tokio::time::Instant::now() >= deadline {
                child.kill().await.ok();
                panic!("huginn did not serve /health within 10s of starting");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Poll `f` until it returns true or `limit` elapses.
async fn wait_until<F, Fut>(limit: Duration, mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(limit, async {
        loop {
            if f().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .is_ok()
}

/// The binary must still be running a second after start.
///
/// Before the keep-alive fix this failed: the process logged "Web UI listening"
/// and exited 0 in the same millisecond, having run zero probes.
#[tokio::test]
async fn binary_stays_alive_after_startup() {
    let dir = tempfile::tempdir().unwrap();
    let Running { mut child, .. } = start_huginn(dir.path()).await;

    tokio::time::sleep(Duration::from_secs(1)).await;

    if let Some(status) = child.try_wait().expect("try_wait failed") {
        let out = child.wait_with_output().await.unwrap();
        panic!(
            "binary exited on its own with {status} — it must run until signalled.\n\
             stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }

    child.kill().await.ok();
}

/// The binary must serve /health — the web task has to survive `main` finishing
/// its setup path.
#[tokio::test]
async fn binary_serves_health_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let Running {
        mut child, ui_port, ..
    } = start_huginn(dir.path()).await;

    // start_huginn has waited for this already; ask once more so the assertion
    // is this test's own rather than a side effect of the helper.
    let url = format!("http://127.0.0.1:{ui_port}/health");
    let ok = matches!(reqwest::get(&url).await, Ok(r) if r.status().is_success());

    child.kill().await.ok();

    assert!(
        ok,
        "/health never responded — the web server did not survive startup"
    );
}

/// `huginn healthcheck` against a running huginn — exactly what the image's
/// `HEALTHCHECK` runs, as a second process, which is the only way this can be
/// tested honestly.
///
/// Both directions matter. Against a live daemon it must exit 0, or the
/// container is marked unhealthy while it is working. Against nothing at all it
/// must exit non-zero, or the check reports healthy for a process that is gone —
/// which is worse than having no check, because it looks like one.
#[tokio::test]
async fn healthcheck_subcommand_reports_liveness_of_a_running_binary() {
    let dir = tempfile::tempdir().unwrap();
    let (ui_port, health_port) = free_ports();
    let idle_cfg = write_config(dir.path(), ui_port, health_port);

    // Nothing running yet: the check must fail.
    let before = Command::new(env!("CARGO_BIN_EXE_huginn"))
        .arg("--config")
        .arg(&idle_cfg)
        .arg("healthcheck")
        .output()
        .await
        .expect("failed to run the healthcheck subcommand");
    assert!(
        !before.status.success(),
        "healthcheck reported success with no huginn running: {}",
        String::from_utf8_lossy(&before.stderr)
    );

    // start_huginn writes a new config on fresh ports; the check below reads it.
    let Running { mut child, cfg, .. } = start_huginn(dir.path()).await;

    // Poll the subcommand itself rather than the socket — the thing under test
    // is the command the container runs, not the port it happens to use.
    let healthy = wait_until(Duration::from_secs(15), || {
        let cfg = cfg.clone();
        async move {
            Command::new(env!("CARGO_BIN_EXE_huginn"))
                .arg("--config")
                .arg(&cfg)
                .arg("healthcheck")
                .output()
                .await
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
    })
    .await;

    child.kill().await.ok();

    assert!(
        healthy,
        "healthcheck never reported a running huginn as healthy"
    );
}

/// Running the binary with no subcommand must still start the daemon.
///
/// The image's ENTRYPOINT carries no subcommand, so if adding one had made it
/// required, every existing deployment would fail at once — and the failure
/// would be a usage message, which reads nothing like "your monitor is down".
#[tokio::test]
async fn binary_without_a_subcommand_still_runs_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    // spawn_huginn passes no subcommand — the ENTRYPOINT shape.
    let Running {
        mut child, ui_port, ..
    } = start_huginn(dir.path()).await;

    let url = format!("http://127.0.0.1:{ui_port}/health");
    let serving = matches!(reqwest::get(&url).await, Ok(r) if r.status().is_success());

    child.kill().await.ok();
    assert!(
        serving,
        "the bare binary did not start the daemon — the container contract is broken"
    );
}

/// The binary must actually execute probes and expose the result.
///
/// Liveness alone is not enough: a process that stays up but never probes is
/// just as broken for a monitor. This asserts the probe loop really ticks.
#[tokio::test]
async fn binary_executes_probes_and_reports_them() {
    let dir = tempfile::tempdir().unwrap();
    let Running {
        mut child, ui_port, ..
    } = start_huginn(dir.path()).await;

    let url = format!("http://127.0.0.1:{ui_port}/metrics/latest");
    let probed = wait_until(Duration::from_secs(15), || async {
        // The probe targets a closed port, so it reports down — that is still a
        // completed probe, which is what is being asserted here.
        match reqwest::get(&url).await {
            Ok(r) => matches!(r.text().await, Ok(body) if body.contains("closed-port")),
            Err(_) => false,
        }
    })
    .await;

    child.kill().await.ok();

    assert!(
        probed,
        "no probe result appeared within 15s — the scheduler never ran a probe"
    );
}

/// `docker stop` and systemd send SIGTERM. The built program must take it as
/// a request to shut down — stop the probes, drain the writer, exit 0 — not
/// die of it. Catching only SIGINT once lost every buffered result on each
/// restart (AGENTS.md §6), and nothing but a signal sent to the real binary
/// shows that the handler is installed. Unix only: Windows has no SIGTERM.
#[cfg(unix)]
#[tokio::test]
async fn sigterm_shuts_the_binary_down_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let Running { child, .. } = start_huginn(dir.path()).await;

    let pid = child.id().expect("the child is running").to_string();
    let sent = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("could not run kill");
    assert!(sent.success(), "kill -TERM {pid} failed");

    // InfluxDB is unreachable in this config, so the drain runs into its
    // default bound before the process returns; allow that plus slack.
    // wait_with_output reads the pipes while it waits, so a chatty shutdown
    // cannot fill them and block the process it is waiting for.
    let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .expect("the binary did not exit within 20 s of SIGTERM")
        .expect("wait failed");
    assert!(
        out.status.success(),
        "exited with {} after SIGTERM, expected 0.\nstdout:\n{}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}
