//! Environment resolution for the in-process admin API.
//!
//! Layers (later non-empty, non-placeholder values win):
//! - dev (debug build): `jobbie-admin/api/.env`
//! - packaged: bundled `api.env` (resources) → `%APPDATA%/JOBBIE Admin/.env` → `.env` next to the exe
//! - `JOBBIE_ADMIN_ENV` (explicit file path) last, for operators/tests
//!
//! Real process env vars override files only for keys the files do not set, so a stray
//! empty shell variable can never shadow configured secrets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use regex::Regex;

pub const REQUIRED_KEYS: &[&str] = &[
    "SUPABASE_URL",
    "SUPABASE_SERVICE_ROLE_KEY",
    "SUPABASE_ANON_KEY",
    "SUPABASE_JWT_SECRET",
];
pub const PRODUCTION_EXTRA_KEYS: &[&str] = &["AUDIT_CHAIN_SECRET"];

static PLACEHOLDERS: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"(?i)your-project\.supabase\.co",
        r"(?i)^your[-_]",
        r"(?i)^changeme$",
        r"(?i)^replace[-_]?me$",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

pub fn is_placeholder(value: &str) -> bool {
    let v = value.trim();
    v.is_empty() || PLACEHOLDERS.iter().any(|re| re.is_match(v))
}

