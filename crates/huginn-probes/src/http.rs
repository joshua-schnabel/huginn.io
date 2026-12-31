use std::time::Instant;

use huginn_core::config::ProbeConfig;
use huginn_core::types::{redact_url_userinfo, ProbeResult};
use reqwest::Client;

use crate::{with_probe_timeout, Probe};
use async_trait::async_trait;

/// HTTP/HTTPS status check.
///
/// Owns the `reqwest::Client` — the one piece of genuinely shared probe state.
/// It carries the connection pool, so it is built once here rather than per
/// tick, and it no longer has to be threaded through probe loops that don't
/// speak HTTP.
pub struct HttpProbe {
    /// An error rather than a panic when the client cannot be built.
    ///
    /// `ProbeRegistry::new()` runs during startup, and the `Probe` contract is
    /// that a failure is *data* — a `ProbeResult` saying what went wrong — not
    /// something that takes the process down. A monitor that dies while being
    /// constructed has told nobody anything, and it would take every other
    /// probe with it.
    client: Result<Client, String>,
}

impl HttpProbe {
    pub fn new() -> Self {
        Self {
            client: build_client().map_err(|e| format!("could not build an HTTP client: {e}")),
        }
    }
}

impl Default for HttpProbe {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Probe for HttpProbe {
    async fn probe(&self, cfg: &ProbeConfig) -> ProbeResult {
        match &self.client {
            Ok(client) => probe(cfg, client).await,
            Err(msg) => ProbeResult::failure(
                &cfg.name,
                cfg.probe_type.to_string(),
                redact_url_userinfo(&cfg.target),
                0.0,
                msg.clone(),
            ),
        }
    }
}

/// Perform an HTTP/HTTPS GET request and measure response time.
///
/// **The measurement ends at the response headers, not the body.** `send()`
/// resolves once the status line and headers have arrived; the body is never
/// read. That is deliberate and is part of the stable surface
/// (`docs/versioning.md`): an uptime probe asks "did the server answer, and
/// how quickly", and including the body would make `response_ms` depend on the
/// size of whatever the endpoint happens to return — a page growing by a
/// megabyte would look exactly like a server getting slower. It also means a
/// large or slow body cannot occupy the probe.
pub async fn probe(cfg: &ProbeConfig, client: &Client) -> ProbeResult {
    let expected = cfg.expected_status.unwrap_or(200);
    let start = Instant::now();
    let probe_type = cfg.probe_type.to_string();
    // The request uses the target as written; everything shown uses this. A
    // URL with credentials in it would otherwise put them into the log, the
    // debug UI, the Prometheus labels and the InfluxDB tags.
    let shown = redact_url_userinfo(&cfg.target);

    let result = with_probe_timeout(
        cfg.timeout(),
        &format!("timeout after {}s", cfg.timeout_secs),
        // Without the URL: reqwest's error text repeats it, credentials included,
        // and the result names the target already.
        async {
            client
                .get(&cfg.target)
                .send()
                .await
                .map_err(reqwest::Error::without_url)
        },
    )
    .await;
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;

    match result {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if status == expected {
                ProbeResult::success(&cfg.name, &probe_type, &shown, elapsed, Some(status))
            } else {
                ProbeResult::failure(
                    &cfg.name,
                    &probe_type,
                    &shown,
                    elapsed,
                    format!("unexpected status {status}, expected {expected}"),
                )
            }
        }
        Err(msg) => ProbeResult::failure(&cfg.name, &probe_type, &shown, elapsed, msg),
    }
}

