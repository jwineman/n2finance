use super::*;
use crate::models::TrendRebalanceFreq;
use crate::price_table::{PriceTable, parse_dates_lossy};
use crate::strategy::{
    BorrowRate, DividendPolicy, LeverageMode, MarketContext, apply_strategies_recursive,
};
use crate::tax::LotMethod;
use crate::test_support::{drift_band, portfolio, sub_slice, ticker_slice};

fn prices(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

#[test]
fn from_flat_normalizes_rebalance_threshold_into_drift_band_strategy() {
    let flat = Portfolio::from_flat(
        "Kai Wealth",
        &[
            AllocationInput {
                ticker: "JAAA".to_string(),
                weight: 60.0,
            },
            AllocationInput {
                ticker: "GLDM".to_string(),
                weight: 40.0,
            },
        ],
        Some(3.0),
    )
    .validate()
    .expect("valid flat spec");
    assert_eq!(flat.strategies, vec![drift_band(3.0)]);
}

#[test]
fn effective_leaf_allocations_flattens_nested_overlapping_portfolios() {
    let port_b = portfolio("B")
        .ticker("SPY", 60.0)
        .ticker("GLDM", 40.0)
        .strategy(drift_band(3.0))
        .build_raw();
    let port_c = portfolio("C")
        .ticker("GLDM", 60.0)
        .ticker("DBMF", 40.0)
        .strategy(drift_band(3.0))
        .build_raw();
    let validated = portfolio("A")
        .sub(port_b, 50.0)
        .sub(port_c, 50.0)
        .strategy(drift_band(3.0))
        .build();
    let leaf = validated.effective_leaf_allocations();
    let by_ticker: BTreeMap<String, f64> = leaf.into_iter().map(|a| (a.ticker, a.weight)).collect();

    assert!((by_ticker["SPY"] - 30.0).abs() < 1e-6);
    assert!((by_ticker["GLDM"] - 50.0).abs() < 1e-6);
    assert!((by_ticker["DBMF"] - 20.0).abs() < 1e-6);
}

#[test]
fn validate_rejects_excessive_nesting_depth() {
    let mut current = Portfolio {
        name: "Leaf".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![],
    };
    for depth in 0..=MAX_PORTFOLIO_DEPTH {
        current = Portfolio {
            name: format!("Level-{depth}"),
            slices: vec![sub_slice(current, 100.0)],
            strategies: vec![],
        };
    }

    let err = current.validate().unwrap_err();
    assert!(matches!(err, BacktestError::Validation(_)));
}

#[test]
fn rebalance_nets_overlapping_trades_across_subportfolios() {
    let port_b = portfolio("B")
        .ticker("SPY", 50.0)
        .ticker("GLDM", 50.0)
        .strategy(drift_band(3.0))
        .build_raw();
    let port_c = portfolio("C")
        .ticker("GLDM", 50.0)
        .ticker("DBMF", 50.0)
        .strategy(drift_band(3.0))
        .build_raw();
    let port_a = portfolio("A")
        .sub(port_b, 50.0)
        .sub(port_c, 50.0)
        .strategy(drift_band(3.0))
        .build();

    let dates = parse_dates_lossy(&["2024-01-02".to_string(), "2024-01-03".to_string()]);
    let table = PriceTable::new(
        dates,
        [
            ("SPY".to_string(), vec![100.0, 200.0], vec![100.0, 200.0]),
            ("GLDM".to_string(), vec![100.0, 100.0], vec![100.0, 100.0]),
            ("DBMF".to_string(), vec![100.0, 50.0], vec![100.0, 50.0]),
        ],
    );
    let live =
        Account::from_portfolio_indexed(&port_a, 10_000.0, &table, 0, "2024-01-02").expect("init");

    let ctx = MarketContext {
        day_index: 1,
        sim_start_index: 0,
        dates: table.dates(),
        prices: &table,
    };
    let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);

    let p1 = table.day_valuation(1);
    let after = plan
        .execute(&planned, &p1, "2024-01-03")
        .expect("rebalance");
    let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");

    let gldm_trades: Vec<&Trade> = trades.iter().filter(|t| t.ticker == "GLDM").collect();
    assert_eq!(gldm_trades.len(), 1, "GLDM should be netted into one trade");
    assert_eq!(gldm_trades[0].side, TradeSide::Buy);
    assert!((gldm_trades[0].dollar_amount - 625.0).abs() < 1e-6);

    let total_buys: f64 = trades
        .iter()
        .filter(|t| t.side == TradeSide::Buy)
        .map(|t| t.dollar_amount)
        .sum();
    let total_sells: f64 = trades
        .iter()
        .filter(|t| t.side == TradeSide::Sell)
        .map(|t| t.dollar_amount)
        .sum();
    assert!((total_buys - total_sells).abs() < 1e-6);
}