/// Decode escapes inside a double-quoted value in ONE pass (`\\`, `\"`, `\n`).
/// Chained `replace` corrupts `\\n` (a JSON `\n` that the CI writer escaped).
fn unescape_double_quoted(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('\\') => {
                    out.push('\\');
                    chars.next();
                }
                Some('"') => {
                    out.push('"');
                    chars.next();
                }
                Some('n') => {
                    out.push('\n');
                    chars.next();
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// True when `v` is a complete quoted value (closing quote is last and not backslash-escaped).
fn quote_closed(v: &str, q: char) -> bool {
    if v.len() < 2 || !v.ends_with(q) {
        return false;
    }
    if q == '\'' {
        return true;
    }
    let backslashes = v[..v.len() - 1].chars().rev().take_while(|c| *c == '\\').count();
    backslashes % 2 == 0
}

/// dotenv-style parser (quotes, `#` comments). Quoted values may span several lines
/// (PEM private keys written by the CI release step).
pub fn parse_env_file(content: &str) -> Vec<(String, String)> {
    let content = content.replace("\r\n", "\n");
    let mut out = Vec::new();
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some(eq) = trimmed.find('=') else { continue };
        let key = trimmed[..eq].trim().to_string();
        let mut value = trimmed[eq + 1..].trim().to_string();
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'');
        if let Some(q) = quote {
            while !quote_closed(&value, q) {
                let Some(next) = lines.next() else { break };
                value.push('\n');
                value.push_str(next.trim_end());
            }
            if quote_closed(&value, q) {
                let inner = &value[1..value.len() - 1];
                value = if q == '"' { unescape_double_quoted(inner) } else { inner.to_string() };
            }
        } else if let Some(idx) = value.find(" #") {
            value = value[..idx].trim_end().to_string();
        }
        if !key.is_empty() && !value.is_empty() {
            out.push((key, value));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Config {
    values: HashMap<String, String>,
    pub layers: Vec<PathBuf>,
    /// The file operators should edit (shown in the UI "missing env" screen).
    pub edit_path: Option<PathBuf>,
    pub production: bool,
}

impl Config {
    pub fn load(layers: Vec<PathBuf>, edit_path: Option<PathBuf>, production: bool) -> Self {
        let mut values: HashMap<String, String> = HashMap::new();
        for layer in &layers {
            let Ok(content) = std::fs::read_to_string(layer) else { continue };
            for (k, v) in parse_env_file(&content) {
                if !is_placeholder(&v) {
                    values.insert(k, v.trim().to_string());
                }
            }
        }
        for (k, v) in std::env::vars() {
            if !values.contains_key(&k) && !v.trim().is_empty() {
                values.insert(k, v);
            }
        }
        let production = match values.get("NODE_ENV").map(|s| s.as_str()) {
            Some("production") => true,
            Some(_) => false,
            None => production,
        };
        Self {
            values,
            layers,
            edit_path,
            production,
        }
    }

    #[cfg(test)]
    pub fn from_map(values: HashMap<String, String>, production: bool) -> Self {
        Self {
            values,
            layers: vec![],
            edit_path: None,
            production,
        }
    }

    /// Trimmed, non-empty value.
    pub fn get(&self, key: &str) -> Option<String> {
        self.values
            .get(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn get_or(&self, key: &str, default: &str) -> String {
        self.get(key).unwrap_or_else(|| default.to_string())
    }

    pub fn missing_keys(&self) -> Vec<String> {
        let mut keys: Vec<&str> = REQUIRED_KEYS.to_vec();
        if self.production {
            keys.extend_from_slice(PRODUCTION_EXTRA_KEYS);
        }
        keys.into_iter()
            .filter(|k| self.get(k).is_none())
            .map(String::from)
            .collect()
    }

    pub fn supabase_url(&self) -> String {
        normalize_supabase_url(self.get("SUPABASE_URL").as_deref())
    }

    pub fn dev_full_scopes(&self) -> bool {
        !self.production && self.get("ADMIN_DEV_FULL_SCOPES").as_deref() == Some("1")
    }

    pub fn recent_login_minutes(&self) -> i64 {
        parse_recent_login_minutes(self.get("ADMIN_RECENT_LOGIN_MINUTES").as_deref())
    }

    /// Public PWA base URL for deep links (no trailing slash).
    pub fn pwa_public_url(&self) -> String {
        self.get("PWA_PUBLIC_URL")
            .or_else(|| self.get("JOBBIE_PUBLIC_URL"))
            .unwrap_or_else(|| "https://jobbie.sk".into())
            .trim_end_matches('/')
            .to_string()
    }

    pub fn port(&self) -> u16 {
        self.get("ADMIN_API_PORT")
            .or_else(|| self.get("PORT"))
            .and_then(|p| p.parse().ok())
            .unwrap_or(3099)
    }
}

/// Bare hosts get `https://`; stray trailing `,;` or whitespace are stripped.
pub fn normalize_supabase_url(raw: Option<&str>) -> String {
    let v = raw
        .unwrap_or("")
        .trim()
        .trim_end_matches(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .trim_end_matches('/');
    if v.is_empty() {
        return String::new();
    }
    let lower = v.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        v.to_string()
    } else {
        format!("https://{v}")
    }
}

pub const DEFAULT_RECENT_LOGIN_MINUTES: i64 = 120;

pub fn parse_recent_login_minutes(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_RECENT_LOGIN_MINUTES;
    };
    // parseInt semantics: leading digits only.
    let digits: String = s
        .chars()
        .enumerate()
        .take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-'))
        .map(|(_, c)| c)
        .collect();
    match digits.parse::<i64>() {
        Ok(n) if n >= 1 => n.min(24 * 60),
        _ => DEFAULT_RECENT_LOGIN_MINUTES,
    }
}

/// Packaged layers (see module docs).
pub fn packaged_layers(resource_dir: &Path, user_data_dir: &Path, exe_dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![
        resource_dir.join("api.env"),
        user_data_dir.join(".env"),
        exe_dir.join(".env"),
    ];
    if let Ok(p) = std::env::var("JOBBIE_ADMIN_ENV") {
        if !p.trim().is_empty() {
            v.push(PathBuf::from(p));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_url() {
        assert_eq!(normalize_supabase_url(Some("abcd.supabase.co,")), "https://abcd.supabase.co");
        assert_eq!(normalize_supabase_url(Some(" https://x.co/ ")), "https://x.co");
        assert_eq!(normalize_supabase_url(None), "");
    }

    #[test]
    fn recent_login_parse() {
        assert_eq!(parse_recent_login_minutes(None), 120);
        assert_eq!(parse_recent_login_minutes(Some("0")), 120);
        assert_eq!(parse_recent_login_minutes(Some("30m")), 30);
        assert_eq!(parse_recent_login_minutes(Some("99999")), 1440);
    }

    #[test]
    fn parses_ci_written_secrets() {
        // Google service-account JSON: CI escapes `\` and `"`; private_key holds JSON `\n`.
        let json = r#"{"client_email":"a@b.iam","private_key":"-----BEGIN-----\nabc\n-----END-----\n"}"#;
        let escaped = json.replace('\\', "\\\\").replace('"', "\\\"");
        let parsed = parse_env_file(&format!("GOOGLE_SERVICE_ACCOUNT_JSON=\"{escaped}\"\n"));
        assert_eq!(parsed[0].1, json);
        assert!(serde_json::from_str::<serde_json::Value>(&parsed[0].1).is_ok());
        // Multi-line PEM in quotes (CRLF too), followed by another key.
        let parsed = parse_env_file("K=\"-----BEGIN X-----\r\nAAA\r\n-----END X-----\"\r\nNEXT=1\r\n");
        assert_eq!(parsed[0].1, "-----BEGIN X-----\nAAA\n-----END X-----");
        assert_eq!(parsed[1], ("NEXT".into(), "1".into()));
    }

    #[test]
    fn parses_env_and_skips_placeholders() {
        let parsed = parse_env_file("# c\nA=1\nB=\"x y\"\nC=\nexport D='q'\nE=v # note\n");
        assert_eq!(
            parsed,
            vec![
                ("A".into(), "1".into()),
                ("B".into(), "x y".into()),
                ("D".into(), "q".into()),
                ("E".into(), "v".into())
            ]
        );
        assert!(is_placeholder("https://your-project.supabase.co"));
        assert!(!is_placeholder("https://abc.supabase.co"));
    }
}
