//! Persistent local-disk [`DataStore`] for the native CLI and local Axum REST server.
//!
//! Stores each ticker as a compact atomic JSON file under `<cache_dir>/<encoded-symbol>.json`
//! (never expiring historical bars) while keeping short-lived negative-cache tombstones strictly
//! in memory.

use backtester_core::error::MarketDataError;
use backtester_core::market_data::DataStore;
use backtester_core::models::{DailyBar, PriceSeries, TickerMetadata};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const NEGATIVE_CACHE_TTL_SECS: i64 = 10 * 60;
const MAX_NEGATIVE_CACHE_ENTRIES: usize = 256;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct StoredFile {
    metadata: TickerMetadata,
    bars: Vec<(String, f64, f64)>,
}

/// Encodes any normalized ticker symbol into a flat, collision-free, path-traversal-proof filename.
///
/// Unreserved ASCII alphanumerics plus `-` and `_` stay readable; all other bytes (such as `^`,
/// `:`, `.`, `/`) are percent-encoded as lowercase `%xx`.
fn encode_symbol_filename(symbol: &str) -> String {
    let mut encoded = String::with_capacity(symbol.len() + 8);
    for byte in symbol.as_bytes() {
        if byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_' {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02x}"));
        }
    }
    encoded.push_str(".json");
    encoded
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Local filesystem implementation of [`DataStore`] with atomic writes and in-memory negative cache.
pub struct FileDataStore {
    root: PathBuf,
    missing_until: Mutex<HashMap<String, i64>>,
}

impl FileDataStore {
    /// Creates a store rooted at `root` (directory is created lazily on first write).
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            missing_until: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the root cache directory path.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, symbol: &str) -> PathBuf {
        self.root.join(encode_symbol_filename(symbol))
    }
}

