//! Runtime [`Account`] and [`Holding`] execution methods: valuation, cash/margin accrual,
//! dividend routing, pro-rata tax settlement, trade diffing, and plan execution.

use super::{
    Account, Action, AllocationTarget, DOLLAR_EPSILON, DayTradePlan, Holding, Portfolio, Position,
    REPORTABLE_DOLLAR_EPSILON, SHARE_EPSILON, Trade, TradeSide, ZERO_DENOMINATOR_EPSILON,
};
use crate::error::BacktestError;
use crate::price_table::{PriceLookup, PriceTable, TickerId};
use crate::strategy::{BorrowRate, DividendPolicy, partition_strategies, water_fill_slice_deltas};
use std::collections::{BTreeMap, BTreeSet};

fn lookup_price<P: PriceLookup>(
    prices: &P,
    id: Option<TickerId>,
    ticker: &str,
    date: &str,
) -> Result<f64, BacktestError> {
    prices
        .price_for(id, ticker)
        .ok_or_else(|| BacktestError::MissingPrice {
            ticker: ticker.to_string(),
            date: date.to_string(),
        })
}

impl Account {
    /// Initializes a live recursive [`Account`] tree from a validated [`Portfolio`] at inception
    /// prices (interning leaf [`TickerId`]s when constructed against a [`PriceTable`]).
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf ticker price is missing.
    pub fn from_portfolio<P: PriceLookup>(
        spec: &Portfolio,
        initial_capital: f64,
        prices: &P,
        date: &str,
    ) -> Result<Self, BacktestError> {
        Self::from_portfolio_inner(spec, initial_capital, prices, None, date)
    }

    /// Initializes a live recursive [`Account`] tree with every leaf and trend cash-parking ticker
    /// pre-interned to its [`TickerId`] in `table` for zero-allocation `O(1)` hot-loop lookups.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf ticker price is missing.
    pub fn from_portfolio_indexed(
        spec: &Portfolio,
        initial_capital: f64,
        table: &PriceTable,
        day_index: usize,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let day_prices = table.day_valuation(day_index);
        Self::from_portfolio_inner(spec, initial_capital, &day_prices, Some(table), date)
    }

    fn from_portfolio_inner<P: PriceLookup>(
        spec: &Portfolio,
        initial_capital: f64,
        prices: &P,
        table: Option<&PriceTable>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let mut holdings = Vec::with_capacity(spec.slices.len());
        for slice in &spec.slices {
            let target_weight = slice.weight / 100.0;
            let slice_capital = initial_capital * target_weight;
            let position = match &slice.target {
                AllocationTarget::Ticker { symbol } => {
                    let id = table.and_then(|t| t.id(symbol));
                    let price = lookup_price(prices, id, symbol, date)?;
                    Position::Leaf {
                        id,
                        ticker: symbol.clone(),
                        shares: slice_capital / price,
                    }
                }
                AllocationTarget::Portfolio { portfolio } => Position::SubAccount(Box::new(
                    Self::from_portfolio_inner(portfolio, slice_capital, prices, table, date)?,
                )),
            };
            holdings.push(Holding {
                base_target_weight: target_weight,
                exposure_scale: 1.0,
                active_target_weight: target_weight,
                position,
            });
        }

        let (policies, strategies) = partition_strategies(&spec.strategies, table);

        Ok(Self {
            name: spec.name.clone(),
            cash: 0.0,
            cash_target_weight: 0.0,
            policies,
            strategies,
            holdings,
        })
    }

