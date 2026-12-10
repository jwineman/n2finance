//! Canonical registry of built-in market benchmarks shared across backtesting,
//! share-URL decoding, and Open Graph chart rendering.

/// Static metadata describing a built-in market benchmark ETF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BenchmarkDef {
    pub ticker: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub color_hex: u32,
    pub default_visible: bool,
}

/// Single source of truth for all built-in market benchmarks.
pub const BENCHMARKS: &[BenchmarkDef] = &[
    BenchmarkDef {
        ticker: "VT",
        label: "Global Stock Market",
        description: "VT · Vanguard Total World Stock ETF",
        color_hex: 0x60a5fa,
        default_visible: true,
    },
    BenchmarkDef {
        ticker: "AOR",
        label: "AOR (60/40)",
        description: "iShares Core 60/40 Balanced Allocation ETF",
        color_hex: 0xa78bfa,
        default_visible: false,
    },
    BenchmarkDef {
        ticker: "SPY",
        label: "S&P 500",
        description: "SPY · SPDR S&P 500 ETF Trust",
        color_hex: 0xfacc15,
        default_visible: false,
    },
    BenchmarkDef {
        ticker: "QQQ",
        label: "Nasdaq",
        description: "QQQ · Invesco QQQ Trust (Nasdaq-100)",
        color_hex: 0xfb923c,
        default_visible: false,
    },
];

/// Fallback RGB hex color for an unrecognized benchmark ticker.
pub const FALLBACK_BENCHMARK_COLOR_HEX: u32 = 0x94a3b8;

/// Looks up a built-in benchmark definition by uppercase ticker symbol.
#[must_use]
pub fn find_benchmark(ticker: &str) -> Option<&'static BenchmarkDef> {
    BENCHMARKS.iter().find(|b| b.ticker == ticker)
}

/// Returns true if `ticker` is a known built-in benchmark symbol.
#[must_use]
pub fn is_known_benchmark(ticker: &str) -> bool {
    find_benchmark(ticker).is_some()
}

/// Returns all built-in benchmark tickers in canonical display order.
#[must_use]
pub fn all_benchmark_tickers() -> Vec<&'static str> {
    BENCHMARKS.iter().map(|b| b.ticker).collect()
}

/// Returns the default visible benchmark tickers (`default_visible == true`).
#[must_use]
pub fn default_benchmark_tickers() -> Vec<String> {
    BENCHMARKS
        .iter()
        .filter(|b| b.default_visible)
        .map(|b| b.ticker.to_string())
        .collect()
}

/// Returns the human-readable display label for a built-in benchmark ticker.
#[must_use]
pub fn benchmark_label(ticker: &str) -> &str {
    find_benchmark(ticker).map_or(ticker, |b| b.label)
}

/// Returns the canonical chart RGB hex color for a built-in benchmark ticker.
#[must_use]
pub fn benchmark_color_hex(ticker: &str) -> u32 {
    find_benchmark(ticker).map_or(FALLBACK_BENCHMARK_COLOR_HEX, |b| b.color_hex)
}
