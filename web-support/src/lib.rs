//! Runtime-agnostic web presentation and upstream market-data provider layer shared by both
//! `portfolio-backtester-worker` (Cloudflare Workers WASM) and `backtester-cli` (native CLI +
//! local Axum REST server).
//!
//! Compiles to both native targets and `wasm32-unknown-unknown` with zero runtime/HTTP crate
//! dependencies: callers supply an [`http::HttpClient`] implementation.

pub mod http;
pub mod og_chart;
pub mod og_overlay;
#[cfg(test)]
mod parity_fixtures;
pub mod providers;
pub mod search;
pub mod share;
#[cfg(test)]
mod ts_bindings;