    /// Computes total market value (holdings + cash) recursively.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn total_value<P: PriceLookup>(
        &self,
        prices: &P,
        date: &str,
    ) -> Result<f64, BacktestError> {
        let mut total = self.cash;
        for holding in &self.holdings {
            total += holding.value(prices, date)?;
        }
        Ok(total)
    }

    /// Returns aggregated share counts per leaf ticker across this portfolio and all sub-portfolios.
    #[must_use]
    pub fn leaf_shares(&self) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        self.accumulate_leaf_shares(&mut out);
        out
    }

    fn accumulate_leaf_shares(&self, out: &mut BTreeMap<String, f64>) {
        for holding in &self.holdings {
            match &holding.position {
                Position::Leaf { ticker, shares, .. } => {
                    *out.entry(ticker.clone()).or_insert(0.0) += *shares;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_leaf_shares(out);
                }
            }
        }
    }

    /// Returns dollar value per leaf ticker (including non-zero cash) across the portfolio tree.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn leaf_values<P: PriceLookup>(
        &self,
        prices: &P,
        date: &str,
    ) -> Result<BTreeMap<String, f64>, BacktestError> {
        let mut out = BTreeMap::new();
        self.accumulate_leaf_values(prices, date, &mut out)?;
        Ok(out)
    }

    fn accumulate_leaf_values<P: PriceLookup>(
        &self,
        prices: &P,
        date: &str,
        out: &mut BTreeMap<String, f64>,
    ) -> Result<(), BacktestError> {
        if self.cash.abs() > REPORTABLE_DOLLAR_EPSILON {
            *out.entry("CASH".to_string()).or_insert(0.0) += self.cash;
        }
        for holding in &self.holdings {
            match &holding.position {
                Position::Leaf { id, ticker, shares } => {
                    let price = lookup_price(prices, *id, ticker, date)?;
                    *out.entry(ticker.clone()).or_insert(0.0) += shares * price;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_leaf_values(prices, date, out)?;
                }
            }
        }
        Ok(())
    }

    /// Returns total cash across this portfolio and all nested sub-portfolios
    /// (negative when levered on margin).
    #[must_use]
    pub fn total_cash(&self) -> f64 {
        let mut cash = self.cash;
        for holding in &self.holdings {
            if let Position::SubAccount(sub) = &holding.position {
                cash += sub.total_cash();
            }
        }
        cash
    }

    /// Computes rolled-up percentage weights (`0..=100`) per unique leaf ticker across the tree
    /// (including `"CASH"` when its absolute share of equity is at least `0.05%`).
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn leaf_weights_pct<P: PriceLookup>(
        &self,
        prices: &P,
        date: &str,
    ) -> Result<BTreeMap<String, f64>, BacktestError> {
        let total = self.total_value(prices, date)?;
        let values = self.leaf_values(prices, date)?;
        if total <= ZERO_DENOMINATOR_EPSILON {
            return Ok(BTreeMap::new());
        }
        let mut pcts: BTreeMap<String, f64> = values
            .into_iter()
            .filter(|(k, _)| k != "CASH")
            .map(|(k, v)| (k, (v / total) * 100.0))
            .collect();
        let cash_pct = (self.total_cash() / total) * 100.0;
        if cash_pct.abs() >= 0.05 {
            pcts.insert("CASH".to_string(), cash_pct);
        }
        Ok(pcts)
    }

    /// Total invested market value as a percentage of total portfolio equity
    /// (`0.0` = all cash, `100.0` = unlevered full investment, `> 100.0` = margin leverage).
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf ticker price is missing.
    pub fn gross_exposure_pct<P: PriceLookup>(
        &self,
        prices: &P,
        date: &str,
    ) -> Result<f64, BacktestError> {
        let total = self.total_value(prices, date)?;
        if total <= ZERO_DENOMINATOR_EPSILON {
            return Ok(0.0);
        }
        let invested = (total - self.total_cash()).max(0.0);
        Ok((invested / total) * 100.0)
    }

    /// Computes equal-weighted portfolio-wide trend breadth (`0.0..=1.0`) and per-leaf-ticker
    /// effective trend exposure (`0.0..=1.0`) by propagating `exposure_scale` down the tree.
    #[must_use]
    pub fn trend_exposure_summary(&self) -> (f64, BTreeMap<String, f64>) {
        let mut by_ticker: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        self.accumulate_trend_exposure(1.0, 1.0, &mut by_ticker);

        let mut per_ticker = BTreeMap::new();
        let mut breadth_sum = 0.0;

        for (ticker, (w_sum, w_exp_sum)) in by_ticker {
            if w_sum > ZERO_DENOMINATOR_EPSILON {
                let avg = (w_exp_sum / w_sum).clamp(0.0, 1.0);
                let rounded = (avg * 10_000.0).round() / 10_000.0;
                per_ticker.insert(ticker, rounded);
                breadth_sum += avg;
            }
        }

        let portfolio_exposure = if per_ticker.is_empty() {
            1.0
        } else {
            (breadth_sum / (per_ticker.len() as f64)).clamp(0.0, 1.0)
        };
        (
            (portfolio_exposure * 10_000.0).round() / 10_000.0,
            per_ticker,
        )
    }

    fn accumulate_trend_exposure(
        &self,
        parent_weight: f64,
        parent_scale: f64,
        out: &mut BTreeMap<String, (f64, f64)>,
    ) {
        for holding in &self.holdings {
            let eff_weight = parent_weight * holding.base_target_weight;
            let eff_scale = (parent_scale * holding.exposure_scale).clamp(0.0, 1.0);
            match &holding.position {
                Position::Leaf { ticker, .. } => {
                    let entry = out.entry(ticker.clone()).or_insert((0.0, 0.0));
                    entry.0 += eff_weight;
                    entry.1 += eff_weight * eff_scale;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_trend_exposure(eff_weight, eff_scale, out);
                }
            }
        }
    }

    /// Returns a new [`Account`] with daily risk-free return accrued on positive cash balances
    /// and margin financing cost (from `self.policies.margin.borrow_rate`, or `^IRX + 0%` for
    /// legacy unconfigured margin) accrued on negative cash balances across the tree.
    #[must_use]
    pub fn accrue_cash(self, daily_rf_rate: f64) -> Self {
        let default_legacy_borrow = BorrowRate::RiskFreePlusSpread { spread_pct: 0.0 };
        self.accrue_cash_with_borrow(daily_rf_rate, default_legacy_borrow)
    }

    fn accrue_cash_with_borrow(self, daily_rf_rate: f64, inherited_borrow: BorrowRate) -> Self {
        let effective_borrow = self.policies.margin.borrow_rate.unwrap_or(inherited_borrow);
        let cash = if self.cash > DOLLAR_EPSILON {
            self.cash * (1.0 + daily_rf_rate)
        } else if self.cash < -DOLLAR_EPSILON {
            let daily_borrow = effective_borrow.daily_rate(daily_rf_rate);
            self.cash * (1.0 + daily_borrow)
        } else {
            self.cash
        };
        let holdings = self
            .holdings
            .into_iter()
            .map(|h| Holding {
                position: match h.position {
                    Position::SubAccount(sub) => Position::SubAccount(Box::new(
                        sub.accrue_cash_with_borrow(daily_rf_rate, effective_borrow),
                    )),
                    leaf @ Position::Leaf { .. } => leaf,
                },
                ..h
            })
            .collect();
        Self {
            cash,
            holdings,
            ..self
        }
    }

    /// Returns a new [`Account`] with all cash, margin debt, and share holdings across the tree
    /// zeroed out after a margin wipeout (`equity <= $0`).
    #[must_use]
    pub fn liquidate_to_zero(self) -> Self {
        let holdings = self
            .holdings
            .into_iter()
            .map(|h| Holding {
                active_target_weight: 0.0,
                position: match h.position {
                    Position::Leaf { id, ticker, .. } => Position::Leaf {
                        id,
                        ticker,
                        shares: 0.0,
                    },
                    Position::SubAccount(sub) => {
                        Position::SubAccount(Box::new(sub.liquidate_to_zero()))
                    }
                },
                ..h
            })
            .collect();
        Self {
            cash: 0.0,
            cash_target_weight: 1.0,
            holdings,
            ..self
        }
    }

    /// Processes ex-dividend cash payouts across the account tree, returning `(next_account,
    /// gross_dividends_cash)` where `gross_dividends_cash` is the total dollar dividends paid
    /// across both DRIP and Water-Fill leaves for taxable income accounting.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn apply_dividends_with_total<P: PriceLookup>(
        self,
        ex_div_prices: &P,
        day_div_yields: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(Self, f64), BacktestError> {
        if day_div_yields.is_empty() {
            return Ok((self, 0.0));
        }
        let (mut next, pooled_cash, gross_dividends) = self.route_dividends(
            DividendPolicy::default(),
            ex_div_prices,
            day_div_yields,
            date,
        )?;
        if pooled_cash > DOLLAR_EPSILON {
            next = next.water_fill_cash(pooled_cash, ex_div_prices, date)?;
        }
        Ok((next, gross_dividends))
    }

    fn route_dividends<P: PriceLookup>(
        self,
        inherited_policy: DividendPolicy,
        ex_div_prices: &P,
        day_div_yields: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(Self, f64, f64), BacktestError> {
        let own_policy = self.policies.dividend;
        let effective_policy = own_policy.unwrap_or(inherited_policy);
        let mut pooled_cash = 0.0;
        let mut gross_dividends = 0.0;
        let mut next_holdings = Vec::with_capacity(self.holdings.len());

        for holding in self.holdings {
            match holding.position {
                Position::Leaf {
                    id,
                    ticker,
                    mut shares,
                } => {
                    if shares > SHARE_EPSILON
                        && let Some(&y) = day_div_yields.get(&ticker)
                        && y > 0.0
                        && y < 1.0
                    {
                        let price = lookup_price(ex_div_prices, id, &ticker, date)?;
                        let cash_div = shares * price * (y / (1.0 - y));
                        gross_dividends += cash_div;
                        match effective_policy {
                            DividendPolicy::Drip => shares += cash_div / price,
                            DividendPolicy::WaterFill => pooled_cash += cash_div,
                        }
                    }
                    next_holdings.push(Holding {
                        position: Position::Leaf { id, ticker, shares },
                        ..holding
                    });
                }
                Position::SubAccount(sub) => {
                    let (next_sub, child_pool, child_gross) =
                        sub.route_dividends(effective_policy, ex_div_prices, day_div_yields, date)?;
                    pooled_cash += child_pool;
                    gross_dividends += child_gross;
                    next_holdings.push(Holding {
                        position: Position::SubAccount(Box::new(next_sub)),
                        ..holding
                    });
                }
            }
        }

        let mut next = Self {
            holdings: next_holdings,
            ..self
        };
        if own_policy == Some(DividendPolicy::WaterFill)
            && inherited_policy == DividendPolicy::Drip
            && pooled_cash > DOLLAR_EPSILON
        {
            next = next.water_fill_cash(pooled_cash, ex_div_prices, date)?;
            pooled_cash = 0.0;
        }

        Ok((next, pooled_cash, gross_dividends))
    }

    /// Deducts `tax_amount` dollars from the portfolio (capped at positive net equity):
    /// spends positive cash at each node first, then sells remaining positive holdings pro-rata
    /// by current market value so sleeve weights stay intact without triggering a rebalance.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn pay_tax<P: PriceLookup>(
        self,
        tax_amount: f64,
        prices: &P,
        date: &str,
    ) -> Result<Self, BacktestError> {
        if !tax_amount.is_finite() || tax_amount <= DOLLAR_EPSILON {
            return Ok(self);
        }
        let total_val = self.total_value(prices, date)?;
        if total_val <= DOLLAR_EPSILON {
            return Ok(self);
        }
        let effective_tax = tax_amount.min(total_val);
        let cash_used = self.cash.max(0.0).min(effective_tax);
        let next_cash = self.cash - cash_used;
        let remaining = (effective_tax - cash_used).max(0.0);
        if remaining <= DOLLAR_EPSILON {
            return Ok(Self {
                cash: next_cash,
                ..self
            });
        }

        let mut slice_vals = Vec::with_capacity(self.holdings.len());
        let mut positive_holdings_total = 0.0;
        for holding in &self.holdings {
            let val = holding.value(prices, date)?.max(0.0);
            positive_holdings_total += val;
            slice_vals.push(val);
        }
        if positive_holdings_total <= DOLLAR_EPSILON {
            return Ok(Self {
                cash: next_cash,
                ..self
            });
        }

        let mut next_holdings = Vec::with_capacity(self.holdings.len());
        for (holding, val) in self.holdings.into_iter().zip(slice_vals) {
            if val <= DOLLAR_EPSILON {
                next_holdings.push(holding);
                continue;
            }
            let slice_tax = (remaining * (val / positive_holdings_total)).min(val);
            let next_pos = match holding.position {
                Position::Leaf { id, ticker, shares } => {
                    let sell_fraction = (slice_tax / val).clamp(0.0, 1.0);
                    Position::Leaf {
                        id,
                        ticker,
                        shares: (shares * (1.0 - sell_fraction)).max(0.0),
                    }
                }
                Position::SubAccount(sub) => {
                    Position::SubAccount(Box::new(sub.pay_tax(slice_tax, prices, date)?))
                }
            };
            next_holdings.push(Holding {
                position: next_pos,
                ..holding
            });
        }

        Ok(Self {
            cash: next_cash,
            holdings: next_holdings,
            ..self
        })
    }

    fn water_fill_cash<P: PriceLookup>(
        self,
        cash_amount: f64,
        prices: &P,
        date: &str,
    ) -> Result<Self, BacktestError> {
        if !cash_amount.is_finite() || cash_amount <= DOLLAR_EPSILON {
            return Ok(self);
        }

        let mut slice_values = Vec::with_capacity(self.holdings.len());
        let mut active_weights = Vec::with_capacity(self.holdings.len());
        for holding in &self.holdings {
            slice_values.push(holding.value(prices, date)?);
            active_weights.push(holding.active_target_weight.max(0.0));
        }

        let deltas = water_fill_slice_deltas(&slice_values, &active_weights, cash_amount);
        let mut deployed = 0.0;
        let mut next_holdings = Vec::with_capacity(self.holdings.len());

        for (holding, delta) in self.holdings.into_iter().zip(deltas) {
            if delta <= DOLLAR_EPSILON {
                next_holdings.push(holding);
                continue;
            }
            match holding.position {
                Position::Leaf { id, ticker, shares } => {
                    let price = lookup_price(prices, id, &ticker, date)?;
                    deployed += delta;
                    next_holdings.push(Holding {
                        position: Position::Leaf {
                            id,
                            ticker,
                            shares: shares + delta / price,
                        },
                        ..holding
                    });
                }
                Position::SubAccount(sub) => {
                    let next_sub = sub.water_fill_cash(delta, prices, date)?;
                    deployed += delta;
                    next_holdings.push(Holding {
                        position: Position::SubAccount(Box::new(next_sub)),
                        ..holding
                    });
                }
            }
        }

        let leftover = (cash_amount - deployed).max(0.0);
        Ok(Self {
            cash: self.cash + leftover,
            holdings: next_holdings,
            ..self
        })
    }

    /// Returns the fraction (`0.0..=1.0`) of base risky allocation currently invested across
    /// this portfolio tree (excluding cash and zero-base synthetic cash-parking slices).
    #[must_use]
    pub(crate) fn effective_exposure(&self) -> f64 {
        let mut base_sum = 0.0;
        let mut active_sum = 0.0;
        for holding in &self.holdings {
            if holding.base_target_weight <= 0.0 {
                continue;
            }
            base_sum += holding.base_target_weight;
            let child_exp = match &holding.position {
                Position::Leaf { .. } => holding.exposure_scale.clamp(0.0, 1.0),
                Position::SubAccount(sub) => {
                    (holding.exposure_scale * sub.effective_exposure()).clamp(0.0, 1.0)
                }
            };
            active_sum += holding.base_target_weight * child_exp;
        }
        if base_sum <= ZERO_DENOMINATOR_EPSILON {
            0.0
        } else {
            (active_sum / base_sum).clamp(0.0, 1.0)
        }
    }

    /// Computes normalized look-through base weights per leaf ticker for volatility estimation.
    #[must_use]
    pub(crate) fn lookthrough_base_leaf_weights(&self) -> BTreeMap<String, f64> {
        let mut totals = BTreeMap::new();
        self.accumulate_lookthrough_base_weights(1.0, &mut totals);
        let sum: f64 = totals.values().copied().sum();
        if sum > ZERO_DENOMINATOR_EPSILON {
            for w in totals.values_mut() {
                *w /= sum;
            }
        }
        totals
    }

    fn accumulate_lookthrough_base_weights(&self, scale: f64, totals: &mut BTreeMap<String, f64>) {
        for holding in &self.holdings {
            if holding.base_target_weight <= 0.0 {
                continue;
            }
            let scaled = scale * holding.base_target_weight;
            match &holding.position {
                Position::Leaf { ticker, .. } => {
                    *totals.entry(ticker.clone()).or_insert(0.0) += scaled;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_lookthrough_base_weights(scaled, totals);
                }
            }
        }
    }

    /// Declaratively computes the netted buy/sell trades required to move from `before` to `after`.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any traded ticker is missing a valid price.
    pub fn diff_trades<P: PriceLookup>(
        before: &Self,
        after: &Self,
        prices: &P,
        date: &str,
    ) -> Result<Vec<Trade>, BacktestError> {
        let before_shares = before.leaf_shares();
        Self::diff_trades_from_shares(&before_shares, after, prices, date)
    }

    /// Computes netted buy/sell trades from a pre-captured `before_shares` snapshot to `after`,
    /// avoiding cloning the full [`Account`] tree when only share deltas are needed.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any traded ticker is missing a valid price.
    pub fn diff_trades_from_shares<P: PriceLookup>(
        before_shares: &BTreeMap<String, f64>,
        after: &Self,
        prices: &P,
        date: &str,
    ) -> Result<Vec<Trade>, BacktestError> {
        let after_shares = after.leaf_shares();
        let tickers: BTreeSet<&str> = before_shares
            .keys()
            .chain(after_shares.keys())
            .map(String::as_str)
            .collect();

        let mut trades = Vec::new();
        for ticker in tickers {
            let share_delta = after_shares.get(ticker).copied().unwrap_or(0.0)
                - before_shares.get(ticker).copied().unwrap_or(0.0);
            if share_delta.abs() <= SHARE_EPSILON {
                continue;
            }
            let price = lookup_price(prices, None, ticker, date)?;
            let dollar_delta = share_delta * price;
            if dollar_delta.abs() < REPORTABLE_DOLLAR_EPSILON {
                continue;
            }
            let side = if share_delta > 0.0 {
                TradeSide::Buy
            } else {
                TradeSide::Sell
            };
            trades.push(Trade {
                ticker: ticker.to_string(),
                side,
                shares: share_delta.abs(),
                dollar_amount: dollar_delta.abs(),
                price,
            });
        }
        Ok(trades)
    }

    pub(crate) fn rebalance_with_plan<P: PriceLookup>(
        &self,
        plan: &DayTradePlan,
        prices: &P,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let mut next = self.clone();
        next.rebalance_node(plan, prices, date)?;
        Ok(next)
    }

    fn rebalance_node<P: PriceLookup>(
        &mut self,
        plan: &DayTradePlan,
        prices: &P,
        date: &str,
    ) -> Result<(), BacktestError> {
        let total_value = self.total_value(prices, date)?;
        if total_value <= DOLLAR_EPSILON {
            self.rebalance_to_value(0.0, prices, date)?;
            return Ok(());
        }

        match &plan.action {
            Some(Action::Rebalance(_)) => {
                self.rebalance_to_value(total_value, prices, date)?;
                return Ok(());
            }
            Some(Action::AdjustSlices(deltas)) => {
                let mut applied_total = 0.0;
                for (holding, &delta_dollars) in self.holdings.iter_mut().zip(deltas.iter()) {
                    if delta_dollars.abs() > DOLLAR_EPSILON {
                        holding.adjust_by_dollars(delta_dollars, prices, date)?;
                        applied_total += delta_dollars;
                    }
                }
                self.cash -= applied_total;
            }
            None => {}
        }

        let empty_plan = DayTradePlan::default();
        for (i, holding) in self.holdings.iter_mut().enumerate() {
            if let Position::SubAccount(sub) = &mut holding.position {
                let child_plan = plan
                    .child_plans
                    .get(i)
                    .and_then(Option::as_ref)
                    .unwrap_or(&empty_plan);
                sub.rebalance_node(child_plan, prices, date)?;
            }
        }
        Ok(())
    }

    fn rebalance_to_value<P: PriceLookup>(
        &mut self,
        target_total: f64,
        prices: &P,
        date: &str,
    ) -> Result<(), BacktestError> {
        let clamped_total = target_total.max(0.0);
        self.cash = clamped_total * self.cash_target_weight;

        for holding in &mut self.holdings {
            let target_child_val = clamped_total * holding.active_target_weight;
            match &mut holding.position {
                Position::Leaf { id, ticker, shares } => {
                    let price = lookup_price(prices, *id, ticker, date)?;
                    *shares = target_child_val / price;
                }
                Position::SubAccount(sub) => {
                    sub.rebalance_to_value(target_child_val, prices, date)?;
                }
            }
        }
        Ok(())
    }
}

