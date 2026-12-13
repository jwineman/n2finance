//! Risk parity, covariance-aware volatility targeting, and fixed-ratio / fixed-debt leverage.

use super::calendar::{should_check_leverage, should_check_trend};
use super::{
    LeverageCheckFreq, MIN_ANNUALIZED_VOL_EPSILON, MIN_VOL_LOOKBACK_DAYS, MarketContext,
    VolTargetMode, WEIGHT_EPSILON,
};
use crate::backtest::TRADING_DAYS_PER_YEAR;
use crate::models::TrendRebalanceFreq;
use crate::portfolio::{
    Account, DOLLAR_EPSILON, DayTradePlan, Holding, Position, REPORTABLE_DOLLAR_EPSILON,
    RebalanceTrigger, ZERO_DENOMINATOR_EPSILON,
};

fn compute_annualized_vols(window_returns: &[&[f64]]) -> Vec<f64> {
    let m = window_returns.first().map_or(0, |row| row.len());
    let denom = (m as f64 - 1.0).max(1.0);
    let sample_count = m.max(1) as f64;
    let ann_scale = TRADING_DAYS_PER_YEAR.sqrt();

    window_returns
        .iter()
        .map(|row| {
            let mean = row.iter().sum::<f64>() / sample_count;
            let var = row
                .iter()
                .map(|&r| {
                    let diff = r - mean;
                    diff * diff
                })
                .sum::<f64>()
                / denom;
            var.max(0.0).sqrt() * ann_scale
        })
        .collect()
}

fn portfolio_ann_vol_from_returns(weights: &[f64], window_returns: &[&[f64]]) -> f64 {
    let m = window_returns.first().map_or(0, |row| row.len());
    if m < 2 {
        return 0.0;
    }

    let mut weighted_series = vec![0.0; m];
    for (&wi, row) in weights.iter().zip(window_returns.iter()) {
        if wi == 0.0 {
            continue;
        }
        for (acc, &r) in weighted_series.iter_mut().zip(row.iter()) {
            *acc += wi * r;
        }
    }

    let mean = weighted_series.iter().sum::<f64>() / (m as f64);
    let denom = (m as f64 - 1.0).max(1.0);
    let daily_var = weighted_series
        .iter()
        .map(|&rp| {
            let diff = rp - mean;
            diff * diff
        })
        .sum::<f64>()
        / denom;
    daily_var.max(0.0).sqrt() * TRADING_DAYS_PER_YEAR.sqrt()
}

fn holding_available_returns(holding: &Holding, ctx: &MarketContext<'_>, max_win: usize) -> usize {
    let cap = ctx.day_index.min(max_win);
    match &holding.position {
        Position::Leaf { id, ticker, .. } => {
            let Some(series) = ctx.total_return_series(*id, ticker) else {
                return 0;
            };
            if ctx.day_index >= series.len() {
                return 0;
            }
            let mut count = 0usize;
            while count < cap {
                let t = ctx.day_index - count;
                let cur = series[t];
                let prev = series[t - 1];
                if !cur.is_finite() || cur <= 0.0 || !prev.is_finite() || prev <= 0.0 {
                    break;
                }
                count += 1;
            }
            count
        }
        Position::SubAccount(sub) => {
            let leaves = sub.lookthrough_base_leaf_weights();
            if leaves.is_empty() {
                return 0;
            }
            let mut resolved_series: Vec<&[f64]> = Vec::with_capacity(leaves.len());
            for sym in leaves.keys() {
                let Some(series) = ctx.prices.total_return_series_by_symbol(sym) else {
                    return 0;
                };
                if ctx.day_index >= series.len() {
                    return 0;
                }
                resolved_series.push(series);
            }
            let mut count = 0usize;
            while count < cap {
                let t = ctx.day_index - count;
                if !resolved_series.iter().all(|series| {
                    let cur = series[t];
                    let prev = series[t - 1];
                    cur.is_finite() && cur > 0.0 && prev.is_finite() && prev > 0.0
                }) {
                    break;
                }
                count += 1;
            }
            count
        }
    }
}

