/// TDD: Integration tests for config loading + ENV overrides.
/// Written FIRST — RED phase.
use huginn_core::config::{AppConfig, LogFormat, ProbeType};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// Held by every test that loads a config or changes the environment. The
/// process environment is shared by all tests of this binary, which run in
/// parallel: without it, `INFLUX_URL` set by one test reached the load of
/// another, and the assertion that failed was in a test that set nothing.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_lock() -> MutexGuard<'static, ()> {
    // A test that panicked while holding the lock leaves it poisoned; the
    // environment it guards was restored by `EnvVar`'s drop all the same.
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sets a variable for one test and removes it again, also when the test panics.
/// Declared after the lock guard, so it is dropped — and the variable removed —
/// while the lock is still held. Such a test calls `AppConfig::load` itself,
/// because `load` below takes the lock, and it is not re-entrant.
struct EnvVar(&'static str);

impl EnvVar {
    fn set(key: &'static str, value: &str) -> Self {
        std::env::set_var(key, value);
        Self(key)
    }
}

impl Drop for EnvVar {
    fn drop(&mut self) {
        std::env::remove_var(self.0);
    }
}

fn load(path: impl AsRef<Path>) -> huginn_core::error::Result<AppConfig> {
    let _guard = env_lock();
    AppConfig::load(path)
}

fn write_config(content: &str) -> tempfile::NamedTempFile {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    write!(f, "{content}").unwrap();
    f
}

const VALID_CONFIG: &str = r#"
influx:
  url: "http://localhost:8086"
  org: "testorg"
  bucket: "testbucket"
  token_file: "/dev/null"
probes:
  - name: "web"
    type: http
    target: "https://example.com"
    interval_secs: 30
    timeout_secs: 5
    expected_status: 200
"#;

#[test]
fn loads_valid_config_file() {
    let f = write_config(VALID_CONFIG);
    let cfg = load(f.path()).expect("should load");
    assert_eq!(cfg.influx.org, "testorg");
    assert_eq!(cfg.probes.len(), 1);
    assert_eq!(cfg.probes[0].probe_type, ProbeType::Http);
}

#[test]
fn returns_error_on_missing_file() {
    let result = load("/nonexistent/path/config.yaml");
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("Cannot read"));
}

#[test]
fn returns_error_on_invalid_yaml() {
    let f = write_config("not: valid: yaml: [[[");
    let result = load(f.path());
    assert!(result.is_err());
}

#[test]
fn env_overrides_influx_url() {
    let _guard = env_lock();
    let _var = EnvVar::set("INFLUX_URL", "http://override:9999");
    let f = write_config(VALID_CONFIG);
    let cfg = AppConfig::load(f.path()).unwrap();
    assert_eq!(cfg.influx.url, "http://override:9999");
}

#[test]
fn env_token_file_never_reads_inline_token() {
    // INFLUX_TOKEN (not INFLUX_TOKEN_FILE) must NOT be read — security requirement
    let _guard = env_lock();
    let _var = EnvVar::set("INFLUX_TOKEN", "should-be-ignored");
    let f = write_config(VALID_CONFIG);
    let cfg = AppConfig::load(f.path()).unwrap();
    // token_file should still be whatever is in YAML, not "should-be-ignored"
    assert_ne!(cfg.influx.token_file, "should-be-ignored");
}

#[test]
fn env_log_format_json_overrides_pretty() {
    let _guard = env_lock();
    let _var = EnvVar::set("HUGINN_LOG_FORMAT", "json");
    let f = write_config(VALID_CONFIG);
    let cfg = AppConfig::load(f.path()).unwrap();
    assert_eq!(cfg.log.format, LogFormat::Json);
}

#[test]
fn ui_disabled_by_default() {
    let f = write_config(VALID_CONFIG);
    let cfg = load(f.path()).unwrap();
    assert!(!cfg.ui.enabled);
    assert_eq!(cfg.ui.port, 9116);
    assert_eq!(cfg.ui.bind, "127.0.0.1");
}