impl Holding {
    /// Returns a human-readable label for this slice (ticker symbol or sub-portfolio name).
    #[must_use]
    pub fn label(&self) -> &str {
        match &self.position {
            Position::Leaf { ticker, .. } => ticker,
            Position::SubAccount(sub) => &sub.name,
        }
    }

    /// Computes the current dollar value of this slice.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn value<P: PriceLookup>(&self, prices: &P, date: &str) -> Result<f64, BacktestError> {
        match &self.position {
            Position::Leaf { id, ticker, shares } => {
                let price = lookup_price(prices, *id, ticker, date)?;
                Ok(shares * price)
            }
            Position::SubAccount(sub) => sub.total_value(prices, date),
        }
    }

    fn adjust_by_dollars<P: PriceLookup>(
        &mut self,
        delta_dollars: f64,
        prices: &P,
        date: &str,
    ) -> Result<(), BacktestError> {
        match &mut self.position {
            Position::Leaf { id, ticker, shares } => {
                let price = lookup_price(prices, *id, ticker, date)?;
                let current_val = *shares * price;
                let next_val = (current_val + delta_dollars).max(0.0);
                *shares = next_val / price;
            }
            Position::SubAccount(sub) => {
                let current_val = sub.total_value(prices, date)?;
                let next_val = (current_val + delta_dollars).max(0.0);
                sub.rebalance_to_value(next_val, prices, date)?;
            }
        }
        Ok(())
    }
}
