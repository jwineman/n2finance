//! Native Rust CLI and local Axum REST server for Portfolio Backtester.
//!
//! Run `backtester run --ticker VTI:60 --ticker BND:40 --rebalance 5` for instant terminal
//! backtests, `backtester search VTI` for ticker autocomplete, or `backtester serve` to run a
//! zero-Node, zero-Wrangler local API backend for the React SPA.

mod http;
mod server;
mod store;

use crate::http::ReqwestHttpClient;
use crate::server::{ServerState, run_server};
use crate::store::FileDataStore;
use backtester_core::backtest::{self, RISK_FREE_RATE_TICKER, RiskFreeSchedule};
use backtester_core::error::MarketDataError;
use backtester_core::market_data::{FreshnessPolicy, MarketData, PriceApi};
use backtester_core::models::{BacktestRequest, BacktestResponse, PriceSeries, RiskFreeRate};
use backtester_core::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use backtester_core::strategy::Strategy;
use backtester_web::providers::{CompositePriceApi, SearchProvider};
use backtester_web::search::normalize_search_query;
use clap::{Args, Parser, Subcommand};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_CACHE_DIR: &str = ".backtester-cache";

#[derive(Parser)]
#[command(
    name = "backtester",
    about = "Portfolio backtester CLI and native local REST API server"
)]
struct Cli {
    /// Local directory for persistent daily price history cache files.
    #[arg(long, global = true, default_value = DEFAULT_CACHE_DIR)]
    cache_dir: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run a portfolio backtest from CLI ticker weights or a JSON portfolio/request file.
    Run(RunArgs),
    /// Search stocks, ETFs, and on-chain tokens across Yahoo Finance and GeckoTerminal.
    Search(SearchArgs),
    /// Start a native local Axum REST API server compatible with the React frontend.
    Serve(ServeArgs),
}

#[derive(Args)]
struct RunArgs {
    /// Repeatable ticker allocation in SYMBOL:WEIGHT format (e.g. --ticker VTI:60 --ticker BND:40).
    #[arg(long = "ticker", value_name = "SYMBOL:WEIGHT")]
    tickers: Vec<String>,

    /// Path to a JSON file containing either a BacktestRequest or a Portfolio object.
    #[arg(long, value_name = "FILE", conflicts_with = "tickers")]
    portfolio: Option<PathBuf>,

    /// Portfolio display name (used with --ticker).
    #[arg(long, default_value = "CLI Portfolio")]
    name: String,

    /// Optional drift-band rebalance threshold percentage (e.g. --rebalance 5 for ±5%).
    #[arg(long)]
    rebalance: Option<f64>,

    /// Initial capital in USD.
    #[arg(long, default_value_t = 10_000.0)]
    capital: f64,

    /// Fixed annualized risk-free rate % (defaults to historical ^IRX 3-month T-bill yield).
    #[arg(long)]
    rf: Option<f64>,

    /// Optional inclusive start date (YYYY-MM-DD).
    #[arg(long)]
    start: Option<String>,

    /// Optional inclusive end date (YYYY-MM-DD).
    #[arg(long)]
    end: Option<String>,

    /// Include built-in market benchmarks (VT, S&P 500, 60/40, etc.).
    #[arg(long)]
    benchmarks: bool,

    /// Serve strictly from the local cache directory without making any network requests.
    #[arg(long)]
    offline: bool,

    /// Emit the full BacktestResponse as JSON instead of a human-readable summary.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct SearchArgs {
    /// Search query (ticker symbol, ETF name, or token name).
    query: String,

    /// Emit raw JSON instead of a formatted table.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ServeArgs {
    /// Host IP address to bind.
    #[arg(long, default_value = "127.0.0.1")]
    host: IpAddr,

    /// TCP port to listen on (matches Vite's /api proxy target by default).
    #[arg(long, default_value_t = 8787)]
    port: u16,
}

/// Offline [`PriceApi`] stub used when `--offline` is active so cache misses fail cleanly without
/// attempting any network I/O.
struct OfflinePriceApi;

impl PriceApi for OfflinePriceApi {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        _now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        Err(MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: "Offline mode (--offline): ticker not found in local cache".to_string(),
        })
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn parse_ticker_slice(raw: &str) -> Result<PortfolioSlice, String> {
    let (symbol_raw, weight_raw) = raw
        .rsplit_once(':')
        .ok_or_else(|| format!("Invalid --ticker '{raw}': expected SYMBOL:WEIGHT (e.g. VTI:60)"))?;
    let symbol = symbol_raw.trim();
    if symbol.is_empty() {
        return Err(format!("Invalid --ticker '{raw}': symbol cannot be empty"));
    }
    let weight: f64 = weight_raw
        .trim()
        .parse()
        .map_err(|_| format!("Invalid weight in --ticker '{raw}': expected a number"))?;
    if !weight.is_finite() || weight <= 0.0 {
        return Err(format!(
            "Invalid weight in --ticker '{raw}': weight must be a finite positive number"
        ));
    }
    Ok(PortfolioSlice {
        target: AllocationTarget::Ticker {
            symbol: symbol.to_string(),
        },
        weight,
    })
}

