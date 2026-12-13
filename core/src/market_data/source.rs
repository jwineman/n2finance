//! Declarative [`PriceSource`], [`Backfill`], and [`PriceFeedRule`] value types describing how
//! logical tickers resolve to live market feeds, full-history proxies, stored historical indexes,
//! pre-inception ticker/DefiLlama stitches, or synthetic leveraged portfolio backfills.

use super::stitch::stitch_pre_inception_bars;
use crate::catalog::AssetCatalog;
use crate::models::{DailyBar, DataOrigin, PriceSeries, TickerCoverage, TickerMetadata};
use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use crate::strategy::{
    BorrowRate, LeverageCheckFreq, LeverageMode, RebalanceCadence, RebalanceSchedule, Strategy,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Date boundary at which a pre-inception [`Backfill`] splices into its live series.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpliceBoundary {
    /// Automatically splice strictly prior to the live series' first trading date.
    #[default]
    LiveInception,
    /// Splice strictly prior to an explicit `YYYY-MM-DD` cutoff date.
    BeforeDate { date: String },
}

fn stacked_two_slice_portfolio(
    name: &str,
    leg_a: &str,
    leg_b: &str,
    target_leverage: f64,
    spread_pct: f64,
) -> Portfolio {
    Portfolio {
        name: name.to_string(),
        slices: vec![
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: leg_a.to_string(),
                },
                weight: 50.0,
            },
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: leg_b.to_string(),
                },
                weight: 50.0,
            },
        ],
        strategies: vec![
            Strategy::Leverage {
                name: format!("Fixed Leverage {target_leverage}x Monthly (^IRX + {spread_pct}%)"),
                mode: LeverageMode::FixedRatio {
                    target_leverage,
                    check_frequency: LeverageCheckFreq::Monthly,
                },
                borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct },
            },
            Strategy::DriftBandRebalance {
                name: "Drift Band ±5%".to_string(),
                threshold_pct: 5.0,
            },
        ],
    }
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates WisdomTree's `GDE`
/// (`50% SPY / 50% GLD` + `Fixed Leverage 1.8x Monthly (^IRX + 0.25%)` + `Drift Band ±5%`).
#[must_use]
pub fn gde_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("90% SPY + 90% GLD", "SPY", "GLD", 1.8, 0.25)
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates Return Stacked's `RSBT`
/// (`50% BND / 50% DBMF` + `Fixed Leverage 2x Monthly (^IRX + 0.15%)` + `Drift Band ±5%`).
#[must_use]
pub fn rsbt_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("100% BND + 100% DBMF", "BND", "DBMF", 2.0, 0.15)
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates Return Stacked's `RSST`
/// (`50% SPY / 50% DBMF` + `Fixed Leverage 2x Monthly (^IRX + 0.15%)` + `Drift Band ±5%`).
#[must_use]
pub fn rsst_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("100% SPY + 100% DBMF", "SPY", "DBMF", 2.0, 0.15)
}

/// Builds the 4-fund managed-futures mutual fund basket that replicates iMGP's `DBMF`
/// pre-2019 (`25% RYMFX / 25% AQMIX / 25% PQTIX / 25% ABYIX` + `Fixed Leverage 1.35x Daily (^IRX + 0%)` + `Rebalance Daily`).
#[must_use]
pub fn dbmf_backfill_portfolio() -> Portfolio {
    Portfolio {
        name: "CTA Mutual Fund Basket (1.35x)".to_string(),
        slices: ["RYMFX", "AQMIX", "PQTIX", "ABYIX"]
            .into_iter()
            .map(|sym| PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: sym.to_string(),
                },
                weight: 25.0,
            })
            .collect(),
        strategies: vec![
            Strategy::Leverage {
                name: "Fixed Leverage 1.35x Daily (^IRX + 0%)".to_string(),
                mode: LeverageMode::FixedRatio {
                    target_leverage: 1.35,
                    check_frequency: LeverageCheckFreq::Daily,
                },
                borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: 0.0 },
            },
            Strategy::TimeBasedRebalance {
                name: "Rebalance Daily".to_string(),
                schedule: RebalanceSchedule::Calendar {
                    cadence: RebalanceCadence::Daily,
                },
            },
        ],
    }
}

/// Controls how a synthetic [`BackfillSource::Portfolio`] handles holdings with different start dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum InceptionMode {
    /// Start simulation only once every holding has market data (default — e.g. `GDE`, `RSBT`, `RSST`).
    #[default]
    CommonStart,
    /// Dynamically re-normalize slice weights across whichever holdings are live as funds launch (e.g. `DBMF` CTA basket).
    AvailableSlices,
}

impl InceptionMode {
    #[must_use]
    pub const fn is_common_start(&self) -> bool {
        matches!(self, Self::CommonStart)
    }
}

