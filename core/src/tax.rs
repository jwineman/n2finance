//! Pure post-pass FIFO and HIFO realized capital gains calculation.
//!
//! Kept strictly orthogonal to the daily simulation loop: [`realize_tax_lots`] takes opening
//! positions and the chronological trade log emitted by a backtest run and returns a [`TaxReport`]
//! with both FIFO and HIFO short-term (`<= 365` days) and long-term (`> 365` days) realized gains.

use crate::portfolio::{
    DOLLAR_EPSILON, REPORTABLE_DOLLAR_EPSILON, SHARE_EPSILON, Trade, TradeSide,
};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Holding period threshold in calendar days for U.S. long-term capital gains (`> 365` days).
const LONG_TERM_MIN_DAYS: i64 = 366;
/// Calendar month when prior-year U.S. federal taxes settle (April).
const TAX_SETTLEMENT_MONTH: u32 = 4;
/// Calendar day of month when prior-year U.S. federal taxes settle (the 15th, or next trading day).
const TAX_SETTLEMENT_DAY: u32 = 15;

/// Tax-lot selection ordering when selling shares.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LotMethod {
    /// First-In, First-Out: sells the oldest lots first.
    #[default]
    Fifo,
    /// Highest-In, First-Out: sells the highest cost-basis lots first to minimize realized gain.
    Hifo,
}

/// Realized short-term and long-term capital gains (or losses, if negative) in dollars.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct RealizedGain {
    pub short_term: f64,
    pub long_term: f64,
}

impl RealizedGain {
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.short_term.abs() < DOLLAR_EPSILON && self.long_term.abs() < DOLLAR_EPSILON
    }

    pub fn add_assign(&mut self, other: Self) {
        self.short_term += other.short_term;
        self.long_term += other.long_term;
    }
}

/// Paired FIFO and HIFO realized gains for a single date or rebalance event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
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
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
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

    let mut daily_realized_gains: Vec<DailyRealizedGains> = Vec::new();
    let mut by_date: BTreeMap<String, TaxLotRealization> = BTreeMap::new();

    for (date_str, step_date, trades) in daily_trades {
        if trades.is_empty() {
            continue;
        }
        let realized = ledger.apply_trades(*step_date, trades);
        if !realized.is_zero() {
            if let Some(last) = daily_realized_gains.last_mut()
                && last.date == *date_str
            {
                last.fifo.add_assign(realized.fifo);
                last.hifo.add_assign(realized.hifo);
            } else {
                daily_realized_gains.push(DailyRealizedGains {
                    date: date_str.clone(),
                    fifo: realized.fifo,
                    hifo: realized.hifo,
                });
            }
        }
        let entry = by_date.entry(date_str.clone()).or_default();
        entry.fifo.add_assign(realized.fifo);
        entry.hifo.add_assign(realized.hifo);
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
        if !shares.is_finite() || shares <= SHARE_EPSILON || !price.is_finite() || price <= 0.0 {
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
        lot.shares <= SHARE_EPSILON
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
                self.record_buy(start_date, ticker, shares, price);
            }
        }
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
            || shares <= SHARE_EPSILON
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
                while remaining > SHARE_EPSILON {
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
                while remaining > SHARE_EPSILON {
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
        self.fifo
            .record_initial_positions(start_date, leaf_shares, prices);
        self.hifo
            .record_initial_positions(start_date, leaf_shares, prices);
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

/// Configuration extracted from a root [`crate::strategy::Strategy::TaxDrag`] rule.
#[derive(Debug, Clone, PartialEq)]
pub struct TaxDragConfig {
    pub name: String,
    pub lot_method: LotMethod,
    pub short_term_rate_pct: f64,
    pub long_term_rate_pct: f64,
    pub dividend_rate_pct: f64,
}

/// Itemized tax owed for settled prior calendar year(s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnnualTaxBill {
    pub short_term_tax: f64,
    pub long_term_tax: f64,
    pub dividend_tax: f64,
    pub total_tax: f64,
}

/// Cumulative after-tax settlement metrics emitted when [`crate::strategy::Strategy::TaxDrag`] is active.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct TaxDragSummary {
    pub total_tax_paid: f64,
    pub short_term_tax_paid: f64,
    pub long_term_tax_paid: f64,
    pub dividend_tax_paid: f64,
    pub tax_payments: usize,
    pub remaining_st_loss_carryforward: f64,
    pub remaining_lt_loss_carryforward: f64,
}

