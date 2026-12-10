//! Cloudflare KV implementation of [`backtester_core::market_data::DataStore`].

use backtester_core::error::MarketDataError;
use backtester_core::market_data::DataStore;
use backtester_core::models::{DailyBar, PriceSeries, TickerMetadata};
use worker::kv::KvStore;

const KEY_PREFIX: &str = "bars:";
const MISSING_KEY_PREFIX: &str = "missing:";
/// Expiration TTL for dynamically fetched ticker series (30 days) so arbitrary caller-requested
/// symbols cannot accumulate permanently in `MARKET_CACHE`.
const TICKER_CACHE_TTL_SECS: u64 = 30 * 24 * 60 * 60;
/// Short-lived negative-cache TTL (10 minutes) for missing/unusable symbols to prevent replaying
/// upstream Yahoo Finance fetches and cache-miss logs on nonexistent tickers.
const NEGATIVE_CACHE_TTL_SECS: u64 = 10 * 60;

/// Persistent [`DataStore`] backed by a Cloudflare Workers KV namespace (`MARKET_CACHE`).
pub struct CloudflareKvDataStore {
    kv: KvStore,
}

impl CloudflareKvDataStore {
    /// Wraps a Cloudflare [`KvStore`] binding.
    #[must_use]
    pub const fn new(kv: KvStore) -> Self {
        Self { kv }
    }

    fn key_for(symbol: &str) -> String {
        format!("{KEY_PREFIX}{symbol}")
    }

    fn missing_key_for(symbol: &str) -> String {
        format!("{MISSING_KEY_PREFIX}{symbol}")
    }
}

impl DataStore for CloudflareKvDataStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        let key = Self::key_for(symbol);
        let (val_opt, meta_opt) = self
            .kv
            .get(&key)
            .text_with_metadata::<TickerMetadata>()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV get failed for {symbol}: {e}")))?;

        let (Some(raw_json), Some(metadata)) = (val_opt, meta_opt) else {
            return Ok(None);
        };

        let bars: Vec<DailyBar> = serde_json::from_str(&raw_json).map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to deserialize cached bars for {symbol}: {e}"
            ))
        })?;
        Ok(Some(PriceSeries { bars, metadata }))
    }

    async fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> Result<TickerMetadata, MarketDataError> {
        let symbol = series.metadata.symbol.as_str();
        let metadata = TickerMetadata::from_bars(
            symbol,
            series.metadata.name.clone(),
            series.metadata.currency.clone(),
            &series.bars,
            synced_at,
        );

        let payload = serde_json::to_string(&series.bars).map_err(|e| {
            MarketDataError::Store(format!("Failed to serialize bars for {symbol}: {e}"))
        })?;

        self.kv
            .put(&Self::key_for(symbol), payload)
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {symbol}: {e}")))?
            .metadata(metadata.clone())
            .map_err(|e| {
                MarketDataError::Store(format!(
                    "KV metadata serialization failed for {symbol}: {e}"
                ))
            })?
            .expiration_ttl(TICKER_CACHE_TTL_SECS)
            .execute()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV put execute failed for {symbol}: {e}"))
            })?;

        Ok(metadata)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        let marker = self
            .kv
            .get(&Self::missing_key_for(symbol))
            .text()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV negative-cache get failed for {symbol}: {e}"))
            })?;
        Ok(marker.is_some())
    }

    async fn mark_missing(&self, symbol: &str, synced_at: i64) -> Result<(), MarketDataError> {
        self.kv
            .put(&Self::missing_key_for(symbol), synced_at.to_string())
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {symbol}: {e}")))?
            .expiration_ttl(NEGATIVE_CACHE_TTL_SECS)
            .execute()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV put execute failed for {symbol}: {e}"))
            })?;
        Ok(())
    }
}
