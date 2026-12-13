//! Pure derivation of the chart overlays shown when a strategy filter is active in the app
//! (trend allocation shading, or rebalance-event pins), so the server-rendered Open Graph
//! thumbnail can match the interactive chart.
//!
//! Mirrors `frontend/src/lib/rebalanceEvents.ts` (`classifyStrategyVisualKind`,
//! `triggerStrategyLabel`, `classifyTrendRegime`) and reuses data the backtest already computed
//! (`rebalance_events`, `strategy_telemetry`), so it adds no market-data or simulation work.

use backtester_core::models::{RebalanceEvent, StrategyMeta, StrategyTelemetryPoint};
use backtester_core::portfolio::RebalanceTrigger;
use backtester_core::strategy::StrategyKind;

const DEFAULT_DRIFT_BAND_LABEL: &str = "Drift Band";

/// Trend allocation regime for one stretch of the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrendRegime {
    Full,
    Half,
    Cash,
}

impl TrendRegime {
    /// Same thresholds as the frontend's `classifyTrendRegime`.
    #[must_use]
    fn from_exposure(exposure: f64) -> Self {
        if exposure >= 0.85 {
            Self::Full
        } else if exposure <= 0.15 {
            Self::Cash
        } else {
            Self::Half
        }
    }
}

/// A contiguous run of dates (indices into the aligned chart dates, inclusive) in one regime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrendBand {
    pub start_idx: usize,
    pub end_idx: usize,
    pub regime: TrendRegime,
}

/// What the interactive chart draws on top of the curve for the active strategy filter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OgOverlay {
    /// No filter, or a continuous strategy (vol targeting / risk parity) the chart shows elsewhere.
    #[default]
    None,
    /// Trend following: green / yellow / red shaded allocation bands.
    TrendBands(Vec<TrendBand>),
    /// Discrete strategies (drift band, calendar, ...): one pin per matching rebalance (indices into
    /// the aligned chart dates, ascending, unique).
    EventPins(Vec<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisualKind {
    VolTargeting,
    RiskParity,
    TrendFollowing,
    Discrete,
}

fn visual_kind(strategy: &str, metadata: &[StrategyMeta]) -> VisualKind {
    if let Some(meta) = metadata.iter().find(|m| m.name == strategy) {
        return match meta.kind {
            StrategyKind::VolatilityTargeting => VisualKind::VolTargeting,
            StrategyKind::RiskParity => VisualKind::RiskParity,
            StrategyKind::TrendFollowing => VisualKind::TrendFollowing,
            _ => VisualKind::Discrete,
        };
    }
    // Legacy fallback for responses without structured metadata (same heuristics as the UI).
    let lower = strategy.trim().to_ascii_lowercase();
    if lower.starts_with("vol target") || lower.starts_with("volatility target") {
        VisualKind::VolTargeting
    } else if lower.starts_with("risk parity") {
        VisualKind::RiskParity
    } else if lower.starts_with("trend") || lower.starts_with("dual trend") {
        VisualKind::TrendFollowing
    } else {
        VisualKind::Discrete
    }
}

fn drift_band_label(strategies: &[String], metadata: &[StrategyMeta]) -> String {
    let mut named = if metadata.is_empty() {
        strategies
            .iter()
            .filter(|name| name.trim().to_ascii_lowercase().starts_with("drift"))
            .cloned()
            .collect::<Vec<_>>()
    } else {
        metadata
            .iter()
            .filter(|m| m.kind == StrategyKind::DriftBandRebalance)
            .map(|m| m.name.clone())
            .collect()
    };
    if named.len() == 1 {
        named.remove(0)
    } else {
        DEFAULT_DRIFT_BAND_LABEL.to_string()
    }
}

/// Everything about a finished backtest that overlay derivation needs.
#[derive(Debug, Clone, Copy)]
pub struct OverlaySource<'a> {
    pub strategies: &'a [String],
    pub metadata: &'a [StrategyMeta],
    pub events: &'a [RebalanceEvent],
    pub telemetry: &'a [StrategyTelemetryPoint],
}

/// Builds the overlay for `filter` against the aligned chart `dates` (ascending ISO dates).
#[must_use]
pub fn build_overlay(filter: &str, source: OverlaySource<'_>, dates: &[String]) -> OgOverlay {
    if dates.len() < 2 {
        return OgOverlay::None;
    }
    match visual_kind(filter, source.metadata) {
        VisualKind::VolTargeting | VisualKind::RiskParity => OgOverlay::None,
        VisualKind::TrendFollowing if !source.telemetry.is_empty() => {
            let bands = trend_bands(source.telemetry, dates);
            if bands.is_empty() {
                OgOverlay::None
            } else {
                OgOverlay::TrendBands(bands)
            }
        }
        // Trend without telemetry falls back to pins, like the interactive chart.
        VisualKind::TrendFollowing | VisualKind::Discrete => {
            let pins = event_pins(filter, source, dates);
            if pins.is_empty() {
                OgOverlay::None
            } else {
                OgOverlay::EventPins(pins)
            }
        }
    }
}

