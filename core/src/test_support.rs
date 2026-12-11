//! Shared declarative test builders and multi-day market harnesses for `backtester-core`.
//!
//! Compiled only under `#[cfg(test)]`, keeping production binaries completely clean while
//! making financial domain tests read like short, self-documenting specifications.

use crate::models::{DailyBar, TrendRebalanceFreq};
use crate::portfolio::{
    Account, AllocationTarget, DayTradePlan, Portfolio, PortfolioSlice, RebalanceTrigger, Trade,
};
use crate::strategy::{
    CashFlowDirection, DcaFrequency, MarketContext, RebalanceCadence, Strategy, VolTargetMode,
    apply_strategies_recursive,
};
use chrono::{Datelike, NaiveDate};
use std::collections::BTreeMap;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

/// Polls a ready future to completion without requiring an async runtime crate.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = pin!(future);
    loop {
        if let Poll::Ready(output) = fut.as_mut().poll(&mut cx) {
            return output;
        }
    }
}

/// Builds daily bars from `(date, close)` pairs with `adj_close == close`.
pub(crate) fn make_bars(pairs: &[(&str, f64)]) -> Vec<DailyBar> {
    pairs
        .iter()
        .map(|(d, p)| DailyBar {
            date: (*d).to_string(),
            close: *p,
            adj_close: *p,
        })
        .collect()
}

/// Shorthand for a leaf ticker [`PortfolioSlice`].
pub fn ticker_slice(symbol: &str, weight: f64) -> PortfolioSlice {
    PortfolioSlice {
        target: AllocationTarget::Ticker {
            symbol: symbol.to_string(),
        },
        weight,
    }
}

/// Shorthand for a nested sub-portfolio [`PortfolioSlice`].
pub fn sub_slice(portfolio: Portfolio, weight: f64) -> PortfolioSlice {
    PortfolioSlice {
        target: AllocationTarget::Portfolio {
            portfolio: Box::new(portfolio),
        },
        weight,
    }
}

/// Fluent builder for constructing declarative [`Portfolio`] trees in tests.
pub struct PortfolioBuilder {
    name: String,
    slices: Vec<PortfolioSlice>,
    strategies: Vec<Strategy>,
}

/// Starts building a [`Portfolio`] with the given name.
pub fn portfolio(name: &str) -> PortfolioBuilder {
    PortfolioBuilder {
        name: name.to_string(),
        slices: Vec::new(),
        strategies: Vec::new(),
    }
}

impl PortfolioBuilder {
    pub fn ticker(mut self, symbol: &str, weight: f64) -> Self {
        self.slices.push(ticker_slice(symbol, weight));
        self
    }

    pub fn sub(mut self, child: Portfolio, weight: f64) -> Self {
        self.slices.push(sub_slice(child, weight));
        self
    }

    /// Adds an inline 100%-weight single-ticker sleeve carrying slice-level strategies.
    pub fn ticker_with_strategies(
        mut self,
        symbol: &str,
        weight: f64,
        strategies: Vec<Strategy>,
    ) -> Self {
        let sleeve = Portfolio {
            name: symbol.to_string(),
            slices: vec![ticker_slice(symbol, 100.0)],
            strategies,
        };
        self.slices.push(sub_slice(sleeve, weight));
        self
    }

    pub fn strategy(mut self, strategy: Strategy) -> Self {
        self.strategies.push(strategy);
        self
    }

    pub fn strategies(mut self, strategies: impl IntoIterator<Item = Strategy>) -> Self {
        self.strategies.extend(strategies);
        self
    }

    /// Validates and returns the normalized [`Portfolio`].
    pub fn build(self) -> Portfolio {
        Portfolio {
            name: self.name,
            slices: self.slices,
            strategies: self.strategies,
        }
        .validate()
        .expect("valid test portfolio")
    }

    /// Returns the raw, unvalidated [`Portfolio`] (useful for negative validation tests).
    pub fn build_raw(self) -> Portfolio {
        Portfolio {
            name: self.name,
            slices: self.slices,
            strategies: self.strategies,
        }
    }
}

/// Strategy preset helpers for concise, readable tests.
pub fn drift_band(threshold_pct: f64) -> Strategy {
    Strategy::DriftBandRebalance {
        name: format!("Drift Band ±{threshold_pct}%"),
        threshold_pct,
    }
    .validate()
    .expect("valid drift band")
}

pub fn calendar_rebalance(cadence: RebalanceCadence) -> Strategy {
    Strategy::TimeBasedRebalance {
        name: format!("Rebalance {cadence:?}"),
        schedule: crate::strategy::RebalanceSchedule::Calendar { cadence },
    }
    .validate()
    .expect("valid calendar rebalance")
}

pub fn dca_contribute(amount: f64, frequency: DcaFrequency) -> Strategy {
    Strategy::Dca {
        name: format!("DCA +${amount} {frequency:?}"),
        direction: CashFlowDirection::Contribute,
        amount,
        frequency,
    }
    .validate()
    .expect("valid dca contribute")
}

