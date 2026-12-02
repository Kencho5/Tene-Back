use uuid::Uuid;

use crate::{AppState, config::Environment};

pub fn env_prefix(state: &AppState) -> &'static str {
    match state.environment {
        Environment::Staging => "companies-staging",
        Environment::Main => "companies-main",
    }
}

pub fn photo_key(
    state: &AppState,
    company_id: i32,
    pickup_id: i32,
    uuid: Uuid,
    ext: &str,
) -> String {
    format!(
        "{}/{}/pickups/{}/{}.{}",
        env_prefix(state),
        company_id,
        pickup_id,
        uuid,
        ext
    )
}