#[test]
fn rebalance_rolls_up_child_trigger_even_when_parent_band_not_breached() {
    let port_b = portfolio("B")
        .ticker("SPY", 50.0)
        .ticker("GLDM", 50.0)
        .strategy(drift_band(3.0))
        .build_raw();
    let port_c = portfolio("C").ticker("DBMF", 100.0).build_raw();
    let port_a = portfolio("A")
        .sub(port_b, 50.0)
        .sub(port_c, 50.0)
        .strategy(drift_band(20.0))
        .build();

    let dates = parse_dates_lossy(&["2024-01-02".to_string(), "2024-01-03".to_string()]);
    let table = PriceTable::new(
        dates,
        [
            ("SPY".to_string(), vec![100.0, 120.0], vec![100.0, 120.0]),
            ("GLDM".to_string(), vec![100.0, 80.0], vec![100.0, 80.0]),
            ("DBMF".to_string(), vec![100.0, 100.0], vec![100.0, 100.0]),
        ],
    );
    let live =
        Account::from_portfolio_indexed(&port_a, 10_000.0, &table, 0, "2024-01-02").expect("init");

    let ctx = MarketContext {
        day_index: 1,
        sim_start_index: 0,
        dates: table.dates(),
        prices: &table,
    };
    let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);

    let p1 = table.day_valuation(1);
    let after = plan
        .execute(&planned, &p1, "2024-01-03")
        .expect("rebalance");
    let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");

    assert_eq!(trades.len(), 2);
    let spy_trade = trades.iter().find(|t| t.ticker == "SPY").expect("SPY");
    let gldm_trade = trades.iter().find(|t| t.ticker == "GLDM").expect("GLDM");
    assert_eq!(spy_trade.side, TradeSide::Sell);
    assert!((spy_trade.dollar_amount - 500.0).abs() < 1e-6);
    assert_eq!(gldm_trade.side, TradeSide::Buy);
    assert!((gldm_trade.dollar_amount - 500.0).abs() < 1e-6);
}

#[test]
fn buy_and_hold_produces_no_trades_without_strategy_changes() {
    let spec = Portfolio {
        name: "BH".to_string(),
        slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
        strategies: vec![],
    }
    .validate()
    .expect("valid");

    let p0 = prices(&[("SPY", 100.0), ("GLDM", 100.0)]);
    let live = Account::from_portfolio(&spec, 10_000.0, &p0, "2024-01-02").expect("init");

    let p1 = prices(&[("SPY", 180.0), ("GLDM", 70.0)]);
    let after = DayTradePlan::default()
        .execute(&live, &p1, "2024-01-03")
        .expect("rebalance");
    let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");
    assert!(trades.is_empty());
    assert_eq!(after, live);
}

#[test]
fn rejects_excessive_strategy_count_to_prevent_cpu_amplification() {
    let too_many: Vec<Strategy> = (0..=MAX_PORTFOLIO_STRATEGIES)
        .map(|i| Strategy::DriftBandRebalance {
            name: format!("Drift {i}"),
            threshold_pct: 3.0,
        })
        .collect();
    let spec = Portfolio {
        name: "Spam".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: too_many,
    };
    let err = spec
        .validate()
        .expect_err("must reject excessive strategies");
    assert!(
        err.to_string().contains("at most"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_rejects_excessive_total_node_count() {
    let make_sub = |idx: usize| Portfolio {
        name: format!("Sleeve {idx}"),
        slices: (0..5)
            .map(|j| PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(Portfolio {
                        name: format!("Leaf {idx}-{j}"),
                        slices: vec![ticker_slice("SPY", 100.0)],
                        strategies: vec![],
                    }),
                },
                weight: 20.0,
            })
            .collect(),
        strategies: vec![],
    };
    let root = Portfolio {
        name: "Node Bomb".to_string(),
        slices: (0..10)
            .map(|i| PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(make_sub(i)),
                },
                weight: 10.0,
            })
            .collect(),
        strategies: vec![],
    };

    let err = root
        .validate()
        .expect_err("must reject portfolio tree exceeding total node limit");
    assert!(err.to_string().contains("nodes"), "unexpected error: {err}");
}

