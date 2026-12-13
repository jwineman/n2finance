//! Native local Axum REST server exposing the exact same `/api/*` HTTP contract as the
//! Cloudflare Worker so the React frontend can run locally with zero Node/Wrangler/Miniflare.

use crate::http::ReqwestHttpClient;
use crate::store::FileDataStore;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue, REFERRER_POLICY};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use backtester_core::backtest::{self, RISK_FREE_RATE_TICKER, RiskFreeSchedule};
use backtester_core::catalog::AssetCatalog;
use backtester_core::error::{BacktestError, MarketDataError, ParseError};
use backtester_core::market_data::{FreshnessPolicy, MarketData};
use backtester_core::models::{BacktestRequest, ErrorResponse};
use backtester_web::http::{HttpClient, HttpRequest, HttpResponse};
use backtester_web::og_chart;
use backtester_web::providers::{CompositePriceApi, SearchProvider};
use backtester_web::search::normalize_search_query;
use backtester_web::share;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BODY_BYTES: usize = 64 * 1024; // 64 KiB

/// Concrete outbound HTTP client enum for Axum handlers.
///
/// Using a concrete enum instead of a generic `H: HttpClient` lets `rustc` prove that every
/// handler future is `Send` (required by multi-threaded `tokio`/Axum) while keeping
/// `backtester_web::http::HttpClient` free of `+ Send` bounds so Cloudflare Workers WASM's
/// single-threaded `!Send` `JsFuture` still implements the same trait.
#[derive(Clone)]
pub enum ServerHttp {
    Live(ReqwestHttpClient),
    #[cfg(test)]
    StubSearch(String),
}

impl HttpClient for ServerHttp {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        match self {
            Self::Live(client) => client.get(req).await,
            #[cfg(test)]
            Self::StubSearch(yahoo_search_body) => {
                if req.url.contains("/v1/finance/search") {
                    Ok(HttpResponse {
                        status: 200,
                        body: yahoo_search_body.clone(),
                    })
                } else {
                    Ok(HttpResponse {
                        status: 404,
                        body: String::new(),
                    })
                }
            }
        }
    }
}

/// Shared state injected into Axum handlers.
pub struct ServerState {
    pub store: Arc<FileDataStore>,
    pub http: ServerHttp,
}

