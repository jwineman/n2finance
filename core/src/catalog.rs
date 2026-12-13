//! Injectable [`AssetCatalog`] decoupling built-in ticker proxies, pre-inception backfills,
//! benchmark definitions, and ETF expense ratios from the pure backtesting engine.
//!
//! Callers can construct [`AssetCatalog::empty()`] for completely unopinionated market data,
//! customize rules declaratively via builder methods, or use [`AssetCatalog::default()`] for the
//! standard open-source ETF/benchmark catalog.

use crate::benchmarks::{BENCHMARKS, BenchmarkDef};
use crate::fees::resolve_expense_ratio_with_map;
use crate::market_data::{
    Backfill, BackfillSource, PriceSource, SpliceBoundary, gde_backfill_portfolio,
    rsbt_backfill_portfolio, rsst_backfill_portfolio,
};
use crate::portfolio::Portfolio;
use std::collections::BTreeMap;

/// Full-history proxy substitution rule (e.g. `GLDM -> GLD`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyRule {
    pub source_symbol: &'static str,
    pub label: &'static str,
}

/// Immutable, injectable registry of ticker proxies, pre-inception backfills, benchmarks, and
/// known ETF expense ratios.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetCatalog {
    proxies: BTreeMap<&'static str, ProxyRule>,
    backfills: BTreeMap<&'static str, Backfill>,
    benchmarks: Vec<BenchmarkDef>,
    expense_ratios: BTreeMap<&'static str, f64>,
}

impl AssetCatalog {
    /// Creates an empty catalog with no proxies, no backfills, no benchmarks, and no static ERs.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            proxies: BTreeMap::new(),
            backfills: BTreeMap::new(),
            benchmarks: Vec::new(),
            expense_ratios: BTreeMap::new(),
        }
    }

    /// Registers a full-history proxy substitution (`logical_symbol -> source_symbol`).
    #[must_use]
    pub fn with_proxy(
        mut self,
        logical_symbol: &'static str,
        source_symbol: &'static str,
        label: &'static str,
    ) -> Self {
        self.proxies.insert(
            logical_symbol,
            ProxyRule {
                source_symbol,
                label,
            },
        );
        self
    }

    /// Registers a store-only pre-inception index backfill (`bars:IDX-*`) for `logical_symbol`.
    #[must_use]
    pub fn with_index_backfill(
        mut self,
        logical_symbol: &'static str,
        index_symbol: &'static str,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        self.backfills.insert(
            logical_symbol,
            Backfill {
                source: BackfillSource::StoredIndex(index_symbol),
                label,
                fee_drag_bps,
                boundary: SpliceBoundary::LiveInception,
            },
        );
        self
    }

    /// Registers a synthetic [`Portfolio`] pre-inception backfill for `logical_symbol`.
    #[must_use]
    pub fn with_portfolio_backfill(
        mut self,
        logical_symbol: &'static str,
        portfolio: Portfolio,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        self.backfills.insert(
            logical_symbol,
            Backfill {
                source: BackfillSource::Portfolio(Box::new(portfolio)),
                label,
                fee_drag_bps,
                boundary: SpliceBoundary::LiveInception,
            },
        );
        self
    }

    /// Replaces the benchmark list used by this catalog.
    #[must_use]
    pub fn with_benchmarks(mut self, benchmarks: Vec<BenchmarkDef>) -> Self {
        self.benchmarks = benchmarks;
        self
    }

    /// Registers a known annual net expense ratio (in percentage points, e.g. `0.06` = 0.06%/yr).
    #[must_use]
    pub fn with_expense_ratio(mut self, symbol: &'static str, er_pct: f64) -> Self {
        self.expense_ratios.insert(symbol, er_pct);
        self
    }

    /// Returns the catalog's configured market benchmarks.
    #[must_use]
    pub fn benchmarks(&self) -> &[BenchmarkDef] {
        &self.benchmarks
    }

    /// Resolves `symbol` into its declarative [`PriceSource`] using this catalog's proxy and
    /// backfill rules.
    #[must_use]
    pub fn resolve_price_source<'a>(&self, symbol: &'a str) -> PriceSource<'a> {
        if let Some(proxy) = self.proxies.get(symbol) {
            return PriceSource::Proxy {
                source_symbol: proxy.source_symbol,
                label: proxy.label,
            };
        }
        if let Some(backfill) = self.backfills.get(symbol) {
            return PriceSource::Live {
                symbol,
                backfill: Some(backfill.clone()),
            };
        }
        PriceSource::live(symbol)
    }

    /// Resolves a known ETF expense ratio from this catalog, falling back to name heuristics for
    /// individual equities vs unrecognized funds.
    #[must_use]
    pub fn resolve_expense_ratio(&self, symbol: &str, name: Option<&str>) -> Option<f64> {
        resolve_expense_ratio_with_map(symbol, name, &self.expense_ratios)
    }

    /// Aggregates weighted annual expense ratio (in %) across `(ticker, weight_pct, name)` items.
    #[must_use]
    pub fn aggregate_weighted_expense_ratio<'a, I>(&self, items: I) -> Option<f64>
    where
        I: IntoIterator<Item = (&'a str, f64, Option<&'a str>)>,
    {
        let mut total_w = 0.0;
        let mut weighted_er = 0.0;
        for (ticker, weight, name) in items {
            let er = self.resolve_expense_ratio(ticker, name)?;
            weighted_er += weight * er;
            total_w += weight;
        }
        if total_w > 0.0 {
            Some(weighted_er / total_w)
        } else {
            None
        }
    }
}

