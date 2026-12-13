//! Static ETF expense ratio lookup and portfolio-level fee aggregation.

use std::collections::BTreeMap;

/// Built-in annual net expense ratios (in percentage points, e.g. `0.06` = 0.06%/yr)
/// loaded into [`crate::catalog::AssetCatalog::default`].
pub const DEFAULT_ETF_EXPENSE_RATIOS: &[(&str, f64)] = &[
    // Core Vanguard / Schwab / iShares index ETFs
    ("VTI", 0.03),
    ("VOO", 0.03),
    ("IVV", 0.03),
    ("SPLG", 0.02),
    ("BND", 0.03),
    ("AGG", 0.03),
    ("SCHB", 0.03),
    ("SCHX", 0.03),
    ("ITOT", 0.03),
    ("VEA", 0.03),
    ("VTV", 0.04),
    ("VUG", 0.04),
    ("VO", 0.04),
    ("VB", 0.05),
    ("VXUS", 0.05),
    ("IXUS", 0.07),
    ("VWO", 0.07),
    ("VT", 0.06),
    ("SCHD", 0.06),
    ("SCHG", 0.04),
    ("VIG", 0.06),
    ("VYM", 0.06),
    ("DGRO", 0.08),
    ("VXF", 0.06),
    ("VNQ", 0.13),
    ("VGT", 0.09),
    ("VHT", 0.09),
    // Benchmarks & Asset Allocation ETFs
    ("SPY", 0.09),
    ("QQQ", 0.18),
    ("QQQM", 0.15),
    ("DIA", 0.16),
    ("IWM", 0.19),
    ("AOR", 0.15),
    ("AOA", 0.15),
    ("AOM", 0.15),
    ("AOK", 0.15),
    ("NTSX", 0.20),
    // Factor, Managed Futures, & Leveraged ETFs
    ("DBMF", 0.85),
    ("SPMO", 0.13),
    ("AVUV", 0.25),
    ("AVDV", 0.36),
    ("GLDM", 0.10),
    ("CLSE", 1.52),
    ("IBIT", 0.25),
    ("ETHB", 0.25),
    ("BTAL", 1.25),
    ("TQQQ", 0.78),
    ("AVEM", 0.33),
    ("AVES", 0.36),
    ("AVUS", 0.15),
    ("AVDE", 0.23),
    ("AVGE", 0.23),
    ("DFAC", 0.18),
    ("DFSV", 0.31),
    ("DISV", 0.42),
    ("KMLM", 0.90),
    ("CTA", 0.75),
    ("RSST", 0.98),
    ("RSSB", 0.41),
    ("RSBT", 1.01),
    ("GDE", 0.20),
    ("UPRO", 0.91),
    ("SSO", 0.89),
    ("QLD", 0.95),
    ("TMF", 1.04),
    ("SOXL", 0.76),
    // Treasuries, Bonds, Cash, & Short-Duration CLO ETFs
    ("SGOV", 0.09),
    ("USFR", 0.15),
    ("TFLO", 0.15),
    ("SHV", 0.15),
    ("BOXX", 0.19),
    ("JAAA", 0.20),
    ("BIL", 0.14),
    ("SHY", 0.15),
    ("IEF", 0.15),
    ("TLT", 0.15),
    ("EDV", 0.06),
    ("GOVT", 0.05),
    ("TIP", 0.18),
    ("LQD", 0.14),
    ("HYG", 0.49),
    ("MUB", 0.05),
    // Commodities & Crypto ETFs
    ("GLD", 0.40),
    ("IAU", 0.25),
    ("IAUM", 0.09),
    ("SLV", 0.50),
    ("DBC", 0.85),
    ("DBO", 0.75),
    ("DBA", 0.85),
    ("PDBC", 0.59),
    ("FBTC", 0.25),
    ("BITB", 0.20),
    ("ETHA", 0.25),
    ("BTC-USD", 0.0),
    ("ETH-USD", 0.0),
    // Sector & Thematic ETFs
    ("XLK", 0.08),
    ("XLV", 0.08),
    ("XLY", 0.08),
    ("XLC", 0.08),
    ("XLF", 0.08),
    ("XLI", 0.08),
    ("XLP", 0.08),
    ("XLU", 0.08),
    ("XLB", 0.08),
    ("XLE", 0.08),
    ("XLRE", 0.08),
    ("XHB", 0.35),
    ("SMH", 0.35),
    ("SOXX", 0.35),
    ("JEPI", 0.35),
    ("JEPQ", 0.35),
    ("ARKK", 0.75),
];

