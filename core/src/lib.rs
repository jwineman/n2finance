//! Pure, I/O-free portfolio backtesting engine, composable strategies, fee table, and Yahoo chart parser.

pub mod backtest;
pub mod benchmarks;
pub mod error;
pub mod fees;
pub mod market_data;
pub mod models;
pub mod og_chart;
pub mod onchain;
pub mod portfolio;
pub mod search;
pub mod share;
pub mod strategy;
pub mod tax;
#[cfg(test)]
pub(crate) mod test_support;
pub mod yahoo_parse;