impl Default for AssetCatalog {
    fn default() -> Self {
        let mut catalog = Self::empty()
            // Full-history proxy swaps
            .with_proxy("GLDM", "GLD", "GLD")
            .with_proxy("IBIT", "BTC-USD", "BTC-USD")
            .with_proxy("ETHB", "ETH-USD", "ETH-USD")
            // Pre-inception store-only index stitches
            .with_index_backfill("DBMF", "IDX-SGCTA", "SG CTA", 0.0)
            .with_index_backfill("CLSE", "IDX-MARNX", "MARNX", 0.0)
            .with_index_backfill("AVUV", "IDX-KF-USSV", "Ken French US Small Value", 25.0)
            .with_index_backfill("AVDV", "IDX-KF-INTLSV", "Ken French Intl Small Value", 36.0)
            .with_index_backfill("SPMO", "IDX-KF-USMOM", "Ken French US Momentum", 13.0)
            // Pre-inception synthetic portfolio stitches
            .with_portfolio_backfill("GDE", gde_backfill_portfolio(), "90% SPY + 90% GLD", 0.0)
            .with_portfolio_backfill(
                "RSBT",
                rsbt_backfill_portfolio(),
                "100% BND + 100% DBMF",
                0.0,
            )
            .with_portfolio_backfill(
                "RSST",
                rsst_backfill_portfolio(),
                "100% SPY + 100% DBMF",
                0.0,
            )
            .with_benchmarks(BENCHMARKS.to_vec());

        for &(sym, er) in crate::fees::DEFAULT_ETF_EXPENSE_RATIOS {
            catalog.expense_ratios.insert(sym, er);
        }
        catalog
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_catalog_resolves_all_symbols_as_direct_live_feeds() {
        let catalog = AssetCatalog::empty();
        assert_eq!(
            catalog.resolve_price_source("GLDM"),
            PriceSource::live("GLDM")
        );
        assert_eq!(
            catalog.resolve_price_source("DBMF"),
            PriceSource::live("DBMF")
        );
        assert_eq!(
            catalog.resolve_price_source("GDE"),
            PriceSource::live("GDE")
        );
        assert!(catalog.benchmarks().is_empty());
        assert_eq!(catalog.resolve_expense_ratio("VTI", None), None);
    }

    #[test]
    fn default_catalog_resolves_proxies_backfills_benchmarks_and_expense_ratios() {
        let catalog = AssetCatalog::default();
        assert_eq!(
            catalog.resolve_price_source("IBIT"),
            PriceSource::proxy("BTC-USD")
        );
        assert_eq!(
            catalog.resolve_price_source("AVUV").stored_index_symbol(),
            Some("IDX-KF-USSV")
        );
        assert_eq!(catalog.benchmarks().len(), BENCHMARKS.len());
        assert_eq!(catalog.resolve_expense_ratio("VTI", None), Some(0.03));
    }

    #[test]
    fn custom_catalog_supports_declarative_overrides() {
        let catalog = AssetCatalog::empty()
            .with_proxy("MYGOLD", "GLD", "GLD")
            .with_expense_ratio("MYGOLD", 0.12);
        assert_eq!(
            catalog.resolve_price_source("MYGOLD"),
            PriceSource::proxy("GLD")
        );
        assert_eq!(catalog.resolve_expense_ratio("MYGOLD", None), Some(0.12));
    }
}