impl DataStore for FileDataStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        let path = self.path_for(symbol);
        let raw = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(MarketDataError::Store(format!(
                    "Failed to read cached bars for {symbol} at {}: {e}",
                    path.display()
                )));
            }
        };

        let parsed: StoredFile = serde_json::from_str(&raw).map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to parse cached bars for {symbol} at {}: {e}",
                path.display()
            ))
        })?;

        let bars = parsed
            .bars
            .into_iter()
            .map(|(date, close, adj_close)| DailyBar {
                date,
                close,
                adj_close,
            })
            .collect();

        Ok(Some(PriceSeries {
            metadata: parsed.metadata,
            bars,
            dividends: Vec::new(),
            splits: Vec::new(),
        }))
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
        )
        .with_coingecko_id(series.metadata.coingecko_id.clone());

        tokio::fs::create_dir_all(&self.root).await.map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to create cache directory {}: {e}",
                self.root.display()
            ))
        })?;

        let payload = StoredFile {
            metadata: metadata.clone(),
            bars: series
                .bars
                .iter()
                .map(|b| (b.date.clone(), b.close, b.adj_close))
                .collect(),
        };
        let json = serde_json::to_string(&payload).map_err(|e| {
            MarketDataError::Store(format!("Failed to serialize bars for {symbol}: {e}"))
        })?;

        let final_path = self.path_for(symbol);
        let nonce = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            ".tmp-{}-{}-{nonce}.json",
            std::process::id(),
            encode_symbol_filename(symbol)
        );
        let tmp_path = self.root.join(tmp_name);

        tokio::fs::write(&tmp_path, json).await.map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to write temp cache file {}: {e}",
                tmp_path.display()
            ))
        })?;
        tokio::fs::rename(&tmp_path, &final_path)
            .await
            .map_err(|e| {
                MarketDataError::Store(format!(
                    "Failed to commit cache file {}: {e}",
                    final_path.display()
                ))
            })?;

        if let Ok(mut guard) = self.missing_until.lock() {
            guard.remove(symbol);
        }

        Ok(metadata)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        let now = current_unix_secs();
        let Ok(mut guard) = self.missing_until.lock() else {
            return Ok(false);
        };
        if let Some(&until) = guard.get(symbol) {
            if now < until {
                return Ok(true);
            }
            guard.remove(symbol);
        }
        Ok(false)
    }

    async fn mark_missing(&self, symbol: &str, synced_at: i64) -> Result<(), MarketDataError> {
        let now = current_unix_secs();
        let expires_at = synced_at.max(now).saturating_add(NEGATIVE_CACHE_TTL_SECS);
        if let Ok(mut guard) = self.missing_until.lock() {
            if !guard.contains_key(symbol) && guard.len() >= MAX_NEGATIVE_CACHE_ENTRIES {
                guard.retain(|_, &mut exp| now < exp);
                if guard.len() >= MAX_NEGATIVE_CACHE_ENTRIES
                    && let Some(any_key) = guard.keys().next().cloned()
                {
                    guard.remove(&any_key);
                }
            }
            guard.insert(symbol.to_string(), expires_at);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nonce = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "backtester-cli-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn encodes_special_and_traversal_symbols_into_flat_safe_filenames() {
        assert_eq!(encode_symbol_filename("VTI"), "VTI.json");
        assert_eq!(encode_symbol_filename("^IRX"), "%5eIRX.json");
        assert_eq!(
            encode_symbol_filename("base:0x9d0e8f"),
            "base%3a0x9d0e8f.json"
        );
        let traversal = encode_symbol_filename("../../etc/passwd");
        assert!(!traversal.contains('/'));
        assert!(!traversal.contains(".."));
    }

    #[tokio::test]
    async fn file_data_store_round_trips_compact_bars_and_negative_caches_in_memory() {
        let dir = unique_temp_dir("roundtrip");
        let store = FileDataStore::new(&dir);

        assert!(store.ticker("^IRX").await.expect("miss").is_none());

        let series = PriceSeries::new(
            "^IRX",
            Some("13 Week Treasury Bill".to_string()),
            Some("USD".to_string()),
            vec![
                DailyBar {
                    date: "2026-01-02".to_string(),
                    close: 4.25,
                    adj_close: 4.25,
                },
                DailyBar {
                    date: "2026-01-05".to_string(),
                    close: 4.20,
                    adj_close: 4.20,
                },
            ],
            0,
        );

        let meta = store
            .save_ticker(&series, 1_790_000_000)
            .await
            .expect("save should succeed");
        assert_eq!(meta.symbol, "^IRX");
        assert_eq!(meta.last_synced_at, 1_790_000_000);
        assert_eq!(meta.row_count, 2);

        let loaded = store
            .ticker("^IRX")
            .await
            .expect("read should succeed")
            .expect("cached series should exist");
        assert_eq!(loaded.bars, series.bars);
        assert_eq!(
            loaded.metadata.name.as_deref(),
            Some("13 Week Treasury Bill")
        );

        // Negative cache stays strictly in memory (creates no file on disk).
        assert!(!store.is_missing("NOPE").await.expect("not missing yet"));
        store
            .mark_missing("NOPE", current_unix_secs())
            .await
            .expect("mark missing");
        assert!(store.is_missing("NOPE").await.expect("missing cached"));
        assert!(!dir.join(encode_symbol_filename("NOPE")).exists());

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn file_data_store_caps_in_memory_negative_cache_entries() {
        let dir = unique_temp_dir("negcap");
        let store = FileDataStore::new(&dir);
        let now = current_unix_secs();

        for i in 0..(MAX_NEGATIVE_CACHE_ENTRIES + 32) {
            store
                .mark_missing(&format!("MISS{i}"), now)
                .await
                .expect("mark missing");
        }
        let len = store.missing_until.lock().expect("lock").len();
        assert!(
            len <= MAX_NEGATIVE_CACHE_ENTRIES,
            "negative cache must stay bounded at <= {MAX_NEGATIVE_CACHE_ENTRIES} (got {len})"
        );
    }
}
