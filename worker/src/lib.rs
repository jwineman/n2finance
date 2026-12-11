//! Cloudflare Workers WASM entrypoint serving `/api/health` and `/api/backtest`.

mod cache;
mod error;
mod yahoo;

use crate::cache::{
    BENCHMARKS_CACHE_TTL_SECS, CachedJson, CloudflareKvDataStore, benchmarks_cache_key,
    load_or_compute_json,
};
use crate::error::ApiError;
use crate::yahoo::YahooFinanceApi;
use backtester_core::backtest::{
    self, RISK_FREE_RATE_TICKER, RiskFreeSchedule, required_benchmark_tickers,
};
use backtester_core::market_data::MarketData;
use backtester_core::models::{BacktestRequest, BacktestResponse, RiskFreeRate};
use backtester_core::og_chart;
use backtester_core::share;
use futures_util::StreamExt;
use worker::{Context, Date, Env, Request, Response, Result, Router, console_error, event};

const KV_BINDING: &str = "MARKET_CACHE";
const ASSETS_BINDING: &str = "ASSETS";
const MAX_BODY_BYTES: usize = 64 * 1024; // 64 KiB
const BENCHMARKS_HTTP_CACHE_MAX_AGE_SECS: u64 = 3600; // 1 hour browser/edge cache for public benchmark history
const HTML_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

fn now_unix_seconds() -> i64 {
    (Date::now().as_millis() / 1000) as i64
}

pub(crate) fn with_security_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    let _ = headers.set("X-Content-Type-Options", "nosniff");
    let _ = headers.set("Referrer-Policy", "no-referrer");
    let _ = headers.set("Cache-Control", "no-store");
    resp
}

fn with_html_security_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    let _ = headers.set("Content-Security-Policy", HTML_CSP);
    let _ = headers.set(
        "Strict-Transport-Security",
        "max-age=31536000; includeSubDomains",
    );
    let _ = headers.set("X-Frame-Options", "DENY");
    let _ = headers.set("X-Content-Type-Options", "nosniff");
    let _ = headers.set("Referrer-Policy", "no-referrer");
    let _ = headers.set(
        "Permissions-Policy",
        "camera=(), microphone=(), geolocation=()",
    );
    let _ = headers.set("Cache-Control", "no-cache");
    resp
}

fn with_og_image_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    let _ = headers.set("Content-Type", "image/png");
    let _ = headers.set("Cache-Control", "public, max-age=3600");
    let _ = headers.set("Cross-Origin-Resource-Policy", "same-origin");
    let _ = headers.set("X-Content-Type-Options", "nosniff");
    let _ = headers.set("Referrer-Policy", "no-referrer");
    resp
}

fn json_ok<T: serde::Serialize>(data: &T) -> Result<Response> {
    Ok(with_security_headers(Response::from_json(data)?))
}

fn cached_json_ok(cached: CachedJson, max_age_secs: u64) -> Result<Response> {
    let mut resp = Response::ok(cached.body)?;
    let headers = resp.headers_mut();
    let _ = headers.set("Content-Type", "application/json");
    let _ = headers.set("X-Content-Type-Options", "nosniff");
    let _ = headers.set("Referrer-Policy", "no-referrer");
    let _ = headers.set("Cache-Control", &format!("public, max-age={max_age_secs}"));
    let _ = headers.set("X-Cache", cached.status.as_header_value());
    Ok(resp)
}

fn is_json_content_type(header_val: Option<&str>) -> bool {
    let Some(raw) = header_val else {
        return false;
    };
    let media_type = raw.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/json")
}

