//! Tamper-evident audit log (HMAC chain) — byte-compatible with backend-ts / old admin API
//! `audit-hash.ts` so rows written here verify everywhere.

use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::Sha256;

use crate::state::AppState;
use crate::supabase::rows;

pub const AUDIT_CHAIN_GENESIS: &str = "GENESIS_AUDIT_CHAIN_ORIGIN";
const MAX_CHAIN_RETRIES: usize = 8;
const DEV_SECRET: &str = "dev-only-insecure-audit-secret-change-me";

/// JS `new Date().toISOString()`.
pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `JSON.stringify` for a number.
fn js_number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if !f.is_finite() {
        return "null".into();
    }
    if f.fract() == 0.0 && f.abs() < 1e21 {
        return format!("{}", f as i128);
    }
    // Shortest round-trip digits (same as JS); JS writes a `+` on positive exponents.
    let s = format!("{f:e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = exp.parse().unwrap_or(0);
    if (-7..21).contains(&e) {
        n.to_string()
    } else if e >= 0 {
        format!("{mant}e+{e}")
    } else {
        format!("{mant}e{e}")
    }
}

/// Matches `canonicalJson` in audit-hash.ts (sorted keys, JSON.stringify leaves).
pub fn canonical_json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => js_number(n),
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical_json).collect::<Vec<_>>().join(",")
        ),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            // JS sort() compares UTF-16 code units; identical to byte order for the
            // ASCII keys the app uses.
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical_json(&o[k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

pub fn compute_row_hash(
    secret: &str,
    prev: &str,
    event_type: &str,
    occurred_at_iso: &str,
    subject_type: Option<&str>,
    subject_id: Option<&str>,
    payload: &Value,
) -> String {
    let basis = format!(
        "{}|{}|{}|{}|{}|{}",
        prev,
        event_type,
        occurred_at_iso,
        subject_type.unwrap_or(""),
        subject_id.unwrap_or(""),
        canonical_json(payload)
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(basis.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub struct AuditEvent<'a> {
    pub actor_user_id: Option<&'a str>,
    pub event_type: &'a str,
    pub subject_type: Option<&'a str>,
    pub subject_id: Option<&'a str>,
    pub payload: Value,
}

fn secret(state: &AppState) -> String {
    state
        .config
        .get("AUDIT_CHAIN_SECRET")
        .unwrap_or_else(|| DEV_SECRET.to_string())
}

async fn chain_tip(state: &AppState) -> String {
    match state.supabase.rpc("get_audit_chain_tip", json!({})).await {
        Ok(r) => match r.data {
            Value::Null => AUDIT_CHAIN_GENESIS.to_string(),
            Value::String(s) => s,
            other => other.to_string(),
        },
        Err(_) => AUDIT_CHAIN_GENESIS.to_string(),
    }
}

/// Append an audit row; retries on concurrent chain writers. Never fails the caller.
pub async fn record(state: &AppState, ev: AuditEvent<'_>) -> Option<String> {
    let secret = secret(state);
    let payload = if ev.payload.is_object() {
        ev.payload.clone()
    } else {
        Value::Object(Map::new())
    };
    for _ in 0..MAX_CHAIN_RETRIES {
        let id = uuid::Uuid::new_v4().to_string();
        let occurred = now_iso();
        let prev = chain_tip(state).await;
        let hash = compute_row_hash(
            &secret,
            &prev,
            ev.event_type,
            &occurred,
            ev.subject_type,
            ev.subject_id,
            &payload,
        );
        let res = state
            .supabase
            .rpc(
                "insert_audit_event",
                json!({
                    "p_id": id,
                    "p_occurred_at": occurred,
                    "p_actor_user_id": ev.actor_user_id,
                    "p_actor_ip": Value::Null,
                    "p_actor_user_agent": Value::Null,
                    "p_session_id": Value::Null,
                    "p_device_id": Value::Null,
                    "p_event_type": ev.event_type,
                    "p_subject_type": ev.subject_type,
                    "p_subject_id": ev.subject_id,
                    "p_payload": payload,
                    "p_prev_row_hash": prev,
                    "p_row_hash": hash,
                }),
            )
            .await;
        match res {
            Ok(r) if !r.data.is_null() && r.data != Value::Bool(false) => {
                return Some(match r.data {
                    Value::String(s) => s,
                    o => o.to_string(),
                })
            }
            Ok(_) => {
                tracing::warn!("recordAuditEvent failed: empty result");
                return None;
            }
            Err(e) => {
                if e.message.contains("AUDIT_CHAIN_CONFLICT") || e.code == "P0001" {
                    continue;
                }
                tracing::warn!("recordAuditEvent failed: {}", e.message);
                return None;
            }
        }
    }
    tracing::warn!("recordAuditEvent exhausted retries");
    None
}

/// Fire-and-forget (Nest `void this.audit.recordAuditEvent(...)`).
pub fn record_detached(state: &AppState, actor: &str, event_type: &str, subject_type: &str, subject_id: &str, payload: Value) {
    let state = state.clone();
    let actor = actor.to_string();
    let event_type = event_type.to_string();
    let subject_type = subject_type.to_string();
    let subject_id = subject_id.to_string();
    tokio::spawn(async move {
        record(
            &state,
            AuditEvent {
                actor_user_id: Some(&actor),
                event_type: &event_type,
                subject_type: Some(&subject_type),
                subject_id: Some(&subject_id),
                payload,
            },
        )
        .await;
    });
}

pub async fn verify_chain(state: &AppState, from: Option<&str>, to: Option<&str>) -> Value {
    let secret = secret(state);
    let mut q = state
        .supabase
        .from("audit_events")
        .select("*")
        .order("occurred_at", true)
        .limit(50000);
    if let Some(f) = from.map(str::trim).filter(|s| !s.is_empty()) {
        q = q.gte("occurred_at", f);
    }
    if let Some(t) = to.map(str::trim).filter(|s| !s.is_empty()) {
        q = q.lte("occurred_at", t);
    }
    let data = match q.execute().await {
        Ok(r) => r.data,
        Err(e) => return json!({ "valid": false, "checked": 0, "detail": e.message }),
    };
    let list = rows(&data);
    let mut prev_expected = AUDIT_CHAIN_GENESIS.to_string();
    for (i, row) in list.iter().enumerate() {
        let g = |k: &str| row.get(k).and_then(|v| v.as_str());
        if g("prev_row_hash") != Some(prev_expected.as_str()) {
            return json!({ "valid": false, "checked": i, "detail": format!("prev_row_hash mismatch at index {i}") });
        }
        let payload = match row.get("payload") {
            Some(Value::Null) | None => json!({}),
            Some(p) => p.clone(),
        };
        let computed = compute_row_hash(
            &secret,
            &prev_expected,
            g("event_type").unwrap_or(""),
            g("occurred_at").unwrap_or(""),
            g("subject_type"),
            g("subject_id"),
            &payload,
        );
        if Some(computed.as_str()) != g("row_hash") {
            return json!({ "valid": false, "checked": i, "detail": "row_hash mismatch" });
        }
        prev_expected = g("row_hash").unwrap_or("").to_string();
    }
    json!({ "valid": true, "checked": list.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_matches_js() {
        let v = json!({ "b": 1, "a": [true, null, "x\"y"], "c": { "z": 2.5, "y": 3.0 } });
        assert_eq!(canonical_json(&v), r#"{"a":[true,null,"x\"y"],"b":1,"c":{"y":3,"z":2.5}}"#);
    }

    #[test]
    fn hash_matches_node_reference() {
        // node: createHmac('sha256','s3cr3t').update('prev|admin.user.x|2026-12-05T10:00:00.000Z|profile|abc|' + canon(p))
        let p = json!({"reason":"Spam \u{e1}\n","amount":5,"ratio":0.1,"big":1e21,"nested":{"z":[1,2],"a":null}});
        assert_eq!(
            canonical_json(&p),
            r#"{"amount":5,"big":1e+21,"nested":{"a":null,"z":[1,2]},"ratio":0.1,"reason":"Spam á\n"}"#
        );
        let h = compute_row_hash(
            "s3cr3t",
            "prev",
            "admin.user.x",
            "2026-12-05T10:00:00.000Z",
            Some("profile"),
            Some("abc"),
            &p,
        );
        assert_eq!(h, "933b16905269b5851b70d513d38820fbe2f11d7ac4528e8028392a7dd78c9a42");
    }
}
