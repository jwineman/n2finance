//! Transport-agnostic outbound HTTP GET port shared across Cloudflare Workers (`worker::Fetch`)
//! and native Rust CLI/server (`reqwest`).

use std::future::Future;

/// Outbound HTTP GET specification enforced identically across runtimes.
///
/// Implementations MUST NOT follow HTTP redirects (3xx responses must be returned verbatim so
/// SSRF/redirect checks remain centralized in [`crate::providers`]) and MUST cap body reads at
/// `max_body_bytes` (checking HTTP status before buffering large 2xx payloads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub url: String,
    pub headers: Vec<(&'static str, &'static str)>,
    pub max_body_bytes: usize,
}

impl HttpRequest {
    #[must_use]
    pub fn get(url: impl Into<String>, max_body_bytes: usize) -> Self {
        Self {
            url: url.into(),
            headers: vec![("Accept", "application/json")],
            max_body_bytes,
        }
    }

    #[must_use]
    pub fn with_header(mut self, name: &'static str, value: &'static str) -> Self {
        self.headers.push((name, value));
        self
    }
}

/// Bounded HTTP response returned by [`HttpClient::get`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Runtime-agnostic outbound HTTP client port.
pub trait HttpClient {
    fn get(&self, req: HttpRequest) -> impl Future<Output = Result<HttpResponse, String>>;
}
