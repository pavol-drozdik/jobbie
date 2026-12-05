//! Request validation helpers mirroring Nest pipes / class-validator messages.

use serde_json::{Map, Value};

use crate::error::{ApiError, ApiResult};

/// `ParseUUIDPipe`.
pub fn uuid_param(id: &str) -> ApiResult<String> {
    uuid::Uuid::parse_str(id)
        .map(|_| id.to_string())
        .map_err(|_| ApiError::bad_request("Validation failed (uuid is expected)"))
}

pub fn is_uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok()
}

/// JSON body as an object (`{}` for empty / non-object bodies, like Nest with no DTO fields).
pub fn body_obj(v: Option<axum::Json<Value>>) -> Map<String, Value> {
    match v {
        Some(axum::Json(Value::Object(m))) => m,
        _ => Map::new(),
    }
}

/// Collects class-validator style messages; `finish()` → 400 with message array.
#[derive(Default)]
pub struct V {
    errors: Vec<String>,
}

impl V {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn err(&mut self, msg: impl Into<String>) {
        self.errors.push(msg.into());
    }
    pub fn finish(self) -> ApiResult<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::validation(self.errors))
        }
    }

    /// Optional string with max length; `None` when absent/null.
    pub fn opt_str(&mut self, m: &Map<String, Value>, key: &str, max: usize) -> Option<String> {
        match m.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if s.chars().count() > max {
                    self.err(format!("{key} must be shorter than or equal to {max} characters"));
                }
                Some(s.clone())
            }
            Some(_) => {
                self.err(format!("{key} must be a string"));
                None
            }
        }
    }

    pub fn req_str(&mut self, m: &Map<String, Value>, key: &str, min: usize, max: usize) -> String {
        match m.get(key) {
            Some(Value::String(s)) => {
                let n = s.chars().count();
                if n < min {
                    self.err(format!("{key} must be longer than or equal to {min} characters"));
                }
                if n > max {
                    self.err(format!("{key} must be shorter than or equal to {max} characters"));
                }
                s.clone()
            }
            _ => {
                self.err(format!("{key} must be a string"));
                String::new()
            }
        }
    }

    /// Integer (accepts numeric strings like class-transformer `@Type(() => Number)`).
    pub fn opt_int(&mut self, m: &Map<String, Value>, key: &str, min: i64, max: i64) -> Option<i64> {
        let v = m.get(key)?;
        if v.is_null() {
            return None;
        }
        let n = match v {
            Value::Number(n) => n.as_i64().or_else(|| {
                n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)
            }),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        };
        match n {
            None => {
                self.err(format!("{key} must be an integer number"));
                None
            }
            Some(n) => {
                if n < min {
                    self.err(format!("{key} must not be less than {min}"));
                }
                if n > max {
                    self.err(format!("{key} must not be greater than {max}"));
                }
                Some(n)
            }
        }
    }

    pub fn req_int(&mut self, m: &Map<String, Value>, key: &str, min: i64, max: i64) -> i64 {
        match self.opt_int(m, key, min, max) {
            Some(n) => n,
            None => {
                if m.get(key).map_or(true, |v| v.is_null()) {
                    self.err(format!("{key} must be an integer number"));
                }
                0
            }
        }
    }

    pub fn opt_bool(&mut self, m: &Map<String, Value>, key: &str) -> Option<bool> {
        match m.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(Value::String(s)) if s == "true" => Some(true),
            Some(Value::String(s)) if s == "false" => Some(false),
            Some(_) => {
                self.err(format!("{key} must be a boolean value"));
                None
            }
        }
    }

    pub fn opt_enum(&mut self, m: &Map<String, Value>, key: &str, allowed: &[&str]) -> Option<String> {
        match m.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if allowed.contains(&s.as_str()) => Some(s.clone()),
            Some(_) => {
                self.err(format!(
                    "{key} must be one of the following values: {}",
                    allowed.join(", ")
                ));
                None
            }
        }
    }

    pub fn opt_uuid(&mut self, m: &Map<String, Value>, key: &str) -> Option<String> {
        match m.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if is_uuid(s) => Some(s.clone()),
            Some(_) => {
                self.err(format!("{key} must be a UUID"));
                None
            }
        }
    }

    pub fn opt_iso_date(&mut self, m: &Map<String, Value>, key: &str) -> Option<String> {
        match m.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if parse_iso(s).is_some() => Some(s.clone()),
            Some(_) => {
                self.err(format!("{key} must be a valid ISO 8601 date string"));
                None
            }
        }
    }
}

/// Query-string map (all values strings) → JSON object map, for reuse of `V` on queries.
pub fn query_map(q: &std::collections::HashMap<String, String>) -> Map<String, Value> {
    q.iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect()
}

/// Accepts the ISO forms `IsISO8601` accepts in practice (date or date-time, with/without zone).
pub fn parse_iso(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let s = s.trim();
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&chrono::Utc));
    }
    if let Ok(d) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(d.and_utc());
    }
    if let Ok(d) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M") {
        return Some(d.and_utc());
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc());
    }
    None
}

pub fn iso(dt: chrono::DateTime<chrono::Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Escape `%`/`_` for PostgREST `ilike` and strip characters that break `or=` syntax.
pub fn ilike_term(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
        .replace([',', '(', ')'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_ints() {
        let m = json!({ "amount": "12", "bad": "x", "big": 999 }).as_object().unwrap().clone();
        let mut v = V::new();
        assert_eq!(v.opt_int(&m, "amount", 1, 500), Some(12));
        v.opt_int(&m, "bad", 1, 5);
        v.opt_int(&m, "big", 1, 500);
        assert!(v.finish().is_err());
    }

    #[test]
    fn parses_iso() {
        assert!(parse_iso("2026-12-05").is_some());
        assert!(parse_iso("2026-12-05T10:00:00.000Z").is_some());
        assert!(parse_iso("nope").is_none());
    }
}

/// JS `String(v)` for JSON values (null → "null").
pub fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Number(n) => crate::audit::canonical_json(&Value::Number(n.clone())),
        other => other.to_string(),
    }
}

/// `row.k != null ? String(row.k) : null`.
pub fn str_or_null(row: &Value, key: &str) -> Value {
    match row.get(key) {
        None | Some(Value::Null) => Value::Null,
        Some(v) => Value::String(js_string(v)),
    }
}

/// `String(row.k ?? '')`.
pub fn str_or_empty(row: &Value, key: &str) -> String {
    match row.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// JS `Number(raw) || default`, clamped and floored.
pub fn clamp_num(raw: Option<&String>, default: i64, min: i64, max: i64) -> i64 {
    let n = raw
        .and_then(|s| {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        })
        .filter(|f| f.is_finite() && *f != 0.0)
        .unwrap_or(default as f64);
    (n.floor() as i64).clamp(min, max)
}

pub type Q = std::collections::HashMap<String, String>;

/// Trimmed non-empty query param.
pub fn qp(q: &Q, key: &str) -> Option<String> {
    q.get(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
