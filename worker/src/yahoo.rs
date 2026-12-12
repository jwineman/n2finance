//! Yahoo Finance implementation of [`backtester_core::market_data::PriceApi`].

use backtester_core::error::MarketDataError;
use backtester_core::market_data::PriceApi;
use backtester_core::models::PriceSeries;
use backtester_core::yahoo_parse::{
    YAHOO_HOSTS, YAHOO_USER_AGENT, build_full_history_query, build_range_history_query,
    parse_yahoo_chart_json,
};
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect, console_log};

const MAX_YAHOO_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MiB
const MAX_YAHOO_ERROR_BODY_BYTES: usize = 4 * 1024; // 4 KiB snippet on non-2xx responses

struct YahooRequestSpec {
    url: String,
    method: Method,
    headers: [(&'static str, &'static str); 2],
    redirect: RequestRedirect,
}

impl YahooRequestSpec {
    fn into_worker_request(self, symbol: &str) -> Result<Request, MarketDataError> {
        let headers = Headers::new();
        for (name, value) in self.headers {
            let _ = headers.set(name, value);
        }

        let mut init = RequestInit::new();
        init.with_method(self.method)
            .with_headers(headers)
            .with_redirect(self.redirect);

        Request::new_with_init(&self.url, &init).map_err(|e| MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: format!("Failed to create Yahoo request: {e}"),
        })
    }
}

fn build_yahoo_request_spec(host: &str, symbol: &str, query: &str) -> YahooRequestSpec {
    let encoded_symbol = symbol.replace('^', "%5E");
    YahooRequestSpec {
        url: format!("https://{host}/v8/finance/chart/{encoded_symbol}?{query}"),
        method: Method::Get,
        headers: [
            ("User-Agent", YAHOO_USER_AGENT),
            ("Accept", "application/json"),
        ],
        // Cloudflare Workers (`workerd`) only supports `follow` and `manual` redirects
        // (`error` throws a TypeError in `new Request`). `Manual` prevents following redirects;
        // any 3xx status is rejected by `classify_yahoo_status` below.
        redirect: RequestRedirect::Manual,
    }
}

enum StatusAction {
    Ok,
    RetryHost(String),
    Abort(MarketDataError),
}

fn classify_yahoo_status(host: &str, symbol: &str, status: u16, body: &str) -> StatusAction {
    if (200..300).contains(&status) {
        return StatusAction::Ok;
    }
    if status == 404 {
        return StatusAction::Abort(MarketDataError::NotFound {
            symbol: symbol.to_string(),
        });
    }
    if status == 429 {
        return StatusAction::Abort(MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: format!("Yahoo Finance rate limited (HTTP 429) on {host}"),
        });
    }
    StatusAction::RetryHost(format!(
        "Yahoo Finance returned HTTP {status}: {}",
        body.chars().take(200).collect::<String>()
    ))
}

/// Upstream [`PriceApi`] client fetching daily chart history from Yahoo Finance via Workers `Fetch`.
pub struct YahooFinanceApi;

