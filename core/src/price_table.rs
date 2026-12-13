//! Interned ticker identifiers ([`TickerId`]) and zero-allocation daily price lookup tables
//! ([`PriceTable`], [`DayPrices`]) for the hot simulation loop.
//!
//! Pre-parsing dates into [`NaiveDate`] and interning ticker symbols into contiguous integer
//! indices eliminates per-day `BTreeMap<String, f64>` allocations, string hashing, and repeated
//! `NaiveDate::parse_from_str` calls across multi-decade backtests.

use chrono::NaiveDate;
use std::collections::{BTreeMap, HashMap};

/// Compact, copyable integer handle for a ticker symbol inside a [`PriceTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickerId(pub usize);

/// Abstraction over daily valuation price lookups, allowing production backtests to pass
/// zero-allocation [`DayPrices`] views while unit tests may pass plain `BTreeMap<String, f64>`.
pub trait PriceLookup {
    /// Returns the positive finite valuation price for a leaf holding, preferring `O(1)` lookup
    /// via `id` when available and falling back to `ticker`.
    fn price_for(&self, id: Option<TickerId>, ticker: &str) -> Option<f64>;
}

impl PriceLookup for BTreeMap<String, f64> {
    fn price_for(&self, _id: Option<TickerId>, ticker: &str) -> Option<f64> {
        self.get(ticker)
            .copied()
            .filter(|p| p.is_finite() && *p > 0.0)
    }
}

/// Pre-aligned, immutable price table with interned [`TickerId`]s and pre-parsed [`NaiveDate`]s.
#[derive(Debug, Clone)]
pub struct PriceTable {
    symbols: Vec<String>,
    id_by_symbol: HashMap<String, TickerId>,
    dates: Vec<NaiveDate>,
    total_return: Vec<Vec<f64>>,
    valuation: Vec<Vec<f64>>,
}

impl PriceTable {
    /// Constructs a [`PriceTable`] from pre-parsed `dates` and aligned `(symbol, total_return,
    /// valuation)` series tuples.
    #[must_use]
    pub fn new(
        dates: Vec<NaiveDate>,
        series: impl IntoIterator<Item = (String, Vec<f64>, Vec<f64>)>,
    ) -> Self {
        let mut symbols = Vec::new();
        let mut id_by_symbol = HashMap::new();
        let mut total_return = Vec::new();
        let mut valuation = Vec::new();

        for (symbol, tr, val) in series {
            let id = TickerId(symbols.len());
            id_by_symbol.insert(symbol.clone(), id);
            symbols.push(symbol);
            total_return.push(tr);
            valuation.push(val);
        }

        Self {
            symbols,
            id_by_symbol,
            dates,
            total_return,
            valuation,
        }
    }

    /// Convenience constructor from `BTreeMap` total-return and valuation price maps paired with
    /// pre-parsed [`NaiveDate`]s (useful in unit tests and lightweight callers).
    #[must_use]
    pub fn from_maps(
        dates: Vec<NaiveDate>,
        total_return_map: &BTreeMap<String, Vec<f64>>,
        valuation_map: &BTreeMap<String, Vec<f64>>,
    ) -> Self {
        let entries = total_return_map.iter().map(|(sym, tr)| {
            let val = valuation_map
                .get(sym)
                .cloned()
                .unwrap_or_else(|| tr.clone());
            (sym.clone(), tr.clone(), val)
        });
        Self::new(dates, entries)
    }

    /// Returns the pre-parsed [`NaiveDate`] timeline aligned with every price column.
    #[must_use]
    pub fn dates(&self) -> &[NaiveDate] {
        &self.dates
    }

    /// Resolves a ticker symbol to its interned [`TickerId`].
    #[must_use]
    pub fn id(&self, symbol: &str) -> Option<TickerId> {
        self.id_by_symbol.get(symbol).copied()
    }

    /// Resolves an interned [`TickerId`] back to its ticker symbol.
    #[must_use]
    pub fn symbol(&self, id: TickerId) -> Option<&str> {
        self.symbols.get(id.0).map(String::as_str)
    }

