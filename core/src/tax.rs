//! Pure post-pass FIFO and HIFO realized capital gains calculation.
//!
//! Kept strictly orthogonal to the daily simulation loop: [`realize_tax_lots`] takes opening
//! positions and the chronological trade log emitted by a backtest run and returns a [`TaxReport`]
//! with both FIFO and HIFO short-term (`<= 365` days) and long-term (`> 365` days) realized gains.

use crate::portfolio::{Trade, TradeSide};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, VecDeque};

/// Holding period threshold in calendar days for U.S. long-term capital gains (`> 365` days).
const LONG_TERM_MIN_DAYS: i64 = 366;
const SHARE_EPS: f64 = 1e-12;

/// Tax-lot selection ordering when selling shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LotMethod {
    /// First-In, First-Out: sells the oldest lots first.
    Fifo,
    /// Highest-In, First-Out: sells the highest cost-basis lots first to minimize realized gain.
    Hifo,
}

/// Realized short-term and long-term capital gains (or losses, if negative) in dollars.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RealizedGain {
    pub short_term: f64,
    pub long_term: f64,
}

impl RealizedGain {
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.short_term.abs() < 1e-9 && self.long_term.abs() < 1e-9
    }

    pub fn add_assign(&mut self, other: Self) {
        self.short_term += other.short_term;
        self.long_term += other.long_term;
    }
}

/// Paired FIFO and HIFO realized gains for a single date or rebalance event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TaxLotRealization {
    pub fifo: RealizedGain,
    pub hifo: RealizedGain,
}

impl TaxLotRealization {
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.fifo.is_zero() && self.hifo.is_zero()
    }
}

/// Date-stamped realized capital gains emitted for every trading day with a sell fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyRealizedGains {
    pub date: String,
    pub fifo: RealizedGain,
    pub hifo: RealizedGain,
}

/// Output of [`realize_tax_lots`], pairing non-zero daily realized gains with per-date lookups.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaxReport {
    /// Chronological entries for every trading day that produced a non-zero FIFO or HIFO gain/loss.
    pub daily_realized_gains: Vec<DailyRealizedGains>,
    /// Realized gains indexed by ISO date (`YYYY-MM-DD`) for every trading day with trades.
    pub by_date: BTreeMap<String, TaxLotRealization>,
}

/// Pure function: replays opening positions and chronological daily trade fills through
/// FIFO and HIFO tax-lot rules without interleaving mutable tax state into the simulation loop.
#[must_use]
pub fn realize_tax_lots(
    start_date: NaiveDate,
    initial_leaf_shares: &BTreeMap<String, f64>,
    initial_prices: &BTreeMap<String, f64>,
    daily_trades: &[(String, NaiveDate, Vec<Trade>)],
) -> TaxReport {
    let mut ledger = DualTaxLedger::new();
    ledger.record_initial_positions(start_date, initial_leaf_shares, initial_prices);

    let mut daily_realized_gains = Vec::new();
    let mut by_date = BTreeMap::new();

    for (date_str, step_date, trades) in daily_trades {
        if trades.is_empty() {
            continue;
        }
        let realized = ledger.apply_trades(*step_date, trades);
        if !realized.is_zero() {
            daily_realized_gains.push(DailyRealizedGains {
                date: date_str.clone(),
                fifo: realized.fifo,
                hifo: realized.hifo,
            });
        }
        by_date.insert(date_str.clone(), realized);
    }

    TaxReport {
        daily_realized_gains,
        by_date,
    }
}

