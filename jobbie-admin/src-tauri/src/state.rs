use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::auth::JwksCache;
use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::supabase::Supabase;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub supabase: Supabase,
    pub jwks: JwksCache,
    pub throttle: Throttle,
    /// Writable data dir (infra history, etc.).
    pub data_dir: std::path::PathBuf,
    pub version: String,
    /// Shared mutable caches for modules (analytics, infra, …).
    pub cache: Mutex<HashMap<String, (Instant, serde_json::Value)>>,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(config: Config, data_dir: std::path::PathBuf, version: String) -> Self {
        let supabase = Supabase::new(
            config.supabase_url(),
            config.get("SUPABASE_SERVICE_ROLE_KEY").unwrap_or_default(),
            Some(crate::config::normalize_supabase_url(config.get("SUPABASE_READ_URL").as_deref())),
        );
        Self(Arc::new(Inner {
            config,
            supabase,
            jwks: JwksCache::new(),
            throttle: Throttle::default(),
            data_dir,
            version,
            cache: Mutex::new(HashMap::new()),
        }))
    }

    /// Per-handler limit (Nest `@Throttle({ default: { limit, ttl: 60_000 } })`).
    pub fn throttle(&self, key: &str, limit: u32) -> ApiResult<()> {
        self.throttle.hit(key, limit, Duration::from_secs(60))
    }

    pub fn cache_get(&self, key: &str, ttl: Duration) -> Option<serde_json::Value> {
        let c = self.cache.lock();
        c.get(key)
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, v)| v.clone())
    }

    pub fn cache_put(&self, key: &str, v: serde_json::Value) {
        let mut c = self.cache.lock();
        if c.len() > 500 {
            c.clear();
        }
        c.insert(key.to_string(), (Instant::now(), v));
    }
}

/// Fixed-window counter per key (single local operator → no IP dimension needed).
#[derive(Default)]
pub struct Throttle {
    hits: Mutex<HashMap<String, (Instant, u32)>>,
}

impl Throttle {
    pub fn hit(&self, key: &str, limit: u32, window: Duration) -> ApiResult<()> {
        let mut map = self.hits.lock();
        let now = Instant::now();
        let entry = map.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        if entry.1 > limit {
            return Err(ApiError::too_many());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttles_after_limit() {
        let t = Throttle::default();
        for _ in 0..3 {
            assert!(t.hit("k", 3, Duration::from_secs(60)).is_ok());
        }
        assert!(t.hit("k", 3, Duration::from_secs(60)).is_err());
        assert!(t.hit("other", 3, Duration::from_secs(60)).is_ok());
    }
}
