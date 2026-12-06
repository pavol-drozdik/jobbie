//! Admin API modules (ported from jobbie-admin/api Nest controllers).

use axum::Router;

use crate::state::AppState;

pub mod analytics;
pub mod audit;
pub mod billing_insights;
pub mod blog;
pub mod content;
pub mod infrastructure;
pub mod job_alerts;
pub mod job_listings;
pub mod moderation;
pub mod newsletter;
pub mod notifications;
pub mod ops;
pub mod payments;
pub mod promo;
pub mod search;
pub mod security;
pub mod storage;
pub mod subscriptions;
pub mod users;
pub mod withdrawals;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(audit::router())
        .merge(moderation::router())
        .merge(users::router())
        .merge(promo::router())
        .merge(content::router())
        .merge(withdrawals::router())
        .merge(job_listings::router())
        .merge(payments::router())
        .merge(subscriptions::router())
        .merge(security::router())
        .merge(newsletter::router())
        .merge(notifications::router())
        .merge(blog::router())
        .merge(storage::router())
        .merge(analytics::router())
        .merge(infrastructure::router())
        .merge(ops::router())
        .merge(billing_insights::router())
        .merge(job_alerts::router())
        .merge(search::router())
}

#[cfg(test)]
mod tests {
    /// Axum panics on overlapping routes when merging; catch it in tests, not at app start.
    #[test]
    fn router_merges_without_conflicts() {
        let _ = super::router();
    }
}