#[test]
fn validate_rejects_duplicate_volatility_strategies_on_same_node() {
    let rp = Strategy::RiskParity {
        name: "RP".to_string(),
        vol_lookback_days: 63,
        check_frequency: TrendRebalanceFreq::Daily,
    };
    let dup_rp = Portfolio {
        name: "Dup RP".to_string(),
        slices: vec![ticker_slice("SPY", 50.0), ticker_slice("TLT", 50.0)],
        strategies: vec![rp.clone(), rp],
    };
    let err = dup_rp
        .validate()
        .expect_err("must reject duplicate RiskParity strategies on one node");
    assert!(
        err.to_string().contains("at most one"),
        "unexpected error: {err}"
    );

    let vt = Strategy::VolatilityTargeting {
        name: "VT".to_string(),
        target_vol_pct: 12.0,
        vol_lookback_days: 63,
        target_mode: crate::strategy::VolTargetMode::Fixed,
        check_frequency: TrendRebalanceFreq::Daily,
    };
    let dup_vt = Portfolio {
        name: "Dup VT".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![vt.clone(), vt],
    };
    let err = dup_vt
        .validate()
        .expect_err("must reject duplicate VolatilityTargeting strategies on one node");
    assert!(
        err.to_string().contains("at most one"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_rejects_excessive_tree_wide_volatility_strategies() {
    let rp = Strategy::RiskParity {
        name: "RP".to_string(),
        vol_lookback_days: 63,
        check_frequency: TrendRebalanceFreq::Daily,
    };
    let vt = Strategy::VolatilityTargeting {
        name: "VT".to_string(),
        target_vol_pct: 12.0,
        vol_lookback_days: 63,
        target_mode: crate::strategy::VolTargetMode::Fixed,
        check_frequency: TrendRebalanceFreq::Daily,
    };
    let mut node = Portfolio {
        name: "Leaf Sleeve".to_string(),
        slices: vec![ticker_slice("SPY", 50.0), ticker_slice("TLT", 50.0)],
        strategies: vec![rp.clone(), vt.clone()],
    };
    for depth in 0..3 {
        node = Portfolio {
            name: format!("Wrapper {depth}"),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(node),
                },
                weight: 100.0,
            }],
            strategies: vec![rp.clone(), vt.clone()],
        };
    }
    let err = node
        .validate()
        .expect_err("must reject tree exceeding MAX_VOL_STRATEGIES");
    assert!(
        err.to_string().contains("volatility targeting"),
        "unexpected error: {err}"
    );
}

#[test]
fn trend_exposure_summary_uses_equal_weighted_breadth_across_tickers() {
    let acct = Account {
        name: "Risk Parity + Trend".to_string(),
        cash: 0.0,
        cash_target_weight: 0.0,
        policies: AccountPolicies::default(),
        strategies: vec![],
        holdings: vec![
            Holding {
                base_target_weight: 0.87,
                exposure_scale: 1.0,
                active_target_weight: 0.87,
                position: Position::Leaf {
                    id: None,
                    ticker: "USFR".to_string(),
                    shares: 87.0,
                },
            },
            Holding {
                base_target_weight: 0.05,
                exposure_scale: 0.0,
                active_target_weight: 0.0,
                position: Position::Leaf {
                    id: None,
                    ticker: "VT".to_string(),
                    shares: 0.0,
                },
            },
            Holding {
                base_target_weight: 0.05,
                exposure_scale: 0.5,
                active_target_weight: 0.025,
                position: Position::Leaf {
                    id: None,
                    ticker: "GLDM".to_string(),
                    shares: 0.25,
                },
            },
            Holding {
                base_target_weight: 0.03,
                exposure_scale: 0.0,
                active_target_weight: 0.0,
                position: Position::Leaf {
                    id: None,
                    ticker: "IBIT".to_string(),
                    shares: 0.0,
                },
            },
        ],
    };
    let (portfolio_breadth, per_ticker) = acct.trend_exposure_summary();
    assert!((portfolio_breadth - 0.375).abs() < 1e-6);
    assert!((per_ticker["USFR"] - 1.0).abs() < 1e-6);
    assert!((per_ticker["GLDM"] - 0.5).abs() < 1e-6);
    assert!(per_ticker["VT"].abs() < 1e-6);
    assert!(per_ticker["IBIT"].abs() < 1e-6);
}

#[test]
fn account_partitions_policy_variants_out_of_active_daily_strategies() {
    let spec = portfolio("Policy Mix")
        .ticker("SPY", 100.0)
        .strategy(Strategy::DividendReinvestment {
            name: "DRIP".to_string(),
            policy: DividendPolicy::Drip,
        })
        .strategy(Strategy::TaxDrag {
            name: "Tax".to_string(),
            lot_method: LotMethod::Hifo,
            short_term_rate_pct: 32.0,
            long_term_rate_pct: 15.0,
            dividend_rate_pct: 15.0,
        })
        .strategy(Strategy::Leverage {
            name: "Max 2x".to_string(),
            mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
            borrow_rate: BorrowRate::Fixed { rate_pct: 6.0 },
        })
        .strategy(drift_band(3.0))
        .build();

    let p0 = prices(&[("SPY", 100.0)]);
    let acct = Account::from_portfolio(&spec, 10_000.0, &p0, "2024-01-02").expect("init");

    assert_eq!(acct.policies.dividend, Some(DividendPolicy::Drip));
    assert_eq!(
        acct.policies.tax_drag.as_ref().map(|t| t.lot_method),
        Some(LotMethod::Hifo)
    );
    assert!((acct.policies.margin.max_leverage - 2.0).abs() < 1e-12);
    assert_eq!(
        acct.policies.margin.borrow_rate,
        Some(BorrowRate::Fixed { rate_pct: 6.0 })
    );
    assert_eq!(
        acct.strategies.len(),
        1,
        "only DriftBandRebalance should remain in active daily strategies"
    );
}