impl YahooFinanceApi {
    async fn fetch_with_query(
        &self,
        symbol: &str,
        query: &str,
        event: &str,
    ) -> Result<PriceSeries, MarketDataError> {
        console_log!(
            "{}",
            serde_json::json!({
                "event": event,
                "symbol": symbol
            })
        );

        let mut last_err = String::new();

        for host in YAHOO_HOSTS {
            let req = build_yahoo_request_spec(host, symbol, query).into_worker_request(symbol)?;

            let mut resp = match Fetch::Request(req).send().await {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Network error fetching from {host}: {e}");
                    continue;
                }
            };

            let status = resp.status_code();
            // Check status BEFORE buffering up to 10 MiB so 404/429/3xx never waste isolate RAM.
            if status == 404 || status == 429 {
                match classify_yahoo_status(host, symbol, status, "") {
                    StatusAction::Abort(err) => return Err(err),
                    StatusAction::RetryHost(err) => {
                        last_err = err;
                        continue;
                    }
                    StatusAction::Ok => {}
                }
            }

            let is_ok = (200..300).contains(&status);
            let max_bytes = if is_ok {
                MAX_YAHOO_BODY_BYTES
            } else {
                MAX_YAHOO_ERROR_BODY_BYTES
            };

            if is_ok && crate::content_length_exceeds(resp.headers(), max_bytes) {
                last_err = "Yahoo Finance response exceeded size limit".to_string();
                continue;
            }
            let stream = match resp.stream() {
                Ok(s) => s,
                Err(e) => {
                    last_err = format!("Failed to read Yahoo response body from {host}: {e}");
                    continue;
                }
            };
            let bytes = match crate::read_bounded_stream(stream, max_bytes).await {
                Ok(bytes) => bytes,
                Err(crate::BoundedReadError::TooLarge) if !is_ok => Vec::new(),
                Err(crate::BoundedReadError::TooLarge) => {
                    last_err = "Yahoo Finance response exceeded size limit".to_string();
                    continue;
                }
                Err(crate::BoundedReadError::Io(e)) => {
                    last_err = format!("Failed to read Yahoo response body from {host}: {e}");
                    continue;
                }
            };
            let body = if is_ok {
                match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(e) => {
                        last_err = format!("Yahoo response from {host} was not valid UTF-8: {e}");
                        continue;
                    }
                }
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            };
            match classify_yahoo_status(host, symbol, status, &body) {
                StatusAction::Ok => return Ok(parse_yahoo_chart_json(symbol, &body)?),
                StatusAction::RetryHost(err) => {
                    last_err = err;
                }
                StatusAction::Abort(err) => return Err(err),
            }
        }

        Err(MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: last_err,
        })
    }
}

impl PriceApi for YahooFinanceApi {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let query = build_full_history_query(now_unix_secs);
        self.fetch_with_query(symbol, &query, "yahoo_cache_miss_fetch")
            .await
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let query = build_range_history_query(period1_unix_secs, now_unix_secs);
        self.fetch_with_query(symbol, &query, "yahoo_tail_refresh_fetch")
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yahoo_request_uses_workerd_supported_manual_redirect_mode() {
        let query = build_full_history_query(1_700_000_000);
        let spec = build_yahoo_request_spec(YAHOO_HOSTS[0], "SCHD", &query);

        // Cloudflare Workers (`workerd`) rejects `RequestRedirect::Error` ("error") with a
        // TypeError inside `new Request(...)`; only "manual" and "follow" are supported.
        assert_eq!(<&str>::from(spec.redirect), "manual");
        assert_eq!(spec.method, Method::Get);
        assert_eq!(
            spec.url,
            format!("https://query1.finance.yahoo.com/v8/finance/chart/SCHD?{query}")
        );
        assert!(spec.headers.contains(&("Accept", "application/json")));
        assert!(spec.headers.contains(&("User-Agent", YAHOO_USER_AGENT)));

        let irx_spec = build_yahoo_request_spec(YAHOO_HOSTS[0], "^IRX", &query);
        assert_eq!(
            irx_spec.url,
            format!("https://query1.finance.yahoo.com/v8/finance/chart/%5EIRX?{query}")
        );
    }

    #[test]
    fn rejects_redirects_and_short_circuits_404_and_429() {
        // Because `RequestRedirect::Manual` returns 3xx responses directly, they must not be
        // treated as success.
        match classify_yahoo_status("query1.finance.yahoo.com", "SCHD", 302, "Found") {
            StatusAction::RetryHost(msg) => assert!(msg.contains("HTTP 302")),
            _ => panic!("expected 302 redirect to be rejected"),
        }

        match classify_yahoo_status("query1.finance.yahoo.com", "SCHD", 404, "Not Found") {
            StatusAction::Abort(MarketDataError::NotFound { symbol }) => {
                assert_eq!(symbol, "SCHD");
            }
            _ => panic!("expected 404 to abort with NotFound"),
        }

        match classify_yahoo_status("query1.finance.yahoo.com", "SCHD", 429, "Too Many") {
            StatusAction::Abort(MarketDataError::Upstream { symbol, detail }) => {
                assert_eq!(symbol, "SCHD");
                assert!(detail.contains("429"));
            }
            _ => panic!("expected 429 to abort immediately without retrying"),
        }

        assert!(matches!(
            classify_yahoo_status("query1.finance.yahoo.com", "SCHD", 200, "{}"),
            StatusAction::Ok
        ));
    }
}
