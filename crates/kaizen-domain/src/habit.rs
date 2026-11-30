use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, Utc, Weekday};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind, Id, Reference, opt_ref, refs};
use crate::error::{ValidationError, check};

/// How far back streaks are counted.
const MAX_STREAK_DAYS: u64 = 366;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HabitFrequency {
    /// On the listed weekdays.
    #[default]
    Weekly,
    /// On the listed days of the month (1..=31).
    Monthly,
    /// Every `interval_days` days, counted from the start date.
    Interval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetPeriod {
    #[default]
    Day,
    Week,
    Month,
    Year,
}

/// A quantity to reach, e.g. "8 cups of water a day".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HabitTarget {
    pub count: f64,
    /// `times`, `steps`, `kg`, `ml`, `minutes`, `km`, ... or any custom unit.
    pub unit: String,
    #[serde(default)]
    pub period: TargetPeriod,
}

/// When a habit is finished and stops being scheduled.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HabitEndCondition {
    #[default]
    Never,
    Date {
        date: NaiveDate,
    },
    Streak {
        days: u32,
    },
    TotalCompletions {
        count: u32,
    },
    TotalSum {
        sum: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Habit {
    pub title: String,
    pub notes: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub frequency: HabitFrequency,
    pub weekdays: Vec<Weekday>,
    pub month_days: Vec<u32>,
    pub interval_days: u32,
    /// Never scheduled before this day.
    pub start_date: Option<NaiveDate>,
    pub target: Option<HabitTarget>,
    pub reminder_time: Option<NaiveTime>,
    pub end_condition: HabitEndCondition,
    pub life_area_id: Option<Id>,
    pub goal_id: Option<Id>,
    pub tag_ids: Vec<Id>,
    pub is_favorite: bool,
    pub sort_order: i64,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Default for Habit {
    fn default() -> Self {
        use Weekday::*;
        Self {
            title: String::new(),
            notes: String::new(),
            icon: None,
            color: None,
            frequency: HabitFrequency::Weekly,
            weekdays: vec![Mon, Tue, Wed, Thu, Fri],
            month_days: Vec::new(),
            interval_days: 1,
            start_date: None,
            target: None,
            reminder_time: None,
            end_condition: HabitEndCondition::Never,
            life_area_id: None,
            goal_id: None,
            tag_ids: Vec::new(),
            is_favorite: false,
            sort_order: 0,
            archived_at: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HabitEntryStatus {
    #[default]
    Completed,
    Skipped,
    Failed,
}

/// A log of a habit on one day. A day may have several entries (e.g. several
/// glasses of water logged from different devices); their values add up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HabitEntry {
    pub habit_id: Id,
    pub date: NaiveDate,
    #[serde(default)]
    pub status: HabitEntryStatus,
    #[serde(default)]
    pub value: f64,
}

impl Entity for HabitEntry {
    const KIND: EntityKind = EntityKind::HabitEntry;

    fn validate(&self) -> Result<(), ValidationError> {
        check::finite("value", self.value)
    }

    fn references(&self) -> Vec<Reference> {
        vec![Reference {
            kind: EntityKind::Habit,
            id: self.habit_id,
        }]
    }
}

/// A habit's entries grouped by day, for the rule functions below.
#[derive(Debug, Default)]
pub struct HabitLog {
    by_day: HashMap<NaiveDate, DayLog>,
}

#[derive(Debug, Default, Clone, Copy)]
struct DayLog {
    any_completed: bool,
    completed_sum: f64,
}

impl HabitLog {
    /// Groups `entries`; entries of other habits must already be filtered out.
    pub fn new<'a>(entries: impl IntoIterator<Item = &'a HabitEntry>) -> Self {
        let mut by_day: HashMap<NaiveDate, DayLog> = HashMap::new();
        for e in entries {
            if e.status == HabitEntryStatus::Completed {
                let day = by_day.entry(e.date).or_default();
                day.any_completed = true;
                day.completed_sum += e.value;
            }
        }
        Self { by_day }
    }

    fn days_with_completion(&self) -> HashSet<NaiveDate> {
        self.by_day
            .iter()
            .filter(|(_, d)| d.any_completed)
            .map(|(&date, _)| date)
            .collect()
    }
}

impl Habit {
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    /// Whether the habit is due on `date` by its frequency and start date.
    /// End conditions are checked separately by [`Habit::is_finished`].
    pub fn is_scheduled_on(&self, date: NaiveDate) -> bool {
        if self.start_date.is_some_and(|s| date < s) {
            return false;
        }
        match self.frequency {
            HabitFrequency::Weekly => self.weekdays.contains(&date.weekday()),
            HabitFrequency::Monthly => self.month_days.contains(&date.day()),
            HabitFrequency::Interval => {
                if self.interval_days == 0 {
                    return false;
                }
                let start = self.start_date.unwrap_or(date);
                let days = (date - start).num_days();
                days >= 0 && days % i64::from(self.interval_days) == 0
            }
        }
    }

    /// Done on `date`: with a target, that day's completed values reach the
    /// count; otherwise any completed entry.
    pub fn is_completed_on(&self, date: NaiveDate, log: &HabitLog) -> bool {
        let Some(day) = log.by_day.get(&date) else {
            return false;
        };
        match &self.target {
            Some(target) => day.completed_sum >= target.count,
            None => day.any_completed,
        }
    }

    /// Consecutive completed scheduled days, ending today or, if today is not
    /// done yet, yesterday. Unscheduled days do not break the streak, and
    /// completions logged before the start date count.
    pub fn current_streak(&self, today: NaiveDate, log: &HabitLog) -> u32 {
        let done = log.days_with_completion();
        let mut date = today;
        if self.is_scheduled_on(date) && !done.contains(&date) {
            match date.checked_sub_days(Days::new(1)) {
                Some(d) => date = d,
                None => return 0,
            }
        }
        let mut streak = 0;
        for _ in 0..MAX_STREAK_DAYS {
            if self.is_scheduled_on(date) {
                if done.contains(&date) {
                    streak += 1;
                } else {
                    break;
                }
            } else if self.start_date.is_some_and(|s| date < s) && done.contains(&date) {
                streak += 1;
            }
            match date.checked_sub_days(Days::new(1)) {
                Some(d) => date = d,
                None => break,
            }
        }
        streak
    }

    /// Share of scheduled days in the last `days` days (including today) that
    /// were completed. 0 when nothing was scheduled.
    pub fn completion_rate(&self, today: NaiveDate, days: u32, log: &HabitLog) -> f64 {
        let (mut scheduled, mut completed) = (0u32, 0u32);
        for i in 0..days {
            let Some(date) = today.checked_sub_days(Days::new(u64::from(i))) else {
                break;
            };
            if self.is_scheduled_on(date) {
                scheduled += 1;
                if self.is_completed_on(date, log) {
                    completed += 1;
                }
            }
        }
        if scheduled == 0 {
            0.0
        } else {
            f64::from(completed) / f64::from(scheduled)
        }
    }

    /// Whether the end condition has been met as of `today`.
    pub fn is_finished(&self, today: NaiveDate, log: &HabitLog) -> bool {
        match &self.end_condition {
            HabitEndCondition::Never => false,
            HabitEndCondition::Date { date } => today > *date,
            HabitEndCondition::Streak { days } => self.current_streak(today, log) >= *days,
            HabitEndCondition::TotalCompletions { count } => {
                let completed = log
                    .by_day
                    .keys()
                    .filter(|d| self.is_completed_on(**d, log))
                    .count();
                completed >= *count as usize
            }
            HabitEndCondition::TotalSum { sum } => {
                log.by_day.values().map(|d| d.completed_sum).sum::<f64>() >= *sum
            }
        }
    }

    /// Scheduled on `today`, not archived and not finished.
    pub fn is_due(&self, today: NaiveDate, log: &HabitLog) -> bool {
        !self.is_archived() && self.is_scheduled_on(today) && !self.is_finished(today, log)
    }
}

impl Entity for Habit {
    const KIND: EntityKind = EntityKind::Habit;

    fn normalize(&mut self) {
        self.title = self.title.trim().to_owned();
        self.weekdays.sort_by_key(|d| d.num_days_from_monday());
        self.weekdays.dedup();
        self.month_days.sort_unstable();
        self.month_days.dedup();
        self.tag_ids.sort();
        self.tag_ids.dedup();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("title", &self.title, 500)?;
        check::max_len("notes", &self.notes, 100_000)?;
        match self.frequency {
            HabitFrequency::Weekly if self.weekdays.is_empty() => {
                return Err(ValidationError::new(
                    "weekdays",
                    "pick at least one weekday",
                ));
            }
            HabitFrequency::Monthly => {
                if self.month_days.is_empty() {
                    return Err(ValidationError::new("month_days", "pick at least one day"));
                }
                if self.month_days.iter().any(|d| !(1..=31).contains(d)) {
                    return Err(ValidationError::new("month_days", "days must be 1..=31"));
                }
            }
            HabitFrequency::Interval if self.interval_days == 0 => {
                return Err(ValidationError::new("interval_days", "must be at least 1"));
            }
            _ => {}
        }
        if let Some(target) = &self.target {
            check::finite("target.count", target.count)?;
            if target.count <= 0.0 {
                return Err(ValidationError::new("target.count", "must be positive"));
            }
            check::required("target.unit", &target.unit, 30)?;
        }
        Ok(())
    }

    fn references(&self) -> Vec<Reference> {
        opt_ref(EntityKind::LifeArea, self.life_area_id)
            .into_iter()
            .chain(opt_ref(EntityKind::Goal, self.goal_id))
            .chain(refs(EntityKind::Tag, &self.tag_ids))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_id;

    // 2026-11-02 is a Monday.
    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    fn done(habit_id: Id, d: u32, value: f64) -> HabitEntry {
        HabitEntry {
            habit_id,
            date: day(d),
            status: HabitEntryStatus::Completed,
            value,
        }
    }

    fn habit() -> Habit {
        Habit {
            title: "Run".into(),
            ..Habit::default()
        }
    }

    #[test]
    fn weekly_schedule() {
        let h = habit(); // Mon..Fri
        assert!(h.is_scheduled_on(day(2)));
        assert!(!h.is_scheduled_on(day(7))); // Saturday
    }

    #[test]
    fn monthly_schedule() {
        let h = Habit {
            frequency: HabitFrequency::Monthly,
            month_days: vec![1, 15],
            ..habit()
        };
        assert!(h.is_scheduled_on(day(15)));
        assert!(!h.is_scheduled_on(day(16)));
    }

    #[test]
    fn interval_schedule_counts_from_start() {
        let h = Habit {
            frequency: HabitFrequency::Interval,
            interval_days: 3,
            start_date: Some(day(2)),
            ..habit()
        };
        assert!(h.is_scheduled_on(day(2)));
        assert!(!h.is_scheduled_on(day(3)));
        assert!(h.is_scheduled_on(day(5)));
        assert!(!h.is_scheduled_on(day(1)), "never before start");
    }

    #[test]
    fn target_needs_the_sum_of_the_day() {
        let id = new_id();
        let h = Habit {
            target: Some(HabitTarget {
                count: 8.0,
                unit: "cup".into(),
                period: TargetPeriod::Day,
            }),
            ..habit()
        };
        let log = HabitLog::new(&[done(id, 2, 5.0), done(id, 2, 2.0)]);
        assert!(!h.is_completed_on(day(2), &log));
        let log = HabitLog::new(&[done(id, 2, 5.0), done(id, 2, 3.0)]);
        assert!(h.is_completed_on(day(2), &log));
    }

    #[test]
    fn skipped_entries_do_not_complete() {
        let id = new_id();
        let mut e = done(id, 2, 1.0);
        e.status = HabitEntryStatus::Skipped;
        assert!(!habit().is_completed_on(day(2), &HabitLog::new(&[e])));
    }

    #[test]
    fn streak_skips_weekends_and_has_grace_for_today() {
        let id = new_id();
        let h = habit(); // weekdays
        // Thu 5, Fri 6, (weekend), Mon 9 done; today Tue 10 not done yet.
        let log = HabitLog::new(&[done(id, 5, 1.0), done(id, 6, 1.0), done(id, 9, 1.0)]);
        assert_eq!(h.current_streak(day(10), &log), 3);
        // Once today is done it counts too.
        let log = HabitLog::new(&[
            done(id, 5, 1.0),
            done(id, 6, 1.0),
            done(id, 9, 1.0),
            done(id, 10, 1.0),
        ]);
        assert_eq!(h.current_streak(day(10), &log), 4);
    }

    #[test]
    fn missed_day_breaks_streak() {
        let id = new_id();
        let h = habit();
        // Wed 4 missed.
        let log = HabitLog::new(&[done(id, 3, 1.0), done(id, 5, 1.0)]);
        assert_eq!(h.current_streak(day(5), &log), 1);
    }

    #[test]
    fn completion_rate() {
        let id = new_id();
        let h = habit();
        // Week Mon 2 .. Sun 8: 5 scheduled, 4 done.
        let log = HabitLog::new(&[
            done(id, 2, 1.0),
            done(id, 3, 1.0),
            done(id, 4, 1.0),
            done(id, 5, 1.0),
        ]);
        assert!((h.completion_rate(day(8), 7, &log) - 0.8).abs() < 1e-9);
        assert_eq!(h.completion_rate(day(8), 2, &log), 0.0, "weekend only");
    }

    #[test]
    fn end_conditions() {
        let id = new_id();
        let log = HabitLog::new(&[done(id, 2, 3.0), done(id, 3, 4.0)]);
        let with = |end_condition| Habit {
            end_condition,
            ..habit()
        };
        assert!(!with(HabitEndCondition::Never).is_finished(day(3), &log));
        assert!(with(HabitEndCondition::Date { date: day(2) }).is_finished(day(3), &log));
        assert!(with(HabitEndCondition::Streak { days: 2 }).is_finished(day(3), &log));
        assert!(with(HabitEndCondition::TotalCompletions { count: 2 }).is_finished(day(3), &log));
        assert!(!with(HabitEndCondition::TotalCompletions { count: 3 }).is_finished(day(3), &log));
        assert!(with(HabitEndCondition::TotalSum { sum: 7.0 }).is_finished(day(3), &log));
        assert!(!with(HabitEndCondition::TotalSum { sum: 7.5 }).is_finished(day(3), &log));
    }

    #[test]
    fn json_shape() {
        let h: Habit = serde_json::from_str(
            r#"{"title":"Read","weekdays":["Mon","Wed"],"end_condition":{"type":"streak","days":30},"reminder_time":"07:30:00"}"#,
        )
        .unwrap();
        assert_eq!(h.weekdays, vec![Weekday::Mon, Weekday::Wed]);
        assert_eq!(h.end_condition, HabitEndCondition::Streak { days: 30 });
        assert!(h.validate().is_ok());
    }

    #[test]
    fn validation() {
        let mut h = habit();
        h.weekdays.clear();
        assert_eq!(h.validate().unwrap_err().field, "weekdays");
        let h = Habit {
            frequency: HabitFrequency::Monthly,
            month_days: vec![0],
            ..habit()
        };
        assert_eq!(h.validate().unwrap_err().field, "month_days");
    }
}