/// Source of pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackfillSource {
    /// Live market ticker fetched via [`super::PriceApi`] / [`super::DataStore`]
    /// (Yahoo Finance, on-chain `{network}:{address}`, or direct DefiLlama `dl:coingecko:<id>`).
    Ticker { symbol: String },
    /// Store-only historical index CSV (`bars:IDX-*`).
    StoredIndex { symbol: String },
    /// Pure-Rust [`Portfolio`] simulated through [`crate::backtest::run_portfolio_backtest_with_catalog`].
    Portfolio {
        portfolio: Box<Portfolio>,
        #[serde(default, skip_serializing_if = "InceptionMode::is_common_start")]
        #[cfg_attr(feature = "ts-export", ts(as = "Option<InceptionMode>", optional))]
        inception_mode: InceptionMode,
    },
}

/// User-configurable price feed rule serialized on [`crate::models::BacktestRequest`] to override
/// or extend [`AssetCatalog::default`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PriceFeedRule {
    /// Force the ticker's raw live feed with no proxy or backfill (disables built-in defaults).
    Direct,
    /// Substitute another live market symbol for the ticker's entire history (e.g. `GLDM -> GLD`).
    Proxy {
        source_symbol: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        label: Option<String>,
    },
    /// Stitch pre-inception history onto the front of the ticker's live market feed.
    Stitch {
        source: BackfillSource,
        label: String,
        #[serde(default)]
        fee_drag_bps: f64,
        #[serde(default)]
        boundary: SpliceBoundary,
    },
}

/// Pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backfill {
    pub source: BackfillSource,
    pub label: String,
    #[serde(default)]
    pub fee_drag_bps: f64,
    #[serde(default)]
    pub boundary: SpliceBoundary,
}

impl Backfill {
    /// Collision-free lookup key for this backfill's bar series in the materialized backfill map.
    ///
    /// Synthetic portfolio backfills are keyed by `logical_ticker` rather than display `label` so
    /// two distinct rules sharing a label cannot overwrite or shadow each other within a request.
    #[must_use]
    pub fn lookup_key(&self, logical_ticker: &str) -> String {
        match &self.source {
            BackfillSource::Ticker { symbol } => format!("ticker:{symbol}"),
            BackfillSource::StoredIndex { symbol } => format!("index:{symbol}"),
            BackfillSource::Portfolio { .. } => format!("portfolio:{logical_ticker}"),
        }
    }
}

/// Declarative specification describing how a logical ticker resolves its [`PriceSeries`].
#[derive(Debug, Clone, PartialEq)]
pub enum PriceSource {
    /// Use the ticker's own market feed, optionally stitched with a pre-inception [`Backfill`].
    Live {
        symbol: String,
        backfill: Option<Backfill>,
        /// When `true`, suppresses automatic on-chain DefiLlama backfills.
        disable_auto_backfill: bool,
    },
    /// Substitute a longer-running market feed for the ticker's entire history (e.g., `GLDM -> GLD`).
    Proxy {
        source_symbol: String,
        label: String,
    },
}

impl PriceSource {
    /// Resolves a logical ticker symbol using [`AssetCatalog::default`].
    #[must_use]
    pub fn resolve(symbol: &str) -> Self {
        Self::resolve_in(symbol, &AssetCatalog::default())
    }

    /// Resolves a logical ticker symbol against an explicit [`AssetCatalog`].
    #[must_use]
    pub fn resolve_in(symbol: &str, catalog: &AssetCatalog) -> Self {
        catalog.resolve_price_source(symbol)
    }

    /// Creates a direct live market feed for `symbol`.
    #[must_use]
    pub fn live(symbol: impl Into<String>) -> Self {
        Self::Live {
            symbol: symbol.into(),
            backfill: None,
            disable_auto_backfill: false,
        }
    }

    /// Creates a direct live market feed with automatic on-chain DefiLlama backfill disabled.
    #[must_use]
    pub fn direct(symbol: impl Into<String>) -> Self {
        Self::Live {
            symbol: symbol.into(),
            backfill: None,
            disable_auto_backfill: true,
        }
    }

    /// Creates a full-history proxy substituting `source_symbol` for the logical ticker.
    #[must_use]
    pub fn proxy(source_symbol: impl Into<String>) -> Self {
        let sym = source_symbol.into();
        Self::Proxy {
            label: sym.clone(),
            source_symbol: sym,
        }
    }

