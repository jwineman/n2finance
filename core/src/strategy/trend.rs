//! Dual-window trend-following regime filter routing risk-off exposure to cash or a defensive ETF.

use super::calendar::should_check_trend;
use super::{ActiveStrategy, MarketContext, WEIGHT_EPSILON};
use crate::models::TrendRebalanceFreq;
use crate::portfolio::{Account, DayTradePlan, Holding, Position, RebalanceTrigger};
use crate::price_table::TickerId;

/// Computes the dual-window binary trend multiplier for a single leaf ticker:
/// - Both positive → `1.0`
/// - One positive → `0.5`
/// - Neither positive → `0.0`
fn trend_signal_multiplier(
    id: Option<TickerId>,
    ticker: &str,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    ctx: &MarketContext<'_>,
) -> f64 {
    let Some(cur) = ctx.price_at_leaf(id, ticker, ctx.day_index) else {
        return 1.0;
    };
    let fast_positive = if ctx.day_index >= fast_lookback_days {
        ctx.price_at_leaf(id, ticker, ctx.day_index - fast_lookback_days)
            .is_none_or(|prev| cur > prev)
    } else {
        true
    };
    let slow_positive = if ctx.day_index >= slow_lookback_days {
        ctx.price_at_leaf(id, ticker, ctx.day_index - slow_lookback_days)
            .is_none_or(|prev| cur > prev)
    } else {
        true
    };

    match (fast_positive, slow_positive) {
        (true, true) => 1.0,
        (true, false) | (false, true) => 0.5,
        (false, false) => 0.0,
    }
}

fn apply_trend_node(
    portfolio: &mut Account,
    ctx: &MarketContext<'_>,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    cash_ticker: Option<&str>,
    cash_ticker_id: Option<TickerId>,
) -> bool {
    let mut changed = false;
    let mut active_sum = 0.0;

    for holding in &mut portfolio.holdings {
        match &mut holding.position {
            Position::Leaf { id, ticker, .. } => {
                // Synthetic cash-parking slice has base_target_weight == 0.0 and is updated below.
                let is_synthetic_parking =
                    holding.base_target_weight == 0.0 && cash_ticker == Some(ticker.as_str());
                if is_synthetic_parking {
                    continue;
                }
                let mult = trend_signal_multiplier(
                    *id,
                    ticker,
                    fast_lookback_days,
                    slow_lookback_days,
                    ctx,
                );
                holding.exposure_scale = mult;
                let next_weight = holding.base_target_weight * mult;
                if (next_weight - holding.active_target_weight).abs() > WEIGHT_EPSILON {
                    holding.active_target_weight = next_weight;
                    changed = true;
                }
                active_sum += holding.active_target_weight;
            }
            Position::SubAccount(sub) => {
                // Respect a sub-portfolio's own TrendFollowing override rather than clobbering its leaves.
                let has_own_trend = sub
                    .strategies
                    .iter()
                    .any(|s| matches!(s, ActiveStrategy::TrendFollowing { .. }));
                if !has_own_trend
                    && apply_trend_node(
                        sub,
                        ctx,
                        fast_lookback_days,
                        slow_lookback_days,
                        cash_ticker,
                        cash_ticker_id,
                    )
                {
                    changed = true;
                }
                active_sum += holding.active_target_weight;
            }
        }
    }

    let unallocated = (1.0 - active_sum).clamp(0.0, 1.0);

    if let Some(cash_sym) = cash_ticker {
        if portfolio.cash_target_weight.abs() > WEIGHT_EPSILON {
            portfolio.cash_target_weight = 0.0;
            changed = true;
        }
        if let Some(existing) = portfolio
            .holdings
            .iter_mut()
            .find(|h| matches!(&h.position, Position::Leaf { ticker, .. } if ticker == cash_sym))
        {
            let target_for_cash = if existing.base_target_weight == 0.0 {
                unallocated
            } else {
                existing.active_target_weight + unallocated
            };
            if (target_for_cash - existing.active_target_weight).abs() > WEIGHT_EPSILON {
                existing.active_target_weight = target_for_cash;
                changed = true;
            }
        } else if unallocated > WEIGHT_EPSILON {
            portfolio.holdings.push(Holding {
                base_target_weight: 0.0,
                exposure_scale: 1.0,
                active_target_weight: unallocated,
                position: Position::Leaf {
                    id: cash_ticker_id.or_else(|| ctx.prices.id(cash_sym)),
                    ticker: cash_sym.to_string(),
                    shares: 0.0,
                },
            });
            changed = true;
        }
    } else if (unallocated - portfolio.cash_target_weight).abs() > WEIGHT_EPSILON {
        portfolio.cash_target_weight = unallocated;
        changed = true;
    }

    changed
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_trend_following(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    check_frequency: TrendRebalanceFreq,
    cash_ticker: Option<&str>,
    cash_ticker_id: Option<TickerId>,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }
    if apply_trend_node(
        &mut account,
        ctx,
        fast_lookback_days,
        slow_lookback_days,
        cash_ticker,
        cash_ticker_id,
    ) {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}