    /// Number of interned tickers in this table.
    #[must_use]
    pub fn ticker_count(&self) -> usize {
        self.symbols.len()
    }

    /// Returns the total-return (`adj_close`) slice for `id`.
    #[must_use]
    pub fn total_return_series(&self, id: TickerId) -> Option<&[f64]> {
        self.total_return.get(id.0).map(Vec::as_slice)
    }

    /// Returns the total-return (`adj_close`) slice for `symbol`.
    #[must_use]
    pub fn total_return_series_by_symbol(&self, symbol: &str) -> Option<&[f64]> {
        self.id(symbol).and_then(|id| self.total_return_series(id))
    }

    /// Returns the positive finite total-return price for `id` on `day_index` in `O(1)`.
    #[must_use]
    pub fn total_return_at(&self, id: TickerId, day_index: usize) -> Option<f64> {
        self.total_return
            .get(id.0)
            .and_then(|series| series.get(day_index).copied())
            .filter(|p| p.is_finite() && *p > 0.0)
    }

    /// Returns the positive finite split-adjusted ex-dividend valuation price for `id` on
    /// `day_index` in `O(1)`.
    #[must_use]
    pub fn valuation_at(&self, id: TickerId, day_index: usize) -> Option<f64> {
        self.valuation
            .get(id.0)
            .and_then(|series| series.get(day_index).copied())
            .filter(|p| p.is_finite() && *p > 0.0)
    }

    /// Returns a zero-allocation [`DayPrices`] view over valuation prices at `day_index`.
    #[must_use]
    pub const fn day_valuation(&self, day_index: usize) -> DayPrices<'_> {
        DayPrices {
            table: self,
            day_index,
        }
    }

    /// Materializes valuation prices at `day_index` as a `BTreeMap` (used only once at startup
    /// when seeding `AnnualTaxTracker` cost-basis lots).
    #[must_use]
    pub fn day_valuation_map(&self, day_index: usize) -> BTreeMap<String, f64> {
        self.symbols
            .iter()
            .enumerate()
            .filter_map(|(idx, sym)| {
                let price = self.valuation.get(idx)?.get(day_index).copied()?;
                Some((sym.clone(), price))
            })
            .collect()
    }
}

/// Zero-allocation, `Copy` view into a single day's valuation prices inside a [`PriceTable`].
#[derive(Debug, Clone, Copy)]
pub struct DayPrices<'a> {
    table: &'a PriceTable,
    day_index: usize,
}

impl PriceLookup for DayPrices<'_> {
    fn price_for(&self, id: Option<TickerId>, ticker: &str) -> Option<f64> {
        let resolved = id.or_else(|| self.table.id(ticker))?;
        self.table.valuation_at(resolved, self.day_index)
    }
}

/// Parses an ISO `YYYY-MM-DD` slice into a `Vec<NaiveDate>`, skipping invalid dates only when
/// callers use this helper in tests; production code validates every date explicitly.
#[must_use]
pub fn parse_dates_lossy(dates: &[String]) -> Vec<NaiveDate> {
    dates
        .iter()
        .filter_map(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_table_interns_tickers_and_serves_zero_alloc_day_valuation_views() {
        let dates = vec![
            NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(),
            NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(),
        ];
        let table = PriceTable::new(
            dates,
            [
                ("SPY".to_string(), vec![500.0, 505.0], vec![499.0, 504.0]),
                ("GLD".to_string(), vec![200.0, 202.0], vec![200.0, 202.0]),
            ],
        );

        let spy_id = table.id("SPY").expect("SPY interned");
        let gld_id = table.id("GLD").expect("GLD interned");
        assert_ne!(spy_id, gld_id);
        assert_eq!(table.symbol(spy_id), Some("SPY"));
        assert_eq!(table.total_return_at(spy_id, 1), Some(505.0));
        assert_eq!(table.valuation_at(spy_id, 1), Some(504.0));

        let day1 = table.day_valuation(1);
        assert_eq!(day1.price_for(Some(spy_id), "SPY"), Some(504.0));
        assert_eq!(day1.price_for(None, "GLD"), Some(202.0));
        assert_eq!(day1.price_for(None, "UNKNOWN"), None);
    }
}