/// Coalesces per-date regimes into contiguous bands. Each band extends to the next band's first
/// date so there are no visual gaps, like the chart's `ReferenceArea`s.
fn trend_bands(telemetry: &[StrategyTelemetryPoint], dates: &[String]) -> Vec<TrendBand> {
    let mut per_date: Vec<Option<TrendRegime>> = Vec::with_capacity(dates.len());
    let mut cursor = 0usize;
    let mut current: Option<TrendRegime> = None;
    for date in dates {
        while cursor < telemetry.len() && telemetry[cursor].date.as_str() <= date.as_str() {
            current = Some(TrendRegime::from_exposure(telemetry[cursor].trend_exposure));
            cursor += 1;
        }
        per_date.push(current);
    }

    let mut runs: Vec<(usize, TrendRegime)> = Vec::new();
    for (idx, regime) in per_date.iter().enumerate() {
        if let Some(regime) = regime
            && runs.last().is_none_or(|(_, last)| last != regime)
        {
            runs.push((idx, *regime));
        }
    }

    let last_idx = dates.len() - 1;
    runs.iter()
        .enumerate()
        .map(|(i, &(start_idx, regime))| TrendBand {
            start_idx,
            end_idx: runs
                .get(i + 1)
                .map_or(last_idx, |&(next_start, _)| next_start),
            regime,
        })
        .collect()
}

