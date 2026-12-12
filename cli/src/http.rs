//! Native `reqwest` implementation of [`backtester_web::http::HttpClient`].
//!
//! Disables redirect following, enforces a 15-second request timeout, checks HTTP status before
//! reading large payloads, and streams response bodies up to `req.max_body_bytes`.

use backtester_web::http::{HttpClient, HttpRequest, HttpResponse};
use reqwest::redirect::Policy;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ERROR_BODY_BYTES: usize = 4 * 1024; // 4 KiB snippet on non-2xx responses

/// Native outbound [`HttpClient`] powered by `reqwest` with `rustls-tls`.
#[derive(Debug, Clone)]
pub struct ReqwestHttpClient {
    client: reqwest::Client,
}

impl ReqwestHttpClient {
    /// Builds a hardened HTTP client that never follows redirects and caps request duration.
    ///
    /// # Errors
    /// Returns an error string if the TLS / HTTP client backend fails to initialize.
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| format!("Failed to initialize reqwest HTTP client: {e}"))?;
        Ok(Self { client })
    }
}

impl HttpClient for ReqwestHttpClient {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        let mut builder = self.client.get(&req.url);
        for (name, value) in req.headers {
            builder = builder.header(name, value);
        }

        let mut resp = builder
            .send()
            .await
            .map_err(|e| format!("HTTP request failed: {e}"))?;

        let status = resp.status().as_u16();
        if status == 404 || status == 429 {
            return Ok(HttpResponse {
                status,
                body: String::new(),
            });
        }

        let is_ok = (200..300).contains(&status);
        let max_bytes = if is_ok {
            req.max_body_bytes
        } else {
            MAX_ERROR_BODY_BYTES
        };

        if is_ok
            && let Some(content_len) = resp.content_length()
            && usize::try_from(content_len).map_or(true, |len| len > max_bytes)
        {
            return Err("Upstream response exceeded size limit".to_string());
        }

        let mut bytes = Vec::with_capacity(max_bytes.min(4096));
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Failed to read upstream response body: {e}"))?
        {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                if !is_ok {
                    bytes.clear();
                    break;
                }
                return Err("Upstream response exceeded size limit".to_string());
            }
            bytes.extend_from_slice(&chunk);
        }

        let body = if is_ok {
            String::from_utf8(bytes)
                .map_err(|e| format!("Upstream response was not valid UTF-8: {e}"))?
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };

        Ok(HttpResponse { status, body })
    }
}