/// Compacts a chronological [`DailyRealizedGains`] series into monthly buckets (`YYYY-MM`,
/// retaining the last realized trade date in each month) when `entries.len() > max_daily_entries`.
///
/// Preserves exact FIFO and HIFO short-term/long-term dollar totals while bounding serialized
/// response size on multi-decade daily-rebalance backtests.
#[must_use]
pub fn compact_realized_gains(
    entries: Vec<DailyRealizedGains>,
    max_daily_entries: usize,
) -> Vec<DailyRealizedGains> {
    if entries.len() <= max_daily_entries {
        return entries;
    }

    let mut compacted: Vec<DailyRealizedGains> = Vec::new();
    for entry in entries {
        let month_key = entry.date.get(..7).unwrap_or(entry.date.as_str());
        if let Some(last) = compacted.last_mut()
            && last.date.get(..7) == Some(month_key)
        {
            last.date = entry.date;
            last.fifo.add_assign(entry.fifo);
            last.hifo.add_assign(entry.hifo);
        } else {
            compacted.push(entry);
        }
    }
    compacted
}

#[derive(Debug, Clone)]
struct TaxLot {
    acquired_date: NaiveDate,
    shares: f64,
    cost_basis: f64,
}

/// Deterministic total-ordering key for HIFO lot selection in a [`BTreeMap`]:
/// highest cost basis first (quantized to `1e-9`), tie-breaking oldest `acquired_date` first
/// (which also strictly prefers long-term lots over short-term lots), then insertion order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct HifoKey {
    cost_basis_desc: Reverse<i128>,
    acquired_date: NaiveDate,
    seq: u64,
}

impl HifoKey {
    fn new(cost_basis: f64, acquired_date: NaiveDate, seq: u64) -> Self {
        let quantized = (cost_basis * 1e9).round() as i128;
        Self {
            cost_basis_desc: Reverse(quantized),
            acquired_date,
            seq,
        }
    }
}

/// Method-specific open-lot container: `O(1)` FIFO pops via [`VecDeque`] and `O(log L)` HIFO
/// extraction via [`BTreeMap`].
#[derive(Debug, Clone)]
enum LotPool {
    Fifo(HashMap<String, VecDeque<TaxLot>>),
    Hifo {
        lots_by_ticker: HashMap<String, BTreeMap<HifoKey, TaxLot>>,
        next_seq: u64,
    },
}

/// Internal single-method tax-lot ledger keyed by ticker symbol.
#[derive(Debug, Clone)]
struct TaxLedger {
    pool: LotPool,
}

impl TaxLedger {
    #[must_use]
    pub fn new(method: LotMethod) -> Self {
        let pool = match method {
            LotMethod::Fifo => LotPool::Fifo(HashMap::new()),
            LotMethod::Hifo => LotPool::Hifo {
                lots_by_ticker: HashMap::new(),
                next_seq: 0,
            },
        };
        Self { pool }
    }

    /// Records a share purchase as a new tax lot.
    pub fn record_buy(&mut self, date: NaiveDate, ticker: &str, shares: f64, price: f64) {
        if !shares.is_finite() || shares <= SHARE_EPS || !price.is_finite() || price <= 0.0 {
            return;
        }
        let lot = TaxLot {
            acquired_date: date,
            shares,
            cost_basis: price,
        };
        match &mut self.pool {
            LotPool::Fifo(by_ticker) => {
                by_ticker
                    .entry(ticker.to_string())
                    .or_default()
                    .push_back(lot);
            }
            LotPool::Hifo {
                lots_by_ticker,
                next_seq,
            } => {
                let key = HifoKey::new(price, date, *next_seq);
                *next_seq = next_seq.saturating_add(1);
                lots_by_ticker
                    .entry(ticker.to_string())
                    .or_default()
                    .insert(key, lot);
            }
        }
    }

    fn realize_from_lot(
        lot: &mut TaxLot,
        sale_date: NaiveDate,
        sale_price: f64,
        remaining: &mut f64,
        realized: &mut RealizedGain,
    ) -> bool {
        let take = (*remaining).min(lot.shares);
        let gain = (sale_price - lot.cost_basis) * take;
        let held_days = (sale_date - lot.acquired_date).num_days();

        if held_days >= LONG_TERM_MIN_DAYS {
            realized.long_term += gain;
        } else {
            realized.short_term += gain;
        }

        lot.shares -= take;
        *remaining -= take;
        lot.shares <= SHARE_EPS
    }

