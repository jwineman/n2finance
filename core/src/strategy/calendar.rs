//! Calendar and interval schedule helpers operating directly on pre-parsed `&[NaiveDate]` slices
//! (zero per-day string parsing in the hot simulation loop).

use super::{DcaFrequency, LeverageCheckFreq, RebalanceCadence};
use crate::models::TrendRebalanceFreq;
use chrono::{Datelike, NaiveDate};

/// Pre-parsed rebalance schedule stored inside [`super::ActiveStrategy::TimeBasedRebalance`] so
/// interval anchor dates are parsed once rather than on every trading day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveRebalanceSchedule {
    Calendar {
        cadence: RebalanceCadence,
    },
    Interval {
        anchor: NaiveDate,
        interval_days: u32,
    },
}

#[inline]
fn date_pair(dates: &[NaiveDate], day_index: usize) -> Option<(NaiveDate, NaiveDate)> {
    let prev = *dates.get(day_index.checked_sub(1)?)?;
    let cur = *dates.get(day_index)?;
    Some((prev, cur))
}

#[inline]
pub(super) fn date_changed_week(dates: &[NaiveDate], day_index: usize) -> bool {
    let Some((prev, cur)) = date_pair(dates, day_index) else {
        return false;
    };
    let p = prev.iso_week();
    let c = cur.iso_week();
    (p.year(), p.week()) != (c.year(), c.week())
}

#[inline]
pub(super) fn date_changed_month(dates: &[NaiveDate], day_index: usize) -> bool {
    let Some((prev, cur)) = date_pair(dates, day_index) else {
        return false;
    };
    (prev.year(), prev.month()) != (cur.year(), cur.month())
}

#[inline]
pub(super) fn date_changed_quarter(dates: &[NaiveDate], day_index: usize) -> bool {
    let Some((prev, cur)) = date_pair(dates, day_index) else {
        return false;
    };
    let pq = (prev.year(), (prev.month() - 1) / 3);
    let cq = (cur.year(), (cur.month() - 1) / 3);
    pq != cq
}

#[inline]
pub(super) fn date_changed_year(dates: &[NaiveDate], day_index: usize) -> bool {
    let Some((prev, cur)) = date_pair(dates, day_index) else {
        return false;
    };
    prev.year() != cur.year()
}

pub(super) fn should_check_leverage(
    freq: LeverageCheckFreq,
    day_index: usize,
    sim_offset: usize,
    dates: &[NaiveDate],
) -> bool {
    if sim_offset == 0 {
        return true;
    }
    match freq {
        LeverageCheckFreq::Daily => true,
        LeverageCheckFreq::Weekly => date_changed_week(dates, day_index),
        LeverageCheckFreq::Monthly => date_changed_month(dates, day_index),
        LeverageCheckFreq::Quarterly => date_changed_quarter(dates, day_index),
    }
}

pub(super) fn should_check_trend(
    freq: TrendRebalanceFreq,
    day_index: usize,
    sim_offset: usize,
    dates: &[NaiveDate],
) -> bool {
    let check_freq = match freq {
        TrendRebalanceFreq::Daily => LeverageCheckFreq::Daily,
        TrendRebalanceFreq::Weekly => LeverageCheckFreq::Weekly,
        TrendRebalanceFreq::Monthly => LeverageCheckFreq::Monthly,
    };
    should_check_leverage(check_freq, day_index, sim_offset, dates)
}

pub(super) fn should_trigger_dca_with_offset(
    freq: DcaFrequency,
    day_index: usize,
    sim_offset: usize,
    dates: &[NaiveDate],
) -> bool {
    if sim_offset == 0 {
        return false;
    }
    match freq {
        DcaFrequency::Weekly => date_changed_week(dates, day_index),
        DcaFrequency::Biweekly => sim_offset.is_multiple_of(10),
        DcaFrequency::Monthly => date_changed_month(dates, day_index),
        DcaFrequency::Quarterly => date_changed_quarter(dates, day_index),
    }
}

pub(super) fn should_trigger_cadence_rebalance_naive(
    cadence: RebalanceCadence,
    day_index: usize,
    dates: &[NaiveDate],
) -> bool {
    if day_index == 0 {
        return false;
    }
    match cadence {
        RebalanceCadence::Daily => true,
        RebalanceCadence::Monthly => date_changed_month(dates, day_index),
        RebalanceCadence::Quarterly => date_changed_quarter(dates, day_index),
        RebalanceCadence::Yearly => date_changed_year(dates, day_index),
    }
}

pub(super) fn should_trigger_interval_rebalance_naive(
    anchor: NaiveDate,
    interval_days: u32,
    day_index: usize,
    dates: &[NaiveDate],
) -> bool {
    if day_index == 0 || interval_days == 0 {
        return false;
    }
    let Some((prev, cur)) = date_pair(dates, day_index) else {
        return false;
    };
    if cur < anchor {
        return false;
    }
    if prev < anchor {
        return true;
    }
    let step = i64::from(interval_days);
    let prev_bucket = (prev - anchor).num_days() / step;
    let cur_bucket = (cur - anchor).num_days() / step;
    cur_bucket > prev_bucket
}

fn parse_pair_str(dates: &[String], day_index: usize) -> Option<[NaiveDate; 2]> {
    let prev = NaiveDate::parse_from_str(dates.get(day_index.checked_sub(1)?)?, "%Y-%m-%d").ok()?;
    let cur = NaiveDate::parse_from_str(dates.get(day_index)?, "%Y-%m-%d").ok()?;
    Some([prev, cur])
}

/// Returns true when a calendar-cadence rebalance should execute on `day_index`.
#[must_use]
pub fn should_trigger_cadence_rebalance(
    cadence: RebalanceCadence,
    day_index: usize,
    dates: &[String],
) -> bool {
    if day_index == 0 {
        return false;
    }
    if cadence == RebalanceCadence::Daily {
        return true;
    }
    let Some(pair) = parse_pair_str(dates, day_index) else {
        return false;
    };
    should_trigger_cadence_rebalance_naive(cadence, 1, &pair)
}

/// Returns true when `dates[day_index]` reaches or crosses an `anchor + k * interval_days` boundary.
#[must_use]
pub fn should_trigger_time_rebalance(
    start_date: &str,
    interval_days: u32,
    day_index: usize,
    dates: &[String],
) -> bool {
    if day_index == 0 || interval_days == 0 {
        return false;
    }
    let Ok(anchor) = NaiveDate::parse_from_str(start_date.trim(), "%Y-%m-%d") else {
        return false;
    };
    let Some(pair) = parse_pair_str(dates, day_index) else {
        return false;
    };
    should_trigger_interval_rebalance_naive(anchor, interval_days, 1, &pair)
}

/// Returns true when a scheduled DCA cashflow should execute on `day_index`.
#[must_use]
pub fn should_trigger_dca(freq: DcaFrequency, day_index: usize, dates: &[String]) -> bool {
    if day_index == 0 {
        return false;
    }
    if freq == DcaFrequency::Biweekly {
        return day_index.is_multiple_of(10);
    }
    let Some(pair) = parse_pair_str(dates, day_index) else {
        return false;
    };
    should_trigger_dca_with_offset(freq, 1, day_index, &pair)
}
