//! Admin API modules (ported from jobbie-admin/api Nest controllers).

use axum::Router;

use crate::state::AppState;

pub mod analytics;
pub mod audit;
pub mod blog;
pub mod content;
pub mod infrastructure;
pub mod job_listings;
pub mod moderation;
pub mod notifications;
pub mod payments;
pub mod promo;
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
        .merge(notifications::router())
        .merge(blog::router())
        .merge(storage::router())
        .merge(analytics::router())
        .merge(infrastructure::router())
}