/// Build a shared reqwest client.
///
/// Returns a `Result`: this is a startup-time failure with a cause worth
/// reporting (a broken TLS backend, an unreadable root store), not an
/// unreachable invariant, so it does not belong behind an `expect`.
pub fn build_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .use_rustls_tls()
        // Don't follow redirects: an uptime check must judge the URL it was
        // given. Following (reqwest's default, up to 10 hops) would let
        // `expected_status: 200` silently pass for a 301→200 chain and fold the
        // extra round-trips into the measured response time.
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use huginn_core::config::{ProbeConfig, ProbeType};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn http_cfg(url: &str, expected_status: Option<u16>) -> ProbeConfig {
        ProbeConfig {
            name: "test-http".into(),
            probe_type: ProbeType::Http,
            target: url.into(),
            interval_secs: 10,
            timeout_secs: 5,
            expected_status,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn succeeds_on_200() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = http_cfg(&server.uri(), Some(200));
        let result = probe(&cfg, &client).await;

        assert!(result.up);
        assert_eq!(result.status_code, Some(200));
    }

    #[tokio::test]
    async fn credentials_in_the_target_are_used_but_never_shown() {
        use wiremock::matchers::header;
        let server = MockServer::start().await;
        // Basic auth for user:hunter2 — the request must still carry it.
        Mock::given(method("GET"))
            .and(header("authorization", "Basic dXNlcjpodW50ZXIy"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let url = server.uri().replace("http://", "http://user:hunter2@");
        let result = probe(&http_cfg(&url, Some(200)), &client).await;
        assert!(
            result.up,
            "the credentials were not sent: {:?}",
            result.error
        );
        assert!(
            result.target.starts_with("http://***@127.0.0.1:"),
            "got {}",
            result.target
        );

        // And a failure's error text does not repeat them either.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let refused = probe(
            &http_cfg(&format!("http://user:hunter2@127.0.0.1:{port}/"), Some(200)),
            &client,
        )
        .await;
        assert!(!refused.up);
        let shown = format!("{} {}", refused.target, refused.error.unwrap_or_default());
        assert!(!shown.contains("hunter2"), "got {shown}");
    }

    #[tokio::test]
    async fn fails_on_unexpected_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = http_cfg(&server.uri(), Some(200));
        let result = probe(&cfg, &client).await;

        assert!(!result.up);
        assert!(result.error.as_deref().unwrap_or("").contains("503"));
    }

    #[tokio::test]
    async fn defaults_expected_status_200() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        // No expected_status set → defaults to 200
        let cfg = http_cfg(&server.uri(), None);
        let result = probe(&cfg, &client).await;

        assert!(result.up);
    }

    #[tokio::test]
    async fn fails_on_unreachable_host() {
        let client = build_client().expect("test client");
        let cfg = ProbeConfig {
            timeout_secs: 1,
            ..http_cfg("http://127.0.0.1:19999", Some(200))
        };
        let result = probe(&cfg, &client).await;
        assert!(!result.up);
    }

    #[tokio::test]
    async fn fails_on_404_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = http_cfg(&server.uri(), Some(200));
        let result = probe(&cfg, &client).await;
        assert!(!result.up);
        assert!(result.error.as_deref().unwrap_or("").contains("404"));
    }

    #[tokio::test]
    async fn fails_on_500_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = http_cfg(&server.uri(), Some(200));
        let result = probe(&cfg, &client).await;
        assert!(!result.up);
        assert!(result.error.as_deref().unwrap_or("").contains("500"));
    }

    /// A redirect must not be followed: the probe judges the URL it was given,
    /// so a 301 with `expected_status: 200` is DOWN, not a silent pass.
    #[tokio::test]
    async fn does_not_follow_redirects() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(301).insert_header("Location", "/elsewhere"))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = http_cfg(&server.uri(), Some(200));
        let result = probe(&cfg, &client).await;

        assert!(!result.up, "a 301 must not be followed to a 200");
        assert!(
            result.error.as_deref().unwrap_or("").contains("301"),
            "error should report the redirect status: {:?}",
            result.error
        );
    }

    #[tokio::test]
    async fn https_probe_type_is_reflected_in_result() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = build_client().expect("test client");
        let cfg = ProbeConfig {
            probe_type: ProbeType::Https,
            ..http_cfg(&server.uri(), Some(200))
        };
        let result = probe(&cfg, &client).await;
        assert!(result.up);
        assert_eq!(result.probe_type, "https");
    }
}
