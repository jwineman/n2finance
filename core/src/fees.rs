//! Static ETF expense ratio lookup and portfolio-level fee aggregation.

/// Returns the annual net expense ratio (in percentage points, e.g. `0.06` = 0.06%/yr)
/// for built-in strategy ETFs and widely held US ETFs.
#[must_use]
pub fn known_etf_expense_ratio(symbol: &str) -> Option<f64> {
    match symbol {
        // Core Vanguard / Schwab / iShares index ETFs
        "VTI" => Some(0.03),
        "VOO" => Some(0.03),
        "IVV" => Some(0.03),
        "SPLG" => Some(0.02),
        "BND" => Some(0.03),
        "AGG" => Some(0.03),
        "SCHB" => Some(0.03),
        "SCHX" => Some(0.03),
        "ITOT" => Some(0.03),
        "VEA" => Some(0.03),
        "VTV" => Some(0.04),
        "VUG" => Some(0.04),
        "VO" => Some(0.04),
        "VB" => Some(0.05),
        "VXUS" => Some(0.05),
        "IXUS" => Some(0.07),
        "VWO" => Some(0.07),
        "VT" => Some(0.06),
        "SCHD" => Some(0.06),
        "SCHG" => Some(0.04),
        "VIG" => Some(0.06),
        "VYM" => Some(0.06),
        "DGRO" => Some(0.08),
        "VXF" => Some(0.06),
        "VNQ" => Some(0.13),
        "VGT" => Some(0.09),
        "VHT" => Some(0.09),

        // Benchmarks & Asset Allocation ETFs
        "SPY" => Some(0.09),
        "QQQ" => Some(0.18),
        "QQQM" => Some(0.15),
        "DIA" => Some(0.16),
        "IWM" => Some(0.19),
        "AOR" => Some(0.15),
        "AOA" => Some(0.15),
        "AOM" => Some(0.15),
        "AOK" => Some(0.15),
        "NTSX" => Some(0.20),

        // Razor Sharpe sleeves
        "DBMF" => Some(0.85),
        "SPMO" => Some(0.13),
        "AVUV" => Some(0.25),
        "AVDV" => Some(0.36),
        "GLDM" => Some(0.10),
        "CLSE" => Some(1.52),
        "IBIT" => Some(0.25),
        "ETHB" => Some(0.25),
        "BTAL" => Some(1.25),
        "TQQQ" => Some(0.78),

        // Other Factor / Avantis / Dimensional / Managed Futures / Leveraged ETFs
        "AVEM" => Some(0.33),
        "AVES" => Some(0.36),
        "AVUS" => Some(0.15),
        "AVDE" => Some(0.23),
        "AVGE" => Some(0.23),
        "DFAC" => Some(0.18),
        "DFSV" => Some(0.31),
        "DISV" => Some(0.42),
        "KMLM" => Some(0.90),
        "CTA" => Some(0.75),
        "RSST" => Some(0.98),
        "RSSB" => Some(0.41),
        "RSBT" => Some(1.01),
        "GDE" => Some(0.20),
        "UPRO" => Some(0.91),
        "SSO" => Some(0.89),
        "QLD" => Some(0.95),
        "TMF" => Some(1.04),
        "SOXL" => Some(0.76),

        // Treasuries, Bonds, Cash, & Short-Duration CLO ETFs
        "SGOV" => Some(0.09),
        "USFR" => Some(0.15),
        "TFLO" => Some(0.15),
        "SHV" => Some(0.15),
        "BOXX" => Some(0.19),
        "JAAA" => Some(0.20),
        "BIL" => Some(0.14),
        "SHY" => Some(0.15),
        "IEF" => Some(0.15),
        "TLT" => Some(0.15),
        "EDV" => Some(0.06),
        "GOVT" => Some(0.05),
        "TIP" => Some(0.18),
        "LQD" => Some(0.14),
        "HYG" => Some(0.49),
        "MUB" => Some(0.05),

        // Commodities & Crypto ETFs
        "GLD" => Some(0.40),
        "IAU" => Some(0.25),
        "IAUM" => Some(0.09),
        "SLV" => Some(0.50),
        "DBC" => Some(0.85),
        "DBO" => Some(0.75),
        "DBA" => Some(0.85),
        "PDBC" => Some(0.59),
        "FBTC" => Some(0.25),
        "BITB" => Some(0.20),
        "ETHA" => Some(0.25),
        "BTC-USD" => Some(0.0),
        "ETH-USD" => Some(0.0),

        // Sector & Thematic ETFs
        "XLK" => Some(0.08),
        "XLV" => Some(0.08),
        "XLY" => Some(0.08),
        "XLC" => Some(0.08),
        "XLF" => Some(0.08),
        "XLI" => Some(0.08),
        "XLP" => Some(0.08),
        "XLU" => Some(0.08),
        "XLB" => Some(0.08),
        "XLE" => Some(0.08),
        "XLRE" => Some(0.08),
        "XHB" => Some(0.35),
        "SMH" => Some(0.35),
        "SOXX" => Some(0.35),
        "JEPI" => Some(0.35),
        "JEPQ" => Some(0.35),
        "ARKK" => Some(0.75),

        _ => None,
    }
}

/// Resolves an annual expense ratio in percentage points (e.g. `0.25` for 0.25%).
///
/// Known ETFs use [`known_etf_expense_ratio`]; individual equities return `Some(0.0)`;
/// unrecognized funds/ETFs return `None` rather than guessing `0.00%`.
#[must_use]
pub fn resolve_expense_ratio(symbol: &str, name: Option<&str>) -> Option<f64> {
    if let Some(er) = known_etf_expense_ratio(symbol) {
        return Some(er);
    }
    // Heuristic: if Yahoo's longName/shortName clearly indicates an ETF / Fund / Trust,
    // leave unknown (None) rather than falsely reporting 0.00%. Otherwise treat as a stock (0.00%).
    if let Some(n) = name {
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
        return Some(0.0);
    }
    None
}

/// Aggregates the weighted annual expense ratio (in %) across `(ticker, weight_pct, name)` items.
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

        // Stock defaults to 0.00%
        assert_eq!(resolve_expense_ratio("AAPL", Some("Apple Inc.")), Some(0.0));
        // Unknown ETF stays None
        assert_eq!(
            resolve_expense_ratio("ZZZZ", Some("Unknown Mystery ETF")),
            None
        );

        // Kai Wealth with USFR and JAAA resolves weighted expense ratio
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
