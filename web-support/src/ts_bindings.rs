//! Generates and verifies `frontend/src/types/generated.ts` directly from the Rust `serde`
//! wire models in `backtester-core` and `backtester-web`.
//!
//! Run `UPDATE_TS_TYPES=1 cargo test -p backtester-web ts_bindings` whenever a wire struct or
//! enum changes; normal `cargo test` runs fail immediately if `generated.ts` drifts out of sync.

use crate::search::{SearchAssetKind, TickerSearchResponse, TickerSearchResult};
use backtester_core::market_data::{BackfillSource, InceptionMode, PriceFeedRule, SpliceBoundary};
use backtester_core::models::{
    AllocationInput, BacktestPoint, BacktestRequest, BacktestResponse, BenchmarkPoint,
    BenchmarkResult, DataOrigin, DcaSummary, PerformanceMetrics, PortfolioResult, RebalanceEvent,
    RiskFreeRate, StrategyMeta, StrategyTelemetryPoint, TickerCoverage, TrendRebalanceFreq,
};
use backtester_core::portfolio::{
    AllocationTarget, Portfolio, PortfolioSlice, RebalanceTrigger, Trade, TradeSide,
};
use backtester_core::strategy::{
    BorrowRate, CashFlowDirection, DcaFrequency, DividendPolicy, LeverageCheckFreq, LeverageMode,
    RebalanceCadence, RebalanceSchedule, Strategy, StrategyKind, VolTargetMode,
};
use backtester_core::tax::{
    DailyRealizedGains, LotMethod, RealizedGain, TaxDragSummary, TaxLotRealization,
};
use std::path::PathBuf;
use ts_rs::TS;

fn render_generated_ts() -> String {
    let decls: Vec<String> = vec![
        AllocationInput::decl(),
        TradeSide::decl(),
        Trade::decl(),
        CashFlowDirection::decl(),
        DcaFrequency::decl(),
        RebalanceCadence::decl(),
        RebalanceSchedule::decl(),
        DividendPolicy::decl(),
        VolTargetMode::decl(),
        LeverageCheckFreq::decl(),
        BorrowRate::decl(),
        LeverageMode::decl(),
        TrendRebalanceFreq::decl(),
        LotMethod::decl(),
        StrategyKind::decl(),
        Strategy::decl(),
        StrategyMeta::decl(),
        AllocationTarget::decl(),
        PortfolioSlice::decl(),
        Portfolio::decl(),
        RiskFreeRate::decl(),
        SpliceBoundary::decl(),
        InceptionMode::decl(),
        BackfillSource::decl(),
        PriceFeedRule::decl(),
        BacktestRequest::decl(),
        PerformanceMetrics::decl(),
        RebalanceTrigger::decl(),
        RealizedGain::decl(),
        TaxLotRealization::decl(),
        DailyRealizedGains::decl(),
        TaxDragSummary::decl(),
        DataOrigin::decl(),
        StrategyTelemetryPoint::decl(),
        RebalanceEvent::decl(),
        TickerCoverage::decl(),
        BenchmarkResult::decl(),
        PortfolioResult::decl(),
        DcaSummary::decl(),
        BacktestPoint::decl(),
        BenchmarkPoint::decl(),
        BacktestResponse::decl(),
        SearchAssetKind::decl(),
        TickerSearchResult::decl(),
        TickerSearchResponse::decl(),
    ];

    let mut out = String::from(
        "// AUTO-GENERATED from Rust wire models via `ts-rs` — DO NOT EDIT MANUALLY.\n\
         // Regenerate with: UPDATE_TS_TYPES=1 cargo test -p backtester-web ts_bindings\n\n",
    );
    for decl in decls {
        out.push_str("export ");
        out.push_str(decl.trim());
        out.push_str("\n\n");
    }
    out
}

#[test]
fn generated_typescript_wire_types_stay_in_sync_with_rust_models() {
    let expected = render_generated_ts();
    let target_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../frontend/src/types/generated.ts");

    if std::env::var_os("UPDATE_TS_TYPES").is_some() {
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent).expect("create frontend/src/types directory");
        }
        std::fs::write(&target_path, &expected).expect("write generated.ts");
        return;
    }

    let actual = std::fs::read_to_string(&target_path).unwrap_or_else(|err| {
        panic!(
            "Failed to read {} ({err}). Run `UPDATE_TS_TYPES=1 cargo test -p backtester-web ts_bindings`.",
            target_path.display()
        )
    });

    assert_eq!(
        actual, expected,
        "frontend/src/types/generated.ts is out of sync with Rust serde wire types.\n\
         Regenerate with: UPDATE_TS_TYPES=1 cargo test -p backtester-web ts_bindings"
    );
}