fn holding_daily_returns(
    holding: &Holding,
    ctx: &MarketContext<'_>,
    win: usize,
) -> Option<Vec<f64>> {
    if win < 2 || ctx.day_index < win {
        return None;
    }
    let start = ctx.day_index + 1 - win;
    let mut out = Vec::with_capacity(win);

    match &holding.position {
        Position::Leaf { id, ticker, .. } => {
            let series = ctx.total_return_series(*id, ticker)?;
            for t in start..=ctx.day_index {
                let prev = *series.get(t - 1)?;
                let cur = *series.get(t)?;
                if !prev.is_finite() || prev <= 0.0 || !cur.is_finite() || cur <= 0.0 {
                    return None;
                }
                out.push((cur / prev) - 1.0);
            }
        }
        Position::SubAccount(sub) => {
            let leaf_weights = sub.lookthrough_base_leaf_weights();
            if leaf_weights.is_empty() {
                return None;
            }
            let mut resolved_series: Vec<(&[f64], f64)> = Vec::with_capacity(leaf_weights.len());
            for (ticker, &w) in &leaf_weights {
                let series = ctx.prices.total_return_series_by_symbol(ticker)?;
                if ctx.day_index >= series.len() {
                    return None;
                }
                resolved_series.push((series, w));
            }
            for t in start..=ctx.day_index {
                let mut weighted_ret = 0.0;
                for &(series, w) in &resolved_series {
                    let prev = series[t - 1];
                    let cur = series[t];
                    if !prev.is_finite() || prev <= 0.0 || !cur.is_finite() || cur <= 0.0 {
                        return None;
                    }
                    weighted_ret += w * ((cur / prev) - 1.0);
                }
                out.push(weighted_ret);
            }
        }
    }

    Some(out)
}

/// Assigns residual `1.0 - gross_active` either to a synthetic cash-parking holding (when unlevered)
/// or to `portfolio.cash_target_weight` (including negative margin borrowing when levered).
pub(super) fn assign_residual_cash(portfolio: &mut Account, gross_active: f64) -> bool {
    let residual = 1.0 - gross_active;
    let mut changed = false;

    if let Some(parking) = portfolio
        .holdings
        .iter_mut()
        .find(|h| h.base_target_weight == 0.0 && matches!(h.position, Position::Leaf { .. }))
    {
        if residual > 0.0 {
            if (parking.active_target_weight - residual).abs() > WEIGHT_EPSILON {
                parking.active_target_weight = residual;
                changed = true;
            }
            if portfolio.cash_target_weight.abs() > WEIGHT_EPSILON {
                portfolio.cash_target_weight = 0.0;
                changed = true;
            }
            return changed;
        }
        if parking.active_target_weight.abs() > WEIGHT_EPSILON {
            parking.active_target_weight = 0.0;
            changed = true;
        }
    }

    if (portfolio.cash_target_weight - residual).abs() > WEIGHT_EPSILON {
        portfolio.cash_target_weight = residual;
        changed = true;
    }
    changed
}

fn collect_eligible_vol_returns(
    account: &Account,
    ctx: &MarketContext<'_>,
    vol_lookback_days: usize,
    min_eligible: usize,
) -> Option<(Vec<usize>, Vec<Vec<f64>>)> {
    let eligible_indices: Vec<usize> = account
        .holdings
        .iter()
        .enumerate()
        .filter(|(_, h)| h.base_target_weight > 0.0)
        .map(|(i, _)| i)
        .collect();
    if eligible_indices.len() < min_eligible {
        return None;
    }

    let win = eligible_indices
        .iter()
        .map(|&idx| holding_available_returns(&account.holdings[idx], ctx, vol_lookback_days))
        .min()
        .unwrap_or(0);
    if win < MIN_VOL_LOOKBACK_DAYS {
        return None;
    }

    let mut return_rows = Vec::with_capacity(eligible_indices.len());
    for &idx in &eligible_indices {
        let row = holding_daily_returns(&account.holdings[idx], ctx, win)?;
        return_rows.push(row);
    }
    Some((eligible_indices, return_rows))
}

