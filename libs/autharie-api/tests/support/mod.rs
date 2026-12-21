use chrono::{DateTime, SecondsFormat, SubsecRound, Utc};
use serde_json::Value;

/// Postgres keeps microseconds and the Linux clock gives nanoseconds, so what a
/// write answers differs from what the next read answers. macOS hides it.
pub fn as_stored(value: &Value) -> Value {
    match value {
        Value::String(text) => match text.parse::<DateTime<Utc>>() {
            Ok(instant) => instant
                .trunc_subsecs(6)
                .to_rfc3339_opts(SecondsFormat::AutoSi, true)
                .into(),
            Err(_) => value.clone(),
        },
        Value::Array(items) => items.iter().map(as_stored).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, field)| (name.clone(), as_stored(field)))
            .collect(),
        _ => value.clone(),
    }
}