    /// Attaches a live market ticker (Yahoo, on-chain, or `dl:coingecko:<id>`) stitched prior to
    /// live inception.
    #[must_use]
    pub fn backfill_ticker(
        self,
        ticker_symbol: impl Into<String>,
        label: impl Into<String>,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::Ticker {
                        symbol: ticker_symbol.into(),
                    },
                    label: label.into(),
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
                disable_auto_backfill: false,
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Attaches a store-only historical index CSV (`bars:IDX-*`) stitched prior to live inception.
    #[must_use]
    pub fn backfill_index(
        self,
        index_symbol: impl Into<String>,
        label: impl Into<String>,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::StoredIndex {
                        symbol: index_symbol.into(),
                    },
                    label: label.into(),
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
                disable_auto_backfill: false,
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Attaches a [`Portfolio`] backfill simulated and stitched prior to live inception using
    /// [`InceptionMode::CommonStart`].
    #[must_use]
    pub fn backfill_portfolio(
        self,
        portfolio: Portfolio,
        label: impl Into<String>,
        fee_drag_bps: f64,
    ) -> Self {
        self.backfill_portfolio_with_mode(
            portfolio,
            label,
            fee_drag_bps,
            InceptionMode::CommonStart,
        )
    }

    /// Attaches a [`Portfolio`] backfill simulated with an explicit [`InceptionMode`].
    #[must_use]
    pub fn backfill_portfolio_with_mode(
        self,
        portfolio: Portfolio,
        label: impl Into<String>,
        fee_drag_bps: f64,
        inception_mode: InceptionMode,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::Portfolio {
                        portfolio: Box::new(portfolio),
                        inception_mode,
                    },
                    label: label.into(),
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
                disable_auto_backfill: false,
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Overrides the splice boundary of an attached [`Backfill`] to an explicit `YYYY-MM-DD` cutoff.
    #[must_use]
    pub fn before(self, cutoff_date: impl Into<String>) -> Self {
        match self {
            Self::Live {
                symbol,
                backfill: Some(backfill),
                disable_auto_backfill,
            } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    boundary: SpliceBoundary::BeforeDate {
                        date: cutoff_date.into(),
                    },
                    ..backfill
                }),
                disable_auto_backfill,
            },
            other => other,
        }
    }

    /// Primary market symbol loaded via [`super::DataStore`] / [`super::PriceApi`].
    #[must_use]
    pub fn primary_symbol(&self) -> &str {
        match self {
            Self::Live { symbol, .. } => symbol.as_str(),
            Self::Proxy { source_symbol, .. } => source_symbol.as_str(),
        }
    }

    /// Optional store-only index symbol referenced by this source's [`Backfill`].
    #[must_use]
    pub fn stored_index_symbol(&self) -> Option<&str> {
        match self {
            Self::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::StoredIndex { symbol },
                        ..
                    }),
                ..
            } => Some(symbol.as_str()),
            _ => None,
        }
    }

    /// Optional live backfill ticker symbol referenced by this source's [`Backfill`].
    #[must_use]
    pub fn backfill_ticker_symbol(&self) -> Option<&str> {
        match self {
            Self::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::Ticker { symbol },
                        ..
                    }),
                ..
            } => Some(symbol.as_str()),
            _ => None,
        }
    }

    /// Materializes this [`PriceSource`] against loaded primary and backfill bars into
    /// final daily bars and [`TickerCoverage`] metadata.
    #[must_use]
    pub fn materialize(
        &self,
        logical_ticker: &str,
        primary: PriceSeries,
        origin: DataOrigin,
        backfills: &HashMap<String, Vec<DailyBar>>,
        auto_defillama: Option<(&str, &[DailyBar])>,
    ) -> (Vec<DailyBar>, TickerCoverage) {
        let (bars, proxy_label) = match self {
            Self::Proxy { label, .. } => (primary.bars, Some(label.clone())),
            Self::Live {
                backfill: Some(backfill),
                ..
            } => match backfills
                .get(&backfill.lookup_key(logical_ticker))
                .and_then(|bf_bars| {
                    stitch_pre_inception_bars(
                        &primary.bars,
                        bf_bars,
                        backfill.fee_drag_bps,
                        &backfill.boundary,
                    )
                }) {
                Some((stitched, splice_date)) => (
                    stitched,
                    Some(format!("{} pre-{splice_date}", backfill.label)),
                ),
                None => (primary.bars, None),
            },
            Self::Live {
                backfill: None,
                disable_auto_backfill: false,
                ..
            } => match auto_defillama.and_then(|(cg_id, dl_bars)| {
                stitch_pre_inception_bars(
                    &primary.bars,
                    dl_bars,
                    0.0,
                    &SpliceBoundary::LiveInception,
                )
                .map(|(stitched, splice_date)| (stitched, splice_date, cg_id))
            }) {
                Some((stitched, splice_date, cg_id)) => (
                    stitched,
                    Some(format!("DefiLlama ({cg_id}) pre-{splice_date}")),
                ),
                None => (primary.bars, None),
            },
            Self::Live {
                backfill: None,
                disable_auto_backfill: true,
                ..
            } => (primary.bars, None),
        };

        Self::finish_materialized(logical_ticker, bars, primary.metadata, origin, proxy_label)
    }

    fn finish_materialized(
        logical_ticker: &str,
        bars: Vec<DailyBar>,
        metadata: TickerMetadata,
        origin: DataOrigin,
        proxy_ticker: Option<String>,
    ) -> (Vec<DailyBar>, TickerCoverage) {
        let first_date = bars
            .first()
            .map(|b| b.date.clone())
            .unwrap_or_else(|| metadata.first_date.unwrap_or_default());
        let last_date = bars
            .last()
            .map(|b| b.date.clone())
            .unwrap_or_else(|| metadata.last_date.unwrap_or_default());
        let coverage = TickerCoverage {
            ticker: logical_ticker.to_string(),
            proxy_ticker,
            name: metadata.name,
            first_date,
            last_date,
            total_rows: bars.len(),
            origin,
        };
        (bars, coverage)
    }
}
