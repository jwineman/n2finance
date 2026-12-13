//! Declarative [`PriceSource`] and [`Backfill`] value types describing how logical tickers
//! resolve to live market feeds, full-history proxies, stored historical indexes, or synthetic
//! leveraged portfolio backfills.

use super::stitch::stitch_pre_inception_bars;
use crate::catalog::AssetCatalog;
use crate::models::{DailyBar, DataOrigin, PriceSeries, TickerCoverage, TickerMetadata};
use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use crate::strategy::{BorrowRate, LeverageCheckFreq, LeverageMode, Strategy};
use std::collections::HashMap;

/// Date boundary at which a pre-inception [`Backfill`] splices into its live series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpliceBoundary {
    /// Automatically splice strictly prior to the live series' first trading date.
    LiveInception,
    /// Splice strictly prior to an explicit `YYYY-MM-DD` cutoff date.
    BeforeDate(&'static str),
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

/// Source of pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq)]
pub enum BackfillSource {
    /// Store-only historical index CSV (`bars:IDX-*`).
    StoredIndex(&'static str),
    /// Pure-Rust [`Portfolio`] simulated through [`crate::backtest::run_portfolio_backtest`].
    Portfolio(Box<Portfolio>),
}

/// Pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq)]
pub struct Backfill {
    pub source: BackfillSource,
    pub label: &'static str,
    pub fee_drag_bps: f64,
    pub boundary: SpliceBoundary,
}

impl Backfill {
    /// Lookup key for this backfill's bar series in the materialized backfill map.
    #[must_use]
    pub const fn lookup_key(&self) -> &'static str {
        match self.source {
            BackfillSource::StoredIndex(sym) => sym,
            BackfillSource::Portfolio(_) => self.label,
        }
    }
}

/// Declarative specification describing how a logical ticker resolves its [`PriceSeries`].
#[derive(Debug, Clone, PartialEq)]
pub enum PriceSource<'a> {
    /// Use the ticker's own market feed, optionally stitched with a pre-inception [`Backfill`].
    Live {
        symbol: &'a str,
        backfill: Option<Backfill>,
    },
    /// Substitute a longer-running market feed for the ticker's entire history (e.g., `GLDM -> GLD`).
    Proxy {
        source_symbol: &'static str,
        label: &'static str,
    },
}

impl<'a> PriceSource<'a> {
    /// Resolves a logical ticker symbol using [`AssetCatalog::default`].
    #[must_use]
    pub fn resolve(symbol: &'a str) -> Self {
        Self::resolve_in(symbol, &AssetCatalog::default())
    }

    /// Resolves a logical ticker symbol against an explicit [`AssetCatalog`].
    #[must_use]
    pub fn resolve_in(symbol: &'a str, catalog: &AssetCatalog) -> Self {
        catalog.resolve_price_source(symbol)
    }

    /// Creates a direct live market feed for `symbol`.
    #[must_use]
    pub const fn live(symbol: &'a str) -> Self {
        Self::Live {
            symbol,
            backfill: None,
        }
    }

    /// Creates a full-history proxy substituting `source_symbol` for the logical ticker.
    #[must_use]
    pub const fn proxy(source_symbol: &'static str) -> Self {
        Self::Proxy {
            source_symbol,
            label: source_symbol,
        }
    }

    /// Attaches a store-only historical index CSV (`bars:IDX-*`) stitched prior to live inception.
    #[must_use]
    pub fn backfill_index(
        self,
        index_symbol: &'static str,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::StoredIndex(index_symbol),
                    label,
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Attaches a [`Portfolio`] backfill simulated and stitched prior to live inception.
    #[must_use]
    pub fn backfill_portfolio(
        self,
        portfolio: Portfolio,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::Portfolio(Box::new(portfolio)),
                    label,
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Overrides the splice boundary of an attached [`Backfill`] to an explicit `YYYY-MM-DD` cutoff.
    #[must_use]
    pub fn before(self, cutoff_date: &'static str) -> Self {
        match self {
            Self::Live {
                symbol,
                backfill: Some(backfill),
            } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    boundary: SpliceBoundary::BeforeDate(cutoff_date),
                    ..backfill
                }),
            },
            other => other,
        }
    }

    /// Primary market symbol loaded via [`super::DataStore`] / [`super::PriceApi`].
    #[must_use]
    pub const fn primary_symbol(&self) -> &'a str {
        match *self {
            Self::Live { symbol, .. } => symbol,
            Self::Proxy { source_symbol, .. } => source_symbol,
        }
    }

    /// Optional store-only index symbol referenced by this source's [`Backfill`].
    #[must_use]
    pub const fn stored_index_symbol(&self) -> Option<&'static str> {
        match self {
            Self::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::StoredIndex(index_symbol),
                        ..
                    }),
                ..
            } => Some(*index_symbol),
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
        backfills: &HashMap<&'static str, Vec<DailyBar>>,
    ) -> (Vec<DailyBar>, TickerCoverage) {
        let (bars, proxy_label) = match self {
            Self::Proxy { label, .. } => (primary.bars, Some((*label).to_string())),
            Self::Live {
                backfill: Some(backfill),
                ..
            } => {
                match backfills.get(backfill.lookup_key()).and_then(|bf_bars| {
                    stitch_pre_inception_bars(
                        &primary.bars,
                        bf_bars,
                        backfill.fee_drag_bps,
                        backfill.boundary,
                    )
                }) {
                    Some((stitched, splice_date)) => (
                        stitched,
                        Some(format!("{} pre-{splice_date}", backfill.label)),
                    ),
                    None => (primary.bars, None),
                }
            }
            Self::Live { backfill: None, .. } => (primary.bars, None),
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