    /// Consumes tax lots according to the ledger's method and returns realized ST/LT dollar gains.
    #[must_use]
    pub fn record_sell(
        &mut self,
        sale_date: NaiveDate,
        ticker: &str,
        shares: f64,
        sale_price: f64,
    ) -> RealizedGain {
        let mut realized = RealizedGain::default();
        if !shares.is_finite()
            || shares <= SHARE_EPS
            || !sale_price.is_finite()
            || sale_price <= 0.0
        {
            return realized;
        }

        let mut remaining = shares;
        match &mut self.pool {
            LotPool::Fifo(by_ticker) => {
                let Some(lots) = by_ticker.get_mut(ticker) else {
                    return realized;
                };
                while remaining > SHARE_EPS {
                    let Some(front) = lots.front_mut() else {
                        break;
                    };
                    if Self::realize_from_lot(
                        front,
                        sale_date,
                        sale_price,
                        &mut remaining,
                        &mut realized,
                    ) {
                        lots.pop_front();
                    }
                }
            }
            LotPool::Hifo { lots_by_ticker, .. } => {
                let Some(lots) = lots_by_ticker.get_mut(ticker) else {
                    return realized;
                };
                while remaining > SHARE_EPS {
                    let Some(mut entry) = lots.first_entry() else {
                        break;
                    };
                    if Self::realize_from_lot(
                        entry.get_mut(),
                        sale_date,
                        sale_price,
                        &mut remaining,
                        &mut realized,
                    ) {
                        entry.remove();
                    }
                }
            }
        }

        realized
    }

    /// Applies a slice of trades executed on `date` (sells first, then buys) and returns total
    /// realized gains for that step.
    #[must_use]
    pub fn apply_trades(&mut self, date: NaiveDate, trades: &[Trade]) -> RealizedGain {
        let mut total = RealizedGain::default();
        for trade in trades {
            if trade.side == TradeSide::Sell {
                total.add_assign(self.record_sell(date, &trade.ticker, trade.shares, trade.price));
            }
        }
        for trade in trades {
            if trade.side == TradeSide::Buy {
                self.record_buy(date, &trade.ticker, trade.shares, trade.price);
            }
        }
        total
    }
}

/// Internal FIFO + HIFO ledger pair used by [`realize_tax_lots`].
#[derive(Debug, Clone)]
struct DualTaxLedger {
    fifo: TaxLedger,
    hifo: TaxLedger,
}

impl Default for DualTaxLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl DualTaxLedger {
    #[must_use]
    pub fn new() -> Self {
        Self {
            fifo: TaxLedger::new(LotMethod::Fifo),
            hifo: TaxLedger::new(LotMethod::Hifo),
        }
    }

    /// Seeds opening tax lots from initial day-0 leaf share counts and closing prices.
    pub fn record_initial_positions(
        &mut self,
        start_date: NaiveDate,
        leaf_shares: &BTreeMap<String, f64>,
        prices: &BTreeMap<String, f64>,
    ) {
        for (ticker, &shares) in leaf_shares {
            if let Some(&price) = prices.get(ticker) {
                self.fifo.record_buy(start_date, ticker, shares, price);
                self.hifo.record_buy(start_date, ticker, shares, price);
            }
        }
    }