fn build_request_from_run_args(args: &RunArgs) -> Result<BacktestRequest, String> {
    if let Some(ref path) = args.portfolio {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if let Ok(req) = serde_json::from_str::<BacktestRequest>(&raw) {
            return Ok(req);
        }
        let portfolio: Portfolio = serde_json::from_str(&raw).map_err(|e| {
            format!(
                "Failed to parse {} as either BacktestRequest or Portfolio JSON: {e}",
                path.display()
            )
        })?;
        return Ok(BacktestRequest {
            portfolio,
            initial_capital: args.capital,
            risk_free_rate: args.rf.map_or(RiskFreeRate::Historical, |rate_pct| {
                RiskFreeRate::Fixed { rate_pct }
            }),
            align_to_benchmarks: args.benchmarks,
            include_benchmarks: args.benchmarks,
            start_date: args.start.clone(),
            end_date: args.end.clone(),
            price_feeds: std::collections::BTreeMap::new(),
        });
    }

    if args.tickers.is_empty() {
        return Err(
            "Provide at least one --ticker SYMBOL:WEIGHT or a --portfolio FILE.json".to_string(),
        );
    }

    let slices = args
        .tickers
        .iter()
        .map(|raw| parse_ticker_slice(raw))
        .collect::<Result<Vec<_>, _>>()?;

    let mut strategies = Vec::new();
    if let Some(threshold_pct) = args.rebalance {
        strategies.push(Strategy::DriftBandRebalance {
            name: format!("Drift Band ±{threshold_pct}%"),
            threshold_pct,
        });
    }

    Ok(BacktestRequest {
        portfolio: Portfolio {
            name: args.name.clone(),
            slices,
            strategies,
        },
        initial_capital: args.capital,
        risk_free_rate: args
            .rf
            .map_or(RiskFreeRate::Historical, |rate_pct| RiskFreeRate::Fixed {
                rate_pct,
            }),
        align_to_benchmarks: args.benchmarks,
        include_benchmarks: args.benchmarks,
        start_date: args.start.clone(),
        end_date: args.end.clone(),
        price_feeds: std::collections::BTreeMap::new(),
    })
}

fn format_summary(resp: &BacktestResponse) -> String {
    let m = &resp.portfolio.metrics;
    let mut out = String::new();
    out.push_str(&format!(
        "{} ({} -> {}, {} trading days)\n",
        resp.portfolio.label, resp.start_date, resp.end_date, resp.trading_days
    ));
    out.push_str(&format!("  CAGR:            {:+.2}%\n", m.cagr * 100.0));
    out.push_str(&format!(
        "  Volatility:      {:.2}%\n",
        m.annualized_volatility * 100.0
    ));
    out.push_str(&format!(
        "  Max Drawdown:    {:.2}% ({} -> {})\n",
        m.max_drawdown * 100.0,
        m.max_drawdown_peak_date,
        m.max_drawdown_trough_date
    ));
    out.push_str(&format!("  Sharpe Ratio:    {:.2}\n", m.sharpe_ratio));
    out.push_str(&format!(
        "  Total Return:    {:+.2}% (${:.2})\n",
        m.total_return * 100.0,
        m.final_value
    ));
    out.push_str(&format!(
        "  Rebalances:      {}\n",
        resp.portfolio.rebalance_count
    ));

    if !resp.benchmarks.is_empty() {
        out.push_str("\nBenchmarks:\n");
        for bench in &resp.benchmarks {
            out.push_str(&format!(
                "  {:<24} CAGR {:+.2}% | Vol {:.2}% | MaxDD {:.2}% | Sharpe {:.2}\n",
                bench.label,
                bench.metrics.cagr * 100.0,
                bench.metrics.annualized_volatility * 100.0,
                bench.metrics.max_drawdown * 100.0,
                bench.metrics.sharpe_ratio
            ));
        }
    }
    out
}