fn event_pins(filter: &str, source: OverlaySource<'_>, dates: &[String]) -> Vec<usize> {
    let drift_label = drift_band_label(source.strategies, source.metadata);
    let mut pins: Vec<usize> = source
        .events
        .iter()
        .filter(|event| {
            event.triggers.iter().any(|trigger| match trigger {
                RebalanceTrigger::DriftBand { .. } => drift_label == filter,
                RebalanceTrigger::Calendar { strategy, .. }
                | RebalanceTrigger::Signal { strategy } => strategy == filter,
            })
        })
        .filter_map(|event| {
            let idx = dates.partition_point(|d| d.as_str() < event.date.as_str());
            // Weekend/holiday events snap to the next plotted trading day; later ones are off-chart.
            (idx < dates.len()).then_some(idx)
        })
        .collect();
    pins.dedup();
    pins
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn dates(n: usize) -> Vec<String> {
        (1..=n).map(|d| format!("2024-01-{d:02}")).collect()
    }

    fn telemetry(date: &str, trend_exposure: f64) -> StrategyTelemetryPoint {
        StrategyTelemetryPoint {
            date: date.to_string(),
            gross_exposure_pct: 100.0,
            trend_exposure,
            ticker_trend_exposure: BTreeMap::new(),
            weights: BTreeMap::new(),
        }
    }

    fn event(date: &str, triggers: Vec<RebalanceTrigger>) -> RebalanceEvent {
        RebalanceEvent {
            date: date.to_string(),
            portfolio_value: 10_000.0,
            triggers,
            weights_before: BTreeMap::new(),
            weights_after: BTreeMap::new(),
            trades: Vec::new(),
            realized_gains: None,
        }
    }

    fn meta(name: &str, kind: StrategyKind) -> StrategyMeta {
        StrategyMeta {
            name: name.to_string(),
            kind,
        }
    }

    fn source<'a>(
        metadata: &'a [StrategyMeta],
        events: &'a [RebalanceEvent],
        telemetry: &'a [StrategyTelemetryPoint],
    ) -> OverlaySource<'a> {
        OverlaySource {
            strategies: &[],
            metadata,
            events,
            telemetry,
        }
    }

    #[test]
    fn trend_filter_shades_full_half_and_cash_allocation_bands() {
        let metadata = [meta("Trend 21/126d", StrategyKind::TrendFollowing)];
        let telemetry = [
            telemetry("2024-01-01", 1.0),
            telemetry("2024-01-03", 0.5),
            telemetry("2024-01-05", 0.0),
        ];

        let overlay = build_overlay(
            "Trend 21/126d",
            source(&metadata, &[], &telemetry),
            &dates(6),
        );

        assert_eq!(
            overlay,
            OgOverlay::TrendBands(vec![
                TrendBand {
                    start_idx: 0,
                    end_idx: 2,
                    regime: TrendRegime::Full
                },
                TrendBand {
                    start_idx: 2,
                    end_idx: 4,
                    regime: TrendRegime::Half
                },
                TrendBand {
                    start_idx: 4,
                    end_idx: 5,
                    regime: TrendRegime::Cash
                },
            ])
        );
    }

    #[test]
    fn trend_regime_thresholds_match_the_interactive_chart() {
        assert_eq!(TrendRegime::from_exposure(0.85), TrendRegime::Full);
        assert_eq!(TrendRegime::from_exposure(0.84), TrendRegime::Half);
        assert_eq!(TrendRegime::from_exposure(0.15), TrendRegime::Cash);
        assert_eq!(TrendRegime::from_exposure(0.16), TrendRegime::Half);
    }

    #[test]
    fn dates_before_the_first_telemetry_point_are_not_shaded() {
        let metadata = [meta("Trend", StrategyKind::TrendFollowing)];
        let telemetry = [telemetry("2024-01-03", 1.0)];

        let overlay = build_overlay("Trend", source(&metadata, &[], &telemetry), &dates(5));

        assert_eq!(
            overlay,
            OgOverlay::TrendBands(vec![TrendBand {
                start_idx: 2,
                end_idx: 4,
                regime: TrendRegime::Full
            }])
        );
    }

    #[test]
    fn legacy_trend_names_are_recognized_without_structured_metadata() {
        let telemetry = [telemetry("2024-01-01", 1.0)];

        let overlay = build_overlay("Dual Trend 50/200", source(&[], &[], &telemetry), &dates(3));

        assert!(matches!(overlay, OgOverlay::TrendBands(_)));
    }

    #[test]
    fn discrete_filter_pins_only_matching_rebalance_events() {
        let metadata = [meta("Monthly", StrategyKind::TimeBasedRebalance)];
        let events = [
            event(
                "2024-01-02",
                vec![RebalanceTrigger::Calendar {
                    strategy: "Monthly".into(),
                    drift_pct: 0.0,
                }],
            ),
            event(
                "2024-01-04",
                vec![RebalanceTrigger::Calendar {
                    strategy: "Quarterly".into(),
                    drift_pct: 0.0,
                }],
            ),
            event(
                "2024-01-05",
                vec![RebalanceTrigger::Calendar {
                    strategy: "Monthly".into(),
                    drift_pct: 0.0,
                }],
            ),
        ];

        let overlay = build_overlay("Monthly", source(&metadata, &events, &[]), &dates(6));

        assert_eq!(overlay, OgOverlay::EventPins(vec![1, 4]));
    }

    #[test]
    fn drift_band_events_match_the_single_named_drift_strategy() {
        let metadata = [meta("Drift ±3%", StrategyKind::DriftBandRebalance)];
        let events = [event(
            "2024-01-03",
            vec![RebalanceTrigger::DriftBand {
                ticker: "SPY".into(),
                drift_pct: 3.2,
            }],
        )];

        let overlay = build_overlay("Drift ±3%", source(&metadata, &events, &[]), &dates(5));

        assert_eq!(overlay, OgOverlay::EventPins(vec![2]));
    }

    #[test]
    fn events_on_non_trading_days_snap_forward_and_off_chart_events_are_dropped() {
        let events = [
            event(
                "2023-12-31",
                vec![RebalanceTrigger::Signal {
                    strategy: "S".into(),
                }],
            ),
            event(
                "2024-01-02",
                vec![RebalanceTrigger::Signal {
                    strategy: "S".into(),
                }],
            ),
            event(
                "2024-02-01",
                vec![RebalanceTrigger::Signal {
                    strategy: "S".into(),
                }],
            ),
        ];
        // Chart window skips 2024-01-02 (holiday-like gap): dates are 01-01, 01-03, 01-04.
        let chart_dates = vec![
            "2024-01-01".to_string(),
            "2024-01-03".to_string(),
            "2024-01-04".to_string(),
        ];

        let overlay = build_overlay("S", source(&[], &events, &[]), &chart_dates);

        assert_eq!(overlay, OgOverlay::EventPins(vec![0, 1]));
    }

    #[test]
    fn continuous_strategies_and_unmatched_filters_draw_nothing() {
        let metadata = [
            meta("Vol Target 10%", StrategyKind::VolatilityTargeting),
            meta("Risk Parity 63d", StrategyKind::RiskParity),
        ];
        let events = [event(
            "2024-01-02",
            vec![RebalanceTrigger::Signal {
                strategy: "Vol Target 10%".into(),
            }],
        )];
        let telemetry = [telemetry("2024-01-01", 1.0)];

        assert_eq!(
            build_overlay(
                "Vol Target 10%",
                source(&metadata, &events, &telemetry),
                &dates(4)
            ),
            OgOverlay::None
        );
        assert_eq!(
            build_overlay(
                "Risk Parity 63d",
                source(&metadata, &events, &telemetry),
                &dates(4)
            ),
            OgOverlay::None
        );
        assert_eq!(
            build_overlay(
                "Does Not Exist",
                source(&metadata, &events, &telemetry),
                &dates(4)
            ),
            OgOverlay::None
        );
    }

    #[test]
    fn trend_filter_without_telemetry_falls_back_to_event_pins() {
        let metadata = [meta("Trend", StrategyKind::TrendFollowing)];
        let events = [event(
            "2024-01-02",
            vec![RebalanceTrigger::Signal {
                strategy: "Trend".into(),
            }],
        )];

        let overlay = build_overlay("Trend", source(&metadata, &events, &[]), &dates(4));

        assert_eq!(overlay, OgOverlay::EventPins(vec![1]));
    }
}