#[derive(Debug, Clone, Copy, Default)]
struct YearTaxAccrual {
    realized_st: f64,
    realized_lt: f64,
    dividends_cash: f64,
}

/// Live in-loop tax ledger that tracks realized ST/LT capital gains, cash dividends, and
/// IRS-style cross-netted loss carryforwards so annual taxes can be deducted from the portfolio
/// on the first trading day on or after April 15 of the following calendar year.
#[derive(Debug, Clone)]
pub struct AnnualTaxTracker {
    config: TaxDragConfig,
    ledger: TaxLedger,
    accruals_by_year: BTreeMap<i32, YearTaxAccrual>,
    settled_years: BTreeSet<i32>,
    st_loss_carryforward: f64,
    lt_loss_carryforward: f64,
    total_tax_paid: f64,
    short_term_tax_paid: f64,
    long_term_tax_paid: f64,
    dividend_tax_paid: f64,
    tax_payments: usize,
}

impl AnnualTaxTracker {
    /// Initializes a live tax tracker with day-0 opening positions as initial cost-basis lots.
    #[must_use]
    pub fn new(
        config: TaxDragConfig,
        start_date: NaiveDate,
        initial_leaf_shares: &BTreeMap<String, f64>,
        initial_prices: &BTreeMap<String, f64>,
    ) -> Self {
        let mut ledger = TaxLedger::new(config.lot_method);
        ledger.record_initial_positions(start_date, initial_leaf_shares, initial_prices);
        Self {
            config,
            ledger,
            accruals_by_year: BTreeMap::new(),
            settled_years: BTreeSet::new(),
            st_loss_carryforward: 0.0,
            lt_loss_carryforward: 0.0,
            total_tax_paid: 0.0,
            short_term_tax_paid: 0.0,
            long_term_tax_paid: 0.0,
            dividend_tax_paid: 0.0,
            tax_payments: 0,
        }
    }

    /// Returns the human-readable strategy name attached to this tax drag tracker.
    #[must_use]
    pub fn strategy_name(&self) -> &str {
        &self.config.name
    }

    /// Feeds executed trades on `date` into the lot ledger and accrues realized ST/LT gains
    /// into `date.year()`.
    pub fn record_trades(&mut self, date: NaiveDate, trades: &[Trade]) {
        if trades.is_empty() {
            return;
        }
        let realized = self.ledger.apply_trades(date, trades);
        let entry = self.accruals_by_year.entry(date.year()).or_default();
        entry.realized_st += realized.short_term;
        entry.realized_lt += realized.long_term;
    }

    /// Records gross cash dividends distributed on `date` into `date.year()`.
    pub fn record_dividends(&mut self, date: NaiveDate, gross_dividends_cash: f64) {
        if !gross_dividends_cash.is_finite() || gross_dividends_cash <= DOLLAR_EPSILON {
            return;
        }
        let entry = self.accruals_by_year.entry(date.year()).or_default();
        entry.dividends_cash += gross_dividends_cash;
    }