    /// Feeds one trading day's fills into both FIFO and HIFO ledgers.
    #[must_use]
    pub fn apply_trades(&mut self, date: NaiveDate, trades: &[Trade]) -> TaxLotRealization {
        TaxLotRealization {
            fifo: self.fifo.apply_trades(date, trades),
            hifo: self.hifo.apply_trades(date, trades),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("valid iso date")
    }

    #[test]
    fn classifies_exact_365_days_as_short_term_and_366_days_as_long_term() {
        let mut ledger = TaxLedger::new(LotMethod::Fifo);
        ledger.record_buy(d("2023-01-01"), "SPY", 10.0, 100.0);
        ledger.record_buy(d("2023-01-02"), "SPY", 10.0, 100.0);

        // Sold on 2024-01-02:
        // - Lot 1 (2023-01-01) held 366 days -> Long-Term (+$500)
        // - Lot 2 (2023-01-02) held 365 days -> Short-Term (+$500)
        let realized = ledger.record_sell(d("2024-01-02"), "SPY", 20.0, 150.0);
        assert!((realized.long_term - 500.0).abs() < 1e-6);
        assert!((realized.short_term - 500.0).abs() < 1e-6);
    }

    #[test]
    fn hifo_minimizes_realized_gain_compared_to_fifo_across_multiple_lots() {
        let mut dual = DualTaxLedger::new();
        // Lot 1 (old, low basis $100) + Lot 2 (recent, high basis $180)
        let trades_buy_1 = vec![Trade {
            ticker: "SPY".to_string(),
            side: TradeSide::Buy,
            shares: 10.0,
            dollar_amount: 1000.0,
            price: 100.0,
        }];
        let trades_buy_2 = vec![Trade {
            ticker: "SPY".to_string(),
            side: TradeSide::Buy,
            shares: 10.0,
            dollar_amount: 1800.0,
            price: 180.0,
        }];
        let _ = dual.apply_trades(d("2022-01-03"), &trades_buy_1);
        let _ = dual.apply_trades(d("2024-01-03"), &trades_buy_2);

        // Sell 10 shares on 2024-06-03 at $160:
        // - FIFO sells Lot 1 ($100 basis, >365d) -> +$600 Long-Term gain
        // - HIFO sells Lot 2 ($180 basis, <=365d) -> -$200 Short-Term loss!
        let sell = vec![Trade {
            ticker: "SPY".to_string(),
            side: TradeSide::Sell,
            shares: 10.0,
            dollar_amount: 1600.0,
            price: 160.0,
        }];
        let realized = dual.apply_trades(d("2024-06-03"), &sell);

        assert!((realized.fifo.long_term - 600.0).abs() < 1e-6);
        assert!(realized.fifo.short_term.abs() < 1e-6);

        assert!((realized.hifo.short_term - (-200.0)).abs() < 1e-6);
        assert!(realized.hifo.long_term.abs() < 1e-6);
    }

    #[test]
    fn realize_tax_lots_replays_opening_positions_and_trade_log_purely() {
        let initial_shares = BTreeMap::from([("SPY".to_string(), 10.0)]);
        let initial_prices = BTreeMap::from([("SPY".to_string(), 100.0)]);
        let daily_trades = vec![
            (
                "2024-01-03".to_string(),
                d("2024-01-03"),
                vec![Trade {
                    ticker: "SPY".to_string(),
                    side: TradeSide::Buy,
                    shares: 10.0,
                    dollar_amount: 1800.0,
                    price: 180.0,
                }],
            ),
            (
                "2024-06-03".to_string(),
                d("2024-06-03"),
                vec![Trade {
                    ticker: "SPY".to_string(),
                    side: TradeSide::Sell,
                    shares: 10.0,
                    dollar_amount: 1600.0,
                    price: 160.0,
                }],
            ),
        ];

        let report = realize_tax_lots(
            d("2022-01-03"),
            &initial_shares,
            &initial_prices,
            &daily_trades,
        );

        assert_eq!(report.daily_realized_gains.len(), 1);
        assert_eq!(report.daily_realized_gains[0].date, "2024-06-03");
        assert!((report.by_date["2024-06-03"].fifo.long_term - 600.0).abs() < 1e-6);
        assert!((report.by_date["2024-06-03"].hifo.short_term - (-200.0)).abs() < 1e-6);
        assert!(report.by_date["2024-01-03"].is_zero());
    }

    #[test]
    fn hifo_tie_breaks_equal_cost_lots_by_oldest_acquired_date_across_many_lots() {
        let mut hifo = TaxLedger::new(LotMethod::Hifo);
        let mut fifo = TaxLedger::new(LotMethod::Fifo);

        // Two equal-basis $150 lots: one long-term (2022-01-01) and one short-term (2024-01-01),
        // plus 2,000 lower-basis lots at $100..$120 to exercise O(log L) / O(1) scaling.
        let base_date = d("2022-01-01");
        hifo.record_buy(d("2024-01-01"), "SPY", 10.0, 150.0);
        hifo.record_buy(base_date, "SPY", 10.0, 150.0);
        fifo.record_buy(base_date, "SPY", 10.0, 150.0);
        fifo.record_buy(d("2024-01-01"), "SPY", 10.0, 150.0);

        for i in 0..2_000_i64 {
            let dt = base_date + chrono::Duration::days(i % 700);
            let px = 100.0 + ((i % 200) as f64) * 0.1;
            hifo.record_buy(dt, "SPY", 1.0, px);
            fifo.record_buy(dt, "SPY", 1.0, px);
        }

        // Selling 10 shares at $200 under HIFO must pick the oldest equal-cost $150 lot (long-term)
        // before the newer $150 lot (short-term): +$500 LT, $0 ST.
        let first_sell = hifo.record_sell(d("2024-06-01"), "SPY", 10.0, 200.0);
        assert!((first_sell.long_term - 500.0).abs() < 1e-6);
        assert!(first_sell.short_term.abs() < 1e-6);

        // Drain all remaining 2,010 shares cleanly in both ledgers; total FIFO and HIFO gains must match.
        let hifo_rest = hifo.record_sell(d("2024-06-01"), "SPY", 2_010.0, 200.0);
        let fifo_all = fifo.record_sell(d("2024-06-01"), "SPY", 2_020.0, 200.0);
        let hifo_total = first_sell.short_term
            + first_sell.long_term
            + hifo_rest.short_term
            + hifo_rest.long_term;
        let fifo_total = fifo_all.short_term + fifo_all.long_term;
        assert!((hifo_total - fifo_total).abs() < 1e-4);
    }

    #[test]
    fn compact_realized_gains_rolls_up_by_month_when_exceeding_cap_preserving_totals() {
        let start = d("2020-01-01");
        let entries: Vec<DailyRealizedGains> = (0..600_i64)
            .map(|i| DailyRealizedGains {
                date: (start + chrono::Duration::days(i))
                    .format("%Y-%m-%d")
                    .to_string(),
                fifo: RealizedGain {
                    short_term: 10.0,
                    long_term: 5.0,
                },
                hifo: RealizedGain {
                    short_term: 4.0,
                    long_term: 2.0,
                },
            })
            .collect();

        // Below cap: returned verbatim
        let small = compact_realized_gains(entries[..10].to_vec(), 500);
        assert_eq!(small.len(), 10);

        // Above cap: rolled up by YYYY-MM (~20 months for 600 days) with identical totals
        let compacted = compact_realized_gains(entries, 500);
        assert!(compacted.len() <= 21);
        let sum_fifo_st: f64 = compacted.iter().map(|g| g.fifo.short_term).sum();
        let sum_fifo_lt: f64 = compacted.iter().map(|g| g.fifo.long_term).sum();
        let sum_hifo_st: f64 = compacted.iter().map(|g| g.hifo.short_term).sum();
        let sum_hifo_lt: f64 = compacted.iter().map(|g| g.hifo.long_term).sum();
        assert!((sum_fifo_st - 6_000.0).abs() < 1e-6);
        assert!((sum_fifo_lt - 3_000.0).abs() < 1e-6);
        assert!((sum_hifo_st - 2_400.0).abs() < 1e-6);
        assert!((sum_hifo_lt - 1_200.0).abs() < 1e-6);
    }
}
