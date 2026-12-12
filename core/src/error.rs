//! Typed error definitions for the pure `backtester-core` library.

use std::error::Error;
use std::fmt;

/// Errors returned while validating ticker symbols or parsing Yahoo Finance payloads.
#[derive(Debug)]
#[must_use]
pub enum ParseError {
    /// Ticker was empty, exceeded 16 characters, or contained dot-segment traversal.
    InvalidTicker { input: String },
    /// Ticker contained characters outside `[A-Z0-9.\-^]` or an invalid leading character.
    UnsupportedTickerChars { ticker: String },
    /// Upstream Yahoo Finance JSON failed to deserialize.
    InvalidJson {
        symbol: String,
        source: serde_json::Error,
    },
    /// Yahoo Finance returned a structured `chart.error` object.
    UpstreamError { symbol: String, detail: String },
    /// Yahoo Finance returned no chart result entries.
    EmptyChart { symbol: String },
    /// Yahoo Finance returned no finite positive closing prices.
    NoValidPrices { symbol: String },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTicker { input } => write!(f, "Invalid ticker symbol: '{input}'"),
            Self::UnsupportedTickerChars { ticker } => {
                write!(f, "Ticker '{ticker}' contains unsupported characters")
            }
            Self::InvalidJson { symbol, source } => {
                write!(
                    f,
                    "Failed to parse Yahoo Finance JSON for {symbol}: {source}"
                )
            }
            Self::UpstreamError { symbol, detail } => {
                write!(f, "Yahoo Finance error for '{symbol}': {detail}")
            }
            Self::EmptyChart { symbol } => write!(f, "No chart data returned for '{symbol}'"),
            Self::NoValidPrices { symbol } => {
                write!(
                    f,
                    "Yahoo Finance returned no valid daily closing prices for '{symbol}'"
                )
            }
        }
    }
}

impl Error for ParseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidJson { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Errors returned while validating or simulating portfolio and trend backtests.
#[derive(Debug)]
#[must_use]
pub enum BacktestError {
    /// User-supplied request parameters failed validation.
    Validation(String),
    /// A ticker symbol in the request failed normalization.
    Ticker(ParseError),
    /// Market data was missing or did not contain enough overlapping history.
    InsufficientData(String),
    /// A required daily closing price was absent during simulation.
    MissingPrice { ticker: String, date: String },
    /// A date string could not be parsed as `YYYY-MM-DD`.
    InvalidDate { field: &'static str, value: String },
}

impl From<ParseError> for BacktestError {
    fn from(err: ParseError) -> Self {
        Self::Ticker(err)
    }
}

impl fmt::Display for BacktestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) | Self::InsufficientData(msg) => f.write_str(msg),
            Self::Ticker(err) => err.fmt(f),
            Self::MissingPrice { ticker, date } => {
                write!(f, "Missing price for {ticker} on {date}")
            }
            Self::InvalidDate { field, value } => {
                if value.is_empty() {
                    write!(f, "Invalid {field}. Use YYYY-MM-DD.")
                } else {
                    write!(f, "Invalid {field} '{value}'. Use YYYY-MM-DD.")
                }
            }
        }
    }
}

impl Error for BacktestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Ticker(err) => Some(err),
            _ => None,
        }
    }
}

/// Errors produced while loading or persisting historical market data.
#[derive(Debug)]
#[must_use]
pub enum MarketDataError {
    /// Ticker validation or upstream payload parsing failed.
    Parse(ParseError),
    /// Upstream price provider reported that the symbol does not exist (HTTP 404).
    NotFound { symbol: String },
    /// Persistent data store read, write, or serialization failed.
    Store(String),
    /// Upstream network request, size cap, or non-2xx HTTP status failed.
    Upstream { symbol: String, detail: String },
    /// Request exceeded the per-invocation cold-fetch budget (guards edge subrequest limits).
    FetchBudgetExceeded { requested: usize, limit: usize },
}

impl From<ParseError> for MarketDataError {
    fn from(err: ParseError) -> Self {
        Self::Parse(err)
    }
}

impl fmt::Display for MarketDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => err.fmt(f),
            Self::NotFound { symbol } => {
                write!(f, "Ticker '{symbol}' was not found.")
            }
            Self::Store(msg) => f.write_str(msg),
            Self::Upstream { symbol, detail } => {
                write!(f, "Failed to load market data for {symbol}: {detail}")
            }
            Self::FetchBudgetExceeded { requested, limit } => {
                write!(
                    f,
                    "Too many uncached assets requested at once ({requested}; max {limit} per request). Please add fewer new tickers at a time."
                )
            }
        }
    }
}

impl Error for MarketDataError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Parse(err) => Some(err),
            _ => None,
        }
    }
}

// Pin Send + Sync on public library error types so refactors cannot silently break async callers.
const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<ParseError>();
    assert_send_sync::<BacktestError>();
    assert_send_sync::<MarketDataError>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yahoo_parse::{normalize_ticker, parse_yahoo_chart_json};

    #[test]
    fn parse_error_preserves_json_source_and_typed_variants() {
        let err = normalize_ticker("..").unwrap_err();
        assert!(matches!(err, ParseError::InvalidTicker { .. }));
        assert!(err.source().is_none());

        let err = normalize_ticker("SPY$").unwrap_err();
        assert!(matches!(err, ParseError::UnsupportedTickerChars { .. }));

        let json_err = parse_yahoo_chart_json("SPY", "{not valid json").unwrap_err();
        assert!(matches!(json_err, ParseError::InvalidJson { .. }));
        assert!(json_err.source().is_some());
    }

    #[test]
    fn backtest_error_chains_parse_error_via_from() {
        let parse_err = normalize_ticker("").unwrap_err();
        let backtest_err: BacktestError = parse_err.into();
        assert!(matches!(backtest_err, BacktestError::Ticker(_)));
        assert!(backtest_err.source().is_some());
        assert!(backtest_err.to_string().contains("Invalid ticker symbol"));
    }
}