async fn read_bounded_json<T: serde::de::DeserializeOwned>(
    req: &mut Request,
) -> std::result::Result<T, ApiError> {
    let content_type = req.headers().get("content-type").ok().flatten();
    if !is_json_content_type(content_type.as_deref()) {
        return Err(ApiError::UnsupportedMediaType);
    }

    if let Ok(Some(len_str)) = req.headers().get("content-length")
        && let Ok(len) = len_str.trim().parse::<usize>()
        && len > MAX_BODY_BYTES
    {
        return Err(ApiError::PayloadTooLarge);
    }

    let mut stream = req.stream().map_err(|e| ApiError::BadRequest {
        client_message: "Failed to read request body.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;

    let mut bytes = Vec::with_capacity(4096);
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| ApiError::BadRequest {
            client_message: "Failed to read request body.".to_string(),
            internal_detail: Some(e.to_string()),
        })?;
        if bytes.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            return Err(ApiError::PayloadTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }

    serde_json::from_slice(&bytes).map_err(|e| ApiError::BadRequest {
        client_message: "Invalid JSON request body.".to_string(),
        internal_detail: Some(format!("JSON parse error: {e}")),
    })
}

async fn handle_backtest(
    mut req: Request,
    env: &Env,
) -> std::result::Result<BacktestResponse, ApiError> {
    let body: BacktestRequest = read_bounded_json(&mut req).await?;
    let spec = backtest::validate_portfolio_request(&body)?;

    let kv = env.kv(KV_BINDING).map_err(|e| ApiError::Internal {
        detail: format!("Missing {KV_BINDING} KV binding: {e}"),
    })?;

    let logical_tickers = body.required_tickers(&spec);

    let store = CloudflareKvDataStore::new(kv);
    let market_data = MarketData::load(
        &logical_tickers,
        &YahooFinanceApi,
        &store,
        now_unix_seconds(),
    )
    .await?;

    let rf_schedule =
        RiskFreeSchedule::from_rate(body.risk_free_rate, market_data.bars(RISK_FREE_RATE_TICKER));
    Ok(backtest::run_portfolio_backtest(
        &body,
        spec,
        rf_schedule,
        &market_data,
    )?)
}

async fn handle_benchmarks(env: &Env) -> std::result::Result<CachedJson, ApiError> {
    let kv = env.kv(KV_BINDING).map_err(|e| ApiError::Internal {
        detail: format!("Missing {KV_BINDING} KV binding: {e}"),
    })?;

    let benchmark_tickers = required_benchmark_tickers();
    let cache_key = benchmarks_cache_key(&benchmark_tickers, RISK_FREE_RATE_TICKER);
    let store = CloudflareKvDataStore::new(kv);

    let cached = load_or_compute_json(&store, &cache_key, BENCHMARKS_CACHE_TTL_SECS, || async {
        let mut logical_tickers: Vec<String> = benchmark_tickers
            .iter()
            .map(|&ticker| ticker.to_string())
            .collect();
        logical_tickers.push(RISK_FREE_RATE_TICKER.to_string());

        let market_data = MarketData::load(
            &logical_tickers,
            &YahooFinanceApi,
            &store,
            now_unix_seconds(),
        )
        .await?;

        let rf_schedule = RiskFreeSchedule::from_rate(
            RiskFreeRate::Historical,
            market_data.bars(RISK_FREE_RATE_TICKER),
        );
        let resp = backtest::build_benchmarks_response(10_000.0, rf_schedule, &market_data)?;
        serde_json::to_string(&resp).map_err(|e| ApiError::Internal {
            detail: format!("Failed to serialize benchmarks response: {e}"),
        })
    })
    .await?;

    if let Some(warning) = &cached.warning {
        console_error!(
            "{}",
            serde_json::json!({
                "event": "benchmarks_cache_warning",
                "key": cache_key,
                "warning": warning
            })
        );
    }

    Ok(cached)
}

async fn handle_og_chart(req: Request, env: &Env) -> std::result::Result<Vec<u8>, ApiError> {
    let url = req.url().map_err(|e| ApiError::BadRequest {
        client_message: "Invalid request URL.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;
    let raw_query = url.query().unwrap_or("");
    let query = share::ChartQuery::parse_strict(raw_query)?;
    let tickers = query.required_tickers(og_chart::MAX_OG_TICKERS)?;

    let kv = env.kv(KV_BINDING).map_err(|e| ApiError::Internal {
        detail: format!("Missing {KV_BINDING} KV binding: {e}"),
    })?;
    let store = CloudflareKvDataStore::new(kv);
    let market_data = MarketData::load_cached(&tickers, &store).await?;

    Ok(og_chart::build_og_chart(&query, &market_data)?)
}

async fn handle_spa_html(req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let origin = url.origin().ascii_serialization();
    let path = url.path();
    let raw_query = url.query().unwrap_or("");

    let assets = env.assets(ASSETS_BINDING)?;
    // Use a fixed internal asset origin so user-supplied Host headers never influence asset lookup.
    let mut index_resp = assets
        .fetch("https://assets.local/index.html", None)
        .await?;
    if index_resp.status_code() != 200 {
        console_error!(
            "{}",
            serde_json::json!({
                "event": "assets_index_fetch_failed",
                "status": index_resp.status_code()
            })
        );
        return Ok(with_security_headers(Response::error(
            "Service temporarily unavailable.",
            503,
        )?));
    }
    let html = index_resp.text().await?;
    let og = share::build_og_metadata(&origin, path, raw_query);
    let rendered = share::inject_og_meta_tags(&html, &og);
    Ok(with_html_security_headers(Response::from_html(rendered)?))
}

fn handle_spa_head() -> Result<Response> {
    let mut resp = Response::empty()?;
    let _ = resp
        .headers_mut()
        .set("Content-Type", "text/html; charset=utf-8");
    Ok(with_html_security_headers(resp))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let router = Router::new();

    router
        .get("/api/health", |_req, _ctx| {
            json_ok(&serde_json::json!({ "status": "ok", "runtime": "cloudflare-workers" }))
        })
        .get_async("/api/benchmarks", |_req, ctx| async move {
            match handle_benchmarks(&ctx.env).await {
                Ok(cached) => cached_json_ok(cached, BENCHMARKS_HTTP_CACHE_MAX_AGE_SECS),
                Err(err) => err.into_response(),
            }
        })
        .post_async("/api/backtest", |req, ctx| async move {
            match handle_backtest(req, &ctx.env).await {
                Ok(resp) => json_ok(&resp),
                Err(err) => err.into_response(),
            }
        })
        .get_async("/api/og-chart.png", |req, ctx| async move {
            match handle_og_chart(req, &ctx.env).await {
                Ok(png_bytes) => Ok(with_og_image_headers(Response::from_bytes(png_bytes)?)),
                Err(err) => err.into_response(),
            }
        })
        .head_async("/api/og-chart.png", |req, _ctx| async move {
            let raw_query = req
                .url()
                .ok()
                .and_then(|u| u.query().map(str::to_string))
                .unwrap_or_default();
            match share::ChartQuery::parse_strict(&raw_query)
                .and_then(|q| q.required_tickers(og_chart::MAX_OG_TICKERS))
            {
                Ok(_) => Ok(with_og_image_headers(Response::empty()?)),
                Err(err) => ApiError::from(err).into_response(),
            }
        })
        .get_async("/", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/", |_req, _ctx| handle_spa_head())
        .get_async("/backtest", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/backtest", |_req, _ctx| handle_spa_head())
        .get_async("/backtest/chart", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/backtest/chart", |_req, _ctx| handle_spa_head())
        .get_async("/backtest/data", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/backtest/data", |_req, _ctx| handle_spa_head())
        .get_async("/portfolios", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/portfolios", |_req, _ctx| handle_spa_head())
        .get_async("/strategies", |req, ctx| async move {
            handle_spa_html(req, &ctx.env).await
        })
        .head("/strategies", |_req, _ctx| handle_spa_head())
        .run(req, env)
        .await
}
