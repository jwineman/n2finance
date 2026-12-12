//! Cloudflare Workers [`HttpClient`] implementation backed by `worker::Fetch`.
//!
//! Enforces `RequestRedirect::Manual` (the only non-following redirect mode supported by
//! `workerd`), checks HTTP status before buffering large payloads, and enforces per-request body
//! byte limits on both `Content-Length` and streamed chunks.

use backtester_web::http::{HttpClient, HttpRequest, HttpResponse};
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

const MAX_ERROR_BODY_BYTES: usize = 4 * 1024; // 4 KiB snippet on non-2xx responses

struct WorkerRequestSpec {
    url: String,
    headers: Vec<(&'static str, &'static str)>,
    redirect: RequestRedirect,
}

impl WorkerRequestSpec {
    fn from_http(req: HttpRequest) -> Self {
        Self {
            url: req.url,
            headers: req.headers,
            // Cloudflare Workers (`workerd`) rejects `RequestRedirect::Error` ("error") with a
            // TypeError inside `new Request(...)`; only "manual" and "follow" are supported.
            // `Manual` prevents following redirects; 3xx statuses are handled by `backtester_web`.
            redirect: RequestRedirect::Manual,
        }
    }

    fn into_worker_request(self) -> Result<Request, String> {
        let headers = Headers::new();
        for (name, value) in self.headers {
            let _ = headers.set(name, value);
        }

        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(self.redirect);

        Request::new_with_init(&self.url, &init)
            .map_err(|e| format!("Failed to construct Worker outbound request: {e}"))
    }
}

/// Outbound [`HttpClient`] using Cloudflare Workers `Fetch`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WorkerHttpClient;

impl HttpClient for WorkerHttpClient {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        let max_ok_bytes = req.max_body_bytes;
        let worker_req = WorkerRequestSpec::from_http(req).into_worker_request()?;

        let mut resp = Fetch::Request(worker_req)
            .send()
            .await
            .map_err(|e| format!("Worker fetch failed: {e}"))?;

        let status = resp.status_code();
        // Check status BEFORE buffering large payloads so 404/429 never waste isolate RAM.
        if status == 404 || status == 429 {
            return Ok(HttpResponse {
                status,
                body: String::new(),
            });
        }

        let is_ok = (200..300).contains(&status);
        let max_bytes = if is_ok {
            max_ok_bytes
        } else {
            MAX_ERROR_BODY_BYTES
        };

        if is_ok && crate::content_length_exceeds(resp.headers(), max_bytes) {
            return Err("Upstream response exceeded size limit".to_string());
        }

        let stream = resp
            .stream()
            .map_err(|e| format!("Failed to open upstream response stream: {e}"))?;

        let bytes = match crate::read_bounded_stream(stream, max_bytes).await {
            Ok(bytes) => bytes,
            Err(crate::BoundedReadError::TooLarge) if !is_ok => Vec::new(),
            Err(crate::BoundedReadError::TooLarge) => {
                return Err("Upstream response exceeded size limit".to_string());
            }
            Err(crate::BoundedReadError::Io(e)) => {
                return Err(format!("Failed to read upstream response body: {e}"));
            }
        };

        let body = if is_ok {
            String::from_utf8(bytes)
                .map_err(|e| format!("Upstream response was not valid UTF-8: {e}"))?
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };

        Ok(HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtester_web::providers::{
        build_geckoterminal_search_request, build_yahoo_chart_request, build_yahoo_search_request,
    };

    #[test]
    fn worker_http_requests_use_workerd_supported_manual_redirect_mode() {
        let yahoo_chart = WorkerRequestSpec::from_http(build_yahoo_chart_request(
            "query1.finance.yahoo.com",
            "^IRX",
            "interval=1d",
        ));
        assert_eq!(<&str>::from(yahoo_chart.redirect), "manual");
        assert!(
            yahoo_chart
                .url
                .contains("/v8/finance/chart/%5EIRX?interval=1d")
        );
        assert!(yahoo_chart.headers.iter().any(|(k, _)| *k == "User-Agent"));
        assert!(
            yahoo_chart
                .headers
                .iter()
                .any(|(k, v)| *k == "Accept" && *v == "application/json")
        );

        let yahoo_search = WorkerRequestSpec::from_http(build_yahoo_search_request(
            "query1.finance.yahoo.com",
            "HYPE&foo=bar",
        ));
        assert_eq!(<&str>::from(yahoo_search.redirect), "manual");
        assert!(
            yahoo_search
                .url
                .contains("q=HYPE%26foo%3Dbar&quotesCount=12")
        );

        let gecko_search =
            WorkerRequestSpec::from_http(build_geckoterminal_search_request("DRV #1"));
        assert_eq!(<&str>::from(gecko_search.redirect), "manual");
        assert_eq!(
            gecko_search.url,
            "https://api.geckoterminal.com/api/v2/search/pools?query=DRV%20%231&page=1"
        );
    }
}