impl ServerState {
    #[must_use]
    pub fn live(store: Arc<FileDataStore>, http: ReqwestHttpClient) -> Self {
        Self {
            store,
            http: ServerHttp::Live(http),
        }
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn json_response(status: StatusCode, body: String, cache_control: &'static str) -> Response {
    let mut resp = (status, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    resp
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let body = serde_json::to_string(&ErrorResponse {
        error: message.into(),
    })
    .unwrap_or_else(|_| r#"{"error":"Internal serialization error"}"#.to_string());
    json_response(status, body, "no-store")
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl From<BacktestError> for ApiError {
    fn from(err: BacktestError) -> Self {
        Self::bad_request(err.to_string())
    }
}

impl From<MarketDataError> for ApiError {
    fn from(err: MarketDataError) -> Self {
        match err {
            MarketDataError::NotFound { symbol } => Self {
                status: StatusCode::NOT_FOUND,
                message: format!("Ticker '{symbol}' was not found."),
            },
            MarketDataError::Upstream { symbol, detail } => {
                eprintln!("[backtester-server] upstream error for {symbol}: {detail}");
                Self {
                    status: StatusCode::BAD_GATEWAY,
                    message: format!(
                        "Failed to load market data for '{symbol}'. Please try again."
                    ),
                }
            }
            MarketDataError::Parse(parse_err) => match &parse_err {
                ParseError::InvalidTicker { .. } | ParseError::UnsupportedTickerChars { .. } => {
                    Self::bad_request(parse_err.to_string())
                }
                ParseError::InvalidJson { symbol, .. }
                | ParseError::UpstreamError { symbol, .. }
                | ParseError::EmptyChart { symbol }
                | ParseError::NoValidPrices { symbol } => {
                    eprintln!("[backtester-server] parse error for {symbol}: {parse_err}");
                    Self {
                        status: StatusCode::BAD_GATEWAY,
                        message: format!(
                            "Failed to load market data for '{symbol}'. Please try again."
                        ),
                    }
                }
            },
            MarketDataError::Store(detail) => {
                eprintln!("[backtester-server] store error: {detail}");
                Self::internal("Service temporarily unavailable.")
            }
            MarketDataError::FetchBudgetExceeded { .. } => Self::bad_request(err.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        error_response(self.status, self.message)
    }
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(';').next())
        .map(str::trim)
        .is_some_and(|media| media.eq_ignore_ascii_case("application/json"))
}

async fn handle_health() -> Response {
    json_response(
        StatusCode::OK,
        r#"{"status":"ok","runtime":"native-axum"}"#.to_string(),
        "no-store",
    )
}

async fn handle_search(
    State(state): State<Arc<ServerState>>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let raw_query = params.get("q").map(String::as_str).unwrap_or("");
    let Some(query) = normalize_search_query(raw_query) else {
        return Err(ApiError::bad_request(
            "Query parameter 'q' must be 1 to 64 characters.",
        ));
    };

    let provider = SearchProvider::new(state.http.clone());
    let outcome = provider.search(&query).await;
    let body = serde_json::to_string(&outcome.response)
        .map_err(|e| ApiError::internal(format!("Failed to serialize search response: {e}")))?;
    let cache_control = if outcome.all_queried_succeeded {
        "public, max-age=3600"
    } else {
        "no-store"
    };

    Ok(json_response(StatusCode::OK, body, cache_control))
}

async fn handle_backtest(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    if !is_json_content_type(&headers) {
        return Ok(error_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/json.",
        ));
    }

    let body: BacktestRequest = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request("Invalid JSON request body."))?;
    let spec = backtest::validate_portfolio_request(&body)?;
    let catalog = AssetCatalog::default().with_overrides(&body.price_feeds)?;
    let logical_tickers = body.required_tickers(&spec);
    let price_api = CompositePriceApi::from_http(state.http.clone());
    let now = now_unix_secs();

    let market_data = MarketData::load_with_catalog(
        &logical_tickers,
        &price_api,
        state.store.as_ref(),
        now,
        FreshnessPolicy::AppendIfStale,
        &catalog,
    )
    .await?;
    let rf_schedule =
        RiskFreeSchedule::from_rate(body.risk_free_rate, market_data.bars(RISK_FREE_RATE_TICKER));
    let resp = backtest::run_portfolio_backtest_with_catalog(
        &body,
        spec,
        rf_schedule,
        &market_data,
        &catalog,
    )?;
    let json = serde_json::to_string(&resp)
        .map_err(|e| ApiError::internal(format!("Failed to serialize backtest response: {e}")))?;

    Ok(json_response(StatusCode::OK, json, "no-store"))
}

async fn handle_og_chart(
    State(state): State<Arc<ServerState>>,
    RawQuery(raw_query): RawQuery,
) -> Result<Response, ApiError> {
    let query = share::ChartQuery::parse_strict(raw_query.as_deref().unwrap_or(""))?;
    let tickers = query.required_tickers(og_chart::MAX_OG_TICKERS)?;
    let market_data = MarketData::load_cached(&tickers, state.store.as_ref()).await?;
    let png = og_chart::build_og_chart(&query, &market_data)?;

    let mut resp = (StatusCode::OK, png).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    Ok(resp)
}

/// Builds the Axum [`Router`] with all `/api/*` endpoints and body-size guards.
pub fn build_router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/api/health", get(handle_health))
        .route("/api/search", get(handle_search))
        .route(
            "/api/backtest",
            post(handle_backtest).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/api/og-chart.png", get(handle_og_chart))
        .with_state(state)
}

/// Starts the local Axum HTTP server on `addr` until Ctrl-C.
///
/// # Errors
/// Returns an error string if binding the TCP socket or serving fails.
pub async fn run_server(addr: SocketAddr, state: Arc<ServerState>) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind {addr}: {e}"))?;

    println!("Portfolio Backtester API listening on http://{addr}");
    println!("Cache directory: {}", state.store.root().display());
    println!(
        "Endpoints: GET /api/health, GET /api/search?q=..., POST /api/backtest, GET /api/og-chart.png"
    );

    let router = build_router(state);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| format!("Server error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use backtester_core::market_data::DataStore;
    use backtester_core::models::{DailyBar, PriceSeries};
    use std::sync::atomic::{AtomicU64, Ordering};
    use tower::ServiceExt;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[tokio::test]
    async fn axum_router_serves_health_search_and_cached_backtest() {
        let nonce = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "backtester-axum-test-{}-{nonce}",
            std::process::id()
        ));
        let store = Arc::new(FileDataStore::new(&dir));
        let bars = vec![
            DailyBar {
                date: "2026-01-02".to_string(),
                close: 100.0,
                adj_close: 100.0,
            },
            DailyBar {
                date: "2026-01-05".to_string(),
                close: 105.0,
                adj_close: 105.0,
            },
            DailyBar {
                date: "2026-01-06".to_string(),
                close: 110.0,
                adj_close: 110.0,
            },
        ];
        store
            .save_ticker(
                &PriceSeries::new("VT", None, Some("USD".into()), bars, 0),
                now_unix_secs(),
            )
            .await
            .expect("seed VT");

        let state = Arc::new(ServerState {
            store,
            http: ServerHttp::StubSearch(
                r#"{"quotes":[{"symbol":"VTI","shortname":"Vanguard Total Stock Market","quoteType":"ETF","exchDisp":"NYSEArca"}]}"#.to_string(),
            ),
        });
        let router = build_router(state);

        // 1. /api/health
        let health = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .expect("health req"),
            )
            .await
            .expect("health resp");
        assert_eq!(health.status(), StatusCode::OK);
        let health_bytes = to_bytes(health.into_body(), usize::MAX)
            .await
            .expect("health body");
        assert!(String::from_utf8_lossy(&health_bytes).contains("\"native-axum\""));

        // 2. /api/search?q=V (single-char: only Yahoo queried -> succeeds -> public cacheable)
        let search = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/search?q=V")
                    .body(Body::empty())
                    .expect("search req"),
            )
            .await
            .expect("search resp");
        assert_eq!(search.status(), StatusCode::OK);
        assert_eq!(
            search
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("public, max-age=3600")
        );
        let search_bytes = to_bytes(search.into_body(), usize::MAX)
            .await
            .expect("search body");
        assert!(String::from_utf8_lossy(&search_bytes).contains("\"VTI\""));

        // 2b. /api/search?q=VTI (2+ chars: GeckoTerminal stub returns 404 -> degraded -> no-store)
        let degraded_search = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/search?q=VTI")
                    .body(Body::empty())
                    .expect("degraded search req"),
            )
            .await
            .expect("degraded search resp");
        assert_eq!(degraded_search.status(), StatusCode::OK);
        assert_eq!(
            degraded_search
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 3. /api/backtest rejects non-JSON Content-Type with 415
        let bad_ct = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/backtest")
                    .header("content-type", "text/plain")
                    .body(Body::from("{}"))
                    .expect("415 req"),
            )
            .await
            .expect("415 resp");
        assert_eq!(bad_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // 4. /api/backtest computes against cached VT bars
        let payload = serde_json::json!({
            "portfolio": {
                "name": "Local VT",
                "slices": [{ "kind": "ticker", "symbol": "VT", "weight": 100.0 }],
                "strategies": []
            },
            "initial_capital": 10000.0,
            "risk_free_rate": { "kind": "fixed", "rate_pct": 4.0 },
            "align_to_benchmarks": false,
            "include_benchmarks": false
        })
        .to_string();
        let backtest_resp = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/backtest")
                    .header("content-type", "application/json")
                    .body(Body::from(payload))
                    .expect("backtest req"),
            )
            .await
            .expect("backtest resp");
        assert_eq!(backtest_resp.status(), StatusCode::OK);
        let backtest_bytes = to_bytes(backtest_resp.into_body(), usize::MAX)
            .await
            .expect("backtest body");
        let backtest_json: serde_json::Value =
            serde_json::from_slice(&backtest_bytes).expect("valid json");
        assert_eq!(backtest_json["portfolio"]["label"], "Local VT");
        assert!(
            (backtest_json["portfolio"]["metrics"]["final_value"]
                .as_f64()
                .unwrap_or(0.0)
                - 11_000.0)
                .abs()
                < 1e-6
        );

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
