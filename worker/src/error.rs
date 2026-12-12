//! HTTP-layer error type for the Cloudflare Workers adapter.

use backtester_core::error::{BacktestError, MarketDataError, ParseError};
use backtester_core::models::ErrorResponse;
use worker::{Response, console_error};

/// HTTP-layer error returned by Worker route handlers.
#[derive(Debug)]
#[must_use]
pub enum ApiError {
    BadRequest {
        client_message: String,
        internal_detail: Option<String>,
    },
    PayloadTooLarge,
    UnsupportedMediaType,
    UpstreamNotFound {
        symbol: String,
    },
    UpstreamFailure {
        symbol: String,
        detail: String,
    },
    Internal {
        detail: String,
    },
}

impl From<BacktestError> for ApiError {
    fn from(err: BacktestError) -> Self {
        Self::BadRequest {
            client_message: err.to_string(),
            internal_detail: None,
        }
    }
}

impl From<MarketDataError> for ApiError {
    fn from(err: MarketDataError) -> Self {
        match err {
            MarketDataError::NotFound { symbol } => Self::UpstreamNotFound { symbol },
            MarketDataError::Upstream { symbol, detail } => Self::UpstreamFailure {
                detail: format!("Failed to load market data for {symbol}: {detail}"),
                symbol,
            },
            MarketDataError::Parse(parse_err) => match &parse_err {
                ParseError::InvalidTicker { .. } | ParseError::UnsupportedTickerChars { .. } => {
                    Self::BadRequest {
                        client_message: parse_err.to_string(),
                        internal_detail: None,
                    }
                }
                ParseError::InvalidJson { symbol, .. }
                | ParseError::UpstreamError { symbol, .. }
                | ParseError::EmptyChart { symbol }
                | ParseError::NoValidPrices { symbol } => Self::UpstreamFailure {
                    symbol: symbol.clone(),
                    detail: parse_err.to_string(),
                },
            },
            MarketDataError::Store(detail) => Self::Internal { detail },
            MarketDataError::FetchBudgetExceeded { .. } => Self::BadRequest {
                client_message: err.to_string(),
                internal_detail: None,
            },
        }
    }
}

impl ApiError {
    /// Logs the error as structured JSON and serializes a sanitized HTTP response.
    pub fn into_response(self) -> worker::Result<Response> {
        let (status, client_msg, internal_detail) = match self {
            Self::BadRequest {
                client_message,
                internal_detail,
            } => (400, client_message, internal_detail),
            Self::PayloadTooLarge => (413, "Request payload too large.".to_string(), None),
            Self::UnsupportedMediaType => (
                415,
                "Content-Type must be application/json.".to_string(),
                None,
            ),
            Self::UpstreamNotFound { symbol } => (
                404,
                format!("Ticker '{symbol}' was not found."),
                Some(format!("Ticker '{symbol}' was not found.")),
            ),
            Self::UpstreamFailure { symbol, detail } => (
                502,
                format!("Failed to load market data for '{symbol}'. Please try again."),
                Some(detail),
            ),
            Self::Internal { detail } => (
                500,
                "Service temporarily unavailable.".to_string(),
                Some(detail),
            ),
        };

        // Only emit structured error logs for server/upstream 5xx failures; routine 4xx client
        // errors should not pollute error alerts or burn observability log quotas.
        if status >= 500 {
            console_error!(
                "{}",
                serde_json::json!({
                    "event": "api_error",
                    "status": status,
                    "error": internal_detail.as_deref().unwrap_or(&client_msg)
                })
            );
        }

        let resp = Response::from_json(&ErrorResponse { error: client_msg })?.with_status(status);
        Ok(crate::with_security_headers(resp))
    }
}
