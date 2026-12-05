//! Admin API modules (ported from jobbie-admin/api Nest controllers).

use axum::Router;

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
}
