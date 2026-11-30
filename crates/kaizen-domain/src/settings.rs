use chrono::{DateTime, NaiveDate, Utc, Weekday};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind};
use crate::error::{ValidationError, check};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum TimeFormat {
    #[default]
    #[serde(rename = "24h")]
    H24,
    #[serde(rename = "12h")]
    H12,
}

/// Per-user preferences. There is exactly one settings record per user; its
/// id is the user's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UserSettings {
    pub display_name: Option<String>,
    /// IANA time zone, e.g. `Europe/Kyiv`. Decides what "today" means for
    /// server-side views such as the Today list and MCP tools.
    pub time_zone: String,
    pub time_format: TimeFormat,
    pub week_start: Weekday,
    pub weekend_days: Vec<Weekday>,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            display_name: None,
            time_zone: "UTC".into(),
            time_format: TimeFormat::H24,
            week_start: Weekday::Mon,
            weekend_days: vec![Weekday::Sat, Weekday::Sun],
        }
    }
}

impl UserSettings {
    /// The user's time zone; UTC if the stored name is unknown.
    pub fn tz(&self) -> Tz {
        self.time_zone.parse().unwrap_or(Tz::UTC)
    }

    /// The calendar date at `now` in the user's time zone.
    pub fn today(&self, now: DateTime<Utc>) -> NaiveDate {
        now.with_timezone(&self.tz()).date_naive()
    }
}

impl Entity for UserSettings {
    const KIND: EntityKind = EntityKind::Settings;

    fn validate(&self) -> Result<(), ValidationError> {
        if let Some(name) = &self.display_name {
            check::max_len("display_name", name, 100)?;
        }
        check::required("time_zone", &self.time_zone, 64)?;
        if self.time_zone.parse::<Tz>().is_err() {
            return Err(ValidationError::new("time_zone", "unknown IANA time zone"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_serialize_readably() {
        let json = serde_json::to_value(UserSettings::default()).unwrap();
        assert_eq!(json["time_format"], "24h");
        assert_eq!(json["week_start"], "Mon");
        assert_eq!(json["weekend_days"], serde_json::json!(["Sat", "Sun"]));
    }

    #[test]
    fn today_depends_on_time_zone() {
        let now: DateTime<Utc> = "2026-11-29T23:30:00Z".parse().unwrap();
        let kyiv = UserSettings {
            time_zone: "Europe/Kyiv".into(),
            ..UserSettings::default()
        };
        assert_eq!(kyiv.today(now).to_string(), "2026-11-30");
        assert_eq!(UserSettings::default().today(now).to_string(), "2026-11-29");
        let bad = UserSettings {
            time_zone: "Mars/Base".into(),
            ..UserSettings::default()
        };
        assert_eq!(bad.validate().unwrap_err().field, "time_zone");
    }
}