pub fn dca_withdraw(amount: f64, frequency: DcaFrequency) -> Strategy {
    Strategy::Dca {
        name: format!("DCA -${amount} {frequency:?}"),
        direction: CashFlowDirection::Withdraw,
        amount,
        frequency,
    }
    .validate()
    .expect("valid dca withdraw")
}

pub fn risk_parity(vol_lookback_days: usize, check_frequency: TrendRebalanceFreq) -> Strategy {
    Strategy::RiskParity {
        name: format!("Risk Parity {vol_lookback_days}d {check_frequency:?}"),
        vol_lookback_days,
        check_frequency,
    }
    .validate()
    .expect("valid risk parity")
}

pub fn trend_following(
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    check_frequency: TrendRebalanceFreq,
) -> Strategy {
    Strategy::TrendFollowing {
        name: format!("Trend {fast_lookback_days}/{slow_lookback_days}d {check_frequency:?}"),
        fast_lookback_days,
        slow_lookback_days,
        check_frequency,
        cash_ticker: None,
    }
    .validate()
    .expect("valid trend following")
}

pub fn vol_targeting(
    target_vol_pct: f64,
    vol_lookback_days: usize,
    target_mode: VolTargetMode,
    check_frequency: TrendRebalanceFreq,
) -> Strategy {
    Strategy::VolatilityTargeting {
        name: format!("Vol Target {target_vol_pct}% {vol_lookback_days}d"),
        target_vol_pct,
        vol_lookback_days,
        target_mode,
        check_frequency,
    }
    .validate()
    .expect("valid vol targeting")
}

/// Immutable snapshot of one simulated trading day produced by [`TestMarket::step_day`].
pub struct DayOutcome {
    pub date: String,
    pub prices: BTreeMap<String, f64>,
    pub planned: Account,
    pub after: Account,
    pub cash_flow: f64,
    pub triggers: Vec<RebalanceTrigger>,
    pub trades: Vec<Trade>,
}

/// Self-contained synthetic market series for running multi-day strategy & account tests.
pub struct TestMarket {
    pub dates: Vec<String>,
    pub series: BTreeMap<String, Vec<f64>>,
}

impl TestMarket {
    /// Generates `count` consecutive weekday ISO dates starting on or after `start_date`.
    pub fn weekdays(start_date: &str, count: usize) -> Self {
        let mut dates = Vec::with_capacity(count);
        let mut cur = NaiveDate::parse_from_str(start_date, "%Y-%m-%d").expect("valid start date");
        while dates.len() < count {
            if cur.weekday().num_days_from_monday() < 5 {
                dates.push(cur.format("%Y-%m-%d").to_string());
            }
            cur = cur.succ_opt().expect("next date");
        }
        Self {
            dates,
            series: BTreeMap::new(),
        }
    }

    pub fn with_prices(mut self, ticker: &str, prices: Vec<f64>) -> Self {
        assert_eq!(
            prices.len(),
            self.dates.len(),
            "price series length must match date count for {ticker}"
        );
        self.series.insert(ticker.to_string(), prices);
        self
    }

    pub fn prices_on(&self, day_index: usize) -> BTreeMap<String, f64> {
        self.series
            .iter()
            .map(|(k, v)| (k.clone(), v[day_index]))
            .collect()
    }

    pub fn init_account(&self, spec: &Portfolio, initial_capital: f64) -> Account {
        let p0 = self.prices_on(0);
        Account::from_portfolio(spec, initial_capital, &p0, &self.dates[0]).expect("init account")
    }

    /// Evaluates strategies for `day_index` without executing trades yet.
    pub fn plan_day(&self, account: Account, day_index: usize) -> (Account, DayTradePlan) {
        let slice_map: BTreeMap<String, &[f64]> = self
            .series
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let ctx = MarketContext {
            day_index,
            sim_start_index: 0,
            dates: &self.dates,
            prices_by_ticker: &slice_map,
            valuation_prices_by_ticker: &slice_map,
        };
        apply_strategies_recursive(account, &ctx)
    }

    /// Evaluates strategies, executes the [`DayTradePlan`], and computes netted [`Trade`]s for one day.
    pub fn step_day(&self, account: Account, day_index: usize) -> DayOutcome {
        let date = self.dates[day_index].clone();
        let prices = self.prices_on(day_index);
        let (planned, plan) = self.plan_day(account, day_index);
        let cash_flow = plan.cash_flow();
        let triggers = plan.rebalance_triggers();
        let after = if plan.needs_rebalance() {
            plan.execute(&planned, &prices, &date)
                .expect("execute plan")
        } else {
            planned.clone()
        };
        let trades = Account::diff_trades(&planned, &after, &prices, &date).expect("diff trades");
        DayOutcome {
            date,
            prices,
            planned,
            after,
            cash_flow,
            triggers,
            trades,
        }
    }
}
