//! Admin API modules (ported from jobbie-admin/api Nest controllers).

use axum::Router;

use crate::state::AppState;

pub mod audit;
pub mod moderation;
pub mod promo;
pub mod users;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(audit::router())
        .merge(moderation::router())
        .merge(users::router())
        .merge(promo::router())
}