    /// Settles all unsettled completed prior calendar years whose tax due date
    /// (`(year + 1)-04-15`) has arrived on or before `date`.
    ///
    /// Returns `Some(AnnualTaxBill)` when net tax owed exceeds [`REPORTABLE_DOLLAR_EPSILON`], or
    /// `None` when no prior year is due or losses fully shelter realized gains (with zero taxable
    /// dividends).
    #[must_use]
    pub fn settle_due_tax(&mut self, date: NaiveDate) -> Option<AnnualTaxBill> {
        let due_years: Vec<i32> = self
            .accruals_by_year
            .keys()
            .copied()
            .filter(|&tax_year| {
                !self.settled_years.contains(&tax_year)
                    && NaiveDate::from_ymd_opt(
                        tax_year + 1,
                        TAX_SETTLEMENT_MONTH,
                        TAX_SETTLEMENT_DAY,
                    )
                    .is_some_and(|due_date| date >= due_date)
            })
            .collect();

        if due_years.is_empty() {
            return None;
        }

        let mut combined_st_tax = 0.0;
        let mut combined_lt_tax = 0.0;
        let mut combined_div_tax = 0.0;

        for tax_year in due_years {
            self.settled_years.insert(tax_year);
            let accrual = self.accruals_by_year.remove(&tax_year).unwrap_or_default();

            let mut net_st = accrual.realized_st + self.st_loss_carryforward;
            let mut net_lt = accrual.realized_lt + self.lt_loss_carryforward;

            // IRS Schedule D cross-netting: losses in one bucket offset gains in the other
            // dollar-for-dollar before applying ST/LT tax rates.
            if net_st > 0.0 && net_lt < 0.0 {
                let offset = net_st.min(-net_lt);
                net_st -= offset;
                net_lt += offset;
            } else if net_lt > 0.0 && net_st < 0.0 {
                let offset = net_lt.min(-net_st);
                net_lt -= offset;
                net_st += offset;
            }

            self.st_loss_carryforward = if net_st < -DOLLAR_EPSILON {
                net_st
            } else {
                0.0
            };
            self.lt_loss_carryforward = if net_lt < -DOLLAR_EPSILON {
                net_lt
            } else {
                0.0
            };

            combined_st_tax += net_st.max(0.0) * (self.config.short_term_rate_pct / 100.0);
            combined_lt_tax += net_lt.max(0.0) * (self.config.long_term_rate_pct / 100.0);
            combined_div_tax +=
                accrual.dividends_cash.max(0.0) * (self.config.dividend_rate_pct / 100.0);
        }

        let total_tax = combined_st_tax + combined_lt_tax + combined_div_tax;
        if total_tax <= REPORTABLE_DOLLAR_EPSILON {
            return None;
        }

        Some(AnnualTaxBill {
            short_term_tax: combined_st_tax,
            long_term_tax: combined_lt_tax,
            dividend_tax: combined_div_tax,
            total_tax,
        })
    }