pub(super) fn apply_risk_parity(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    vol_lookback_days: usize,
    check_frequency: TrendRebalanceFreq,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }

    let Some((eligible_indices, return_rows)) =
        collect_eligible_vol_returns(&account, ctx, vol_lookback_days, 2)
    else {
        return (account, plan);
    };
    let slices: Vec<&[f64]> = return_rows.iter().map(Vec::as_slice).collect();
    let vols = compute_annualized_vols(&slices);

    let inv_vols: Vec<f64> = vols.iter().map(|&v| 1.0 / v.max(0.01)).collect();
    let inv_sum: f64 = inv_vols.iter().sum();
    if !inv_sum.is_finite() || inv_sum <= ZERO_DENOMINATOR_EPSILON {
        return (account, plan);
    }

    let mut changed = false;
    let mut gross_active = 0.0;
    for (&idx, &inv_v) in eligible_indices.iter().zip(inv_vols.iter()) {
        let rp_weight = inv_v / inv_sum;
        let holding = &mut account.holdings[idx];
        if (holding.base_target_weight - rp_weight).abs() > WEIGHT_EPSILON {
            holding.base_target_weight = rp_weight;
            changed = true;
        }
        let next_active = rp_weight * holding.exposure_scale;
        if (holding.active_target_weight - next_active).abs() > WEIGHT_EPSILON {
            holding.active_target_weight = next_active;
            changed = true;
        }
        gross_active += holding.active_target_weight;
    }

    if assign_residual_cash(&mut account, gross_active) {
        changed = true;
    }

    if changed {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_volatility_targeting(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    target_vol_pct: f64,
    vol_lookback_days: usize,
    max_leverage: f64,
    target_mode: VolTargetMode,
    check_frequency: TrendRebalanceFreq,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }

    let Some((eligible_indices, return_rows)) =
        collect_eligible_vol_returns(&account, ctx, vol_lookback_days, 1)
    else {
        return (account, plan);
    };

    let mut unscaled = Vec::with_capacity(eligible_indices.len());
    let mut breadth_sum = 0.0;

    for &idx in &eligible_indices {
        let holding = &account.holdings[idx];
        let sig = match &holding.position {
            Position::Leaf { .. } => holding.exposure_scale.clamp(0.0, 1.0),
            Position::SubAccount(sub) => {
                (holding.exposure_scale * sub.effective_exposure()).clamp(0.0, 1.0)
            }
        };
        unscaled.push(holding.base_target_weight * sig);
        breadth_sum += sig;
    }

    let slices: Vec<&[f64]> = return_rows.iter().map(Vec::as_slice).collect();

    let breadth = breadth_sum / (eligible_indices.len() as f64);
    let max_vol = target_vol_pct / 100.0;
    let effective_target_vol = match target_mode {
        VolTargetMode::BreadthScaled => max_vol * breadth,
        VolTargetMode::Fixed => max_vol,
    };

    let mut final_weights = if effective_target_vol <= WEIGHT_EPSILON {
        vec![0.0; eligible_indices.len()]
    } else {
        let unscaled_vol = portfolio_ann_vol_from_returns(&unscaled, &slices);
        if unscaled_vol > MIN_ANNUALIZED_VOL_EPSILON {
            let scale = effective_target_vol / unscaled_vol;
            unscaled.iter().map(|&w| w * scale).collect()
        } else {
            vec![0.0; eligible_indices.len()]
        }
    };

    let gross: f64 = final_weights.iter().map(|w| w.abs()).sum();
    if gross > max_leverage && gross > WEIGHT_EPSILON {
        let cap_scale = max_leverage / gross;
        for w in &mut final_weights {
            *w *= cap_scale;
        }
    }

    let mut changed = false;
    let mut gross_active = 0.0;
    for (&idx, &w) in eligible_indices.iter().zip(final_weights.iter()) {
        let holding = &mut account.holdings[idx];
        if (holding.active_target_weight - w).abs() > WEIGHT_EPSILON {
            holding.active_target_weight = w;
            changed = true;
        }
        gross_active += w;
    }

    if assign_residual_cash(&mut account, gross_active) {
        changed = true;
    }

    if changed {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}

fn account_deviates_from_targets(
    account: &Account,
    plan: &DayTradePlan,
    ctx: &MarketContext<'_>,
) -> bool {
    let total_value = ctx.portfolio_value(account);
    if total_value <= DOLLAR_EPSILON {
        return false;
    }
    let pending_deltas = plan.slice_adjustments();
    let deployed_sum: f64 = pending_deltas.iter().sum();

    for (i, holding) in account.holdings.iter().enumerate() {
        let current_val =
            (ctx.holding_value(holding) + pending_deltas.get(i).copied().unwrap_or(0.0)).max(0.0);
        let target_val = total_value * holding.active_target_weight;
        if (current_val - target_val).abs() > REPORTABLE_DOLLAR_EPSILON {
            return true;
        }
    }

    let effective_cash = account.cash - deployed_sum;
    let target_cash = total_value * account.cash_target_weight;
    (effective_cash - target_cash).abs() > REPORTABLE_DOLLAR_EPSILON
}

fn apply_leverage_multiplier(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    multiplier: f64,
    check_frequency: LeverageCheckFreq,
) -> (Account, DayTradePlan) {
    let mut gross_active = 0.0;
    for holding in &mut account.holdings {
        if holding.base_target_weight <= 0.0 {
            continue;
        }
        let target = holding.base_target_weight * holding.exposure_scale * multiplier;
        holding.active_target_weight = target;
        gross_active += target;
    }
    assign_residual_cash(&mut account, gross_active);

    if should_check_leverage(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) && account_deviates_from_targets(&account, &plan, ctx)
    {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }

    (account, plan)
}

pub(super) fn apply_fixed_ratio_leverage(
    account: Account,
    plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    target_leverage: f64,
    check_frequency: LeverageCheckFreq,
) -> (Account, DayTradePlan) {
    apply_leverage_multiplier(account, plan, ctx, name, target_leverage, check_frequency)
}

pub(super) fn apply_fixed_debt_leverage(
    account: Account,
    plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    debt_amount: f64,
    check_frequency: LeverageCheckFreq,
) -> (Account, DayTradePlan) {
    let equity = ctx.portfolio_value(&account);
    if equity <= DOLLAR_EPSILON {
        return (account, plan);
    }
    let multiplier = 1.0 + debt_amount / equity;
    apply_leverage_multiplier(account, plan, ctx, name, multiplier, check_frequency)
}