async fn run_backtest_command(args: RunArgs, cache_dir: PathBuf) -> Result<(), String> {
    let req = build_request_from_run_args(&args)?;
    let spec = backtest::validate_portfolio_request(&req).map_err(|e| e.to_string())?;
    let catalog = backtester_core::catalog::AssetCatalog::default()
        .with_overrides(&req.price_feeds)
        .map_err(|e| e.to_string())?;
    let logical_tickers = req.required_tickers(&spec);
    let store = FileDataStore::new(cache_dir);
    let now = now_unix_secs();

    let market_data = if args.offline {
        MarketData::load_with_catalog(
            &logical_tickers,
            &OfflinePriceApi,
            &store,
            now,
            FreshnessPolicy::CacheOnly,
            &catalog,
        )
        .await
        .map_err(|e| e.to_string())?
    } else {
        let http = ReqwestHttpClient::new()?;
        let api = CompositePriceApi::from_http(http);
        MarketData::load_with_catalog(
            &logical_tickers,
            &api,
            &store,
            now,
            FreshnessPolicy::AppendIfStale,
            &catalog,
        )
        .await
        .map_err(|e| e.to_string())?
    };

    let rf_schedule =
        RiskFreeSchedule::from_rate(req.risk_free_rate, market_data.bars(RISK_FREE_RATE_TICKER));
    let resp = backtest::run_portfolio_backtest_with_catalog(
        &req,
        spec,
        rf_schedule,
        &market_data,
        &catalog,
    )
    .map_err(|e| e.to_string())?;

    if args.json {
        let json = serde_json::to_string_pretty(&resp)
            .map_err(|e| format!("Failed to serialize backtest response: {e}"))?;
        println!("{json}");
    } else {
        print!("{}", format_summary(&resp));
    }
    Ok(())
}

async fn run_search_command(args: SearchArgs) -> Result<(), String> {
    let Some(query) = normalize_search_query(&args.query) else {
        return Err("Query must be 1 to 64 characters.".to_string());
    };
    let http = ReqwestHttpClient::new()?;
    let provider = SearchProvider::new(http);
    let outcome = provider.search(&query).await;

    if args.json {
        let json = serde_json::to_string_pretty(&outcome.response)
            .map_err(|e| format!("Failed to serialize search response: {e}"))?;
        println!("{json}");
    } else if outcome.response.results.is_empty() {
        println!("No results found for '{query}'.");
    } else {
        for item in &outcome.response.results {
            let exchange = if item.exchange.is_empty() {
                "-"
            } else {
                item.exchange.as_str()
            };
            println!(
                "{:<16} {:<10} {:<12} {}",
                item.symbol,
                format!("{:?}", item.asset_kind),
                exchange,
                item.name
            );
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Run(args) => run_backtest_command(args, cli.cache_dir).await,
        Command::Search(args) => run_search_command(args).await,
        Command::Serve(args) => match ReqwestHttpClient::new() {
            Ok(http) => {
                let state = Arc::new(ServerState::live(
                    Arc::new(FileDataStore::new(cli.cache_dir)),
                    http,
                ));
                let addr = SocketAddr::new(args.host, args.port);
                run_server(addr, state).await
            }
            Err(err) => Err(err),
        },
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ticker_slice_supports_standard_and_onchain_colon_symbols() {
        let std_slice = parse_ticker_slice("VTI:60").expect("valid ETF slice");
        assert_eq!(std_slice.weight, 60.0);
        assert!(matches!(
            std_slice.target,
            AllocationTarget::Ticker { ref symbol } if symbol == "VTI"
        ));

        // `rsplit_once(':')` preserves the `{network}:{address}` colon inside on-chain symbols!
        let onchain = parse_ticker_slice("base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083:40")
            .expect("valid onchain slice");
        assert_eq!(onchain.weight, 40.0);
        assert!(matches!(
            onchain.target,
            AllocationTarget::Ticker { ref symbol }
                if symbol == "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"
        ));

        assert!(parse_ticker_slice("VTI").is_err());
        assert!(parse_ticker_slice("VTI:-10").is_err());
        assert!(parse_ticker_slice(":50").is_err());
    }

    #[test]
    fn build_request_from_run_args_builds_rebalance_strategy_and_validates() {
        let args = RunArgs {
            tickers: vec!["VTI:60".to_string(), "BND:40".to_string()],
            portfolio: None,
            name: "60/40".to_string(),
            rebalance: Some(5.0),
            capital: 25_000.0,
            rf: Some(4.0),
            start: None,
            end: None,
            benchmarks: false,
            offline: true,
            json: false,
        };
        let req = build_request_from_run_args(&args).expect("request should build");
        assert_eq!(req.portfolio.name, "60/40");
        assert_eq!(req.portfolio.slices.len(), 2);
        assert_eq!(req.portfolio.strategies.len(), 1);
        assert_eq!(req.initial_capital, 25_000.0);
        assert_eq!(req.risk_free_rate, RiskFreeRate::Fixed { rate_pct: 4.0 });
        assert!(backtest::validate_portfolio_request(&req).is_ok());
    }
}