/// Returns the annual net expense ratio (in percentage points, e.g. `0.06` = 0.06%/yr)
/// for built-in ETFs.
#[must_use]
pub fn known_etf_expense_ratio(symbol: &str) -> Option<f64> {
    DEFAULT_ETF_EXPENSE_RATIOS
        .iter()
        .find_map(|&(sym, er)| (sym == symbol).then_some(er))
}

fn infer_equity_or_unknown_fund_er(name: Option<&str>) -> Option<f64> {
    // Heuristic: if Yahoo's longName/shortName clearly indicates an ETF / Fund / Trust,
    // leave unknown (None) rather than falsely reporting 0.00%. Otherwise treat as a stock (0.00%).
    let n = name?;
    let upper = n.to_uppercase();
    if upper.contains("ETF")
        || upper.contains("FUND")
        || upper.contains("TRUST")
        || upper.contains("ISHARES")
        || upper.contains("VANGUARD")
        || upper.contains("SPDR")
        || upper.contains("INVESCO")
        || upper.contains("PROSHARES")
        || upper.contains("WISDOMTREE")
        || upper.contains("AVANTIS")
        || upper.contains("DIMENSIONAL")
    {
        return None;
    }
    Some(0.0)
}

/// Resolves an annual expense ratio using an explicit catalog map, falling back to name heuristics.
#[must_use]
pub fn resolve_expense_ratio_with_map(
    symbol: &str,
    name: Option<&str>,
    known: &BTreeMap<&'static str, f64>,
) -> Option<f64> {
    if let Some(&er) = known.get(symbol) {
        return Some(er);
    }
    infer_equity_or_unknown_fund_er(name)
}

/// Resolves an annual expense ratio in percentage points (e.g. `0.25` for 0.25%) using the
/// default built-in ETF table.
#[must_use]
pub fn resolve_expense_ratio(symbol: &str, name: Option<&str>) -> Option<f64> {
    if let Some(er) = known_etf_expense_ratio(symbol) {
        return Some(er);
    }
    infer_equity_or_unknown_fund_er(name)
}

/// Aggregates the weighted annual expense ratio (in %) across `(ticker, weight_pct, name)` items
/// using the default built-in ETF table.
///
/// Returns `None` if `items` has zero total weight or any holding is an unknown ETF.
#[must_use]
pub fn aggregate_weighted_expense_ratio<'a, I>(items: I) -> Option<f64>
where
    I: IntoIterator<Item = (&'a str, f64, Option<&'a str>)>,
{
    let mut total_w = 0.0;
    let mut weighted_er = 0.0;
    for (ticker, weight, name) in items {
        let er = resolve_expense_ratio(ticker, name)?;
        weighted_er += weight * er;
        total_w += weight;
    }
    if total_w > 0.0 {
        Some(weighted_er / total_w)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_bogle_and_razor_sharpe_expense_ratios() {
        let bogle = aggregate_weighted_expense_ratio([
            ("VTI", 60.0, None),
            ("VXUS", 20.0, None),
            ("BND", 20.0, None),
        ])
        .unwrap();
        assert!((bogle - 0.034).abs() < 1e-6);

        let razor = aggregate_weighted_expense_ratio([
            ("DBMF", 25.0, None),
            ("SPMO", 24.0, None),
            ("AVUV", 12.0, None),
            ("AVDV", 12.0, None),
            ("GLDM", 10.0, None),
            ("CLSE", 6.0, None),
            ("IBIT", 5.0, None),
            ("BTAL", 4.2, None),
            ("TQQQ", 1.8, None),
        ])
        .unwrap();
        assert!((razor - 0.49714).abs() < 1e-4);

        assert_eq!(resolve_expense_ratio("AAPL", Some("Apple Inc.")), Some(0.0));
        assert_eq!(
            resolve_expense_ratio("ZZZZ", Some("Unknown Mystery ETF")),
            None
        );

        let kai_usfr = aggregate_weighted_expense_ratio([
            ("USFR", 55.0, None),
            ("GLDM", 15.0, None),
            ("DBMF", 12.0, None),
            ("SPMO", 10.0, None),
            ("BTAL", 8.0, None),
        ])
        .unwrap();
        assert!((kai_usfr - 0.3125).abs() < 1e-4);

        let kai_jaaa = aggregate_weighted_expense_ratio([
            ("JAAA", 55.0, None),
            ("GLDM", 15.0, None),
            ("DBMF", 12.0, None),
            ("SPMO", 10.0, None),
            ("BTAL", 8.0, None),
        ])
        .unwrap();
        assert!((kai_jaaa - 0.34).abs() < 1e-4);
    }
}