    /// Records the actual dollar amount paid from the portfolio toward `bill` (scaled
    /// proportionally if remaining portfolio equity was smaller than `bill.total_tax`).
    pub fn record_paid(&mut self, bill: &AnnualTaxBill, actual_paid: f64) {
        if !actual_paid.is_finite() || actual_paid <= REPORTABLE_DOLLAR_EPSILON {
            return;
        }
        let scale = if bill.total_tax > DOLLAR_EPSILON {
            (actual_paid / bill.total_tax).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.total_tax_paid += actual_paid;
        self.short_term_tax_paid += bill.short_term_tax * scale;
        self.long_term_tax_paid += bill.long_term_tax * scale;
        self.dividend_tax_paid += bill.dividend_tax * scale;
        self.tax_payments += 1;
    }

    /// Returns a snapshot of cumulative taxes paid and any unused capital loss carryforwards.
    #[must_use]
    pub fn summary(&self) -> TaxDragSummary {
        TaxDragSummary {
            total_tax_paid: self.total_tax_paid,
            short_term_tax_paid: self.short_term_tax_paid,
            long_term_tax_paid: self.long_term_tax_paid,
            dividend_tax_paid: self.dividend_tax_paid,
            tax_payments: self.tax_payments,
            remaining_st_loss_carryforward: self.st_loss_carryforward,
            remaining_lt_loss_carryforward: self.lt_loss_carryforward,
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

    #[test]
    fn annual_tax_tracker_settles_prior_year_on_first_trading_day_on_or_after_april_15() {
        let mut tracker = AnnualTaxTracker::new(
            TaxDragConfig {
                name: "Tax Drag (FIFO 32/15/15%)".to_string(),
                lot_method: LotMethod::Fifo,
                short_term_rate_pct: 32.0,
                long_term_rate_pct: 15.0,
                dividend_rate_pct: 15.0,
            },
            d("2023-01-03"),
            &BTreeMap::from([("SPY".to_string(), 10.0)]),
            &BTreeMap::from([("SPY".to_string(), 100.0)]),
        );

        // Realize +$500 ST gain and $200 cash dividends during 2023
        tracker.record_trades(
            d("2023-06-01"),
            &[Trade {
                ticker: "SPY".to_string(),
                side: TradeSide::Sell,
                shares: 10.0,
                dollar_amount: 1_500.0,
                price: 150.0,
            }],
        );
        tracker.record_dividends(d("2023-09-15"), 200.0);

        // Before April 15, 2024: nothing due yet
        assert!(tracker.settle_due_tax(d("2024-04-12")).is_none());

        // On April 15, 2024: $500 * 32% = $160 ST + $200 * 15% = $30 Div -> $190 total
        let bill = tracker
            .settle_due_tax(d("2024-04-15"))
            .expect("2023 tax should settle on 2024-04-15");
        assert!((bill.short_term_tax - 160.0).abs() < 1e-6);
        assert!(bill.long_term_tax.abs() < 1e-6);
        assert!((bill.dividend_tax - 30.0).abs() < 1e-6);
        assert!((bill.total_tax - 190.0).abs() < 1e-6);

        // Must not double-settle on the next trading day
        assert!(tracker.settle_due_tax(d("2024-04-16")).is_none());
    }

    #[test]
    fn annual_tax_tracker_cross_nets_st_and_lt_and_carries_forward_net_losses() {
        let mut tracker = AnnualTaxTracker::new(
            TaxDragConfig {
                name: "Tax Drag (FIFO 32/15/15%)".to_string(),
                lot_method: LotMethod::Fifo,
                short_term_rate_pct: 32.0,
                long_term_rate_pct: 15.0,
                dividend_rate_pct: 15.0,
            },
            d("2022-01-03"),
            &BTreeMap::from([("AAA".to_string(), 10.0), ("BBB".to_string(), 10.0)]),
            &BTreeMap::from([("AAA".to_string(), 200.0), ("BBB".to_string(), 100.0)]),
        );

        // 2022: realize -$1,000 ST loss on AAA (bought $200, sold $100)
        tracker.record_trades(
            d("2022-06-01"),
            &[Trade {
                ticker: "AAA".to_string(),
                side: TradeSide::Sell,
                shares: 10.0,
                dollar_amount: 1_000.0,
                price: 100.0,
            }],
        );
        // Settle 2022 on 2023-04-17 (first weekday after Apr 15, 2023 Saturday): $0 tax, -$1,000 ST carryforward
        assert!(tracker.settle_due_tax(d("2023-04-17")).is_none());
        assert!((tracker.summary().remaining_st_loss_carryforward - (-1_000.0)).abs() < 1e-6);

        // 2023: realize +$600 LT gain on BBB (bought 2022-01-03 at $100, sold 2023-06-01 at $160)
        tracker.record_trades(
            d("2023-06-01"),
            &[Trade {
                ticker: "BBB".to_string(),
                side: TradeSide::Sell,
                shares: 10.0,
                dollar_amount: 1_600.0,
                price: 160.0,
            }],
        );
        // Settle 2023 on 2024-04-15: +$600 LT offset by -$1,000 ST carryforward -> $0 tax, -$400 ST left
        assert!(tracker.settle_due_tax(d("2024-04-15")).is_none());
        assert!((tracker.summary().remaining_st_loss_carryforward - (-400.0)).abs() < 1e-6);

        // 2024: buy & sell AAA within 30 days for +$1,000 ST gain -> $600 net taxable ST after -$400 carryforward
        tracker.record_trades(
            d("2024-05-01"),
            &[Trade {
                ticker: "AAA".to_string(),
                side: TradeSide::Buy,
                shares: 10.0,
                dollar_amount: 1_000.0,
                price: 100.0,
            }],
        );
        tracker.record_trades(
            d("2024-06-01"),
            &[Trade {
                ticker: "AAA".to_string(),
                side: TradeSide::Sell,
                shares: 10.0,
                dollar_amount: 2_000.0,
                price: 200.0,
            }],
        );
        let bill = tracker
            .settle_due_tax(d("2025-04-15"))
            .expect("2024 net taxable gain should trigger tax bill");
        assert!((bill.short_term_tax - 192.0).abs() < 1e-6);
        assert!((bill.total_tax - 192.0).abs() < 1e-6);
        assert!(tracker.summary().remaining_st_loss_carryforward.abs() < 1e-6);
    }
}
